//! ITSM Step 14 — Workflow foundation (Rust engine only, no UI).
//!
//! A synchronous, outbox-driven workflow engine: definitions are
//! versioned data (never code), instances pin their definition
//! version, and steps execute through the SAME engine operations
//! the UI/API call — one code path, permissions enforced once.
//! There is no async runtime here (`tokio` was not adopted) and no
//! listener: workflows trigger from the outbox via the `workflow`
//! consumer, from ECA `workflow.start` actions, or from an explicit
//! `workflow.start` call. Kafka mirrors the same events outward and
//! is NEVER on a workflow's critical path.
//!
//! Rules enforced here (all engine-side, never UI-only):
//!
//! * State transition + `molecule.workflow.*` event + audit row in
//!   ONE transaction per step (the outbox pattern); a rollback
//!   removes the event. Payloads carry ids/states/codes/counts
//!   only — no configs, command text, device output, credentials,
//!   or free text (the existing secret scan + 256 KiB cap apply).
//! * Idempotent start by (definition_id, trigger_event_id): a
//!   redelivered trigger returns the existing instance and emits
//!   `trigger_skipped_duplicate`, never a second instance.
//! * Causation chains: max chain depth 5 (shared with ECA), loop
//!   guard (a definition never fires on a chain that already
//!   contains one of its own instances), self-triggering loops
//!   refused. Definitions are immutable once instances exist — an
//!   update always mints a new version; old versions are retained.
//! * Permission is checked per step at run time, not definition
//!   time. The service identity `system:workflow` holds a FIXED
//!   permission set (never a role, no session/password/TOTP) and
//!   acts only on a delivered event, an owned timer, or a signal.
//!   The NEVER list is enforced in code: approve, verify-as-
//!   executor, read secrets, write AAA objects, record execution,
//!   and executing a change it approved (R2) / verifying a change
//!   it executed (R3) are denied + audited, never attempted.
//! * Delegated execution authorization (DECIDED W2): device
//!   execution is NOT granted to `system:workflow` by default.
//!   Execution runs under a delegation — an eligible human executor
//!   (`itsm.change:execute` + `aaa.apply:request`) authorizes the
//!   execution phase for a specific change; the workflow acts as
//!   their agent for that change only. `relay.job.submit`
//!   validates the delegation at dispatch time (change still in an
//!   executable state, executor still holds both permissions,
//!   delegation unexpired, executor not suspended/revoked, executor
//!   not an approver of the change — SoD R2) and FAILS CLOSED.
//! * No real Relay exists in Step 14: `relay.job.submit` validates
//!   the envelope/delegation and then REFUSES with
//!   `RELAY_NOT_IMPLEMENTED` (job status "simulator-refused") and
//!   NEVER writes execution evidence into any change record (never
//!   calls `recordExecution`/`verify`). The simulated Relay that
//!   lets the engine advance in tests lives ONLY under
//!   `#[cfg(test)]`, is labelled SIMULATED in every event/result it
//!   produces, and is never reachable from a production JSON-RPC
//!   method. There is no simulated success anywhere in production
//!   code.
//!
//!   Step 16 supersedes the paragraph above: the Relay is real
//!   (rust/src/relay.rs, migration v18). `relay.job.submit` now
//!   submits a real job via `relay::submit_for_workflow` after the
//!   same delegation + change-state validation, and the step
//!   completes with the job's final status (the submit is
//!   synchronous — the job runs to completion inside the call).
//!   The job result is also delivered as a `relay-job-result`
//!   signal to a waiting workflow instance (see relay.rs
//!   `signal_workflow_instance`) — never as a trigger hop. The
//!   simulated relay module is deleted; no simulated success
//!   exists anywhere, in production or in tests.
//! * Restart recovery: on engine startup, non-terminal instances
//!   are scanned, stale step leases expire, the per-instance
//!   recovery event is emitted (`resumed_after_restart` for a
//!   startup pass, `molecule.workflow.recovered` for a maintenance
//!   / on-demand pass — W8, Gate 1 doc D §7), nodes classified
//!   `uncertain` emit `molecule.workflow.node.uncertain` (W8), and
//!   uncertain steps are marked `state-check` — they must be
//!   explicitly checked (`workflow.checkStep`) before any retry.
//!   NEVER a blind re-execute.
//! * Verify loop (#22/#1, D-V3/U4): `checks.precheck.run` and
//!   `checks.verify.run` steps are REQUEST-AND-OBSERVE only. A step
//!   dispatches a check-pack run through the checks engine
//!   (`checks::dispatch` by method name) and gates on the verdict the
//!   checks engine records; the workflow never writes verification
//!   state, never calls `itsm.change.verify` (still NEVER-listed),
//!   never converts `unevaluated` to a pass, and never manufactures
//!   evidence. A verify step whose run returns a pending soak stays
//!   `waiting` and polls the recorded run (`checks.run.get`) — via
//!   `workflow.advance` and an owned poll timer — until the checks
//!   engine records the authoritative FINAL verdict; it never acts
//!   on the immediate verdict alone while a soak is pending, and
//!   polling never re-dispatches the run. The workflow definition
//!   version is authoritative for the attachment (pack id + pinned
//!   version + parameters + targets live in the step params); any
//!   `workflow_check_attachments` row is an index, never read here.
//! * `wait.window` reuses the existing calendar/DST machinery: no
//!   second time model. Windows are UTC instants with a named IANA
//!   timezone validated by the existing `valid_timezone` helper
//!   (the change-window convention: stored UTC, displayed in the
//!   window's named timezone). Full tz-aware window evaluation
//!   awaits the chrono-tz decision (OPEN-14-3).

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

use crate::{
    crypto,
    engine::{now_str, Engine, SessionCtx},
    error::ApiError,
    events::{self, OutboxRow},
    itsm::{p_opt_i64, p_opt_str, p_str},
};

/// Step 14 permissions (minimal additive set). Admin holds all;
/// Operator holds `workflow:read` + `workflow:signal`; Read-Only
/// holds `workflow:read`; Approver holds none of these.
pub const PERM_WORKFLOW_READ: &str = "workflow:read";
pub const PERM_WORKFLOW_MANAGE: &str = "workflow:manage";
pub const PERM_WORKFLOW_SIGNAL: &str = "workflow:signal";
/// Automation Studio Phase 2 W6 (OD-17): `workflow.recover` —
/// Admin only. The maintenance tick does not use this permission
/// (it authenticates with the per-launch token as
/// `system:maintenance`); this permission is the Admin on-demand
/// path.
pub const PERM_WORKFLOW_RECOVER: &str = "workflow:recover";

/// Service identity for workflow step execution (modelled on
/// `system:eca`). Not a user/role, no session/password/TOTP, fixed
/// permission set, acts only on a delivered event, an owned timer,
/// or a signal.
pub const WORKFLOW_ACTOR_ID: &str = "system:workflow";

/// Automation Studio Phase 2 W6 (OD-17): the actor recorded for a
/// recovery pass invoked by the maintenance tick (or, on the Admin
/// on-demand path, the Admin user's username is recorded instead).
/// Distinct from `WORKFLOW_ACTOR_ID` (`system:workflow`), which the
/// per-instance recovery audit rows inside `restart_recovery` carry.
pub const MAINTENANCE_ACTOR_ID: &str = "system:maintenance";

/// Outbox consumer id for workflows (added to `event_deliveries`
/// consumer ids in `events::consumers_for`).
pub const CONSUMER_WORKFLOW: &str = "workflow";

/// Fixed permission set of `system:workflow`. It can request an
/// approval, schedule a change, check conflicts, and evaluate SLA —
/// planning actions. It does NOT hold `itsm.change:execute`,
/// `itsm.change:approve`, `itsm.change:verify`, any `aaa.*` write,
/// or any secret permission: execution runs under a human
/// delegation, never under this identity's own authority.
pub const WORKFLOW_PERMISSIONS: &[&str] = &[
    "itsm.change:read",
    "itsm.change:write",
    "itsm.sla:read",
    // Verify loop D-V3: request-and-observe only. `checks:read`
    // lets a device-health verify step dispatch/observe its run and
    // lets any checks step poll `checks.run.get` for the final
    // verdict. It deliberately does NOT include `checks:manage` or
    // `checks:publish`: a change-linked checks step runs as the
    // delegated executor (whose live permissions are re-checked),
    // and the workflow identity can never author or publish packs.
    "checks:read",
    "itsm.cmdb:read",
    "itsm.cmdb:write",
    // Qapp (#31): run pinned published Qapps only. Deliberately
    // NOT qapp:author/qapp:admin — a workflow can never author,
    // publish, deprecate, or apply a Qapp (NEVER list below).
    "qapp:run",
    "assurance:run",
    // Git #78: pinned read only; never git write/create/delete.
    "git:read",
];

/// Default step lease: a step that holds its lease longer than this
/// without completing is stale after a restart (restart recovery).
pub const STEP_LEASE_SECS: i64 = 300;

// ---------------------------------------------------------------------------
// Test-only crash points (P-D / NB-3, Automation Studio prerequisite).
//
// Env var `MOLECULE_TEST_CRASH_POINT`, read ONCE at engine startup
// by `init_crash_points` (called from `Engine::open`, before restart
// recovery runs), names a comma-separated list of armed points
// (K1/K2/K4/K5/K6/K7/K8 below). Unset — the normal case — the hook
// is entirely inert: `crash_point` returns immediately and the
// shipped binary behaves exactly as before. This is runtime
// env-gating in the shipped binary, matching the existing env-mode
// precedent (`FAKE_WORKER_*`, `MOLECULE_RELAY_WORKER`); there is no
// cargo feature and no special build, so `cargo test --release`
// exercises the same binary users run.
//
// When armed, reaching a point writes `CRASH_POINT_REACHED <name>`
// to stderr (stderr is safe: stdout is the NDJSON channel) and a
// marker file `<data_dir>/crash-point-<name>`, then BLOCKS in a
// sleep loop until the process is killed. The hook PAUSES only: it
// never self-kills and never writes engine state, so a kill test
// proves SIGKILL + WAL durability rather than a cooperative exit.
// Linux-only scope (SIGKILL is POSIX); no Windows/macOS code.
//
// Hook points implemented (see `rust/tests/workflow_kill_tests.rs`
// for the Gate 2 / Gate 1 D row mapping and the W4/W7 follow-ups):
//   K1 "before-lock-tx"               — advance_instance, before the lock tx
//   K2 "after-lock-before-dispatch"   — after the lock tx commits, before execute_step_action
//   K4 "after-effect-before-outcome-tx" — after execute_step_action returns Completed, before the outcome tx
//   K5 "mid-outcome-tx"              — inside the outcome tx, after the node-row UPDATE, before the outbox-event insert
//   K6 "after-outcome-tx"            — after the outcome tx commits, before the next loop iteration
//   K7 "mid-compensation"            — run_compensation loop, after each compensation step
//   K7 "mid-cancel"                  — cancel_instance tx, after the instance-row UPDATE, before the event insert
//   K8 "mid-recovery"                — restart_recovery, after each instance's SAVEPOINT releases
// Not implemented (no code exists to hook yet — see the test-file
// header): K3 needs no engine hook (fake-worker silent window);
// K9 needs the maintenance tick / `workflow.recover` (W7);
// K10 needs a lease-renewal UPDATE, which does not exist;
// "mid-limbo" needs limbo-completion code, which does not exist.
// ---------------------------------------------------------------------------

/// Env var arming the test-only crash points (see above).
pub const CRASH_POINT_ENV: &str = "MOLECULE_TEST_CRASH_POINT";

static CRASH_POINTS: std::sync::OnceLock<std::collections::HashSet<String>> =
    std::sync::OnceLock::new();
static CRASH_DATA_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Read `MOLECULE_TEST_CRASH_POINT` once at engine startup and
/// remember the data dir for crash-point marker files. Called from
/// `Engine::open` before restart recovery runs (K8 fires during
/// recovery). In-process re-opens (unit-test fixtures) keep the
/// first call's values; the var is unset in normal runs, so the
/// hook stays inert there.
pub fn init_crash_points(data_dir: &std::path::Path) {
    let _ = CRASH_DATA_DIR.set(data_dir.to_path_buf());
    let _ = CRASH_POINTS.set(
        std::env::var(CRASH_POINT_ENV)
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
    );
}

/// Pause at a crash point when armed; return immediately otherwise.
/// Pause-only: logs + marker file, then sleeps until killed.
fn crash_point(name: &str) {
    let armed = CRASH_POINTS
        .get()
        .map(|points| points.contains(name))
        .unwrap_or(false);
    if !armed {
        return;
    }
    eprintln!("CRASH_POINT_REACHED {name}");
    if let Some(dir) = CRASH_DATA_DIR.get() {
        let _ = std::fs::write(dir.join(format!("crash-point-{name}")), b"reached\n");
    }
    loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}
/// Default max attempts for a step (overridable per step, 1..=10).
pub const DEFAULT_MAX_ATTEMPTS: i64 = 3;
/// Retry backoff cap in seconds (exponential, 2^n, capped).
pub const RETRY_BACKOFF_CAP_SECS: i64 = 60;

/// Action types a workflow step may name (Step 14 §9). Each maps to
/// exactly one existing engine operation — never a back door.
pub const SUPPORTED_ACTION_TYPES: &[&str] = &[
    "sla.evaluate",
    "notification.send",
    "itsm.change.requestApproval",
    "itsm.change.schedule",
    "itsm.change.checkConflicts",
    "itsm.change.startPrecheck",
    "itsm.change.completePrecheck",
    "automation.render",
    "relay.job.submit",
    "wait.signal",
    "wait.timer",
    "wait.window",
    "human.task",
    // Verify loop (#22/#1, D-V3/U4): dispatch a check-pack run and
    // gate on the checks engine's recorded verdict (request-and-
    // observe only — see the module doc). 13 + 2 = 15 action types.
    "checks.precheck.run",
    "checks.verify.run",
    "inventory.device.get",
    "inventory.device.list",
    "inventory.device.observe",
    // Qapp (#31): pinned published version, sandboxed
    // propose-only analysis; simulation never executes Python.
    "qapp.run",
    // #82 assurance: intent check gate pre/post.
    "check.run",
    // #78 git: pinned-commit read only.
    "git.read",
];

/// Verify-loop check-run step action types (D-V3/U4).
pub const CHECKS_PRECHECK_RUN: &str = "checks.precheck.run";
pub const CHECKS_VERIFY_RUN: &str = "checks.verify.run";

/// True when `action_type` is a verify-loop check-run step.
pub fn is_checks_run_action_type(action_type: &str) -> bool {
    matches!(action_type, CHECKS_PRECHECK_RUN | CHECKS_VERIFY_RUN)
}

/// Default/max poll interval (seconds) for a checks step waiting on
/// a pending soak's final verdict. The step param
/// `pollIntervalSeconds` may override within 5..=3600.
pub const CHECKS_POLL_DEFAULT_SECS: i64 = 30;

/// Action types `system:workflow` must NEVER perform (Step 14 §6).
/// Enforced at definition-save time AND at step-dispatch time
/// (defense in depth — a hand-edited definition row cannot bypass
/// the save-time check). A denied attempt is audited with the rule
/// named (`workflow.never-list`).
pub const NEVER_ACTION_TYPES: &[&str] = &[
    "git.write",
    "git.repo.create",
    "git.repo.delete",
    "itsm.change.approve",
    "itsm.change.decideApproval",
    "itsm.approval.decide",
    "itsm.change.verify",
    "itsm.change.recordExecution",
    "itsm.change.execute",
    "aaa.secrets.read",
    "aaa.secrets.rotate",
    "secret.read",
    "secret:reference:read",
    "secret:reference:manage",
    "vault:admin",
    "vault:use",
    "vault.secrets.create",
    "vault.secrets.rotate",
    "vault.secrets.delete",
    "vault.testSecret",
    "aaa.apply:request",
    "aaa.intent:write",
    // Qapp (#31): definition mutation and any apply path are
    // NEVER workflow actions; output is propose-only data.
    "qapp.definition.create",
    "qapp.definition.update",
    "qapp.definition.publish",
    "qapp.definition.deprecate",
    "qapp.apply",
    "assurance.definition.create",
    "assurance.definition.publish",
];

/// True when the action type is a Step 14 action type.
pub fn is_supported_action_type(t: &str) -> bool {
    SUPPORTED_ACTION_TYPES.contains(&t)
}

/// True when the action type is on the NEVER list: an explicit
/// member, any `aaa.*` operation (AAA writes), or anything naming
/// secret material. Fail-closed: an unknown future `aaa.*` or
/// `*secret*` action is never-allowed by construction.
pub fn is_never_action_type(t: &str) -> bool {
    NEVER_ACTION_TYPES.contains(&t)
        || t.starts_with("aaa.")
        || t.starts_with("secret")
        || t.contains("secret")
}

/// The synchronous workflow engine contract (no async, no tokio).
/// Implemented by [`WorkflowService`]; the JSON-RPC handlers in
/// this module delegate to it.
pub trait WorkflowEngine {
    fn start(&self, params: &Value) -> Result<Value, ApiError>;
    fn signal(&self, params: &Value) -> Result<Value, ApiError>;
    fn cancel(&self, params: &Value) -> Result<Value, ApiError>;
    fn describe(&self, params: &Value) -> Result<Value, ApiError>;
}

/// A workflow service bound to one engine handle.
pub struct WorkflowService<'a> {
    engine: &'a Engine,
}

impl<'a> WorkflowService<'a> {
    pub fn new(engine: &'a Engine) -> Self {
        Self { engine }
    }
}

impl WorkflowEngine for WorkflowService<'_> {
    fn start(&self, params: &Value) -> Result<Value, ApiError> {
        start_instance(self.engine, params)
    }
    fn signal(&self, params: &Value) -> Result<Value, ApiError> {
        signal_instance(self.engine, params)
    }
    fn cancel(&self, params: &Value) -> Result<Value, ApiError> {
        cancel_instance(self.engine, params)
    }
    fn describe(&self, params: &Value) -> Result<Value, ApiError> {
        describe_instance(self.engine, params)
    }
}

// ---------------------------------------------------------------------------
// Row types
// ---------------------------------------------------------------------------

pub(crate) struct WorkflowDefinition {
    pub id: String,
    pub version: i64,
    pub name: String,
    pub enabled: bool,
    pub trigger_json: String,
    pub steps_json: String,
    pub created_by: String,
    pub created_at: String,
    /// Automation Studio Phase 1 (migration v24): 0 = legacy
    /// old-shape row, 1 = canonical `molecule-flow/1` definition.
    pub schema_version: i64,
}

fn definition_from_row(r: &rusqlite::Row) -> rusqlite::Result<WorkflowDefinition> {
    Ok(WorkflowDefinition {
        id: r.get(0)?,
        version: r.get(1)?,
        name: r.get(2)?,
        enabled: r.get::<_, i64>(3)? != 0,
        trigger_json: r.get(4)?,
        steps_json: r.get(5)?,
        created_by: r.get(6)?,
        created_at: r.get(7)?,
        schema_version: r.get(8)?,
    })
}

const DEFINITION_COLS: &str =
    "id, version, name, enabled, trigger_json, steps_json, created_by, created_at, schema_version";

#[derive(Clone, Debug)]
pub(crate) struct WorkflowInstance {
    pub id: String,
    pub definition_id: String,
    pub definition_version: i64,
    pub status: String,
    pub trigger_event_id: String,
    pub correlation_id: Option<String>,
    pub aggregate_type: Option<String>,
    pub aggregate_id: Option<String>,
    pub state_json: String,
    pub current_step: Option<String>,
    pub started_by: String,
    pub authorized_by: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
    /// Automation Studio Phase 2 (W2, OD-15): the interpreter
    /// version that ran this instance (`"1.0"`), or `None` for
    /// flat-path instances and instances that have not advanced yet.
    pub interpreter_version: Option<String>,
    /// Automation Studio Phase 2 (W4, OD-14): the owner token of
    /// the engine process that currently owns this instance, or
    /// `None` for an unclaimed instance. Never surfaced in
    /// `instance_json` — it is a fencing token, not data.
    pub owner_token: Option<String>,
    /// Automation Studio Phase 2 (W4, OD-14): the fencing
    /// generation. Bumps if and only if a claim commits while the
    /// previous lease was lapsed or absent; renewal never bumps it.
    /// Loaded from the row but never read in Rust — fencing reads it
    /// via SQL (`current_owner_generation`, the fenced UPDATE's
    /// parent subquery) — so the dead-code lint is silenced here.
    #[allow(dead_code)]
    pub owner_generation: i64,
    /// Automation Studio Phase 2 (W4, OD-14): when this owner's
    /// instance lease lapses. `None` means no lease is held.
    pub instance_lease_expires_at: Option<String>,
    /// Automation Studio Phase 2 (W5, OD-12): the compensation
    /// phase (`not_started` | `pending` | `running` | `completed` |
    /// `partial` | `failed` | `needs_intervention` | `abandoned`).
    /// Surfaced in `instance_json` so the phase is observable via
    /// `workflow.describe`.
    pub compensation_phase: String,
    /// Automation Studio Phase 2 (W5, OD-12): the resume cursor —
    /// the 0-based index into the top-level compensation node list
    /// of the first node not in a terminal state. A hint only; the
    /// compensation node rows are authoritative (a crash inside a
    /// leaf's outcome tx leaves it stale).
    pub compensation_position: i64,
}

fn instance_from_row(r: &rusqlite::Row) -> rusqlite::Result<WorkflowInstance> {
    Ok(WorkflowInstance {
        id: r.get(0)?,
        definition_id: r.get(1)?,
        definition_version: r.get(2)?,
        status: r.get(3)?,
        trigger_event_id: r.get(4)?,
        correlation_id: r.get(5)?,
        aggregate_type: r.get(6)?,
        aggregate_id: r.get(7)?,
        state_json: r.get(8)?,
        current_step: r.get(9)?,
        started_by: r.get(10)?,
        authorized_by: r.get(11)?,
        created_at: r.get(12)?,
        updated_at: r.get(13)?,
        completed_at: r.get(14)?,
        interpreter_version: r.get(15)?,
        owner_token: r.get(16)?,
        owner_generation: r.get(17)?,
        instance_lease_expires_at: r.get(18)?,
        compensation_phase: r.get(19)?,
        compensation_position: r.get(20)?,
    })
}

const INSTANCE_COLS: &str = "id, definition_id, definition_version, status, trigger_event_id, correlation_id, aggregate_type, aggregate_id, state_json, current_step, started_by, authorized_by, created_at, updated_at, completed_at, interpreter_version, owner_token, owner_generation, instance_lease_expires_at, compensation_phase, compensation_position";

#[derive(Clone, Debug)]
struct WorkflowStep {
    id: String,
    instance_id: String,
    step_key: String,
    status: String,
    attempt: i64,
    max_attempts: i64,
    next_attempt_at: Option<String>,
    idempotency_key: Option<String>,
    locked_by: Option<String>,
    lease_expires_at: Option<String>,
    input_ref: Option<String>,
    output_ref: Option<String>,
    error_code: Option<String>,
}

fn step_from_row(r: &rusqlite::Row) -> rusqlite::Result<WorkflowStep> {
    Ok(WorkflowStep {
        id: r.get(0)?,
        instance_id: r.get(1)?,
        step_key: r.get(2)?,
        status: r.get(3)?,
        attempt: r.get(4)?,
        max_attempts: r.get(5)?,
        next_attempt_at: r.get(6)?,
        idempotency_key: r.get(7)?,
        locked_by: r.get(8)?,
        lease_expires_at: r.get(9)?,
        input_ref: r.get(10)?,
        output_ref: r.get(11)?,
        error_code: r.get(12)?,
    })
}

const STEP_COLS: &str = "id, instance_id, step_key, status, attempt, max_attempts, next_attempt_at, idempotency_key, locked_by, lease_expires_at, input_ref, output_ref, error_code";

/// One step as declared in a definition's `steps_json`.
#[derive(Clone, Debug)]
struct StepDef {
    key: String,
    action_type: String,
    params: Value,
    max_attempts: i64,
    /// Automation Studio Phase 1: the pinned catalogue action
    /// version (e.g. "1.0.0"). `None` on legacy definitions; required
    /// on canonical `molecule-flow/1` definitions and checked against
    /// the Rust-owned catalogue at save time.
    action_version: Option<String>,
}

// ---------------------------------------------------------------------------
// Automation Studio Phase 2 (W2): interpreter control steps
// ---------------------------------------------------------------------------

/// Control-step action types. These are interpreter constructs, not
/// catalogue actions: they never appear in `SUPPORTED_ACTION_TYPES`
/// and are never dispatched to an action handler. `control.condition`
/// / `control.loop` / `control.parallel` are containers;
/// `control.set_variable` is a leaf that writes a workflow variable.
pub const CONTROL_CONDITION: &str = "control.condition";
pub const CONTROL_LOOP: &str = "control.loop";
pub const CONTROL_PARALLEL: &str = "control.parallel";
pub const CONTROL_SET_VARIABLE: &str = "control.set_variable";
/// `control.wait_approval` is REFUSED at validation (P-C / OD-10):
/// approvals are not part of the Phase 2 interpreter. It is listed
/// here only so the refusal names it explicitly.
pub const CONTROL_WAIT_APPROVAL: &str = "control.wait_approval";
pub const CONTROL_STEP_TYPES: &[&str] = &[
    CONTROL_CONDITION,
    CONTROL_LOOP,
    CONTROL_PARALLEL,
    CONTROL_SET_VARIABLE,
];
/// Max loop iterations (plan W2 / §6). A loop whose item list (or
/// count) exceeds this is refused at validation; the runtime also
/// refuses to start an iteration past it.
pub const MAX_LOOP_ITERATIONS: i64 = 1000;
/// Max parallel branches per parallel node (plan W2 / G3-OD-4: 8
/// branches per node, not one shared budget).
pub const MAX_PARALLEL_BRANCHES: usize = 8;
/// Max nesting depth of control containers (plan §6 / Gate 5 A).
pub const MAX_NESTING_DEPTH: usize = 12;
/// Interpreter version recorded on instances that run through the
/// tree interpreter (OD-15: `workflow_instances.interpreter_version`).
pub const INTERPRETER_VERSION: &str = "1.0";

/// True when `action_type` names one of the four implemented
/// control steps.
fn is_control_step_type(action_type: &str) -> bool {
    CONTROL_STEP_TYPES.contains(&action_type)
}

/// One node of a workflow definition tree. Leaf nodes carry a
/// `StepDef` (an action step); control nodes carry their children
/// (`then`/`else`, loop `body`, parallel `branches`) plus the
/// control-specific fields. The tree is the validated form of a
/// definition's `steps_json`; the flat `StepDef` list is derived
/// from it for the legacy flat execution path.
#[derive(Clone, Debug)]
struct TreeNode {
    key: String,
    action_type: String,
    params: Value,
    max_attempts: i64,
    action_version: Option<String>,
    /// `control.condition`: the restricted condition object.
    condition: Option<Value>,
    /// `control.condition`: steps run when the condition is true.
    then_nodes: Vec<TreeNode>,
    /// `control.condition`: steps run when the condition is false.
    else_nodes: Vec<TreeNode>,
    /// `control.loop`: the items source — a `{{...}}` expression
    /// string, or a literal JSON array.
    loop_items: Option<Value>,
    /// `control.loop`: a literal repeat count (alternative to items).
    loop_count: Option<i64>,
    /// `control.loop`: steps run once per item.
    loop_body: Vec<TreeNode>,
    /// `control.parallel`: branches as `(branch_key, steps)` pairs,
    /// in author order. Shape: `branches: [{key, steps: [...]}]`.
    branches: Vec<(String, Vec<TreeNode>)>,
    /// `control.parallel`: stop all branches on the first failure
    /// (default true).
    fail_fast: bool,
    /// `control.set_variable`: the bare variable name (without the
    /// `vars.` prefix).
    var_name: Option<String>,
    /// `control.set_variable`: the value to store (any JSON value).
    var_value: Option<Value>,
}

impl TreeNode {
    fn is_control(&self) -> bool {
        is_control_step_type(&self.action_type)
    }

    /// The leaf `StepDef` for this node. Only meaningful for leaf
    /// nodes; control nodes have no action to dispatch.
    fn to_step_def(&self) -> StepDef {
        StepDef {
            key: self.key.clone(),
            action_type: self.action_type.clone(),
            params: self.params.clone(),
            max_attempts: self.max_attempts,
            action_version: self.action_version.clone(),
        }
    }

    /// True when this subtree contains any control node.
    fn subtree_has_control(&self) -> bool {
        if self.is_control() {
            return true;
        }
        self.then_nodes
            .iter()
            .chain(self.else_nodes.iter())
            .chain(self.loop_body.iter())
            .any(|n| n.subtree_has_control())
            || self
                .branches
                .iter()
                .flat_map(|(_, ns)| ns.iter())
                .any(|n| n.subtree_has_control())
    }

    /// All leaf `StepDef`s in this subtree, in definition order.
    fn flatten_leaves(&self, out: &mut Vec<StepDef>) {
        if self.is_control() {
            for n in self
                .then_nodes
                .iter()
                .chain(self.else_nodes.iter())
                .chain(self.loop_body.iter())
            {
                n.flatten_leaves(out);
            }
            for (_, ns) in &self.branches {
                for n in ns {
                    n.flatten_leaves(out);
                }
            }
        } else {
            out.push(self.to_step_def());
        }
    }

    /// All step keys in this subtree (this node + every descendant),
    /// in definition order.
    fn all_keys(&self, out: &mut Vec<String>) {
        out.push(self.key.clone());
        for n in self
            .then_nodes
            .iter()
            .chain(self.else_nodes.iter())
            .chain(self.loop_body.iter())
        {
            n.all_keys(out);
        }
        for (_, ns) in &self.branches {
            for n in ns {
                n.all_keys(out);
            }
        }
    }

    /// Serialise this node back to its authored JSON shape (used by
    /// `definition_json` and the save path's stored-steps echo).
    fn to_json(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("key".to_string(), json!(self.key));
        obj.insert("type".to_string(), json!(self.action_type));
        obj.insert("params".to_string(), self.params.clone());
        obj.insert("maxAttempts".to_string(), json!(self.max_attempts));
        if let Some(v) = &self.action_version {
            obj.insert("actionVersion".to_string(), json!(v));
        }
        match self.action_type.as_str() {
            CONTROL_CONDITION => {
                if let Some(c) = &self.condition {
                    obj.insert("condition".to_string(), c.clone());
                }
                obj.insert(
                    "then".to_string(),
                    json!(self
                        .then_nodes
                        .iter()
                        .map(|n| n.to_json())
                        .collect::<Vec<_>>()),
                );
                obj.insert(
                    "else".to_string(),
                    json!(self
                        .else_nodes
                        .iter()
                        .map(|n| n.to_json())
                        .collect::<Vec<_>>()),
                );
            }
            CONTROL_LOOP => {
                if let Some(items) = &self.loop_items {
                    obj.insert("items".to_string(), items.clone());
                }
                if let Some(count) = self.loop_count {
                    obj.insert("count".to_string(), json!(count));
                }
                obj.insert(
                    "body".to_string(),
                    json!(self
                        .loop_body
                        .iter()
                        .map(|n| n.to_json())
                        .collect::<Vec<_>>()),
                );
            }
            CONTROL_PARALLEL => {
                obj.insert(
                    "branches".to_string(),
                    json!(self
                        .branches
                        .iter()
                        .map(|(k, ns)| json!({"key": k, "steps": ns.iter().map(|n| n.to_json()).collect::<Vec<_>>() }))
                        .collect::<Vec<_>>()),
                );
                obj.insert("failFast".to_string(), json!(self.fail_fast));
            }
            CONTROL_SET_VARIABLE => {
                if let Some(name) = &self.var_name {
                    obj.insert("name".to_string(), json!(name));
                }
                if let Some(value) = &self.var_value {
                    obj.insert("value".to_string(), value.clone());
                }
            }
            _ => {}
        }
        Value::Object(obj)
    }
}

fn is_terminal_status(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "cancelled")
}

fn parse_rfc3339(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&chrono::Utc))
}

fn error_code_name(e: &ApiError) -> &'static str {
    match e.code {
        crate::error::ErrorCode::PermissionDenied => "PERMISSION_DENIED",
        crate::error::ErrorCode::ValidationFailed => "VALIDATION_FAILED",
        crate::error::ErrorCode::UnsupportedCapability => "UNSUPPORTED_CAPABILITY",
        crate::error::ErrorCode::Conflict => "CONFLICT",
        crate::error::ErrorCode::StaleFenceRejected => "STALE_FENCE_REJECTED",
        crate::error::ErrorCode::Unknown => "UNKNOWN",
        _ => "UNKNOWN",
    }
}

// ---------------------------------------------------------------------------
// Actor helpers (system:workflow service identity)
// ---------------------------------------------------------------------------

/// Actor JSON for the workflow service identity.
pub fn workflow_actor_json() -> Value {
    json!({"type": "service", "id": WORKFLOW_ACTOR_ID, "roles": ["workflow"]})
}

/// A `SessionCtx` for `system:workflow`, carrying exactly its fixed
/// permission set. It holds no user session; the engine functions it
/// calls do not re-check permissions (the public IPC wrapper does
/// that for human callers) — the step dispatcher checks this
/// identity's permissions explicitly before each call.
pub fn workflow_session_ctx() -> SessionCtx {
    SessionCtx {
        id: WORKFLOW_ACTOR_ID.to_string(),
        username: WORKFLOW_ACTOR_ID.to_string(),
        roles: vec!["workflow".to_string()],
        permissions: WORKFLOW_PERMISSIONS.iter().map(|s| s.to_string()).collect(),
        mfa_verified: true,
    }
}

/// True when the workflow identity holds `permission`. The check is
/// against the fixed set above, never against a role row an Admin
/// could widen.
fn workflow_can(permission: &str) -> bool {
    WORKFLOW_PERMISSIONS.contains(&permission)
}

// ---------------------------------------------------------------------------
// Event emission (workflow family; same-transaction rule as everywhere)
// ---------------------------------------------------------------------------

/// Emit one `molecule.workflow.*` event inside the caller's
/// transaction, as the workflow service identity. The aggregate is
/// the instance (per-instance `aggregate_sequence` ordering).
fn emit_workflow_event(
    conn: &Connection,
    instance_id: &str,
    event_type: &str,
    correlation_id: Option<&str>,
    causation_id: Option<&str>,
    payload: Value,
) -> Result<String, ApiError> {
    crate::itsm::enqueue_event_for_actor(
        conn,
        "",
        "workflow",
        event_type,
        instance_id,
        instance_id,
        workflow_actor_json(),
        correlation_id,
        causation_id,
        payload,
    )
}

/// Emit one `molecule.workflow.*` event as a human caller (definition
/// administration), inside the caller's transaction.
fn emit_workflow_event_for(
    conn: &Connection,
    entity_id: &str,
    event_type: &str,
    actor: &SessionCtx,
    payload: Value,
) -> Result<String, ApiError> {
    crate::itsm::enqueue_event_for(
        conn, "", "workflow", event_type, entity_id, entity_id, actor, None, None, payload,
    )
}

/// Append one audit row inside the caller's transaction, maintaining
/// the hash chain (mirrors `Engine::audit`; used where only a
/// `&Connection` is available, e.g. restart recovery at startup).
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

// ---------------------------------------------------------------------------
// Definition validation (save time — never evaluated leniently)
// ---------------------------------------------------------------------------

/// Validate a trigger object: `{eventType, condition?}`. The event
/// type must be registered; the condition uses the shared ECA
/// condition language (time-window / correlation conditions are
/// refused with UNSUPPORTED_CAPABILITY by that validator).
fn validate_trigger(trigger: &Value) -> Result<(), ApiError> {
    let obj = trigger.as_object().ok_or_else(|| {
        ApiError::validation("Workflow trigger must be a JSON object {eventType, condition?}")
    })?;
    let event_type = obj
        .get("eventType")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::validation("Workflow trigger needs an 'eventType'"))?;
    if event_type.trim().is_empty() || event_type.len() > 128 {
        return Err(ApiError::validation(
            "Workflow trigger eventType must be 1-128 characters",
        ));
    }
    // Registry membership is checked by validate_trigger_for_conn;
    // this validator covers shape + condition only.
    if let Some(cond) = obj.get("condition") {
        if !cond.is_null() {
            events::validate_condition(cond)?;
        }
    }
    Ok(())
}

fn validate_trigger_for_conn(conn: &Connection, trigger: &Value) -> Result<(), ApiError> {
    validate_trigger(trigger)?;
    let event_type = trigger["eventType"].as_str().unwrap_or("");
    events::validate_trigger_registered(conn, event_type)?;
    Ok(())
}

/// Strict step-key rule for NEW (canonical) definitions:
/// `^[A-Za-z][A-Za-z0-9_]{0,63}$`. Legacy definitions keep the old
/// 1-128-character rule; existing keys (including the Step 14 seeds'
/// kebab-case keys) are grandfathered and never rewritten.
fn is_strict_step_key(key: &str) -> bool {
    let mut chars = key.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    key.len() <= 64 && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Canonical definition format (Automation Studio Phase 1).
const CANONICAL_FORMAT: &str = "molecule-flow/1";
/// Only schema version 1 exists in Phase 1.
const CANONICAL_SCHEMA_VERSION: i64 = 1;
/// Definition size cap (D-7): 256 KiB serialized.
const MAX_DEFINITION_BYTES: usize = 256 * 1024;
/// Step-count cap (D-7): 500 steps (steps + compensation combined).
const MAX_DEFINITION_STEPS: usize = 500;
/// W10 (plan §6): max executed leaf steps per instance (action
/// leaves + `control.set_variable`; container completions are
/// bookkeeping and do not count). Enforced at runtime against the
/// persisted `workflow_instances.executed_steps` counter (v25),
/// incremented inside each leaf completion tx and checked before
/// each leaf execution. Compensation is exempt from the check (a
/// capped instance must still compensate) but still increments.
const MAX_EXECUTED_STEPS_PER_INSTANCE: i64 = 5000;
/// W10 (OD-13): instance input cap, serialized-JSON bytes. Refused
/// at start (manual and event-triggered), never truncated.
const MAX_INSTANCE_INPUT_BYTES: usize = 64 * 1024;
/// W10 (OD-13): trigger envelope inline cap, serialized-JSON
/// bytes. An oversized envelope goes to `workflow_trigger_archive`
/// (content-addressed by hash); the inputs row stores only the
/// hash + ref.
const MAX_TRIGGER_ENVELOPE_BYTES: usize = 64 * 1024;
/// W10 (OD-13): delegation cap, serialized-JSON bytes. Refused at
/// start, never truncated.
const MAX_DELEGATION_BYTES: usize = 16 * 1024;
/// W10 (OD-13): single variable value cap, serialized-JSON bytes.
const MAX_VARIABLE_VALUE_BYTES: usize = 4 * 1024;
/// W10 (OD-13): variables total cap per instance, serialized-JSON
/// bytes across all live bindings.
const MAX_VARIABLES_TOTAL_BYTES: usize = 64 * 1024;
/// W10 (OD-13): output detail cap in chars. A leaf detail longer
/// than this is truncated before it is persisted (and before the
/// Gate 4 secret scan — truncate first, then scan).
const MAX_OUTPUT_DETAIL_CHARS: usize = 4000;

/// Validate one step declaration. NEVER-list types are refused with
/// the rule named; unknown types are refused as unsupported.
/// `strict_keys` is true only for canonical `molecule-flow/1`
/// saves; dispatch-time validation of historical definitions and
/// legacy saves pass false (grandfathered keys).
/// Validate one step object into a `TreeNode`. Leaf steps keep the
/// Step 14 validation (NEVER list, supported action, relay
/// capability, secret scan, reference compatibility is checked by
/// the caller against the full key set). Control steps
/// (`control.condition` / `control.loop` / `control.parallel` /
/// `control.set_variable`) are validated structurally and their
/// children are validated recursively; `control.wait_approval` is
/// REFUSED here (P-C / OD-10). `depth` is the container nesting
/// depth (top-level steps are 0); it is capped at
/// `MAX_NESTING_DEPTH`.
fn validate_step(
    step: &Value,
    where_in: &str,
    strict_keys: bool,
    depth: usize,
) -> Result<TreeNode, ApiError> {
    let obj = step.as_object().ok_or_else(|| {
        ApiError::validation(format!("Workflow {where_in} step must be a JSON object"))
    })?;
    let key = obj
        .get("key")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::validation(format!("Workflow {where_in} step needs a 'key'")))?;
    if strict_keys {
        if !is_strict_step_key(key) {
            return Err(ApiError::validation(format!(
                "Workflow {where_in} step key '{key}' must match ^[A-Za-z][A-Za-z0-9_]{{0,63}}$ (canonical molecule-flow/1 definitions only; existing keys are grandfathered, not rewritten)"
            )));
        }
    } else if key.trim().is_empty() || key.len() > 128 {
        return Err(ApiError::validation(format!(
            "Workflow {where_in} step key must be 1-128 characters"
        )));
    }
    let action_type = obj.get("type").and_then(|v| v.as_str()).ok_or_else(|| {
        ApiError::validation(format!("Workflow {where_in} step '{key}' needs a 'type'"))
    })?;
    // P-C / OD-10: `control.wait_approval` is REFUSED at validation.
    // Approvals are not part of the Phase 2 interpreter; a definition
    // naming it can never be saved, so no instance can ever wait on
    // an approval the engine cannot resolve.
    if action_type == CONTROL_WAIT_APPROVAL {
        return Err(ApiError::validation(format!(
            "Workflow {where_in} step '{key}' uses '{CONTROL_WAIT_APPROVAL}', which is refused at validation (P-C / OD-10): the Automation Studio Phase 2 interpreter has no approval step; use the ITSM approval actions (itsm.change.requestApproval) instead"
        )));
    }
    // W5 (OD-20, APPROVED — PROJECT OWNER DECISION): a waiting step
    // (`wait.signal` / `wait.timer` / `wait.window`) inside the
    // compensation list is REFUSED at validation. Compensation nodes
    // have no `waiting` state — a compensation run can never pause
    // for a signal or a timer — so such a definition can never be
    // saved. `validate_control_step` passes `where_in` through to
    // its recursive `validate_step` calls, so a wait nested inside
    // a compensation control node is refused too. (The OD-20 doc
    // names the generic VALIDATION_FAILED; W5 uses the more
    // specific WAITING_COMPENSATION_PROHIBITED code — the intent,
    // refused at validation naming the step key, is preserved.)
    if where_in == "compensation" && action_type == CHECKS_VERIFY_RUN {
        // Verify loop D-V3/D-V11: a verify step may have to WAIT for
        // the final verdict (pending soak), and compensation has no
        // waiting state (OD-20) — refused at validation, like waits.
        return Err(ApiError::waiting_compensation_prohibited(format!(
            "Workflow compensation step '{key}' uses '{action_type}', which is refused at validation (OD-20): a checks.verify.run step gates on the final verdict and may wait for a pending soak, and compensation has no waiting state"
        )));
    }
    if where_in == "compensation"
        && matches!(action_type, "wait.signal" | "wait.timer" | "wait.window")
    {
        return Err(ApiError::waiting_compensation_prohibited(format!(
            "Workflow compensation step '{key}' uses '{action_type}', which is refused at validation (OD-20): compensation has no waiting state — a compensation step can never wait on a signal or a timer"
        )));
    }
    // W3 (Gate 2 NB-1): a Relay step runs at most once — its
    // default maxAttempts is 1, not the generic 3 ("maxAttempts 1
    // (the default)"). An explicit maxAttempts > 1 is refused
    // later by validate_retry_scopes; without this default every
    // Relay step that omits maxAttempts would be refused. Verify-
    // loop checks steps are the same shape (D-V3): dispatching a
    // check run is an external effect with no dedup, so a checks
    // step also defaults to — and is capped at — one attempt.
    // Waiting for a pending soak's final verdict is polling, not a
    // retry, and does not consume attempts.
    let max_attempts = obj
        .get("maxAttempts")
        .and_then(|v| v.as_i64())
        .unwrap_or_else(|| {
            if action_type == "relay.job.submit" || is_checks_run_action_type(action_type) {
                1
            } else {
                DEFAULT_MAX_ATTEMPTS
            }
        });
    if !(1..=10).contains(&max_attempts) {
        return Err(ApiError::validation(format!(
            "Workflow step '{key}' maxAttempts must be 1-10 (got {max_attempts})"
        )));
    }
    let params = obj.get("params").cloned().unwrap_or(json!({}));
    if !params.is_object() {
        return Err(ApiError::validation(format!(
            "Workflow {where_in} step '{key}' params must be a JSON object"
        )));
    }
    // Pinned catalogue action version (Phase 1): a string when
    // present; the pin is checked against the Rust-owned catalogue
    // by `validate_action_versions` (save path only — dispatch does
    // not need it, v1 has one implementation per action). Control
    // steps never pin a version (they are not catalogue actions).
    let action_version = match obj.get("actionVersion") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if s.trim().is_empty() || s.len() > 32 {
                return Err(ApiError::validation(format!(
                    "Workflow {where_in} step '{key}' actionVersion must be 1-32 characters"
                )));
            }
            Some(s.clone())
        }
        Some(_) => {
            return Err(ApiError::validation(format!(
                "Workflow {where_in} step '{key}' actionVersion must be a string"
            )))
        }
    };
    if is_control_step_type(action_type) {
        return validate_control_step(
            obj,
            where_in,
            strict_keys,
            depth,
            key,
            action_type,
            params,
            max_attempts,
            action_version,
        );
    }
    if is_never_action_type(action_type) {
        return Err(ApiError::denied(format!(
            "Workflow step '{key}' uses action type '{action_type}', which is on the workflow NEVER list (rule workflow.never-list): system:workflow must never approve, verify its own execution, read secrets, or write AAA objects"
        )));
    }
    if !is_supported_action_type(action_type) {
        return Err(ApiError::unsupported(format!(
            "Workflow step '{key}' uses unknown action type '{action_type}' (supported: {})",
            SUPPORTED_ACTION_TYPES.join(", ")
        )));
    }
    // BLOCKER-1 (Automation Studio Phase 1): step params are scanned
    // for secret material — keys AND values, recursively — before the
    // definition is persisted. The error names the field path only;
    // the suspected value is never echoed.
    crate::secret_scan::scan_json(&params, &format!("{where_in}.{key}.params"))?;
    // A `relay.job.submit` step must name its capability here, at
    // authoring time — the same rule dispatch enforces in
    // `relay::submit_for_workflow` (issue #15: the two Step 14 seeds
    // shipped with `params: {}`, passed this validation, and could
    // only fail later at dispatch). Refusing here means a workflow
    // can never be saved in a shape dispatch will refuse; the
    // dispatch check stays as defence-in-depth for instances pinned
    // to an older definition version.
    if action_type == "relay.job.submit" {
        let capability = params
            .get("capability")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if capability.is_empty() {
            return Err(ApiError::validation(format!(
                "Workflow {where_in} step '{key}' (relay.job.submit) needs a 'capability' in params (one of {})",
                crate::relay::READ_ONLY_CAPABILITIES.join(", ")
            )));
        }
        if !crate::relay::READ_ONLY_CAPABILITIES.contains(&capability) {
            return Err(ApiError::validation(format!(
                "Workflow {where_in} step '{key}' names unsupported capability '{capability}' (one of {})",
                crate::relay::READ_ONLY_CAPABILITIES.join(", ")
            )));
        }
    }
    // Verify loop D-V3/U4: a checks step's params are the attachment
    // (pack id + pinned version + parameters + targets [+ change /
    // mode]) and nothing else — validated here so a definition can
    // never be saved in a shape dispatch would refuse, and so no
    // param can smuggle a verdict write past the NEVER list.
    if is_checks_run_action_type(action_type) {
        validate_checks_step_params(key, action_type, &params)?;
    }
    // Qapp (#31): params are a closed whitelist {qappId, version,
    // input}; $secretRef anywhere in them is refused at save
    // (Qapps never receive secrets — dispatch refuses again before
    // vault resolution, so a hand-edited row cannot substitute).
    if action_type == "qapp.run" {
        if crate::qapp::contains_secret_ref(&params) {
            return Err(ApiError::denied(format!(
                "Workflow step '{key}' (qapp.run) contains $secretRef, which is refused: Scripts never receive secrets"
            )));
        }
        for k in params.as_object().map(|o| o.keys().collect::<Vec<_>>()).unwrap_or_default() {
            if !matches!(k.as_str(), "qappId" | "version" | "input") {
                return Err(ApiError::validation(format!(
                    "Workflow step '{key}' (qapp.run) param '{k}' is not allowed (qappId/version/input only)"
                )));
            }
        }
        match params.get("qappId") {
            Some(Value::String(v)) if !v.trim().is_empty() => {}
            _ => return Err(ApiError::validation(format!(
                "Workflow step '{key}' (qapp.run) needs a non-empty string 'qappId' (definition id or slug)"
            ))),
        }
        match params.get("version") {
            Some(Value::Number(n)) if n.as_i64().is_some_and(|v| v >= 1) => {}
            Some(Value::String(v)) if is_param_reference(v) => {}
            _ => return Err(ApiError::validation(format!(
                "Workflow step '{key}' (qapp.run) needs a pinned positive integer 'version'"
            ))),
        }
        if let Some(input) = params.get("input") {
            if !input.is_object() {
                return Err(ApiError::validation(format!(
                    "Workflow step '{key}' (qapp.run) 'input' must be a JSON object"
                )));
            }
        }
    }
    if action_type == "check.run" {
        if crate::qapp::contains_secret_ref(&params) {
            return Err(ApiError::denied(format!("Workflow step '{key}' (check.run) contains $secretRef, refused")));
        }
        for k in params.as_object().map(|o| o.keys().collect::<Vec<_>>()).unwrap_or_default() {
            if !matches!(k.as_str(), "checkId" | "version" | "target" | "baseline" | "phase") {
                return Err(ApiError::validation(format!("Workflow step '{key}' (check.run) param '{k}' not allowed (checkId/version/target/baseline/phase)")));
            }
        }
        match params.get("checkId") {
            Some(Value::String(v)) if !v.trim().is_empty() => {}
            _ => return Err(ApiError::validation(format!("Workflow step '{key}' (check.run) needs checkId"))),
        }
        match params.get("version") {
            Some(Value::Number(n)) if n.as_i64().is_some_and(|v| v >= 1) => {}
            Some(Value::String(v)) if is_param_reference(v) => {}
            _ => return Err(ApiError::validation(format!("Workflow step '{key}' (check.run) needs pinned version"))),
        }
    }
    if action_type == "git.read" {
        if crate::qapp::contains_secret_ref(&params) {
            return Err(ApiError::denied(format!("Workflow step '{key}' (git.read) contains $secretRef, refused")));
        }
        for k in params.as_object().map(|o| o.keys().collect::<Vec<_>>()).unwrap_or_default() {
            if !matches!(k.as_str(), "repo" | "commit" | "path") {
                return Err(ApiError::validation(format!(
                    "Workflow step '{key}' (git.read) param '{k}' not allowed (repo/commit/path)"
                )));
            }
        }
        for k in ["repo", "path"] {
            match params.get(k) {
                Some(Value::String(v)) if !v.trim().is_empty() => {}
                _ => return Err(ApiError::validation(format!(
                    "Workflow step '{key}' (git.read) needs non-empty string '{k}'"
                ))),
            }
        }
        match params.get("commit") {
            Some(Value::String(v)) if crate::git::valid_full_sha(v) || is_param_reference(v) => {}
            _ => return Err(ApiError::validation(format!(
                "Workflow step '{key}' (git.read) needs a pinned full commit sha (40 hex); floating refs refused"
            ))),
        }
    }
    Ok(TreeNode {
        key: key.to_string(),
        action_type: action_type.to_string(),
        params,
        max_attempts,
        action_version,
        condition: None,
        then_nodes: Vec::new(),
        else_nodes: Vec::new(),
        loop_items: None,
        loop_count: None,
        loop_body: Vec::new(),
        branches: Vec::new(),
        fail_fast: true,
        var_name: None,
        var_value: None,
    })
}

/// True when a step-param string is a runtime reference
/// (`$input.…` / `{{…}}`) whose concrete value is only known at
/// dispatch; save-time shape checks accept it and dispatch
/// re-validates the resolved value through the checks engine.
fn is_param_reference(value: &str) -> bool {
    value.starts_with("$input.") || value.contains("{{")
}

/// Validate a verify-loop checks step's params at definition-save
/// time (D-V3/U4). The step params ARE the attachment — the
/// definition version is authoritative for execution — so they are
/// a closed whitelist: `packId`, `packVersion` (pinned),
/// `parameters`, `targetCiId`/`targetCiIds`, `changeId`, `mode`
/// (verify only), `pollIntervalSeconds`. Any other key is refused,
/// in particular anything that would write verification state or
/// supply a verdict (`verdict`, `verificationState`,
/// `checkPostVerdict`, `checkFinalVerdict`, `results`, …): the
/// workflow is request-and-observe only and the checks engine is
/// the sole verdict authority (rule `workflow.checks.request-and-observe`).
fn validate_checks_step_params(
    key: &str,
    action_type: &str,
    params: &Value,
) -> Result<(), ApiError> {
    let obj = params.as_object().ok_or_else(|| {
        ApiError::validation(format!(
            "Workflow step '{key}' ({action_type}) params must be a JSON object"
        ))
    })?;
    const ALLOWED: &[&str] = &[
        "packId",
        "packVersion",
        "parameters",
        "targetCiId",
        "targetCiIds",
        "changeId",
        "mode",
        "pollIntervalSeconds",
    ];
    for name in obj.keys() {
        if !ALLOWED.contains(&name.as_str()) {
            return Err(ApiError::denied(format!(
                "Workflow step '{key}' ({action_type}) param '{name}' is refused (rule workflow.checks.request-and-observe): a checks step may only name packId/packVersion/parameters/targetCiIds/changeId/mode/pollIntervalSeconds — it dispatches a run and observes the checks engine's verdict, it never writes verification state or supplies a verdict"
            )));
        }
    }
    let pack_id = obj.get("packId").and_then(|v| v.as_str()).unwrap_or("");
    if pack_id.trim().is_empty() {
        return Err(ApiError::validation(format!(
            "Workflow step '{key}' ({action_type}) needs a 'packId' in params (the attached check pack; the definition version is authoritative for the attachment)"
        )));
    }
    match obj.get("packVersion") {
        None | Some(Value::Null) => {}
        Some(Value::Number(n)) if n.as_i64().is_some_and(|v| v >= 1) => {}
        Some(Value::String(v)) if is_param_reference(v) => {}
        Some(_) => {
            return Err(ApiError::validation(format!(
                "Workflow step '{key}' ({action_type}) packVersion must be a positive integer (the pinned pack version; a workflow never silently switches to a newer version)"
            )))
        }
    }
    if let Some(parameters) = obj.get("parameters") {
        if !parameters.is_object() {
            return Err(ApiError::validation(format!(
                "Workflow step '{key}' ({action_type}) parameters must be a JSON object"
            )));
        }
    }
    // Targets: targetCiId and/or targetCiIds (1–20, the Step 16 cap
    // the checks engine also enforces), or one runtime reference
    // resolving to the list.
    let mut target_count = 0usize;
    let mut has_target_reference = false;
    if let Some(target) = obj.get("targetCiId") {
        match target.as_str() {
            Some(t) if !t.trim().is_empty() => target_count += 1,
            _ => {
                return Err(ApiError::validation(format!(
                    "Workflow step '{key}' ({action_type}) targetCiId must be a non-empty string"
                )))
            }
        }
    }
    match obj.get("targetCiIds") {
        None | Some(Value::Null) => {}
        Some(Value::String(v)) if is_param_reference(v) => has_target_reference = true,
        Some(Value::Array(items)) => {
            if items
                .iter()
                .any(|t| t.as_str().is_none_or(|s| s.trim().is_empty()))
            {
                return Err(ApiError::validation(format!(
                    "Workflow step '{key}' ({action_type}) targetCiIds must be non-empty CI id strings"
                )));
            }
            target_count += items.len();
        }
        Some(_) => {
            return Err(ApiError::validation(format!(
            "Workflow step '{key}' ({action_type}) targetCiIds must be an array of CI id strings"
        )))
        }
    }
    if target_count == 0 && !has_target_reference {
        return Err(ApiError::validation(format!(
            "Workflow step '{key}' ({action_type}) needs targetCiIds (or targetCiId) in params: the attachment names its targets"
        )));
    }
    if target_count > 20 {
        return Err(ApiError::validation(format!(
            "Workflow step '{key}' ({action_type}) names {target_count} targets, over the 20-target cap"
        )));
    }
    if let Some(change_id) = obj.get("changeId") {
        if change_id.as_str().is_none_or(|s| s.trim().is_empty()) {
            return Err(ApiError::validation(format!(
                "Workflow step '{key}' ({action_type}) changeId must be a non-empty string"
            )));
        }
    }
    // Mode (D-V13/V2): verify steps only. `device-health` must not
    // name a change; `change-linked` is accepted here with the
    // change identified at dispatch (params, trigger aggregate, or
    // delegation) and refused there if none is identifiable.
    match (action_type, obj.get("mode")) {
        (CHECKS_PRECHECK_RUN, Some(_)) => {
            return Err(ApiError::validation(format!(
                "Workflow step '{key}' ({action_type}) must not set 'mode' (mode is a checks.verify.run param: 'change-linked' or 'device-health')"
            )))
        }
        (_, None) | (_, Some(Value::Null)) => {}
        (_, Some(Value::String(mode))) if mode == "change-linked" => {}
        (_, Some(Value::String(mode))) if mode == "device-health" => {
            if obj.get("changeId").is_some() {
                return Err(ApiError::validation(format!(
                    "Workflow step '{key}' ({action_type}) mode 'device-health' must not name a changeId: a device-health run never writes any change's verification state (use mode 'change-linked' for change verification)"
                )));
            }
        }
        (_, Some(Value::String(mode))) if is_param_reference(mode) => {}
        _ => {
            return Err(ApiError::validation(format!(
                "Workflow step '{key}' ({action_type}) mode must be 'change-linked' or 'device-health'"
            )))
        }
    }
    if let Some(poll) = obj.get("pollIntervalSeconds") {
        if poll.as_i64().is_none_or(|v| !(5..=3600).contains(&v)) {
            return Err(ApiError::validation(format!(
                "Workflow step '{key}' ({action_type}) pollIntervalSeconds must be an integer 5-3600"
            )));
        }
    }
    Ok(())
}

/// Validate a control step (`control.condition` / `control.loop` /
/// `control.parallel` / `control.set_variable`) and its children.
/// Children are validated recursively at `depth + 1`; the nesting
/// cap is enforced here. The control's own value-bearing fields
/// (condition, loop items, variable value) are secret-scanned;
/// nested children are scanned by their own recursive calls.
#[allow(clippy::too_many_arguments)]
fn validate_control_step(
    obj: &serde_json::Map<String, Value>,
    where_in: &str,
    strict_keys: bool,
    depth: usize,
    key: &str,
    action_type: &str,
    params: Value,
    max_attempts: i64,
    action_version: Option<String>,
) -> Result<TreeNode, ApiError> {
    // W12: the cap is on control CONTAINERS (condition/loop/
    // parallel); control.set_variable is a leaf and does not
    // consume a nesting level.
    if action_type != CONTROL_SET_VARIABLE && depth >= MAX_NESTING_DEPTH {
        return Err(ApiError::validation(format!(
            "Workflow {where_in} step '{key}' exceeds the maximum control nesting depth of {MAX_NESTING_DEPTH}"
        )));
    }
    if action_version.is_some() {
        return Err(ApiError::validation(format!(
            "Workflow {where_in} step '{key}' ({action_type}) must not pin an actionVersion (control steps are not catalogue actions)"
        )));
    }
    // Secret scan over the control step's VALUE-bearing fields
    // only (condition values, loop items, variable values) — NOT
    // the whole step object: the step's own `key` field is literally
    // named "key", which the secret scanner (correctly) treats as a
    // secret-named field. Nested children are scanned by their own
    // recursive `validate_step` calls.
    match action_type {
        CONTROL_CONDITION => {
            if let Some(condition) = obj.get("condition") {
                crate::secret_scan::scan_json(condition, &format!("{where_in}.{key}.condition"))?;
            }
        }
        CONTROL_LOOP => {
            if let Some(items) = obj.get("items") {
                crate::secret_scan::scan_json(items, &format!("{where_in}.{key}.items"))?;
            }
        }
        CONTROL_SET_VARIABLE => {
            crate::secret_scan::scan_json(&params, &format!("{where_in}.{key}.params"))?;
        }
        _ => {}
    }
    let mut node = TreeNode {
        key: key.to_string(),
        action_type: action_type.to_string(),
        params,
        max_attempts,
        action_version,
        condition: None,
        then_nodes: Vec::new(),
        else_nodes: Vec::new(),
        loop_items: None,
        loop_count: None,
        loop_body: Vec::new(),
        branches: Vec::new(),
        fail_fast: true,
        var_name: None,
        var_value: None,
    };
    match action_type {
        CONTROL_CONDITION => {
            let condition = obj.get("condition").cloned().ok_or_else(|| {
                ApiError::validation(format!(
                    "Workflow {where_in} step '{key}' (control.condition) needs a 'condition' object"
                ))
            })?;
            validate_workflow_condition(&condition, &format!("{where_in}.{key}.condition"))?;
            node.condition = Some(condition);
            let then_arr = obj
                .get("then")
                .and_then(|v| v.as_array())
                .ok_or_else(|| {
                    ApiError::validation(format!(
                        "Workflow {where_in} step '{key}' (control.condition) needs a 'then' array of steps"
                    ))
                })?;
            for child in then_arr {
                node.then_nodes
                    .push(validate_step(child, where_in, strict_keys, depth + 1)?);
            }
            if let Some(else_arr) = obj.get("else") {
                let else_arr = else_arr.as_array().ok_or_else(|| {
                    ApiError::validation(format!(
                        "Workflow {where_in} step '{key}' (control.condition) 'else' must be an array of steps"
                    ))
                })?;
                for child in else_arr {
                    node.else_nodes
                        .push(validate_step(child, where_in, strict_keys, depth + 1)?);
                }
            }
        }
        CONTROL_LOOP => {
            let items = obj.get("items").cloned();
            let count = obj.get("count").and_then(|v| v.as_i64());
            match (items.as_ref(), count) {
                (Some(_), Some(_)) => {
                    return Err(ApiError::validation(format!(
                        "Workflow {where_in} step '{key}' (control.loop) needs exactly one of 'items' or 'count', not both"
                    )));
                }
                (None, None) => {
                    return Err(ApiError::validation(format!(
                        "Workflow {where_in} step '{key}' (control.loop) needs exactly one of 'items' (an expression string or literal array) or 'count' (0-{MAX_LOOP_ITERATIONS})"
                    )));
                }
                (Some(Value::Array(arr)), None) => {
                    if arr.len() as i64 > MAX_LOOP_ITERATIONS {
                        return Err(ApiError::validation(format!(
                            "Workflow {where_in} step '{key}' (control.loop) literal items exceed the {MAX_LOOP_ITERATIONS}-iteration cap ({} items)",
                            arr.len()
                        )));
                    }
                    node.loop_items = items;
                }
                (Some(Value::String(_)), None) => {
                    node.loop_items = items;
                }
                (Some(_), None) => {
                    return Err(ApiError::validation(format!(
                        "Workflow {where_in} step '{key}' (control.loop) 'items' must be an expression string or a literal array"
                    )));
                }
                (None, Some(c)) => {
                    if !(0..=MAX_LOOP_ITERATIONS).contains(&c) {
                        return Err(ApiError::validation(format!(
                            "Workflow {where_in} step '{key}' (control.loop) 'count' must be 0-{MAX_LOOP_ITERATIONS} (got {c})"
                        )));
                    }
                    node.loop_count = Some(c);
                }
            }
            let body_arr = obj.get("body").and_then(|v| v.as_array()).ok_or_else(|| {
                ApiError::validation(format!(
                    "Workflow {where_in} step '{key}' (control.loop) needs a 'body' array of steps"
                ))
            })?;
            for child in body_arr {
                node.loop_body
                    .push(validate_step(child, where_in, strict_keys, depth + 1)?);
            }
        }
        CONTROL_PARALLEL => {
            let branches_arr = obj
                .get("branches")
                .and_then(|v| v.as_array())
                .ok_or_else(|| {
                    ApiError::validation(format!(
                        "Workflow {where_in} step '{key}' (control.parallel) needs a 'branches' array of {{key, steps}} objects"
                    ))
                })?;
            if branches_arr.is_empty() {
                return Err(ApiError::validation(format!(
                    "Workflow {where_in} step '{key}' (control.parallel) needs at least one branch"
                )));
            }
            if branches_arr.len() > MAX_PARALLEL_BRANCHES {
                return Err(ApiError::validation(format!(
                    "Workflow {where_in} step '{key}' (control.parallel) exceeds the {MAX_PARALLEL_BRANCHES}-branch cap ({} branches)",
                    branches_arr.len()
                )));
            }
            node.fail_fast = obj
                .get("failFast")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let mut branch_keys: Vec<String> = Vec::new();
            for branch in branches_arr {
                let bobj = branch.as_object().ok_or_else(|| {
                    ApiError::validation(format!(
                        "Workflow {where_in} step '{key}' (control.parallel) each branch must be an object {{key, steps}}"
                    ))
                })?;
                let bkey = bobj
                    .get("key")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        ApiError::validation(format!(
                            "Workflow {where_in} step '{key}' (control.parallel) each branch needs a 'key'"
                        ))
                    })?;
                if bkey.trim().is_empty() || bkey.len() > 128 {
                    return Err(ApiError::validation(format!(
                        "Workflow {where_in} step '{key}' (control.parallel) branch key must be 1-128 characters"
                    )));
                }
                if branch_keys.contains(&bkey.to_string()) {
                    return Err(ApiError::validation(format!(
                        "Workflow {where_in} step '{key}' (control.parallel) duplicate branch key '{bkey}'"
                    )));
                }
                branch_keys.push(bkey.to_string());
                let bsteps = bobj
                    .get("steps")
                    .and_then(|v| v.as_array())
                    .ok_or_else(|| {
                        ApiError::validation(format!(
                            "Workflow {where_in} step '{key}' (control.parallel) branch '{bkey}' needs a 'steps' array"
                        ))
                    })?;
                let mut nodes = Vec::new();
                for child in bsteps {
                    nodes.push(validate_step(child, where_in, strict_keys, depth + 1)?);
                }
                node.branches.push((bkey.to_string(), nodes));
            }
        }
        CONTROL_SET_VARIABLE => {
            let name = node
                .params
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    ApiError::validation(format!(
                        "Workflow {where_in} step '{key}' (control.set_variable) needs 'name' in params"
                    ))
                })?;
            // Accept `vars.<name>` or the bare name; the variable is
            // always addressed as `vars.<bare>`.
            let bare = name.strip_prefix("vars.").unwrap_or(name);
            if bare.is_empty()
                || !bare.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                || !bare
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_alphabetic() || c == '_')
                    .unwrap_or(false)
            {
                return Err(ApiError::validation(format!(
                    "Workflow {where_in} step '{key}' (control.set_variable) variable name '{name}' must be a valid identifier (optionally prefixed with 'vars.')"
                )));
            }
            if node.params.get("value").is_none() {
                return Err(ApiError::validation(format!(
                    "Workflow {where_in} step '{key}' (control.set_variable) needs 'value' in params"
                )));
            }
            node.var_name = Some(bare.to_string());
            node.var_value = Some(node.params.get("value").cloned().unwrap_or(Value::Null));
        }
        _ => unreachable!("is_control_step_type guards this match"),
    }
    Ok(node)
}

/// Nesting depth of a condition: a leaf is depth 1; each
/// `all`/`any`/`not` level adds one. Used by the Gate 4 §2.3 depth
/// cap (`MAX_CONDITION_DEPTH`).
fn condition_depth(cond: &Value) -> usize {
    let Some(obj) = cond.as_object() else {
        return 1;
    };
    if let Some(all) = obj.get("all").and_then(|v| v.as_array()) {
        return 1 + all.iter().map(condition_depth).max().unwrap_or(0);
    }
    if let Some(any) = obj.get("any").and_then(|v| v.as_array()) {
        return 1 + any.iter().map(condition_depth).max().unwrap_or(0);
    }
    if let Some(not) = obj.get("not") {
        return 1 + condition_depth(not);
    }
    1
}

/// Validate a `control.condition` condition object. A condition is
/// either a leaf `{field, op, value}` (value required except for
/// `exists`, `missing`, `is_empty`, `is_true`, `is_false`), or a
/// compound `{all: [...]}`, `{any: [...]}`, or `{not: {...}}`. Field
/// paths must name one of the workflow namespaces: `trigger.*`,
/// `inputs.*`, `vars.*`, `steps.<key>.*`, `run.*`, `error.*`.
/// Operators are the 16 supported in v1 (Gate 4 §2.2): the 9 shared
/// with the event evaluator plus the 7 new workflow operators
/// (`not_in`, `missing`, `is_empty`, `is_true`, `is_false`,
/// `starts_with`, `ends_with`). `matches` and `changed` are refused
/// with a distinct unsupported-in-v1 error (deferred to v1.1,
/// G4-OD-1/G4-OD-3). Gate 4 §2.3 limits apply: serialized condition
/// over `MAX_EXPRESSION_CHARS` characters is refused with
/// `EXPRESSION_TOO_LARGE`; nesting over `MAX_CONDITION_DEPTH` levels
/// is refused with `EXPRESSION_TOO_DEEP`.
fn validate_workflow_condition(cond: &Value, where_in: &str) -> Result<(), ApiError> {
    const CONDITION_OPS: &[&str] = &[
        "==",
        "!=",
        "<",
        "<=",
        ">",
        ">=",
        "in",
        "contains",
        "exists",
        "not_in",
        "missing",
        "is_empty",
        "is_true",
        "is_false",
        "starts_with",
        "ends_with",
    ];
    if serde_json::to_string(cond)
        .map(|s| s.len())
        .unwrap_or(usize::MAX)
        > MAX_EXPRESSION_CHARS
    {
        return Err(ApiError::validation(format!(
            "Workflow condition at {where_in} exceeds the {MAX_EXPRESSION_CHARS}-character expression limit (EXPRESSION_TOO_LARGE)"
        )));
    }
    if condition_depth(cond) > MAX_CONDITION_DEPTH {
        return Err(ApiError::validation(format!(
            "Workflow condition at {where_in} exceeds the {MAX_CONDITION_DEPTH}-level nesting limit (EXPRESSION_TOO_DEEP)"
        )));
    }
    let obj = cond.as_object().ok_or_else(|| {
        ApiError::validation(format!(
            "Workflow condition at {where_in} must be a JSON object"
        ))
    })?;
    if let Some(all) = obj.get("all") {
        let arr = all.as_array().ok_or_else(|| {
            ApiError::validation(format!(
                "Workflow condition at {where_in} 'all' must be an array of conditions"
            ))
        })?;
        if arr.is_empty() {
            return Err(ApiError::validation(format!(
                "Workflow condition at {where_in} 'all' must not be empty"
            )));
        }
        for (i, c) in arr.iter().enumerate() {
            validate_workflow_condition(c, &format!("{where_in}.all[{i}]"))?;
        }
        return Ok(());
    }
    if let Some(any) = obj.get("any") {
        let arr = any.as_array().ok_or_else(|| {
            ApiError::validation(format!(
                "Workflow condition at {where_in} 'any' must be an array of conditions"
            ))
        })?;
        if arr.is_empty() {
            return Err(ApiError::validation(format!(
                "Workflow condition at {where_in} 'any' must not be empty"
            )));
        }
        for (i, c) in arr.iter().enumerate() {
            validate_workflow_condition(c, &format!("{where_in}.any[{i}]"))?;
        }
        return Ok(());
    }
    if let Some(not) = obj.get("not") {
        validate_workflow_condition(not, &format!("{where_in}.not"))?;
        return Ok(());
    }
    let field = obj.get("field").and_then(|v| v.as_str()).ok_or_else(|| {
        ApiError::validation(format!(
            "Workflow condition at {where_in} needs a 'field' (trigger.* / inputs.* / vars.* / steps.<key>.* / run.* / error.*)"
        ))
    })?;
    let first = field.split('.').next().unwrap_or("");
    if !matches!(
        first,
        "trigger" | "inputs" | "vars" | "steps" | "run" | "error"
    ) {
        return Err(ApiError::validation(format!(
            "Workflow condition at {where_in} field '{field}' must start with one of trigger.* / inputs.* / vars.* / steps.<key>.* / run.* / error.*"
        )));
    }
    let op = obj.get("op").and_then(|v| v.as_str()).ok_or_else(|| {
        ApiError::validation(format!(
            "Workflow condition at {where_in} needs an 'op' (one of {})",
            CONDITION_OPS.join(", ")
        ))
    })?;
    if op == "matches" {
        return Err(ApiError::validation(format!(
            "Workflow condition at {where_in} op 'matches' is not supported in v1 (regex operator deferred to v1.1, G4-OD-1)"
        )));
    }
    if op == "changed" {
        return Err(ApiError::validation(format!(
            "Workflow condition at {where_in} op 'changed' is not supported in v1 (deferred to v1.1, G4-OD-3: no stored previous value exists)"
        )));
    }
    if !CONDITION_OPS.contains(&op) {
        return Err(ApiError::validation(format!(
            "Workflow condition at {where_in} op '{op}' is not supported (one of {})",
            CONDITION_OPS.join(", ")
        )));
    }
    if !matches!(
        op,
        "exists" | "missing" | "is_empty" | "is_true" | "is_false"
    ) && !obj.contains_key("value")
    {
        return Err(ApiError::validation(format!(
            "Workflow condition at {where_in} op '{op}' needs a 'value'"
        )));
    }
    if (op == "in" || op == "not_in") && !obj.get("value").map(|v| v.is_array()).unwrap_or(false) {
        return Err(ApiError::validation(format!(
            "Workflow condition at {where_in} op '{op}' needs an array 'value'"
        )));
    }
    if op == "exists" || op == "missing" {
        if let Some(v) = obj.get("value") {
            if !v.is_boolean() {
                return Err(ApiError::validation(format!(
                    "Workflow condition at {where_in} op '{op}' takes an optional boolean 'value' (default true)"
                )));
            }
        }
    }
    Ok(())
}

/// Validate a `steps_json` value (bare array, or
/// `{steps: [...], compensation: [...]}`) and return both lists as
/// definition trees. Duplicate step keys across steps+compensation
/// — including keys nested inside control children — are refused:
/// every key in the whole tree must be unique, so
/// `{{steps.<key>}}` references stay unambiguous. The step cap
/// counts every node in the tree (control containers included).
/// `strict_keys` is true only for canonical `molecule-flow/1`
/// saves: the envelope (format + schemaVersion) is then required,
/// keys must be strict, and the definition size/step caps apply.
/// Dispatch-time and legacy validation pass false.
fn validate_steps(
    steps_json: &Value,
    strict_keys: bool,
) -> Result<(Vec<TreeNode>, Vec<TreeNode>), ApiError> {
    if steps_json.to_string().len() > MAX_DEFINITION_BYTES {
        return Err(ApiError::validation(format!(
            "Workflow definition exceeds the {MAX_DEFINITION_BYTES}-byte size limit"
        )));
    }
    let (steps_v, comp_v) = match steps_json {
        Value::Array(_) => (steps_json.clone(), json!([])),
        Value::Object(map) => {
            if strict_keys {
                // Canonical envelope required (format + schemaVersion);
                // catalogueVersion/description/inputs/variables/outputs
                // are validated when present.
                match map.get("format") {
                    Some(Value::String(f)) if f == CANONICAL_FORMAT => {}
                    Some(Value::String(other)) => {
                        return Err(ApiError::validation(format!(
                            "Workflow definition format '{other}' is not supported (expected '{CANONICAL_FORMAT}')"
                        )))
                    }
                    Some(_) => {
                        return Err(ApiError::validation(
                            "Workflow definition format must be the string 'molecule-flow/1'",
                        ))
                    }
                    None => {
                        return Err(ApiError::validation(
                            "Canonical workflow definition needs 'format': 'molecule-flow/1'",
                        ))
                    }
                }
                match map.get("schemaVersion").and_then(|v| v.as_i64()) {
                    Some(CANONICAL_SCHEMA_VERSION) => {}
                    Some(other) => {
                        return Err(ApiError::validation(format!(
                            "Workflow definition schemaVersion {other} is not supported (expected {CANONICAL_SCHEMA_VERSION})"
                        )))
                    }
                    None => {
                        return Err(ApiError::validation(
                            "Canonical workflow definition needs 'schemaVersion': 1",
                        ))
                    }
                }
                if let Some(cv) = map.get("catalogueVersion") {
                    match cv.as_i64() {
                        Some(v) if v >= 1 => {}
                        _ => {
                            return Err(ApiError::validation(
                                "Workflow definition catalogueVersion must be a positive integer",
                            ))
                        }
                    }
                }
                if let Some(d) = map.get("description") {
                    match d.as_str() {
                        Some(s) if s.len() <= 1024 => {}
                        Some(_) => {
                            return Err(ApiError::validation(
                                "Workflow definition description must be at most 1024 characters",
                            ))
                        }
                        None => {
                            return Err(ApiError::validation(
                                "Workflow definition description must be a string",
                            ))
                        }
                    }
                }
                for field in ["inputs", "variables", "outputs"] {
                    if let Some(v) = map.get(field) {
                        if !v.is_object() {
                            return Err(ApiError::validation(format!(
                                "Workflow definition '{field}' must be a JSON object"
                            )));
                        }
                        // Envelope data is persisted with the
                        // definition: scan it for secret material too.
                        crate::secret_scan::scan_json(v, field)?;
                    }
                }
                if let Some(d) = map.get("description") {
                    crate::secret_scan::scan_json(d, "description")?;
                }
            }
            (
                map.get("steps").cloned().unwrap_or(json!([])),
                map.get("compensation").cloned().unwrap_or(json!([])),
            )
        }
        _ => return Err(ApiError::validation(
            "Workflow steps must be a JSON array or an object {steps: [...], compensation: [...]}",
        )),
    };
    let steps_arr = steps_v
        .as_array()
        .ok_or_else(|| ApiError::validation("Workflow 'steps' must be a JSON array"))?;
    let comp_arr = comp_v
        .as_array()
        .ok_or_else(|| ApiError::validation("Workflow 'compensation' must be a JSON array"))?;
    let mut steps = Vec::new();
    for s in steps_arr {
        steps.push(validate_step(s, "steps", strict_keys, 0)?);
    }
    let mut comp = Vec::new();
    for s in comp_arr {
        comp.push(validate_step(s, "compensation", strict_keys, 0)?);
    }
    // Step cap counts every node in the tree (control containers
    // included), not just top-level steps.
    let total_nodes: usize = steps
        .iter()
        .chain(comp.iter())
        .map(|n| {
            let mut keys = Vec::new();
            n.all_keys(&mut keys);
            keys.len()
        })
        .sum();
    if total_nodes > MAX_DEFINITION_STEPS {
        return Err(ApiError::validation(format!(
            "Workflow definition exceeds the {MAX_DEFINITION_STEPS}-step limit (steps + compensation, including nested control children)"
        )));
    }
    // Global key uniqueness across the whole tree (steps +
    // compensation, including nested children): a key may appear
    // exactly once, so `{{steps.<key>}}` references are unambiguous
    // and a loop body key is never shadowed by another iteration.
    let mut seen: Vec<String> = Vec::new();
    for n in steps.iter().chain(comp.iter()) {
        let mut keys = Vec::new();
        n.all_keys(&mut keys);
        for k in keys {
            if seen.contains(&k) {
                return Err(ApiError::validation(format!(
                    "Duplicate workflow step key '{k}' (keys must be unique across steps and compensation, including nested control children)"
                )));
            }
            seen.push(k);
        }
    }
    // Reference compatibility (D-2): every `{{steps.<key>.output}}`
    // / `{{steps.<key>.item}}` reference must name a step key that
    // exists in this definition. Other namespaces (trigger.*,
    // inputs.*, vars.*, run.*, error.*) are data references that
    // cannot be checked at save time and are left alone. Control
    // nodes are checked over their whole reconstructed JSON, so
    // references in conditions, loop items, variable values and
    // nested leaf params are all covered.
    for n in steps.iter().chain(comp.iter()) {
        let node_json = n.to_json();
        for referenced in step_reference_keys(&node_json) {
            if !seen.contains(&referenced) {
                return Err(ApiError::validation(format!(
                    "Workflow step '{}' references unknown step '{{{{steps.{referenced}.output}}}}' (no step with key '{referenced}' exists in this definition)",
                    n.key
                )));
            }
        }
    }
    // Verify loop U4: a checks.verify.run step must never be placed
    // before the apply step when the apply step is identifiable in
    // this definition (a relay.job.submit step). Leaf order is the
    // flattened author order (control children in place); a verify
    // step that precedes the first apply step would verify a change
    // that has not been applied yet. With no identifiable apply
    // step the placement cannot be judged here — dispatch still
    // requires an identifiable change for mode 'change-linked'.
    {
        let mut leaves: Vec<StepDef> = Vec::new();
        for n in &steps {
            n.flatten_leaves(&mut leaves);
        }
        if let Some(apply_at) = leaves
            .iter()
            .position(|l| l.action_type == "relay.job.submit")
        {
            if let Some(verify) = leaves[..apply_at]
                .iter()
                .find(|l| l.action_type == CHECKS_VERIFY_RUN)
            {
                return Err(ApiError::validation(format!(
                    "Workflow step '{}' (checks.verify.run) is placed before the apply step '{}' (relay.job.submit): a verify step gates on the post-change final verdict and must come after the change is applied (U4)",
                    verify.key, leaves[apply_at].key
                )));
            }
        }
    }
    Ok((steps, comp))
}

/// Collect the step keys named by `{{steps.<key>.output}}` /
/// `{{steps.<key>.item}}` references inside a JSON value, recursing
/// into objects and arrays.
/// NOTE (Phase 1): the v1 resolver (`resolve_value`) does not yet
/// substitute step-output references at dispatch — they are
/// validated now so definitions saved in v1 are already compatible
/// with the Phase 2 interpreter, which will resolve them.
fn step_reference_keys(value: &Value) -> Vec<String> {
    fn walk(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::String(s) => {
                let mut rest = s.as_str();
                while let Some(idx) = rest.find("{{steps.") {
                    let after = &rest[idx + "{{steps.".len()..];
                    let key: String = after
                        .chars()
                        .take_while(|c| *c != '.' && *c != '}' && !c.is_whitespace())
                        .collect();
                    if !key.is_empty() {
                        out.push(key);
                    }
                    rest = after;
                }
            }
            Value::Array(items) => {
                for item in items {
                    walk(item, out);
                }
            }
            Value::Object(map) => {
                for v in map.values() {
                    walk(v, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(value, &mut out);
    out.sort();
    out.dedup();
    out
}

/// Rewrite `{{steps.<old>.output}}` / `{{steps.<old>.item}}`
/// references after a step rename — the single reference-rewriting
/// chokepoint (D-2). Pure function: walks the JSON value and rewrites
/// every string that names a renamed step. Other namespaces are
/// untouched.
pub(crate) fn rewrite_step_references(
    value: &Value,
    renames: &std::collections::HashMap<String, String>,
) -> Value {
    match value {
        Value::String(s) => {
            let mut out = s.clone();
            for (old, new) in renames {
                let from = format!("{{{{steps.{old}.");
                let to = format!("{{{{steps.{new}.");
                out = out.replace(&from, &to);
            }
            Value::String(out)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| rewrite_step_references(v, renames))
                .collect(),
        ),
        Value::Object(map) => {
            let mut new_map = serde_json::Map::new();
            for (k, v) in map {
                new_map.insert(k.clone(), rewrite_step_references(v, renames));
            }
            Value::Object(new_map)
        }
        other => other.clone(),
    }
}

/// Parse an already-validated `steps_json` string. Save-time
/// validation is the authority; a stored row that fails to parse
/// here is a corrupt definition and fails closed.
/// Dispatch-time validation of historical definitions: strict keys
/// are NOT enforced (grandfathered keys), but NEVER-list,
/// secret-scan, relay-capability and reference checks still apply.
fn parse_steps_json(steps_json: &str) -> Result<(Vec<TreeNode>, Vec<TreeNode>), ApiError> {
    let v: Value = serde_json::from_str(steps_json)
        .map_err(|_| ApiError::validation("Stored workflow steps_json is not valid JSON"))?;
    validate_steps(&v, false)
}

/// One step as the renderer receives it. `actionVersion` is
/// included only when the step pins one (legacy steps omit it).
/// Control nodes serialise with their children (condition/then/else,
/// loop items/body, parallel branches, set_variable name/value).
fn step_def_json(s: &TreeNode) -> Value {
    s.to_json()
}

fn definition_json(def: &WorkflowDefinition) -> Value {
    let trigger: Value = serde_json::from_str(&def.trigger_json).unwrap_or(json!({}));
    let steps_v: Value = serde_json::from_str(&def.steps_json).unwrap_or(json!({"steps": []}));
    let (steps, comp) = validate_steps(&steps_v, false).unwrap_or_default();
    let mut out = json!({
        "id": def.id, "version": def.version, "name": def.name,
        "enabled": def.enabled,
        "schemaVersion": def.schema_version,
        "triggerEventType": trigger.get("eventType").and_then(|v| v.as_str()).unwrap_or(""),
        "condition": trigger.get("condition").cloned().unwrap_or(Value::Null),
        "steps": steps.iter().map(step_def_json).collect::<Vec<_>>(),
        "compensation": comp.iter().map(step_def_json).collect::<Vec<_>>(),
        "createdBy": def.created_by, "createdAt": def.created_at,
    });
    // Canonical rows carry their envelope: the renderer shows the
    // stored format/schema/catalogue versions and the authored
    // fields, which live on the row (created_by/created_at).
    if def.schema_version == CANONICAL_SCHEMA_VERSION {
        if let Some(obj) = out.as_object_mut() {
            obj.insert("format".to_string(), json!(CANONICAL_FORMAT));
            if let Some(cv) = steps_v.get("catalogueVersion") {
                obj.insert("catalogueVersion".to_string(), cv.clone());
            }
            for field in ["description", "inputs", "variables", "outputs"] {
                if let Some(v) = steps_v.get(field) {
                    obj.insert(field.to_string(), v.clone());
                }
            }
            obj.insert("authoredBy".to_string(), json!(def.created_by));
        }
    }
    out
}

/// Load the latest versioned workflow catalogue from SQLite
/// (Automation Studio Phase 1, migration v24). The catalogue is
/// Rust-owned data; the renderer consumes it via
/// `workflow.catalog.get` and must never duplicate these lists.
fn load_catalogue(conn: &Connection) -> Result<Value, ApiError> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT catalogue_json FROM workflow_catalogue ORDER BY version DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    let raw = raw.ok_or_else(|| {
        ApiError::unknown("Workflow catalogue is not seeded (migration v24 did not run)")
    })?;
    serde_json::from_str(&raw)
        .map_err(|_| ApiError::unknown("Stored workflow catalogue is not valid JSON"))
}

fn current_catalogue_version(conn: &Connection) -> Result<i64, ApiError> {
    let v: Option<i64> = conn
        .query_row("SELECT MAX(version) FROM workflow_catalogue", [], |r| {
            r.get(0)
        })
        .optional()
        .map_err(ApiError::from)?
        .flatten();
    v.ok_or_else(|| {
        ApiError::unknown("Workflow catalogue is not seeded (migration v24 did not run)")
    })
}

/// Check pinned action versions against the Rust-owned catalogue
/// (save path only). A pinned version the catalogue does not list
/// for that action is refused; a canonical definition whose step
/// does not pin a version is refused; a legacy step may omit the
/// pin. Control steps are skipped: they are interpreter constructs,
/// not catalogue actions, and never pin a version.
fn validate_action_versions(
    conn: &Connection,
    steps: &[TreeNode],
    comp: &[TreeNode],
    canonical: bool,
) -> Result<(), ApiError> {
    let catalogue = load_catalogue(conn)?;
    let actions = catalogue
        .get("actions")
        .and_then(|a| a.as_array())
        .ok_or_else(|| ApiError::unknown("Stored workflow catalogue has no actions array"))?;
    let mut leaves: Vec<StepDef> = Vec::new();
    for n in steps.iter().chain(comp.iter()) {
        n.flatten_leaves(&mut leaves);
    }
    for s in &leaves {
        let entry = actions
            .iter()
            .find(|a| a.get("type").and_then(|t| t.as_str()) == Some(s.action_type.as_str()));
        let Some(entry) = entry else {
            return Err(ApiError::unknown(format!(
                "Workflow step '{}' uses action type '{}', which the workflow catalogue does not list (catalogue and engine disagree — refusing rather than saving a definition the catalogue cannot describe)",
                s.key, s.action_type
            )));
        };
        let versions: Vec<&str> = entry
            .get("versions")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        match &s.action_version {
            Some(pin) => {
                if !versions.contains(&pin.as_str()) {
                    return Err(ApiError::validation(format!(
                        "Workflow step '{}' pins unknown action version '{pin}' for '{}' (known: {})",
                        s.key,
                        s.action_type,
                        versions.join(", ")
                    )));
                }
            }
            None if canonical => {
                return Err(ApiError::validation(format!(
                    "Workflow step '{}' (canonical molecule-flow/1) must pin an actionVersion for '{}' (known: {})",
                    s.key,
                    s.action_type,
                    versions.join(", ")
                )));
            }
            None => {}
        }
        // Qapp (#31): a literal qapp pin must name an existing
        // PUBLISHED version at save time (runtime-reference pins
        // are re-checked at dispatch, published-only).
        if s.action_type == "qapp.run" {
            let qapp_id = s.params.get("qappId").and_then(|v| v.as_str()).unwrap_or("");
            let version = s.params.get("version").and_then(|v| v.as_i64());
            if !is_param_reference(qapp_id) {
                if let Some(version) = version {
                    let published: Option<Option<String>> = conn
                        .query_row(
                            "SELECT v.published_at FROM qapp_definition_versions v JOIN qapp_definitions d ON d.id=v.definition_id WHERE (d.id=?1 OR d.slug=?1) AND v.version=?2",
                            rusqlite::params![qapp_id, version],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(ApiError::from)?;
                    match published {
                        None => return Err(ApiError::validation(format!(
                            "Workflow step '{}' (qapp.run) pins qapp '{qapp_id}' v{version}, which does not exist",
                            s.key
                        ))),
                        Some(None) => return Err(ApiError::validation(format!(
                            "Workflow step '{}' (qapp.run) pins qapp '{qapp_id}' v{version}, which is not published; workflows may only pin published Script versions",
                            s.key
                        ))),
                        Some(Some(_)) => {}
                    }
                }
            }
        }
    }
    Ok(())
}

/// `workflow.catalog.get` — workflow:read. Returns the versioned
/// Rust-owned catalogue: version, actions (with versions, display
/// names, categories, descriptions, input/output schemas, required
/// permissions, simulation behaviour), control steps, trigger types,
/// NEVER list, expression operators, Relay capabilities.
pub fn get_catalog(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "workflow.catalog.get", Some(PERM_WORKFLOW_READ))?;
    load_catalogue(&engine.conn)
}

// ---------------------------------------------------------------------------
// Retries + idempotency (Automation Studio Phase 2 W3, Gate 2)
// ---------------------------------------------------------------------------

/// Actions whose effects are local engine transactions only: a
/// failure proves no external effect (the local transaction rolled
/// back), so the step-level retry loop applies to them, and a
/// loop/parallel body may re-execute them safely — the ITSM state
/// machine guards each transition. Gate 2 §2.2: local-only actions
/// declare neither idempotency nor reconciliation support because
/// uncertainty is resolved by inspecting local state, not by
/// querying an external system.
fn action_is_local_only(action_type: &str) -> bool {
    matches!(
        action_type,
        "sla.evaluate"
            | "itsm.change.requestApproval"
            | "itsm.change.schedule"
            | "itsm.change.checkConflicts"
            | "itsm.change.startPrecheck"
            | "itsm.change.completePrecheck"
            // Qapp (#31): pure analysis, no external effect; each
            // attempt records its own run row.
            | "qapp.run"
    )
}

/// True when the action never dispatches an external effect, so the
/// Gate 2 §2.4 refusal rule does not apply to it: local-only
/// actions (see `action_is_local_only`) and waits, which park the
/// node — no adapter is ever called for a wait step.
fn action_never_dispatches_external_effect(action_type: &str) -> bool {
    action_is_local_only(action_type)
        || matches!(action_type, "wait.signal" | "wait.timer" | "wait.window")
}

/// The catalogue's `idempotencySupport` for one action type
/// (`"logical-operation-id"` | `"none"`; absent = `"none"`, Gate 2
/// §2.2). A definition validated against catalogue v1 (no such
/// fields) is never assumed idempotent.
fn catalogue_idempotency_support(catalogue: &Value, action_type: &str) -> &'static str {
    let support = catalogue
        .get("actions")
        .and_then(|a| a.as_array())
        .and_then(|actions| {
            actions
                .iter()
                .find(|a| a.get("type").and_then(|t| t.as_str()) == Some(action_type))
        })
        .and_then(|entry| entry.get("idempotencySupport"))
        .and_then(|v| v.as_str());
    match support {
        Some("logical-operation-id") => "logical-operation-id",
        _ => "none",
    }
}

/// True when the action's effect lives outside the engine AND the
/// adapter does not dedupe by logical operation id (Gate 2 §2.4).
/// In v1 no action declares `"logical-operation-id"` (the Relay
/// seed declares `"none"` per NB-1 Option B; every other action
/// omits the field, which also reads as `"none"`), so this is true
/// for every external-effect action: `relay.job.submit` and
/// `notification.send`.
fn action_is_external_non_idempotent(catalogue: &Value, action_type: &str) -> bool {
    !action_never_dispatches_external_effect(action_type)
        && catalogue_idempotency_support(catalogue, action_type) == "none"
}

/// Gate 2 §2.4 + G2-OD-3 dispatch defence-in-depth: refuse to
/// dispatch a non-idempotent external action in a re-execution
/// scope, or on any attempt past the first. Returns the
/// (error_code, message) refusal, or None when dispatch may
/// proceed. The cheap conditions (attempt number, node path) are
/// checked BEFORE the catalogue is loaded, so the common
/// first-dispatch top-level path never parses the catalogue.
/// `node_path` is None on the flat path (flat definitions contain
/// no control steps, so only the attempt rule can fire there).
fn dispatch_refusal_for(
    conn: &Connection,
    action_type: &str,
    step_key: &str,
    attempt_no: i64,
    node_path: Option<&str>,
) -> Result<Option<(String, String)>, ApiError> {
    let in_loop = node_path
        .map(|p| p.contains(".iterations["))
        .unwrap_or(false);
    let in_parallel = node_path.map(|p| p.contains(".branches.")).unwrap_or(false);
    // NB-1 (DECIDED, R8): only Relay is refused in a re-execution
    // scope outright — its worker has no durable dedup and its
    // effect is a device change. Verify-loop checks steps join it
    // (D-V3): dispatching a check run records a run and touches
    // devices with no dedup, so the same refusal applies (waiting
    // for a final verdict polls the recorded run; it never
    // re-dispatches). Other "none" actions (notification.send) may
    // execute once per loop iteration / parallel branch: each
    // iteration/branch is a distinct logical node, so one effect
    // per item is the intended effect, and re-execution of the same
    // node is stopped by the attempt rule below. The cheap path
    // still covers every first dispatch that is not a Relay/checks
    // step in a loop/parallel scope.
    let is_relay = action_type == "relay.job.submit" || is_checks_run_action_type(action_type);
    if attempt_no <= 1 && !(is_relay && (in_loop || in_parallel)) {
        return Ok(None);
    }
    let catalogue = load_catalogue(conn)?;
    if !action_is_external_non_idempotent(&catalogue, action_type) {
        return Ok(None);
    }
    if is_relay && in_loop {
        return Ok(Some((
            "ADAPTER_NOT_RETRYABLE_IN_LOOP".to_string(),
            format!("Workflow step '{step_key}' ({action_type}) uses a non-idempotent action (idempotencySupport 'none') inside control.loop: dispatch refused (Gate 2 §2.4, NB-1 Option B) — a loop body re-executes by construction and a non-idempotent effect inside it cannot be made safe"),
        )));
    }
    if is_relay && in_parallel {
        return Ok(Some((
            "ADAPTER_NOT_RETRYABLE_IN_PARALLEL".to_string(),
            format!("Workflow step '{step_key}' ({action_type}) uses a non-idempotent action (idempotencySupport 'none') inside control.parallel: dispatch refused (Gate 2 §2.4, NB-1 Option B) — a parallel branch re-executes by construction and a non-idempotent effect inside it cannot be made safe"),
        )));
    }
    if attempt_no > 1 {
        return Ok(Some((
            "ADAPTER_NOT_RETRYABLE".to_string(),
            format!("Workflow step '{step_key}' ({action_type}) uses a non-idempotent action (idempotencySupport 'none'): attempt {attempt_no} refused — a non-idempotent step is never auto-retried (Gate 2 §2.4)"),
        )));
    }
    Ok(None)
}

/// Gate 2 §2.4 + NB-1 validation refusal (save path): walk the
/// definition tree tracking re-execution scope and refuse
/// relay.job.submit where it cannot be made safe. Runs over steps
/// AND compensation, for canonical and legacy saves. No catalogue
/// load is needed: the only action refused here is Relay, matched
/// by action type (NB-1).
fn validate_retry_scopes(steps: &[TreeNode], comp: &[TreeNode]) -> Result<(), ApiError> {
    for n in steps.iter().chain(comp.iter()) {
        validate_retry_scopes_node(n, false, false)?;
    }
    Ok(())
}

fn validate_retry_scopes_node(
    node: &TreeNode,
    in_loop: bool,
    in_parallel: bool,
) -> Result<(), ApiError> {
    if node.is_control() {
        match node.action_type.as_str() {
            CONTROL_CONDITION => {
                for child in node.then_nodes.iter().chain(node.else_nodes.iter()) {
                    validate_retry_scopes_node(child, in_loop, in_parallel)?;
                }
            }
            CONTROL_LOOP => {
                for child in &node.loop_body {
                    validate_retry_scopes_node(child, true, in_parallel)?;
                }
            }
            CONTROL_PARALLEL => {
                for (_, bnodes) in &node.branches {
                    for child in bnodes {
                        validate_retry_scopes_node(child, in_loop, true)?;
                    }
                }
            }
            _ => {} // control.set_variable has no children
        }
        return Ok(());
    }
    // NB-1 (DECIDED, R8): relay.job.submit declares
    // idempotencySupport "none" — maxAttempts > 1 is refused
    // anywhere. Only maxAttempts 1, top level or inside
    // control.condition, is allowed for a Relay step in v1.
    // Verify-loop checks steps are capped the same way (D-V3):
    // a check run dispatch has no dedup, so it runs at most once;
    // waiting for the final verdict is polling, not a retry.
    if (node.action_type == "relay.job.submit" || is_checks_run_action_type(&node.action_type))
        && node.max_attempts > 1
    {
        return Err(ApiError::validation(format!(
            "Workflow step '{}' ({}) sets maxAttempts {}: refused (ADAPTER_NOT_RETRYABLE, Gate 2 NB-1 Option B) — the adapter declares idempotencySupport 'none', so the step runs at most once (maxAttempts 1, top level or inside control.condition only); a failed step is resolved by the operator via workflow.checkStep, never auto-retried",
            node.key, node.action_type, node.max_attempts
        )));
    }
    // NB-1 (DECIDED, R8): only relay.job.submit is refused in a
    // re-execution scope (loop iteration or parallel branch) — its
    // worker has no durable dedup and its effect is a device
    // change. Other "none" actions (notification.send) are allowed
    // once per iteration/branch: each iteration/branch is a
    // distinct logical node, so one effect per item is the intended
    // effect, and re-execution of the same node is stopped by the
    // dispatch refusal (attempt > 1), the non-retryable failure
    // flags, and the 4C attestation on manual retry. Gate 2 §2.4's
    // rationale preserves notification.send ("fire-and-forget ...
    // keeps working"), and the W2 interpreter tests use it as the
    // observable leaf in loops/parallel.
    if node.action_type == "relay.job.submit" || is_checks_run_action_type(&node.action_type) {
        if in_loop {
            return Err(ApiError::validation(format!(
                "Workflow step '{}' ({}) uses a non-idempotent action (idempotencySupport 'none') inside control.loop: refused (ADAPTER_NOT_RETRYABLE_IN_LOOP, Gate 2 §2.4, NB-1 Option B) — a loop body re-executes by construction and a non-idempotent effect inside it cannot be made safe",
                node.key, node.action_type
            )));
        }
        if in_parallel {
            return Err(ApiError::validation(format!(
                "Workflow step '{}' ({}) uses a non-idempotent action (idempotencySupport 'none') inside control.parallel: refused (ADAPTER_NOT_RETRYABLE_IN_PARALLEL, Gate 2 §2.4, NB-1 Option B) — a parallel branch re-executes by construction and a non-idempotent effect inside it cannot be made safe",
                node.key, node.action_type
            )));
        }
    }
    Ok(())
}

/// Canonical hash of a resolved step request (Gate 2 §2.3 step 8):
/// SHA-256 over the resolved params JSON. `serde_json::Value`
/// serialises maps in sorted-key order, so the same resolved
/// request always hashes the same way. A retry must present the
/// same request under the same logical operation id — a different
/// hash is refused with OPERATION_REQUEST_MISMATCH, never executed.
/// (VireoNet's retry loop re-runs the same step with the same
/// params; Molecule additionally enforces that the request did not
/// change under the stable id.)
fn request_hash(params: &Value) -> String {
    crypto::sha256_hex(&params.to_string())
}

/// True when an RFC 3339 lease timestamp is still in the future.
/// A missing or unparsable lease is not live (fail closed).
fn lease_is_live(lease_expires_at: &Option<String>) -> bool {
    lease_expires_at
        .as_deref()
        .and_then(parse_rfc3339)
        .map(|t| chrono::Utc::now() < t)
        .unwrap_or(false)
}

/// Record a terminal leaf-node failure (own tx): node row failed +
/// step_failed event, plus the audit row. `attempt_no` is the
/// attempt being recorded (the refused attempt number for the
/// request-hash and dispatch refusals, where no execution happened
/// and the row's stored attempt is left untouched). Used by the
/// request-hash refusal, the dispatch refusal, and the ordinary
/// terminal-failure arm of `exec_leaf_node`.
/// Emit `molecule.workflow.step_compensated` inside the caller's tx
/// (W5). One per compensation leaf/set_variable node that reaches a
/// terminal outcome — completed or failed. Control containers get
/// none (their completion is visible via step_completed/step_failed);
/// skipped nodes get none. Registered in v17, never emitted before
/// W5. W8: the payload carries `nodePath` (the durable exec-node
/// path, `compensation.<key>`) alongside `stepKey`, so a consumer can
/// address the compensated step the same way `node.reconciled`
/// addresses a node — the caller passes the row's `node_path`
/// (authoritative; the TreeNode itself carries only the key).
fn emit_step_compensated(
    engine: &Engine,
    inst_now: &WorkflowInstance,
    node: &TreeNode,
    node_path: &str,
    attempt: i64,
    status: &str,
    error_code: Option<&str>,
) -> Result<(), ApiError> {
    let mut payload = json!({"instanceId": inst_now.id, "definitionId": inst_now.definition_id, "definitionVersion": inst_now.definition_version, "stepKey": node.key, "nodePath": node_path, "actionType": node.action_type, "attempt": attempt, "status": status});
    if let Some(code) = error_code {
        payload["errorCode"] = json!(code);
    }
    emit_instance_event(
        engine,
        inst_now,
        "molecule.workflow.step_compensated",
        payload,
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn record_leaf_node_failed(
    engine: &Engine,
    inst_now: &WorkflowInstance,
    row: &mut ExecNode,
    node: &TreeNode,
    attempt_no: i64,
    error_code: &str,
    message: &str,
    compensation: bool,
) -> Result<OneOutcome, ApiError> {
    // W4 (OD-14 / OD-19): the outcome write is fenced and the
    // audit is inside the tx, as in the leaf Completed arm. The
    // fence depends on whether this process holds the node's lock:
    // a post-dispatch failure holds it (fenced by owner token +
    // generation); a pre-lock refusal (hash mismatch / dispatch
    // refusal) never took it, so the write is guarded on the node
    // still being `failed` instead — a concurrent transition wins
    // rather than being clobbered. Either way a fence rejection
    // rolls the tx back, is audited, and is returned — the instance
    // is not failed twice and the node is not re-executed. Note the
    // refusal does NOT consume an attempt (the row's attempt is
    // left as loaded, as before W4).
    let locked_by_us = row.locked_by.as_deref() == Some(engine.owner_token.as_str());
    let outcome = crate::itsm::in_tx(engine, |engine| {
        row.status = "failed".to_string();
        row.locked_by = None;
        row.lease_expires_at = None;
        row.error_code = Some(error_code.to_string());
        if locked_by_us {
            save_exec_node_fenced(&engine.conn, row, &engine.owner_token)?;
        } else {
            let rows = engine
                .conn
                .execute(
                    "UPDATE workflow_exec_nodes SET status = 'failed', locked_by = NULL, lease_expires_at = NULL, error_code = ?1, state_version = state_version + 1, updated_at = ?2 WHERE id = ?3 AND status = 'failed'",
                    params![error_code, now_str(), row.id],
                )
                .map_err(ApiError::from)?;
            if rows != 1 {
                return Err(ApiError::validation(format!(
                    "Workflow exec node '{}' is no longer failed; refusing the terminal write rather than clobbering it",
                    row.node_path
                )));
            }
        }
        emit_instance_event(
            engine,
            inst_now,
            "molecule.workflow.step_failed",
            json!({"instanceId": inst_now.id, "definitionId": inst_now.definition_id, "definitionVersion": inst_now.definition_version, "stepKey": node.key, "actionType": node.action_type, "attempt": attempt_no, "errorCode": error_code}),
        )?;
        // W5: in compensation mode a failed compensation leaf also
        // emits step_compensated in the same tx as the outcome.
        // W8: the row's node_path is the compensated step's address.
        if compensation {
            emit_step_compensated(
                engine,
                inst_now,
                node,
                &row.node_path,
                attempt_no,
                "failed",
                Some(error_code),
            )?;
        }
        audit_row(
            &engine.conn,
            WORKFLOW_ACTOR_ID,
            "workflow.step.failed",
            &inst_now.id,
            "failed",
            &format!(
                "step '{}' attempt {attempt_no}: {error_code}: {message}",
                node.key
            ),
        )?;
        Ok(())
    });
    if let Err(e) = outcome {
        audit_stale_fence_rejection(engine, &inst_now.id, &e);
        return Err(e);
    }
    // W5 (K7): crash point mid-compensation, after a compensation
    // leaf's outcome is recorded.
    if compensation {
        crash_point("mid-compensation");
    }
    Ok(OneOutcome::Failed {
        error_code: error_code.to_string(),
        message: message.to_string(),
    })
}

/// Record a terminal flat-step failure before dispatch (own tx for
/// the row + event), audit it, then fail the instance. Used by the
/// request-hash refusal and the dispatch refusal in
/// `advance_instance` — the step never executed, so there is no
/// backoff and no retry: the instance fails with the refusal code.
fn fail_flat_step_before_dispatch(
    engine: &Engine,
    instance: &WorkflowInstance,
    step_row_id: &str,
    step: &StepDef,
    error_code: &str,
    message: &str,
) -> Result<Value, ApiError> {
    // W4 (OD-19): audit inside the same tx as the row + event.
    crate::itsm::in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE workflow_steps SET status = 'failed', locked_by = NULL, lease_expires_at = NULL, error_code = ?1 WHERE id = ?2",
                params![error_code, step_row_id],
            )
            .map_err(ApiError::from)?;
        emit_instance_event(
            engine,
            instance,
            "molecule.workflow.step_failed",
            json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": step.key, "actionType": step.action_type, "errorCode": error_code}),
        )?;
        audit_row(
            &engine.conn,
            WORKFLOW_ACTOR_ID,
            "workflow.step.failed",
            &instance.id,
            "failed",
            &format!("step '{}': {error_code}: {message}", step.key),
        )?;
        Ok(())
    })?;
    fail_instance(engine, instance, error_code, message);
    Ok(instance_json(&load_instance(&engine.conn, &instance.id)?))
}

/// Find a leaf step's action type by key, searching a tree
/// (then/else branches, loop bodies, parallel branches) the same
/// way `find_leaf_param` does. Used by `check_step` to establish
/// which adapter a manual retry would re-execute.
fn find_leaf_action_type(nodes: &[TreeNode], key: &str) -> Option<String> {
    for node in nodes {
        if node.key == key && !node.is_control() {
            return Some(node.action_type.clone());
        }
        let children: Vec<&TreeNode> = node
            .then_nodes
            .iter()
            .chain(node.else_nodes.iter())
            .chain(node.loop_body.iter())
            .collect();
        for child in children {
            if let Some(v) = find_leaf_action_type(std::slice::from_ref(child), key) {
                return Some(v);
            }
        }
        for (_, bnodes) in &node.branches {
            if let Some(v) = find_leaf_action_type(bnodes, key) {
                return Some(v);
            }
        }
    }
    None
}

/// Build the stored `steps_json` + schema version for a
/// create/update save (Automation Studio Phase 1).
///
/// Canonical when the incoming steps object carries
/// `format: "molecule-flow/1"` or the RPC params carry a top-level
/// `format`. Canonical saves are validated strictly (envelope,
/// strict keys, pinned action versions, caps, secret scan) and
/// stored as the full envelope with `schemaVersion` 1; legacy saves
/// keep the old `{steps, compensation}` shape with schema version 0.
/// Top-level RPC fields (`description`, `inputs`, `variables`,
/// `outputs`, `catalogueVersion`) fill envelope fields the steps
/// object does not already carry.
fn build_stored_definition(
    conn: &Connection,
    params: &Value,
    steps_json: &Value,
) -> Result<(String, i64), ApiError> {
    let incoming_format = steps_json
        .get("format")
        .and_then(|v| v.as_str())
        .or_else(|| params.get("format").and_then(|v| v.as_str()));
    match incoming_format {
        Some(CANONICAL_FORMAT) => {
            // Assemble the envelope: steps-object fields win over
            // top-level RPC fields.
            let mut envelope = serde_json::Map::new();
            envelope.insert("format".to_string(), json!(CANONICAL_FORMAT));
            let schema_version = steps_json
                .get("schemaVersion")
                .and_then(|v| v.as_i64())
                .or_else(|| params.get("schemaVersion").and_then(|v| v.as_i64()))
                .unwrap_or(CANONICAL_SCHEMA_VERSION);
            envelope.insert("schemaVersion".to_string(), json!(schema_version));
            let current = current_catalogue_version(conn)?;
            let catalogue_version = steps_json
                .get("catalogueVersion")
                .and_then(|v| v.as_i64())
                .or_else(|| params.get("catalogueVersion").and_then(|v| v.as_i64()))
                .unwrap_or(current);
            if catalogue_version != current {
                return Err(ApiError::validation(format!(
                    "Workflow definition catalogueVersion {catalogue_version} is not known (current catalogue version is {current})"
                )));
            }
            envelope.insert(
                "catalogueVersion".to_string(),
                json!(catalogue_version),
            );
            for field in ["description", "inputs", "variables", "outputs"] {
                if let Some(v) = steps_json.get(field).or_else(|| params.get(field)) {
                    envelope.insert(field.to_string(), v.clone());
                }
            }
            let (steps, comp) = match steps_json {
                Value::Array(_) => (steps_json.clone(), json!([])),
                _ => (
                    steps_json.get("steps").cloned().unwrap_or(json!([])),
                    steps_json
                        .get("compensation")
                        .cloned()
                        .unwrap_or(json!([])),
                ),
            };
            envelope.insert("steps".to_string(), steps);
            envelope.insert("compensation".to_string(), comp);
            let envelope_v = Value::Object(envelope);
            let (steps, comp) = validate_steps(&envelope_v, true)?;
            validate_action_versions(conn, &steps, &comp, true)?;
            validate_retry_scopes(&steps, &comp)?;
            Ok((envelope_v.to_string(), CANONICAL_SCHEMA_VERSION))
        }
        Some(other) => Err(ApiError::validation(format!(
            "Workflow definition format '{other}' is not supported (expected '{CANONICAL_FORMAT}'; omit 'format' for a legacy definition)"
        ))),
        None => {
            let (steps, comp) = validate_steps(steps_json, false)?;
            validate_action_versions(conn, &steps, &comp, false)?;
            validate_retry_scopes(&steps, &comp)?;
            let stored = json!({
                "steps": steps.iter().map(step_def_json).collect::<Vec<_>>(),
                "compensation": comp.iter().map(step_def_json).collect::<Vec<_>>(),
            });
            Ok((stored.to_string(), 0))
        }
    }
}

/// Apply `keyRenames` ({oldKey: newKey}) to a steps JSON value:
/// rename the step keys in `steps`/`compensation` and rewrite every
/// `{{steps.<old>.output}}` reference via the single chokepoint.
/// A rename naming a key that does not exist is refused.
fn apply_key_renames(
    steps_json: &Value,
    renames: &serde_json::Map<String, Value>,
) -> Result<Value, ApiError> {
    let mut map: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for (old, new_v) in renames {
        let new = new_v.as_str().ok_or_else(|| {
            ApiError::validation(format!(
                "Workflow keyRenames value for '{old}' must be a string"
            ))
        })?;
        if old == new {
            continue;
        }
        map.insert(old.clone(), new.to_string());
    }
    if map.is_empty() {
        return Ok(steps_json.clone());
    }
    // The renamed keys must exist.
    let mut existing: Vec<String> = Vec::new();
    let mut collect = |arr: &Vec<Value>| {
        for s in arr {
            if let Some(k) = s.get("key").and_then(|v| v.as_str()) {
                existing.push(k.to_string());
            }
        }
    };
    if let Some(arr) = steps_json.as_array() {
        collect(arr);
    }
    if let Some(arr) = steps_json.get("steps").and_then(|v| v.as_array()) {
        collect(arr);
    }
    if let Some(arr) = steps_json.get("compensation").and_then(|v| v.as_array()) {
        collect(arr);
    }
    for old in map.keys() {
        if !existing.contains(old) {
            return Err(ApiError::validation(format!(
                "Workflow keyRenames names unknown step key '{old}' (no step with that key exists in this definition)"
            )));
        }
    }
    // Rename the keys, then rewrite references through the chokepoint.
    let mut out = steps_json.clone();
    let rename_in = |arr: &mut Vec<Value>| {
        for s in arr.iter_mut() {
            if let Some(obj) = s.as_object_mut() {
                if let Some(Value::String(k)) = obj.get("key") {
                    if let Some(new) = map.get(k) {
                        obj.insert("key".to_string(), json!(new));
                    }
                }
            }
        }
    };
    match &mut out {
        Value::Array(arr) => rename_in(arr),
        Value::Object(map) => {
            if let Some(Value::Array(arr)) = map.get_mut("steps") {
                rename_in(arr);
            }
            if let Some(Value::Array(arr)) = map.get_mut("compensation") {
                rename_in(arr);
            }
        }
        _ => {}
    }
    Ok(rewrite_step_references(&out, &map))
}

fn load_definition_latest(conn: &Connection, id: &str) -> Result<WorkflowDefinition, ApiError> {
    conn.query_row(
        &format!("SELECT {DEFINITION_COLS} FROM workflow_definitions WHERE id = ?1 ORDER BY version DESC LIMIT 1"),
        params![id],
        definition_from_row,
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::unknown(format!("Workflow definition not found: {id}")))
}

fn load_definition_version(
    conn: &Connection,
    id: &str,
    version: i64,
) -> Result<WorkflowDefinition, ApiError> {
    conn.query_row(
        &format!(
            "SELECT {DEFINITION_COLS} FROM workflow_definitions WHERE id = ?1 AND version = ?2"
        ),
        params![id, version],
        definition_from_row,
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| {
        ApiError::unknown(format!(
            "Workflow definition not found: {id} version {version}"
        ))
    })
}

fn load_instance(conn: &Connection, id: &str) -> Result<WorkflowInstance, ApiError> {
    conn.query_row(
        &format!("SELECT {INSTANCE_COLS} FROM workflow_instances WHERE id = ?1"),
        params![id],
        instance_from_row,
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::unknown(format!("Workflow instance not found: {id}")))
}

fn instance_json(inst: &WorkflowInstance) -> Value {
    json!({
        "id": inst.id, "definitionId": inst.definition_id,
        "definitionVersion": inst.definition_version,
        "status": inst.status, "triggerEventId": inst.trigger_event_id,
        "correlationId": inst.correlation_id,
        "aggregateType": inst.aggregate_type, "aggregateId": inst.aggregate_id,
        "currentStep": inst.current_step, "startedBy": inst.started_by,
        "authorizedBy": inst.authorized_by,
        "createdAt": inst.created_at, "updatedAt": inst.updated_at,
        "completedAt": inst.completed_at,
        "interpreterVersion": inst.interpreter_version,
        "compensationPhase": inst.compensation_phase,
        "compensationPosition": inst.compensation_position,
        "state": serde_json::from_str::<Value>(&inst.state_json).unwrap_or(json!({})),
    })
}

fn step_json(step: &WorkflowStep) -> Value {
    json!({
        "id": step.id, "instanceId": step.instance_id, "stepKey": step.step_key,
        "status": step.status, "attempt": step.attempt,
        "maxAttempts": step.max_attempts, "nextAttemptAt": step.next_attempt_at,
        "idempotencyKey": step.idempotency_key, "lockedBy": step.locked_by,
        "leaseExpiresAt": step.lease_expires_at,
        "inputRef": step.input_ref, "outputRef": step.output_ref,
        "errorCode": step.error_code,
    })
}

fn steps_of_instance(conn: &Connection, instance_id: &str) -> Result<Vec<WorkflowStep>, ApiError> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {STEP_COLS} FROM workflow_steps WHERE instance_id = ?1 ORDER BY rowid ASC"
        ))
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![instance_id], step_from_row)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(ApiError::from)?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// NEVER-list enforcement (defense in depth — dispatch time)
// ---------------------------------------------------------------------------

/// Enforce the NEVER list at step-dispatch time. A definition cannot
/// be saved with a NEVER action (§ validation above), but a
/// hand-edited definition row must not bypass it. The denial is
/// audited with the rule named (`workflow.never-list`) and the
/// attempted action; the step fails closed.
fn check_never_list(
    engine: &Engine,
    instance: &WorkflowInstance,
    action_type: &str,
) -> Result<(), ApiError> {
    if !is_never_action_type(action_type) {
        return Ok(());
    }
    let _ = engine.audit(
        WORKFLOW_ACTOR_ID,
        "workflow.never-list.denied",
        &instance.id,
        "denied",
        &format!("workflow.never-list: system:workflow refused action '{action_type}' for instance {} (definition {})", instance.id, instance.definition_id),
    );
    Err(ApiError::denied(format!(
        "workflow.never-list: system:workflow must never perform '{action_type}' (approve, verify-as-executor, read secrets, and AAA writes are denied + audited)"
    )))
}

/// The contextual NEVER rules (R2/R3) that no action type can
/// express: executing a change the workflow approved, or verifying
/// a change it executed. In Step 14 the workflow can do neither —
/// there is no approve/verify action type and `relay.job.submit`
/// refuses before any execution — so these are structural. This
/// helper is the recorded enforcement point: any future action type
/// that could approve or verify must call it first.
fn check_contextual_never(action_type: &str, instance: &WorkflowInstance) -> Result<(), ApiError> {
    // No Step 14 action type approves or verifies anything; the
    // check exists so a future action cannot silently gain that
    // power without passing through this gate.
    if matches!(
        action_type,
        "itsm.change.approve"
            | "itsm.change.decideApproval"
            | "itsm.approval.decide"
            | "itsm.change.verify"
    ) {
        return Err(ApiError::denied(format!(
            "workflow.never-list (R2/R3): system:workflow must never approve a change it may execute or verify a change it executed; action '{action_type}' is refused for instance {}",
            instance.id
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Delegated execution authorization (DECIDED W2)
// ---------------------------------------------------------------------------

/// A delegation recorded on an instance: a human executor
/// authorizes the execution phase for one specific change.
#[derive(Clone, Debug)]
struct Delegation {
    executor: String,
    change_id: String,
    expires_at: String,
}

fn load_delegation(instance: &WorkflowInstance) -> Option<Delegation> {
    let state: Value = serde_json::from_str(&instance.state_json).unwrap_or(json!({}));
    let d = state.get("delegation")?;
    Some(Delegation {
        executor: d.get("executor")?.as_str()?.to_string(),
        change_id: d.get("changeId")?.as_str()?.to_string(),
        expires_at: d.get("expiresAt")?.as_str()?.to_string(),
    })
}

/// Validate a delegation at dispatch time and return a session
/// context for the executor (their live roles/permissions, read now
/// — a revocation between grant and dispatch is honoured). FAILS
/// CLOSED on every check: missing delegation, wrong change,
/// expired delegation, unknown/suspended executor, missing
/// `itsm.change:execute` or `aaa.apply:request`, or executor is an
/// approver of the change (SoD R2). Each refusal is audited.
fn validate_delegation(
    engine: &Engine,
    instance: &WorkflowInstance,
    change_id: &str,
) -> Result<SessionCtx, ApiError> {
    let deny = |reason: &str| {
        let _ = engine.audit(
            WORKFLOW_ACTOR_ID,
            "workflow.delegation.refused",
            &instance.id,
            "denied",
            reason,
        );
        ApiError::denied(format!("Delegation refused: {reason}"))
    };
    let delegation = load_delegation(instance).ok_or_else(|| {
        deny("no delegation recorded on this instance: an eligible human executor (itsm.change:execute + aaa.apply:request) must authorize the execution phase for the change before relay.job.submit or a precheck step can run")
    })?;
    if delegation.change_id != change_id {
        return Err(deny(&format!(
            "delegation covers change '{}' but the step targets change '{change_id}' (a delegation authorizes one specific change only)",
            delegation.change_id
        )));
    }
    let now = chrono::Utc::now();
    match parse_rfc3339(&delegation.expires_at) {
        Some(exp) if now <= exp => {}
        _ => {
            return Err(deny(&format!(
                "delegation for executor '{}' expired at {} (now is {})",
                delegation.executor,
                delegation.expires_at,
                now_str()
            )))
        }
    }
    let user = engine
        .get_user(&delegation.executor)
        .map_err(ApiError::from)?
        .ok_or_else(|| {
            deny(&format!(
                "delegation executor '{}' does not exist",
                delegation.executor
            ))
        })?;
    if user.status != "active" {
        return Err(deny(&format!(
            "delegation executor '{}' is not active (status '{}'); a suspended/revoked executor cannot delegate",
            delegation.executor, user.status
        )));
    }
    let perms = engine
        .permissions_for_roles(&user.roles)
        .map_err(ApiError::from)?;
    if !perms.iter().any(|p| p == crate::itsm::PERM_CHANGE_EXECUTE) {
        return Err(deny(&format!(
            "delegation executor '{}' no longer holds {}",
            delegation.executor,
            crate::itsm::PERM_CHANGE_EXECUTE
        )));
    }
    if !perms.iter().any(|p| p == "aaa.apply:request") {
        return Err(deny(&format!(
            "delegation executor '{}' no longer holds aaa.apply:request",
            delegation.executor
        )));
    }
    // SoD R2: the executor must not be an approver of this change.
    let facts = crate::itsm::change_execution_facts(engine, change_id)?;
    if facts.approvers.iter().any(|a| a == &delegation.executor) {
        return Err(deny(&format!(
            "delegation executor '{}' approved change '{change_id}' (SoD R2: an approver cannot execute the change they approved)",
            delegation.executor
        )));
    }
    Ok(SessionCtx {
        id: format!("delegation:{}", delegation.executor),
        username: delegation.executor.clone(),
        roles: user.roles,
        permissions: perms,
        mfa_verified: true,
    })
}

/// Validate the change side of a `relay.job.submit` dispatch: the
/// change must still be in an executable state (approved/scheduled,
/// or an emergency retrospective the policy allows). Read-only —
/// this must never mutate the change (no conflict re-check write,
/// no gate side effects). FAILS CLOSED.
fn validate_relay_change_state(
    engine: &Engine,
    instance: &WorkflowInstance,
    change_id: &str,
) -> Result<(), ApiError> {
    let facts = crate::itsm::change_execution_facts(engine, change_id)?;
    let executable = matches!(facts.lifecycle_state.as_str(), "approved" | "scheduled")
        || (facts.change_type == "emergency"
            && matches!(facts.lifecycle_state.as_str(), "draft" | "pending-approval")
            && facts.allows_retrospective);
    if !executable {
        let _ = engine.audit(
            WORKFLOW_ACTOR_ID,
            "workflow.relay.refused",
            &instance.id,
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
    if facts.approval_state != "approved"
        && !(facts.change_type == "emergency" && facts.allows_retrospective)
    {
        let _ = engine.audit(
            WORKFLOW_ACTOR_ID,
            "workflow.relay.refused",
            &instance.id,
            "denied",
            &format!(
                "relay.job.submit refused: change '{change_id}' approval state is '{}' (must still be valid at execution time)",
                facts.approval_state
            ),
        );
        return Err(ApiError::validation(format!(
            "relay.job.submit refused: change '{change_id}' approval state is '{}' (approval must still be valid at execution time)",
            facts.approval_state
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Step parameter resolution
// ---------------------------------------------------------------------------

/// Resolve step parameters against the instance: `$input.<path>`
/// values come from the instance input; `{{entity.id}}`,
/// `{{trigger.event_id}}`, `{{correlation_id}}`,
/// `{{aggregate.id}}`, `{{instance.id}}` placeholders in strings
/// come from the stored trigger event / instance. Anything else is
/// passed through unchanged.
fn resolve_value(value: &Value, instance: &WorkflowInstance) -> Value {
    let state: Value = serde_json::from_str(&instance.state_json).unwrap_or(json!({}));
    let input = state.get("input").cloned().unwrap_or(json!({}));
    let trigger = state.get("triggerEvent").cloned().unwrap_or(json!({}));
    match value {
        Value::String(s) => {
            if let Some(path) = s.strip_prefix("$input.") {
                let mut cur = input.clone();
                for part in path.split('.') {
                    match cur {
                        Value::Object(ref map) => match map.get(part) {
                            Some(v) => cur = v.clone(),
                            None => return Value::Null,
                        },
                        _ => return Value::Null,
                    }
                }
                return cur;
            }
            if s.contains("{{") {
                let mut out = s.clone();
                let subs = [
                    (
                        "{{entity.id}}",
                        trigger
                            .get("entity")
                            .and_then(|e| e.get("id"))
                            .and_then(|v| v.as_str())
                            .unwrap_or(""),
                    ),
                    (
                        "{{entity.type}}",
                        trigger
                            .get("entity")
                            .and_then(|e| e.get("type"))
                            .and_then(|v| v.as_str())
                            .unwrap_or(""),
                    ),
                    (
                        "{{trigger.event_id}}",
                        trigger
                            .get("event_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or(""),
                    ),
                    (
                        "{{correlation_id}}",
                        instance.correlation_id.as_deref().unwrap_or(""),
                    ),
                    (
                        "{{aggregate.id}}",
                        instance.aggregate_id.as_deref().unwrap_or(""),
                    ),
                    ("{{instance.id}}", instance.id.as_str()),
                ];
                for (k, v) in subs {
                    out = out.replace(k, v);
                }
                return Value::String(out);
            }
            value.clone()
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| resolve_value(v, instance)).collect())
        }
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                out.insert(k.clone(), resolve_value(v, instance));
            }
            Value::Object(out)
        }
        _ => value.clone(),
    }
}

/// Resolve a step's params, then apply the `policyFrom` /
/// `resultsFrom` indirections: `{"policyFrom": "input.x"}` means
/// "take the policy object from input.x" (a static policy in a
/// definition would name deciders that may not exist; the operator
/// supplies the real policy at launch). Missing indirection targets
/// resolve to Null and the action fails honestly.
fn resolve_step_params(step: &StepDef, instance: &WorkflowInstance) -> Value {
    let mut params = resolve_value(&step.params, instance);
    if let Some(obj) = params.as_object_mut() {
        if let Some(from) = obj.remove("policyFrom").and_then(|v| match v {
            Value::String(s) => Some(s),
            _ => None,
        }) {
            let state: Value = serde_json::from_str(&instance.state_json).unwrap_or(json!({}));
            let input = state.get("input").cloned().unwrap_or(json!({}));
            let mut cur = input;
            for part in from.strip_prefix("input.").unwrap_or(&from).split('.') {
                match cur {
                    Value::Object(ref map) => match map.get(part) {
                        Some(v) => cur = v.clone(),
                        None => {
                            cur = Value::Null;
                            break;
                        }
                    },
                    _ => {
                        cur = Value::Null;
                        break;
                    }
                }
            }
            obj.insert("policy".to_string(), cur);
        }
        if let Some(from) = obj.remove("resultsFrom").and_then(|v| match v {
            Value::String(s) => Some(s),
            _ => None,
        }) {
            let state: Value = serde_json::from_str(&instance.state_json).unwrap_or(json!({}));
            let input = state.get("input").cloned().unwrap_or(json!({}));
            let mut cur = input;
            for part in from.strip_prefix("input.").unwrap_or(&from).split('.') {
                match cur {
                    Value::Object(ref map) => match map.get(part) {
                        Some(v) => cur = v.clone(),
                        None => {
                            cur = Value::Null;
                            break;
                        }
                    },
                    _ => {
                        cur = Value::Null;
                        break;
                    }
                }
            }
            obj.insert("results".to_string(), cur);
        }
    }
    params
}

/// The change id a change action targets: explicit `changeId` param
/// first, then the trigger entity when it is a change, then the
/// delegation's change. None means the step cannot run.
fn change_id_for_step(instance: &WorkflowInstance, params: &Value) -> Option<String> {
    if let Some(id) = params.get("changeId").and_then(|v| v.as_str()) {
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    if instance.aggregate_type.as_deref() == Some("change") {
        if let Some(id) = &instance.aggregate_id {
            return Some(id.clone());
        }
    }
    load_delegation(instance).map(|d| d.change_id)
}

/// Resolve `notification.send` recipients from the trigger event
/// (same semantics as ECA §5: `payload.*` paths or literal ids;
/// arrays fan out). Recipients are references, never expanded to
/// individuals here (ECA OPEN-10 applies equally).
fn resolve_recipients(to: &Value, trigger: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let Some(arr) = to.as_array() else {
        return out;
    };
    for entry in arr {
        let Some(spec) = entry.as_str() else {
            continue;
        };
        if spec.starts_with("payload.") {
            let v = events::resolve_field(trigger, spec);
            let rtype = match spec {
                "payload.assignmentGroup" => "assignment-group",
                "payload.managerId" => "manager",
                "payload.linkedRecordIds" => "record",
                _ => "user",
            };
            match v {
                Value::String(s) if !s.is_empty() => {
                    out.push((rtype.to_string(), s));
                }
                Value::Array(items) => {
                    for i in items {
                        if let Value::String(s) = i {
                            if !s.is_empty() {
                                out.push((rtype.to_string(), s));
                            }
                        }
                    }
                }
                _ => {}
            }
        } else if !spec.is_empty() {
            out.push(("user".to_string(), spec.to_string()));
        }
    }
    out.sort();
    out.dedup();
    out
}

// ---------------------------------------------------------------------------
// Step outcomes + action executor
// ---------------------------------------------------------------------------

/// What one step execution produced.
enum StepOutcome {
    Completed {
        detail: String,
    },
    Waiting {
        kind: String,
        detail: String,
    },
    Failed {
        error_code: String,
        message: String,
        retryable: bool,
    },
}

fn failed_unsupported(message: String) -> StepOutcome {
    StepOutcome::Failed {
        error_code: "UNSUPPORTED_CAPABILITY".to_string(),
        message,
        retryable: false,
    }
}

fn failed_from_api(e: ApiError) -> StepOutcome {
    let retryable = !matches!(
        e.code,
        crate::error::ErrorCode::ValidationFailed
            | crate::error::ErrorCode::PermissionDenied
            | crate::error::ErrorCode::UnsupportedCapability
            | crate::error::ErrorCode::Conflict
    );
    StepOutcome::Failed {
        error_code: error_code_name(&e).to_string(),
        message: e.message,
        retryable,
    }
}

/// A failure that must never auto-retry (Gate 2 §2.4): the error
/// code/message from `failed_from_api`, with `retryable` forced
/// false. Used for non-idempotent external actions, where the
/// engine cannot prove a failure had no effect — a re-execution
/// might repeat an effect that already landed.
fn failed_never_retry(e: ApiError) -> StepOutcome {
    let mut outcome = failed_from_api(e);
    if let StepOutcome::Failed { retryable, .. } = &mut outcome {
        *retryable = false;
    }
    outcome
}

// ---------------------------------------------------------------------------
// Verify loop (#22/#1, D-V3/U4): checks step dispatch + final-verdict poll
// ---------------------------------------------------------------------------

/// Extract a `name=value` token from a checks step detail string
/// (the waiting detail is the durable poll cursor: it carries the
/// run id the step is observing, so a restart resumes polling the
/// SAME recorded run and never re-dispatches it).
fn checks_detail_token(detail: &str, name: &str) -> Option<String> {
    detail.split_whitespace().find_map(|token| {
        token
            .strip_prefix(name)
            .and_then(|rest| rest.strip_prefix('='))
            .map(|v| v.to_string())
    })
}

/// Poll interval for a waiting checks step: the step param at
/// dispatch, carried in the waiting detail thereafter.
fn checks_poll_seconds(params: &Value) -> i64 {
    params
        .get("pollIntervalSeconds")
        .and_then(|v| v.as_i64())
        .filter(|v| (5..=3600).contains(v))
        .unwrap_or(CHECKS_POLL_DEFAULT_SECS)
}

/// Fire-at for the next checks poll timer, from the waiting detail.
fn checks_poll_fire_at(detail: &str) -> String {
    let secs = checks_detail_token(detail, "pollSeconds")
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|v| (5..=3600).contains(v))
        .unwrap_or(CHECKS_POLL_DEFAULT_SECS);
    (chrono::Utc::now() + chrono::Duration::seconds(secs))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// True when a checks-engine response says the verdict is not final
/// yet (a required soak is still pending, D-V11). The contract the
/// workflow consumes from `checks.verify.run` / `checks.run.get`:
/// `{runId, verdict, finalVerdict, finalRunId?, state, pendingSoak,
/// results}` — `finalVerdict` is null and `pendingSoak` true (state
/// `pending-soak`) until the immediate run + required soaks decide;
/// then `finalVerdict` carries the authoritative verdict. An
/// immediate PASS with a pending soak is NEVER read as final.
fn checks_verdict_pending(action_type: &str, value: &Value) -> bool {
    if value.get("pendingSoak").and_then(|v| v.as_bool()) == Some(true)
        || value.get("soakPending").and_then(|v| v.as_bool()) == Some(true)
        || value.get("pendingFinal").and_then(|v| v.as_bool()) == Some(true)
    {
        return true;
    }
    if matches!(
        value.get("state").and_then(|v| v.as_str()),
        Some("pending-soak" | "soak-pending" | "pending" | "running" | "waiting" | "in-progress")
    ) {
        return true;
    }
    // A verify response that carries an explicit null finalVerdict
    // alongside an immediate verdict is pending by construction.
    action_type == CHECKS_VERIFY_RUN
        && matches!(value.get("finalVerdict"), Some(Value::Null))
        && value.get("verdict").and_then(|v| v.as_str()).is_some()
}

/// Map one checks-engine response (dispatch or poll) to a step
/// outcome. Pass completes; fail/unevaluated fails the step
/// (never auto-retried, never converted to a pass); a pending soak
/// waits. The detail strings are the durable record + poll cursor.
fn checks_run_outcome(
    action_type: &str,
    value: &Value,
    change_id: Option<&str>,
    mode: Option<&str>,
    poll_seconds: i64,
) -> StepOutcome {
    let run_id = value
        .get("runId")
        .or_else(|| value.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let immediate = value
        .get("verdict")
        .and_then(|v| v.as_str())
        .unwrap_or("-")
        .to_string();
    if checks_verdict_pending(action_type, value) {
        return StepOutcome::Waiting {
            kind: "checks-run".to_string(),
            detail: format!(
                "{action_type} pending-final runId={run_id} changeId={} mode={} pollSeconds={poll_seconds} immediateVerdict={immediate} (waiting for the checks engine's final verdict; a pending soak is not a pass)",
                change_id.unwrap_or("-"),
                mode.unwrap_or("-"),
            ),
        };
    }
    let final_verdict = value
        .get("finalVerdict")
        .and_then(|v| v.as_str())
        .or_else(|| value.get("verdict").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string();
    match final_verdict.as_str() {
        "pass" => StepOutcome::Completed {
            detail: format!(
                "{action_type} runId={run_id} finalVerdict=pass changeId={} mode={} (verdict recorded by the checks engine)",
                change_id.unwrap_or("-"),
                mode.unwrap_or("-"),
            ),
        },
        "fail" | "unevaluated" => StepOutcome::Failed {
            error_code: if final_verdict == "fail" {
                "CHECKS_VERDICT_FAIL".to_string()
            } else {
                "CHECKS_VERDICT_UNEVALUATED".to_string()
            },
            message: format!(
                "{action_type} run {run_id} final verdict '{final_verdict}' (recorded by the checks engine; the workflow does not write verification state and never converts unevaluated to a pass)"
            ),
            retryable: false,
        },
        _ => StepOutcome::Failed {
            error_code: "CHECKS_VERDICT_MISSING".to_string(),
            message: format!(
                "{action_type} run {run_id} returned no final verdict (state '{}', verdict '{immediate}'): refusing to treat an unrecorded verdict as a pass",
                value.get("state").and_then(|v| v.as_str()).unwrap_or("-")
            ),
            retryable: false,
        },
    }
}

/// Dispatch one checks step (D-V3 request-and-observe): build the
/// whitelisted request from the step params (the attachment, from
/// the authoritative definition version), call the checks engine by
/// method name through `checks::dispatch`, audit the DISPATCH (the
/// checks engine audits/records the verdict), and gate on the
/// recorded verdict. This function never writes verification state
/// and never calls `itsm.change.verify`.
fn execute_checks_step(
    engine: &Engine,
    instance: &WorkflowInstance,
    step: &StepDef,
    params: &Value,
    logical_operation_id: Option<&str>,
) -> StepOutcome {
    let action_type = step.action_type.as_str();
    // Dispatch-time re-validation of the resolved params (save-time
    // validation saw references; a hand-edited definition row must
    // not bypass the whitelist either).
    if let Err(e) = validate_checks_step_params(&step.key, action_type, params) {
        return failed_never_retry(e);
    }
    let change_id = change_id_for_step(instance, params);
    // Mode rules (D-V13/V2 table), resolved against the identifiable
    // change: device-health never names a change; change-linked
    // requires one; a change with no explicit mode is refused rather
    // than silently defaulted to device-health.
    let mode_param = params
        .get("mode")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let mode: Option<String> = if action_type == CHECKS_VERIFY_RUN {
        match (mode_param.as_deref(), change_id.as_deref()) {
            (Some("device-health"), Some(_)) => {
                return StepOutcome::Failed {
                    error_code: "VALIDATION_FAILED".to_string(),
                    message: "checks.verify.run mode 'device-health' must not run against a change: a device-health run never writes any change's verification state (use mode 'change-linked')".to_string(),
                    retryable: false,
                }
            }
            (Some("change-linked"), None) => {
                return StepOutcome::Failed {
                    error_code: "VALIDATION_FAILED".to_string(),
                    message: "checks.verify.run mode 'change-linked' needs an identifiable change: pass changeId in the step params, start the workflow from a change event, or record a delegation for the change (a verify step is not a free-standing action)".to_string(),
                    retryable: false,
                }
            }
            (None, Some(_)) => {
                return StepOutcome::Failed {
                    error_code: "VALIDATION_FAILED".to_string(),
                    message: "checks.verify.run against a change needs an explicit mode 'change-linked' in the step params: a change-linked verification is never silently defaulted to device-health".to_string(),
                    retryable: false,
                }
            }
            (Some(m), _) => Some(m.to_string()),
            (None, None) => Some("device-health".to_string()),
        }
    } else {
        None
    };
    // Actor: a change-linked checks step runs as the delegated
    // executor (delegation re-validated at dispatch, live
    // permissions — the checks engine enforces checks:manage /
    // checks:read + delegation itself). A device-health verify runs
    // as system:workflow (checks:read only). A precheck step with
    // no change has no delegation to run under and refuses honestly.
    let actor = match &change_id {
        Some(change_id) => match validate_delegation(engine, instance, change_id) {
            Ok(ctx) => ctx,
            Err(e) => {
                return StepOutcome::Failed {
                    error_code: "PERMISSION_DENIED".to_string(),
                    message: e.message,
                    retryable: false,
                }
            }
        },
        None if action_type == CHECKS_PRECHECK_RUN => {
            return StepOutcome::Failed {
                error_code: "VALIDATION_FAILED".to_string(),
                message: "checks.precheck.run needs a change: pass changeId in the step params, start the workflow from a change event, or record a delegation for the change (the step runs as the delegated executor)".to_string(),
                retryable: false,
            }
        }
        None => workflow_session_ctx(),
    };
    let mut request = Map::new();
    for name in [
        "packId",
        "packVersion",
        "parameters",
        "targetCiId",
        "targetCiIds",
    ] {
        if let Some(v) = params.get(name) {
            request.insert(name.to_string(), v.clone());
        }
    }
    if let Some(change_id) = &change_id {
        request.insert("changeId".to_string(), json!(change_id));
    }
    if let Some(mode) = &mode {
        request.insert("mode".to_string(), json!(mode));
    }
    // Provenance for the checks engine's dispatch-vs-verdict audit
    // separation (D-V3); never a verdict input.
    request.insert("workflowInstanceId".to_string(), json!(instance.id));
    request.insert("stepKey".to_string(), json!(step.key));
    if let Some(logical_operation_id) = logical_operation_id {
        request.insert(
            "logicalOperationId".to_string(),
            json!(logical_operation_id),
        );
    }
    let request = Value::Object(request);
    let pack_id = params
        .get("packId")
        .and_then(|v| v.as_str())
        .unwrap_or("-")
        .to_string();
    let dispatched = crate::checks::dispatch(engine, &actor, action_type, &request);
    match dispatched {
        Ok(Some(value)) => {
            let run_id = value
                .get("runId")
                .or_else(|| value.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("-")
                .to_string();
            let _ = engine.audit(
                WORKFLOW_ACTOR_ID,
                "workflow.checks.dispatch",
                &instance.id,
                "success",
                &format!(
                    "workflow.checks.request-and-observe: dispatched {action_type} pack {pack_id} mode {} change {} run {run_id} as {}; the verdict is recorded by the checks engine, never by the workflow",
                    mode.as_deref().unwrap_or("-"),
                    change_id.as_deref().unwrap_or("-"),
                    actor.username,
                ),
            );
            checks_run_outcome(
                action_type,
                &value,
                change_id.as_deref(),
                mode.as_deref(),
                checks_poll_seconds(params),
            )
        }
        Ok(None) => {
            let _ = engine.audit(
                WORKFLOW_ACTOR_ID,
                "workflow.checks.dispatch",
                &instance.id,
                "failed",
                &format!(
                    "workflow.checks.request-and-observe: {action_type} pack {pack_id} refused — the checks engine has no {action_type} handler in this build"
                ),
            );
            failed_unsupported(format!(
                "{action_type} is not available in this build: the checks engine must provide checks::dispatch arm \"{action_type}\" -> pub fn {}(engine: &Engine, actor: &SessionCtx, params: &Value) -> Result<Value, ApiError> returning {{runId, verdict, finalVerdict, pendingSoak, results}}",
                if action_type == CHECKS_VERIFY_RUN {
                    "verify_run"
                } else {
                    "precheck_run"
                }
            ))
        }
        Err(e) => {
            let _ = engine.audit(
                WORKFLOW_ACTOR_ID,
                "workflow.checks.dispatch",
                &instance.id,
                "failed",
                &format!(
                    "workflow.checks.request-and-observe: {action_type} pack {pack_id} dispatch failed: {}",
                    e.message
                ),
            );
            // A dispatch error may follow run creation; never
            // auto-retry a check run dispatch.
            failed_never_retry(e)
        }
    }
}

/// Poll a waiting checks step's recorded run for the final verdict
/// (observe only — `checks.run.get` as system:workflow/checks:read;
/// polling never re-dispatches the run and needs no delegation, so
/// it stays resumable after the delegation expires while a soak is
/// pending; the soak itself runs under the checks engine's durable
/// authorization context, D-V7/V3).
fn poll_checks_run(
    engine: &Engine,
    instance: &WorkflowInstance,
    action_type: &str,
    waiting_detail: &str,
) -> StepOutcome {
    let Some(run_id) = checks_detail_token(waiting_detail, "runId").filter(|v| !v.is_empty())
    else {
        return StepOutcome::Failed {
            error_code: "VALIDATION_FAILED".to_string(),
            message: format!(
                "{action_type} waiting step carries no runId to poll (detail '{waiting_detail}'): refusing to re-dispatch or guess a verdict"
            ),
            retryable: false,
        };
    };
    let change_id = checks_detail_token(waiting_detail, "changeId").filter(|v| v != "-");
    let mode = checks_detail_token(waiting_detail, "mode").filter(|v| v != "-");
    let poll_seconds = checks_detail_token(waiting_detail, "pollSeconds")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(CHECKS_POLL_DEFAULT_SECS);
    let _ = instance;
    match crate::checks::dispatch(
        engine,
        &workflow_session_ctx(),
        "checks.run.get",
        &json!({"runId": run_id}),
    ) {
        Ok(Some(value)) => checks_run_outcome(
            action_type,
            &value,
            change_id.as_deref(),
            mode.as_deref(),
            poll_seconds,
        ),
        Ok(None) => failed_unsupported(
            "checks.run.get is not available in this build: the checks engine must provide checks::dispatch arm \"checks.run.get\" returning {runId, verdict, finalVerdict, pendingSoak, state, results} for final-verdict polling".to_string(),
        ),
        Err(e)
            if matches!(
                e.code,
                crate::error::ErrorCode::ValidationFailed
                    | crate::error::ErrorCode::PermissionDenied
                    | crate::error::ErrorCode::UnsupportedCapability
            ) =>
        {
            failed_never_retry(e)
        }
        // Transient read failure: stay waiting; the next poll (timer
        // or advance) observes again. Never a verdict guess.
        Err(_) => StepOutcome::Waiting {
            kind: "checks-run".to_string(),
            detail: waiting_detail.to_string(),
        },
    }
}

/// Execute one step's action. Every action calls the EXISTING engine
/// operation — never a back door. The workflow identity's permission
/// is checked explicitly before each call; delegation-gated actions
/// (precheck, relay) validate the delegation at dispatch time.
fn execute_step_action(
    engine: &Engine,
    instance: &WorkflowInstance,
    step: &StepDef,
    logical_operation_id: Option<&str>,
) -> StepOutcome {
    if let Err(e) = check_never_list(engine, instance, &step.action_type) {
        return failed_from_api(e);
    }
    if let Err(e) = check_contextual_never(&step.action_type, instance) {
        return failed_from_api(e);
    }
    let params = resolve_step_params(step, instance);
    // Qapp (#31): $secretRef is refused BEFORE vault resolution —
    // a Qapp step must never receive a substituted secret, even
    // from a hand-edited definition row.
    if step.action_type == "qapp.run" && crate::qapp::contains_secret_ref(&params) {
        return StepOutcome::Failed {
            error_code: "QAPP_SECRET_REF_REFUSED".to_string(),
            message: "$secretRef is refused in qapp.run params: Scripts never receive secrets".to_string(),
            retryable: false,
        };
    }
    // Vault Phase 1 (D5): $secretRef resolves at dispatch through
    // the narrow Rust-owned vault path, only for a workflow
    // definition explicitly bound as a consumer. The plaintext
    // exists only in this in-memory params value for this step's
    // execution; it is never persisted (the leaf lock stores the
    // pre-resolution params), logged, evented, or returned.
    // Branch conditions and loop items still refuse $secretRef.
    let params = match crate::vault::resolve_secret_refs(engine, &instance.definition_id, &params) {
        Ok(p) => p,
        Err(e) => return failed_from_api(e),
    };
    let state: Value = serde_json::from_str(&instance.state_json).unwrap_or(json!({}));
    let trigger = state.get("triggerEvent").cloned().unwrap_or(json!({}));
    match step.action_type.as_str() {
        "check.run" => {
            if !workflow_can(crate::assurance::PERM_RUN) {
                return StepOutcome::Failed { error_code: "PERMISSION_DENIED".to_string(), message: "system:workflow does not hold assurance:run".to_string(), retryable: false };
            }
            let check_id = params.get("checkId").and_then(|v| v.as_str()).unwrap_or("");
            let version = params.get("version").and_then(|v| v.as_i64());
            let actor = workflow_session_ctx();
            match crate::assurance::run_check(engine, check_id, version, params.get("target"), params.get("baseline"),
                &crate::assurance::RunRequest { actor: &actor, origin: "workflow", published_only: true }) {
                Ok(run) if run["verdict"].as_str() == Some("pass") => StepOutcome::Completed { detail: run.to_string() },
                Ok(run) => StepOutcome::Failed {
                    error_code: if run["verdict"].as_str() == Some("unknown") { "CHECK_UNKNOWN".to_string() } else { "CHECK_FAILED".to_string() },
                    message: format!("intent check verdict {} (unknown blocks gate, never passes): {}", run["verdict"], run["results"]),
                    retryable: false },
                Err(e) => failed_from_api(e),
            }
        }
        "git.read" => {
            if !workflow_can(crate::git::PERM_READ) {
                return StepOutcome::Failed { error_code: "PERMISSION_DENIED".to_string(), message: "system:workflow does not hold git:read".to_string(), retryable: false };
            }
            if crate::qapp::contains_secret_ref(&params) {
                return StepOutcome::Failed { error_code: "VALIDATION_FAILED".to_string(), message: "$secretRef refused in git.read params".to_string(), retryable: false };
            }
            let repo = params.get("repo").and_then(|v| v.as_str()).unwrap_or("");
            let commit = params.get("commit").and_then(|v| v.as_str()).unwrap_or("");
            let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("");
            match crate::git::read_pinned(engine, repo, commit, path) {
                Ok(v) => StepOutcome::Completed { detail: v.to_string() },
                Err(e) => failed_from_api(e),
            }
        }
        "qapp.run" => {
            if !workflow_can(crate::qapp::PERM_QAPP_RUN) {
                return StepOutcome::Failed { error_code: "PERMISSION_DENIED".to_string(), message: "system:workflow does not hold qapp:run".to_string(), retryable: false };
            }
            let qapp_id = params.get("qappId").and_then(|v| v.as_str()).unwrap_or("");
            let version = params.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
            if qapp_id.is_empty() || version < 1 {
                return StepOutcome::Failed { error_code: "VALIDATION_FAILED".to_string(), message: "qapp.run needs qappId and a pinned positive integer version".to_string(), retryable: false };
            }
            let input = params.get("input").cloned().unwrap_or(json!({}));
            let actor = workflow_session_ctx();
            match crate::qapp::run_qapp(engine, qapp_id, version, &input, &crate::qapp::RunRequest {
                actor: &actor,
                origin: "workflow",
                workflow_instance_id: Some(&instance.id),
                workflow_step_key: Some(&step.key),
                published_only: true,
            }) {
                Ok(run) if run["status"].as_str() == Some("completed") => StepOutcome::Completed {
                    detail: run["output"].to_string(),
                },
                Ok(run) => StepOutcome::Failed {
                    error_code: run["errorCode"].as_str().unwrap_or("QAPP_RUNTIME_ERROR").to_string(),
                    message: run["errorMessage"].as_str().unwrap_or("Script run failed").to_string(),
                    retryable: false,
                },
                Err(e) => failed_from_api(e),
            }
        }
        "inventory.device.get" | "inventory.device.list" | "inventory.device.observe" => {
            let need = if step.action_type.ends_with("observe") { crate::itsm::PERM_CMDB_WRITE } else { crate::itsm::PERM_CMDB_READ };
            if !workflow_can(need) { return StepOutcome::Failed { error_code: "PERMISSION_DENIED".to_string(), message: format!("system:workflow does not hold {need}"), retryable: false }; }
            match crate::inventory::workflow_action(engine, &step.action_type, &params) {
                Ok(v) => StepOutcome::Completed { detail: v.to_string() },
                Err(e) => failed_from_api(e),
            }
        }
        "sla.evaluate" => {
            if !workflow_can(crate::itsm::PERM_SLA_READ) {
                return StepOutcome::Failed {
                    error_code: "PERMISSION_DENIED".to_string(),
                    message: "system:workflow does not hold itsm.sla:read (workflow identity permission set)".to_string(),
                    retryable: false,
                };
            }
            let entity_type = params
                .get("entityType")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| instance.aggregate_type.clone())
                .unwrap_or_else(|| "incident".to_string());
            let entity_id = params
                .get("entityId")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| instance.aggregate_id.clone())
                .unwrap_or_default();
            if entity_id.is_empty() {
                return StepOutcome::Failed {
                    error_code: "VALIDATION_FAILED".to_string(),
                    message: "sla.evaluate needs an entity: pass entityType/entityId in the step params or start the workflow from an incident/request event".to_string(),
                    retryable: false,
                };
            }
            match crate::itsm_step4::evaluate_sla_internal(
                engine,
                &entity_type,
                &entity_id,
                chrono::Utc::now(),
                &workflow_session_ctx(),
                instance.correlation_id.as_deref(),
                Some(&instance.trigger_event_id),
                false,
            ) {
                Ok(v) => StepOutcome::Completed {
                    detail: format!(
                        "sla.evaluate: {} target(s)",
                        v.get("targets")
                            .and_then(|t| t.as_array())
                            .map(|a| a.len())
                            .unwrap_or(0)
                    ),
                },
                Err(e) => failed_from_api(e),
            }
        }
        "notification.send" => {
            let to = params.get("to").cloned().unwrap_or(json!([]));
            let recipients = resolve_recipients(&to, &trigger);
            if recipients.is_empty() {
                return StepOutcome::Failed {
                    error_code: "VALIDATION_FAILED".to_string(),
                    message: "notification.send: no recipients resolved from the triggering event payload (recipient references are resolved from payload.* paths; a payload that carries no resolvable recipient fails honestly — see Step 14 doc OPEN-14-1)".to_string(),
                    retryable: false,
                };
            }
            let subject_ref = params
                .get("subjectRef")
                .and_then(|v| v.as_str())
                .unwrap_or(&instance.trigger_event_id)
                .to_string();
            let mut sent = 0;
            for (rtype, rid) in &recipients {
                let payload = json!({
                    "recipientType": rtype,
                    "recipientId": rid,
                    "subjectRef": subject_ref,
                    "triggerEventType": trigger.get("event_type").and_then(|v| v.as_str()).unwrap_or(""),
                    "triggerEventId": instance.trigger_event_id,
                });
                let r = crate::itsm::enqueue_event_for_actor(
                    &engine.conn,
                    &engine.instance_id,
                    instance.aggregate_type.as_deref().unwrap_or("workflow"),
                    "itsm.notification.sent",
                    instance.aggregate_id.as_deref().unwrap_or(&instance.id),
                    instance.aggregate_id.as_deref().unwrap_or(&instance.id),
                    workflow_actor_json(),
                    instance.correlation_id.as_deref(),
                    Some(&instance.trigger_event_id),
                    payload,
                );
                match r {
                    Ok(_) => sent += 1,
                    // W3 (Gate 2 §2.4): notification.send declares
                    // idempotencySupport "none". An enqueue failure
                    // part-way through the recipient list is a
                    // partial effect (earlier recipients already got
                    // the notification), so it is never auto-retried
                    // — the operator re-runs the workflow instead.
                    Err(e) => return failed_never_retry(e),
                }
            }
            StepOutcome::Completed {
                detail: format!("notification.send: {sent} notification event(s)"),
            }
        }
        "itsm.change.requestApproval" | "itsm.change.schedule" | "itsm.change.checkConflicts" => {
            let need = if step.action_type == "itsm.change.checkConflicts" {
                crate::itsm::PERM_CHANGE_READ
            } else {
                crate::itsm::PERM_CHANGE_WRITE
            };
            if !workflow_can(need) {
                return StepOutcome::Failed {
                    error_code: "PERMISSION_DENIED".to_string(),
                    message: format!("system:workflow does not hold {need} (workflow identity permission set)"),
                    retryable: false,
                };
            }
            let Some(change_id) = change_id_for_step(instance, &params) else {
                return StepOutcome::Failed {
                    error_code: "VALIDATION_FAILED".to_string(),
                    message: format!("{} needs a change: pass changeId in the step params, start the workflow from a change event, or record a delegation for the change", step.action_type),
                    retryable: false,
                };
            };
            let facts = match crate::itsm::change_execution_facts(engine, &change_id) {
                Ok(f) => f,
                Err(e) => return failed_from_api(e),
            };
            let mut p = params.clone();
            if let Some(obj) = p.as_object_mut() {
                obj.insert("id".to_string(), json!(change_id));
                obj.insert("version".to_string(), json!(facts.version));
            }
            let ctx = workflow_session_ctx();
            let r = match step.action_type.as_str() {
                "itsm.change.requestApproval" => {
                    crate::itsm::request_approval_as(engine, &ctx, &p)
                }
                "itsm.change.schedule" => crate::itsm::schedule_change_as(engine, &ctx, &p),
                _ => crate::itsm::check_conflicts_as(engine, &ctx, &p),
            };
            match r {
                Ok(_) => StepOutcome::Completed {
                    detail: format!("{}: change {}", step.action_type, facts.number),
                },
                Err(e) => failed_from_api(e),
            }
        }
        "itsm.change.startPrecheck" | "itsm.change.completePrecheck" => {
            let Some(change_id) = change_id_for_step(instance, &params) else {
                return StepOutcome::Failed {
                    error_code: "VALIDATION_FAILED".to_string(),
                    message: format!("{} needs a change: pass changeId in the step params, start the workflow from a change event, or record a delegation for the change", step.action_type),
                    retryable: false,
                };
            };
            // Precheck runs under the delegation: the workflow acts as
            // the executor's agent for this change only, and the
            // delegation is re-validated at dispatch time.
            let exec_ctx = match validate_delegation(engine, instance, &change_id) {
                Ok(c) => c,
                Err(e) => {
                    return StepOutcome::Failed {
                        error_code: "PERMISSION_DENIED".to_string(),
                        message: e.message,
                        retryable: false,
                    }
                }
            };
            let facts = match crate::itsm::change_execution_facts(engine, &change_id) {
                Ok(f) => f,
                Err(e) => return failed_from_api(e),
            };
            let mut p = params.clone();
            if let Some(obj) = p.as_object_mut() {
                obj.insert("id".to_string(), json!(change_id));
                obj.insert("version".to_string(), json!(facts.version));
            }
            let r = if step.action_type == "itsm.change.startPrecheck" {
                crate::itsm::start_precheck_as(engine, &exec_ctx, &p)
            } else {
                crate::itsm::complete_precheck_as(engine, &exec_ctx, &p)
            };
            match r {
                Ok(_) => StepOutcome::Completed {
                    detail: format!("{}: change {} (as delegated executor {})", step.action_type, facts.number, exec_ctx.username),
                },
                Err(e) => failed_from_api(e),
            }
        }
        "automation.render" => failed_unsupported(
            "automation.render is UNSUPPORTED_CAPABILITY in Step 14: no template renderer exists yet (renderers land in Step 17); the step is present in the definition and refuses honestly rather than rendering nothing".to_string(),
        ),
        "relay.job.submit" => {
            let Some(change_id) = change_id_for_step(instance, &params) else {
                return StepOutcome::Failed {
                    error_code: "VALIDATION_FAILED".to_string(),
                    message: "relay.job.submit needs a change: pass changeId in the step params, start the workflow from a change event, or record a delegation for the change".to_string(),
                    retryable: false,
                };
            };
            // 1. Delegation validation (fail closed, audited).
            let exec_ctx = match validate_delegation(engine, instance, &change_id) {
                Ok(c) => c,
                Err(e) => {
                    return StepOutcome::Failed {
                        error_code: "PERMISSION_DENIED".to_string(),
                        message: e.message,
                        retryable: false,
                    }
                }
            };
            // 2. Change-state validation (fail closed, audited).
            if let Err(e) = validate_relay_change_state(engine, instance, &change_id) {
                return failed_from_api(e);
            }
            // 3. Real submit via the Relay (Step 16). The submit is
            //    synchronous: the job runs to completion inside the
            //    call and the step completes with the job's final
            //    status. The result is ALSO delivered as a
            //    `relay-job-result` signal to a waiting workflow
            //    instance (relay.rs `signal_workflow_instance`,
            //    called from finish_job) — never as a trigger hop.
            //    A failed job fails the step with the job's failure
            //    code. W3 (Gate 2 §2.3/§2.4, NB-1): a Relay failure
            //    is NEVER auto-retried — the adapter declares
            //    idempotencySupport "none", so a dispatched job's
            //    failure is not proven no-effect (the device command
            //    may have partially applied; a submit error may
            //    follow job creation). Only a proven no-effect
            //    failure may auto-retry, and the Relay worker cannot
            //    prove one, so every Relay failure is terminal for
            //    the step; the operator resolves it via
            //    workflow.checkStep. NOTE: the finished row's status
            //    is "closed" for BOTH outcomes (finish_job always
            //    closes) — success is "closed" with no failure code,
            //    not "completed".
            match crate::relay::submit_for_workflow(engine, instance, &change_id, &params, &exec_ctx, logical_operation_id) {
                Ok(job) => {
                    let job_id = job
                        .get("jobId")
                        .and_then(|v| v.as_str())
                        .unwrap_or("?")
                        .to_string();
                    let status = job
                        .get("status")
                        .and_then(|v| v.as_str())
                        .unwrap_or("?")
                        .to_string();
                    let failure_code = job
                        .get("failureCode")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                    let failure_kind = job
                        .get("failureKind")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    if status == "closed" && failure_code.is_none() {
                        StepOutcome::Completed {
                            detail: format!(
                                "relay.job.submit: job {job_id} completed for change {change_id}"
                            ),
                        }
                    } else {
                        let code = failure_code.clone().unwrap_or_else(|| {
                            if status == "cancelled" {
                                "JOB_CANCELLED".to_string()
                            } else {
                                "JOB_FAILED".to_string()
                            }
                        });
                        StepOutcome::Failed {
                            error_code: code.clone(),
                            message: format!(
                                "relay job {job_id} ended {status} for change {change_id} ({failure_kind}/{code})"
                            ),
                            retryable: false,
                        }
                    }
                }
                Err(e) => failed_never_retry(e),
            }
        }
        CHECKS_PRECHECK_RUN | CHECKS_VERIFY_RUN => {
            execute_checks_step(engine, instance, step, &params, logical_operation_id)
        }
        "wait.signal" => {
            let name = params
                .get("signalName")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                return StepOutcome::Failed {
                    error_code: "VALIDATION_FAILED".to_string(),
                    message: "wait.signal needs a signalName in the step params".to_string(),
                    retryable: false,
                };
            }
            StepOutcome::Waiting {
                kind: "signal".to_string(),
                detail: format!("waiting for signal '{name}'"),
            }
        }
        "wait.timer" => StepOutcome::Waiting {
            kind: "timer".to_string(),
            detail: "waiting for owned timer".to_string(),
        },
        "wait.window" => {
            let timezone = params
                .get("timezone")
                .and_then(|v| v.as_str())
                .unwrap_or("UTC");
            if let Err(e) = crate::itsm::valid_timezone(timezone) {
                return failed_from_api(e);
            }
            let now = chrono::Utc::now();
            let not_before = params
                .get("notBefore")
                .and_then(|v| v.as_str())
                .and_then(parse_rfc3339);
            let not_after = params
                .get("notAfter")
                .and_then(|v| v.as_str())
                .and_then(parse_rfc3339);
            if let Some(nb) = not_before {
                if now < nb {
                    return StepOutcome::Waiting {
                        kind: "window".to_string(),
                        detail: format!("window opens at {} ({timezone})", nb.to_rfc3339()),
                    };
                }
            }
            if let Some(na) = not_after {
                if now > na {
                    return StepOutcome::Failed {
                        error_code: "VALIDATION_FAILED".to_string(),
                        message: format!("wait.window missed: window closed at {} ({timezone}) before the step ran (fail-closed, never executed late)", na.to_rfc3339()),
                        retryable: false,
                    };
                }
            }
            StepOutcome::Completed {
                detail: format!("inside window ({timezone})"),
            }
        }
        "human.task" => failed_unsupported(
            "human.task is UNSUPPORTED_CAPABILITY in Step 14 (deferred): no human-task queue exists yet, so the step refuses honestly with a clear reason instead of pretending a human was tasked".to_string(),
        ),
        _ => failed_unsupported(format!(
            "Unknown action type '{}' (refused at definition-save time; a stored definition naming it is corrupt)",
            step.action_type
        )),
    }
}

// ---------------------------------------------------------------------------
// Instance advancement (the step state machine)
// ---------------------------------------------------------------------------

fn retry_delay_secs(attempt: i64) -> i64 {
    let base = 1i64 << attempt.saturating_sub(1).min(6);
    base.min(RETRY_BACKOFF_CAP_SECS)
}

fn set_instance_status(
    engine: &Engine,
    instance: &WorkflowInstance,
    status: &str,
    current_step: Option<&str>,
    completed: bool,
) -> Result<(), ApiError> {
    let now = now_str();
    if completed {
        engine
            .conn
            .execute(
                "UPDATE workflow_instances SET status = ?1, current_step = ?2, updated_at = ?3, completed_at = ?3 WHERE id = ?4",
                params![status, current_step, now, instance.id],
            )
            .map_err(ApiError::from)?;
    } else {
        engine
            .conn
            .execute(
                "UPDATE workflow_instances SET status = ?1, current_step = ?2, updated_at = ?3 WHERE id = ?4",
                params![status, current_step, now, instance.id],
            )
            .map_err(ApiError::from)?;
    }
    Ok(())
}

fn emit_instance_event(
    engine: &Engine,
    instance: &WorkflowInstance,
    event_type: &str,
    payload: Value,
) -> Result<String, ApiError> {
    emit_workflow_event(
        &engine.conn,
        &instance.id,
        event_type,
        instance.correlation_id.as_deref(),
        Some(&instance.trigger_event_id),
        payload,
    )
}

/// W5 (OD-12): does this instance have an unresolved FORWARD node
/// (uncertain or state-check) — in `workflow_exec_nodes` (any node
/// whose path does NOT start with `compensation.`) or in the flat
/// `workflow_steps` table? A state-check COMPENSATION node is NOT a
/// trigger (doc B §4.6 — it is operator-resolved via checkStep);
/// only forward nodes count.
fn has_unresolved_forward_nodes(conn: &Connection, instance_id: &str) -> Result<bool, ApiError> {
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path NOT LIKE 'compensation.%' AND status IN ('uncertain', 'state-check')",
            params![instance_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if count > 0 {
        return Ok(true);
    }
    let flat: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM workflow_steps WHERE instance_id = ?1 AND status IN ('uncertain', 'state-check')",
            params![instance_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok(flat > 0)
}

/// Count compensation node rows in a terminal state
/// (completed/skipped/failed), and count the failed ones (kind !=
/// 'branch' — a parallel branch failure counts as the branch leaf +
/// the parallel node = 2 rows, so `failedSteps` is "failed
/// compensation node rows").
fn compensation_node_counts(conn: &Connection, instance_id: &str) -> Result<(i64, i64), ApiError> {
    let terminal: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path LIKE 'compensation.%' AND status IN ('completed', 'skipped', 'failed')",
            params![instance_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    let failed: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path LIKE 'compensation.%' AND status = 'failed' AND kind != 'branch'",
            params![instance_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok((terminal, failed))
}

/// W5: the resume cursor — the 0-based index into the top-level
/// compensation node list of the first node not in a terminal state
/// (completed/skipped/failed). A control node is terminal when its
/// own row is completed/failed (a completed control node walked its
/// whole subtree). Computed from the node rows — the rows are
/// authoritative, the position is a hint (a crash inside a leaf's
/// outcome tx leaves it stale, pointing at the just-completed node).
fn compute_compensation_position(
    conn: &Connection,
    instance_id: &str,
    comp: &[TreeNode],
) -> Result<i64, ApiError> {
    for (i, node) in comp.iter().enumerate() {
        let path = format!("compensation.{}", node.key);
        let status: Option<String> = conn
            .query_row(
                "SELECT status FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path = ?2",
                params![instance_id, path],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?;
        match status.as_deref() {
            Some("completed") | Some("skipped") | Some("failed") => {}
            _ => return Ok(i as i64),
        }
    }
    Ok(comp.len() as i64)
}

/// Best-effort update of the compensation resume cursor (a plain
/// UPDATE, not in a tx with an event — the position is a hint; the
/// node rows are authoritative).
fn update_compensation_position(engine: &Engine, instance_id: &str, position: i64) {
    let _ = engine.conn.execute(
        "UPDATE workflow_instances SET compensation_position = ?1, updated_at = ?2 WHERE id = ?3",
        params![position, now_str(), instance_id],
    );
}

// ---------------------------------------------------------------------------
// Automation Studio Phase 2 (W7): reconciliation + compensation resume
// + Relay-slot release + compensation abandon (Gate 2 §3.4/§4,
// contract matrix §5/§6, G2-OD-2/G2-OD-4/G2-OD-5, OD-12).
//
// The verdict vocabulary is Gate 2 §3.4's six:
// `external_succeeded` / `external_failed` / `external_in_progress`
// (adapter-sourced, `evidence_source: adapter`) and
// `operator_completed` / `operator_failed` / `operator_retry`
// (operator-attested, `evidence_source: operator`). Each verdict is
// an append-only row in `workflow_reconciliation_verdicts` (v25) —
// a wrong verdict is corrected by a new verdict, never rewritten —
// and the node row keeps only the latest verdict
// (`reconciliation_verdict`) + `next_reconcile_at`.
// ---------------------------------------------------------------------------

/// The reconciliation backoff step (Gate 2 §4.1: 60 s → 5 min →
/// capped at 1 h). No backoff counter column exists on the node, so
/// each `external_in_progress` verdict advances
/// `next_reconcile_at` by this fixed middle step; the cap below
/// bounds the escalation, not the step.
const RECONCILE_BACKOFF_SECS: i64 = 300;

/// The backoff cap (Gate 2 §4.1 / contract matrix §5 R-7): an
/// `uncertain` node with no successful reconciliation query for
/// this long is `reconciliation_required` (derived in
/// `workflow.describe`, never a stored status — neither the node
/// CHECK nor `relay_jobs.reconciliation_status` has such a value).
const RECONCILIATION_REQUIRED_CAP_SECS: i64 = 3600;

/// Compensation phases that are terminal: a verdict for a node on
/// such an instance is a late reconciliation and is refused
/// (`LATE_RECONCILIATION_REFUSED_TERMINAL`, contract matrix §6
/// step 7).
fn is_terminal_compensation_phase(phase: &str) -> bool {
    matches!(phase, "completed" | "partial" | "failed" | "abandoned")
}

/// Does this instance have ANY unresolved node — an exec node
/// (`uncertain` / `state-check`, forward or compensation) or a
/// flat step (`uncertain` / `state-check`)? The unblock check after
/// a resolution (B5 §6 steps 4–5): the phase moves to `pending`
/// only when none remain. (Contrast `has_unresolved_forward_nodes`,
/// which is the fail-path trigger and excludes compensation
/// state-check nodes.)
fn has_unresolved_nodes(conn: &Connection, instance_id: &str) -> Result<bool, ApiError> {
    let nodes: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM workflow_exec_nodes WHERE instance_id = ?1 AND status IN ('uncertain', 'state-check')",
            params![instance_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if nodes > 0 {
        return Ok(true);
    }
    let steps: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM workflow_steps WHERE instance_id = ?1 AND status IN ('uncertain', 'state-check')",
            params![instance_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok(steps > 0)
}

/// The R-7 derived flag (contract matrix §5): an `uncertain` node
/// whose last successful reconciliation query (or, when never
/// queried, whose classification) is more than the 1 h backoff cap
/// in the past. `next_reconcile_at` is the last query + backoff, so
/// it is the reference when set; otherwise the node's `updated_at`
/// (set at classification by recovery) is. Surfaced in
/// `workflow.describe`; never stored.
fn node_is_reconciliation_required(node: &ExecNode) -> bool {
    if node.status != "uncertain" {
        return false;
    }
    let reference = node
        .next_reconcile_at
        .as_deref()
        .unwrap_or(node.updated_at.as_str());
    let Some(t) = parse_rfc3339(reference) else {
        return false;
    };
    let cap_ago = chrono::Utc::now() - chrono::Duration::seconds(RECONCILIATION_REQUIRED_CAP_SECS);
    t < cap_ago
}

/// Append one verdict row (the history is append-only; the caller
/// updates the node's `reconciliation_verdict` in the same tx).
#[allow(clippy::too_many_arguments)]
fn record_verdict(
    conn: &Connection,
    node: &ExecNode,
    instance_id: &str,
    verdict: &str,
    source: &str,
    evidence_source: &str,
    decided_by: &str,
    evidence_ref: &str,
    note: &str,
) -> Result<(), ApiError> {
    conn.execute(
        "INSERT INTO workflow_reconciliation_verdicts(id, node_id, instance_id, verdict, source, evidence_source, decided_by, evidence_ref, note, decided_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            format!("verdict-{}", crate::crypto::new_uuid()),
            node.id,
            instance_id,
            verdict,
            source,
            evidence_source,
            decided_by,
            if evidence_ref.is_empty() { None } else { Some(evidence_ref) },
            if note.is_empty() { None } else { Some(note) },
            now_str(),
        ],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

/// The Relay concurrency slot for a resolved node (contract matrix
/// §8.4: resolution releases the slot automatically in the same
/// transaction as the verdict). The slot is held by the job row's
/// membership in the active-status set, so releasing it means
/// moving the job out of that set: `status = 'closed'` (the outcome
/// is now known) + `reconciliation_status` =
/// `reconciled_succeeded` / `reconciled_failed` + `finished_at`.
/// A job whose slot was already freed early by
/// `workflow.releaseRelaySlot` (`status = 'released'`) keeps that
/// status — the early release is history, not erased — but its
/// `reconciliation_status` and `finished_at` are still recorded:
/// the outcome is now known, and leaving `reconciliation_status`
/// at `uncertain` would be stale. A job with no row (a non-Relay
/// node, or a Relay node whose dispatch never created one) holds
/// no slot — nothing to release. Returns true when a job row was
/// updated.
fn release_relay_slot_for_node(
    conn: &Connection,
    node: &ExecNode,
    reconciled_status: &str,
) -> Result<bool, ApiError> {
    let Some(logical_id) = &node.logical_operation_id else {
        return Ok(false);
    };
    let rows = conn
        .execute(
            "UPDATE relay_jobs SET status = CASE WHEN status = 'released' THEN 'released' ELSE 'closed' END, reconciliation_status = ?1, finished_at = ?2, updated_at = ?2 WHERE logical_operation_id = ?3 AND status IN ('created','validated','dispatched','acknowledged','running','evaluated','released')",
            params![reconciled_status, now_str(), logical_id],
        )
        .map_err(ApiError::from)?;
    Ok(rows == 1)
}

/// The B5 unblock (contract matrix §6 steps 4–5): after a node
/// resolves, a `failed` instance whose phase is
/// `needs_intervention` (or `running` with an uncertain
/// compensation node) moves to `pending` — for the operator to
/// resume via `workflow.resume_compensation` — once NO unresolved
/// node remains. Runs inside the caller's tx (verdict + phase +
/// event + audit are one tx, OD-19). W8: the
/// `molecule.workflow.compensation.unblocked` event IS emitted here
/// now — migration v26 registers the type (the W7 deviation), and
/// the emission carries the resolved node's path + the new phase
/// (`pending`). A refused emission (payload/registry) fails the
/// verdict tx visibly (OD-19 fail-closed), never silently.
/// Returns true when the phase moved.
fn maybe_unblock_compensation(
    conn: &Connection,
    instance: &WorkflowInstance,
    actor: &str,
    resolved_node_path: &str,
) -> Result<bool, ApiError> {
    if instance.status != "failed"
        || !matches!(
            instance.compensation_phase.as_str(),
            "needs_intervention" | "running"
        )
    {
        return Ok(false);
    }
    if has_unresolved_nodes(conn, &instance.id)? {
        return Ok(false);
    }
    let rows = conn
        .execute(
            "UPDATE workflow_instances SET compensation_phase = 'pending', updated_at = ?1 WHERE id = ?2 AND compensation_phase IN ('needs_intervention','running')",
            params![now_str(), instance.id],
        )
        .map_err(ApiError::from)?;
    if rows != 1 {
        return Ok(false);
    }
    audit_row(
        conn,
        actor,
        "workflow.compensation.unblocked",
        &instance.id,
        "success",
        &format!(
            "compensation unblocked: node '{resolved_node_path}' resolved and no unresolved node remains — phase '{}' -> 'pending' (resume via workflow.resume_compensation)",
            instance.compensation_phase
        ),
    )?;
    // W8: the B5 unblock event (registered in v26) — same tx as the
    // phase move + audit (OD-19). Payload: the resolved node's path
    // (the node whose resolution unblocked the run) + the new phase.
    emit_workflow_event(
        conn,
        &instance.id,
        "molecule.workflow.compensation.unblocked",
        instance.correlation_id.as_deref(),
        Some(&instance.trigger_event_id),
        json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "nodePath": resolved_node_path, "compensationPhase": "pending"}),
    )?;
    Ok(true)
}

/// The B5 step 5 companion (contract matrix §6): a compensation
/// step classified `uncertain` / `state-check` pauses compensation
/// — the phase moves `running` → `needs_intervention` (audit in
/// the same tx). Best-effort: a failed check leaves the phase
/// alone (the abort is already audited by the caller).
fn maybe_mark_compensation_needs_intervention(engine: &Engine, instance: &WorkflowInstance) {
    if instance.status != "failed" || instance.compensation_phase != "running" {
        return;
    }
    let unresolved: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path LIKE 'compensation.%' AND status IN ('uncertain', 'state-check')",
            params![instance.id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if unresolved == 0 {
        return;
    }
    let _ = crate::itsm::in_tx(engine, |engine| {
        let rows = engine
            .conn
            .execute(
                "UPDATE workflow_instances SET compensation_phase = 'needs_intervention', updated_at = ?1 WHERE id = ?2 AND compensation_phase = 'running'",
                params![now_str(), instance.id],
            )
            .map_err(ApiError::from)?;
        if rows == 1 {
            audit_row(
                &engine.conn,
                WORKFLOW_ACTOR_ID,
                "workflow.compensation",
                &instance.id,
                "failed",
                &format!("compensation paused: {unresolved} compensation node(s) uncertain/state-check — phase 'running' -> 'needs_intervention' (resolve via workflow.reconcile / workflow.checkStep, then resume)"),
            )?;
        }
        Ok(())
    });
}

/// What applying a verdict did to the node (the caller advances a
/// non-terminal instance only on `Resolved`).
enum VerdictApplication {
    /// The node moved to `completed` / `failed` / `pending`
    /// (retry): the uncertainty is resolved.
    Resolved { node_status: String },
    /// `external_in_progress`: the node stays `uncertain`; the
    /// verdict is recorded and `next_reconcile_at` advanced.
    StillUncertain,
}

/// Apply one reconciliation verdict to an `uncertain` (or, via
/// `workflow.checkStep`, `state-check`) exec node. The verdict row,
/// node transition, Relay-slot release, compensation unblock,
/// outbox event and audit row happen in ONE tx (OD-19). The write is
/// conditional on the node still carrying the status the caller
/// loaded (the node holds no lock while uncertain, so the OD-14
/// lock fence does not apply — the guard is instance ownership,
/// established by the caller, plus this still-uncertain/
/// still-state-check status, the same pattern as the W4 pre-lock
/// refinement and the timer-fire path).
///
/// The caller supplies `source` (`workflow.reconcile` /
/// `workflow.checkStep`) and `audit_action` (`workflow.reconcile` /
/// `workflow.step.check`); the verdict's `evidence_source` is
/// `adapter` for `external_*` verdicts and `operator` for
/// `operator_*` verdicts (NB-2). `detail` is the output-ref text
/// for an operator `completed` verdict (the caller's wording).
#[allow(clippy::too_many_arguments)]
fn apply_node_verdict(
    engine: &Engine,
    actor: &str,
    instance: &WorkflowInstance,
    node: &ExecNode,
    verdict: &str,
    evidence_source: &str,
    source: &str,
    audit_action: &str,
    evidence_ref: &str,
    note: &str,
    detail: &str,
) -> Result<VerdictApplication, ApiError> {
    let old_status = node.status.clone();
    let mut new_node = node.clone();
    // The transition per Gate 2 §3.4 (verdict → node status).
    let (new_status, event) = match verdict {
        "external_succeeded" => {
            new_node.status = "completed".to_string();
            // W10 (OD-13): output detail cap at the output_ref
            // write (evidence_ref is secret-scanned at the RPC
            // boundary before it reaches here).
            new_node.output_ref = Some(truncate_output_detail(evidence_ref));
            new_node.error_code = None;
            ("completed", true)
        }
        "external_failed" => {
            new_node.status = "failed".to_string();
            new_node.error_code = Some(evidence_ref.to_string());
            new_node.output_ref = None;
            ("failed", true)
        }
        "external_in_progress" => {
            // The node stays `uncertain`; the verdict is recorded
            // and the next query is scheduled. The Gate 2 §4.1
            // lease extension is the instance-ownership renewal
            // the caller established plus this `next_reconcile_at`
            // advancement — no node lock is taken (the node holds
            // none while uncertain), and nothing is re-dispatched.
            new_node.status = "uncertain".to_string();
            new_node.next_reconcile_at = Some(
                (chrono::Utc::now() + chrono::Duration::seconds(RECONCILE_BACKOFF_SECS))
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            );
            ("uncertain", false)
        }
        "operator_completed" => {
            new_node.status = "completed".to_string();
            // W10 (OD-13): output detail cap at the output_ref
            // write (the operator note is secret-scanned at the
            // RPC boundary before it reaches here).
            new_node.output_ref = Some(truncate_output_detail(detail));
            new_node.error_code = None;
            ("completed", true)
        }
        "operator_failed" => {
            new_node.status = "failed".to_string();
            new_node.error_code = Some("OPERATOR_FAILED".to_string());
            new_node.output_ref = None;
            ("failed", true)
        }
        "operator_retry" => {
            // Same logical operation id (W3): the retry is the
            // same operation, re-dispatched — the adapter dedups
            // on it. The attempt counter resets; the old Relay job
            // still holds the slot (the retry IS that operation).
            new_node.status = "pending".to_string();
            new_node.attempt = 0;
            new_node.next_attempt_at = None;
            new_node.error_code = None;
            new_node.output_ref = None;
            ("pending", true)
        }
        _ => {
            return Err(ApiError::validation(format!(
                "unknown reconciliation verdict '{verdict}'"
            )))
        }
    };
    new_node.reconciliation_verdict = Some(verdict.to_string());
    if verdict != "external_in_progress" {
        new_node.next_reconcile_at = None;
    }
    new_node.locked_by = None;
    new_node.lease_expires_at = None;
    let node_id = new_node.id.clone();
    let node_path = new_node.node_path.clone();
    let instance_id = instance.id.clone();
    let def_id = instance.definition_id.clone();
    let def_version = instance.definition_version;
    let verdict_owned = verdict.to_string();
    let evidence_source_owned = evidence_source.to_string();
    let source_owned = source.to_string();
    let evidence_ref_owned = evidence_ref.to_string();
    let note_owned = note.to_string();
    let actor_owned = actor.to_string();
    let audit_action_owned = audit_action.to_string();
    crate::itsm::in_tx(engine, |engine| {
        // Status-guarded node write (0 rows = the node changed
        // under this call — re-read and try again).
        let rows = engine
            .conn
            .execute(
                "UPDATE workflow_exec_nodes SET status = ?1, attempt = ?2, next_attempt_at = ?3, output_ref = ?4, error_code = ?5, reconciliation_verdict = ?6, next_reconcile_at = ?7, locked_by = NULL, lease_expires_at = NULL, state_version = state_version + 1, updated_at = ?8 WHERE id = ?9 AND status = ?10",
                params![
                    new_node.status,
                    new_node.attempt,
                    new_node.next_attempt_at,
                    new_node.output_ref,
                    new_node.error_code,
                    new_node.reconciliation_verdict,
                    new_node.next_reconcile_at,
                    now_str(),
                    node_id,
                    old_status,
                ],
            )
            .map_err(ApiError::from)?;
        if rows != 1 {
            return Err(ApiError::validation(format!(
                "Node '{node_path}' is no longer '{old_status}'; it changed while this reconciliation was running — re-read the instance and try again"
            )));
        }
        // W10: a verdict that completes the leaf counts toward
        // the executed-step counter (inside the same tx; the
        // status guard above makes the transition exactly-once).
        if matches!(
            verdict_owned.as_str(),
            "external_succeeded" | "operator_completed"
        ) {
            increment_executed_steps(&engine.conn, &instance_id)?;
        }
        record_verdict(
            &engine.conn,
            &new_node,
            &instance_id,
            &verdict_owned,
            &source_owned,
            &evidence_source_owned,
            &actor_owned,
            &evidence_ref_owned,
            &note_owned,
        )?;
        // Resolution releases the Relay slot in the same tx
        // (contract matrix §8.4); a retry or an in-progress
        // verdict keeps it (the operation is the same one, or
        // still running).
        if matches!(
            verdict_owned.as_str(),
            "external_succeeded" | "operator_completed"
        ) {
            release_relay_slot_for_node(&engine.conn, &new_node, "reconciled_succeeded")?;
        } else if matches!(
            verdict_owned.as_str(),
            "external_failed" | "operator_failed"
        ) {
            release_relay_slot_for_node(&engine.conn, &new_node, "reconciled_failed")?;
        }
        if event {
            emit_instance_event(
                engine,
                instance,
                "molecule.workflow.node.reconciled",
                json!({"instanceId": instance_id, "definitionId": def_id, "definitionVersion": def_version, "nodePath": node_path, "verdict": verdict_owned, "evidenceSource": evidence_source_owned}),
            )?;
        }
        audit_row(
            &engine.conn,
            &actor_owned,
            &audit_action_owned,
            &instance_id,
            "success",
            &format!(
                "node '{node_path}' reconciled: {verdict_owned} (evidence: {evidence_source_owned}){note}",
                note = if note_owned.is_empty() {
                    String::new()
                } else {
                    format!(" ({note_owned})")
                }
            ),
        )?;
        // B5 §6 steps 4–5: the last unresolved node resolving
        // unblocks compensation (`needs_intervention` /
        // `running` → `pending`).
        maybe_unblock_compensation(&engine.conn, instance, &actor_owned, &node_path)?;
        Ok(())
    })?;
    if event {
        Ok(VerdictApplication::Resolved {
            node_status: new_status.to_string(),
        })
    } else {
        Ok(VerdictApplication::StillUncertain)
    }
}

/// Run compensation steps after an instance fails (W5, OD-12).
/// Compensation is a durable post-terminal phase: the instance is
/// already `failed` when this runs (fail_instance sets
/// status=failed + compensation_phase=running + the failed event +
/// audit in ONE tx first — failed-first ordering). The compensation
/// tree is executed through the interpreter in compensation mode
/// (node rows under `compensation.<key>`), NOT flattened — control
/// nodes run with their own semantics, and a compensation step uses
/// the same executor (same permission checks, same NEVER list). The
/// run is re-entrant and resumable: completed/skipped/failed nodes
/// are never re-executed (the rows are authoritative;
/// `compensation_position` is a hint). A compensation step that
/// refuses (e.g. human.task) ends the compensation as partial —
/// recorded, never silent. This is the function W7's
/// `workflow.resume_compensation` will call.
fn run_compensation(engine: &Engine, instance: &WorkflowInstance, comp: &[TreeNode]) {
    if comp.is_empty() {
        return;
    }
    let inst = match load_instance(&engine.conn, &instance.id) {
        Ok(i) => i,
        Err(_) => return,
    };
    // Only a failed instance with phase `running` runs compensation
    // (fail_instance sets `running`; W7's resume_compensation
    // re-invokes this for a `running` instance; a `pending` instance
    // waits for W7). Any other phase is not a compensation run.
    if inst.status != "failed" || inst.compensation_phase != "running" {
        return;
    }
    // Emit compensation.started once per instance (own tx) — the K7
    // kill test asserts on its count. A resume after a crash does
    // NOT re-emit it (compensation node rows already exist): the
    // event marks that compensation began for this instance, not
    // each run attempt. W8: the Phase 2 dotted name
    // (`molecule.workflow.compensation.started`, registered in v25)
    // replaces the Step 14 underscore name
    // (`molecule.workflow.compensation_started`, v16) on this path —
    // the two names denote one occurrence, and emitting both would
    // keep the W1 near-collision live; the underscore type stays
    // registered for historical outbox rows but is no longer emitted
    // (see the catalogue status flip + the W8 report). The payload
    // carries compensationPhase ("running") per the catalogue.
    let comp_rows_exist = load_exec_nodes_for_instance(&engine.conn, &inst.id)
        .map(|nodes| {
            nodes
                .iter()
                .any(|n| n.node_path.starts_with("compensation."))
        })
        .unwrap_or(false);
    if !comp_rows_exist {
        let _ = crate::itsm::in_tx(engine, |engine| {
            emit_instance_event(
                engine,
                &inst,
                "molecule.workflow.compensation.started",
                json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "stepCount": comp.len(), "compensationPhase": "running"}),
            )?;
            Ok(())
        });
    }
    let mut ctx = match InterpCtx::new(&engine.conn, &inst) {
        Ok(c) => c,
        Err(e) => {
            // The context cannot be built (e.g. a corrupt variables
            // row) — audit the abort best-effort and leave the
            // phase `running` for a later resume; never propagate
            // (the instance is already failed).
            let _ = crate::itsm::in_tx(engine, |engine| {
                audit_row(
                    &engine.conn,
                    WORKFLOW_ACTOR_ID,
                    "workflow.compensation",
                    &inst.id,
                    "failed",
                    &format!("compensation aborted: cannot build interpreter context: {e}"),
                )?;
                Ok(())
            });
            return;
        }
    };
    ctx.compensation = true;
    // Progress guard: each Failed pass must increase the count of
    // terminal compensation nodes; a pass that makes no progress
    // means a node keeps failing without exhausting (a pre-lock
    // refusal — hash mismatch / dispatch refusal — does not consume
    // an attempt, so the node re-dispatches and fails again). Stop
    // the run rather than looping forever; the phase stays `running`
    // and the stall is audited. The operator can abandon it via
    // W7's abandon_compensation.
    let mut terminal_before = compensation_node_counts(&engine.conn, &inst.id)
        .map(|(t, _)| t)
        .unwrap_or(0);
    loop {
        let outcome = advance_sequence(engine, &mut ctx, comp, "", 100);
        // Update the resume cursor after each pass (best-effort —
        // the rows are authoritative).
        if let Ok(pos) = compute_compensation_position(&engine.conn, &inst.id, comp) {
            update_compensation_position(engine, &inst.id, pos);
        }
        match outcome {
            Ok(OneOutcome::Done) => {
                // Walk complete — compute the phase outcome from
                // the node rows and finish in ONE tx (OD-19).
                let failed = compensation_node_counts(&engine.conn, &inst.id)
                    .map(|(_, f)| f)
                    .unwrap_or(0);
                let outcome_str = if failed == 0 { "completed" } else { "partial" };
                let _ = crate::itsm::in_tx(engine, |engine| {
                    let pos = compute_compensation_position(&engine.conn, &inst.id, comp)
                        .unwrap_or(comp.len() as i64);
                    engine
                        .conn
                        .execute(
                            "UPDATE workflow_instances SET compensation_phase = ?1, compensation_position = ?2, updated_at = ?3 WHERE id = ?4",
                            params![outcome_str, pos, now_str(), inst.id],
                        )
                        .map_err(ApiError::from)?;
                    emit_instance_event(
                        engine,
                        &inst,
                        "molecule.workflow.compensation.completed",
                        json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "outcome": outcome_str, "failedSteps": failed, "compensationPhase": outcome_str}),
                    )?;
                    audit_row(
                        &engine.conn,
                        WORKFLOW_ACTOR_ID,
                        "workflow.compensation",
                        &inst.id,
                        if failed == 0 { "success" } else { "failed" },
                        &format!("compensation {outcome_str} ({failed} failed step(s))"),
                    )?;
                    Ok(())
                });
                return;
            }
            Ok(OneOutcome::Failed { .. }) => {
                // The failed node is now skipped on re-entry, so
                // loop again and walk past it — unless no progress
                // was made (see the guard above).
                let terminal_now = compensation_node_counts(&engine.conn, &inst.id)
                    .map(|(t, _)| t)
                    .unwrap_or(terminal_before);
                if terminal_now <= terminal_before {
                    let _ = crate::itsm::in_tx(engine, |engine| {
                        audit_row(&engine.conn, WORKFLOW_ACTOR_ID, "workflow.compensation", &inst.id, "failed", "compensation stalled: a pass returned Failed without completing any node (a node keeps failing without exhausting its attempts — likely a pre-lock refusal); leaving phase 'running' for operator intervention")?;
                        Ok(())
                    });
                    return;
                }
                terminal_before = terminal_now;
                // Continue looping.
            }
            Ok(OneOutcome::Paused) | Ok(OneOutcome::Waiting) => {
                // Retry backoff / guard exhausted (Paused), or a
                // live-lease in-flight leaf (Waiting) — stop the
                // run, leave phase `running`; W7's
                // resume_compensation picks it up.
                return;
            }
            Ok(OneOutcome::Progress) => {
                // advance_sequence never returns Progress (it
                // consumes it internally) — unreachable, but stop
                // defensively rather than looping.
                return;
            }
            Err(e) => {
                // An uncertain/state-check compensation node, a
                // secret-scan refusal, or a DB error aborts the
                // pass — audit best-effort and leave the phase
                // `running` for a later resume (W7 resolves the
                // uncertain node, then resumes). Never propagate:
                // the instance is already failed.
                let _ = crate::itsm::in_tx(engine, |engine| {
                    audit_row(
                        &engine.conn,
                        WORKFLOW_ACTOR_ID,
                        "workflow.compensation",
                        &inst.id,
                        "failed",
                        &format!("compensation aborted: {e}"),
                    )?;
                    Ok(())
                });
                // W7 (contract matrix §6 step 5): a compensation
                // step classified `uncertain` (or `state-check`)
                // moves the phase `running` → `needs_intervention`
                // — compensation pauses until the node resolves
                // (the resolve path returns the phase to `pending`
                // when the last unresolved node clears). A pass
                // that aborted for any other reason leaves the
                // phase `running`.
                maybe_mark_compensation_needs_intervention(engine, &inst);
                return;
            }
        }
    }
}

/// Fail an instance (W5, OD-12): FAILED-FIRST ordering. One tx
///   sets status=failed + compensation_phase + emits the failed event
///   + audit (OD-19); compensation then runs as a durable
///     post-terminal phase — it never runs before the instance is marked
///     failed. The `failed` event now precedes
///     `compensation.completed` (W8: the dotted Phase 2 name):
///     consumers must check `compensation_phase` after `failed`.
///
/// Phase outcomes:
///
/// - `failed` — the definition could not be loaded or parsed
///   (DEFINITION_UNAVAILABLE — the old
///   `parse_steps_json(...).unwrap_or_default()` silent empty
///   compensation is withdrawn).
/// - `needs_intervention` — an unresolved forward node
///   (uncertain/state-check) exists at failure, so compensation
///   waits for W7 resolution.
/// - `not_started` — failed with an empty compensation list.
/// - `running` — compensation runs now.
///
/// NOTE (doc gap): the Gate 1 transition table does not list
/// `not_started` → `needs_intervention`, but OD-12 (final plan) and
/// G3-OD-1 explicitly require the fail path to set
/// `needs_intervention` directly when uncertain/state-check nodes
/// exist at failure — W5 implements that.
fn fail_instance(engine: &Engine, instance: &WorkflowInstance, error_code: &str, reason: &str) {
    let inst = match load_instance(&engine.conn, &instance.id) {
        Ok(i) => i,
        Err(_) => return,
    };
    if is_terminal_status(&inst.status) {
        return;
    }
    // Load + parse the definition. A load/parse failure is NOT a
    // silent empty compensation: the phase is `failed` and the
    // reason names DEFINITION_UNAVAILABLE.
    let (comp, def_err): (Vec<TreeNode>, Option<String>) =
        match load_definition_version(&engine.conn, &inst.definition_id, inst.definition_version) {
            Ok(d) => match parse_steps_json(&d.steps_json) {
                Ok((_, c)) => (c, None),
                Err(e) => (Vec::new(), Some(format!("DEFINITION_UNAVAILABLE: {e}"))),
            },
            Err(e) => (Vec::new(), Some(format!("DEFINITION_UNAVAILABLE: {e}"))),
        };
    // W5 (OD-12): an unresolved FORWARD node (uncertain or
    // state-check) at failure means compensation waits —
    // `needs_intervention` — until W7 resolves it. (A state-check
    // COMPENSATION node is not a trigger; only forward nodes count.)
    let unresolved = has_unresolved_forward_nodes(&engine.conn, &inst.id).unwrap_or(false);
    let (phase, run_compensation_now, comp_error): (&str, bool, Option<&str>) = if def_err.is_some()
    {
        ("failed", false, Some("DEFINITION_UNAVAILABLE"))
    } else if unresolved {
        ("needs_intervention", false, None)
    } else if comp.is_empty() {
        ("not_started", false, None)
    } else {
        ("running", true, None)
    };
    // W4 (OD-19): the terminal transition's audit row is inside
    // the same tx as the status + phase + event — a crash cannot
    // leave a failed instance with no audit row (or vice versa).
    let _ = crate::itsm::in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE workflow_instances SET status = 'failed', compensation_phase = ?1, compensation_position = 0, current_step = ?2, updated_at = ?3, completed_at = ?3 WHERE id = ?4",
                params![phase, inst.current_step, now_str(), inst.id],
            )
            .map_err(ApiError::from)?;
        let mut payload = json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "errorCode": error_code, "status": "failed", "compensationPhase": phase});
        if let Some(ce) = comp_error {
            payload["compensationError"] = json!(ce);
        }
        emit_instance_event(engine, &inst, "molecule.workflow.failed", payload)?;
        let audit_reason = if let Some(ref err) = def_err {
            format!("{error_code}: {reason} (compensation unavailable: {err})")
        } else if unresolved {
            format!("{error_code}: {reason} (compensation waiting: unresolved forward node(s) — needs_intervention)")
        } else {
            format!("{error_code}: {reason}")
        };
        audit_row(
            &engine.conn,
            WORKFLOW_ACTOR_ID,
            "workflow.instance.failed",
            &inst.id,
            "failed",
            &audit_reason,
        )?;
        Ok(())
    });
    // Compensation runs AFTER the terminal transition, as a durable
    // post-terminal phase. (Not for `failed` / `needs_intervention`
    // / `not_started`.)
    if run_compensation_now {
        run_compensation(engine, &inst, &comp);
    }
}

/// Complete an instance (all steps done).
fn complete_instance(engine: &Engine, instance: &WorkflowInstance) {
    let inst = match load_instance(&engine.conn, &instance.id) {
        Ok(i) => i,
        Err(_) => return,
    };
    if is_terminal_status(&inst.status) {
        return;
    }
    // W4 (OD-19): audit inside the terminal tx, as in fail_instance.
    let _ = crate::itsm::in_tx(engine, |engine| {
        set_instance_status(engine, &inst, "completed", None, true)?;
        emit_instance_event(
            engine,
            &inst,
            "molecule.workflow.completed",
            json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "status": "completed"}),
        )?;
        audit_row(
            &engine.conn,
            WORKFLOW_ACTOR_ID,
            "workflow.instance.completed",
            &inst.id,
            "success",
            "",
        )?;
        Ok(())
    });
}

// ---------------------------------------------------------------------------
// Automation Studio Phase 2 (W2): tree interpreter
//
// Definitions containing control steps run through this interpreter.
// Execution state lives in `workflow_exec_nodes` (one row per node,
// keyed by node_path), NOT in `workflow_steps`: a loop body key is
// re-executed once per iteration, so a single row per step key
// cannot represent per-iteration state. Branch decisions live in
// `workflow_branch_decisions`, loop iteration state in
// `workflow_loop_items`, variables in `workflow_variables`, and the
// immutable start inputs in `workflow_instance_inputs` (D-14).
// Node paths: `steps.<key>` for a top-level node;
// `steps.<cond>.then.steps.<key>` / `.else.` for condition children;
// `steps.<loop>.iterations[<n>].steps.<key>` for loop body children;
// `steps.<par>.branches.<branch>.steps.<key>` for parallel children.
// ---------------------------------------------------------------------------

/// One row of `workflow_exec_nodes` (migration v25).
/// `instance_id` is loaded from the row but never read in Rust
/// (the caller always knows the instance); it is kept so the struct
/// mirrors the table.
#[allow(dead_code)]
#[derive(Clone, Debug)]
struct ExecNode {
    id: String,
    instance_id: String,
    node_path: String,
    parent_path: Option<String>,
    kind: String,
    action_type: Option<String>,
    step_key: Option<String>,
    status: String,
    attempt: i64,
    max_attempts: i64,
    next_attempt_at: Option<String>,
    idempotency_key: Option<String>,
    logical_operation_id: Option<String>,
    locked_by: Option<String>,
    fence_generation: i64,
    lease_expires_at: Option<String>,
    input_ref: Option<String>,
    output_ref: Option<String>,
    error_code: Option<String>,
    next_child_index: Option<i64>,
    iteration_index: Option<i64>,
    completed_iterations: Option<i64>,
    current_item_key: Option<String>,
    item_count: Option<i64>,
    empty_input: i64,
    selected_branch: Option<String>,
    decision_id: Option<String>,
    waiting_child_path: Option<String>,
    reconciliation_verdict: Option<String>,
    next_reconcile_at: Option<String>,
    state_version: i64,
    // W7 (R-7): when the node was last classified/updated — the
    // reference for the derived `reconciliation_required` flag (an
    // `uncertain` node with no successful reconciliation query for
    // the 1 h backoff cap). Read from the row; never written by
    // `save_exec_node` (the SQL sets `updated_at = now` itself).
    updated_at: String,
}

const EXEC_NODE_COLS: &str = "id, instance_id, node_path, parent_path, kind, action_type, step_key, status, attempt, max_attempts, next_attempt_at, idempotency_key, logical_operation_id, locked_by, fence_generation, lease_expires_at, input_ref, output_ref, error_code, next_child_index, iteration_index, completed_iterations, current_item_key, item_count, empty_input, selected_branch, decision_id, waiting_child_path, reconciliation_verdict, next_reconcile_at, state_version, updated_at";

fn exec_node_from_row(r: &rusqlite::Row) -> rusqlite::Result<ExecNode> {
    Ok(ExecNode {
        id: r.get(0)?,
        instance_id: r.get(1)?,
        node_path: r.get(2)?,
        parent_path: r.get(3)?,
        kind: r.get(4)?,
        action_type: r.get(5)?,
        step_key: r.get(6)?,
        status: r.get(7)?,
        attempt: r.get(8)?,
        max_attempts: r.get(9)?,
        next_attempt_at: r.get(10)?,
        idempotency_key: r.get(11)?,
        logical_operation_id: r.get(12)?,
        locked_by: r.get(13)?,
        fence_generation: r.get(14)?,
        lease_expires_at: r.get(15)?,
        input_ref: r.get(16)?,
        output_ref: r.get(17)?,
        error_code: r.get(18)?,
        next_child_index: r.get(19)?,
        iteration_index: r.get(20)?,
        completed_iterations: r.get(21)?,
        current_item_key: r.get(22)?,
        item_count: r.get(23)?,
        empty_input: r.get(24)?,
        selected_branch: r.get(25)?,
        decision_id: r.get(26)?,
        waiting_child_path: r.get(27)?,
        reconciliation_verdict: r.get(28)?,
        next_reconcile_at: r.get(29)?,
        state_version: r.get(30)?,
        updated_at: r.get(31)?,
    })
}

fn load_exec_node(
    conn: &Connection,
    instance_id: &str,
    node_path: &str,
) -> Result<Option<ExecNode>, ApiError> {
    conn.query_row(
        &format!("SELECT {EXEC_NODE_COLS} FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path = ?2"),
        params![instance_id, node_path],
        exec_node_from_row,
    )
    .optional()
    .map_err(ApiError::from)
}

fn load_exec_nodes_for_instance(
    conn: &Connection,
    instance_id: &str,
) -> Result<Vec<ExecNode>, ApiError> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {EXEC_NODE_COLS} FROM workflow_exec_nodes WHERE instance_id = ?1 ORDER BY node_path ASC"
        ))
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![instance_id], exec_node_from_row)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(ApiError::from)?);
    }
    Ok(out)
}

/// Insert a `pending` node row if none exists for this path, else
/// return the existing row. `kind` is `leaf` / `condition` / `loop` /
/// `parallel` / `set_variable` (the control type without the
/// `control.` prefix, for leaf it is `leaf`).
#[allow(clippy::too_many_arguments)]
fn ensure_exec_node(
    conn: &Connection,
    instance_id: &str,
    node_path: &str,
    parent_path: Option<&str>,
    kind: &str,
    action_type: Option<&str>,
    step_key: Option<&str>,
    max_attempts: i64,
) -> Result<ExecNode, ApiError> {
    if let Some(existing) = load_exec_node(conn, instance_id, node_path)? {
        return Ok(existing);
    }
    let id = format!("wf-node-{}", crypto::new_uuid());
    let now = now_str();
    conn.execute(
        "INSERT INTO workflow_exec_nodes(id, instance_id, node_path, parent_path, kind, action_type, step_key, status, attempt, max_attempts, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending', 0, ?8, ?9, ?9)",
        params![id, instance_id, node_path, parent_path, kind, action_type, step_key, max_attempts, now],
    )
    .map_err(ApiError::from)?;
    load_exec_node(conn, instance_id, node_path)?.ok_or_else(|| {
        ApiError::unknown(format!(
            "workflow_exec_nodes row for {node_path} vanished after insert"
        ))
    })
}

/// Persist every field of an `ExecNode` (single UPDATE). Callers
/// load a row, mutate the struct, and save it; `state_version`
/// increments on every save so a stale writer can be detected.
fn save_exec_node(conn: &Connection, node: &ExecNode) -> Result<(), ApiError> {
    let now = now_str();
    conn.execute(
        "UPDATE workflow_exec_nodes SET parent_path = ?1, kind = ?2, action_type = ?3, step_key = ?4, status = ?5, attempt = ?6, max_attempts = ?7, next_attempt_at = ?8, idempotency_key = ?9, logical_operation_id = ?10, locked_by = ?11, fence_generation = ?12, lease_expires_at = ?13, input_ref = ?14, output_ref = ?15, error_code = ?16, next_child_index = ?17, iteration_index = ?18, completed_iterations = ?19, current_item_key = ?20, item_count = ?21, empty_input = ?22, selected_branch = ?23, decision_id = ?24, waiting_child_path = ?25, reconciliation_verdict = ?26, next_reconcile_at = ?27, state_version = ?28, updated_at = ?29 WHERE id = ?30",
        params![
            node.parent_path,
            node.kind,
            node.action_type,
            node.step_key,
            node.status,
            node.attempt,
            node.max_attempts,
            node.next_attempt_at,
            node.idempotency_key,
            node.logical_operation_id,
            node.locked_by,
            node.fence_generation,
            node.lease_expires_at,
            node.input_ref,
            node.output_ref,
            node.error_code,
            node.next_child_index,
            node.iteration_index,
            node.completed_iterations,
            node.current_item_key,
            node.item_count,
            node.empty_input,
            node.selected_branch,
            node.decision_id,
            node.waiting_child_path,
            node.reconciliation_verdict,
            node.next_reconcile_at,
            node.state_version + 1,
            now,
            node.id,
        ],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

/// A loop iteration row (`workflow_loop_items`).
#[derive(Clone, Debug)]
struct LoopItemRow {
    iteration_index: i64,
    item_key: String,
    status: String,
}

fn load_loop_items(
    conn: &Connection,
    instance_id: &str,
    loop_path: &str,
) -> Result<Vec<LoopItemRow>, ApiError> {
    let mut stmt = conn
        .prepare(
            "SELECT iteration_index, item_key, status FROM workflow_loop_items WHERE instance_id = ?1 AND loop_path = ?2 ORDER BY iteration_index ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![instance_id, loop_path], |r| {
            Ok(LoopItemRow {
                iteration_index: r.get(0)?,
                item_key: r.get(1)?,
                status: r.get(2)?,
            })
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(ApiError::from)?);
    }
    Ok(out)
}

fn ensure_loop_item(
    conn: &Connection,
    instance_id: &str,
    loop_path: &str,
    iteration_index: i64,
    item_key: &str,
) -> Result<(), ApiError> {
    let id = format!("wf-loopitem-{}", crypto::new_uuid());
    conn.execute(
        "INSERT OR IGNORE INTO workflow_loop_items(id, instance_id, loop_path, iteration_index, item_key, status) VALUES (?1, ?2, ?3, ?4, ?5, 'pending')",
        params![id, instance_id, loop_path, iteration_index, item_key],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

fn set_loop_item_status(
    conn: &Connection,
    instance_id: &str,
    loop_path: &str,
    iteration_index: i64,
    status: &str,
) -> Result<(), ApiError> {
    conn.execute(
        "UPDATE workflow_loop_items SET status = ?1 WHERE instance_id = ?2 AND loop_path = ?3 AND iteration_index = ?4",
        params![status, instance_id, loop_path, iteration_index],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

/// Record a branch decision (`workflow_branch_decisions`). The row
/// stores the condition, the selected branch, the referenced paths
/// and a SHA-256 hash of the resolved values — never the values
/// themselves (Gate 1: decision records store paths + hash).
fn record_branch_decision(
    conn: &Connection,
    instance_id: &str,
    node_path: &str,
    condition_json: &Value,
    selected_branch: &str,
    referenced_paths: &[String],
    input_hash: &str,
) -> Result<String, ApiError> {
    let id = format!("wf-decision-{}", crypto::new_uuid());
    let now = now_str();
    conn.execute(
        "INSERT INTO workflow_branch_decisions(id, instance_id, node_path, condition_json, selected_branch, referenced_paths_json, input_hash, evaluated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![id, instance_id, node_path, condition_json.to_string(), selected_branch, serde_json::to_string(referenced_paths).unwrap_or_else(|_| "[]".to_string()), input_hash, now],
    )
    .map_err(ApiError::from)?;
    Ok(id)
}

fn load_branch_decision(
    conn: &Connection,
    instance_id: &str,
    node_path: &str,
) -> Result<Option<(String, String)>, ApiError> {
    conn.query_row(
        "SELECT selected_branch, id FROM workflow_branch_decisions WHERE instance_id = ?1 AND node_path = ?2",
        params![instance_id, node_path],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(ApiError::from)
}

/// Load all workflow variables for an instance (`vars.*`).
fn load_variables(
    conn: &Connection,
    instance_id: &str,
) -> Result<std::collections::HashMap<String, Value>, ApiError> {
    let mut stmt = conn
        .prepare("SELECT name, value_json FROM workflow_variables WHERE instance_id = ?1")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![instance_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(ApiError::from)?;
    let mut out = std::collections::HashMap::new();
    for r in rows {
        let (name, value_json) = r.map_err(ApiError::from)?;
        if let Ok(v) = serde_json::from_str(&value_json) {
            out.insert(name, v);
        }
    }
    Ok(out)
}

/// W10: the persisted executed-leaf counter for an instance
/// (`workflow_instances.executed_steps`, v25). Incremented inside
/// each leaf completion tx; read at advance start (interpreter)
/// or before each step (legacy flat path) for the 5,000-step cap.
fn persisted_executed_steps(conn: &Connection, instance_id: &str) -> Result<i64, ApiError> {
    conn.query_row(
        "SELECT executed_steps FROM workflow_instances WHERE id = ?1",
        params![instance_id],
        |r| r.get(0),
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::unknown(format!("Workflow instance not found: {instance_id}")))
}

/// W10: increment the persisted executed-leaf counter. Called
/// inside the leaf completion tx so a crash rolls the increment
/// back with the completion (the counter never counts a leaf
/// whose completion did not commit, and never misses one that
/// did).
fn increment_executed_steps(conn: &Connection, instance_id: &str) -> Result<(), ApiError> {
    conn.execute(
        "UPDATE workflow_instances SET executed_steps = executed_steps + 1, updated_at = ?1 WHERE id = ?2",
        params![now_str(), instance_id],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

/// W10 (OD-13): truncate an output detail to the 4,000-char cap.
/// Chars, not bytes — the cap is a character cap.
fn truncate_output_detail(detail: &str) -> String {
    if detail.chars().count() <= MAX_OUTPUT_DETAIL_CHARS {
        detail.to_string()
    } else {
        detail.chars().take(MAX_OUTPUT_DETAIL_CHARS).collect()
    }
}

/// W10 (OD-13 + Gate 4 §1.3): prepare a leaf detail for
/// persistence — truncate to 4,000 chars FIRST, then secret-scan
/// the truncated text. A secret-shaped detail is refused
/// (`OUTPUT_REJECTED` at the call site; the value is never
/// persisted), never truncated into safety. Returns the detail
/// to persist, or the refusal message (field path only, never
/// the value).
fn prepare_output_detail(detail: &str, step_key: &str) -> Result<String, String> {
    let truncated = truncate_output_detail(detail);
    crate::secret_scan::scan_text(&truncated).map_err(|_| {
        format!(
            "step '{step_key}' output refused by secret scan (steps.{step_key}.output): secret-shaped output is never persisted"
        )
    })?;
    Ok(truncated)
}

/// W10 (OD-13): check the variable caps for a pending write —
/// single value ≤ 4 KiB and scope total ≤ 64 KiB, both in
/// serialized-JSON bytes. Re-setting an existing name replaces
/// its old value in the total. `Ok(None)` = within caps;
/// `Ok(Some(message))` = refused, message names the limit and
/// the value; `Err` = the check itself failed (DB error — never
/// reported as a limit refusal).
fn check_variable_caps(
    conn: &Connection,
    instance_id: &str,
    name: &str,
    value_json_len: usize,
) -> Result<Option<String>, ApiError> {
    if value_json_len > MAX_VARIABLE_VALUE_BYTES {
        return Ok(Some(format!(
            "variable '{name}' value is {value_json_len} bytes, exceeding the {MAX_VARIABLE_VALUE_BYTES}-byte (4 KiB) variable value limit"
        )));
    }
    let total: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(LENGTH(CAST(value_json AS BLOB))), 0) FROM workflow_variables WHERE instance_id = ?1",
            params![instance_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    let replaced: i64 = conn
        .query_row(
            "SELECT COALESCE(LENGTH(CAST(value_json AS BLOB)), 0) FROM workflow_variables WHERE instance_id = ?1 AND name = ?2",
            params![instance_id, name],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?
        .flatten()
        .unwrap_or(0);
    let new_total = total - replaced + value_json_len as i64;
    if new_total > MAX_VARIABLES_TOTAL_BYTES as i64 {
        return Ok(Some(format!(
            "setting variable '{name}' would take the instance's variables to {new_total} bytes, exceeding the {MAX_VARIABLES_TOTAL_BYTES}-byte (64 KiB) variables total limit"
        )));
    }
    Ok(None)
}

/// Write a workflow variable (`vars.<name>`). The value is scanned
/// for secret material before it is stored (a variable must never
/// be a secret carrier); the row records the setter node path and a
/// checkpoint sequence. Upsert: re-setting a variable replaces its
/// value (the latest write wins). W10 (OD-13): the value and the
/// scope total are size-capped before the scan and the write.
fn set_variable_row(
    conn: &Connection,
    instance_id: &str,
    name: &str,
    value: &Value,
    set_by_node_path: &str,
) -> Result<(), ApiError> {
    let value_json = serde_json::to_string(value)
        .map_err(|_| ApiError::validation("workflow variable value is not serialisable"))?;
    // W10 (OD-13): size caps before the scan and the write — an
    // oversized value is refused, never truncated.
    if let Some(message) = check_variable_caps(conn, instance_id, name, value_json.len())? {
        return Err(ApiError::validation(message));
    }
    crate::secret_scan::scan_json(value, &format!("vars.{name}"))?;
    let value_hash = crypto::sha256_hex(&value_json);
    let seq: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(checkpoint_seq), 0) FROM workflow_variables WHERE instance_id = ?1",
            params![instance_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?
        .flatten()
        .unwrap_or(0);
    let now = now_str();
    conn.execute(
        "INSERT INTO workflow_variables(instance_id, name, value_json, value_hash, set_by_node_path, checkpoint_seq, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT(instance_id, name) DO UPDATE SET value_json = excluded.value_json, value_hash = excluded.value_hash, set_by_node_path = excluded.set_by_node_path, checkpoint_seq = excluded.checkpoint_seq, updated_at = excluded.updated_at",
        params![instance_id, name, value_json, value_hash, set_by_node_path, seq + 1, now],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

/// Write the immutable start-inputs row (`workflow_instance_inputs`,
/// D-14). Event-triggered starts supply the real trigger event id
/// and envelope; manual starts store NULL for `trigger_event_id`
/// and a minimal `{"eventType": "manual"}` envelope descriptor
/// (hashed for `trigger_envelope_hash`, which is NOT NULL). No
/// synthetic trigger event id is ever invented. The existing
/// `workflow_instances.trigger_event_id` column (TEXT NOT NULL from
/// v16) is supplied by the start path's own contract
/// (`manual-<uuid>` for manual starts, the real event id for
/// event-triggered starts) and is NOT altered here.
///
/// W10 (OD-13 payload caps, enforced here — the single choke point
/// for both start paths): input > 64 KiB and delegation > 16 KiB
/// refuse the start with the limit named (never truncated); a
/// trigger envelope > 64 KiB is archived content-addressed in
/// `workflow_trigger_archive` (same tx as the instance creation)
/// and the inputs row stores only its hash + ref.
#[allow(clippy::too_many_arguments)]
fn write_instance_inputs(
    conn: &Connection,
    instance_id: &str,
    input: &Value,
    trigger_event_id: Option<&str>,
    trigger_envelope: Option<&Value>,
    definition_id: &str,
    definition_version: i64,
    catalogue_version: i64,
    started_by: &str,
    authorized_by: Option<&str>,
    delegation_json: Option<&Value>,
    chain_depth: i64,
) -> Result<(), ApiError> {
    // W10 (OD-13): input and delegation caps refuse the start.
    let input_str = input.to_string();
    if input_str.len() > MAX_INSTANCE_INPUT_BYTES {
        return Err(ApiError::validation(format!(
            "workflow instance input is {} bytes, exceeding the {MAX_INSTANCE_INPUT_BYTES}-byte (64 KiB) input limit",
            input_str.len()
        )));
    }
    let delegation_str = delegation_json.map(|v| v.to_string());
    if let Some(d) = &delegation_str {
        if d.len() > MAX_DELEGATION_BYTES {
            return Err(ApiError::validation(format!(
                "workflow delegation is {} bytes, exceeding the {MAX_DELEGATION_BYTES}-byte (16 KiB) delegation limit",
                d.len()
            )));
        }
    }
    let envelope_json = match trigger_envelope {
        Some(e) => e.clone(),
        None => json!({"eventType": "manual"}),
    };
    let envelope_str = serde_json::to_string(&envelope_json)
        .map_err(|_| ApiError::validation("trigger envelope is not serialisable"))?;
    let envelope_hash = crypto::sha256_hex(&envelope_str);
    let now = now_str();
    // W10 (OD-13): an oversized envelope is archived
    // content-addressed (same tx as the instance creation — the
    // caller wraps this in `in_tx`); the inputs row then stores
    // only the hash + ref, never a truncated envelope.
    let (envelope_inline, envelope_ref): (Option<&str>, Option<&str>) = if envelope_str.len()
        > MAX_TRIGGER_ENVELOPE_BYTES
    {
        conn.execute(
                "INSERT OR IGNORE INTO workflow_trigger_archive(envelope_hash, envelope_json, first_seen_at) VALUES (?1, ?2, ?3)",
                params![envelope_hash, envelope_str, now],
            )
            .map_err(ApiError::from)?;
        (None, Some(envelope_hash.as_str()))
    } else {
        (Some(envelope_str.as_str()), None)
    };
    conn.execute(
        "INSERT OR IGNORE INTO workflow_instance_inputs(instance_id, input_json, trigger_event_id, trigger_envelope_json, trigger_envelope_hash, trigger_envelope_ref, definition_id, definition_version, catalogue_version, started_by, authorized_by, delegation_json, chain_depth, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            instance_id,
            input_str,
            trigger_event_id,
            envelope_inline,
            envelope_hash,
            envelope_ref,
            definition_id,
            definition_version,
            catalogue_version,
            started_by,
            authorized_by,
            delegation_str,
            chain_depth,
            now,
        ],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

/// Per-advance interpreter context: the instance's input, trigger
/// event, step outputs, loop/parallel outputs, variables, and the
/// current loop items. Rebuilt from durable rows at the start of
/// every advance call, so a resume after a crash sees exactly what
/// completed before it.
struct InterpCtx {
    instance_id: String,
    definition_id: String,
    definition_version: i64,
    input: Value,
    trigger_event: Value,
    /// step_key -> output (the leaf detail string, or the structured
    /// output JSON for a container node). For a key executed in
    /// several loop iterations, this is the most recent completed
    /// iteration's output.
    step_outputs: std::collections::HashMap<String, Value>,
    /// loop key -> keyed output map (item_key -> iteration output).
    loop_outputs: std::collections::HashMap<String, Value>,
    /// parallel key -> keyed output map (branch_key -> branch entry).
    parallel_outputs: std::collections::HashMap<String, Value>,
    /// bare variable name -> value (`vars.*`).
    vars: std::collections::HashMap<String, Value>,
    /// loop key -> the current iteration's item value
    /// (`steps.<loopKey>.item`).
    current_items: std::collections::HashMap<String, Value>,
    /// Leaves executed in this advance call (bounded by the advance
    /// guard). W10's 5,000-step cap is enforced against
    /// `executed_steps_base + executed_leaves` before each leaf
    /// execution.
    executed_leaves: i64,
    /// W10: the persisted executed-leaf counter
    /// (`workflow_instances.executed_steps`) as of this advance
    /// call's start. Snapshotted once: completions in this call
    /// increment both the persisted counter (in their outcome tx)
    /// and `executed_leaves`, so the cap check adds the two
    /// without double-counting.
    executed_steps_base: i64,
    /// Automation Studio Phase 2 (W5, OD-12/OD-20): true when this
    /// context walks the compensation tree (node paths under
    /// `compensation.<key>`), false for the forward run. In
    /// compensation mode the interpreter never sets the instance
    /// back to `running`/`waiting`, never creates a timer row, and
    /// a failed node is skipped (record-and-continue) instead of
    /// failing the run — the instance is already terminal (`failed`).
    compensation: bool,
}

impl InterpCtx {
    fn new(conn: &Connection, instance: &WorkflowInstance) -> Result<InterpCtx, ApiError> {
        let state: Value = serde_json::from_str(&instance.state_json).unwrap_or(json!({}));
        let input = state.get("input").cloned().unwrap_or(json!({}));
        let trigger_event = state.get("triggerEvent").cloned().unwrap_or(Value::Null);
        let vars = load_variables(conn, &instance.id)?;
        // Step outputs from completed node rows. A leaf's output is
        // its detail string; a container's output is its structured
        // JSON (loop keyed map / parallel keyed map / condition
        // branch map). For a key with several completed nodes (loop
        // iterations), the last one in path order wins.
        let mut step_outputs: std::collections::HashMap<String, Value> =
            std::collections::HashMap::new();
        let mut loop_outputs: std::collections::HashMap<String, Value> =
            std::collections::HashMap::new();
        let mut parallel_outputs: std::collections::HashMap<String, Value> =
            std::collections::HashMap::new();
        for node in load_exec_nodes_for_instance(conn, &instance.id)? {
            if node.status != "completed" {
                continue;
            }
            let Some(key) = &node.step_key else { continue };
            let Some(output_ref) = &node.output_ref else {
                continue;
            };
            let value: Value = serde_json::from_str(output_ref)
                .unwrap_or_else(|_| Value::String(output_ref.clone()));
            step_outputs.insert(key.clone(), value.clone());
            match node.kind.as_str() {
                "loop" => {
                    loop_outputs.insert(key.clone(), value);
                }
                "parallel" => {
                    parallel_outputs.insert(key.clone(), value);
                }
                _ => {}
            }
        }
        let executed_steps_base = persisted_executed_steps(conn, &instance.id)?;
        Ok(InterpCtx {
            instance_id: instance.id.clone(),
            definition_id: instance.definition_id.clone(),
            definition_version: instance.definition_version,
            input,
            trigger_event,
            step_outputs,
            loop_outputs,
            parallel_outputs,
            vars,
            current_items: std::collections::HashMap::new(),
            executed_leaves: 0,
            executed_steps_base,
            compensation: false,
        })
    }
}

/// JSON equality matching `events::json_eq`: numbers compare by
/// f64, everything else by value equality.
fn workflow_json_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x
            .as_f64()
            .zip(y.as_f64())
            .map(|(x, y)| x == y)
            .unwrap_or(false),
        _ => a == b,
    }
}

/// Array membership with the same numeric cross-type equality as
/// `workflow_json_eq` (`5` is in `[5.0]`). Shared by `in` and
/// `not_in` (the latter negates it).
fn workflow_json_in(actual: &Value, want: &Value) -> bool {
    want.as_array()
        .map(|arr| arr.iter().any(|v| workflow_json_eq(actual, v)))
        .unwrap_or(false)
}

/// Gate 4 §2.3: max serialized condition size (characters) and max
/// nesting depth (levels) for workflow conditions. Enforced at
/// definition validation (`validate_workflow_condition`) and
/// re-checked at runtime by the evaluator (defence in depth).
pub(crate) const MAX_EXPRESSION_CHARS: usize = 4000;
pub(crate) const MAX_CONDITION_DEPTH: usize = 12;

/// Resolve a dotted field path against a JSON root object. Returns
/// `None` when any part is missing (distinct from a present null).
fn resolve_dotted(root: &Value, field: &str) -> Option<Value> {
    let mut cur = root.clone();
    for part in field.split('.') {
        match cur {
            Value::Object(ref map) => cur = map.get(part)?.clone(),
            Value::Array(ref items) => {
                // Numeric index into an array (e.g. `inputs.devices.0`).
                let idx: usize = part.parse().ok()?;
                cur = items.get(idx)?.clone();
            }
            _ => return None,
        }
    }
    Some(cur)
}

/// Collect the field paths a condition references (for the branch
/// decision record's `referenced_paths_json`).
fn condition_referenced_paths(cond: &Value, out: &mut Vec<String>) {
    let Some(obj) = cond.as_object() else {
        return;
    };
    if let Some(all) = obj.get("all").and_then(|v| v.as_array()) {
        for c in all {
            condition_referenced_paths(c, out);
        }
    }
    if let Some(any) = obj.get("any").and_then(|v| v.as_array()) {
        for c in any {
            condition_referenced_paths(c, out);
        }
    }
    if let Some(not) = obj.get("not") {
        condition_referenced_paths(not, out);
    }
    if let Some(field) = obj.get("field").and_then(|v| v.as_str()) {
        out.push(field.to_string());
    }
    if let Some(Value::String(s)) = obj.get("value") {
        if s.starts_with("{{") && s.ends_with("}}") {
            out.push(s[2..s.len() - 2].trim().to_string());
        }
    }
}

/// Resolve a workflow field path (`trigger.*` / `inputs.*` /
/// `vars.*` / `steps.<key>.output` / `steps.<key>.item` / `run.*` /
/// `error.*`) against the interpreter context. Returns `None` when
/// the path does not exist.
fn resolve_workflow_field(ctx: &InterpCtx, field: &str) -> Option<Value> {
    let (ns, rest) = field.split_once('.').unwrap_or((field, ""));
    match ns {
        "trigger" => {
            if ctx.trigger_event.is_null() {
                return None;
            }
            resolve_dotted(&ctx.trigger_event, rest)
        }
        "inputs" => resolve_dotted(&ctx.input, rest),
        "vars" => {
            let (name, tail) = rest.split_once('.').unwrap_or((rest, ""));
            let base = ctx.vars.get(name)?.clone();
            if tail.is_empty() {
                Some(base)
            } else {
                resolve_dotted(&base, tail)
            }
        }
        "steps" => {
            let (key, tail) = rest.split_once('.').unwrap_or((rest, ""));
            match tail {
                "output" => ctx.step_outputs.get(key).cloned(),
                "item" => ctx.current_items.get(key).cloned(),
                _ => None,
            }
        }
        "run" => match rest {
            "instanceId" => Some(Value::String(ctx.instance_id.clone())),
            "definitionId" => Some(Value::String(ctx.definition_id.clone())),
            "definitionVersion" => Some(json!(ctx.definition_version)),
            _ => None,
        },
        "error" => None,
        _ => None,
    }
}

/// Evaluate a `control.condition` condition against the interpreter
/// context. The 9 shared operators (`==`, `!=`, `<`, `<=`, `>`, `>=`,
/// `in`, `contains`, `exists`) behave exactly like
/// `events::eval_condition` — proved by the shared conformance
/// fixture (`rust/fixtures/expression_conformance_v1.json`, W9) —
/// plus the 7 new v1 workflow operators (`not_in`, `missing`,
/// `is_empty`, `is_true`, `is_false`, `starts_with`, `ends_with`).
/// `matches` and `changed` are deferred to v1.1 (G4-OD-1, G4-OD-3):
/// validation refuses them and the evaluator returns false for them
/// (fail-closed backstop, never true). Same `all`/`any`/`not`
/// compounds as the event evaluator. Difference: a field that does
/// not exist FAILS the evaluation (`CONDITION_EVAL_FAILED`, retryable
/// false) instead of silently evaluating against null — a condition
/// over a missing value has no branch to take, and there is no
/// default branch. `exists` and `missing` are the exceptions: they
/// test presence, so a missing field is simply "does not exist" (and
/// a field resolving to Null counts as missing for both). Nesting
/// deeper than `MAX_CONDITION_DEPTH` levels fails the evaluation
/// (runtime re-check of the validation cap, Gate 4 §2.3).
fn workflow_eval_condition(cond: &Value, ctx: &InterpCtx) -> Result<bool, ApiError> {
    workflow_eval_condition_depth(cond, ctx, 1)
}

fn workflow_eval_condition_depth(
    cond: &Value,
    ctx: &InterpCtx,
    depth: usize,
) -> Result<bool, ApiError> {
    let cond_failed = |msg: String| ApiError::validation(format!("CONDITION_EVAL_FAILED: {msg}"));
    if depth > MAX_CONDITION_DEPTH {
        return Err(cond_failed(format!(
            "condition nesting exceeds {MAX_CONDITION_DEPTH} levels"
        )));
    }
    // A non-object condition evaluates to false, matching
    // `events::eval_condition` (which returns false for a non-object
    // condition): the shared conformance fixture pins this
    // (`not-non-object`: `{"not": 42}` is true, because `not` negates
    // the false of its non-object operand). Validation refuses
    // non-object conditions at definition save time, so this arm is
    // only reachable from the fixture harness and direct calls —
    // never from a validated definition.
    let Some(obj) = cond.as_object() else {
        return Ok(false);
    };
    if let Some(all) = obj.get("all").and_then(|v| v.as_array()) {
        for c in all {
            if !workflow_eval_condition_depth(c, ctx, depth + 1)? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    if let Some(any) = obj.get("any").and_then(|v| v.as_array()) {
        for c in any {
            if workflow_eval_condition_depth(c, ctx, depth + 1)? {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    if let Some(not) = obj.get("not") {
        return Ok(!workflow_eval_condition_depth(not, ctx, depth + 1)?);
    }
    let (Some(field), Some(op)) = (
        obj.get("field").and_then(|v| v.as_str()),
        obj.get("op").and_then(|v| v.as_str()),
    ) else {
        return Err(cond_failed(
            "condition needs a 'field' and an 'op'".to_string(),
        ));
    };
    // The expected value: a literal, or a whole-string `{{path}}`
    // template resolved against the context.
    let want: Value = match obj.get("value") {
        Some(Value::String(s)) if s.starts_with("{{") && s.ends_with("}}") => {
            let path = s[2..s.len() - 2].trim();
            resolve_workflow_field(ctx, path).ok_or_else(|| {
                cond_failed(format!(
                    "condition value template '{path}' does not resolve"
                ))
            })?
        }
        Some(v) => v.clone(),
        None => Value::Null,
    };
    if op == "exists" {
        // Present AND not Null — the same rule as
        // `events::eval_condition` (Gate 4 §2.2): a field resolving to
        // Null does not exist. (W9 conformance fix: `is_some()` alone
        // counted an explicit Null as existing, which disagreed with
        // the event evaluator on the shared fixture's null case.)
        let exists = matches!(resolve_workflow_field(ctx, field), Some(v) if !v.is_null());
        return Ok(if want.as_bool().unwrap_or(true) {
            exists
        } else {
            !exists
        });
    }
    if op == "missing" {
        // Mirror `exists`: a missing field, or a field resolving to
        // Null, counts as missing. Optional boolean `value` (default
        // true) inverts, exactly like `exists`.
        let missing = match resolve_workflow_field(ctx, field) {
            None => true,
            Some(Value::Null) => true,
            Some(_) => false,
        };
        return Ok(if want.as_bool().unwrap_or(true) {
            missing
        } else {
            !missing
        });
    }
    let actual = resolve_workflow_field(ctx, field)
        .ok_or_else(|| cond_failed(format!("condition field '{field}' does not exist")))?;
    Ok(match op {
        "==" => workflow_json_eq(&actual, &want),
        "!=" => !workflow_json_eq(&actual, &want),
        "in" => workflow_json_in(&actual, &want),
        "not_in" => !workflow_json_in(&actual, &want),
        "contains" => match (&actual, &want) {
            (Value::String(h), Value::String(n)) => h.contains(n.as_str()),
            (Value::Array(items), v) => items.iter().any(|i| workflow_json_eq(i, v)),
            _ => false,
        },
        "is_empty" => match &actual {
            Value::String(s) => s.is_empty(),
            Value::Array(items) => items.is_empty(),
            _ => false,
        },
        "is_true" => matches!(actual, Value::Bool(true)),
        "is_false" => matches!(actual, Value::Bool(false)),
        "starts_with" => match (&actual, &want) {
            (Value::String(h), Value::String(n)) => h.starts_with(n.as_str()),
            _ => false,
        },
        "ends_with" => match (&actual, &want) {
            (Value::String(h), Value::String(n)) => h.ends_with(n.as_str()),
            _ => false,
        },
        "<" | "<=" | ">" | ">=" => {
            let ord = match (&actual, &want) {
                (Value::Number(a), Value::Number(b)) => a
                    .as_f64()
                    .zip(b.as_f64())
                    .and_then(|(a, b)| a.partial_cmp(&b)),
                (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
                _ => None,
            };
            matches!(
                (ord, op),
                (Some(std::cmp::Ordering::Less), "<" | "<=")
                    | (Some(std::cmp::Ordering::Equal), "<=" | ">=")
                    | (Some(std::cmp::Ordering::Greater), ">" | ">=")
            )
        }
        _ => false,
    })
}

/// Materialise a loop's items into `(item_key, item_value)` pairs.
/// A `count` loop yields `count` iterations with item keys
/// `0..count-1` and values equal to the iteration indices. An
/// `items` literal array yields one iteration per element, with the
/// item key being the element's string/number form (or the index
/// when the element is an object/array/bool/null). An `items`
/// expression string `{{path}}` resolves against the context and
/// must yield an array. The list is materialised ONCE (keys only
/// are persisted in `workflow_loop_items`; payloads are never
/// stored there). The item count is capped at
/// `MAX_LOOP_ITERATIONS`.
fn materialise_loop_items(
    node: &TreeNode,
    ctx: &InterpCtx,
) -> Result<Vec<(String, Value)>, ApiError> {
    if let Some(count) = node.loop_count {
        if !(0..=MAX_LOOP_ITERATIONS).contains(&count) {
            return Err(ApiError::validation(format!(
                "control.loop '{}' count {count} exceeds the {MAX_LOOP_ITERATIONS}-iteration cap",
                node.key
            )));
        }
        return Ok((0..count).map(|i| (i.to_string(), json!(i))).collect());
    }
    let items = node.loop_items.clone().unwrap_or(Value::Null);
    let arr: Vec<Value> = match &items {
        Value::Array(a) => a.clone(),
        Value::String(s) if s.starts_with("{{") && s.ends_with("}}") => {
            let path = s[2..s.len() - 2].trim();
            let resolved = resolve_workflow_field(ctx, path).ok_or_else(|| {
                ApiError::validation(format!(
                    "control.loop '{}' items expression '{path}' does not resolve",
                    node.key
                ))
            })?;
            resolved.as_array().cloned().ok_or_else(|| {
                ApiError::validation(format!(
                    "control.loop '{}' items expression '{path}' did not resolve to an array",
                    node.key
                ))
            })?
        }
        Value::String(s) => {
            return Err(ApiError::validation(format!(
                "control.loop '{}' items string '{s}' is not a {{{{...}}}} expression",
                node.key
            )));
        }
        _ => {
            return Err(ApiError::validation(format!(
                "control.loop '{}' needs 'items' as an expression string or a literal array",
                node.key
            )));
        }
    };
    if arr.len() as i64 > MAX_LOOP_ITERATIONS {
        return Err(ApiError::validation(format!(
            "control.loop '{}' has {} items, exceeding the {MAX_LOOP_ITERATIONS}-iteration cap",
            node.key,
            arr.len()
        )));
    }
    let mut seen_keys: Vec<String> = Vec::new();
    let mut out: Vec<(String, Value)> = Vec::new();
    for (i, item) in arr.into_iter().enumerate() {
        let base_key = match &item {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => i.to_string(),
        };
        // Item keys must be unique per loop (they identify the
        // iteration); a duplicate falls back to the index.
        let key = if seen_keys.contains(&base_key) {
            i.to_string()
        } else {
            base_key
        };
        seen_keys.push(key.clone());
        out.push((key, item));
    }
    Ok(out)
}

/// Outcome of advancing one sequence by one unit of work (one
/// leaf, or one parallel pass). `Progress` means one leaf executed
/// and more work remains; `Done` means the sequence is fully
/// complete (and no leaf was executed in this call).
enum OneOutcome {
    Done,
    Progress,
    Waiting,
    Paused,
    Failed { error_code: String, message: String },
}

/// Build a child node path from a parent path and a segment.
fn child_node_path(parent_path: &str, segment: &str) -> String {
    if parent_path.is_empty() {
        segment.to_string()
    } else {
        format!("{parent_path}.{segment}")
    }
}

/// Resolve a value's `{{...}}` templates against the interpreter
/// context (steps/vars/inputs/trigger), after the existing
/// `resolve_value` (which handles `$input.` and the built-in
/// placeholders). A whole-string `{{path}}` resolves to the value
/// itself (type preserved); an embedded template stringifies the
/// resolved value. An unresolvable path resolves to Null (the
/// action then fails honestly, as `$input.` does today).
fn resolve_value_interp(value: &Value, instance: &WorkflowInstance, ctx: &InterpCtx) -> Value {
    let resolved = resolve_value(value, instance);
    match &resolved {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.starts_with("{{")
                && trimmed.ends_with("}}")
                && trimmed.matches("{{").count() == 1
            {
                let path = trimmed[2..trimmed.len() - 2].trim();
                if let Some(v) = resolve_workflow_field(ctx, path) {
                    return v;
                }
                return Value::Null;
            }
            if s.contains("{{") {
                let mut out = s.clone();
                let mut rest = s.as_str();
                while let Some(start) = rest.find("{{") {
                    let after = &rest[start + 2..];
                    let Some(end) = after.find("}}") else { break };
                    let path = after[..end].trim();
                    let replacement = resolve_workflow_field(ctx, path)
                        .map(|v| match &v {
                            Value::String(s) => s.clone(),
                            other => serde_json::to_string(other).unwrap_or_default(),
                        })
                        .unwrap_or_default();
                    let token = &rest[start..start + 2 + end + 2];
                    out = out.replacen(token, &replacement, 1);
                    rest = &rest[start + 2 + end + 2..];
                }
                return Value::String(out);
            }
            resolved
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| resolve_value_interp(v, instance, ctx))
                .collect(),
        ),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                out.insert(k.clone(), resolve_value_interp(v, instance, ctx));
            }
            Value::Object(out)
        }
        _ => resolved,
    }
}

/// Collect the outputs of completed nodes under a path prefix as a
/// `{step_key: output}` map (used for condition-branch, loop
/// iteration and parallel-branch outputs).
fn outputs_under_prefix(
    conn: &Connection,
    instance_id: &str,
    prefix: &str,
) -> Result<Value, ApiError> {
    let nodes = load_exec_nodes_for_instance(conn, instance_id)?;
    let mut map = serde_json::Map::new();
    for node in nodes {
        if node.status != "completed" {
            continue;
        }
        if !node.node_path.starts_with(prefix) {
            continue;
        }
        // Only direct descendants' outputs (the prefix itself is the
        // container; its own output is recorded separately).
        if node.node_path == prefix {
            continue;
        }
        let Some(key) = &node.step_key else { continue };
        let Some(output_ref) = &node.output_ref else {
            continue;
        };
        let value: Value =
            serde_json::from_str(output_ref).unwrap_or_else(|_| Value::String(output_ref.clone()));
        map.insert(key.clone(), value);
    }
    Ok(Value::Object(map))
}

/// Mark a whole subtree as `skipped` (an untaken condition branch):
/// create a `skipped` node row for every node in the list (and
/// their descendants), so the tree shows they were not taken.
fn mark_subtree_skipped(
    conn: &Connection,
    instance_id: &str,
    nodes: &[TreeNode],
    parent_path: &str,
) -> Result<(), ApiError> {
    for node in nodes {
        let path = child_node_path(parent_path, &format!("steps.{}", node.key));
        let kind = if node.is_control() {
            node.action_type.trim_start_matches("control.").to_string()
        } else {
            "leaf".to_string()
        };
        let mut row = ensure_exec_node(
            conn,
            instance_id,
            &path,
            Some(parent_path),
            &kind,
            Some(&node.action_type),
            Some(&node.key),
            node.max_attempts,
        )?;
        if row.status != "skipped" {
            row.status = "skipped".to_string();
            save_exec_node(conn, &row)?;
        }
        match node.action_type.as_str() {
            CONTROL_CONDITION => {
                mark_subtree_skipped(conn, instance_id, &node.then_nodes, &format!("{path}.then"))?;
                mark_subtree_skipped(conn, instance_id, &node.else_nodes, &format!("{path}.else"))?;
            }
            CONTROL_LOOP => {
                // A skipped loop has no iterations; its body is
                // skipped once (iteration 0 placeholder path).
                mark_subtree_skipped(
                    conn,
                    instance_id,
                    &node.loop_body,
                    &format!("{path}.iterations[0]"),
                )?;
            }
            CONTROL_PARALLEL => {
                for (bkey, bnodes) in &node.branches {
                    mark_subtree_skipped(
                        conn,
                        instance_id,
                        bnodes,
                        &format!("{path}.branches.{bkey}"),
                    )?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// W10: the 5,000-executed-steps-per-instance cap check, run
/// before each leaf execution in the forward run. Compensation is
/// exempt — a capped instance must still be able to compensate
/// (the instance is already terminal; blocking compensation
/// leaves would leave it uncompensated). Returns the terminal
/// failure outcome when the cap is reached.
fn executed_step_cap_failure(ctx: &InterpCtx, step_key: &str) -> Option<OneOutcome> {
    if ctx.compensation {
        return None;
    }
    let total = ctx.executed_steps_base + ctx.executed_leaves;
    if total >= MAX_EXECUTED_STEPS_PER_INSTANCE {
        return Some(OneOutcome::Failed {
            error_code: "EXECUTED_STEP_LIMIT_EXCEEDED".to_string(),
            message: format!(
                "instance has executed {total} steps, reaching the {MAX_EXECUTED_STEPS_PER_INSTANCE}-executed-steps-per-instance limit; refusing to execute step '{step_key}'"
            ),
        });
    }
    None
}

/// Execute one leaf node (a non-control step) through its node row:
/// lock (own tx) → execute via `execute_step_action` → record the
/// outcome (own tx). Mirrors the flat path's lock/execute/record
/// shape, but the node row (not a `workflow_steps` row) is the
/// record. Returns `Progress` (completed), `Waiting`, `Paused`
/// (retryable failure, backoff set — the instance stays running and
/// a later advance retries), or `Failed`.
fn exec_leaf_node(
    engine: &Engine,
    ctx: &mut InterpCtx,
    node: &TreeNode,
    node_path: &str,
    parent_path: &str,
) -> Result<OneOutcome, ApiError> {
    let instance = load_instance(&engine.conn, &ctx.instance_id)?;
    let step = node.to_step_def();
    let mut row = ensure_exec_node(
        &engine.conn,
        &ctx.instance_id,
        node_path,
        Some(parent_path),
        "leaf",
        Some(&node.action_type),
        Some(&node.key),
        node.max_attempts,
    )?;
    // A failed row retries only when attempts remain AND the backoff
    // has elapsed (same rule as the flat path).
    if row.status == "failed" {
        if row.attempt >= row.max_attempts {
            return Ok(OneOutcome::Failed {
                error_code: row
                    .error_code
                    .clone()
                    .unwrap_or_else(|| "STEP_FAILED".to_string()),
                message: format!(
                    "leaf '{}' exhausted its {} attempts",
                    node.key, row.max_attempts
                ),
            });
        }
        if let Some(next_at) = &row.next_attempt_at {
            if let Some(t) = parse_rfc3339(next_at) {
                if chrono::Utc::now() < t {
                    return Ok(OneOutcome::Paused);
                }
            }
        }
    }
    // W10: the 5,000-executed-steps cap is checked before the
    // leaf executes (before the lock tx — a refused leaf takes
    // no lock and consumes no attempt). The instance fails
    // durably via the OneOutcome::Failed → fail_instance path.
    if let Some(failure) = executed_step_cap_failure(ctx, &node.key) {
        return Ok(failure);
    }
    // --- Lock the node (own transaction) ---
    let attempt_no = row.attempt + 1;
    let lease_until = (chrono::Utc::now() + chrono::Duration::seconds(STEP_LEASE_SECS))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let idempotency_key = format!("wf-node:{}:{}:{attempt_no}", ctx.instance_id, node_path);
    // The logical operation id is the per-node identity: the same
    // node retried keeps the same id (W3's rule, implemented here
    // for leaves so retries never mint a second identity).
    let logical_op_id = format!("wf-node:{}:{}", ctx.instance_id, node_path);
    // Resolve params against the interpreter context (steps/vars/
    // inputs/trigger templates), then lock.
    let resolved_params = resolve_value_interp(&step.params, &instance, ctx);
    let mut resolved_step = step.clone();
    resolved_step.params = resolved_params.clone();
    // W3 (Gate 2 §2.3 step 8): a retry must present the same
    // request under the same logical operation id. The first
    // dispatch stored the resolved request in `input_ref`; a retry
    // whose resolved request hashes differently is refused with
    // OPERATION_REQUEST_MISMATCH — an id must never be reused for a
    // different request. Rows with no stored request (pre-W3 rows)
    // adopt the current request at lock time below.
    if let Some(stored) = &row.input_ref {
        if request_hash(&resolved_params) != crypto::sha256_hex(stored) {
            let logical_id = row.logical_operation_id.clone().unwrap_or_default();
            return record_leaf_node_failed(
                engine,
                &instance,
                &mut row,
                node,
                attempt_no,
                "OPERATION_REQUEST_MISMATCH",
                &format!(
                    "leaf '{}' retry presents a different request under the same logical operation id ({logical_id}): the resolved params changed since the first dispatch; refusing rather than reusing the id for a different request",
                    node.key
                ),
                ctx.compensation,
            );
        }
    }
    // W3 (Gate 2 §2.4 / G2-OD-3): dispatch defence-in-depth —
    // refuse a non-idempotent external action on any attempt past
    // the first, or inside a loop iteration / parallel branch.
    // Validation refuses these definitions at save time; this is
    // the backstop for definitions saved before W3.
    if let Some((code, message)) = dispatch_refusal_for(
        &engine.conn,
        &node.action_type,
        &node.key,
        attempt_no,
        Some(node_path),
    )? {
        return record_leaf_node_failed(
            engine,
            &instance,
            &mut row,
            node,
            attempt_no,
            &code,
            &message,
            ctx.compensation,
        );
    }
    crash_point("before-lock-tx");
    // W4 (OD-14): the lock establishes the fence — locked_by is
    // this process's owner token and fence_generation is the parent
    // instance's CURRENT generation, so a later outcome write can
    // be conditional on both. The instance's ownership was
    // established (renew/claim) at the top of `advance_instance`.
    let fence_generation = current_owner_generation(&engine.conn, &ctx.instance_id)?;
    crate::itsm::in_tx(engine, |engine| {
        row.status = "running".to_string();
        row.attempt = attempt_no;
        row.idempotency_key = Some(idempotency_key.clone());
        row.logical_operation_id = Some(logical_op_id.clone());
        row.locked_by = Some(engine.owner_token.clone());
        row.fence_generation = fence_generation;
        row.lease_expires_at = Some(lease_until.clone());
        row.error_code = None;
        row.input_ref = Some(resolved_params.to_string());
        save_exec_node(&engine.conn, &row)?;
        // W5: in compensation mode the instance stays `failed` —
        // setting it back to `running` would reopen the forward
        // lifecycle. The node row still records the lock.
        if !ctx.compensation {
            set_instance_status(engine, &instance, "running", Some(&node.key), false)?;
        }
        emit_instance_event(
            engine,
            &instance,
            "molecule.workflow.step_started",
            json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": node.key, "actionType": node.action_type, "attempt": attempt_no, "maxAttempts": node.max_attempts}),
        )?;
        Ok(())
    })?;
    crash_point("after-lock-before-dispatch");
    // --- Execute the action (its own transaction) ---
    let inst_now = load_instance(&engine.conn, &ctx.instance_id)?;
    let outcome = execute_step_action(
        engine,
        &inst_now,
        &resolved_step,
        row.logical_operation_id.as_deref(),
    );
    ctx.executed_leaves += 1;
    // W10 (OD-13 + Gate 4 §1.3): the leaf detail is truncated to
    // 4,000 chars, then secret-scanned, before it is persisted or
    // exposed to downstream templates — persisted and in-memory
    // values agree across advance boundaries. A secret-shaped
    // detail fails the node terminally (OUTPUT_REJECTED, mirroring
    // the loop/parallel aggregated-output pattern); the value is
    // never persisted.
    let outcome = match outcome {
        StepOutcome::Completed { detail } => match prepare_output_detail(&detail, &node.key) {
            Ok(detail) => StepOutcome::Completed { detail },
            Err(message) => StepOutcome::Failed {
                error_code: "OUTPUT_REJECTED".to_string(),
                message,
                retryable: false,
            },
        },
        StepOutcome::Waiting { kind, detail } => match prepare_output_detail(&detail, &node.key) {
            Ok(detail) => StepOutcome::Waiting { kind, detail },
            Err(message) => StepOutcome::Failed {
                error_code: "OUTPUT_REJECTED".to_string(),
                message,
                retryable: false,
            },
        },
        failed => failed,
    };
    match outcome {
        StepOutcome::Completed { detail } => {
            crash_point("after-effect-before-outcome-tx");
            // W4 (OD-14 / OD-19): the outcome write is fenced
            // (0 rows → STALE_FENCE_REJECTED, never retried or
            // re-executed) and the audit row is inside the same tx
            // as the node row + event, so a kill at K5 rolls all
            // three back as a unit. A fence rejection is audited
            // (best-effort, after the rollback) and returned.
            let outcome = crate::itsm::in_tx(engine, |engine| {
                row.status = "completed".to_string();
                row.locked_by = None;
                row.lease_expires_at = None;
                row.output_ref = Some(detail.clone());
                save_exec_node_fenced(&engine.conn, &row, &engine.owner_token)?;
                // W10: the executed-leaf counter increments inside
                // the completion tx (a fence rejection or crash
                // rolls it back with the completion).
                increment_executed_steps(&engine.conn, &ctx.instance_id)?;
                crash_point("mid-outcome-tx");
                emit_instance_event(
                    engine,
                    &inst_now,
                    "molecule.workflow.step_completed",
                    json!({"instanceId": inst_now.id, "definitionId": inst_now.definition_id, "definitionVersion": inst_now.definition_version, "stepKey": node.key, "actionType": node.action_type, "attempt": attempt_no}),
                )?;
                // W5: in compensation mode a completed compensation
                // leaf also emits step_compensated in the same tx.
                // W8: the row's node_path is the compensated step's
                // address.
                if ctx.compensation {
                    emit_step_compensated(
                        engine,
                        &inst_now,
                        node,
                        &row.node_path,
                        attempt_no,
                        "completed",
                        None,
                    )?;
                }
                audit_row(
                    &engine.conn,
                    WORKFLOW_ACTOR_ID,
                    "workflow.step.completed",
                    &inst_now.id,
                    "success",
                    &format!("step '{}' ({})", node.key, node.action_type),
                )?;
                Ok(())
            });
            if let Err(e) = outcome {
                audit_stale_fence_rejection(engine, &inst_now.id, &e);
                return Err(e);
            }
            crash_point("after-outcome-tx");
            // W5 (K7): crash point mid-compensation, after a
            // compensation leaf's outcome is recorded.
            if ctx.compensation {
                crash_point("mid-compensation");
            }
            ctx.step_outputs
                .insert(node.key.clone(), Value::String(detail));
            Ok(OneOutcome::Progress)
        }
        StepOutcome::Waiting { kind, detail } => {
            if ctx.compensation {
                // W5 (OD-20): compensation has no waiting state. A
                // compensation step that returns Waiting is recorded
                // failed — no timer row, no instance status change,
                // no `waiting` event — and the compensation run walks
                // past it (record-and-continue). `record_leaf_node_failed`
                // emits step_failed + step_compensated + audit in the
                // outcome tx, and fires the mid-compensation crash
                // point.
                return record_leaf_node_failed(
                    engine,
                    &inst_now,
                    &mut row,
                    node,
                    attempt_no,
                    "WAITING_COMPENSATION_UNSUPPORTED",
                    &format!(
                        "compensation step '{}' returned Waiting ({kind}: {detail}) — waiting compensation is prohibited in v1 (OD-20); recorded failed, compensation continues",
                        node.key
                    ),
                    true,
                );
            }
            // wait.timer / wait.window create an owned timer row in
            // the SAME transaction as the waiting transition. The
            // timer purpose names the NODE path (not the step key),
            // so `process_timers` can complete the right iteration's
            // node: `timer-node:<node_path>` / `window-open-node:<node_path>`.
            let timer: Option<(String, String, String)> =
                if kind == "timer" || kind == "window" || kind == "checks-run" {
                    // A checks step waiting on a pending soak's final
                    // verdict owns a poll timer (D-V3/D-V11):
                    // process_timers polls the recorded run instead
                    // of completing the step.
                    let fire_at = if kind == "window" {
                        params_fire_at_window(&resolved_params)
                    } else if kind == "checks-run" {
                        Some(checks_poll_fire_at(&detail))
                    } else {
                        params_fire_at_timer(&resolved_params)
                    };
                    let fire_at = fire_at.unwrap_or_else(now_str);
                    let timer_id = format!("wf-timer-{}", crypto::new_uuid());
                    let purpose = if kind == "window" {
                        format!("window-open-node:{node_path}")
                    } else if kind == "checks-run" {
                        format!("checks-poll-node:{node_path}")
                    } else {
                        format!("timer-node:{node_path}")
                    };
                    Some((timer_id, fire_at, purpose))
                } else {
                    None
                };
            // W4 (OD-14 / OD-19): fenced outcome write + audit
            // inside the tx, as in the Completed arm.
            let outcome = crate::itsm::in_tx(engine, |engine| {
                if let Some((timer_id, fire_at, purpose)) = &timer {
                    engine.conn.execute(
                        "INSERT INTO workflow_timers(id, instance_id, fire_at, purpose, fired) VALUES (?1, ?2, ?3, ?4, 0)",
                        params![timer_id, ctx.instance_id, fire_at, purpose],
                    ).map_err(ApiError::from)?;
                }
                row.status = "waiting".to_string();
                row.locked_by = None;
                row.lease_expires_at = None;
                row.output_ref = Some(detail.clone());
                // W4 (OD-14): the waiting transition is fenced like
                // any outcome write — a reclaimed instance refuses it.
                save_exec_node_fenced(&engine.conn, &row, &engine.owner_token)?;
                set_instance_status(engine, &inst_now, "waiting", Some(&node.key), false)?;
                emit_instance_event(
                    engine,
                    &inst_now,
                    "molecule.workflow.waiting",
                    json!({"instanceId": inst_now.id, "definitionId": inst_now.definition_id, "definitionVersion": inst_now.definition_version, "stepKey": node.key, "actionType": node.action_type, "status": "waiting"}),
                )?;
                // W4 (OD-19): audit inside the transition tx.
                audit_row(
                    &engine.conn,
                    WORKFLOW_ACTOR_ID,
                    "workflow.step.waiting",
                    &inst_now.id,
                    "success",
                    &format!("step '{}' ({}) waiting", node.key, node.action_type),
                )?;
                Ok(())
            });
            if let Err(e) = outcome {
                audit_stale_fence_rejection(engine, &inst_now.id, &e);
                return Err(e);
            }
            Ok(OneOutcome::Waiting)
        }
        StepOutcome::Failed {
            error_code,
            message,
            retryable,
        } => {
            let attempts_left = attempt_no < node.max_attempts;
            if retryable && attempts_left {
                let delay = retry_delay_secs(attempt_no);
                let next_at = (chrono::Utc::now() + chrono::Duration::seconds(delay))
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                // W4 (OD-14 / OD-19): fenced outcome write + audit
                // inside the tx, as in the Completed arm.
                let outcome = crate::itsm::in_tx(engine, |engine| {
                    row.status = "failed".to_string();
                    row.next_attempt_at = Some(next_at.clone());
                    row.locked_by = None;
                    row.lease_expires_at = None;
                    row.error_code = Some(error_code.clone());
                    save_exec_node_fenced(&engine.conn, &row, &engine.owner_token)?;
                    emit_instance_event(
                        engine,
                        &inst_now,
                        "molecule.workflow.step_failed",
                        json!({"instanceId": inst_now.id, "definitionId": inst_now.definition_id, "definitionVersion": inst_now.definition_version, "stepKey": node.key, "actionType": node.action_type, "attempt": attempt_no, "errorCode": error_code}),
                    )?;
                    emit_instance_event(
                        engine,
                        &inst_now,
                        "molecule.workflow.step_retried",
                        json!({"instanceId": inst_now.id, "definitionId": inst_now.definition_id, "definitionVersion": inst_now.definition_version, "stepKey": node.key, "actionType": node.action_type, "attempt": attempt_no, "maxAttempts": node.max_attempts}),
                    )?;
                    audit_row(
                        &engine.conn,
                        WORKFLOW_ACTOR_ID,
                        "workflow.step.failed",
                        &inst_now.id,
                        "failed",
                        &format!(
                            "step '{}' attempt {attempt_no}: {error_code}: {message}",
                            node.key
                        ),
                    )?;
                    Ok(())
                });
                if let Err(e) = outcome {
                    audit_stale_fence_rejection(engine, &inst_now.id, &e);
                    return Err(e);
                }
                return Ok(OneOutcome::Paused);
            }
            record_leaf_node_failed(
                engine,
                &inst_now,
                &mut row,
                node,
                attempt_no,
                &error_code,
                &message,
                ctx.compensation,
            )
        }
    }
}

/// Advance one sequence by one unit of work (one leaf, or one
/// parallel pass). `parent_path` is the path prefix for this
/// sequence's nodes ("" for the top level). A child call returning
/// `Done` means that child is complete AND no leaf was executed in
/// this call, so the parent keeps walking to the next node; a child
/// returning `Progress` means one leaf executed and this call stops
/// here.
fn advance_sequence_one(
    engine: &Engine,
    ctx: &mut InterpCtx,
    nodes: &[TreeNode],
    parent_path: &str,
) -> Result<OneOutcome, ApiError> {
    for node in nodes {
        // W5: the top-level segment is `compensation.` in
        // compensation mode, `steps.` in the forward run. Child
        // paths inherit the root from parent_path, so only the top
        // level (an empty parent_path) switches; a child keeps the
        // `steps.` segment (`compensation.<cond>.then.steps.<key>`).
        let segment = if parent_path.is_empty() && ctx.compensation {
            format!("compensation.{}", node.key)
        } else {
            format!("steps.{}", node.key)
        };
        let node_path = child_node_path(parent_path, &segment);
        // A `state-check` node refuses to advance until a human
        // checks it (same rule as the flat path). A `waiting` LEAF
        // stops here (its signal/timer resolves it externally). A
        // `waiting` CONTAINER resumes: its wait means a child was
        // waiting, and that child may since have completed (signal /
        // timer delivery), so the container resets to `running` and
        // re-checks its children below — if a child is still
        // waiting, the dispatch returns Waiting again.
        if let Some(existing) = load_exec_node(&engine.conn, &ctx.instance_id, &node_path)? {
            match existing.status.as_str() {
                "completed" | "skipped" => continue,
                "waiting" => {
                    if node.is_control() {
                        let mut row = existing.clone();
                        row.status = "running".to_string();
                        row.waiting_child_path = None;
                        save_exec_node(&engine.conn, &row)?;
                    } else if is_checks_run_action_type(&node.action_type) && !ctx.compensation {
                        // Verify loop D-V3/D-V11: a waiting checks
                        // leaf polls its recorded run for the final
                        // verdict on advance (observe only, never a
                        // re-dispatch). Still pending -> stay
                        // waiting; final pass -> complete and walk
                        // on; final fail/unevaluated -> fail.
                        let instance = load_instance(&engine.conn, &ctx.instance_id)?;
                        let waiting_detail = existing.output_ref.clone().unwrap_or_default();
                        match poll_checks_run(engine, &instance, &node.action_type, &waiting_detail)
                        {
                            StepOutcome::Waiting { .. } => {
                                return Ok(OneOutcome::Waiting);
                            }
                            StepOutcome::Completed { detail } => {
                                let detail =
                                    prepare_output_detail(&detail, &node.key).unwrap_or(detail);
                                let transitioned = crate::itsm::in_tx(engine, |engine| {
                                    let rows = engine.conn.execute(
                                        "UPDATE workflow_exec_nodes SET status = 'completed', output_ref = ?1, locked_by = NULL, lease_expires_at = NULL, state_version = state_version + 1, updated_at = ?2 WHERE id = ?3 AND status = 'waiting'",
                                        params![detail, now_str(), existing.id],
                                    ).map_err(ApiError::from)?;
                                    if rows == 1 {
                                        increment_executed_steps(&engine.conn, &ctx.instance_id)?;
                                        emit_instance_event(
                                            engine,
                                            &instance,
                                            "molecule.workflow.step_completed",
                                            json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": node.key, "actionType": node.action_type, "attempt": existing.attempt}),
                                        )?;
                                        audit_row(
                                            &engine.conn,
                                            WORKFLOW_ACTOR_ID,
                                            "workflow.step.completed",
                                            &instance.id,
                                            "success",
                                            &format!(
                                                "step '{}' ({}) final verdict observed",
                                                node.key, node.action_type
                                            ),
                                        )?;
                                    }
                                    Ok(rows == 1)
                                })?;
                                if transitioned {
                                    ctx.step_outputs
                                        .insert(node.key.clone(), Value::String(detail));
                                    continue;
                                }
                                return Ok(OneOutcome::Waiting);
                            }
                            StepOutcome::Failed {
                                error_code,
                                message,
                                ..
                            } => {
                                let _ = crate::itsm::in_tx(engine, |engine| {
                                    engine.conn.execute(
                                        "UPDATE workflow_exec_nodes SET status = 'failed', error_code = ?1, locked_by = NULL, lease_expires_at = NULL, state_version = state_version + 1, updated_at = ?2 WHERE id = ?3 AND status = 'waiting'",
                                        params![error_code, now_str(), existing.id],
                                    ).map_err(ApiError::from)?;
                                    emit_instance_event(
                                        engine,
                                        &instance,
                                        "molecule.workflow.step_failed",
                                        json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": node.key, "actionType": node.action_type, "attempt": existing.attempt, "errorCode": error_code}),
                                    )?;
                                    audit_row(
                                        &engine.conn,
                                        WORKFLOW_ACTOR_ID,
                                        "workflow.step.failed",
                                        &instance.id,
                                        "failed",
                                        &format!(
                                            "step '{}' attempt {}: {error_code}: {message}",
                                            node.key, existing.attempt
                                        ),
                                    )?;
                                    Ok(())
                                });
                                return Ok(OneOutcome::Failed {
                                    error_code,
                                    message,
                                });
                            }
                        }
                    } else {
                        return Ok(OneOutcome::Waiting);
                    }
                }
                "state-check" => {
                    return Err(ApiError::validation(format!(
                        "Workflow instance {} node '{node_path}' is in state-check after a restart: check it with workflow.checkStep before any retry (never a blind re-execute)",
                        ctx.instance_id
                    )));
                }
                "uncertain" => {
                    // W4: an external-effect node whose outcome is
                    // unknown (a relay job exists but its result was
                    // never recorded) refuses to advance exactly like
                    // a state-check node — it is resolved by Gate 2
                    // reconciliation (W7) or by workflow.checkStep
                    // once W7 extends it to uncertain nodes, never
                    // by a blind re-execute.
                    return Err(ApiError::validation(format!(
                        "Workflow instance {} node '{node_path}' is uncertain after a restart (an external effect may have landed with no recorded outcome): resolve it with workflow reconciliation or workflow.checkStep before any retry (never a blind re-execute)",
                        ctx.instance_id
                    )));
                }
                "running" => {
                    // W3 (Gate 2 §2.3): an in-progress node starts
                    // no duplicate execution. A live lease means the
                    // outcome may still arrive — wait. An expired
                    // lease is fail-closed: the node needs recovery
                    // classification before any retry, never a blind
                    // re-execute. Control nodes fall through: a
                    // `running` container re-derives its position
                    // from its child rows on every entry and
                    // dispatches nothing itself, so re-entering it
                    // is safe.
                    if !node.is_control() {
                        if lease_is_live(&existing.lease_expires_at) {
                            return Ok(OneOutcome::Waiting);
                        }
                        return Err(ApiError::validation(format!(
                            "Workflow instance {} node '{node_path}' is 'running' with an expired lease after a restart: recovery must classify it before any retry (never a blind re-execute)",
                            ctx.instance_id
                        )));
                    }
                }
                "failed" => {
                    if ctx.compensation {
                        if node.is_control() {
                            // W5: a failed control node's failure is
                            // terminal and already recorded (condition
                            // eval failure, loop OUTPUT_REJECTED,
                            // parallel PARALLEL_BRANCH_FAILED /
                            // OUTPUT_REJECTED) — re-entering it would
                            // fail again forever. Record-and-continue:
                            // skip past it to the next node.
                            continue;
                        }
                        if existing.attempt >= existing.max_attempts {
                            // W5: a permanently-failed leaf is
                            // skipped (record-and-continue) — the
                            // compensation run walks past it to the
                            // next node; the failure is counted in
                            // the phase outcome.
                            continue;
                        }
                        // Attempts left: fall through to the dispatch
                        // below — exec_leaf_node retries (backoff
                        // elapsed) or returns Paused (backoff
                        // pending), exactly as in the forward run.
                    } else {
                        // Retryable-with-backoff is handled inside
                        // exec_leaf_node (it returns Paused); a failed
                        // node with no attempts left fails the sequence.
                        if existing.attempt >= existing.max_attempts {
                            return Ok(OneOutcome::Failed {
                                error_code: existing
                                    .error_code
                                    .clone()
                                    .unwrap_or_else(|| "STEP_FAILED".to_string()),
                                message: format!(
                                    "node '{}' exhausted its {} attempts",
                                    node.key, existing.max_attempts
                                ),
                            });
                        }
                        if let Some(next_at) = &existing.next_attempt_at {
                            if let Some(t) = parse_rfc3339(next_at) {
                                if chrono::Utc::now() < t {
                                    return Ok(OneOutcome::Paused);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        // Dispatch on the node kind. A container returning `Done`
        // means it completed without executing a leaf in this call,
        // so the walk continues to the next node; any other outcome
        // returns immediately (one leaf executed, or waiting/paused/
        // failed).
        let outcome = match node.action_type.as_str() {
            CONTROL_SET_VARIABLE => exec_set_variable(engine, ctx, node, &node_path, parent_path)?,
            CONTROL_CONDITION => {
                advance_condition_node(engine, ctx, node, &node_path, parent_path)?
            }
            CONTROL_LOOP => advance_loop_node(engine, ctx, node, &node_path, parent_path)?,
            CONTROL_PARALLEL => advance_parallel_node(engine, ctx, node, &node_path, parent_path)?,
            _ => {
                // Leaf step.
                exec_leaf_node(engine, ctx, node, &node_path, parent_path)?
            }
        };
        match outcome {
            OneOutcome::Done => continue,
            other => return Ok(other),
        }
    }
    Ok(OneOutcome::Done)
}

/// Advance a sequence to completion (or waiting/paused/failed) by
/// repeatedly advancing one unit of work. `guard` bounds the leaves
/// executed in this call (same 100 as the flat path's guard).
fn advance_sequence(
    engine: &Engine,
    ctx: &mut InterpCtx,
    nodes: &[TreeNode],
    parent_path: &str,
    guard: i64,
) -> Result<OneOutcome, ApiError> {
    let mut used = 0;
    loop {
        match advance_sequence_one(engine, ctx, nodes, parent_path)? {
            OneOutcome::Done => return Ok(OneOutcome::Done),
            OneOutcome::Progress => {
                used += 1;
                if used >= guard {
                    return Ok(OneOutcome::Paused);
                }
            }
            other => return Ok(other),
        }
    }
}

/// Execute a `control.set_variable` node: resolve the value against
/// the context, store it as `vars.<name>` (secret-scanned), and mark
/// the node completed with the value as its output.
fn exec_set_variable(
    engine: &Engine,
    ctx: &mut InterpCtx,
    node: &TreeNode,
    node_path: &str,
    parent_path: &str,
) -> Result<OneOutcome, ApiError> {
    let instance = load_instance(&engine.conn, &ctx.instance_id)?;
    let name = node.var_name.clone().unwrap_or_default();
    let raw_value = node.var_value.clone().unwrap_or(Value::Null);
    let value = resolve_value_interp(&raw_value, &instance, ctx);
    // W12 Gate 4: variables are never a secret carrier — a
    // $secretRef in the raw or resolved value is refused at
    // dispatch, like branch conditions and loop items.
    if let Err(e) = crate::secret_scan::refuse_secret_refs(&raw_value, "value")
        .and_then(|_| crate::secret_scan::refuse_secret_refs(&value, "value"))
    {
        return Ok(OneOutcome::Failed {
            error_code: "UNRESOLVED_SECRET_REFERENCE".to_string(),
            message: e.to_string(),
        });
    }
    // W10: the 5,000-executed-steps cap applies to set_variable
    // leaves too (checked before execution, as for action leaves).
    if let Some(failure) = executed_step_cap_failure(ctx, &node.key) {
        return Ok(failure);
    }
    // W10 (OD-13): the variable caps are pre-checked in the
    // forward run so a breach fails the instance durably
    // (VARIABLE_LIMIT_EXCEEDED via fail_instance) instead of
    // propagating an RPC error that would leave the instance
    // stuck running, re-failing every advance. In compensation
    // mode the tx runs and the existing record-and-continue error
    // path handles the refusal (set_variable_row re-checks as
    // defence in depth either way).
    if !ctx.compensation {
        let value_len = value.to_string().len();
        if let Some(message) =
            check_variable_caps(&engine.conn, &ctx.instance_id, &name, value_len)?
        {
            return Ok(OneOutcome::Failed {
                error_code: "VARIABLE_LIMIT_EXCEEDED".to_string(),
                message,
            });
        }
    }
    let mut row = ensure_exec_node(
        &engine.conn,
        &ctx.instance_id,
        node_path,
        Some(parent_path),
        "set_variable",
        Some(CONTROL_SET_VARIABLE),
        Some(&node.key),
        node.max_attempts,
    )?;
    let outcome = crate::itsm::in_tx(engine, |engine| {
        row.status = "running".to_string();
        row.attempt = 1;
        row.input_ref = Some(raw_value.to_string());
        save_exec_node(&engine.conn, &row)?;
        set_variable_row(&engine.conn, &ctx.instance_id, &name, &value, node_path)?;
        row.status = "completed".to_string();
        row.output_ref = Some(value.to_string());
        save_exec_node(&engine.conn, &row)?;
        // W10: set_variable completions count toward the
        // 5,000-executed-steps cap (increment inside the tx).
        increment_executed_steps(&engine.conn, &ctx.instance_id)?;
        emit_instance_event(
            engine,
            &instance,
            "molecule.workflow.step_completed",
            json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": node.key, "actionType": CONTROL_SET_VARIABLE, "attempt": 1}),
        )?;
        // W5: in compensation mode a completed set_variable also
        // emits step_compensated in the same tx.
        // W8: the row's node_path is the compensated step's address.
        if ctx.compensation {
            emit_step_compensated(
                engine,
                &instance,
                node,
                &row.node_path,
                1,
                "completed",
                None,
            )?;
        }
        Ok(())
    });
    if let Err(e) = outcome {
        if ctx.compensation {
            // W5: a compensation set_variable whose tx fails (e.g.
            // the secret scan in set_variable_row rejects a
            // runtime-resolved value — the literal is already
            // scanned at save time, so this is defence-in-depth)
            // is recorded failed and the run continues — the error
            // never propagates out of the compensation run.
            let err_msg = e.to_string();
            let _ = crate::itsm::in_tx(engine, |engine| {
                let mut failed_row = row.clone();
                failed_row.status = "failed".to_string();
                failed_row.error_code = Some("SET_VARIABLE_FAILED".to_string());
                save_exec_node(&engine.conn, &failed_row)?;
                emit_instance_event(
                    engine,
                    &instance,
                    "molecule.workflow.step_failed",
                    json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": node.key, "actionType": CONTROL_SET_VARIABLE, "attempt": 1, "errorCode": "SET_VARIABLE_FAILED"}),
                )?;
                emit_step_compensated(
                    engine,
                    &instance,
                    node,
                    &row.node_path,
                    1,
                    "failed",
                    Some("SET_VARIABLE_FAILED"),
                )?;
                audit_row(
                    &engine.conn,
                    WORKFLOW_ACTOR_ID,
                    "workflow.step.failed",
                    &instance.id,
                    "failed",
                    &format!("set_variable '{name}': SET_VARIABLE_FAILED: {err_msg}"),
                )?;
                Ok(())
            });
            return Ok(OneOutcome::Failed {
                error_code: "SET_VARIABLE_FAILED".to_string(),
                message: format!("set_variable '{name}' failed in compensation: {err_msg}"),
            });
        }
        return Err(e);
    }
    ctx.vars.insert(name, value.clone());
    ctx.step_outputs.insert(node.key.clone(), value);
    ctx.executed_leaves += 1;
    Ok(OneOutcome::Progress)
}

/// Advance a `control.condition` node by one unit of work. The
/// decision is evaluated once and recorded (condition + selected
/// branch + referenced paths + SHA-256 hash of the resolved values,
/// never the values); a resume reuses the recorded decision and
/// never re-evaluates. The untaken branch's nodes are recorded as
/// `skipped`.
fn advance_condition_node(
    engine: &Engine,
    ctx: &mut InterpCtx,
    node: &TreeNode,
    node_path: &str,
    parent_path: &str,
) -> Result<OneOutcome, ApiError> {
    let instance = load_instance(&engine.conn, &ctx.instance_id)?;
    let mut row = ensure_exec_node(
        &engine.conn,
        &ctx.instance_id,
        node_path,
        Some(parent_path),
        "condition",
        Some(CONTROL_CONDITION),
        Some(&node.key),
        node.max_attempts,
    )?;
    let selected: String = match load_branch_decision(&engine.conn, &ctx.instance_id, node_path)? {
        Some((branch, _)) => branch,
        None => {
            let condition = node.condition.clone().unwrap_or(json!({}));
            // Gate 4 A3: a $secretRef in a branch condition is refused
            // at dispatch, never evaluated — including in a
            // legacy-saved definition (the save-time scan allows the
            // sanctioned reference form, so only dispatch can catch
            // it). The refusal names the field path only.
            if let Err(e) = crate::secret_scan::refuse_secret_refs(&condition, "condition") {
                crate::itsm::in_tx(engine, |engine| {
                    row.status = "failed".to_string();
                    row.error_code = Some("UNRESOLVED_SECRET_REFERENCE".to_string());
                    save_exec_node(&engine.conn, &row)?;
                    emit_instance_event(
                        engine,
                        &instance,
                        "molecule.workflow.step_failed",
                        json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": node.key, "actionType": CONTROL_CONDITION, "attempt": 1, "errorCode": "UNRESOLVED_SECRET_REFERENCE"}),
                    )?;
                    Ok(())
                })?;
                return Ok(OneOutcome::Failed {
                    error_code: "UNRESOLVED_SECRET_REFERENCE".to_string(),
                    message: e.to_string(),
                });
            }
            let taken = match workflow_eval_condition(&condition, ctx) {
                Ok(v) => v,
                Err(e) => {
                    // Missing/invalid values: CONDITION_EVAL_FAILED
                    // (retryable false), no default branch.
                    crate::itsm::in_tx(engine, |engine| {
                        row.status = "failed".to_string();
                        row.error_code = Some("CONDITION_EVAL_FAILED".to_string());
                        save_exec_node(&engine.conn, &row)?;
                        emit_instance_event(
                            engine,
                            &instance,
                            "molecule.workflow.step_failed",
                            json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": node.key, "actionType": CONTROL_CONDITION, "attempt": 1, "errorCode": "CONDITION_EVAL_FAILED"}),
                        )?;
                        Ok(())
                    })?;
                    return Ok(OneOutcome::Failed {
                        error_code: "CONDITION_EVAL_FAILED".to_string(),
                        message: e.to_string(),
                    });
                }
            };
            let branch = if taken { "then" } else { "else" }.to_string();
            // Record the decision: condition + selected branch +
            // referenced paths + SHA-256 hash of the resolved values
            // (never the values themselves).
            let mut paths: Vec<String> = Vec::new();
            condition_referenced_paths(&condition, &mut paths);
            paths.sort();
            paths.dedup();
            let mut resolved: Vec<Value> = Vec::new();
            for p in &paths {
                resolved.push(resolve_workflow_field(ctx, p).unwrap_or(Value::Null));
            }
            let input_hash = crypto::sha256_hex(
                &serde_json::to_string(&resolved).unwrap_or_else(|_| "[]".to_string()),
            );
            let decision_id = record_branch_decision(
                &engine.conn,
                &ctx.instance_id,
                node_path,
                &condition,
                &branch,
                &paths,
                &input_hash,
            )?;
            crate::itsm::in_tx(engine, |engine| {
                row.status = "running".to_string();
                row.selected_branch = Some(branch.clone());
                row.decision_id = Some(decision_id);
                save_exec_node(&engine.conn, &row)?;
                // The untaken branch is recorded as skipped.
                let untaken = if branch == "then" {
                    &node.else_nodes
                } else {
                    &node.then_nodes
                };
                let untaken_path = format!(
                    "{node_path}.{}",
                    if branch == "then" { "else" } else { "then" }
                );
                mark_subtree_skipped(&engine.conn, &ctx.instance_id, untaken, &untaken_path)?;
                Ok(())
            })?;
            branch
        }
    };
    let (branch_nodes, branch_path) = if selected == "then" {
        (&node.then_nodes, format!("{node_path}.then"))
    } else {
        (&node.else_nodes, format!("{node_path}.else"))
    };
    match advance_sequence_one(engine, ctx, branch_nodes, &branch_path)? {
        OneOutcome::Done => {
            // The selected branch is complete: the condition node
            // completes with the branch's step outputs as its output.
            let output = outputs_under_prefix(&engine.conn, &ctx.instance_id, &branch_path)?;
            crate::itsm::in_tx(engine, |engine| {
                row.status = "completed".to_string();
                row.output_ref = Some(output.to_string());
                save_exec_node(&engine.conn, &row)?;
                emit_instance_event(
                    engine,
                    &instance,
                    "molecule.workflow.step_completed",
                    json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": node.key, "actionType": CONTROL_CONDITION, "attempt": 1}),
                )?;
                Ok(())
            })?;
            ctx.step_outputs.insert(node.key.clone(), output);
            Ok(OneOutcome::Done)
        }
        OneOutcome::Progress => Ok(OneOutcome::Progress),
        OneOutcome::Waiting => {
            crate::itsm::in_tx(engine, |engine| {
                row.status = "waiting".to_string();
                row.waiting_child_path = Some(branch_path.clone());
                save_exec_node(&engine.conn, &row)?;
                Ok(())
            })?;
            Ok(OneOutcome::Waiting)
        }
        other => Ok(other),
    }
}

/// Advance a `control.loop` node by one unit of work. Items are
/// materialised once (keys persisted in `workflow_loop_items`,
/// payloads never stored there); completed iterations are never
/// re-executed — a resume finds the first non-completed iteration
/// and continues from it. An empty item list completes immediately
/// (`completedIterations: 0`, `emptyInput: true`).
fn advance_loop_node(
    engine: &Engine,
    ctx: &mut InterpCtx,
    node: &TreeNode,
    node_path: &str,
    parent_path: &str,
) -> Result<OneOutcome, ApiError> {
    let instance = load_instance(&engine.conn, &ctx.instance_id)?;
    let mut row = ensure_exec_node(
        &engine.conn,
        &ctx.instance_id,
        node_path,
        Some(parent_path),
        "loop",
        Some(CONTROL_LOOP),
        Some(&node.key),
        node.max_attempts,
    )?;
    // Materialise items once (first entry into the loop).
    let items: Vec<(String, Value)> = if row.item_count.is_none() {
        let items = materialise_loop_items(node, ctx)?;
        // Gate 4 A3: a $secretRef in loop items (literal, or resolved
        // from a {{path}} expression) is refused at dispatch, never
        // materialised into iterations. The refusal names the field
        // path only.
        if let Err(e) = crate::secret_scan::refuse_secret_refs(
            &Value::Array(items.iter().map(|(_, v)| v.clone()).collect()),
            "items",
        ) {
            crate::itsm::in_tx(engine, |engine| {
                row.status = "failed".to_string();
                row.error_code = Some("UNRESOLVED_SECRET_REFERENCE".to_string());
                save_exec_node(&engine.conn, &row)?;
                emit_instance_event(
                    engine,
                    &instance,
                    "molecule.workflow.step_failed",
                    json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": node.key, "actionType": CONTROL_LOOP, "attempt": 1, "errorCode": "UNRESOLVED_SECRET_REFERENCE"}),
                )?;
                Ok(())
            })?;
            return Ok(OneOutcome::Failed {
                error_code: "UNRESOLVED_SECRET_REFERENCE".to_string(),
                message: e.to_string(),
            });
        }
        crate::itsm::in_tx(engine, |engine| {
            row.status = "running".to_string();
            row.item_count = Some(items.len() as i64);
            row.empty_input = if items.is_empty() { 1 } else { 0 };
            row.completed_iterations = Some(0);
            row.iteration_index = Some(0);
            save_exec_node(&engine.conn, &row)?;
            for (i, (key, _)) in items.iter().enumerate() {
                ensure_loop_item(&engine.conn, &ctx.instance_id, node_path, i as i64, key)?;
            }
            Ok(())
        })?;
        items
    } else {
        // Resume: rebuild the item list from the persisted keys.
        // The values are re-materialised (the list is deterministic
        // from the definition + inputs); only the keys are trusted
        // from the rows.
        let fresh = materialise_loop_items(node, ctx)?;
        let stored = load_loop_items(&engine.conn, &ctx.instance_id, node_path)?;
        let mut items: Vec<(String, Value)> = Vec::new();
        for s in &stored {
            let value = fresh
                .get(s.iteration_index as usize)
                .map(|(_, v)| v.clone())
                .unwrap_or(Value::Null);
            items.push((s.item_key.clone(), value));
        }
        items
    };
    if items.is_empty() {
        // Empty input: completes immediately.
        let output = json!({});
        crate::itsm::in_tx(engine, |engine| {
            row.status = "completed".to_string();
            row.completed_iterations = Some(0);
            row.output_ref = Some(output.to_string());
            save_exec_node(&engine.conn, &row)?;
            emit_instance_event(
                engine,
                &instance,
                "molecule.workflow.step_completed",
                json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": node.key, "actionType": CONTROL_LOOP, "attempt": 1}),
            )?;
            Ok(())
        })?;
        ctx.step_outputs.insert(node.key.clone(), output.clone());
        ctx.loop_outputs.insert(node.key.clone(), output);
        return Ok(OneOutcome::Done);
    }
    // Walk iterations: at most one leaf executes per call. An
    // iteration whose body returns `Done` consumed no leaf, so the
    // walk continues to the next iteration in the same call; a body
    // returning `Progress` stops the call here.
    loop {
        let stored = load_loop_items(&engine.conn, &ctx.instance_id, node_path)?;
        let mut current: Option<usize> = None;
        for (i, _) in items.iter().enumerate() {
            let status = stored
                .get(i)
                .map(|r| r.status.as_str())
                .unwrap_or("pending");
            if status != "completed" {
                current = Some(i);
                break;
            }
        }
        let Some(idx) = current else {
            // All iterations complete: the loop completes with the
            // keyed output map (item_key -> iteration output).
            let mut map = serde_json::Map::new();
            for (i, (key, _)) in items.iter().enumerate() {
                let iter_path = format!("{node_path}.iterations[{i}]");
                let output = outputs_under_prefix(&engine.conn, &ctx.instance_id, &iter_path)?;
                map.insert(key.clone(), output);
            }
            let output = Value::Object(map);
            // Secret-scan the aggregated map before persisting (Gate 4).
            if let Err(e) =
                crate::secret_scan::scan_json(&output, &format!("steps.{}.output", node.key))
            {
                crate::itsm::in_tx(engine, |engine| {
                    row.status = "failed".to_string();
                    row.error_code = Some("OUTPUT_REJECTED".to_string());
                    save_exec_node(&engine.conn, &row)?;
                    Ok(())
                })?;
                return Ok(OneOutcome::Failed {
                    error_code: "OUTPUT_REJECTED".to_string(),
                    message: format!(
                        "control.loop '{}' output refused by secret scan: {}",
                        node.key, e
                    ),
                });
            }
            crate::itsm::in_tx(engine, |engine| {
                row.status = "completed".to_string();
                row.completed_iterations = Some(items.len() as i64);
                row.output_ref = Some(output.to_string());
                save_exec_node(&engine.conn, &row)?;
                emit_instance_event(
                    engine,
                    &instance,
                    "molecule.workflow.step_completed",
                    json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": node.key, "actionType": CONTROL_LOOP, "attempt": 1}),
                )?;
                Ok(())
            })?;
            ctx.step_outputs.insert(node.key.clone(), output.clone());
            ctx.loop_outputs.insert(node.key.clone(), output);
            return Ok(OneOutcome::Done);
        };
        let (item_key, item_value) = items[idx].clone();
        ctx.current_items.insert(node.key.clone(), item_value);
        let iter_path = format!("{node_path}.iterations[{idx}]");
        crate::itsm::in_tx(engine, |engine| {
            row.iteration_index = Some(idx as i64);
            row.current_item_key = Some(item_key.clone());
            save_exec_node(&engine.conn, &row)?;
            Ok(())
        })?;
        match advance_sequence_one(engine, ctx, &node.loop_body, &iter_path)? {
            OneOutcome::Done => {
                // This iteration's body is complete and no leaf ran
                // in this call: mark the iteration completed and
                // keep walking to the next iteration.
                crate::itsm::in_tx(engine, |engine| {
                    set_loop_item_status(
                        &engine.conn,
                        &ctx.instance_id,
                        node_path,
                        idx as i64,
                        "completed",
                    )?;
                    row.completed_iterations = Some((row.completed_iterations.unwrap_or(0)) + 1);
                    save_exec_node(&engine.conn, &row)?;
                    Ok(())
                })?;
                ctx.current_items.remove(&node.key);
            }
            OneOutcome::Progress => return Ok(OneOutcome::Progress),
            OneOutcome::Waiting => {
                crate::itsm::in_tx(engine, |engine| {
                    row.status = "waiting".to_string();
                    row.waiting_child_path = Some(iter_path.clone());
                    save_exec_node(&engine.conn, &row)?;
                    Ok(())
                })?;
                return Ok(OneOutcome::Waiting);
            }
            other => return Ok(other),
        }
    }
}

/// Advance a `control.parallel` node by one interleaved pass (one
/// leaf per branch, in branch order), then evaluate the join.
/// `failFast` (default true): a branch failure cancels all other
/// pending/waiting branches and the parent fails with
/// `PARALLEL_BRANCH_FAILED` once the rest are terminal; a branch
/// that completes after the failure has its output discarded from
/// the aggregated map (G3-OD-2). `failFast: false`: every branch
/// runs to a terminal state; the parent completes iff all branches
/// completed, else fails — but all outputs are retained.
/// Gate 3 §3.1 (W5): does this parallel branch contain an
/// uncertain or state-check node — i.e. is it SUSPENDED pending
/// human resolution (W7 reconcile / checkStep)? Only descendant
/// nodes count (the `LIKE '{branch_path}.%'` excludes the branch
/// row itself, which is never uncertain/state-check).
fn branch_has_unresolved_node(
    conn: &Connection,
    instance_id: &str,
    branch_path: &str,
) -> Result<bool, ApiError> {
    let pattern = format!("{branch_path}.%");
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path LIKE ?2 AND status IN ('uncertain', 'state-check')",
            params![instance_id, pattern],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok(count > 0)
}

/// W5 (parallel resume): does this parallel branch still contain a
/// `waiting` descendant node? A branch whose wait has resolved (no
/// waiting descendant left) is ready to resume; a branch that still
/// has one stays waiting.
fn branch_has_waiting_node(
    conn: &Connection,
    instance_id: &str,
    branch_path: &str,
) -> Result<bool, ApiError> {
    let pattern = format!("{branch_path}.%");
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path LIKE ?2 AND status = 'waiting'",
            params![instance_id, pattern],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok(count > 0)
}

fn advance_parallel_node(
    engine: &Engine,
    ctx: &mut InterpCtx,
    node: &TreeNode,
    node_path: &str,
    parent_path: &str,
) -> Result<OneOutcome, ApiError> {
    let instance = load_instance(&engine.conn, &ctx.instance_id)?;
    let mut row = ensure_exec_node(
        &engine.conn,
        &ctx.instance_id,
        node_path,
        Some(parent_path),
        "parallel",
        Some(CONTROL_PARALLEL),
        Some(&node.key),
        node.max_attempts,
    )?;
    // Ensure a node row per branch (kind "branch").
    let mut branch_rows: Vec<(String, ExecNode)> = Vec::new();
    for (bkey, _) in &node.branches {
        let bpath = format!("{node_path}.branches.{bkey}");
        let brow = ensure_exec_node(
            &engine.conn,
            &ctx.instance_id,
            &bpath,
            Some(node_path),
            "branch",
            None,
            Some(bkey),
            1,
        )?;
        branch_rows.push((bkey.clone(), brow));
    }
    if row.status == "pending" {
        crate::itsm::in_tx(engine, |engine| {
            row.status = "running".to_string();
            save_exec_node(&engine.conn, &row)?;
            Ok(())
        })?;
    }
    // One interleaved pass: one leaf per branch, in branch order.
    // A branch that already failed (failFast) cancels the rest.
    let mut any_failed: Option<(String, String)> = None;
    let mut any_paused = false;
    let mut any_progress = false;
    // If a previous pass already failed a branch under failFast,
    // the cancellation is applied below before this pass runs.
    let cancelled_by_failfast =
        row.error_code.as_deref() == Some("PARALLEL_BRANCH_FAILED") && node.fail_fast;
    for (bkey, bnodes) in &node.branches {
        let bpath = format!("{node_path}.branches.{bkey}");
        let mut brow = load_exec_node(&engine.conn, &ctx.instance_id, &bpath)?
            .ok_or_else(|| ApiError::unknown(format!("parallel branch row {bpath} missing")))?;
        // W5 (Gate 3 §3.1): a branch containing an uncertain or
        // state-check node is SUSPENDED this pass — it is neither
        // advanced nor cancelled, even under failFast. Advancing it
        // would hit the advance refusal (Err) and stop the whole run
        // from ever failing; cancelling it would destroy the
        // evidence the operator needs to resolve it.
        if branch_has_unresolved_node(&engine.conn, &ctx.instance_id, &bpath)? {
            continue;
        }
        match brow.status.as_str() {
            "completed" | "failed" | "cancelled" | "skipped" => {
                if brow.status == "failed" {
                    any_failed.get_or_insert((
                        brow.error_code
                            .clone()
                            .unwrap_or_else(|| "STEP_FAILED".to_string()),
                        bkey.clone(),
                    ));
                }
                continue;
            }
            "waiting" => {
                if cancelled_by_failfast || (node.fail_fast && any_failed.is_some()) {
                    // A waiting branch under a live cancellation
                    // request transitions to cancelled.
                    crate::itsm::in_tx(engine, |engine| {
                        let mut b = brow.clone();
                        b.status = "cancelled".to_string();
                        save_exec_node(&engine.conn, &b)?;
                        Ok(())
                    })?;
                    continue;
                }
                // W5 (parallel resume): a `waiting` branch whose
                // wait has resolved (no `waiting` descendant left)
                // resumes — reset it to `running` and fall through
                // to advance it below. A branch that still has a
                // waiting descendant stays waiting (the join
                // re-reads branch rows below). W2 never reset a
                // `waiting` branch row, so a parallel branch with a
                // wait leaf deadlocked after the wait resolved; W5
                // closes that gap because the Gate 3 §3.1 test needs
                // a branch to resume after a wait.
                if branch_has_waiting_node(&engine.conn, &ctx.instance_id, &bpath)? {
                    continue;
                }
                crate::itsm::in_tx(engine, |engine| {
                    let mut b = brow.clone();
                    b.status = "running".to_string();
                    save_exec_node(&engine.conn, &b)?;
                    Ok(())
                })?;
                // Reload so the arms below (Done/Progress/...) save
                // from fresh state, not the pre-reset row.
                brow =
                    load_exec_node(&engine.conn, &ctx.instance_id, &bpath)?.ok_or_else(|| {
                        ApiError::unknown(format!("parallel branch row {bpath} missing"))
                    })?;
            }
            _ => {}
        }
        if cancelled_by_failfast || (node.fail_fast && any_failed.is_some()) {
            // A pending branch under a live cancellation request
            // transitions directly to cancelled without executing.
            crate::itsm::in_tx(engine, |engine| {
                let mut b = brow.clone();
                b.status = "cancelled".to_string();
                save_exec_node(&engine.conn, &b)?;
                Ok(())
            })?;
            continue;
        }
        match advance_sequence_one(engine, ctx, bnodes, &bpath)? {
            OneOutcome::Done => {
                // This branch's steps are all complete.
                let output = outputs_under_prefix(&engine.conn, &ctx.instance_id, &bpath)?;
                crate::itsm::in_tx(engine, |engine| {
                    let mut b = brow.clone();
                    b.status = "completed".to_string();
                    b.output_ref = Some(output.to_string());
                    save_exec_node(&engine.conn, &b)?;
                    Ok(())
                })?;
            }
            OneOutcome::Progress => {
                any_progress = true;
                crate::itsm::in_tx(engine, |engine| {
                    let mut b = brow.clone();
                    if b.status == "pending" {
                        b.status = "running".to_string();
                        save_exec_node(&engine.conn, &b)?;
                    }
                    Ok(())
                })?;
            }
            OneOutcome::Waiting => {
                crate::itsm::in_tx(engine, |engine| {
                    let mut b = brow.clone();
                    b.status = "waiting".to_string();
                    save_exec_node(&engine.conn, &b)?;
                    Ok(())
                })?;
            }
            OneOutcome::Paused => {
                any_paused = true;
            }
            OneOutcome::Failed {
                error_code,
                message,
            } => {
                crate::itsm::in_tx(engine, |engine| {
                    let mut b = brow.clone();
                    b.status = "failed".to_string();
                    b.error_code = Some(error_code.clone());
                    save_exec_node(&engine.conn, &b)?;
                    Ok(())
                })?;
                any_failed.get_or_insert((error_code.clone(), bkey.clone()));
                let _ = message;
                if node.fail_fast {
                    // failFast: cancel every other non-terminal
                    // branch now (pending/waiting become cancelled).
                    for (other_key, _) in &node.branches {
                        if other_key == bkey {
                            continue;
                        }
                        let opath = format!("{node_path}.branches.{other_key}");
                        // W5 (Gate 3 §3.1): a suspended branch
                        // (uncertain/state-check node inside) is
                        // never cancelled — it waits for resolution,
                        // and its evidence is kept.
                        if branch_has_unresolved_node(&engine.conn, &ctx.instance_id, &opath)? {
                            continue;
                        }
                        if let Some(mut ob) =
                            load_exec_node(&engine.conn, &ctx.instance_id, &opath)?
                        {
                            if matches!(ob.status.as_str(), "pending" | "waiting" | "running") {
                                crate::itsm::in_tx(engine, |engine| {
                                    ob.status = "cancelled".to_string();
                                    save_exec_node(&engine.conn, &ob)?;
                                    Ok(())
                                })?;
                            }
                        }
                    }
                    break;
                }
            }
        }
    }
    // Evaluate the join from the branch rows.
    let mut all_terminal = true;
    // W5 (Gate 3 §3.1): whether every NON-suspended branch is
    // terminal. A suspended branch (uncertain/state-check node
    // inside) is excluded from the join — under failFast, a failed
    // branch can still fail the parent while the suspended branch
    // waits for resolution (W7). Without a failure, a suspended
    // branch keeps the parent suspended (all_terminal is false).
    let mut all_non_suspended_terminal = true;
    let mut any_branch_failed = false;
    let mut any_branch_waiting = false;
    let mut any_branch_paused = false;
    let mut failed_code: Option<String> = None;
    let mut failed_branch: Option<String> = None;
    for (bkey, _) in &node.branches {
        let bpath = format!("{node_path}.branches.{bkey}");
        let brow = load_exec_node(&engine.conn, &ctx.instance_id, &bpath)?
            .ok_or_else(|| ApiError::unknown(format!("parallel branch row {bpath} missing")))?;
        let suspended = branch_has_unresolved_node(&engine.conn, &ctx.instance_id, &bpath)?;
        match brow.status.as_str() {
            "completed" | "cancelled" => {}
            "failed" => {
                any_branch_failed = true;
                failed_code.get_or_insert(
                    brow.error_code
                        .clone()
                        .unwrap_or_else(|| "STEP_FAILED".to_string()),
                );
                failed_branch.get_or_insert(bkey.clone());
            }
            "waiting" => {
                all_terminal = false;
                any_branch_waiting = true;
                if !suspended {
                    all_non_suspended_terminal = false;
                }
            }
            _ => {
                all_terminal = false;
                if !suspended {
                    all_non_suspended_terminal = false;
                }
            }
        }
    }
    if any_paused && !any_branch_failed {
        any_branch_paused = true;
    }
    // Build the aggregated map (keys sorted alphabetically).
    // G3-OD-2 discard note: under failFast, a branch that completes
    // after another branch failed has its output discarded from the
    // map. W2 is synchronous — a failure cancels every other
    // non-terminal branch in the same pass, so no branch can
    // complete after a failure and the discard never triggers here.
    // The rule is recorded on the branch rows (a late branch keeps
    // its own output_ref; only the parent map excludes it), and a
    // future async executor must apply it at the join.
    let build_map = || -> Result<Value, ApiError> {
        let mut branches_map = serde_json::Map::new();
        let mut keys: Vec<&String> = node.branches.iter().map(|(k, _)| k).collect();
        keys.sort();
        for bkey in keys {
            let bpath = format!("{node_path}.branches.{bkey}");
            let brow = load_exec_node(&engine.conn, &ctx.instance_id, &bpath)?
                .ok_or_else(|| ApiError::unknown(format!("parallel branch row {bpath} missing")))?;
            let entry = match brow.status.as_str() {
                "completed" => {
                    let output_json = brow.output_ref.clone().unwrap_or_else(|| "{}".to_string());
                    let hash = crypto::sha256_hex(&output_json);
                    json!({"status": "completed", "output_ref": format!("sha256:{hash}")})
                }
                "failed" => json!({
                    "status": "failed",
                    "error_code": brow.error_code.clone().unwrap_or_else(|| "STEP_FAILED".to_string()),
                }),
                "cancelled" => json!({"status": "cancelled"}),
                other => json!({"status": other}),
            };
            branches_map.insert(bkey.clone(), entry);
        }
        Ok(json!({"executionMode": "interleaved-v1", "branches": branches_map}))
    };
    // W5 (Gate 3 §3.1): the join is ready when every branch is
    // terminal, OR — under failFast — when a branch failed and
    // every NON-suspended branch is terminal. The suspended branch
    // does not block the parent's failure; its nodes are resolved
    // later via W7, and the instance then enters
    // `needs_intervention` (OD-12) instead of hanging forever on
    // the advance refusal.
    let join_ready =
        all_terminal || (node.fail_fast && any_branch_failed && all_non_suspended_terminal);
    if join_ready {
        let output = build_map()?;
        // Secret-scan the aggregated map before persisting (Gate 4 §4.4).
        if let Err(e) =
            crate::secret_scan::scan_json(&output, &format!("steps.{}.output", node.key))
        {
            crate::itsm::in_tx(engine, |engine| {
                row.status = "failed".to_string();
                row.error_code = Some("OUTPUT_REJECTED".to_string());
                save_exec_node(&engine.conn, &row)?;
                Ok(())
            })?;
            return Ok(OneOutcome::Failed {
                error_code: "OUTPUT_REJECTED".to_string(),
                message: format!(
                    "control.parallel '{}' output refused by secret scan: {}",
                    node.key, e
                ),
            });
        }
        if any_branch_failed {
            crate::itsm::in_tx(engine, |engine| {
                row.status = "failed".to_string();
                row.error_code = Some("PARALLEL_BRANCH_FAILED".to_string());
                row.output_ref = Some(output.to_string());
                save_exec_node(&engine.conn, &row)?;
                emit_instance_event(
                    engine,
                    &instance,
                    "molecule.workflow.step_failed",
                    json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": node.key, "actionType": CONTROL_PARALLEL, "attempt": 1, "errorCode": "PARALLEL_BRANCH_FAILED"}),
                )?;
                Ok(())
            })?;
            ctx.step_outputs.insert(node.key.clone(), output.clone());
            ctx.parallel_outputs.insert(node.key.clone(), output);
            return Ok(OneOutcome::Failed {
                error_code: "PARALLEL_BRANCH_FAILED".to_string(),
                message: format!(
                    "control.parallel '{}' failed: branch '{}' failed ({})",
                    node.key,
                    failed_branch.clone().unwrap_or_default(),
                    failed_code.clone().unwrap_or_default()
                ),
            });
        }
        crate::itsm::in_tx(engine, |engine| {
            row.status = "completed".to_string();
            row.output_ref = Some(output.to_string());
            save_exec_node(&engine.conn, &row)?;
            emit_instance_event(
                engine,
                &instance,
                "molecule.workflow.step_completed",
                json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": node.key, "actionType": CONTROL_PARALLEL, "attempt": 1}),
            )?;
            Ok(())
        })?;
        ctx.step_outputs.insert(node.key.clone(), output.clone());
        ctx.parallel_outputs.insert(node.key.clone(), output);
        return Ok(OneOutcome::Done);
    }
    if any_branch_waiting {
        crate::itsm::in_tx(engine, |engine| {
            row.status = "waiting".to_string();
            save_exec_node(&engine.conn, &row)?;
            Ok(())
        })?;
        return Ok(OneOutcome::Waiting);
    }
    if any_branch_paused {
        return Ok(OneOutcome::Paused);
    }
    if any_progress {
        return Ok(OneOutcome::Progress);
    }
    // No branch progressed, none waiting, none failed, not all
    // terminal: a branch is pending but its next leaf could not run
    // (e.g. an empty branch). Treat an empty branch as complete.
    let mut made_progress = false;
    for (bkey, bnodes) in &node.branches {
        if bnodes.is_empty() {
            let bpath = format!("{node_path}.branches.{bkey}");
            if let Some(mut brow) = load_exec_node(&engine.conn, &ctx.instance_id, &bpath)? {
                if brow.status == "pending" || brow.status == "running" {
                    crate::itsm::in_tx(engine, |engine| {
                        brow.status = "completed".to_string();
                        brow.output_ref = Some("{}".to_string());
                        save_exec_node(&engine.conn, &brow)?;
                        Ok(())
                    })?;
                    made_progress = true;
                }
            }
        }
    }
    if made_progress {
        return Ok(OneOutcome::Progress);
    }
    Ok(OneOutcome::Paused)
}

/// Advance one instance through the tree interpreter (W2). Runs
/// the definition tree until it waits, pauses (retry backoff /
/// advance guard), fails, or completes. The advance guard (100
/// leaves per call, same as the flat path) pauses gracefully —
/// returning the instance JSON — instead of erroring, because node
/// rows make a resume safe. Sets `interpreter_version` (OD-15) on
/// the instance on first interpreter advance.
fn advance_instance_interp(
    engine: &Engine,
    instance_id: &str,
    trees: &[TreeNode],
) -> Result<Value, ApiError> {
    let instance = load_instance(&engine.conn, instance_id)?;
    if is_terminal_status(&instance.status) {
        return Ok(instance_json(&instance));
    }
    // OD-15: record the interpreter version on first interpreter advance.
    if !instance_has_interpreter_version(&engine.conn, instance_id)? {
        set_instance_interpreter_version(&engine.conn, instance_id, INTERPRETER_VERSION)?;
    }
    let mut ctx = InterpCtx::new(&engine.conn, &instance)?;
    let outcome = advance_sequence(engine, &mut ctx, trees, "", 100)?;
    let instance = load_instance(&engine.conn, instance_id)?;
    match outcome {
        OneOutcome::Done => {
            complete_instance(engine, &instance);
            Ok(instance_json(&load_instance(&engine.conn, instance_id)?))
        }
        OneOutcome::Waiting => {
            // W3: the waiting leaf sets the instance status to
            // `waiting` when it executes — but an already-waiting
            // leaf returns Waiting without dispatching, while a
            // retried leaf earlier in the same advance set the
            // instance to `running`. Settle the status here (no
            // event: the leaf did not transition in this call).
            if instance.status != "waiting" {
                set_instance_status(
                    engine,
                    &instance,
                    "waiting",
                    instance.current_step.as_deref(),
                    false,
                )?;
            }
            Ok(instance_json(&load_instance(&engine.conn, instance_id)?))
        }
        OneOutcome::Paused => Ok(instance_json(&instance)),
        OneOutcome::Progress => {
            // advance_sequence only returns Progress when the guard
            // is exhausted; treat it as a graceful pause.
            Ok(instance_json(&instance))
        }
        OneOutcome::Failed {
            error_code,
            message,
        } => {
            fail_instance(engine, &instance, &error_code, &message);
            Ok(instance_json(&load_instance(&engine.conn, instance_id)?))
        }
    }
}

/// True when the instance row already carries an interpreter
/// version (OD-15).
fn instance_has_interpreter_version(
    conn: &Connection,
    instance_id: &str,
) -> Result<bool, ApiError> {
    let v: Option<Option<String>> = conn
        .query_row(
            "SELECT interpreter_version FROM workflow_instances WHERE id = ?1",
            params![instance_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    Ok(matches!(v, Some(Some(_))))
}

fn set_instance_interpreter_version(
    conn: &Connection,
    instance_id: &str,
    version: &str,
) -> Result<(), ApiError> {
    conn.execute(
        "UPDATE workflow_instances SET interpreter_version = ?1, updated_at = ?2 WHERE id = ?3",
        params![version, now_str(), instance_id],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

/// Advance one instance: run steps in definition order until the
/// instance waits, fails, or completes. Each step runs as: lock
/// (own tx: status running + lease + step_started event) → execute
/// action (its own tx, via the existing engine operation) → record
/// outcome (own tx: step row + step_completed/failed/retried event
/// + audit). A crash between lock and outcome leaves the step
///   `running` with a stale lease — restart recovery marks it
///   `state-check`, never re-executes it blindly.
fn advance_instance(engine: &Engine, instance_id: &str) -> Result<Value, ApiError> {
    // Docker adapter #35 (D6): workflow advance is refused while
    // gated at the entry point, not only at RPC dispatch.
    if engine.is_gated() {
        return Err(crate::error::ApiError::maintenance_mode(
            "Workflow execution is refused while the engine is gated for a self-update",
        ));
    }
    // W4 (OD-14): establish this process's ownership before
    // touching the instance — renewal first (same token, live
    // lease), then claim (lapsed or absent lease). An instance
    // owned by another live process is not advanced
    // (INSTANCE_LEASED). The lease covers this advance call
    // (300 s); the loop below does not re-establish per step.
    establish_instance_ownership(&engine.conn, instance_id, &engine.owner_token)?;
    let mut guard = 0;
    'advance: loop {
        guard += 1;
        if guard > 100 {
            // W12: graceful pause like the interpreter path — a
            // valid long flat definition pauses running and the
            // next advance continues; never an RPC error that
            // hides the instance id from the caller.
            let instance = load_instance(&engine.conn, instance_id)?;
            return Ok(instance_json(&instance));
        }
        let instance = load_instance(&engine.conn, instance_id)?;
        if is_terminal_status(&instance.status) {
            return Ok(instance_json(&instance));
        }
        let def = load_definition_version(
            &engine.conn,
            &instance.definition_id,
            instance.definition_version,
        )?;
        let (trees, _) = parse_steps_json(&def.steps_json)?;
        // Automation Studio Phase 2 (W2): definitions containing
        // control steps run through the tree interpreter (node rows
        // are authoritative there); flat definitions keep the legacy
        // flat path unchanged.
        if trees.iter().any(|n| n.subtree_has_control()) {
            return advance_instance_interp(engine, instance_id, &trees);
        }
        let mut steps: Vec<StepDef> = Vec::new();
        for n in &trees {
            n.flatten_leaves(&mut steps);
        }
        if steps.is_empty() {
            complete_instance(engine, &instance);
            return Ok(instance_json(&load_instance(&engine.conn, instance_id)?));
        }
        let rows = steps_of_instance(&engine.conn, instance_id)?;
        // Next step: the first declared step with no completed row.
        let mut next: Option<&StepDef> = None;
        let mut next_row: Option<&WorkflowStep> = None;
        for step in &steps {
            let row = rows.iter().find(|r| r.step_key == step.key);
            match row {
                Some(r) if r.status == "completed" || r.status == "skipped" => continue,
                Some(r) if r.status == "waiting" => {
                    if is_checks_run_action_type(&step.action_type) {
                        // Verify loop D-V3/D-V11: poll the recorded
                        // run for the final verdict (observe only).
                        let waiting_detail = r.output_ref.clone().unwrap_or_default();
                        match poll_checks_run(engine, &instance, &step.action_type, &waiting_detail)
                        {
                            StepOutcome::Waiting { .. } => {
                                return Ok(instance_json(&instance));
                            }
                            StepOutcome::Completed { detail } => {
                                let detail =
                                    prepare_output_detail(&detail, &step.key).unwrap_or(detail);
                                let step_key = step.key.clone();
                                let action_type = step.action_type.clone();
                                let attempt = r.attempt;
                                let row_id = r.id.clone();
                                let transitioned = crate::itsm::in_tx(engine, |engine| {
                                    let rows = engine.conn.execute(
                                        "UPDATE workflow_steps SET status = 'completed', locked_by = NULL, lease_expires_at = NULL, output_ref = ?1 WHERE id = ?2 AND status = 'waiting'",
                                        params![detail, row_id],
                                    ).map_err(ApiError::from)?;
                                    if rows == 1 {
                                        increment_executed_steps(&engine.conn, instance_id)?;
                                        emit_instance_event(
                                            engine,
                                            &instance,
                                            "molecule.workflow.step_completed",
                                            json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": step_key, "actionType": action_type, "attempt": attempt}),
                                        )?;
                                        audit_row(
                                            &engine.conn,
                                            WORKFLOW_ACTOR_ID,
                                            "workflow.step.completed",
                                            &instance.id,
                                            "success",
                                            &format!("step '{step_key}' ({action_type}) final verdict observed"),
                                        )?;
                                    }
                                    Ok(rows == 1)
                                })?;
                                if transitioned {
                                    continue 'advance;
                                }
                                return Ok(instance_json(&instance));
                            }
                            StepOutcome::Failed {
                                error_code,
                                message,
                                ..
                            } => {
                                let step_key = step.key.clone();
                                let action_type = step.action_type.clone();
                                let attempt = r.attempt;
                                let row_id = r.id.clone();
                                let _ = crate::itsm::in_tx(engine, |engine| {
                                    engine.conn.execute(
                                        "UPDATE workflow_steps SET status = 'failed', locked_by = NULL, lease_expires_at = NULL, error_code = ?1 WHERE id = ?2 AND status = 'waiting'",
                                        params![error_code, row_id],
                                    ).map_err(ApiError::from)?;
                                    emit_instance_event(
                                        engine,
                                        &instance,
                                        "molecule.workflow.step_failed",
                                        json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": step_key, "actionType": action_type, "attempt": attempt, "errorCode": error_code}),
                                    )?;
                                    audit_row(
                                        &engine.conn,
                                        WORKFLOW_ACTOR_ID,
                                        "workflow.step.failed",
                                        &instance.id,
                                        "failed",
                                        &format!("step '{step_key}' attempt {attempt}: {error_code}: {message}"),
                                    )?;
                                    Ok(())
                                });
                                fail_instance(engine, &instance, &error_code, &message);
                                return Ok(instance_json(&load_instance(
                                    &engine.conn,
                                    instance_id,
                                )?));
                            }
                        }
                    }
                    // Still waiting on its signal/timer — stop here.
                    return Ok(instance_json(&instance));
                }
                Some(r) if r.status == "state-check" => {
                    // Uncertain after a restart: refuse to advance
                    // until a human checks it (workflow.checkStep).
                    return Err(ApiError::validation(format!(
                        "Workflow instance {instance_id} step '{}' is in state-check after a restart: check it with workflow.checkStep before any retry (never a blind re-execute)",
                        r.step_key
                    )));
                }
                Some(r) if r.status == "running" => {
                    // W3 (Gate 2 §2.3): an in-progress step starts
                    // no duplicate execution. A live lease means the
                    // step may still deliver its outcome — wait. An
                    // expired lease is fail-closed: restart recovery
                    // (Engine::open) classifies it state-check; an
                    // expired lease seen here needs that
                    // classification before any retry, never a blind
                    // re-execute.
                    if lease_is_live(&r.lease_expires_at) {
                        return Ok(instance_json(&instance));
                    }
                    return Err(ApiError::validation(format!(
                        "Workflow instance {instance_id} step '{}' is 'running' with an expired lease: restart recovery must classify it state-check before any retry (never a blind re-execute)",
                        r.step_key
                    )));
                }
                Some(r) if r.status == "failed" => {
                    // Retryable only when attempts remain AND the
                    // backoff has elapsed.
                    if r.attempt < r.max_attempts {
                        if let Some(next_at) = &r.next_attempt_at {
                            if let Some(t) = parse_rfc3339(next_at) {
                                if chrono::Utc::now() < t {
                                    return Ok(instance_json(&instance));
                                }
                            }
                        }
                        next = Some(step);
                        next_row = Some(r);
                        break;
                    }
                    // Out of attempts: the instance already failed in
                    // the step that exhausted them; nothing to do.
                    return Ok(instance_json(&instance));
                }
                _ => {
                    next = Some(step);
                    next_row = row;
                    break;
                }
            }
        }
        let Some(step) = next else {
            complete_instance(engine, &instance);
            return Ok(instance_json(&load_instance(&engine.conn, instance_id)?));
        };
        // W10: the 5,000-executed-steps cap, checked before the
        // step executes. The flat path has no in-memory counter —
        // each iteration's outcome tx commits before the next, so
        // the persisted counter is always current here.
        let executed = persisted_executed_steps(&engine.conn, instance_id)?;
        if executed >= MAX_EXECUTED_STEPS_PER_INSTANCE {
            fail_instance(
                engine,
                &instance,
                "EXECUTED_STEP_LIMIT_EXCEEDED",
                &format!(
                    "instance has executed {executed} steps, reaching the {MAX_EXECUTED_STEPS_PER_INSTANCE}-executed-steps-per-instance limit; refusing to execute step '{}'",
                    step.key
                ),
            );
            return Ok(instance_json(&load_instance(&engine.conn, instance_id)?));
        }
        // --- Lock the step (own transaction) ---
        let step_row_id = match next_row {
            Some(r) => r.id.clone(),
            None => {
                let id = format!("wf-step-{}", crypto::new_uuid());
                crate::itsm::in_tx(engine, |engine| {
                    engine
                        .conn
                        .execute(
                            "INSERT INTO workflow_steps(id, instance_id, step_key, status, attempt, max_attempts) VALUES (?1, ?2, ?3, 'pending', 0, ?4)",
                            params![id, instance_id, step.key, step.max_attempts],
                        )
                        .map_err(ApiError::from)?;
                    Ok(())
                })?;
                id
            }
        };
        let attempt_no = match next_row {
            Some(r) => r.attempt + 1,
            None => 1,
        };
        let lease_until = (chrono::Utc::now() + chrono::Duration::seconds(STEP_LEASE_SECS))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let idempotency_key = format!("wf-step:{instance_id}:{}:{attempt_no}", step.key);
        let inst_for_event = load_instance(&engine.conn, instance_id)?;
        // Resolve the request now: the resolved params are stored
        // as the step's `input_ref` at lock time, so a later retry
        // can prove it presents the same request (W3, Gate 2 §2.3).
        let resolved_params = resolve_step_params(step, &inst_for_event);
        // W3 (Gate 2 §2.3 step 8): request-hash check — a retry
        // must present the same request under the same logical
        // operation. A different hash is refused, never executed.
        // Rows with no stored request (pre-W3 rows) adopt the
        // current request at lock time below.
        if let Some(r) = next_row {
            if let Some(stored) = &r.input_ref {
                if request_hash(&resolved_params) != crypto::sha256_hex(stored) {
                    return fail_flat_step_before_dispatch(
                        engine,
                        &inst_for_event,
                        &step_row_id,
                        step,
                        "OPERATION_REQUEST_MISMATCH",
                        &format!(
                            "step '{}' retry presents a different request: the resolved params changed since the first dispatch; refusing rather than reusing the operation identity for a different request",
                            step.key
                        ),
                    );
                }
            }
        }
        // W3 (Gate 2 §2.4 / G2-OD-3): dispatch defence-in-depth —
        // refuse a non-idempotent external action on any attempt
        // past the first. Validation refuses these definitions at
        // save time; this is the backstop for definitions saved
        // before W3.
        if let Some((code, message)) =
            dispatch_refusal_for(&engine.conn, &step.action_type, &step.key, attempt_no, None)?
        {
            return fail_flat_step_before_dispatch(
                engine,
                &inst_for_event,
                &step_row_id,
                step,
                &code,
                &message,
            );
        }
        // P-D (NB-3) K1: crash point before the lock tx (Gate 2 C1 / D3).
        crash_point("before-lock-tx");
        // W4 (OD-14): the lock is held by this process's owner
        // token, not the static service identity — recovery can
        // tell which process held a stale lock. (The flat
        // `workflow_steps` row has no fence_generation column, so
        // the flat outcome writes are not per-row fenced; the
        // instance-level ownership established at the top of
        // `advance_instance` is the flat path's fence. See the W4
        // report for the follow-up.)
        crate::itsm::in_tx(engine, |engine| {
            engine
                .conn
                .execute(
                    "UPDATE workflow_steps SET status = 'running', attempt = ?1, idempotency_key = ?2, locked_by = ?3, lease_expires_at = ?4, input_ref = ?5, error_code = NULL WHERE id = ?6",
                    params![attempt_no, idempotency_key, engine.owner_token, lease_until, resolved_params.to_string(), step_row_id],
                )
                .map_err(ApiError::from)?;
            set_instance_status(engine, &inst_for_event, "running", Some(&step.key), false)?;
            emit_instance_event(
                engine,
                &inst_for_event,
                "molecule.workflow.step_started",
                json!({"instanceId": inst_for_event.id, "definitionId": inst_for_event.definition_id, "definitionVersion": inst_for_event.definition_version, "stepKey": step.key, "actionType": step.action_type, "attempt": attempt_no, "maxAttempts": step.max_attempts}),
            )?;
            Ok(())
        })?;
        // P-D (NB-3) K2: crash point after the lock tx commits, before
        // dispatch (Gate 2 C2 / D4, R-1 shape).
        crash_point("after-lock-before-dispatch");
        // --- Execute the action (its own transaction, via the
        // existing engine operation) ---
        let inst_now = load_instance(&engine.conn, instance_id)?;
        let outcome = execute_step_action(engine, &inst_now, step, None);
        // W10 (OD-13 + Gate 4 §1.3): truncate the detail to 4,000
        // chars, then secret-scan, before persistence — as in the
        // interpreter path. A secret-shaped detail becomes a
        // terminal OUTPUT_REJECTED failure below; the value is
        // never persisted.
        let outcome = match outcome {
            StepOutcome::Completed { detail } => match prepare_output_detail(&detail, &step.key) {
                Ok(detail) => StepOutcome::Completed { detail },
                Err(message) => StepOutcome::Failed {
                    error_code: "OUTPUT_REJECTED".to_string(),
                    message,
                    retryable: false,
                },
            },
            StepOutcome::Waiting { kind, detail } => {
                match prepare_output_detail(&detail, &step.key) {
                    Ok(detail) => StepOutcome::Waiting { kind, detail },
                    Err(message) => StepOutcome::Failed {
                        error_code: "OUTPUT_REJECTED".to_string(),
                        message,
                        retryable: false,
                    },
                }
            }
            failed => failed,
        };
        // --- Record the outcome (own transaction) ---
        match outcome {
            StepOutcome::Completed { detail } => {
                // P-D (NB-3) K4: crash point after the effect, before
                // the outcome tx (Gate 2 C4 / D6, R-3 shape).
                crash_point("after-effect-before-outcome-tx");
                crate::itsm::in_tx(engine, |engine| {
                    engine
                        .conn
                        .execute(
                            "UPDATE workflow_steps SET status = 'completed', locked_by = NULL, lease_expires_at = NULL, output_ref = ?1 WHERE id = ?2",
                            params![detail, step_row_id],
                        )
                        .map_err(ApiError::from)?;
                    // W10: the executed-step counter increments
                    // inside the completion tx, as in the
                    // interpreter path.
                    increment_executed_steps(&engine.conn, instance_id)?;
                    // P-D (NB-3) K5: crash point INSIDE the outcome
                    // tx, after the node-row UPDATE, before the
                    // outbox-event insert (R-4: the tx must roll
                    // back as a unit when the process is killed here).
                    crash_point("mid-outcome-tx");
                    emit_instance_event(
                        engine,
                        &inst_now,
                        "molecule.workflow.step_completed",
                        json!({"instanceId": inst_now.id, "definitionId": inst_now.definition_id, "definitionVersion": inst_now.definition_version, "stepKey": step.key, "actionType": step.action_type, "attempt": attempt_no}),
                    )?;
                    // W4 (OD-19): audit inside the outcome tx, so a
                    // kill at K5 rolls the audit row back with the
                    // node row + event.
                    audit_row(
                        &engine.conn,
                        WORKFLOW_ACTOR_ID,
                        "workflow.step.completed",
                        &inst_now.id,
                        "success",
                        &format!("step '{}' ({})", step.key, step.action_type),
                    )?;
                    Ok(())
                })?;
                // P-D (NB-3) K6: crash point after the outcome tx
                // commits (Gate 2 C5 / D7).
                crash_point("after-outcome-tx");
                // Continue the loop: next step.
            }
            StepOutcome::Waiting { kind, detail } => {
                // wait.timer / wait.window create an owned timer row
                // in the SAME transaction as the waiting transition;
                // wait.signal just waits.
                let timer: Option<(String, String, String)> =
                    if kind == "timer" || kind == "window" || kind == "checks-run" {
                        // checks-run: poll timer for the pending
                        // soak's final verdict (see interpreter path).
                        let resolved = params_of(step, &inst_now);
                        let fire_at = if kind == "window" {
                            params_fire_at_window(&resolved)
                        } else if kind == "checks-run" {
                            Some(checks_poll_fire_at(&detail))
                        } else {
                            params_fire_at_timer(&resolved)
                        };
                        let fire_at = fire_at.unwrap_or_else(now_str);
                        let timer_id = format!("wf-timer-{}", crypto::new_uuid());
                        let purpose = if kind == "window" {
                            format!("window-open:{}", step.key)
                        } else if kind == "checks-run" {
                            format!("checks-poll:{}", step.key)
                        } else {
                            format!("timer:{}", step.key)
                        };
                        Some((timer_id, fire_at, purpose))
                    } else {
                        None
                    };
                crate::itsm::in_tx(engine, |engine| {
                    if let Some((timer_id, fire_at, purpose)) = &timer {
                        engine.conn.execute(
                            "INSERT INTO workflow_timers(id, instance_id, fire_at, purpose, fired) VALUES (?1, ?2, ?3, ?4, 0)",
                            params![timer_id, instance_id, fire_at, purpose],
                        ).map_err(ApiError::from)?;
                    }
                    engine
                        .conn
                        .execute(
                            "UPDATE workflow_steps SET status = 'waiting', locked_by = NULL, lease_expires_at = NULL, output_ref = ?1 WHERE id = ?2",
                            params![detail, step_row_id],
                        )
                        .map_err(ApiError::from)?;
                    set_instance_status(engine, &inst_now, "waiting", Some(&step.key), false)?;
                    emit_instance_event(
                        engine,
                        &inst_now,
                        "molecule.workflow.waiting",
                        json!({"instanceId": inst_now.id, "definitionId": inst_now.definition_id, "definitionVersion": inst_now.definition_version, "stepKey": step.key, "actionType": step.action_type, "status": "waiting"}),
                    )?;
                    // W4 (OD-19): audit inside the transition tx.
                    audit_row(
                        &engine.conn,
                        WORKFLOW_ACTOR_ID,
                        "workflow.step.waiting",
                        &inst_now.id,
                        "success",
                        &format!("step '{}' ({}) waiting", step.key, step.action_type),
                    )?;
                    Ok(())
                })?;
                return Ok(instance_json(&load_instance(&engine.conn, instance_id)?));
            }
            StepOutcome::Failed {
                error_code,
                message,
                retryable,
            } => {
                let attempts_left = attempt_no < step.max_attempts;
                if retryable && attempts_left {
                    let delay = retry_delay_secs(attempt_no);
                    let next_at = (chrono::Utc::now() + chrono::Duration::seconds(delay))
                        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                    crate::itsm::in_tx(engine, |engine| {
                        engine
                            .conn
                            .execute(
                                "UPDATE workflow_steps SET status = 'failed', next_attempt_at = ?1, locked_by = NULL, lease_expires_at = NULL, error_code = ?2 WHERE id = ?3",
                                params![next_at, error_code, step_row_id],
                            )
                            .map_err(ApiError::from)?;
                        emit_instance_event(
                            engine,
                            &inst_now,
                            "molecule.workflow.step_failed",
                            json!({"instanceId": inst_now.id, "definitionId": inst_now.definition_id, "definitionVersion": inst_now.definition_version, "stepKey": step.key, "actionType": step.action_type, "attempt": attempt_no, "errorCode": error_code}),
                        )?;
                        emit_instance_event(
                            engine,
                            &inst_now,
                            "molecule.workflow.step_retried",
                            json!({"instanceId": inst_now.id, "definitionId": inst_now.definition_id, "definitionVersion": inst_now.definition_version, "stepKey": step.key, "actionType": step.action_type, "attempt": attempt_no, "maxAttempts": step.max_attempts}),
                        )?;
                        // W4 (OD-19): audit inside the transition tx.
                        audit_row(
                            &engine.conn,
                            WORKFLOW_ACTOR_ID,
                            "workflow.step.failed",
                            &inst_now.id,
                            "failed",
                            &format!(
                                "step '{}' attempt {attempt_no}: {error_code}: {message}",
                                step.key
                            ),
                        )?;
                        Ok(())
                    })?;
                    return Ok(instance_json(&load_instance(&engine.conn, instance_id)?));
                }
                crate::itsm::in_tx(engine, |engine| {
                    engine
                        .conn
                        .execute(
                            "UPDATE workflow_steps SET status = 'failed', locked_by = NULL, lease_expires_at = NULL, error_code = ?1 WHERE id = ?2",
                            params![error_code, step_row_id],
                        )
                        .map_err(ApiError::from)?;
                    emit_instance_event(
                        engine,
                        &inst_now,
                        "molecule.workflow.step_failed",
                        json!({"instanceId": inst_now.id, "definitionId": inst_now.definition_id, "definitionVersion": inst_now.definition_version, "stepKey": step.key, "actionType": step.action_type, "attempt": attempt_no, "errorCode": error_code}),
                    )?;
                    // W4 (OD-19): audit inside the transition tx.
                    audit_row(
                        &engine.conn,
                        WORKFLOW_ACTOR_ID,
                        "workflow.step.failed",
                        &inst_now.id,
                        "failed",
                        &format!(
                            "step '{}' attempt {attempt_no}: {error_code}: {message}",
                            step.key
                        ),
                    )?;
                    Ok(())
                })?;
                fail_instance(engine, &inst_now, &error_code, &message);
                return Ok(instance_json(&load_instance(&engine.conn, instance_id)?));
            }
        }
    }
}

fn params_of(step: &StepDef, instance: &WorkflowInstance) -> Value {
    resolve_step_params(step, instance)
}

/// Fire-at for a wait.timer step: `durationSeconds` from now, or an
/// explicit RFC 3339 `fireAt`. A past fireAt fires immediately.
fn params_fire_at_timer(params: &Value) -> Option<String> {
    if let Some(secs) = params.get("durationSeconds").and_then(|v| v.as_i64()) {
        if secs > 0 {
            return Some(
                (chrono::Utc::now() + chrono::Duration::seconds(secs))
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            );
        }
        return Some(now_str());
    }
    if let Some(at) = params.get("fireAt").and_then(|v| v.as_str()) {
        if parse_rfc3339(at).is_some() {
            return Some(at.to_string());
        }
    }
    Some(now_str())
}

/// Fire-at for a wait.window step: the window's `notBefore`.
fn params_fire_at_window(params: &Value) -> Option<String> {
    params
        .get("notBefore")
        .and_then(|v| v.as_str())
        .filter(|s| parse_rfc3339(s).is_some())
        .map(|s| s.to_string())
        .or_else(|| Some(now_str()))
}

// ---------------------------------------------------------------------------
// Automation Studio Phase 2 (W4, OD-14): execution ownership / fencing.
//
// Owner token UUID per `Engine::open`; instance `owner_token` +
// `owner_generation`; node `locked_by` = owner token +
// `fence_generation`. Renewal and claim are two statements with
// disjoint predicates (Gate 1 R2, doc D §6.3):
//   renewal — same token, live lease only, never bumps the generation;
//   claim — lease lapsed or absent only, always bumps when it commits.
// Generation bumps if and only if a claim commits while the previous
// lease was lapsed or absent; a same-token reclaim after expiry DOES
// bump. Every outcome write compares against the parent instance's
// CURRENT generation (`STALE_FENCE_REJECTED` on 0 rows, no retry, no
// re-execution). Fencing prevents double-WRITE, not double-EFFECT
// (Gate 2 owns the latter via stable logical operation ids).
// ---------------------------------------------------------------------------

/// Instance-lease lifetime (300 s, same as the step lease, doc D §6.2).
pub const INSTANCE_LEASE_SECS: i64 = 300;

/// RFC 3339 timestamp 300 s from now — the lease a new claim/renewal holds.
fn instance_lease_until() -> String {
    (chrono::Utc::now() + chrono::Duration::seconds(INSTANCE_LEASE_SECS))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Renewal (OD-14, R2): same token, live lease only, never bumps
/// the generation. Returns true when exactly one row was renewed.
fn renew_instance_lease(
    conn: &Connection,
    instance_id: &str,
    owner_token: &str,
    now: &str,
) -> Result<bool, ApiError> {
    let rows = conn
        .execute(
            "UPDATE workflow_instances SET instance_lease_expires_at = ?1 WHERE id = ?2 AND owner_token = ?3 AND instance_lease_expires_at >= ?4",
            params![instance_lease_until(), instance_id, owner_token, now],
        )
        .map_err(ApiError::from)?;
    Ok(rows == 1)
}

/// Claim (OD-14, R2): lease lapsed or absent only, always bumps the
/// generation when it commits. The `owner_token = :new` disjunct is
/// deliberately absent — a live lease held by the same token is a
/// renewal, never a claim. Returns true when exactly one row was claimed.
fn claim_instance_lease(
    conn: &Connection,
    instance_id: &str,
    owner_token: &str,
    now: &str,
) -> Result<bool, ApiError> {
    let rows = conn
        .execute(
            "UPDATE workflow_instances SET owner_token = ?1, owner_generation = owner_generation + 1, instance_lease_expires_at = ?2 WHERE id = ?3 AND (owner_token IS NULL OR instance_lease_expires_at < ?4)",
            params![owner_token, instance_lease_until(), instance_id, now],
        )
        .map_err(ApiError::from)?;
    Ok(rows == 1)
}

/// Establish this process's ownership of an instance: renewal first
/// (same token, live lease), then claim (lapsed or absent lease).
/// Returns the instance's current `owner_generation` on success.
/// When neither statement matches, another live process owns the
/// instance — `INSTANCE_LEASED` (Conflict): the caller must not
/// touch it. Call inside the caller's transaction where one exists
/// (recovery's per-instance savepoint), so a rollback undoes a claim
/// and consumes no generation bump.
fn establish_instance_ownership(
    conn: &Connection,
    instance_id: &str,
    owner_token: &str,
) -> Result<i64, ApiError> {
    let now = now_str();
    if renew_instance_lease(conn, instance_id, owner_token, &now)? {
        return current_owner_generation(conn, instance_id);
    }
    if claim_instance_lease(conn, instance_id, owner_token, &now)? {
        return current_owner_generation(conn, instance_id);
    }
    Err(ApiError::new(
        crate::error::ErrorCode::Conflict,
        format!(
            "INSTANCE_LEASED: workflow instance {instance_id} is owned by another live engine process; this process must not advance or recover it"
        ),
    ))
}

/// The parent instance's CURRENT owner generation (the fence anchor
/// for conditional outcome writes).
fn current_owner_generation(conn: &Connection, instance_id: &str) -> Result<i64, ApiError> {
    conn.query_row(
        "SELECT owner_generation FROM workflow_instances WHERE id = ?1",
        params![instance_id],
        |r| r.get(0),
    )
    .map_err(ApiError::from)
}

/// Persist an exec node's fields with the OD-14 fence: the write
/// commits only when this process still holds the lock
/// (`locked_by` = our owner token) AND the node's stamped fence
/// still equals the parent instance's CURRENT generation. A
/// reclaimed instance (generation bumped by another owner) makes
/// this return 0 rows → `STALE_FENCE_REJECTED`: the caller must not
/// retry or re-execute; the node stays `running` and the next
/// recovery pass classifies it. `state_version` increments exactly
/// as `save_exec_node` does.
fn save_exec_node_fenced(
    conn: &Connection,
    node: &ExecNode,
    owner_token: &str,
) -> Result<(), ApiError> {
    let now = now_str();
    let rows = conn
        .execute(
            "UPDATE workflow_exec_nodes SET parent_path = ?1, kind = ?2, action_type = ?3, step_key = ?4, status = ?5, attempt = ?6, max_attempts = ?7, next_attempt_at = ?8, idempotency_key = ?9, logical_operation_id = ?10, locked_by = ?11, fence_generation = ?12, lease_expires_at = ?13, input_ref = ?14, output_ref = ?15, error_code = ?16, next_child_index = ?17, iteration_index = ?18, completed_iterations = ?19, current_item_key = ?20, item_count = ?21, empty_input = ?22, selected_branch = ?23, decision_id = ?24, waiting_child_path = ?25, reconciliation_verdict = ?26, next_reconcile_at = ?27, state_version = ?28, updated_at = ?29 WHERE id = ?30 AND locked_by = ?31 AND fence_generation = (SELECT owner_generation FROM workflow_instances WHERE id = ?32)",
            params![
                node.parent_path,
                node.kind,
                node.action_type,
                node.step_key,
                node.status,
                node.attempt,
                node.max_attempts,
                node.next_attempt_at,
                node.idempotency_key,
                node.logical_operation_id,
                node.locked_by,
                node.fence_generation,
                node.lease_expires_at,
                node.input_ref,
                node.output_ref,
                node.error_code,
                node.next_child_index,
                node.iteration_index,
                node.completed_iterations,
                node.current_item_key,
                node.item_count,
                node.empty_input,
                node.selected_branch,
                node.decision_id,
                node.waiting_child_path,
                node.reconciliation_verdict,
                node.next_reconcile_at,
                node.state_version + 1,
                now,
                node.id,
                owner_token,
                node.instance_id,
            ],
        )
        .map_err(ApiError::from)?;
    if rows != 1 {
        return Err(ApiError::stale_fence(format!(
            "STALE_FENCE_REJECTED: workflow instance {} node '{}' was reclaimed (owner generation moved) after this process locked it; the outcome write is refused, never retried or re-executed",
            node.instance_id, node.node_path
        )));
    }
    Ok(())
}

/// Audit a `STALE_FENCE_REJECTED` outcome write (best-effort, after
/// the rolled-back tx) so the rejection is on the record. Any other
/// error is left alone — it is not a fence rejection.
fn audit_stale_fence_rejection(engine: &Engine, instance_id: &str, err: &ApiError) {
    if err.code == crate::error::ErrorCode::StaleFenceRejected {
        let _ = engine.audit(
            WORKFLOW_ACTOR_ID,
            "workflow.step.stale_fence_rejected",
            instance_id,
            "failed",
            &err.message,
        );
    }
}

// ---------------------------------------------------------------------------
// Restart recovery (runs at engine startup)
// ---------------------------------------------------------------------------

/// Scan non-terminal instances, expire stale step leases, emit the
/// per-instance recovery event, and mark uncertain steps
/// `state-check` — they must be explicitly checked
/// (`workflow.checkStep`) before any retry. NEVER a blind
/// re-execute. Returns the resumed instance ids. Idempotent: a
/// second run finds no stale leases and emits nothing.
///
/// `trigger` names the pass kind (Gate 1 doc D §7) — `"startup"`
/// (engine start), `"maintenance"` (the 60 s tick), or `"on_demand"`
/// (Admin `workflow.recover`). The per-instance recovery event is
/// named by pass kind: a startup pass emits
/// `molecule.workflow.resumed_after_restart`; a maintenance /
/// on-demand pass emits `molecule.workflow.recovered` (the Phase 2
/// name, registered in v25, for doc D's maintenance-pass event —
/// so a tick's recovery is distinguishable from a startup's in the
/// outbox; the W6 naming note). Both carry the pass's
/// `recovery_run_id` + `trigger`. A node classified `uncertain`
/// here also emits `molecule.workflow.node.uncertain` in the same
/// per-instance tx (OD-19).
/// Limbo detection (recovery doc §3 step 5): an instance still
/// `running`/`waiting` whose only remaining work is a terminally
/// failed step/node — the crash window between the failed-node write
/// and `fail_instance`. Returns the failed row's error code and
/// whether it came from a flat step or an exec node, or `None` when
/// the instance is not limbo. A parallel sibling still `running` or
/// `waiting` means the join has not evaluated yet, so the instance is
/// NOT limbo: the sibling is classified by recovery and the instance
/// fails later via the normal join path once the sibling resolves.
/// Containers are ignored here — they sit `running` while a child
/// executes and are re-derived from their children on resume.
fn limbo_failure(
    conn: &Connection,
    instance_id: &str,
    now: &str,
) -> Result<Option<(String, &'static str)>, ApiError> {
    let in_flight_nodes: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM workflow_exec_nodes WHERE instance_id = ?1 AND kind IN ('leaf','set_variable') AND status IN ('running','waiting')",
            params![instance_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    let in_flight_steps: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM workflow_steps WHERE instance_id = ?1 AND status IN ('running','waiting')",
            params![instance_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if in_flight_nodes > 0 || in_flight_steps > 0 {
        return Ok(None);
    }
    let failed_node: Option<Option<String>> = conn
        .query_row(
            "SELECT error_code FROM workflow_exec_nodes WHERE instance_id = ?1 AND kind IN ('leaf','set_variable') AND status = 'failed' AND attempt >= max_attempts AND (next_attempt_at IS NULL OR next_attempt_at <= ?2) LIMIT 1",
            params![instance_id, now],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    if let Some(code) = failed_node {
        return Ok(Some((
            code.unwrap_or_else(|| "STEP_FAILED".to_string()),
            "exec node",
        )));
    }
    let failed_step: Option<Option<String>> = conn
        .query_row(
            "SELECT error_code FROM workflow_steps WHERE instance_id = ?1 AND status = 'failed' AND attempt >= max_attempts AND (next_attempt_at IS NULL OR next_attempt_at <= ?2) LIMIT 1",
            params![instance_id, now],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    if let Some(code) = failed_step {
        return Ok(Some((
            code.unwrap_or_else(|| "STEP_FAILED".to_string()),
            "flat step",
        )));
    }
    Ok(None)
}

/// Restart recovery (Gate 1 recovery algorithm §3; Automation Studio
/// Phase 2 W4, issue #26). One pass over every non-terminal instance,
/// per instance in its own SAVEPOINT (a crash at `mid-recovery`
/// leaves no half-recovered instance — D17 — and a second pass is a
/// no-op):
///   1. Skip instances owned by another live process (doc §3 step 2).
///      Ownership is established inside the savepoint (renewal first,
///      then claim); a rollback undoes a claim and consumes no
///      generation bump. A `Conflict` (INSTANCE_LEASED) here means
///      another live process owns the instance (race with the
///      pre-check) — the instance is skipped this pass, not fatal.
///   2. Limbo completion (doc §3 step 5): an instance still
///      `running`/`waiting` after a terminal step/node failure is
///      completed in one tx (status `failed`, `compensation_phase`
///      `pending`, `failed` event, audit row). Compensation itself
///      does NOT run here — `resume_compensation` (W7) picks up the
///      `pending` phase.
///   3. Stale-node classification: a `running` leaf/set_variable
///      node whose lease expired (or is absent) is quarantined. A
///      `relay.job.submit` node with a `relay_jobs` row for its
///      logical operation id becomes `uncertain` (dispatch reached
///      the adapter; the effect is unknown, verifiable via Gate 2
///      reconciliation); every other stale node — and every stale
///      flat step — becomes `state-check` (dispatch never happened,
///      or a local effect that never landed). Containers are never
///      quarantined: they hold no lease and are re-derived from
///      their children on resume.
///   4. The snapshot records the quarantined node paths
///      (`uncertainNodes` for `uncertain` nodes, `stateCheckNodes`
///      for `state-check` nodes — kept separate so W7 reconciliation
///      finds exactly the `uncertain` ones; flat steps keep
///      `uncertainSteps`), each node classified `uncertain` emits
///      `molecule.workflow.node.uncertain` (W8), and the
///      per-instance recovery event is emitted with the counts
///      (`resumed_after_restart` for a startup pass,
///      `molecule.workflow.recovered` for a maintenance / on-demand
///      pass — W8, Gate 1 doc D §7). State + events + audit are one
///      tx (OD-19).
///
/// `uncertain` nodes are created here but can only be resolved by
/// Gate 2 reconciliation / `workflow.checkStep` (W7).
pub fn restart_recovery(
    conn: &Connection,
    instance_id: &str,
    owner_token: &str,
    trigger: &str,
) -> Result<Vec<String>, ApiError> {
    // W8: the pass kind is caller-supplied and fail-closed — an
    // unknown trigger is a programming error, never silently
    // treated as a startup pass (the event name depends on it).
    if !matches!(trigger, "startup" | "maintenance" | "on_demand") {
        return Err(ApiError::validation(format!(
            "restart_recovery trigger must be 'startup', 'maintenance', or 'on_demand', got '{trigger}'"
        )));
    }
    let now = now_str();
    // W4: one run id per recovery pass, included in audit reasons
    // (recovery doc §7) so a pass's rows can be traced together.
    let run_id = crate::crypto::new_uuid();
    let _ = instance_id;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {INSTANCE_COLS} FROM workflow_instances WHERE status IN ('running', 'waiting') ORDER BY created_at ASC"
        ))
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], instance_from_row)
        .map_err(ApiError::from)?;
    let mut instances = Vec::new();
    for r in rows {
        instances.push(r.map_err(ApiError::from)?);
    }
    drop(stmt);
    let mut resumed: Vec<String> = Vec::new();
    for inst in instances {
        // Step 2: skip an instance owned by another live process
        // (it might still be advancing). It is claimed on a later
        // pass — maintenance tick, W6 — after its lease lapses.
        if let Some(other) = &inst.owner_token {
            if other != owner_token {
                if let Some(exp) = &inst.instance_lease_expires_at {
                    if exp.as_str() >= now.as_str() {
                        continue;
                    }
                }
            }
        }
        conn.execute_batch("SAVEPOINT wf_recovery")?;
        // Ownership is established inside the savepoint, so a
        // rollback below undoes a claim and consumes no generation
        // bump.
        match establish_instance_ownership(conn, &inst.id, owner_token) {
            Ok(_) => {}
            Err(e) if e.code == crate::error::ErrorCode::Conflict => {
                let _ = conn.execute_batch("RELEASE SAVEPOINT wf_recovery");
                continue;
            }
            Err(e) => {
                let _ = conn.execute_batch(
                    "ROLLBACK TO SAVEPOINT wf_recovery; RELEASE SAVEPOINT wf_recovery",
                );
                return Err(e);
            }
        }
        let applied = (|| -> Result<bool, ApiError> {
            // --- Limbo completion (doc §3 step 5) ---
            if let Some((error_code, origin)) = limbo_failure(conn, &inst.id, &now)? {
                conn.execute(
                    "UPDATE workflow_instances SET status = 'failed', compensation_phase = 'pending', completed_at = ?1, updated_at = ?1 WHERE id = ?2",
                    params![now, inst.id],
                )
                .map_err(ApiError::from)?;
                emit_workflow_event(
                    conn,
                    &inst.id,
                    "molecule.workflow.failed",
                    inst.correlation_id.as_deref(),
                    Some(&inst.trigger_event_id),
                    json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "errorCode": error_code, "status": "failed", "recoveryRunId": run_id, "limboCompleted": true}),
                )?;
                audit_row(
                    conn,
                    WORKFLOW_ACTOR_ID,
                    "workflow.instance.failed",
                    &inst.id,
                    "failed",
                    &format!("[recovery {run_id}] limbo completed: instance still '{}' after a terminal {origin} failure ({error_code}) — the crash window between the failed-node write and the terminal transition; marked failed with compensation pending", inst.status),
                )?;
                return Ok(true);
            }
            // --- Stale-node classification ---
            // Stale lease: running step whose lease expired (or a
            // running step with no lease at all — it can only be a
            // crashed lock).
            let stale_steps: Vec<WorkflowStep> = {
                let mut s = conn
                    .prepare(&format!(
                        "SELECT {STEP_COLS} FROM workflow_steps WHERE instance_id = ?1 AND status = 'running' AND (lease_expires_at IS NULL OR lease_expires_at < ?2)"
                    ))
                    .map_err(ApiError::from)?;
                let rs = s
                    .query_map(params![inst.id, now], step_from_row)
                    .map_err(ApiError::from)?;
                let mut out = Vec::new();
                for r in rs {
                    out.push(r.map_err(ApiError::from)?);
                }
                out
            };
            // Stale exec node: a `running` leaf/set_variable node
            // whose lease expired (or is absent). Containers are
            // excluded — they never hold a lease (only the leaf lock
            // stamps one) and are re-derived from children on resume.
            let stale_nodes: Vec<ExecNode> = {
                let mut s = conn
                    .prepare(&format!(
                        "SELECT {EXEC_NODE_COLS} FROM workflow_exec_nodes WHERE instance_id = ?1 AND kind IN ('leaf','set_variable') AND status = 'running' AND (lease_expires_at IS NULL OR lease_expires_at < ?2)"
                    ))
                    .map_err(ApiError::from)?;
                let rs = s
                    .query_map(params![inst.id, now], exec_node_from_row)
                    .map_err(ApiError::from)?;
                let mut out = Vec::new();
                for r in rs {
                    out.push(r.map_err(ApiError::from)?);
                }
                out
            };
            if stale_steps.is_empty() && stale_nodes.is_empty() {
                return Ok(false);
            }
            // Classify each stale exec node: a relay node with a job
            // row for its logical operation id is `uncertain`
            // (dispatch reached the adapter; the effect is unknown);
            // every other stale node is `state-check`.
            let mut uncertain_nodes: Vec<String> = Vec::new();
            let mut state_check_nodes: Vec<String> = Vec::new();
            for node in &stale_nodes {
                let uncertain = node.action_type.as_deref() == Some("relay.job.submit")
                    && match &node.logical_operation_id {
                        Some(id) => crate::relay::job_exists_for_logical_operation(conn, id)?,
                        None => false,
                    };
                let target = if uncertain {
                    "uncertain"
                } else {
                    "state-check"
                };
                conn.execute(
                    "UPDATE workflow_exec_nodes SET status = ?1, locked_by = NULL, lease_expires_at = NULL, state_version = state_version + 1, updated_at = ?2 WHERE id = ?3",
                    params![target, now, node.id],
                )
                .map_err(ApiError::from)?;
                if uncertain {
                    uncertain_nodes.push(node.node_path.clone());
                    // W8: the classification itself is an event
                    // (Gate 2 §3.2; registered in v25) — one
                    // `node.uncertain` per node classified uncertain,
                    // in the same per-instance tx as the status
                    // write (OD-19). Payload: the node path + the
                    // classification; the reason is a fixed string
                    // (no ids in free text — doc D §7 names node
                    // paths and error codes only).
                    let _ = emit_workflow_event(
                        conn,
                        &inst.id,
                        "molecule.workflow.node.uncertain",
                        inst.correlation_id.as_deref(),
                        Some(&inst.trigger_event_id),
                        json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "nodePath": node.node_path, "status": "uncertain", "reason": "stale lease expired: relay dispatch reached the adapter; effect unknown (Gate 2 §3.2)"}),
                    )?;
                } else {
                    state_check_nodes.push(node.node_path.clone());
                }
            }
            for step in &stale_steps {
                conn.execute(
                    "UPDATE workflow_steps SET status = 'state-check', locked_by = NULL, lease_expires_at = NULL WHERE id = ?1",
                    params![step.id],
                )
                .map_err(ApiError::from)?;
            }
            // Snapshot: append the quarantined node paths
            // (`uncertainNodes` / `stateCheckNodes`, deduped) and
            // step keys (`uncertainSteps`, as before).
            let state_v: Value = serde_json::from_str(&inst.state_json).unwrap_or(json!({}));
            let mut state_obj = state_v.as_object().cloned().unwrap_or_default();
            let mut uncertain: Vec<Value> = state_obj
                .get("uncertainSteps")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            for k in stale_steps.iter().map(|s| s.step_key.clone()) {
                if !uncertain.iter().any(|v| v.as_str() == Some(k.as_str())) {
                    uncertain.push(json!(k));
                }
            }
            state_obj.insert("uncertainSteps".to_string(), Value::Array(uncertain));
            let mut uncertain_ns: Vec<Value> = state_obj
                .get("uncertainNodes")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            for p in &uncertain_nodes {
                if !uncertain_ns.iter().any(|v| v.as_str() == Some(p.as_str())) {
                    uncertain_ns.push(json!(p));
                }
            }
            state_obj.insert("uncertainNodes".to_string(), Value::Array(uncertain_ns));
            let mut state_check_ns: Vec<Value> = state_obj
                .get("stateCheckNodes")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            for p in &state_check_nodes {
                if !state_check_ns
                    .iter()
                    .any(|v| v.as_str() == Some(p.as_str()))
                {
                    state_check_ns.push(json!(p));
                }
            }
            state_obj.insert("stateCheckNodes".to_string(), Value::Array(state_check_ns));
            let new_state = Value::Object(state_obj).to_string();
            conn.execute(
                "UPDATE workflow_instances SET state_json = ?1, updated_at = ?2 WHERE id = ?3",
                params![new_state, now, inst.id],
            )
            .map_err(ApiError::from)?;
            // W8: the per-instance recovery event, named by pass
            // kind (Gate 1 doc D §7) — a startup pass emits
            // `resumed_after_restart`; a maintenance / on-demand
            // pass emits `molecule.workflow.recovered` (the Phase 2
            // name, registered in v25, for doc D's maintenance-pass
            // event). Both carry the pass's `recovery_run_id` +
            // `trigger` (doc D §7 requires the run id in the
            // payload — the W4 emission omitted it).
            let recovery_event_type = if trigger == "startup" {
                "molecule.workflow.resumed_after_restart"
            } else {
                "molecule.workflow.recovered"
            };
            let _ = emit_workflow_event(
                conn,
                &inst.id,
                recovery_event_type,
                inst.correlation_id.as_deref(),
                Some(&inst.trigger_event_id),
                json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "expiredLeases": stale_steps.len() + stale_nodes.len(), "uncertainStepCount": stale_steps.len(), "uncertainNodes": uncertain_nodes, "uncertainNodeCount": uncertain_nodes.len(), "stateCheckNodes": state_check_nodes, "stateCheckNodeCount": state_check_nodes.len(), "recoveryRunId": run_id, "trigger": trigger}),
            )?;
            // W8: the audit action + reason name the pass kind — a
            // maintenance pass is not a restart.
            let (audit_action, audit_summary) = if trigger == "startup" {
                (
                    "workflow.instance.resumed_after_restart",
                    "resumed after restart",
                )
            } else {
                ("workflow.instance.recovered", "recovered")
            };
            audit_row(
                conn,
                WORKFLOW_ACTOR_ID,
                audit_action,
                &inst.id,
                "success",
                &format!("[recovery {run_id}] {audit_summary}: {} stale lease(s) expired — {} exec node(s) quarantined ({} uncertain, {} state-check), {} flat step(s) marked state-check", stale_steps.len() + stale_nodes.len(), stale_nodes.len(), uncertain_nodes.len(), state_check_nodes.len(), stale_steps.len()),
            )?;
            Ok(true)
        })();
        match applied {
            Ok(true) => {
                conn.execute_batch("RELEASE SAVEPOINT wf_recovery")
                    .map_err(ApiError::from)?;
                resumed.push(inst.id.clone());
                // P-D (NB-3) K8: crash point mid-recovery, between
                // per-instance SAVEPOINTs (Gate 1 D17).
                crash_point("mid-recovery");
            }
            Ok(false) => {
                conn.execute_batch("RELEASE SAVEPOINT wf_recovery")
                    .map_err(ApiError::from)?;
            }
            Err(e) => {
                let _ = conn.execute_batch(
                    "ROLLBACK TO SAVEPOINT wf_recovery; RELEASE SAVEPOINT wf_recovery",
                );
                return Err(e);
            }
        }
    }
    Ok(resumed)
}

// ---------------------------------------------------------------------------
// Outbox consumer "workflow" + ECA workflow.start
// ---------------------------------------------------------------------------

/// Chain-depth + loop-guard check for starting a definition from a
/// delivered event. Returns Ok(()) when the start may proceed, or a
/// refusal reason (recorded by the caller, never retried — the
/// delivery itself succeeded; only the workflow action is declined).
fn guard_chain(
    conn: &Connection,
    definition_id: &str,
    trigger_event_id: &str,
) -> Result<(), String> {
    let chain = events::causation_chain(conn, trigger_event_id);
    if chain.len() > events::MAX_CHAIN_DEPTH {
        return Err(format!(
            "max-chain-depth: causation chain has depth {} (max {}); the workflow does not fire on this event",
            chain.len(),
            events::MAX_CHAIN_DEPTH
        ));
    }
    // Loop guard: refuse when this definition already has an
    // instance in the ANCESTORS of the triggering event's causation
    // chain (an event the definition's own earlier instance caused).
    // The trigger event itself is deliberately excluded: a
    // redelivery of the exact same trigger event is not a loop, it
    // is an idempotent duplicate, and `start_from_event` handles it
    // by returning the existing instance and emitting
    // `trigger_skipped_duplicate`. (Defect found by the Step 14
    // replay-safety integration test, 2026-12-02: the guard used to
    // include the trigger event, so a redelivery was swallowed as a
    // loop-guard skip and no duplicate event was ever recorded.)
    if chain.len() <= 1 {
        return Ok(());
    }
    let ancestors = &chain[1..];
    let placeholders = ancestors.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT COUNT(*) FROM workflow_instances WHERE definition_id = ?1 AND trigger_event_id IN ({placeholders})"
    );
    let mut args: Vec<String> = vec![definition_id.to_string()];
    args.extend(ancestors.iter().cloned());
    let arg_refs: Vec<&dyn rusqlite::types::ToSql> = args
        .iter()
        .map(|a| a as &dyn rusqlite::types::ToSql)
        .collect();
    let n: i64 = conn
        .query_row(&sql, &arg_refs[..], |r| r.get(0))
        .unwrap_or(0);
    if n > 0 {
        return Err(
            "loop-guard: this definition already has an instance in the causation chain of the triggering event; refusing to fire again on its own chain".to_string(),
        );
    }
    Ok(())
}

/// Start one instance from a delivered event (shared by the outbox
/// consumer and the ECA `workflow.start` action). Idempotent: a
/// redelivered trigger returns the existing instance and emits
/// `trigger_skipped_duplicate`. Returns (instance_id, duplicate).
fn start_from_event(
    engine: &Engine,
    definition: &WorkflowDefinition,
    trigger: &OutboxRow,
    started_by: &str,
    input: Value,
) -> Result<(String, bool), ApiError> {
    let trigger_event = events::outbox_envelope(trigger, &engine.instance_id);
    let def_trigger: Value = serde_json::from_str(&definition.trigger_json).unwrap_or(json!({}));
    let condition = def_trigger.get("condition").cloned().unwrap_or(Value::Null);
    if !condition.is_null() && !events::eval_condition(&condition, &trigger_event) {
        return Err(ApiError::validation(
            "Workflow trigger condition did not match the delivered event",
        ));
    }
    let instance_id = format!("wf-inst-{}", crypto::new_uuid());
    let now = now_str();
    let state = json!({
        "input": input,
        "triggerEvent": trigger_event,
        "stepResults": {},
        "delegation": Value::Null,
        "uncertainSteps": [],
        "chainDepth": events::causation_chain(&engine.conn, &trigger.event_id).len(),
    });
    // Idempotency first: the UNIQUE (definition_id,
    // trigger_event_id) constraint is the backstop, but check
    // explicitly so a duplicate emits trigger_skipped_duplicate
    // instead of failing on the constraint.
    let existing: Option<String> = engine
        .conn
        .query_row(
            "SELECT id FROM workflow_instances WHERE definition_id = ?1 AND trigger_event_id = ?2",
            params![definition.id, trigger.event_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    if let Some(id) = existing {
        let inst = load_instance(&engine.conn, &id)?;
        let _ = crate::itsm::in_tx(engine, |engine| {
            emit_instance_event(
                engine,
                &inst,
                "molecule.workflow.trigger_skipped_duplicate",
                json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "triggerEventId": trigger.event_id, "triggerEventType": trigger.event_type}),
            )?;
            Ok(())
        });
        return Ok((id, true));
    }
    let correlation = trigger.correlation_id.clone();
    let aggregate_type = trigger.entity_type.clone();
    let aggregate_id = trigger.aggregate_id.clone();
    let chain_depth = events::causation_chain(&engine.conn, &trigger.event_id).len() as i64;
    let catalogue_version = current_catalogue_version(&engine.conn).unwrap_or(0);
    crate::itsm::in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO workflow_instances(id, definition_id, definition_version, status, trigger_event_id, correlation_id, aggregate_type, aggregate_id, state_json, current_step, started_by, authorized_by, created_at, updated_at, completed_at, owner_token, instance_lease_expires_at) VALUES (?1, ?2, ?3, 'running', ?4, ?5, ?6, ?7, ?8, NULL, ?9, NULL, ?10, ?10, NULL, ?11, ?12)",
                params![instance_id, definition.id, definition.version, trigger.event_id, correlation, aggregate_type, aggregate_id, state.to_string(), started_by, now, engine.owner_token, instance_lease_until()],
            )
            .map_err(ApiError::from)?;
        // D-14: immutable start inputs — event-triggered starts
        // supply the REAL trigger event id and envelope.
        write_instance_inputs(
            &engine.conn,
            &instance_id,
            &input,
            Some(trigger.event_id.as_str()),
            Some(&trigger_event),
            &definition.id,
            definition.version,
            catalogue_version,
            started_by,
            None,
            None,
            chain_depth,
        )?;
        let inst = WorkflowInstance {
            id: instance_id.clone(),
            definition_id: definition.id.clone(),
            definition_version: definition.version,
            status: "running".to_string(),
            trigger_event_id: trigger.event_id.clone(),
            correlation_id: correlation.clone(),
            aggregate_type: Some(aggregate_type),
            aggregate_id: Some(aggregate_id),
            state_json: state.to_string(),
            current_step: None,
            started_by: started_by.to_string(),
            authorized_by: None,
            created_at: now.clone(),
            updated_at: now.clone(),
            completed_at: None,
            interpreter_version: None,
            owner_token: Some(engine.owner_token.clone()),
            owner_generation: 0,
            instance_lease_expires_at: Some(instance_lease_until()),
            compensation_phase: "not_started".to_string(),
            compensation_position: 0,
        };
        emit_instance_event(
            engine,
            &inst,
            "molecule.workflow.trigger_matched",
            json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "triggerEventId": trigger.event_id, "triggerEventType": trigger.event_type}),
        )?;
        emit_instance_event(
            engine,
            &inst,
            "molecule.workflow.started",
            json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "triggerEventId": trigger.event_id, "triggerEventType": trigger.event_type, "status": "running"}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        started_by,
        "workflow.instance.started",
        &instance_id,
        "success",
        &format!("definition {} v{}", definition.id, definition.version),
    );
    Ok((instance_id, false))
}

/// The outbox consumer: workflows trigger from the delivered event,
/// never from a DB poll. Per-aggregate ordering comes from the
/// single-threaded sweep (creation order); a gap pauses delivery
/// per the existing consumer contract. Returns Ok for every
/// non-infrastructure outcome — a refused start (depth, loop
/// guard, disabled definition) is a deliberate decline, not a
/// delivery failure, so it must not retry and spam. Only a DB
/// failure is Err (retryable by the dispatcher).
pub fn apply_event(engine: &Engine, row: &OutboxRow) -> Result<(), ApiError> {
    let mut stmt = engine
        .conn
        .prepare(&format!(
            "SELECT {DEFINITION_COLS} FROM workflow_definitions WHERE enabled = 1 AND version = (SELECT MAX(version) FROM workflow_definitions d2 WHERE d2.id = workflow_definitions.id)"
        ))
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], definition_from_row)
        .map_err(ApiError::from)?;
    let mut defs: Vec<WorkflowDefinition> = Vec::new();
    for r in rows {
        let d = r.map_err(ApiError::from)?;
        let trigger: Value = serde_json::from_str(&d.trigger_json).unwrap_or(json!({}));
        if trigger.get("eventType").and_then(|v| v.as_str()) == Some(row.event_type.as_str()) {
            defs.push(d);
        }
    }
    drop(stmt);
    for def in defs {
        if let Err(reason) = guard_chain(&engine.conn, &def.id, &row.event_id) {
            let _ = engine.audit(
                WORKFLOW_ACTOR_ID,
                "workflow.trigger.skipped",
                &def.id,
                "denied",
                &reason,
            );
            continue;
        }
        let input = json!({
            "triggerEventType": row.event_type,
            "entityType": row.entity_type,
            "entityId": row.entity_id,
            "aggregateId": row.aggregate_id,
        });
        match start_from_event(engine, &def, row, WORKFLOW_ACTOR_ID, input) {
            Ok((instance_id, _dup)) => {
                // Advance synchronously: the consumer runs the
                // workflow's steps (each in its own transaction)
                // rather than leaving a runnable instance behind.
                // A step that waits or fails stops the advance
                // honestly; the instance stays visible with its
                // recorded state.
                let _ = advance_instance(engine, &instance_id);
            }
            Err(e) => {
                // A condition mismatch is a skip, not a failure.
                let _ = engine.audit(
                    WORKFLOW_ACTOR_ID,
                    "workflow.trigger.skipped",
                    &def.id,
                    "denied",
                    &e.message,
                );
            }
        }
    }
    Ok(())
}

/// ECA `workflow.start` action: lets existing ECA rules launch
/// workflows. Validates the referenced definition exists and is
/// enabled; unknown/disabled definition = refused with a clear
/// error (recorded in the rule run, never silently skipped).
pub fn start_from_eca(engine: &Engine, action: &Value, row: &OutboxRow) -> (bool, String) {
    let definition_id = action
        .get("definitionId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if definition_id.is_empty() {
        return (
            false,
            "workflow.start refused: action needs a 'definitionId'".to_string(),
        );
    }
    let def = match load_definition_latest(&engine.conn, &definition_id) {
        Ok(d) => d,
        Err(_) => {
            return (
                false,
                format!(
                    "workflow.start refused: workflow definition '{definition_id}' does not exist"
                ),
            )
        }
    };
    if !def.enabled {
        return (
            false,
            format!("workflow.start refused: workflow definition '{definition_id}' is disabled"),
        );
    }
    if let Err(reason) = guard_chain(&engine.conn, &def.id, &row.event_id) {
        return (false, format!("workflow.start refused: {reason}"));
    }
    let input = json!({
        "triggerEventType": row.event_type,
        "entityType": row.entity_type,
        "entityId": row.entity_id,
        "aggregateId": row.aggregate_id,
        "viaEcaRule": true,
    });
    match start_from_event(engine, &def, row, WORKFLOW_ACTOR_ID, input) {
        Ok((instance_id, dup)) => {
            if dup {
                (
                    true,
                    format!("workflow.start: duplicate trigger, existing instance {instance_id}"),
                )
            } else {
                let _ = advance_instance(engine, &instance_id);
                (
                    true,
                    format!("workflow.start: instance {instance_id} started"),
                )
            }
        }
        Err(e) => (false, format!("workflow.start failed: {}", e.message)),
    }
}

// ---------------------------------------------------------------------------
// Timers
// ---------------------------------------------------------------------------

/// Fire due timers (workflow.processTimers): each due timer marks
/// its step completed, emits `timer_fired`, and advances the
/// instance. Returns the fired timer ids.
/// Automation Studio Phase 2 W6 (OD-11/OD-16/OD-17/OD-18):
/// `workflow.recover` — run the W4 restart-recovery pass on demand.
/// Two callers, checked in this order. First, the maintenance tick:
/// params carry `maintenanceToken` (64 lowercase-hex chars = the
/// 32-byte per-launch token), verified with a constant-time
/// comparison against the token read from fd 3 at startup, BEFORE any
/// permission check (OD-18). On match the actor is
/// `system:maintenance`. A presented token that does not match — or
/// no token held by this engine (started without fd 3) — is denied
/// and never falls through to the session path. The token value is
/// never logged or returned. Second, Admin on-demand: no token → a
/// logged-in Admin session with `workflow:recover` (Admin only,
/// OD-17); actor = the Admin user's username.
///
/// The pass is the W4 `restart_recovery` path: one pass over every
/// non-terminal instance, per instance in its own SAVEPOINT, live
/// owned instances skipped, limbo completed as failed with
/// `compensation_phase` `pending` (compensation itself does NOT run
/// — W7's `resume_compensation` owns it), `needs_intervention`
/// `needs_intervention`
/// instances left fenced, a second pass is a no-op. The tick
/// classifies/quarantines only — it never advances, never fires
/// timers, never dispatches the outbox (OD-16). One deliberate
/// addition (verify loop, D-V7): after the recovery pass the tick
/// runs the checks engine's due-soak sweep — leased, idempotent,
/// bounded by the stored authorization contexts — so a pending
/// soak completes periodically while the app runs, not only at
/// startup or on a manual verify call. A pass-level audit
/// row records who invoked the pass (the per-instance rows inside
/// `restart_recovery` carry `system:workflow`).
pub fn recover(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    // W8: the pass kind follows the caller — the maintenance tick
    // ("maintenance") or an Admin on-demand call ("on_demand") — so
    // the per-instance recovery event is named by pass kind (Gate 1
    // doc D §7): maintenance / on-demand passes emit
    // `molecule.workflow.recovered`, never `resumed_after_restart`
    // (the W6 naming note).
    let (actor, trigger) = if params.get("maintenanceToken").is_some() {
        // Token attempt: the key being present means the caller is
        // authenticating as the maintenance tick, not as a user. A
        // malformed or non-matching token is denied outright — it
        // never falls through to the session path.
        let presented = params
            .get("maintenanceToken")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::denied("Invalid maintenance token"))?;
        let presented_bytes = data_encoding::HEXLOWER
            .decode(presented.trim().as_bytes())
            .map_err(|_| ApiError::denied("Invalid maintenance token"))?;
        let presented_arr: [u8; 32] = presented_bytes
            .try_into()
            .map_err(|_| ApiError::denied("Invalid maintenance token"))?;
        match &engine.maintenance_token {
            Some(held) if crate::crypto::ct_eq_32(held, &presented_arr) => {
                (MAINTENANCE_ACTOR_ID.to_string(), "maintenance")
            }
            _ => {
                // Failed privileged access attempt: record it in the
                // audit chain (no token value in the reason) and deny.
                let _ = engine.audit(
                    MAINTENANCE_ACTOR_ID,
                    "workflow.recover",
                    "workflow.recover",
                    "denied",
                    "invalid maintenance token",
                );
                return Err(ApiError::denied("Invalid maintenance token"));
            }
        }
    } else {
        // Admin on-demand path (OD-17).
        let ctx =
            engine.require_session(params, "workflow.recover", Some(PERM_WORKFLOW_RECOVER))?;
        (ctx.username, "on_demand")
    };
    let resumed = restart_recovery(
        &engine.conn,
        &engine.instance_id,
        &engine.owner_token,
        trigger,
    )?;
    // Verify loop D-V7: periodic due-soak sweep on the maintenance
    // tick (and the Admin on-demand pass). Best-effort — a sweep
    // failure is reported in the response, never fails recovery.
    let soak_sweep = match crate::checks::soak_sweep(engine) {
        Ok(v) => v,
        Err(e) => json!({"error": e.message}),
    };
    engine
        .audit(
            &actor,
            "workflow.recover",
            "workflow.recover",
            "success",
            &format!(
                "recovery pass: {} instance(s) resumed; soak sweep claimed {}",
                resumed.len(),
                soak_sweep
                    .get("claimed")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0)
            ),
        )
        .map_err(ApiError::from)?;
    Ok(json!({
        "recovered": resumed,
        "recoveredCount": resumed.len(),
        "actor": actor,
        "soakSweep": soak_sweep,
    }))
}

// ---------------------------------------------------------------------------
// Automation Studio Phase 2 (W7): new RPCs
// ---------------------------------------------------------------------------

/// `workflow.reconcile` — `workflow:manage` (G2-OD-2/G2-OD-5).
/// Applies one reconciliation verdict (Gate 2 §3.4's six) to an
/// `uncertain` exec node. The operator supplies the verdict +
/// evidence: for `external_*` verdicts the adapter's confirmation
/// (an outcome reference for `external_succeeded`, an error code
/// for `external_failed` — `evidenceRef` is REQUIRED, "anything
/// less is not evidence", contract matrix §5); for `operator_*`
/// verdicts the operator's attestation (a `note`; required as
/// attestation for `operator_retry` on a non-idempotent action,
/// the 4C rule, mirroring `checkStep`).
///
/// Guards, in order: the node must exist and be `uncertain`
/// (`state-check` nodes go through `workflow.checkStep`); a verdict
/// for a node on an instance whose compensation phase is already
/// terminal is a late reconciliation and is refused
/// (`LATE_RECONCILIATION_REFUSED_TERMINAL`, audited, contract
/// matrix §6 step 7); on a terminal instance (`failed` with phase
/// `needs_intervention`, or `cancelled`) only `completed`/`failed`
/// verdicts are permitted — `retry` and `external_in_progress`
/// are refused (Gate 1 §8 rule 2b). The verdict + transition +
/// slot release + unblock + event + audit are one tx (OD-19, via
/// `apply_node_verdict`). After a resolving verdict on a
/// non-terminal instance the instance advances; a terminal
/// instance is never reopened.
pub fn reconcile(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "workflow.reconcile", Some(PERM_WORKFLOW_MANAGE))?;
    let instance_id = p_str(params, "instanceId")?.to_string();
    let node_path = p_str(params, "nodePath")?.to_string();
    let verdict = p_str(params, "verdict")?.to_string();
    if !matches!(
        verdict.as_str(),
        "external_succeeded"
            | "external_failed"
            | "external_in_progress"
            | "operator_completed"
            | "operator_failed"
            | "operator_retry"
    ) {
        return Err(ApiError::validation(
            "workflow.reconcile verdict must be one of external_succeeded, external_failed, external_in_progress, operator_completed, operator_failed, operator_retry (Gate 2 §3.4)",
        ));
    }
    let evidence_ref = p_opt_str(params, "evidenceRef").unwrap_or("").to_string();
    if evidence_ref.len() > 500 {
        return Err(ApiError::validation(
            "workflow.reconcile evidenceRef must be <= 500 characters",
        ));
    }
    let note = p_opt_str(params, "note").unwrap_or("").to_string();
    if note.len() > 500 {
        return Err(ApiError::validation(
            "workflow.reconcile note must be <= 500 characters",
        ));
    }
    // Free text (evidence ref / note) is secret-scanned before
    // persistence — the verdict row and the audit row are
    // hash-chained records that must never carry credentials
    // (Gate 4 §1.3; the audit path scans again at write).
    crate::secret_scan::scan_text(&evidence_ref).map_err(|_| {
        ApiError::validation(
            "workflow.reconcile evidenceRef refused: suspected secret content (fail-closed)",
        )
    })?;
    crate::secret_scan::scan_text(&note).map_err(|_| {
        ApiError::validation(
            "workflow.reconcile note refused: suspected secret content (fail-closed)",
        )
    })?;
    // An adapter-sourced verdict without adapter evidence is not
    // a verdict: "anything less is not evidence" (contract matrix
    // §5). In particular an "unknown operation id" answer records
    // NO verdict — the node stays `uncertain` and only the
    // operator (`checkStep`) resolves it (R-5).
    if verdict.starts_with("external_") && evidence_ref.trim().is_empty() {
        return Err(ApiError::validation(format!(
            "workflow.reconcile verdict '{verdict}' requires evidenceRef: an adapter-sourced verdict must carry the adapter's outcome reference (external_succeeded) or error code (external_failed) — an unknown operation id is not evidence, and the node stays uncertain (R-5)"
        )));
    }
    // The instance must exist before ownership is established
    // (establish_instance_ownership alone would report a missing
    // instance as INSTANCE_LEASED).
    load_instance(&engine.conn, &instance_id)?;
    // W4 (OD-14): reconcile writes establish ownership first.
    establish_instance_ownership(&engine.conn, &instance_id, &engine.owner_token)?;
    let instance = load_instance(&engine.conn, &instance_id)?;
    let node = load_exec_node(&engine.conn, &instance_id, &node_path)?.ok_or_else(|| {
        ApiError::unknown(format!(
            "No node '{node_path}' on workflow instance {instance_id}"
        ))
    })?;
    if node.status != "uncertain" {
        return Err(ApiError::validation(format!(
            "Node '{node_path}' is '{}', not uncertain — workflow.reconcile resolves uncertain nodes only (a state-check node goes through workflow.checkStep)",
            node.status
        )));
    }
    // Late reconciliation (contract matrix §6 step 7): the
    // compensation phase is already terminal — refuse, audit the
    // refusal (actor + node + verdict + reason), never change the
    // terminal outcome. The audit row is the record; no verdict
    // row is written (a refused verdict is not a verdict).
    if instance.status == "failed" && is_terminal_compensation_phase(&instance.compensation_phase) {
        let _ = engine.audit(
            &ctx.username,
            "workflow.reconcile",
            &instance_id,
            "failed",
            &format!(
                "late reconciliation refused: node '{node_path}' verdict '{verdict}' on an instance whose compensation phase is already '{}' (terminal) — the terminal outcome is never changed; start a new instance if remediation is needed",
                instance.compensation_phase
            ),
        );
        return Err(ApiError::late_reconciliation_refused_terminal(format!(
            "Late reconciliation refused: node '{node_path}' is on an instance whose compensation phase is already '{}' (terminal) — a terminal instance is never reopened (contract matrix §6 step 7)",
            instance.compensation_phase
        )));
    }
    let terminal_instance = is_terminal_status(&instance.status);
    // Gate 1 §8 rule 2b: on a terminal instance only
    // `completed` / `failed` verdicts are permitted.
    if terminal_instance && matches!(verdict.as_str(), "operator_retry" | "external_in_progress") {
        return Err(ApiError::validation(format!(
            "workflow.reconcile verdict '{verdict}' is refused on a terminal instance ('{}'): only completed/failed verdicts are permitted after terminal — a retry would re-execute a step on a failed/cancelled instance (Gate 1 §8 rule 2b)",
            instance.status
        )));
    }
    // 4C attestation (mirrors checkStep): retrying a
    // non-idempotent action is a fresh execution of an effect that
    // may already have landed, so the operator must attest — a
    // non-empty note stating the effect did not occur or is safe
    // to repeat.
    if verdict == "operator_retry" && note.trim().is_empty() {
        let catalogue = load_catalogue(&engine.conn)?;
        if let Some(action_type) = &node.action_type {
            if action_is_external_non_idempotent(&catalogue, action_type) {
                return Err(ApiError::validation(format!(
                    "workflow.reconcile operator_retry of node '{node_path}' ({action_type}) requires operator attestation: the action declares idempotencySupport 'none', so a manual retry may repeat an effect that already landed — pass a non-empty note attesting the effect did not occur or is safe to repeat (Gate 2 §4.2, 4C qualification)"
                )));
            }
        }
    }
    let evidence_source = if verdict.starts_with("external_") {
        "adapter"
    } else {
        "operator"
    };
    let detail = format!("reconcile: operator confirmed completed ({note})");
    let applied = apply_node_verdict(
        engine,
        &ctx.username,
        &instance,
        &node,
        &verdict,
        evidence_source,
        "workflow.reconcile",
        "workflow.reconcile",
        &evidence_ref,
        &note,
        &detail,
    )?;
    // A resolving verdict on a live instance resumes it (the
    // interpreter continues past the resolved node, or fails the
    // instance if the node resolved to `failed`). A terminal
    // instance is never advanced; an in-progress verdict leaves
    // the node uncertain, so there is nothing to advance.
    if !terminal_instance {
        if let VerdictApplication::Resolved { .. } = applied {
            let out = advance_instance(engine, &instance_id)?;
            return Ok(out);
        }
    }
    Ok(json!({
        "instanceId": instance_id,
        "nodePath": node_path,
        "nodeStatus": match applied {
            VerdictApplication::Resolved { ref node_status } => node_status.clone(),
            VerdictApplication::StillUncertain => "uncertain".to_string(),
        },
        "verdict": verdict,
        "evidenceSource": evidence_source,
        "compensationPhase": load_instance(&engine.conn, &instance_id)?.compensation_phase,
        "instanceStatus": load_instance(&engine.conn, &instance_id)?.status,
    }))
}

/// `workflow.resume_compensation` — `workflow:manage` (OD-12).
/// Resumes a stranded post-terminal compensation phase by
/// re-invoking W5's `run_compensation` (node rows under
/// `compensation.<key>` are authoritative;
/// `compensation_position` is a hint only — completed compensation
/// steps are never re-run).
///
/// Phases: `pending` → `running` (in a tx with audit) then the
/// driver runs; `running` → the driver re-runs (re-entrant resume
/// after a stall or crash); `needs_intervention` → refused
/// (`COMPENSATION_BLOCKED_NEEDS_INTERVENTION` — resolve the
/// uncertain nodes first; the resolve path moves the phase to
/// `pending`); a `running` phase with an uncertain compensation
/// node is refused the same way; terminal phases
/// (`completed` / `partial` / `failed` / `abandoned`),
/// `not_started`, and non-`failed` instances → refused
/// (`COMPENSATION_NOT_RESUMABLE`). Never re-runs compensation for
/// a terminal phase.
pub fn resume_compensation(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "workflow.resume_compensation",
        Some(PERM_WORKFLOW_MANAGE),
    )?;
    let instance_id = p_str(params, "instanceId")?.to_string();
    load_instance(&engine.conn, &instance_id)?;
    establish_instance_ownership(&engine.conn, &instance_id, &engine.owner_token)?;
    let instance = load_instance(&engine.conn, &instance_id)?;
    if instance.status != "failed" {
        return Err(ApiError::compensation_not_resumable(format!(
            "workflow.resume_compensation refuses instance {instance_id}: status is '{}', not 'failed' — compensation only runs after a failure",
            instance.status
        )));
    }
    // The definition must load + parse before the phase moves:
    // a definition that cannot be read cannot compensate, and
    // the phase must not be left `running` with no way forward.
    let comp = match load_definition_version(
        &engine.conn,
        &instance.definition_id,
        instance.definition_version,
    ) {
        Ok(d) => match parse_steps_json(&d.steps_json) {
            Ok((_, c)) => c,
            Err(e) => {
                return Err(ApiError::validation(format!(
                    "workflow.resume_compensation refuses instance {instance_id}: definition '{}' version {} cannot be parsed ({e}) — compensation is unavailable (DEFINITION_UNAVAILABLE)",
                    instance.definition_id, instance.definition_version
                )))
            }
        },
        Err(e) => {
            return Err(ApiError::validation(format!(
                "workflow.resume_compensation refuses instance {instance_id}: definition '{}' version {} cannot be loaded ({e}) — compensation is unavailable (DEFINITION_UNAVAILABLE)",
                instance.definition_id, instance.definition_version
            )))
        }
    };
    match instance.compensation_phase.as_str() {
        "needs_intervention" => {
            return Err(ApiError::compensation_blocked_needs_intervention(format!(
                "workflow.resume_compensation refuses instance {instance_id}: compensation_phase is 'needs_intervention' — unresolved uncertain/state-check node(s) remain; resolve them via workflow.reconcile / workflow.checkStep first (the phase moves to 'pending' when the last one resolves)"
            )));
        }
        "running" => {
            // A `running` phase with an uncertain compensation
            // node is blocked the same way (B5 §6 step 5): the
            // node must resolve first — re-invoking the driver
            // would only abort on it again.
            let unresolved_comp: i64 = engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path LIKE 'compensation.%' AND status IN ('uncertain', 'state-check')",
                    params![instance_id],
                    |r| r.get(0),
                )
                .map_err(ApiError::from)?;
            if unresolved_comp > 0 {
                return Err(ApiError::compensation_blocked_needs_intervention(format!(
                    "workflow.resume_compensation refuses instance {instance_id}: {unresolved_comp} compensation node(s) still uncertain/state-check — resolve them via workflow.reconcile / workflow.checkStep first (the phase moves to 'pending' when the last one resolves)"
                )));
            }
        }
        "pending" => {
            // Move `pending` → `running` in a tx with audit, then
            // run the driver below (it requires phase `running`).
            crate::itsm::in_tx(engine, |engine| {
                let rows = engine
                    .conn
                    .execute(
                        "UPDATE workflow_instances SET compensation_phase = 'running', updated_at = ?1 WHERE id = ?2 AND compensation_phase = 'pending'",
                        params![now_str(), instance_id],
                    )
                    .map_err(ApiError::from)?;
                if rows != 1 {
                    return Err(ApiError::validation(format!(
                        "Instance {instance_id} is no longer compensation-pending; it changed while this resume was running — re-read the instance and try again"
                    )));
                }
                audit_row(
                    &engine.conn,
                    &ctx.username,
                    "workflow.compensation.resume",
                    &instance_id,
                    "success",
                    "compensation resumed by operator: phase 'pending' -> 'running'",
                )?;
                Ok(())
            })?;
        }
        other => {
            return Err(ApiError::compensation_not_resumable(format!(
                "workflow.resume_compensation refuses instance {instance_id}: compensation_phase is '{other}' — nothing to resume (terminal phases and 'not_started' never re-run)"
            )));
        }
    }
    // Re-invoke the W5 driver (re-entrant; completed steps are
    // never re-run — the rows are authoritative). It runs
    // synchronously to Done / Failed / stall / abort, so the
    // returned instance JSON shows the post-run phase.
    let inst = load_instance(&engine.conn, &instance_id)?;
    run_compensation(engine, &inst, &comp);
    Ok(instance_json(&load_instance(&engine.conn, &instance_id)?))
}

/// `workflow.releaseRelaySlot` — `workflow:manage` (G2-OD-4,
/// contract matrix §8.4). Releases a Relay concurrency slot held
/// by an `uncertain` job WITHOUT resolving the node: the slot is
/// the job row's membership in the active-status set (5 jobs per
/// group), so releasing it moves the job out of that set
/// (`status = 'released'`, `reconciliation_status = 'uncertain'`
/// — the outcome is still unknown). The node stays `uncertain`
/// and still requires reconciliation; the release never authorizes
/// a retry and never changes the outcome taxonomy.
///
/// The release is audited with actor, job, group, step, reason,
/// and the explicit acknowledgement that the external operation may
/// still be running. The `reason` (≤ 500 chars, required,
/// secret-scanned) is that acknowledgement. A slot already free
/// (job closed / released / resolved) is refused — there is
/// nothing to release.
pub fn release_relay_slot(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "workflow.releaseRelaySlot",
        Some(PERM_WORKFLOW_MANAGE),
    )?;
    let instance_id = p_str(params, "instanceId")?.to_string();
    let step_key = p_str(params, "stepKey")?.to_string();
    let reason = p_str(params, "reason")?.to_string();
    if reason.trim().is_empty() {
        return Err(ApiError::validation(
            "workflow.releaseRelaySlot reason is required: releasing a slot while the external operation may still be running needs an explicit, recorded reason (≤ 500 characters)",
        ));
    }
    if reason.len() > 500 {
        return Err(ApiError::validation(
            "workflow.releaseRelaySlot reason must be <= 500 characters",
        ));
    }
    crate::secret_scan::scan_text(&reason).map_err(|_| {
        ApiError::validation(
            "workflow.releaseRelaySlot reason refused: suspected secret content (fail-closed)",
        )
    })?;
    load_instance(&engine.conn, &instance_id)?;
    establish_instance_ownership(&engine.conn, &instance_id, &engine.owner_token)?;
    // The uncertain Relay node for this step key. A step key can
    // repeat across loop iterations / parallel branches, so an
    // ambiguous key is refused — the operator resolves by node
    // path via `workflow.reconcile` instead.
    let mut stmt = engine
        .conn
        .prepare(
            "SELECT id, node_path, logical_operation_id FROM workflow_exec_nodes WHERE instance_id = ?1 AND step_key = ?2 AND status = 'uncertain' AND action_type = 'relay.job.submit'",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![instance_id, step_key], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut nodes: Vec<(String, String, Option<String>)> = Vec::new();
    for r in rows {
        nodes.push(r.map_err(ApiError::from)?);
    }
    drop(stmt);
    if nodes.is_empty() {
        return Err(ApiError::validation(format!(
            "workflow.releaseRelaySlot refuses instance {instance_id} step '{step_key}': no uncertain relay.job.submit node for that step — a slot is held only while its job is uncertain (G2-OD-4)"
        )));
    }
    if nodes.len() > 1 {
        return Err(ApiError::validation(format!(
            "workflow.releaseRelaySlot refuses instance {instance_id} step '{step_key}': {} uncertain relay nodes share that step key (loop iterations / parallel branches) — release by node path via workflow.reconcile instead",
            nodes.len()
        )));
    }
    let (_node_id, node_path, logical_id) = nodes.into_iter().next().unwrap();
    let Some(logical_id) = logical_id else {
        return Err(ApiError::validation(format!(
            "workflow.releaseRelaySlot refuses node '{node_path}': it carries no logical_operation_id, so no Relay job holds a slot for it"
        )));
    };
    let job: Option<(String, String, String, String)> = engine
        .conn
        .query_row(
            "SELECT id, group_id, status, reconciliation_status FROM relay_jobs WHERE logical_operation_id = ?1",
            params![logical_id],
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
    let Some((job_id, group_id, job_status, _job_recon)) = job else {
        return Err(ApiError::validation(format!(
            "workflow.releaseRelaySlot refuses node '{node_path}': no Relay job exists for logical operation '{logical_id}' — no slot is held"
        )));
    };
    if !matches!(
        job_status.as_str(),
        "created" | "validated" | "dispatched" | "acknowledged" | "running" | "evaluated"
    ) {
        return Err(ApiError::validation(format!(
            "workflow.releaseRelaySlot refuses job {job_id}: its status is already '{job_status}' — the slot is already free (resolution releases it; a release is a no-op)"
        )));
    }
    // One tx: the job leaves the active set + the audit row
    // (OD-19). The node is untouched — it stays `uncertain`.
    crate::itsm::in_tx(engine, |engine| {
        let rows = engine
            .conn
            .execute(
                "UPDATE relay_jobs SET status = 'released', reconciliation_status = 'uncertain', updated_at = ?1 WHERE id = ?2 AND status IN ('created','validated','dispatched','acknowledged','running','evaluated')",
                params![now_str(), job_id],
            )
            .map_err(ApiError::from)?;
        if rows != 1 {
            return Err(ApiError::validation(format!(
                "Relay job {job_id} changed while this release was running — re-read the instance and try again"
            )));
        }
        audit_row(
            &engine.conn,
            &ctx.username,
            "workflow.relay_slot.release",
            &instance_id,
            "success",
            &format!("Relay slot released by operator: job {job_id} (group {group_id}, node '{node_path}') status -> 'released' — the external operation may still be running; the node stays 'uncertain' and still requires reconciliation ({reason})"),
        )?;
        Ok(())
    })?;
    Ok(json!({
        "instanceId": instance_id,
        "stepKey": step_key,
        "nodePath": node_path,
        "jobId": job_id,
        "groupId": group_id,
        "released": true,
        "nodeStillUncertain": true,
    }))
}

/// `workflow.abandon_compensation` — `workflow:manage` (Gate 1
/// I-12; W5 handoff). The operator escape hatch for a
/// compensation run that cannot proceed: phase `running` stalled
/// (the W5 progress guard stopped it — a node keeps failing
/// without exhausting, e.g. a pre-lock refusal), or `pending` /
/// `needs_intervention` the operator chooses not to resume.
/// Sets the phase to `abandoned` (terminal — it never runs again)
/// in a tx with audit. The compensation node rows are left as
/// they are (the durable record of what ran and what did not);
/// abandoning never claims the compensating steps ran, and never
/// reopens the instance. A terminal phase is refused — there is
/// nothing to abandon.
pub fn abandon_compensation(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "workflow.abandon_compensation",
        Some(PERM_WORKFLOW_MANAGE),
    )?;
    let instance_id = p_str(params, "instanceId")?.to_string();
    let reason = p_opt_str(params, "reason").unwrap_or("").to_string();
    if reason.len() > 500 {
        return Err(ApiError::validation(
            "workflow.abandon_compensation reason must be <= 500 characters",
        ));
    }
    crate::secret_scan::scan_text(&reason).map_err(|_| {
        ApiError::validation(
            "workflow.abandon_compensation reason refused: suspected secret content (fail-closed)",
        )
    })?;
    load_instance(&engine.conn, &instance_id)?;
    establish_instance_ownership(&engine.conn, &instance_id, &engine.owner_token)?;
    let instance = load_instance(&engine.conn, &instance_id)?;
    if instance.status != "failed" {
        return Err(ApiError::compensation_not_resumable(format!(
            "workflow.abandon_compensation refuses instance {instance_id}: status is '{}', not 'failed' — only a failed instance's compensation can be abandoned",
            instance.status
        )));
    }
    if !matches!(
        instance.compensation_phase.as_str(),
        "running" | "pending" | "needs_intervention"
    ) {
        return Err(ApiError::compensation_not_resumable(format!(
            "workflow.abandon_compensation refuses instance {instance_id}: compensation_phase is '{}' — only a running, pending, or needs_intervention compensation can be abandoned (terminal phases never re-run and need no abandoning)",
            instance.compensation_phase
        )));
    }
    let from_phase = instance.compensation_phase.clone();
    crate::itsm::in_tx(engine, |engine| {
        let rows = engine
            .conn
            .execute(
                "UPDATE workflow_instances SET compensation_phase = 'abandoned', updated_at = ?1 WHERE id = ?2 AND compensation_phase IN ('running','pending','needs_intervention')",
                params![now_str(), instance_id],
            )
            .map_err(ApiError::from)?;
        if rows != 1 {
            return Err(ApiError::validation(format!(
                "Instance {instance_id} compensation phase changed while this abandon was running — re-read the instance and try again"
            )));
        }
        audit_row(
            &engine.conn,
            &ctx.username,
            "workflow.compensation.abandon",
            &instance_id,
            "success",
            &format!(
                "compensation abandoned by operator: phase '{from_phase}' -> 'abandoned' — the compensation run will never resume; completed steps stay completed, unrun steps stay unrun (no rollback is claimed){reason}",
                reason = if reason.is_empty() {
                    String::new()
                } else {
                    format!(" ({reason})")
                }
            ),
        )?;
        Ok(())
    })?;
    Ok(instance_json(&load_instance(&engine.conn, &instance_id)?))
}

pub fn process_timers(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx =
        engine.require_session(params, "workflow.processTimers", Some(PERM_WORKFLOW_MANAGE))?;
    let limit = p_opt_i64(params, "limit").unwrap_or(100).clamp(1, 1000);
    let now = now_str();
    let mut stmt = engine
        .conn
        .prepare(
            "SELECT id, instance_id, fire_at, purpose FROM workflow_timers WHERE fired = 0 AND fire_at <= ?1 ORDER BY fire_at ASC LIMIT ?2",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![now, limit], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut due: Vec<(String, String, String, String)> = Vec::new();
    for r in rows {
        due.push(r.map_err(ApiError::from)?);
    }
    drop(stmt);
    let mut fired: Vec<String> = Vec::new();
    for (timer_id, instance_id, fire_at, purpose) in due {
        let inst = match load_instance(&engine.conn, &instance_id) {
            Ok(i) => i,
            Err(_) => continue,
        };
        if is_terminal_status(&inst.status) {
            let _ = engine.conn.execute(
                "UPDATE workflow_timers SET fired = 1 WHERE id = ?1",
                params![timer_id],
            );
            continue;
        }
        // W4 (OD-14): a timer fire writes this instance's nodes, so
        // establish this process's ownership first. An instance
        // owned by another live process is skipped this tick (its
        // timer fires on a later tick, after the lease lapses and
        // this process claims it) — never written across owners.
        if establish_instance_ownership(&engine.conn, &instance_id, &engine.owner_token).is_err() {
            continue;
        }
        // The waiting step this timer belongs to: purpose is
        // "timer:<stepKey>" or "window-open:<stepKey>" (flat path),
        // or "timer-node:<node_path>" / "window-open-node:<node_path>"
        // (interpreter path — the node path identifies the exact
        // loop iteration / parallel branch).
        let (purpose_kind, purpose_key) = purpose
            .split_once(':')
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .unwrap_or_default();
        let is_node_timer = purpose_kind == "timer-node" || purpose_kind == "window-open-node";
        // Verify loop D-V3/D-V11: a checks-poll timer does NOT
        // complete its step — it polls the recorded check run for
        // the final verdict. Still pending: re-arm the poll timer
        // and stay waiting. Final pass/fail: transition the step
        // (flat row or exec node) and advance/fail the instance.
        if purpose_kind == "checks-poll" || purpose_kind == "checks-poll-node" {
            let node_timer = purpose_kind == "checks-poll-node";
            // Resolve the waiting row + action type + poll cursor.
            let (action_type, waiting_detail, row_id, attempt) = if node_timer {
                match load_exec_node(&engine.conn, &instance_id, &purpose_key) {
                    Ok(Some(node)) if node.status == "waiting" => (
                        node.action_type.clone().unwrap_or_default(),
                        node.output_ref.clone().unwrap_or_default(),
                        node.id.clone(),
                        node.attempt,
                    ),
                    _ => {
                        let _ = engine.conn.execute(
                            "UPDATE workflow_timers SET fired = 1 WHERE id = ?1",
                            params![timer_id],
                        );
                        continue;
                    }
                }
            } else {
                let def = load_definition_version(
                    &engine.conn,
                    &inst.definition_id,
                    inst.definition_version,
                );
                let action_type = def
                    .ok()
                    .and_then(|d| parse_steps_json(&d.steps_json).ok())
                    .and_then(|(trees, _)| {
                        let mut leaves: Vec<StepDef> = Vec::new();
                        for n in &trees {
                            n.flatten_leaves(&mut leaves);
                        }
                        leaves
                            .iter()
                            .find(|l| l.key == purpose_key)
                            .map(|l| l.action_type.clone())
                    })
                    .unwrap_or_default();
                let row = steps_of_instance(&engine.conn, &instance_id)
                    .unwrap_or_default()
                    .into_iter()
                    .find(|r| r.step_key == purpose_key && r.status == "waiting");
                match row {
                    Some(row) => (
                        action_type,
                        row.output_ref.clone().unwrap_or_default(),
                        row.id.clone(),
                        row.attempt,
                    ),
                    None => {
                        let _ = engine.conn.execute(
                            "UPDATE workflow_timers SET fired = 1 WHERE id = ?1",
                            params![timer_id],
                        );
                        continue;
                    }
                }
            };
            let outcome = poll_checks_run(engine, &inst, &action_type, &waiting_detail);
            let step_key = if node_timer {
                purpose_key
                    .rsplit("steps.")
                    .next()
                    .unwrap_or("")
                    .to_string()
            } else {
                purpose_key.clone()
            };
            match outcome {
                StepOutcome::Waiting { detail, .. } => {
                    // Re-arm: this timer fired, the next poll is due
                    // after the step's poll interval. The step stays
                    // waiting; no verdict is guessed.
                    let next_timer = format!("wf-timer-{}", crypto::new_uuid());
                    let next_fire = checks_poll_fire_at(&detail);
                    let rearmed = crate::itsm::in_tx(engine, |engine| {
                        engine
                            .conn
                            .execute(
                                "UPDATE workflow_timers SET fired = 1 WHERE id = ?1",
                                params![timer_id],
                            )
                            .map_err(ApiError::from)?;
                        engine.conn.execute(
                            "INSERT INTO workflow_timers(id, instance_id, fire_at, purpose, fired) VALUES (?1, ?2, ?3, ?4, 0)",
                            params![next_timer, instance_id, next_fire, purpose],
                        ).map_err(ApiError::from)?;
                        emit_instance_event(
                            engine,
                            &inst,
                            "molecule.workflow.timer_fired",
                            json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "stepKey": step_key, "timerId": timer_id, "purpose": purpose}),
                        )?;
                        Ok(())
                    });
                    if rearmed.is_ok() {
                        fired.push(timer_id.clone());
                    }
                    continue;
                }
                StepOutcome::Completed { detail } => {
                    let detail = prepare_output_detail(&detail, &step_key).unwrap_or(detail);
                    let transitioned = crate::itsm::in_tx(engine, |engine| {
                        engine
                            .conn
                            .execute(
                                "UPDATE workflow_timers SET fired = 1 WHERE id = ?1",
                                params![timer_id],
                            )
                            .map_err(ApiError::from)?;
                        let rows = if node_timer {
                            engine.conn.execute(
                                "UPDATE workflow_exec_nodes SET status = 'completed', output_ref = ?1, locked_by = NULL, lease_expires_at = NULL, state_version = state_version + 1, updated_at = ?2 WHERE id = ?3 AND status = 'waiting'",
                                params![detail, now_str(), row_id],
                            ).map_err(ApiError::from)?
                        } else {
                            engine.conn.execute(
                                "UPDATE workflow_steps SET status = 'completed', output_ref = ?1, locked_by = NULL, lease_expires_at = NULL WHERE id = ?2 AND status = 'waiting'",
                                params![detail, row_id],
                            ).map_err(ApiError::from)?
                        };
                        if rows == 1 {
                            increment_executed_steps(&engine.conn, &instance_id)?;
                            emit_instance_event(
                                engine,
                                &inst,
                                "molecule.workflow.step_completed",
                                json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "stepKey": step_key, "actionType": action_type, "attempt": attempt}),
                            )?;
                            audit_row(
                                &engine.conn,
                                WORKFLOW_ACTOR_ID,
                                "workflow.step.completed",
                                &inst.id,
                                "success",
                                &format!(
                                    "step '{step_key}' ({action_type}) final verdict observed"
                                ),
                            )?;
                        }
                        emit_instance_event(
                            engine,
                            &inst,
                            "molecule.workflow.timer_fired",
                            json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "stepKey": step_key, "timerId": timer_id, "purpose": purpose}),
                        )?;
                        Ok(rows == 1)
                    });
                    if transitioned.unwrap_or(false) {
                        fired.push(timer_id.clone());
                        let _ = advance_instance(engine, &instance_id);
                    }
                    continue;
                }
                StepOutcome::Failed {
                    error_code,
                    message,
                    ..
                } => {
                    let _ = crate::itsm::in_tx(engine, |engine| {
                        engine
                            .conn
                            .execute(
                                "UPDATE workflow_timers SET fired = 1 WHERE id = ?1",
                                params![timer_id],
                            )
                            .map_err(ApiError::from)?;
                        if node_timer {
                            engine.conn.execute(
                                "UPDATE workflow_exec_nodes SET status = 'failed', error_code = ?1, locked_by = NULL, lease_expires_at = NULL, state_version = state_version + 1, updated_at = ?2 WHERE id = ?3 AND status = 'waiting'",
                                params![error_code, now_str(), row_id],
                            ).map_err(ApiError::from)?;
                        } else {
                            engine.conn.execute(
                                "UPDATE workflow_steps SET status = 'failed', error_code = ?1, locked_by = NULL, lease_expires_at = NULL WHERE id = ?2 AND status = 'waiting'",
                                params![error_code, row_id],
                            ).map_err(ApiError::from)?;
                        }
                        emit_instance_event(
                            engine,
                            &inst,
                            "molecule.workflow.step_failed",
                            json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "stepKey": step_key, "actionType": action_type, "attempt": attempt, "errorCode": error_code}),
                        )?;
                        audit_row(
                            &engine.conn,
                            WORKFLOW_ACTOR_ID,
                            "workflow.step.failed",
                            &inst.id,
                            "failed",
                            &format!(
                                "step '{step_key}' attempt {attempt}: {error_code}: {message}"
                            ),
                        )?;
                        Ok(())
                    });
                    fired.push(timer_id.clone());
                    fail_instance(engine, &inst, &error_code, &message);
                    continue;
                }
            }
        }
        let step_key = if is_node_timer {
            // The step key for the event is the leaf key (the last
            // `steps.<key>` segment of the node path).
            purpose_key
                .rsplit("steps.")
                .next()
                .unwrap_or("")
                .to_string()
        } else {
            purpose_key.clone()
        };
        let fired_now = crate::itsm::in_tx(engine, |engine| {
            engine
                .conn
                .execute(
                    "UPDATE workflow_timers SET fired = 1 WHERE id = ?1",
                    params![timer_id],
                )
                .map_err(ApiError::from)?;
            if is_node_timer {
                // Interpreter path: complete the waiting node row.
                // A cancelled branch's timer fires harmlessly (the
                // node is not waiting, so nothing changes). W4
                // (OD-14): the completion is conditional on the node
                // still being `waiting` — a concurrent transition
                // wins instead of being clobbered. (The lock-holder
                // fence does not apply here: a waiting node's lock
                // was already cleared when it went to waiting; the
                // guard is instance ownership, established above,
                // plus the still-waiting status.)
                if let Some(node) = load_exec_node(&engine.conn, &instance_id, &purpose_key)? {
                    if node.status == "waiting" {
                        engine
                            .conn
                            .execute(
                                "UPDATE workflow_exec_nodes SET status = 'completed', output_ref = ?1, locked_by = NULL, lease_expires_at = NULL, state_version = state_version + 1, updated_at = ?2 WHERE id = ?3 AND status = 'waiting'",
                                params![truncate_output_detail(&format!("timer fired at {fire_at}")), now_str(), node.id],
                            )
                            .map_err(ApiError::from)?;
                        // W10: the completed leaf counts toward
                        // the executed-step counter.
                        increment_executed_steps(&engine.conn, &instance_id)?;
                    }
                }
            } else if !step_key.is_empty() {
                let rows = engine
                    .conn
                    .execute(
                        "UPDATE workflow_steps SET status = 'completed', output_ref = ?1 WHERE instance_id = ?2 AND step_key = ?3 AND status = 'waiting'",
                        params![truncate_output_detail(&format!("timer fired at {fire_at}")), instance_id, step_key],
                    )
                    .map_err(ApiError::from)?;
                // W10: count the completion only when a waiting
                // step actually transitioned.
                if rows == 1 {
                    increment_executed_steps(&engine.conn, &instance_id)?;
                }
            }
            emit_instance_event(
                engine,
                &inst,
                "molecule.workflow.timer_fired",
                json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "stepKey": step_key, "timerId": timer_id, "purpose": purpose}),
            )?;
            Ok(())
        });
        if fired_now.is_ok() {
            fired.push(timer_id.clone());
            let _ = advance_instance(engine, &instance_id);
        }
    }
    let _ = engine.audit(
        &ctx.username,
        "workflow.processTimers",
        "workflow.timers",
        "success",
        &format!("fired {} timer(s)", fired.len()),
    );
    Ok(json!({"fired": fired, "firedCount": fired.len()}))
}

// ---------------------------------------------------------------------------
// JSON-RPC methods
// ---------------------------------------------------------------------------

/// Audit a definition-save NEVER-list refusal with the rule named
/// (D-V3: refusals are audited at save AND dispatch). Other
/// validation errors are not audited here — only the NEVER list,
/// whose refusal is a security boundary, not a shape error.
fn audit_never_save_refusal(engine: &Engine, actor: &str, definition_id: &str, err: &ApiError) {
    if err.message.contains("workflow.never-list") {
        let _ = engine.audit(
            actor,
            "workflow.never-list.denied",
            definition_id,
            "denied",
            &format!(
                "workflow.never-list: definition save refused for '{definition_id}': {}",
                err.message
            ),
        );
    }
}

/// `workflow.definition.create` — Admin. Inserts version 1 + audit
/// + `definition_created` event in one transaction.
pub fn create_definition(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "workflow.definition.create",
        Some(PERM_WORKFLOW_MANAGE),
    )?;
    let id = p_opt_str(params, "id")
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("wf-def-{}", crypto::new_uuid()));
    if id.trim().is_empty() || id.len() > 128 {
        return Err(ApiError::validation(
            "Workflow definition id must be 1-128 characters",
        ));
    }
    let name = p_str(params, "name")?.to_string();
    if name.trim().is_empty() || name.len() > 256 {
        return Err(ApiError::validation(
            "Workflow definition name must be 1-256 characters",
        ));
    }
    let trigger = params.get("trigger").cloned().unwrap_or(json!({}));
    validate_trigger_for_conn(&engine.conn, &trigger)?;
    // keyRenames is an update-only concept (a new definition has no
    // existing keys to rename).
    if let Some(r) = params.get("keyRenames").and_then(|v| v.as_object()) {
        if !r.is_empty() {
            return Err(ApiError::validation(
                "Workflow keyRenames applies to workflow.definition.update only (a new definition has no existing keys to rename)",
            ));
        }
    }
    let steps_json = params.get("steps").cloned().unwrap_or(json!({"steps": []}));
    let (steps_stored, schema_version) = build_stored_definition(&engine.conn, params, &steps_json)
        .inspect_err(|e| audit_never_save_refusal(engine, &ctx.username, &id, e))?;
    let enabled = params
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let now = now_str();
    let id_c = id.clone();
    let exists: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM workflow_definitions WHERE id = ?1",
            params![id_c],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if exists > 0 {
        return Err(ApiError::validation(format!(
            "Workflow definition already exists: {id_c} (use workflow.definition.update for a new version)"
        )));
    }
    crate::itsm::in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                &format!("INSERT INTO workflow_definitions({DEFINITION_COLS}) VALUES (?1, 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"),
                params![id_c, name, if enabled { 1 } else { 0 }, trigger.to_string(), steps_stored, ctx.username, now, schema_version],
            )
            .map_err(ApiError::from)?;
        emit_workflow_event_for(
            &engine.conn,
            &id_c,
            "molecule.workflow.definition_created",
            &ctx,
            json!({"definitionId": id_c, "definitionVersion": 1, "triggerEventType": trigger.get("eventType").and_then(|v| v.as_str()).unwrap_or("")}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "workflow.definition.create",
        &id,
        "success",
        "",
    );
    Ok(definition_json(&load_definition_latest(&engine.conn, &id)?))
}

/// `workflow.definition.update` — Admin. An update ALWAYS mints a
/// new version; existing version rows are never mutated, so
/// instances pin the version they started with. Definitions are
/// immutable once instances exist in the sense that no API mutates
/// a version that has instances.
pub fn update_definition(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "workflow.definition.update",
        Some(PERM_WORKFLOW_MANAGE),
    )?;
    let id = p_str(params, "id")?.to_string();
    // #41 P0: expectedVersion is MANDATORY — the caller must name
    // the current (latest) version its edit is based on. There is
    // no legacy latest-version fallback: minting on top of a
    // version the operator never saw silently supersedes it.
    let expected = params
        .get("expectedVersion")
        .and_then(|v| v.as_i64())
        .filter(|v| *v > 0)
        .ok_or_else(|| {
            ApiError::validation(
                "Missing or invalid parameter: expectedVersion (required — the current definition version you reviewed)",
            )
        })?;
    // The comparison, the defaults taken from the current version,
    // and the mint all live in ONE transaction: checking before
    // the transaction lets a newer version land between check and
    // write, and the new version would be based on stale defaults.
    let updated = crate::itsm::in_tx(engine, |engine| {
        let current = load_definition_latest(&engine.conn, &id)?;
        if expected != current.version {
            return Err(ApiError::conflict(format!(
                "Workflow definition '{id}' is now at version {} (you reviewed version {expected}); refresh and review the current version before saving a new version",
                current.version
            )));
        }
        let name = p_opt_str(params, "name")
            .unwrap_or(&current.name)
            .to_string();
        let trigger: Value = params
            .get("trigger")
            .cloned()
            .unwrap_or_else(|| serde_json::from_str(&current.trigger_json).unwrap_or(json!({})));
        validate_trigger_for_conn(&engine.conn, &trigger)?;
        let mut steps_json: Value = params.get("steps").cloned().unwrap_or_else(|| {
            serde_json::from_str(&current.steps_json).unwrap_or(json!({"steps": []}))
        });
        // keyRenames (optional): rename step keys and rewrite every
        // `{{steps.<old>.output}}` reference before validation.
        if let Some(renames) = params.get("keyRenames").and_then(|v| v.as_object()) {
            steps_json = apply_key_renames(&steps_json, renames)?;
        }
        let (steps_stored, schema_version) =
            build_stored_definition(&engine.conn, params, &steps_json)?;
        let enabled = params
            .get("enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(current.enabled);
        let new_version = current.version + 1;
        let now = now_str();
        engine
            .conn
            .execute(
                &format!("INSERT INTO workflow_definitions({DEFINITION_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"),
                params![id, new_version, name, if enabled { 1 } else { 0 }, trigger.to_string(), steps_stored, ctx.username, now, schema_version],
            )
            .map_err(ApiError::from)?;
        emit_workflow_event_for(
            &engine.conn,
            &id,
            "molecule.workflow.definition_updated",
            &ctx,
            json!({"definitionId": id, "definitionVersion": new_version, "triggerEventType": trigger.get("eventType").and_then(|v| v.as_str()).unwrap_or("")}),
        )?;
        load_definition_version(&engine.conn, &id, new_version)
    })
    .inspect_err(|e| audit_never_save_refusal(engine, &ctx.username, &id, e))?;
    let _ = engine.audit(
        &ctx.username,
        "workflow.definition.update",
        &id,
        "success",
        &format!("new version {}", updated.version),
    );
    Ok(definition_json(&updated))
}

pub fn list_definitions(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx =
        engine.require_session(params, "workflow.definition.list", Some(PERM_WORKFLOW_READ))?;
    let mut stmt = engine
        .conn
        .prepare(&format!(
            "SELECT {DEFINITION_COLS} FROM workflow_definitions WHERE version = (SELECT MAX(version) FROM workflow_definitions d2 WHERE d2.id = workflow_definitions.id) ORDER BY id ASC"
        ))
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], definition_from_row)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        let d = r.map_err(ApiError::from)?;
        if let Some(enabled) = params.get("enabled").and_then(|v| v.as_bool()) {
            if d.enabled != enabled {
                continue;
            }
        }
        out.push(definition_json(&d));
    }
    Ok(Value::Array(out))
}

pub fn get_definition(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx =
        engine.require_session(params, "workflow.definition.get", Some(PERM_WORKFLOW_READ))?;
    let id = p_str(params, "id")?.to_string();
    // #41 P0: a present-but-invalid version is refused, never
    // silently treated as "latest" — loading the wrong version
    // into a draft is how history gets overwritten by accident.
    // Only an absent version means latest.
    let def = match params.get("version") {
        None => load_definition_latest(&engine.conn, &id)?,
        Some(v) => {
            let version = v.as_i64().filter(|n| *n > 0).ok_or_else(|| {
                ApiError::validation(
                    "Invalid parameter: version (must be a positive integer; omit it for the latest version)",
                )
            })?;
            load_definition_version(&engine.conn, &id, version)?
        }
    };
    let mut stmt = engine
        .conn
        .prepare(
            "SELECT version, enabled, created_by, created_at, schema_version FROM workflow_definitions WHERE id = ?1 ORDER BY version ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![id], |r| {
            Ok(json!({
                "version": r.get::<_, i64>(0)?,
                "enabled": r.get::<_, i64>(1)? != 0,
                "createdBy": r.get::<_, String>(2)?,
                "createdAt": r.get::<_, String>(3)?,
                "schemaVersion": r.get::<_, i64>(4)?,
            }))
        })
        .map_err(ApiError::from)?;
    let mut versions = Vec::new();
    for r in rows {
        versions.push(r.map_err(ApiError::from)?);
    }
    let mut out = definition_json(&def);
    if let Some(obj) = out.as_object_mut() {
        obj.insert("versions".to_string(), Value::Array(versions));
    }
    Ok(out)
}

fn set_definition_enabled(
    engine: &Engine,
    params: &Value,
    method: &str,
    enabled: bool,
) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, method, Some(PERM_WORKFLOW_MANAGE))?;
    let id = p_str(params, "id")?.to_string();
    // #40 P0: expectedVersion is MANDATORY — the caller must name
    // the version it reviewed; there is no legacy latest-version
    // fallback. The comparison lives inside the same transaction
    // as the UPDATE — checking before the transaction lets a newer
    // version land between check and write, enabling a version
    // never reviewed.
    let expected = p_opt_i64(params, "expectedVersion").ok_or_else(|| {
        ApiError::validation(
            "Missing or invalid parameter: expectedVersion (required — the definition version you reviewed)",
        )
    })?;
    let event_type = if enabled {
        "molecule.workflow.enabled"
    } else {
        "molecule.workflow.disabled"
    };
    let updated = crate::itsm::in_tx(engine, |engine| {
        let current = load_definition_latest(&engine.conn, &id)?;
        if expected != current.version {
            return Err(ApiError::conflict(format!(
                "Workflow definition '{id}' is now at version {} (you reviewed version {expected}); refresh and review the current version before changing its state",
                current.version
            )));
        }
        // Pin to the reviewed version AND require it still be the
        // latest, atomically in the UPDATE itself.
        let changed = engine
            .conn
            .execute(
                "UPDATE workflow_definitions SET enabled = ?1 WHERE id = ?2 AND version = ?3 AND version = (SELECT MAX(version) FROM workflow_definitions WHERE id = ?2)",
                params![if enabled { 1 } else { 0 }, id, current.version],
            )
            .map_err(ApiError::from)?;
        if changed != 1 {
            return Err(ApiError::conflict(format!(
                "Workflow definition '{id}' changed underneath this request; refresh and retry"
            )));
        }
        emit_workflow_event_for(
            &engine.conn,
            &id,
            event_type,
            &ctx,
            json!({"definitionId": id, "definitionVersion": current.version}),
        )?;
        load_definition_version(&engine.conn, &id, current.version)
    })?;
    let _ = engine.audit(&ctx.username, method, &id, "success", "");
    Ok(definition_json(&updated))
}

pub fn enable_definition(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    set_definition_enabled(engine, params, "workflow.definition.enable", true)
}

pub fn disable_definition(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    set_definition_enabled(engine, params, "workflow.definition.disable", false)
}

/// `workflow.start` — Admin. Idempotent by (definition_id,
/// trigger_event_id); a manual start without a trigger event mints
/// `manual-<uuid>` as the trigger id. A delegation may be supplied
/// (`{executor, changeId, expiresAt}`); it is validated at start
/// time AND re-validated at every delegated dispatch.
pub fn start_instance(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "workflow.start", Some(PERM_WORKFLOW_MANAGE))?;
    // Self-update #35 (Q2): while the engine is in maintenance
    // mode (an update is being handed over) no NEW workflow
    // execution may start — the update must drain cleanly, never
    // terminate a workflow mid-operation. Resume / advance of
    // already-running instances is unaffected (they drain
    // naturally); only new starts are refused.
    if engine.is_maintenance_mode() {
        return Err(crate::error::ApiError::maintenance_mode(
            "The engine is in maintenance mode (a self-update is in progress) — new workflow executions are refused until the update is promoted, rolled back, or cancelled",
        ));
    }
    let definition_id = p_str(params, "definitionId")?.to_string();
    let def = load_definition_latest(&engine.conn, &definition_id)?;
    if !def.enabled {
        return Err(ApiError::validation(format!(
            "Workflow definition '{definition_id}' is disabled (enable it first; a disabled definition never starts)"
        )));
    }
    // D-14: the `workflow_instances.trigger_event_id` column (TEXT
    // NOT NULL from v16) is supplied here — a caller-supplied id, or
    // a minted `manual-<uuid>` idempotency key. The immutable
    // `workflow_instance_inputs.trigger_event_id` (nullable, v25)
    // records ONLY a real trigger event id: a caller-supplied one,
    // or NULL for a minted manual start. No synthetic id is ever
    // invented for the inputs row.
    let trigger_event_id_supplied = p_opt_str(params, "triggerEventId").is_some();
    // Manual-start idempotency token (Runs P0): a caller retrying
    // the same start intent reuses one token, so the
    // (definition_id, trigger_event_id) uniqueness returns the
    // existing instance instead of creating a second run. It is
    // NOT a real trigger event: the inputs row still records NULL
    // unless triggerEventId itself was supplied.
    let idempotency_key = p_opt_str(params, "idempotencyKey");
    if let Some(key) = idempotency_key {
        if key.is_empty() || key.len() > 200 || key.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(ApiError::validation(
                "workflow.start 'idempotencyKey' must be 1-200 chars with no whitespace or control characters",
            ));
        }
        if let Some(trigger) = p_opt_str(params, "triggerEventId") {
            if trigger != key {
                return Err(ApiError::validation(
                    "workflow.start 'triggerEventId' and 'idempotencyKey' disagree — supply one identity for the start, not two",
                ));
            }
        }
    }
    let trigger_event_id = p_opt_str(params, "triggerEventId")
        .or(idempotency_key)
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("manual-{}", crypto::new_uuid()));
    let input = params.get("input").cloned().unwrap_or(json!({}));
    if !input.is_object() {
        return Err(ApiError::validation(
            "workflow.start 'input' must be a JSON object",
        ));
    }
    // W12 Gate 4: start input is persisted (state_json/inputs
    // row), so it is secret-scanned before any persistence —
    // a secret-shaped value is refused, never stored or echoed.
    crate::secret_scan::scan_json(&input, "input")?;
    crate::secret_scan::refuse_secret_refs(&input, "input")?;
    // Chain depth for a manual start is 0; an internal caller that
    // passes chainDepth (ECA/consumer) has it checked in guard_chain.
    if let Some(depth) = p_opt_i64(params, "chainDepth") {
        if depth as usize > events::MAX_CHAIN_DEPTH {
            return Err(ApiError::validation(format!(
                "max-chain-depth: chain depth {depth} exceeds {}",
                events::MAX_CHAIN_DEPTH
            )));
        }
    }
    // Duplicate: return the existing instance (duplicate event was
    // already emitted by the first start; emit the skip again so
    // the redelivery is visible in the stream).
    let existing: Option<String> = engine
        .conn
        .query_row(
            "SELECT id FROM workflow_instances WHERE definition_id = ?1 AND trigger_event_id = ?2",
            params![definition_id, trigger_event_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    if let Some(id) = existing {
        let inst = load_instance(&engine.conn, &id)?;
        let _ = crate::itsm::in_tx(engine, |engine| {
            emit_instance_event(
                engine,
                &inst,
                "molecule.workflow.trigger_skipped_duplicate",
                json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "triggerEventId": trigger_event_id, "triggerEventType": "manual"}),
            )?;
            Ok(())
        });
        let mut out = instance_json(&inst);
        if let Some(obj) = out.as_object_mut() {
            obj.insert("duplicate".to_string(), json!(true));
        }
        return Ok(out);
    }
    // Delegation supplied at launch: validate the executor now
    // (fail fast) — the dispatch-time check still re-validates.
    let mut authorized_by: Option<String> = None;
    let mut delegation_json = Value::Null;
    if let Some(d) = params.get("delegation") {
        if !d.is_null() {
            let executor = d
                .get("executor")
                .and_then(|v| v.as_str())
                .ok_or_else(|| ApiError::validation("delegation needs an 'executor' username"))?
                .to_string();
            let change_id = d
                .get("changeId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| ApiError::validation("delegation needs a 'changeId'"))?
                .to_string();
            let expires_at = d
                .get("expiresAt")
                .and_then(|v| v.as_str())
                .ok_or_else(|| ApiError::validation("delegation needs an 'expiresAt' (RFC 3339)"))?
                .to_string();
            let exp = parse_rfc3339(&expires_at)
                .ok_or_else(|| ApiError::validation("delegation expiresAt must be RFC 3339"))?;
            if chrono::Utc::now() > exp {
                return Err(ApiError::validation(
                    "delegation expiresAt is already in the past",
                ));
            }
            let user = engine
                .get_user(&executor)
                .map_err(ApiError::from)?
                .ok_or_else(|| {
                    ApiError::validation(format!("delegation executor '{executor}' does not exist"))
                })?;
            if user.status != "active" {
                return Err(ApiError::validation(format!(
                    "delegation executor '{executor}' is not active (status '{}')",
                    user.status
                )));
            }
            let perms = engine
                .permissions_for_roles(&user.roles)
                .map_err(ApiError::from)?;
            if !perms.iter().any(|p| p == crate::itsm::PERM_CHANGE_EXECUTE)
                || !perms.iter().any(|p| p == "aaa.apply:request")
            {
                return Err(ApiError::denied(format!(
                    "delegation executor '{executor}' must hold itsm.change:execute + aaa.apply:request"
                )));
            }
            authorized_by = Some(executor.clone());
            delegation_json =
                json!({"executor": executor, "changeId": change_id, "expiresAt": expires_at});
        }
    }
    let correlation = p_opt_str(params, "correlationId").map(|s| s.to_string());
    let aggregate_type = p_opt_str(params, "aggregateType").map(|s| s.to_string());
    let aggregate_id = p_opt_str(params, "aggregateId").map(|s| s.to_string());
    let instance_id = format!("wf-inst-{}", crypto::new_uuid());
    let now = now_str();
    let state = json!({
        "input": input,
        "triggerEvent": Value::Null,
        "stepResults": {},
        "delegation": delegation_json,
        "uncertainSteps": [],
        "chainDepth": 0,
    });
    let trigger_event_id_c = trigger_event_id.clone();
    let inputs_trigger_event_id: Option<&str> = if trigger_event_id_supplied {
        Some(trigger_event_id.as_str())
    } else {
        None
    };
    let catalogue_version = current_catalogue_version(&engine.conn).unwrap_or(0);
    crate::itsm::in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO workflow_instances(id, definition_id, definition_version, status, trigger_event_id, correlation_id, aggregate_type, aggregate_id, state_json, current_step, started_by, authorized_by, created_at, updated_at, completed_at, owner_token, instance_lease_expires_at) VALUES (?1, ?2, ?3, 'running', ?4, ?5, ?6, ?7, ?8, NULL, ?9, ?10, ?11, ?11, NULL, ?12, ?13)",
                params![instance_id, definition_id, def.version, trigger_event_id_c, correlation, aggregate_type, aggregate_id, state.to_string(), ctx.username, authorized_by, now, engine.owner_token, instance_lease_until()],
            )
            .map_err(ApiError::from)?;
        // D-14: immutable start inputs (one row per instance).
        write_instance_inputs(
            &engine.conn,
            &instance_id,
            &input,
            inputs_trigger_event_id,
            None,
            &definition_id,
            def.version,
            catalogue_version,
            &ctx.username,
            authorized_by.as_deref(),
            if delegation_json.is_null() {
                None
            } else {
                Some(&delegation_json)
            },
            0,
        )?;
        let inst = WorkflowInstance {
            id: instance_id.clone(),
            definition_id: definition_id.clone(),
            definition_version: def.version,
            status: "running".to_string(),
            trigger_event_id: trigger_event_id_c.clone(),
            correlation_id: correlation.clone(),
            aggregate_type,
            aggregate_id,
            state_json: state.to_string(),
            current_step: None,
            started_by: ctx.username.clone(),
            authorized_by: authorized_by.clone(),
            created_at: now.clone(),
            updated_at: now.clone(),
            completed_at: None,
            interpreter_version: None,
            owner_token: Some(engine.owner_token.clone()),
            owner_generation: 0,
            instance_lease_expires_at: Some(instance_lease_until()),
            compensation_phase: "not_started".to_string(),
            compensation_position: 0,
        };
        emit_instance_event(
            engine,
            &inst,
            "molecule.workflow.trigger_matched",
            json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "triggerEventId": trigger_event_id_c, "triggerEventType": "manual"}),
        )?;
        emit_instance_event(
            engine,
            &inst,
            "molecule.workflow.started",
            json!({"instanceId": inst.id, "definitionId": inst.definition_id, "definitionVersion": inst.definition_version, "triggerEventId": trigger_event_id_c, "triggerEventType": "manual", "status": "running"}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "workflow.instance.started",
        &instance_id,
        "success",
        &format!("definition {} v{}", definition_id, def.version),
    );
    let out = advance_instance(engine, &instance_id)?;
    Ok(out)
}

/// Find a leaf step's param value in a definition tree, by step
/// key (searches nested control children too). Returns the param as
/// a string when present.
fn find_leaf_param(nodes: &[TreeNode], key: &str, param: &str) -> Option<String> {
    for node in nodes {
        if node.key == key && !node.is_control() {
            return node
                .params
                .get(param)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
        }
        let children: Vec<&TreeNode> = node
            .then_nodes
            .iter()
            .chain(node.else_nodes.iter())
            .chain(node.loop_body.iter())
            .collect();
        for child in children {
            if let Some(v) = find_leaf_param(std::slice::from_ref(child), key, param) {
                return Some(v);
            }
        }
        for (_, bnodes) in &node.branches {
            if let Some(v) = find_leaf_param(bnodes, key, param) {
                return Some(v);
            }
        }
    }
    None
}

/// `workflow.signal` — Admin/Operator. Delivers a signal to a
/// waiting instance: the waiting `wait.signal` step with a matching
/// name completes and the instance advances. The signal row is
/// recorded (consumed=1) and `signal_received` is emitted in the
/// same transaction as the step completion.
pub fn signal_instance(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "workflow.signal", Some(PERM_WORKFLOW_SIGNAL))?;
    let instance_id = p_str(params, "instanceId")?.to_string();
    let name = p_str(params, "name")?.to_string();
    if name.trim().is_empty() {
        return Err(ApiError::validation(
            "workflow.signal needs a non-empty 'name'",
        ));
    }
    let payload = params.get("payload").cloned().unwrap_or(json!({}));
    if !payload.is_object() {
        return Err(ApiError::validation(
            "workflow.signal 'payload' must be a JSON object",
        ));
    }
    let instance = load_instance(&engine.conn, &instance_id)?;
    if is_terminal_status(&instance.status) {
        return Err(ApiError::validation(format!(
            "Workflow instance {instance_id} is '{}' (terminal); signals are refused",
            instance.status
        )));
    }
    if instance.status != "waiting" {
        return Err(ApiError::validation(format!(
            "Workflow instance {instance_id} is '{}', not waiting; no signal is expected",
            instance.status
        )));
    }
    // Find the waiting wait.signal step with this name — the flat
    // path (a `workflow_steps` row) or the interpreter path (a
    // `workflow_exec_nodes` row, keyed by node_path so a loop
    // iteration's wait resolves to the right iteration).
    let def = load_definition_version(
        &engine.conn,
        &instance.definition_id,
        instance.definition_version,
    )?;
    let (trees, _) = parse_steps_json(&def.steps_json)?;
    let mut flat_leaves: Vec<StepDef> = Vec::new();
    for n in &trees {
        n.flatten_leaves(&mut flat_leaves);
    }
    let rows = steps_of_instance(&engine.conn, &instance_id)?;
    let mut matched: Option<String> = None;
    for step in &flat_leaves {
        if step.action_type != "wait.signal" {
            continue;
        }
        let want = step
            .params
            .get("signalName")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if want != name {
            continue;
        }
        if rows
            .iter()
            .any(|r| r.step_key == step.key && r.status == "waiting")
        {
            matched = Some(step.key.clone());
            break;
        }
    }
    // Interpreter path: a waiting wait.signal node whose definition
    // signalName matches.
    let mut matched_node: Option<(String, String)> = None;
    if matched.is_none() {
        for node in load_exec_nodes_for_instance(&engine.conn, &instance_id)? {
            if node.status != "waiting" {
                continue;
            }
            if node.action_type.as_deref() != Some("wait.signal") {
                continue;
            }
            let Some(key) = &node.step_key else {
                continue;
            };
            let Some(want) = find_leaf_param(&trees, key, "signalName") else {
                continue;
            };
            if want == name {
                matched_node = Some((node.node_path.clone(), key.clone()));
                break;
            }
        }
    }
    if matched.is_none() && matched_node.is_none() {
        return Err(ApiError::validation(format!(
            "Workflow instance {instance_id} has no waiting wait.signal step named '{name}'"
        )));
    }
    let step_key = matched.clone().unwrap_or_else(|| {
        matched_node
            .as_ref()
            .map(|(_, k)| k.clone())
            .unwrap_or_default()
    });
    let now = now_str();
    let inst_c = instance.clone();
    crate::itsm::in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO workflow_signals(instance_id, name, payload_json, consumed, created_at) VALUES (?1, ?2, ?3, 1, ?4)",
                params![instance_id, name, payload.to_string(), now],
            )
            .map_err(ApiError::from)?;
        // W10 (OD-13): output detail cap at the output_ref write;
        // the completed leaf counts toward the executed-step
        // counter (exactly once — flat and node matches are
        // mutually exclusive).
        let signal_detail = truncate_output_detail(&format!("signal '{name}' received"));
        let mut completed_leaf = false;
        if let Some(step_key) = &matched {
            let rows = engine
                .conn
                .execute(
                    "UPDATE workflow_steps SET status = 'completed', output_ref = ?1 WHERE instance_id = ?2 AND step_key = ?3 AND status = 'waiting'",
                    params![signal_detail, instance_id, step_key],
                )
                .map_err(ApiError::from)?;
            completed_leaf = rows == 1;
        }
        if let Some((node_path, _)) = &matched_node {
            let mut node =
                load_exec_node(&engine.conn, &instance_id, node_path)?.ok_or_else(|| {
                    ApiError::unknown(format!("waiting signal node {node_path} vanished"))
                })?;
            node.status = "completed".to_string();
            node.output_ref = Some(signal_detail);
            save_exec_node(&engine.conn, &node)?;
            completed_leaf = true;
        }
        if completed_leaf {
            increment_executed_steps(&engine.conn, &instance_id)?;
        }
        emit_instance_event(
            engine,
            &inst_c,
            "molecule.workflow.signal_received",
            json!({"instanceId": inst_c.id, "definitionId": inst_c.definition_id, "definitionVersion": inst_c.definition_version, "stepKey": step_key, "signalName": name}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "workflow.signal.received",
        &instance_id,
        "success",
        &format!("signal '{name}' for step '{step_key}'"),
    );
    advance_instance(engine, &instance_id)
}

/// `workflow.cancel` — Admin. Terminal; in-flight steps stop
/// (their leases are released by the status change — a running step
/// in another sweep cannot complete a cancelled instance because
/// advance refuses terminal instances).
pub fn cancel_instance(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "workflow.cancel", Some(PERM_WORKFLOW_MANAGE))?;
    let instance_id = p_str(params, "instanceId")?.to_string();
    let reason = p_str(params, "reason")?.to_string();
    if reason.trim().is_empty() || reason.len() > 500 {
        return Err(ApiError::validation(
            "workflow.cancel needs a reason (1-500 characters)",
        ));
    }
    let instance = load_instance(&engine.conn, &instance_id)?;
    if is_terminal_status(&instance.status) {
        return Err(ApiError::validation(format!(
            "Workflow instance {instance_id} is already '{}' (terminal)",
            instance.status
        )));
    }
    crate::itsm::in_tx(engine, |engine| {
        set_instance_status(
            engine,
            &instance,
            "cancelled",
            instance.current_step.as_deref(),
            true,
        )?;
        // P-D (NB-3) K7: crash point mid-cancellation, inside the
        // cancel tx after the instance-row UPDATE (Gate 1 D18).
        crash_point("mid-cancel");
        emit_instance_event(
            engine,
            &instance,
            "molecule.workflow.cancelled",
            json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "status": "cancelled"}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "workflow.instance.cancelled",
        &instance_id,
        "success",
        &reason,
    );
    Ok(instance_json(&load_instance(&engine.conn, &instance_id)?))
}

/// `workflow.describe` — read. Instance + definition summary +
/// steps + timers + unconsumed signals.
pub fn describe_instance(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "workflow.describe", Some(PERM_WORKFLOW_READ))?;
    let instance_id = p_str(params, "instanceId")?.to_string();
    let instance = load_instance(&engine.conn, &instance_id)?;
    let def = load_definition_version(
        &engine.conn,
        &instance.definition_id,
        instance.definition_version,
    )?;
    let steps = steps_of_instance(&engine.conn, &instance_id)?;
    let mut stmt = engine
        .conn
        .prepare(
            "SELECT id, fire_at, purpose, fired FROM workflow_timers WHERE instance_id = ?1 ORDER BY fire_at ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![instance_id], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "fireAt": r.get::<_, String>(1)?,
                "purpose": r.get::<_, String>(2)?,
                "fired": r.get::<_, i64>(3)? != 0,
            }))
        })
        .map_err(ApiError::from)?;
    let mut timers = Vec::new();
    for r in rows {
        timers.push(r.map_err(ApiError::from)?);
    }
    drop(stmt);
    let mut stmt = engine
        .conn
        .prepare(
            "SELECT id, name, payload_json, consumed, created_at FROM workflow_signals WHERE instance_id = ?1 ORDER BY id ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![instance_id], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "name": r.get::<_, String>(1)?,
                "payload": serde_json::from_str::<Value>(&r.get::<_, String>(2)?).unwrap_or(json!({})),
                "consumed": r.get::<_, i64>(3)? != 0,
                "createdAt": r.get::<_, String>(4)?,
            }))
        })
        .map_err(ApiError::from)?;
    let mut signals = Vec::new();
    for r in rows {
        signals.push(r.map_err(ApiError::from)?);
    }
    let mut out = instance_json(&instance);
    if let Some(obj) = out.as_object_mut() {
        obj.insert("definition".to_string(), definition_json(&def));
        obj.insert(
            "steps".to_string(),
            Value::Array(steps.iter().map(step_json).collect()),
        );
        obj.insert("timers".to_string(), Value::Array(timers));
        obj.insert("signals".to_string(), Value::Array(signals));
        // Automation Studio Phase 2 (W2): the interpreter's durable
        // state — exec nodes, branch decisions, variables, and the
        // immutable start inputs (D-14). The renderer reads these
        // for display; `workflow_steps` stays the flat history.
        let exec_nodes = load_exec_nodes_for_instance(&engine.conn, &instance_id)?;
        // W7 (Gate 2 §3.4 / contract matrix §5 R-7): each node's
        // append-only verdict history + its latest verdict, its
        // next scheduled reconciliation query, and the derived
        // `reconciliationRequired` flag (uncertain for longer than
        // the 1 h backoff cap — a derived flag, never stored).
        let mut verdict_rows = engine
            .conn
            .prepare(
                "SELECT node_id, verdict, source, evidence_source, decided_by, evidence_ref, note, decided_at FROM workflow_reconciliation_verdicts WHERE instance_id = ?1 ORDER BY decided_at ASC",
            )
            .map_err(ApiError::from)?;
        let verdicts_iter = verdict_rows
            .query_map(params![instance_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    json!({
                        "verdict": r.get::<_, String>(1)?,
                        "source": r.get::<_, String>(2)?,
                        "evidenceSource": r.get::<_, String>(3)?,
                        "decidedBy": r.get::<_, String>(4)?,
                        "evidenceRef": r.get::<_, Option<String>>(5)?,
                        "note": r.get::<_, Option<String>>(6)?,
                        "decidedAt": r.get::<_, String>(7)?,
                    }),
                ))
            })
            .map_err(ApiError::from)?;
        let mut verdicts_by_node: std::collections::HashMap<String, Vec<Value>> =
            std::collections::HashMap::new();
        for r in verdicts_iter {
            let (node_id, verdict) = r.map_err(ApiError::from)?;
            verdicts_by_node.entry(node_id).or_default().push(verdict);
        }
        drop(verdict_rows);
        obj.insert(
            "execNodes".to_string(),
            Value::Array(
                exec_nodes
                    .iter()
                    .map(|n| {
                        json!({
                            "id": n.id,
                            "nodePath": n.node_path,
                            "parentPath": n.parent_path,
                            "kind": n.kind,
                            "actionType": n.action_type,
                            "stepKey": n.step_key,
                            "status": n.status,
                            "attempt": n.attempt,
                            "maxAttempts": n.max_attempts,
                            "idempotencyKey": n.idempotency_key,
                            "logicalOperationId": n.logical_operation_id,
                            "inputRef": n.input_ref,
                            "outputRef": n.output_ref,
                            "errorCode": n.error_code,
                            "nextChildIndex": n.next_child_index,
                            "iterationIndex": n.iteration_index,
                            "completedIterations": n.completed_iterations,
                            "currentItemKey": n.current_item_key,
                            "itemCount": n.item_count,
                            "emptyInput": n.empty_input != 0,
                            "selectedBranch": n.selected_branch,
                            "decisionId": n.decision_id,
                            "waitingChildPath": n.waiting_child_path,
                            "stateVersion": n.state_version,
                            "reconciliationVerdict": n.reconciliation_verdict,
                            "nextReconcileAt": n.next_reconcile_at,
                            "reconciliationRequired": node_is_reconciliation_required(n),
                            "verdicts": verdicts_by_node.get(&n.id).cloned().unwrap_or_default(),
                        })
                    })
                    .collect(),
            ),
        );
        let variables = load_variables(&engine.conn, &instance_id)?;
        obj.insert("variables".to_string(), json!(variables));
        let inputs_row = engine
            .conn
            .query_row(
                "SELECT input_json, trigger_event_id, trigger_envelope_hash, definition_id, definition_version, started_by, authorized_by FROM workflow_instance_inputs WHERE instance_id = ?1",
                params![instance_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, Option<String>>(6)?,
                    ))
                },
            )
            .optional()
            .map_err(ApiError::from)?;
        if let Some((
            input_json,
            trigger_event_id,
            envelope_hash,
            def_id,
            def_version,
            started_by,
            authorized_by,
        )) = inputs_row
        {
            obj.insert(
                "inputs".to_string(),
                json!({
                    "input": serde_json::from_str::<Value>(&input_json).unwrap_or(json!({})),
                    "triggerEventId": trigger_event_id,
                    "triggerEnvelopeHash": envelope_hash,
                    "definitionId": def_id,
                    "definitionVersion": def_version,
                    "startedBy": started_by,
                    "authorizedBy": authorized_by,
                }),
            );
        }
    }
    Ok(out)
}

pub fn get_instance(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "workflow.getInstance", Some(PERM_WORKFLOW_READ))?;
    let instance_id = p_str(params, "instanceId")?.to_string();
    Ok(instance_json(&load_instance(&engine.conn, &instance_id)?))
}

pub fn list_instances(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx =
        engine.require_session(params, "workflow.listInstances", Some(PERM_WORKFLOW_READ))?;
    let limit = p_opt_i64(params, "limit").unwrap_or(50).clamp(1, 200);
    let offset = p_opt_i64(params, "offset").unwrap_or(0).max(0);
    let mut sql = format!("SELECT {INSTANCE_COLS} FROM workflow_instances WHERE 1=1");
    let mut args: Vec<String> = Vec::new();
    if let Some(d) = p_opt_str(params, "definitionId") {
        sql.push_str(" AND definition_id = ?");
        args.push(d.to_string());
    }
    if let Some(s) = p_opt_str(params, "status") {
        sql.push_str(" AND status = ?");
        args.push(s.to_string());
    }
    sql.push_str(&format!(
        " ORDER BY created_at DESC LIMIT {limit} OFFSET {offset}"
    ));
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let arg_refs: Vec<&dyn rusqlite::types::ToSql> = args
        .iter()
        .map(|a| a as &dyn rusqlite::types::ToSql)
        .collect();
    let rows = stmt
        .query_map(&arg_refs[..], instance_from_row)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(instance_json(&r.map_err(ApiError::from)?));
    }
    Ok(Value::Array(out))
}

/// `workflow.advance` — Admin. Runs the next due step(s) of an
/// instance: retries a failed step whose backoff elapsed, continues
/// after a wait resolved. Refuses when a step is in `state-check`.
pub fn advance(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "workflow.advance", Some(PERM_WORKFLOW_MANAGE))?;
    let instance_id = p_str(params, "instanceId")?.to_string();
    let out = advance_instance(engine, &instance_id)?;
    let _ = engine.audit(
        &ctx.username,
        "workflow.advance",
        &instance_id,
        "success",
        "",
    );
    Ok(out)
}

/// `workflow.checkStep` — Admin. The explicit state-check after a
/// restart: an operator inspects an uncertain (`state-check`) step
/// and records what actually happened — `completed` (the step's
/// effect landed despite the crash), `failed` (it did not, and the
/// instance fails), or `retry` (safe to run again; the step returns
/// to pending). The decision is audited with the step and the
/// operator; a blind re-execute is never offered.
pub fn check_step(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "workflow.checkStep", Some(PERM_WORKFLOW_MANAGE))?;
    let instance_id = p_str(params, "instanceId")?.to_string();
    let step_key = p_str(params, "stepKey")?.to_string();
    let outcome = p_str(params, "outcome")?.to_string();
    if !matches!(outcome.as_str(), "completed" | "failed" | "retry") {
        return Err(ApiError::validation(
            "workflow.checkStep outcome must be completed, failed, or retry",
        ));
    }
    let note = p_opt_str(params, "note").unwrap_or("").to_string();
    if note.len() > 500 {
        return Err(ApiError::validation(
            "workflow.checkStep note must be <= 500 characters",
        ));
    }
    let instance = load_instance(&engine.conn, &instance_id)?;
    // W4 (OD-14): checkStep writes establish ownership first —
    // renewal (same token, live lease) then claim — before any
    // node write. An instance owned by another live process is
    // not checked here (INSTANCE_LEASED).
    establish_instance_ownership(&engine.conn, &instance_id, &engine.owner_token)?;
    // W7 (Gate 2 §4.2): the exec-node path runs BEFORE the flat
    // path. An `uncertain` / `state-check` exec node for this step
    // key resolves via the shared `apply_node_verdict` (verdict
    // `operator_*`, evidence source `operator`, source
    // `workflow.checkStep`) — the same verdict machinery as
    // `workflow.reconcile`, so a wrong check is corrected by a new
    // verdict, not a rewrite. A step key that matches several
    // uncertain exec nodes (loop iterations / parallel branches) is
    // ambiguous — resolve by node path via `workflow.reconcile`.
    // No match falls through to the flat path unchanged.
    let exec_nodes = load_exec_nodes_for_instance(&engine.conn, &instance_id)?;
    let matching: Vec<&ExecNode> = exec_nodes
        .iter()
        .filter(|n| {
            n.step_key.as_deref() == Some(step_key.as_str())
                && matches!(n.status.as_str(), "uncertain" | "state-check")
        })
        .collect();
    if matching.len() > 1 {
        return Err(ApiError::validation(format!(
            "workflow.checkStep refuses step '{step_key}': {} uncertain/state-check exec nodes share that step key (loop iterations / parallel branches) — resolve by node path via workflow.reconcile instead",
            matching.len()
        )));
    }
    if let Some(node) = matching.into_iter().next() {
        // Gate 1 §8 rule 2b + contract matrix §6 step 7 (the same
        // terminal rules as `workflow.reconcile`): a terminal
        // compensation phase refuses the check outright (late
        // reconciliation); a terminal instance (`failed` with a
        // live phase, or `cancelled`) allows only
        // `completed` / `failed` — never a retry, never an advance.
        if instance.status == "failed"
            && is_terminal_compensation_phase(&instance.compensation_phase)
        {
            let _ = engine.audit(
                &ctx.username,
                "workflow.step.check",
                &instance_id,
                "failed",
                &format!(
                    "late state-check refused: node '{}' outcome '{outcome}' on an instance whose compensation phase is already '{}' (terminal) — the terminal outcome is never changed; start a new instance if remediation is needed",
                    node.node_path, instance.compensation_phase
                ),
            );
            return Err(ApiError::late_reconciliation_refused_terminal(format!(
                "Late reconciliation refused: node '{}' is on an instance whose compensation phase is already '{}' (terminal) — a terminal instance is never reopened (contract matrix §6 step 7)",
                node.node_path, instance.compensation_phase
            )));
        }
        let terminal_instance = is_terminal_status(&instance.status);
        if terminal_instance && instance.status == "completed" {
            return Err(ApiError::validation(format!(
                "Workflow instance {instance_id} is 'completed' (terminal) — its outcome is closed; a state-check cannot change it"
            )));
        }
        if terminal_instance && outcome == "retry" {
            return Err(ApiError::validation(format!(
                "workflow.checkStep retry is refused on a terminal instance ('{}'): only completed/failed outcomes are permitted after terminal — a retry would re-execute a step on a failed/cancelled instance (Gate 1 §8 rule 2b)",
                instance.status
            )));
        }
        // 4C attestation (Gate 2 §4.2): the node's action type is
        // known directly here (no definition lookup, unlike the
        // flat path). A retry of a non-idempotent action needs the
        // operator's attestation in the note.
        if outcome == "retry" {
            if let Some(action_type) = &node.action_type {
                let catalogue = load_catalogue(&engine.conn)?;
                if action_is_external_non_idempotent(&catalogue, action_type)
                    && note.trim().is_empty()
                {
                    return Err(ApiError::validation(format!(
                        "workflow.checkStep retry of step '{step_key}' ({action_type}) requires operator attestation: the action declares idempotencySupport 'none', so a manual retry may repeat an effect that already landed — pass a non-empty note attesting the effect did not occur or is safe to repeat (Gate 2 §4.2, 4C qualification)"
                    )));
                }
            }
        }
        let verdict = match outcome.as_str() {
            "completed" => "operator_completed",
            "failed" => "operator_failed",
            _ => "operator_retry",
        };
        let detail = format!("state-check: operator confirmed completed ({note})");
        apply_node_verdict(
            engine,
            &ctx.username,
            &instance,
            node,
            verdict,
            "operator",
            "workflow.checkStep",
            "workflow.step.check",
            "",
            &note,
            &detail,
        )?;
        if terminal_instance {
            // Already terminal: the verdict is recorded, the node
            // resolves, the slot releases, the phase unblocks —
            // but the instance is never reopened and never
            // advanced (rule 2b).
            return Ok(instance_json(&load_instance(&engine.conn, &instance_id)?));
        }
        if outcome == "failed" {
            // Mirrors the flat path: a failed state-check fails
            // the instance (compensation follows).
            fail_instance(
                engine,
                &instance,
                "STATE_CHECK_FAILED",
                &format!("operator state-check: step '{step_key}' did not complete ({note})"),
            );
            return Ok(instance_json(&load_instance(&engine.conn, &instance_id)?));
        }
        return advance_instance(engine, &instance_id);
    }
    if is_terminal_status(&instance.status) {
        return Err(ApiError::validation(format!(
            "Workflow instance {instance_id} is '{}' (terminal)",
            instance.status
        )));
    }
    let rows = steps_of_instance(&engine.conn, &instance_id)?;
    let row = rows
        .iter()
        .find(|r| r.step_key == step_key)
        .ok_or_else(|| {
            ApiError::unknown(format!("No step '{step_key}' on instance {instance_id}"))
        })?;
    if row.status != "state-check" {
        return Err(ApiError::validation(format!(
            "Step '{step_key}' is '{}', not state-check; only uncertain steps need checking",
            row.status
        )));
    }
    // W3 (Gate 2 §2.1/§4.2, 4C qualification): a manual retry keeps
    // the same logical operation id, and duplicate-effect
    // protection from that id applies ONLY where the adapter
    // declares and implements logical-operation-ID dedup. For a step
    // whose adapter declares idempotencySupport "none" (Relay,
    // notification.send), a retry is a fresh execution of an effect
    // that may already have landed, so it requires the operator's
    // explicit attestation — a non-empty note stating the effect did
    // not occur or is safe to repeat. The note is audited with the
    // operator's identity below. (The exec-node path above applies
    // the same rule using the node's own action type — W7.)
    if outcome == "retry" {
        let def = load_definition_version(
            &engine.conn,
            &instance.definition_id,
            instance.definition_version,
        )?;
        let (trees, comp_trees) = parse_steps_json(&def.steps_json)?;
        let action_type = trees
            .iter()
            .chain(comp_trees.iter())
            .find_map(|n| find_leaf_action_type(std::slice::from_ref(n), &step_key))
            .ok_or_else(|| {
                ApiError::unknown(format!(
                    "Step '{step_key}' is not in definition '{}' version {} (cannot establish its action type for the retry attestation check)",
                    instance.definition_id, instance.definition_version
                ))
            })?;
        let catalogue = load_catalogue(&engine.conn)?;
        if action_is_external_non_idempotent(&catalogue, &action_type) && note.trim().is_empty() {
            return Err(ApiError::validation(format!(
                "workflow.checkStep retry of step '{step_key}' ({action_type}) requires operator attestation: the action declares idempotencySupport 'none', so a manual retry may repeat an effect that already landed — pass a non-empty note attesting the effect did not occur or is safe to repeat (Gate 2 §4.2, 4C qualification)"
            )));
        }
    }
    match outcome.as_str() {
        "completed" => {
            // W4 (OD-14 / OD-19): the write is conditional on the
            // node still being state-check (0 rows = it changed
            // under this check), and the audit is inside the tx.
            crate::itsm::in_tx(engine, |engine| {
                let rows = engine
                    .conn
                    .execute(
                        "UPDATE workflow_steps SET status = 'completed', output_ref = ?1 WHERE id = ?2 AND status = 'state-check'",
                        params![truncate_output_detail(&format!("state-check: operator confirmed completed ({note})")), row.id],
                    )
                    .map_err(ApiError::from)?;
                if rows != 1 {
                    return Err(ApiError::validation(format!(
                        "Step '{step_key}' is no longer state-check; it changed while this check was running — re-read the instance and try again"
                    )));
                }
                // W10: the completed leaf counts toward the
                // executed-step counter.
                increment_executed_steps(&engine.conn, &instance_id)?;
                emit_instance_event(
                    engine,
                    &instance,
                    "molecule.workflow.step_completed",
                    json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": step_key, "actionType": "state-check", "attempt": row.attempt}),
                )?;
                audit_row(
                    &engine.conn,
                    &ctx.username,
                    "workflow.step.check",
                    &instance_id,
                    "success",
                    &format!("step '{step_key}' state-check: completed ({note})"),
                )?;
                Ok(())
            })?;
        }
        "failed" => {
            crate::itsm::in_tx(engine, |engine| {
                let rows = engine
                    .conn
                    .execute(
                        "UPDATE workflow_steps SET status = 'failed', error_code = 'STATE_CHECK_FAILED' WHERE id = ?1 AND status = 'state-check'",
                        params![row.id],
                    )
                    .map_err(ApiError::from)?;
                if rows != 1 {
                    return Err(ApiError::validation(format!(
                        "Step '{step_key}' is no longer state-check; it changed while this check was running — re-read the instance and try again"
                    )));
                }
                emit_instance_event(
                    engine,
                    &instance,
                    "molecule.workflow.step_failed",
                    json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": step_key, "actionType": "state-check", "attempt": row.attempt, "errorCode": "STATE_CHECK_FAILED"}),
                )?;
                audit_row(
                    &engine.conn,
                    &ctx.username,
                    "workflow.step.check",
                    &instance_id,
                    "failed",
                    &format!("step '{step_key}' state-check: failed ({note})"),
                )?;
                Ok(())
            })?;
            fail_instance(
                engine,
                &instance,
                "STATE_CHECK_FAILED",
                &format!("operator state-check: step '{step_key}' did not complete ({note})"),
            );
            return Ok(instance_json(&load_instance(&engine.conn, &instance_id)?));
        }
        _ => {
            crate::itsm::in_tx(engine, |engine| {
                let rows = engine
                    .conn
                    .execute(
                        "UPDATE workflow_steps SET status = 'pending', attempt = 0, next_attempt_at = NULL, error_code = NULL WHERE id = ?1 AND status = 'state-check'",
                        params![row.id],
                    )
                    .map_err(ApiError::from)?;
                if rows != 1 {
                    return Err(ApiError::validation(format!(
                        "Step '{step_key}' is no longer state-check; it changed while this check was running — re-read the instance and try again"
                    )));
                }
                emit_instance_event(
                    engine,
                    &instance,
                    "molecule.workflow.step_retried",
                    json!({"instanceId": instance.id, "definitionId": instance.definition_id, "definitionVersion": instance.definition_version, "stepKey": step_key, "actionType": "state-check", "attempt": 0, "maxAttempts": row.max_attempts}),
                )?;
                audit_row(
                    &engine.conn,
                    &ctx.username,
                    "workflow.step.check",
                    &instance_id,
                    "success",
                    &format!("step '{step_key}' state-check: retry ({note})"),
                )?;
                Ok(())
            })?;
        }
    }
    advance_instance(engine, &instance_id)
}

/// `workflow` health entry for `health.list`: running when the
/// store is readable, with live instance counts in the detail.
pub fn health_entry(conn: &Connection) -> Value {
    let counts = |status: &str| -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM workflow_instances WHERE status = ?1",
            params![status],
            |r| r.get(0),
        )
        .unwrap_or(0)
    };
    let running = counts("running");
    let waiting = counts("waiting");
    let total: i64 = conn
        .query_row("SELECT COUNT(*) FROM workflow_instances", [], |r| r.get(0))
        .unwrap_or(0);
    json!({
        "service": "workflow-engine",
        "state": "running",
        "detail": format!("Workflow engine (Step 14): {total} instances ({running} running, {waiting} waiting). Consumer 'workflow' delivers triggers from the outbox; Kafka mirrors workflow events outward and is never on the critical path."),
        "lastCheckedAt": now_str(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params as sqlparams;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    /// Fresh engine in a temp data dir (real migrations incl. v16,
    /// real seeding). Users/sessions are inserted directly, as in
    /// the itsm.rs Fixture — no login is exercised here.
    struct Fixture {
        engine: Engine,
        _dir: std::path::PathBuf,
        admin: String,
        operator: String,
    }

    impl Fixture {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!(
                "molecule-workflow-test-{}-{}",
                std::process::id(),
                n
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let engine = Engine::open(&dir).expect("Engine::open in test");
            let mut f = Self {
                engine,
                _dir: dir,
                admin: String::new(),
                operator: String::new(),
            };
            f.admin = f.mk_user("alice-admin", &["Admin"]);
            f.operator = f.mk_user("bob-operator", &["Network Engineer-Operator"]);
            f
        }

        fn mk_user(&mut self, username: &str, roles: &[&str]) -> String {
            let roles_json = serde_json::to_string(roles).unwrap();
            self.engine
                .conn
                .execute(
                    "INSERT INTO users(username, display_name, password_hash, recovery_codes_json, status, roles_json, created_at) VALUES (?1, ?2, 'dummy-hash', '[]', 'active', ?3, ?4)",
                    sqlparams![username, username, roles_json, now_str()],
                )
                .unwrap();
            let token = format!("tok-{username}");
            let now = now_str();
            self.engine
                .conn
                .execute(
                    "INSERT INTO sessions(id, token_hash, username, created_at, last_activity_at, expires_at, auth_method, mfa_verified, state, pending) VALUES (?1, ?2, ?3, ?4, ?4, ?5, 'password', 0, 'active', 0)",
                    sqlparams![crypto::new_uuid(), crypto::token_hash(&token), username, now, "2999-01-01T00:00:00Z"],
                )
                .unwrap();
            token
        }

        fn call(&self, method: &str, params: Value) -> Result<Value, ApiError> {
            crate::handlers::dispatch(&self.engine, method, &params)
        }

        fn ok(&self, method: &str, params: Value) -> Value {
            self.call(method, params).unwrap_or_else(|e| {
                panic!("{method} failed: {}: {}", error_code_name(&e), e.message)
            })
        }
    }

    fn def_params(id: &str, trigger: &str, steps: Value) -> Value {
        json!({
            "sessionId": "tok-alice-admin",
            "id": id,
            "name": format!("Test {id}"),
            "trigger": {"eventType": trigger, "condition": null},
            "steps": steps,
        })
    }

    #[test]
    fn never_list_refused_at_save_time_and_at_dispatch() {
        let f = Fixture::new();
        // Save time: a definition naming an approve action is refused.
        let err = f
            .call(
                "workflow.definition.create",
                def_params(
                    "wf-never",
                    "itsm.incident.created",
                    json!([{"key": "a", "type": "itsm.change.approve", "params": {}}]),
                ),
            )
            .unwrap_err();
        assert_eq!(err.code, crate::error::ErrorCode::PermissionDenied);
        assert!(err.message.contains("NEVER list") || err.message.contains("never-list"));
        // Dispatch time: the check itself denies + audits, even for
        // a hand-built instance (defense in depth).
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-ok",
                "itsm.incident.created",
                json!([{"key": "n", "type": "notification.send", "params": {"to": ["alice-admin"]}}]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-ok", "triggerEventId": "evt-never-test"}),
        );
        let instance = load_instance(&f.engine.conn, inst["id"].as_str().unwrap()).unwrap();
        for forbidden in [
            "itsm.change.approve",
            "itsm.change.verify",
            "itsm.change.recordExecution",
            "aaa.secrets.read",
            "secret:reference:read",
        ] {
            let err = check_never_list(&f.engine, &instance, forbidden).unwrap_err();
            assert_eq!(err.code, crate::error::ErrorCode::PermissionDenied);
        }
        // The denials are audited with the rule named.
        let n: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM audit WHERE action = 'workflow.never-list.denied' AND actor = 'system:workflow'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(n >= 5, "expected >= 5 NEVER-list audit rows, got {n}");
        // And the identity holds no secret/approve permission.
        assert!(!workflow_can("itsm.change:approve"));
        assert!(!workflow_can("secret:reference:read"));
        assert!(!workflow_can("itsm.change:execute"));
        assert!(workflow_can("itsm.change:write"));
        assert!(workflow_can("itsm.sla:read"));
    }

    #[test]
    fn definition_immutable_once_instances_exist() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-imm",
                "itsm.incident.created",
                json!([{"key": "n", "type": "notification.send", "params": {"to": ["alice-admin"]}}]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-imm", "triggerEventId": "evt-imm-1"}),
        );
        assert_eq!(inst["definitionVersion"], 1);
        // An update mints version 2; version 1 is byte-identical.
        let v1_before: String = f
            .engine
            .conn
            .query_row(
                "SELECT steps_json FROM workflow_definitions WHERE id = 'wf-imm' AND version = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let updated = f.ok(
            "workflow.definition.update",
            json!({"sessionId": "tok-alice-admin", "id": "wf-imm", "expectedVersion": 1, "steps": [{"key": "n", "type": "notification.send", "params": {"to": ["bob-operator"]}}]}),
        );
        assert_eq!(updated["version"], 2);
        let v1_after: String = f
            .engine
            .conn
            .query_row(
                "SELECT steps_json FROM workflow_definitions WHERE id = 'wf-imm' AND version = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(v1_before, v1_after, "version 1 must never be mutated");
        // The existing instance still pins version 1.
        let pinned: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT definition_version FROM workflow_instances WHERE id = ?1",
                sqlparams![inst["id"].as_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pinned, 1);
    }

    #[test]
    fn chain_depth_guard_refuses_depth_6() {
        // guard_chain: a chain of 6 events (depth 6) refuses the
        // start; a chain of 5 allows it.
        let f = Fixture::new();
        // Build a 6-deep causation chain in the outbox directly.
        let mut prev: Option<String> = None;
        for i in 0..6 {
            let id = format!("evt-chain-{i}");
            f.engine
                .conn
                .execute(
                    "INSERT INTO itsm_outbox(event_id, event_type, event_version, occurred_at, producer, source, workspace, schema_id, entity_type, entity_id, aggregate_id, actor_json, correlation_id, causation_id, aggregate_sequence, payload_json, status, attempts, created_at) VALUES (?1, 'itsm.incident.created', 1, ?2, 'molecule-engine', 'molecule', 'default', 'itsm.incident.created/v1', 'incident', 'INC-1', 'INC-1', '{}', NULL, ?3, ?4, '{}', 'dispatched', 0, ?2)",
                    sqlparams![id, now_str(), prev, i + 1],
                )
                .unwrap();
            prev = Some(id);
        }
        let err = guard_chain(&f.engine.conn, "wf-any", "evt-chain-5").unwrap_err();
        assert!(err.contains("max-chain-depth"), "unexpected: {err}");
        assert!(guard_chain(&f.engine.conn, "wf-any", "evt-chain-4").is_ok());
    }

    #[test]
    fn loop_guard_refuses_same_definition_in_chain() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-loop",
                "itsm.incident.created",
                json!([{"key": "n", "type": "notification.send", "params": {"to": ["alice-admin"]}}]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-loop", "triggerEventId": "evt-loop-1"}),
        );
        let _ = inst;
        // A redelivery of the instance's own trigger event is NOT a
        // loop: the guard passes and the idempotent duplicate path in
        // `start_from_event` handles it (emits
        // trigger_skipped_duplicate). The guard only fires on a
        // DESCENDANT event — one the definition's own instance caused.
        assert!(
            guard_chain(&f.engine.conn, "wf-loop", "evt-loop-1").is_ok(),
            "redelivery of the same trigger event must pass the loop guard"
        );
        // Build the loop: evt-loop-2 is caused by evt-loop-1 (the
        // trigger the wf-loop instance already fired on).
        for (id, causation) in [("evt-loop-1", None), ("evt-loop-2", Some("evt-loop-1"))] {
            f.engine
                .conn
                .execute(
                    "INSERT INTO itsm_outbox(event_id, event_type, event_version, occurred_at, producer, source, workspace, schema_id, entity_type, entity_id, aggregate_id, actor_json, correlation_id, causation_id, aggregate_sequence, payload_json, status, attempts, created_at) VALUES (?1, 'itsm.incident.created', 1, ?2, 'molecule-engine', 'molecule', 'default', 'itsm.incident.created/v1', 'incident', 'inc-loop-1', 'inc-loop-1', '{}', NULL, ?3, 1, '{}', 'dispatched', 0, ?2)",
                    sqlparams![id, now_str(), causation],
                )
                .unwrap();
        }
        let err = guard_chain(&f.engine.conn, "wf-loop", "evt-loop-2").unwrap_err();
        assert!(err.contains("loop-guard"), "unexpected: {err}");
        // A different definition is not blocked by this chain.
        assert!(guard_chain(&f.engine.conn, "wf-other", "evt-loop-2").is_ok());
    }

    #[test]
    fn relay_submit_delegation_gate_fails_closed() {
        let f = Fixture::new();
        // Step 16: the RELAY_NOT_IMPLEMENTED refusal is gone — the
        // step now submits a real job — but the delegation gate
        // still fails closed BEFORE any relay logic: no delegation
        // means PERMISSION_DENIED, and no execution evidence is
        // written anywhere. (The simulated relay test double was
        // deleted with the refusal; a real job via the fake worker
        // is covered by rust/tests/relay_step16_tests.rs.)
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-relay",
                "itsm.incident.created",
                json!([{"key": "r", "type": "relay.job.submit", "params": {"changeId": "chg-missing", "capability": "inventory.collect"}, "maxAttempts": 1}]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-relay", "triggerEventId": "evt-relay-1"}),
        );
        assert_eq!(inst["status"], "failed");
        let steps = steps_of_instance(&f.engine.conn, inst["id"].as_str().unwrap()).unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].status, "failed");
        assert_eq!(steps[0].error_code.as_deref(), Some("PERMISSION_DENIED"));
        // No execution evidence anywhere: no execution log rows, no
        // execution events for the (nonexistent) change.
        let n: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_change_execution_log WHERE change_id = 'chg-missing'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        assert_eq!(n, 0);
    }

    #[test]
    fn seeded_workflow_definitions_validate() {
        // Issue #15 regression: every seeded workflow definition, as
        // stored, must validate under the same rules dispatch
        // enforces — in particular every `relay.job.submit` step must
        // name a supported capability. The two Step 14 seeds shipped
        // with `params: {}` for that step and passed validation, so
        // they could only fail later at dispatch; migration v22 mints
        // version-2 rows for them (capability `config.backup`).
        let f = Fixture::new();
        let mut stmt = f
            .engine
            .conn
            .prepare(
                "SELECT id, version, steps_json FROM workflow_definitions WHERE version = (SELECT MAX(version) FROM workflow_definitions d2 WHERE d2.id = workflow_definitions.id) ORDER BY id ASC",
            )
            .unwrap();
        let rows: Vec<(String, i64, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(rows.len(), 9, "v16 must seed nine workflow definitions");
        for (id, version, steps_json) in &rows {
            let parsed: Value = serde_json::from_str(steps_json).unwrap();
            assert!(
                validate_steps(&parsed, false).is_ok(),
                "seeded definition {id} v{version} must validate: {steps_json}"
            );
            let steps = parsed["steps"].as_array().unwrap();
            for step in steps {
                if step["type"].as_str() == Some("relay.job.submit") {
                    let cap = step["params"]["capability"].as_str().unwrap_or("");
                    assert!(
                        !cap.is_empty()
                            && crate::relay::READ_ONLY_CAPABILITIES.contains(&cap),
                        "seeded definition {id} v{version} relay step must name a supported capability, got {cap:?}"
                    );
                }
            }
        }
        // The two fixed seeds are version 2 with config.backup; the
        // other seven are still version 1.
        for (id, version, _) in &rows {
            let want = if id == "wf-standard-change-execution" || id == "wf-emergency-change" {
                2
            } else {
                1
            };
            assert_eq!(*version, want, "seed {id} must be version {want}");
        }
        // History preserved: the v1 rows still exist with the empty
        // relay params, and v2 differs from v1 only there.
        for id in ["wf-standard-change-execution", "wf-emergency-change"] {
            let (v1_json, v2_json): (String, String) = f
                .engine
                .conn
                .query_row(
                    "SELECT (SELECT steps_json FROM workflow_definitions WHERE id = ?1 AND version = 1), (SELECT steps_json FROM workflow_definitions WHERE id = ?1 AND version = 2)",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            let v1: Value = serde_json::from_str(&v1_json).unwrap();
            let v2: Value = serde_json::from_str(&v2_json).unwrap();
            assert_eq!(v1["compensation"], v2["compensation"]);
            let s1 = v1["steps"].as_array().unwrap();
            let s2 = v2["steps"].as_array().unwrap();
            assert_eq!(s1.len(), s2.len());
            for (a, b) in s1.iter().zip(s2.iter()) {
                assert_eq!(a["key"], b["key"]);
                assert_eq!(a["type"], b["type"]);
                assert_eq!(a["maxAttempts"], b["maxAttempts"]);
                if a["type"].as_str() == Some("relay.job.submit") {
                    assert_eq!(a["params"], json!({}));
                    assert_eq!(b["params"], json!({"capability": "config.backup"}));
                } else {
                    assert_eq!(
                        a["params"], b["params"],
                        "seed {id} step {} params differ",
                        a["key"]
                    );
                }
            }
        }
    }

    // --- Automation Studio Phase 1 (issue #26) ---

    fn canonical_steps() -> Value {
        json!({
            "format": "molecule-flow/1",
            "schemaVersion": 1,
            "description": "Phase 1 test definition",
            "steps": [
                {"key": "evaluate_sla", "type": "sla.evaluate", "actionVersion": "1.0.0", "params": {"entityType": "incident"}, "maxAttempts": 3},
            ],
            "compensation": [],
        })
    }

    #[test]
    fn catalogue_get_returns_versioned_catalogue() {
        let f = Fixture::new();
        let out = f.ok(
            "workflow.catalog.get",
            json!({"sessionId": "tok-alice-admin"}),
        );
        assert_eq!(out["format"], json!("molecule-catalogue/8"));
        assert_eq!(out["catalogueVersion"], json!(8));
        assert_eq!(out["actions"].as_array().unwrap().len(), 21);
        assert_eq!(out["neverList"].as_array().unwrap().len(), 29);
        assert_eq!(out["expressionOperators"].as_array().unwrap().len(), 18);
        assert_eq!(
            out["relayCapabilities"],
            json!([
                "inventory.collect",
                "config.fetch",
                "config.backup",
                "precheck.run",
                "verify.run"
            ])
        );
        // Every engine-supported action is in the catalogue, and the
        // catalogue lists no action the engine does not support.
        let mut types: Vec<&str> = out["actions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|a| a.get("type").and_then(|t| t.as_str()))
            .collect();
        types.sort();
        let mut engine_types = SUPPORTED_ACTION_TYPES.to_vec();
        engine_types.sort();
        assert_eq!(types, engine_types);
        let mut never: Vec<&str> = out["neverList"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|n| n.get("type").and_then(|t| t.as_str()))
            .collect();
        never.sort();
        let mut engine_never = NEVER_ACTION_TYPES.to_vec();
        engine_never.sort();
        assert_eq!(never, engine_never);
    }

    #[test]
    fn canonical_definition_saves_with_schema_version_1() {
        let f = Fixture::new();
        let out = f.ok(
            "workflow.definition.create",
            def_params("wf-p1-canonical", "itsm.change.approved", canonical_steps()),
        );
        assert_eq!(out["schemaVersion"], json!(1));
        assert_eq!(out["format"], json!("molecule-flow/1"));
        // New canonical saves pin the current catalogue (v4 after
        // the verify loop, migration v30).
        assert_eq!(out["catalogueVersion"], json!(8));
        assert_eq!(out["description"], json!("Phase 1 test definition"));
        assert_eq!(out["authoredBy"], json!("alice-admin"));
        assert_eq!(out["steps"][0]["actionVersion"], json!("1.0.0"));
        let sv: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT schema_version FROM workflow_definitions WHERE id = 'wf-p1-canonical'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sv, 1);
    }

    #[test]
    fn canonical_definition_refuses_kebab_case_keys() {
        let f = Fixture::new();
        let mut steps = canonical_steps();
        steps["steps"][0]["key"] = json!("evaluate-sla");
        let err = f
            .call(
                "workflow.definition.create",
                def_params("wf-p1-kebab", "itsm.change.approved", steps),
            )
            .unwrap_err();
        assert!(
            err.message.contains("must match"),
            "unexpected error: {}",
            err.message
        );
    }

    #[test]
    fn canonical_definition_requires_pinned_action_version() {
        let f = Fixture::new();
        // No pin at all.
        let mut steps = canonical_steps();
        steps["steps"][0]
            .as_object_mut()
            .unwrap()
            .remove("actionVersion");
        let err = f
            .call(
                "workflow.definition.create",
                def_params("wf-p1-nopin", "itsm.change.approved", steps.clone()),
            )
            .unwrap_err();
        assert!(
            err.message.contains("must pin an actionVersion"),
            "unexpected error: {}",
            err.message
        );
        // Unknown pinned version.
        steps["steps"][0]["actionVersion"] = json!("9.9.9");
        let err = f
            .call(
                "workflow.definition.create",
                def_params("wf-p1-badpin", "itsm.change.approved", steps),
            )
            .unwrap_err();
        assert!(
            err.message.contains("unknown action version"),
            "unexpected error: {}",
            err.message
        );
    }

    #[test]
    fn canonical_definition_refuses_unknown_format_and_catalogue() {
        let f = Fixture::new();
        let mut steps = canonical_steps();
        steps["format"] = json!("molecule-flow/99");
        let err = f
            .call(
                "workflow.definition.create",
                def_params("wf-p1-badfmt", "itsm.change.approved", steps),
            )
            .unwrap_err();
        assert!(
            err.message.contains("not supported"),
            "unexpected error: {}",
            err.message
        );
        let mut steps = canonical_steps();
        steps["catalogueVersion"] = json!(99);
        let err = f
            .call(
                "workflow.definition.create",
                def_params("wf-p1-badcat", "itsm.change.approved", steps),
            )
            .unwrap_err();
        assert!(
            err.message.contains("catalogueVersion 99 is not known"),
            "unexpected error: {}",
            err.message
        );
    }

    #[test]
    fn legacy_definition_grandfathered_keys_and_schema_version_0() {
        let f = Fixture::new();
        let out = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-p1-legacy",
                "itsm.change.approved",
                json!({
                    "steps": [
                        {"key": "evaluate-sla", "type": "sla.evaluate", "params": {"entityType": "incident"}, "maxAttempts": 3},
                    ],
                    "compensation": [],
                }),
            ),
        );
        assert_eq!(out["schemaVersion"], json!(0));
        assert!(out.get("format").is_none());
        let sv: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT schema_version FROM workflow_definitions WHERE id = 'wf-p1-legacy'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sv, 0);
    }

    #[test]
    fn secret_in_step_params_refused_without_echo() {
        let f = Fixture::new();
        let pem = "-----BEGIN PRIVATE KEY-----\nMIIEvgIBADANBgkqhkiG9w0BAQEFAASC\n-----END PRIVATE KEY-----";
        let err = f
            .call(
                "workflow.definition.create",
                def_params(
                    "wf-p1-secret",
                    "itsm.change.approved",
                    json!({
                        "steps": [{"key": "evaluate_sla", "type": "sla.evaluate", "params": {"note": pem}, "maxAttempts": 3}],
                        "compensation": [],
                    }),
                ),
            )
            .unwrap_err();
        assert!(
            !err.message.contains("MIIEvgIBADANBgkqhkiG9w0BAQEFAASC"),
            "error echoed the secret value: {}",
            err.message
        );
        assert!(
            err.message.contains("steps.evaluate_sla.params.note"),
            "error must name the field path: {}",
            err.message
        );
    }

    #[test]
    fn secret_reference_form_saves_but_secret_named_key_refused() {
        let f = Fixture::new();
        // Sanctioned reference under an innocent key saves.
        let out = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-p1-ref",
                "itsm.change.approved",
                json!({
                    "steps": [{"key": "evaluate_sla", "type": "sla.evaluate", "params": {"credential": {"$secretRef": "db-password"}}, "maxAttempts": 3}],
                    "compensation": [],
                }),
            ),
        );
        assert_eq!(out["id"], json!("wf-p1-ref"));
        // A secret-named key is refused even when its value is a reference.
        let err = f
            .call(
                "workflow.definition.create",
                def_params(
                    "wf-p1-refkey",
                    "itsm.change.approved",
                    json!({
                        "steps": [{"key": "evaluate_sla", "type": "sla.evaluate", "params": {"password": {"$secretRef": "db-password"}}, "maxAttempts": 3}],
                        "compensation": [],
                    }),
                ),
            )
            .unwrap_err();
        assert!(
            err.message.contains("password"),
            "unexpected error: {}",
            err.message
        );
    }

    /// OD-6 (Phase 2 prerequisite P-B): a definition carrying a
    /// $secretRef saves fine (see the test above) but dispatch
    /// refuses it fail-closed — the instance fails with
    /// VALIDATION_FAILED and the secret name is never echoed in the
    /// instance JSON, the step row, or the audit reason.
    #[test]
    fn secret_reference_refused_at_dispatch_without_echo() {
        let f = Fixture::new();
        // Save still fine: the same definition as the save test.
        let out = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-p1-ref-dispatch",
                "itsm.change.approved",
                json!({
                    "steps": [{"key": "evaluate_sla", "type": "sla.evaluate", "params": {"credential": {"$secretRef": "db-password"}}, "maxAttempts": 3}],
                    "compensation": [],
                }),
            ),
        );
        assert_eq!(out["id"], json!("wf-p1-ref-dispatch"));
        // workflow.start returns Ok even when the instance fails
        // (failure is recorded via fail_instance inside), so assert
        // on the returned status and the step rows, not on Err.
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-p1-ref-dispatch", "triggerEventId": "evt-p1-ref-dispatch"}),
        );
        assert_eq!(inst["status"], "failed");
        let inst_id = inst["id"].as_str().unwrap();
        let steps = steps_of_instance(&f.engine.conn, inst_id).unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].status, "failed");
        assert_eq!(steps[0].error_code.as_deref(), Some("PERMISSION_DENIED"));
        // No echo anywhere the failure is recorded.
        let inst_json = serde_json::to_string(&inst).unwrap();
        assert!(
            !inst_json.contains("db-password"),
            "instance JSON echoed the secret name: {inst_json}"
        );
        assert!(
            steps[0]
                .output_ref
                .as_deref()
                .map(|o| !o.contains("db-password"))
                .unwrap_or(true),
            "step output_ref echoed the secret name"
        );
        let reasons: Vec<String> = f
            .engine
            .conn
            .prepare(
                "SELECT reason FROM audit WHERE action = 'workflow.step.failed' AND resource = ?1",
            )
            .unwrap()
            .query_map([inst_id], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(
            !reasons.is_empty(),
            "expected a workflow.step.failed audit row"
        );
        for reason in &reasons {
            assert!(
                !reason.contains("db-password"),
                "audit reason echoed the secret name: {reason}"
            );
        }
        // Vault Phase 1: unbound $secretRef is a generic denial
        // (no existence leak, no field path, no secret name).
        assert!(
            reasons.iter().any(|r| r.contains("secret access denied")),
            "audit reason must carry the generic denial: {reasons:?}"
        );
    }

    /// OD-6: nested and top-level $secretRef forms are refused at
    /// dispatch too, with the path naming the nested location.
    #[test]
    fn secret_reference_nested_forms_refused_at_dispatch() {
        let f = Fixture::new();
        for (suffix, params, expected_path) in [
            (
                "array",
                json!({"config": {"items": [{"credential": {"$secretRef": "db-password"}}]}}),
                "params.config.items[0].credential",
            ),
            (
                "deep",
                json!({"nested": {"deep": {"$secretRef": "db-password"}}}),
                "params.nested.deep",
            ),
            ("toplevel", json!({"$secretRef": "db-password"}), "params"),
        ] {
            let def_id = format!("wf-p1-ref-nested-{suffix}");
            let _ = f.ok(
                "workflow.definition.create",
                def_params(
                    &def_id,
                    "itsm.change.approved",
                    json!({
                        "steps": [{"key": "evaluate_sla", "type": "sla.evaluate", "params": params, "maxAttempts": 3}],
                        "compensation": [],
                    }),
                ),
            );
            let inst = f.ok(
                "workflow.start",
                json!({"sessionId": "tok-alice-admin", "definitionId": def_id, "triggerEventId": format!("evt-p1-ref-nested-{suffix}")}),
            );
            assert_eq!(
                inst["status"], "failed",
                "case {suffix} must fail the instance"
            );
            let inst_id = inst["id"].as_str().unwrap();
            let steps = steps_of_instance(&f.engine.conn, inst_id).unwrap();
            assert_eq!(
                steps[0].error_code.as_deref(),
                Some("PERMISSION_DENIED"),
                "case {suffix} must report VALIDATION_FAILED"
            );
            let reasons: Vec<String> = f
                .engine
                .conn
                .prepare("SELECT reason FROM audit WHERE action = 'workflow.step.failed' AND resource = ?1")
                .unwrap()
                .query_map([inst_id], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            let _ = expected_path;
            assert!(
                reasons.iter().any(|r| r.contains("secret access denied")),
                "case {suffix}: audit reason must carry the generic denial: {reasons:?}"
            );
            assert!(
                !reasons.iter().any(|r| r.contains("db-password")),
                "case {suffix}: audit reason echoed the secret name"
            );
        }
    }

    /// OD-6: normal params still dispatch — a notification.send with
    /// literal recipients completes. (sla.evaluate is NOT used as the
    /// positive control: without a real entity id it fails validation.)
    #[test]
    fn normal_params_still_dispatch_after_secret_refusal() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-p1-ref-clean",
                "itsm.incident.created",
                json!([{"key": "n", "type": "notification.send", "params": {"to": ["alice-admin"]}}]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-p1-ref-clean", "triggerEventId": "evt-p1-ref-clean"}),
        );
        assert_eq!(inst["status"], "completed");
    }

    /// OD-6 + W12 Gate 4: a $secretRef smuggled in via
    /// workflow.start input is now refused at start, before any
    /// instance is persisted (start input is secret-scanned and
    /// $secretRef-refused). This supersedes the earlier
    /// dispatch-time refusal for the input route — the value
    /// never reaches state_json, a step row, or audit. Dispatch
    /// refusal for definition-carried $secretRef remains covered
    /// by secret_reference_refused_at_dispatch_without_echo and
    /// secret_reference_nested_forms_refused_at_dispatch.
    #[test]
    fn secret_reference_injected_via_input_refused_at_dispatch() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-p1-ref-input",
                "itsm.change.approved",
                json!({
                    "steps": [{"key": "evaluate_sla", "type": "sla.evaluate", "params": {"credential": "$input.credential"}, "maxAttempts": 3}],
                    "compensation": [],
                }),
            ),
        );
        let err = f
            .call(
                "workflow.start",
                json!({"sessionId": "tok-alice-admin", "definitionId": "wf-p1-ref-input", "triggerEventId": "evt-p1-ref-input", "input": {"credential": {"$secretRef": "db-password"}}}),
            )
            .unwrap_err();
        assert_eq!(err.code, crate::error::ErrorCode::ValidationFailed);
        assert!(
            err.message.contains("input.credential"),
            "refusal names the field path: {}",
            err.message
        );
        assert!(
            !err.message.contains("db-password"),
            "refusal echoed the secret name"
        );
        let instances: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM workflow_instances WHERE definition_id = 'wf-p1-ref-input'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(instances, 0, "no instance persisted for refused start");
    }

    /// OD-6: compensation runs through the same chokepoint
    /// (run_compensation -> execute_step_action), so a compensation
    /// step carrying a $secretRef is refused too and the
    /// compensation is recorded as partial, never silent.
    #[test]
    fn secret_reference_in_compensation_refused_via_same_chokepoint() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-p1-ref-comp",
                "itsm.change.approved",
                json!({
                    "steps": [{"key": "evaluate_sla", "type": "sla.evaluate", "params": {"credential": {"$secretRef": "db-password"}}, "maxAttempts": 3}],
                    "compensation": [{"key": "undo_notify", "type": "notification.send", "params": {"to": ["alice-admin"], "credential": {"$secretRef": "db-password"}}, "maxAttempts": 1}],
                }),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-p1-ref-comp", "triggerEventId": "evt-p1-ref-comp"}),
        );
        assert_eq!(inst["status"], "failed");
        let inst_id = inst["id"].as_str().unwrap();
        let reasons: Vec<String> = f
            .engine
            .conn
            .prepare(
                "SELECT reason FROM audit WHERE action = 'workflow.compensation' AND resource = ?1",
            )
            .unwrap()
            .query_map([inst_id], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(
            reasons
                .iter()
                .any(|r| r.contains("compensation partial (1 failed step(s))")),
            "compensation must be recorded partial with 1 failed step: {reasons:?}"
        );
        assert!(
            !reasons.iter().any(|r| r.contains("db-password")),
            "compensation audit reason echoed the secret name"
        );
    }

    #[test]
    fn dangling_step_reference_refused() {
        let f = Fixture::new();
        let err = f
            .call(
                "workflow.definition.create",
                def_params(
                    "wf-p1-dangle",
                    "itsm.change.approved",
                    json!({
                        "steps": [
                            {"key": "notify", "type": "notification.send", "params": {"to": ["{{steps.missing_step.output}}"]}, "maxAttempts": 3},
                        ],
                        "compensation": [],
                    }),
                ),
            )
            .unwrap_err();
        assert!(
            err.message.contains("missing_step"),
            "unexpected error: {}",
            err.message
        );
    }

    #[test]
    fn key_rename_rewrites_references() {
        let f = Fixture::new();
        f.ok(
            "workflow.definition.create",
            def_params(
                "wf-p1-rename",
                "itsm.change.approved",
                json!({
                    "steps": [
                        {"key": "check", "type": "sla.evaluate", "params": {"entityType": "incident"}, "maxAttempts": 3},
                        {"key": "notify", "type": "notification.send", "params": {"to": ["{{steps.check.output}}"]}, "maxAttempts": 3},
                    ],
                    "compensation": [],
                }),
            ),
        );
        let out = f.ok(
            "workflow.definition.update",
            json!({
                "sessionId": "tok-alice-admin",
                "id": "wf-p1-rename",
                "expectedVersion": 1,
                "keyRenames": {"check": "check_sla"},
            }),
        );
        assert_eq!(out["version"], json!(2));
        assert_eq!(out["steps"][0]["key"], json!("check_sla"));
        assert_eq!(
            out["steps"][1]["params"]["to"][0],
            json!("{{steps.check_sla.output}}")
        );
        // Renaming a key that does not exist is refused.
        let err = f
            .call(
                "workflow.definition.update",
                json!({
                    "sessionId": "tok-alice-admin",
                    "id": "wf-p1-rename",
                    "expectedVersion": 2,
                    "keyRenames": {"nope": "renamed"},
                }),
            )
            .unwrap_err();
        assert!(
            err.message.contains("unknown step key 'nope'"),
            "unexpected error: {}",
            err.message
        );
    }

    #[test]
    fn definition_update_requires_expected_current_version_and_get_rejects_invalid_version() {
        let f = Fixture::new();
        f.ok(
            "workflow.definition.create",
            def_params(
                "wf-expected",
                "itsm.incident.created",
                json!([{"key": "n", "type": "notification.send", "params": {"to": ["alice-admin"]}}]),
            ),
        );
        // Missing, invalid and stale expectedVersion all refuse —
        // and none of them mints a version.
        for (params, code) in [
            (
                json!({"sessionId": "tok-alice-admin", "id": "wf-expected", "name": "No guard"}),
                crate::error::ErrorCode::ValidationFailed,
            ),
            (
                json!({"sessionId": "tok-alice-admin", "id": "wf-expected", "expectedVersion": "1", "name": "Bad guard"}),
                crate::error::ErrorCode::ValidationFailed,
            ),
            (
                json!({"sessionId": "tok-alice-admin", "id": "wf-expected", "expectedVersion": 0, "name": "Bad guard"}),
                crate::error::ErrorCode::ValidationFailed,
            ),
            (
                json!({"sessionId": "tok-alice-admin", "id": "wf-expected", "expectedVersion": 7, "name": "Stale guard"}),
                crate::error::ErrorCode::Conflict,
            ),
        ] {
            let err = f.call("workflow.definition.update", params).unwrap_err();
            assert_eq!(err.code, code, "unexpected error: {}", err.message);
        }
        let latest = f.ok(
            "workflow.definition.get",
            json!({"sessionId": "tok-alice-admin", "id": "wf-expected"}),
        );
        assert_eq!(latest["version"], 1, "a refused update must not mint a version");
        // The reviewed current version mints exactly one new version.
        let updated = f.ok(
            "workflow.definition.update",
            json!({"sessionId": "tok-alice-admin", "id": "wf-expected", "expectedVersion": 1, "name": "Guarded"}),
        );
        assert_eq!(updated["version"], 2);
        // A present-but-invalid get version refuses instead of
        // returning the latest version.
        for bad in [json!("1"), json!(1.5), json!(0), json!(-1), json!(null), json!(true)] {
            let err = f
                .call(
                    "workflow.definition.get",
                    json!({"sessionId": "tok-alice-admin", "id": "wf-expected", "version": bad}),
                )
                .unwrap_err();
            assert_eq!(
                err.code,
                crate::error::ErrorCode::ValidationFailed,
                "invalid version must be refused, not served as latest: {}",
                err.message
            );
        }
        // Absent still means latest; an explicit valid version is exact.
        let v1 = f.ok(
            "workflow.definition.get",
            json!({"sessionId": "tok-alice-admin", "id": "wf-expected", "version": 1}),
        );
        assert_eq!(v1["version"], 1);
    }

    #[test]
    fn audit_boundary_rejects_secret_and_oversize_reasons() {
        let f = Fixture::new();
        let before: i64 = f
            .engine
            .conn
            .query_row("SELECT COUNT(*) FROM audit", [], |r| r.get(0))
            .unwrap();
        let pem = "-----BEGIN PRIVATE KEY-----\nMIIEvgIBADANBgkqhkiG9w0BAQEFAASC\n-----END PRIVATE KEY-----";
        let _ = f
            .engine
            .audit("alice-admin", "test.action", "res", "success", pem)
            .unwrap_err();
        let after: i64 = f
            .engine
            .conn
            .query_row("SELECT COUNT(*) FROM audit", [], |r| r.get(0))
            .unwrap();
        assert_eq!(before, after, "rejected audit row must not be persisted");
        let long = "x".repeat(5000);
        assert!(f
            .engine
            .audit("alice-admin", "test.action", "res", "success", &long)
            .is_err());
        // A normal audit still writes.
        f.engine
            .audit("alice-admin", "test.action", "res", "success", "ok")
            .unwrap();
        let after2: i64 = f
            .engine
            .conn
            .query_row("SELECT COUNT(*) FROM audit", [], |r| r.get(0))
            .unwrap();
        assert_eq!(after2, before + 1);
    }

    #[test]
    fn relay_submit_step_capability_refused_at_authoring() {
        // Issue #15: the capability rule is enforced at authoring
        // time now (validate_step), not only at dispatch — a workflow
        // can never be saved in a shape dispatch will refuse.
        let f = Fixture::new();
        let err = f
            .call(
                "workflow.definition.create",
                def_params(
                    "wf-no-cap",
                    "itsm.incident.created",
                    json!([{"key": "r", "type": "relay.job.submit", "params": {"changeId": "chg-x"}, "maxAttempts": 1}]),
                ),
            )
            .unwrap_err();
        assert_eq!(err.code, crate::error::ErrorCode::ValidationFailed);
        assert!(
            err.message.contains("capability"),
            "unexpected: {}",
            err.message
        );
        let err = f
            .call(
                "workflow.definition.create",
                def_params(
                    "wf-bad-cap",
                    "itsm.incident.created",
                    json!([{"key": "r", "type": "relay.job.submit", "params": {"changeId": "chg-x", "capability": "config.apply"}, "maxAttempts": 1}]),
                ),
            )
            .unwrap_err();
        assert_eq!(err.code, crate::error::ErrorCode::ValidationFailed);
        assert!(
            err.message.contains("unsupported capability"),
            "unexpected: {}",
            err.message
        );
        // A supported capability saves fine.
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-good-cap",
                "itsm.incident.created",
                json!([{"key": "r", "type": "relay.job.submit", "params": {"changeId": "chg-x", "capability": "config.backup"}, "maxAttempts": 1}]),
            ),
        );
    }

    #[test]
    fn relay_submit_for_workflow_requires_capability() {
        // Issue #15, dispatch side: submit_for_workflow itself still
        // refuses a capability-less step (defence-in-depth for
        // instances pinned to an older definition version, which the
        // authoring rule can no longer produce). The capability check
        // runs before any target resolution, so a bare instance and
        // change id are enough to reach it.
        let f = Fixture::new();
        let inst = WorkflowInstance {
            id: "wf-inst-cap-test".to_string(),
            definition_id: "wf-standard-change-execution".to_string(),
            definition_version: 1,
            status: "running".to_string(),
            trigger_event_id: "evt-cap-test".to_string(),
            correlation_id: None,
            aggregate_type: None,
            aggregate_id: None,
            state_json: "{}".to_string(),
            current_step: None,
            started_by: "alice-admin".to_string(),
            authorized_by: None,
            created_at: "2026-12-04T00:00:00Z".to_string(),
            updated_at: "2026-12-04T00:00:00Z".to_string(),
            completed_at: None,
            interpreter_version: None,
            owner_token: None,
            owner_generation: 0,
            instance_lease_expires_at: None,
            compensation_phase: "not_started".to_string(),
            compensation_position: 0,
        };
        let exec = SessionCtx {
            id: "sess-cap-test".to_string(),
            username: "alice-admin".to_string(),
            roles: vec!["Admin".to_string()],
            permissions: vec!["relay:submit".to_string()],
            mfa_verified: true,
        };
        let err = crate::relay::submit_for_workflow(
            &f.engine,
            &inst,
            "chg-cap-test",
            &json!({}),
            &exec,
            None,
        )
        .unwrap_err();
        assert_eq!(err.code, crate::error::ErrorCode::ValidationFailed);
        assert!(
            err.message.contains("needs a capability"),
            "unexpected: {}",
            err.message
        );
    }

    #[test]
    fn restart_recovery_expires_stale_lease_and_marks_state_check() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-restart",
                "itsm.incident.created",
                json!([{"key": "n", "type": "notification.send", "params": {"to": ["alice-admin"]}, "maxAttempts": 1}, {"key": "w", "type": "wait.signal", "params": {"signalName": "go"}, "maxAttempts": 1}]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-restart", "triggerEventId": "evt-restart-1"}),
        );
        assert_eq!(inst["status"], "waiting");
        // Simulate a crash mid-step: the waiting step's row is left
        // 'running' with an expired lease (as if the engine died
        // between lock and outcome), and the instance back to
        // 'running' so the recovery scan picks it up.
        let inst_id = inst["id"].as_str().unwrap().to_string();
        f.engine
            .conn
            .execute(
                "UPDATE workflow_instances SET status = 'running' WHERE id = ?1",
                sqlparams![inst_id],
            )
            .unwrap();
        f.engine
            .conn
            .execute(
                "UPDATE workflow_steps SET status = 'running', attempt = 1, locked_by = 'system:workflow', lease_expires_at = '2020-01-01T00:00:00Z' WHERE instance_id = ?1 AND step_key = 'w'",
                sqlparams![inst_id],
            )
            .unwrap();
        let resumed = restart_recovery(
            &f.engine.conn,
            &f.engine.instance_id,
            &f.engine.owner_token,
            "startup",
        )
        .unwrap();
        assert_eq!(resumed, vec![inst_id.clone()]);
        let steps = steps_of_instance(&f.engine.conn, &inst_id).unwrap();
        let stuck = steps.iter().find(|s| s.step_key == "w").unwrap();
        assert_eq!(stuck.status, "state-check");
        assert!(stuck.locked_by.is_none());
        // resumed_after_restart was emitted in the same transaction.
        let n: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'molecule.workflow.resumed_after_restart' AND entity_id = ?1",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
        // A second recovery run is a no-op (idempotent).
        let resumed2 = restart_recovery(
            &f.engine.conn,
            &f.engine.instance_id,
            &f.engine.owner_token,
            "startup",
        )
        .unwrap();
        assert!(resumed2.is_empty());
        // advance refuses while a step is in state-check (never a
        // blind re-execute).
        let err = advance_instance(&f.engine, &inst_id).unwrap_err();
        assert!(
            err.message.contains("state-check"),
            "unexpected: {}",
            err.message
        );
        // checkStep retry returns the step to pending; the instance
        // waits again, and the signal then completes it.
        let checked = f.ok(
            "workflow.checkStep",
            json!({"sessionId": "tok-alice-admin", "instanceId": inst_id, "stepKey": "w", "outcome": "retry", "note": "verified no signal was consumed; safe to wait again"}),
        );
        assert_eq!(checked["status"], "waiting");
        let done = f.ok(
            "workflow.signal",
            json!({"sessionId": "tok-alice-admin", "instanceId": inst_id, "name": "go", "payload": {}}),
        );
        assert_eq!(done["status"], "completed");
    }

    #[test]
    fn w4_renewal_never_bumps_generation_and_claim_after_expiry_bumps() {
        // OD-14 (R2): renewal is same-token + live lease only and
        // never bumps; a claim (lease lapsed or absent) always
        // bumps when it commits — including a same-token reclaim
        // after expiry.
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w4-gen",
                "itsm.incident.created",
                json!([{"key": "w", "type": "wait.signal", "params": {"signalName": "go"}}]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w4-gen", "triggerEventId": "evt-w4-gen-1"}),
        );
        assert_eq!(inst["status"], "waiting");
        let inst_id = inst["id"].as_str().unwrap().to_string();
        let gen = |f: &Fixture| -> i64 {
            f.engine
                .conn
                .query_row(
                    "SELECT owner_generation FROM workflow_instances WHERE id = ?1",
                    sqlparams![inst_id],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(
            establish_instance_ownership(&f.engine.conn, &inst_id, &f.engine.owner_token).unwrap(),
            0
        );
        assert_eq!(
            establish_instance_ownership(&f.engine.conn, &inst_id, &f.engine.owner_token).unwrap(),
            0,
            "renewal must never bump the generation"
        );
        assert_eq!(gen(&f), 0);
        // Expire the lease: a same-token reclaim after expiry DOES bump.
        f.engine
            .conn
            .execute(
                "UPDATE workflow_instances SET instance_lease_expires_at = '2020-01-01T00:00:00Z' WHERE id = ?1",
                sqlparams![inst_id],
            )
            .unwrap();
        assert_eq!(
            establish_instance_ownership(&f.engine.conn, &inst_id, &f.engine.owner_token).unwrap(),
            1
        );
        assert_eq!(gen(&f), 1);
        // And a claim by a different engine token bumps again.
        f.engine
            .conn
            .execute(
                "UPDATE workflow_instances SET instance_lease_expires_at = '2020-01-01T00:00:00Z' WHERE id = ?1",
                sqlparams![inst_id],
            )
            .unwrap();
        assert_eq!(
            establish_instance_ownership(&f.engine.conn, &inst_id, "engine-2-token").unwrap(),
            2
        );
        let token: String = f
            .engine
            .conn
            .query_row(
                "SELECT owner_token FROM workflow_instances WHERE id = ?1",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(token, "engine-2-token");
        // A live lease held by another token is refused.
        let err = establish_instance_ownership(&f.engine.conn, &inst_id, &f.engine.owner_token)
            .unwrap_err();
        assert_eq!(err.code, crate::error::ErrorCode::Conflict);
        assert!(
            err.message.contains("INSTANCE_LEASED"),
            "unexpected: {}",
            err.message
        );
    }

    #[test]
    fn w4_fenced_outcome_write_rejected_after_reclaim() {
        // OD-14: after another engine claims the instance (the
        // generation bumped), the old owner's outcome write is
        // refused with STALE_FENCE_REJECTED and the row is
        // unchanged. Recovery — not a direct write — is what then
        // quarantines the stale node.
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w4-fence",
                "itsm.incident.created",
                json!([
                    {"key": "gate", "type": "control.condition", "condition": {"field": "inputs.ok", "op": "==", "value": true},
                     "then": [{"key": "n", "type": "notification.send", "params": {"to": ["alice-admin"]}, "maxAttempts": 1}], "else": []}
                ]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w4-fence", "input": {"ok": true}, "triggerEventId": "evt-w4-fence-1"}),
        );
        let inst_id = inst["id"].as_str().unwrap().to_string();
        let leaf_path = "steps.gate.then.steps.n";
        // The notify leaf completed during start; put it back to
        // `running` under the engine's lock (fence generation 0,
        // lease already expired so recovery can classify it).
        f.engine
            .conn
            .execute(
                "UPDATE workflow_exec_nodes SET status = 'running', attempt = 1, locked_by = ?1, fence_generation = 0, lease_expires_at = '2020-01-01T00:00:00Z' WHERE instance_id = ?2 AND node_path = ?3",
                sqlparams![f.engine.owner_token, inst_id, leaf_path],
            )
            .unwrap();
        // Reclaim the instance with a new token (lease expired
        // first): generation bumps to 1.
        f.engine
            .conn
            .execute(
                "UPDATE workflow_instances SET instance_lease_expires_at = '2020-01-01T00:00:00Z' WHERE id = ?1",
                sqlparams![inst_id],
            )
            .unwrap();
        assert_eq!(
            establish_instance_ownership(&f.engine.conn, &inst_id, "engine-2-token").unwrap(),
            1
        );
        // The old owner can no longer write the outcome.
        let mut node = load_exec_node(&f.engine.conn, &inst_id, leaf_path)
            .unwrap()
            .unwrap();
        node.status = "completed".to_string();
        let err = save_exec_node_fenced(&f.engine.conn, &node, &f.engine.owner_token).unwrap_err();
        assert_eq!(err.code, crate::error::ErrorCode::StaleFenceRejected);
        let node_now = load_exec_node(&f.engine.conn, &inst_id, leaf_path)
            .unwrap()
            .unwrap();
        assert_eq!(
            node_now.status, "running",
            "a rejected fence must not change the row"
        );
        // Recovery (as the new owner) quarantines the stale node
        // instead of writing an outcome for it.
        f.engine
            .conn
            .execute(
                "UPDATE workflow_instances SET status = 'running' WHERE id = ?1",
                sqlparams![inst_id],
            )
            .unwrap();
        let resumed = restart_recovery(
            &f.engine.conn,
            &f.engine.instance_id,
            "engine-2-token",
            "startup",
        )
        .unwrap();
        assert_eq!(resumed, vec![inst_id.clone()]);
        let node_now = load_exec_node(&f.engine.conn, &inst_id, leaf_path)
            .unwrap()
            .unwrap();
        assert_eq!(node_now.status, "state-check");
    }

    #[test]
    fn w4_recovery_classifies_relay_node_uncertain_with_job() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w4-unc",
                "itsm.incident.created",
                json!([
                    {"key": "gate", "type": "control.condition", "condition": {"field": "inputs.ok", "op": "==", "value": true},
                     "then": [
                        {"key": "w", "type": "wait.signal", "params": {"signalName": "go"}},
                        {"key": "r", "type": "relay.job.submit", "params": {"capability": "inventory.collect"}, "maxAttempts": 1}
                     ], "else": []}
                ]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w4-unc", "input": {"ok": true}, "triggerEventId": "evt-w4-unc-1"}),
        );
        assert_eq!(inst["status"], "waiting");
        let inst_id = inst["id"].as_str().unwrap().to_string();
        let relay_path = "steps.gate.then.steps.r";
        let logical_id = "wf-node-w4-unc-1";
        // Seed the crashed relay leaf + its job row (the leaf was
        // never reached — the wait runs first — so the row is
        // inserted directly, as in the stdio test).
        f.engine
            .conn
            .execute(
                "INSERT INTO workflow_exec_nodes(id, instance_id, node_path, parent_path, kind, action_type, step_key, status, attempt, max_attempts, logical_operation_id, locked_by, fence_generation, lease_expires_at, state_version, created_at, updated_at) VALUES (?1, ?2, ?3, 'steps.gate', 'leaf', 'relay.job.submit', 'r', 'running', 1, 1, ?4, ?5, 0, '2020-01-01T00:00:00Z', 1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                sqlparams![format!("wf-node-{logical_id}"), inst_id, relay_path, logical_id, f.engine.owner_token],
            )
            .unwrap();
        f.engine
            .conn
            .execute(
                "INSERT INTO relay_jobs(id, idempotency_key, capability, ci_id, group_id, nonce, expires_at, authorized_by, created_by, status, logical_operation_id, created_at, updated_at) VALUES (?1, ?2, 'inventory.collect', 'ci-w4', 'grp-w4', 'nonce-w4', '2030-01-01T00:00:00Z', 'admin', 'admin', 'dispatched', ?3, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                sqlparams![format!("job-{logical_id}"), format!("idem-{logical_id}"), logical_id],
            )
            .unwrap();
        f.engine
            .conn
            .execute(
                "UPDATE workflow_instances SET instance_lease_expires_at = '2020-01-01T00:00:00Z' WHERE id = ?1",
                sqlparams![inst_id],
            )
            .unwrap();
        let resumed = restart_recovery(
            &f.engine.conn,
            &f.engine.instance_id,
            &f.engine.owner_token,
            "startup",
        )
        .unwrap();
        assert_eq!(resumed, vec![inst_id.clone()]);
        let node = load_exec_node(&f.engine.conn, &inst_id, relay_path)
            .unwrap()
            .unwrap();
        assert_eq!(node.status, "uncertain");
        assert!(node.locked_by.is_none());
        let state: String = f
            .engine
            .conn
            .query_row(
                "SELECT state_json FROM workflow_instances WHERE id = ?1",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        let v: Value = serde_json::from_str(&state).unwrap();
        assert_eq!(v["uncertainNodes"], json!([relay_path]));
        // A second recovery run is a no-op.
        let resumed2 = restart_recovery(
            &f.engine.conn,
            &f.engine.instance_id,
            &f.engine.owner_token,
            "startup",
        )
        .unwrap();
        assert!(resumed2.is_empty());
        // Advance refuses while the node is uncertain — but only
        // once the interpreter actually reaches it: the wait ahead
        // of it resolves first. The signal call itself returns the
        // refusal (the wait's completion is already durable in its
        // own tx), and a direct advance refuses the same way.
        let err = f
            .call(
                "workflow.signal",
                json!({"sessionId": "tok-alice-admin", "instanceId": inst_id, "name": "go", "payload": {}}),
            )
            .unwrap_err();
        assert!(
            err.message.contains("uncertain"),
            "unexpected: {}",
            err.message
        );
        let wait = load_exec_node(&f.engine.conn, &inst_id, "steps.gate.then.steps.w")
            .unwrap()
            .unwrap();
        assert_eq!(
            wait.status, "completed",
            "the signal was consumed before the refusal"
        );
        let err = advance_instance(&f.engine, &inst_id).unwrap_err();
        assert!(
            err.message.contains("uncertain"),
            "unexpected: {}",
            err.message
        );
    }

    #[test]
    fn w4_recovery_limbo_completes_failed_instance() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w4-limbo",
                "itsm.incident.created",
                json!([
                    {"key": "bad", "type": "automation.render", "params": {}, "maxAttempts": 1},
                    {"key": "n2", "type": "notification.send", "params": {"to": ["alice-admin"]}}
                ]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w4-limbo", "triggerEventId": "evt-w4-limbo-1"}),
        );
        assert_eq!(inst["status"], "failed");
        let inst_id = inst["id"].as_str().unwrap().to_string();
        // Reconstruct the crash window (as in the stdio test): the
        // failed-step write committed, but `fail_instance` never
        // ran — remove the `failed` event + audit row it wrote.
        f.engine
            .conn
            .execute(
                "UPDATE workflow_instances SET status = 'running' WHERE id = ?1",
                sqlparams![inst_id],
            )
            .unwrap();
        f.engine
            .conn
            .execute(
                "DELETE FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'molecule.workflow.failed'",
                sqlparams![inst_id],
            )
            .unwrap();
        f.engine
            .conn
            .execute(
                "DELETE FROM audit WHERE resource = ?1 AND action = 'workflow.instance.failed'",
                sqlparams![inst_id],
            )
            .unwrap();
        f.engine
            .conn
            .execute(
                "UPDATE workflow_instances SET instance_lease_expires_at = '2020-01-01T00:00:00Z' WHERE id = ?1",
                sqlparams![inst_id],
            )
            .unwrap();
        let resumed = restart_recovery(
            &f.engine.conn,
            &f.engine.instance_id,
            &f.engine.owner_token,
            "startup",
        )
        .unwrap();
        assert_eq!(resumed, vec![inst_id.clone()]);
        let (status, phase): (String, String) = f
            .engine
            .conn
            .query_row(
                "SELECT status, compensation_phase FROM workflow_instances WHERE id = ?1",
                sqlparams![inst_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(status, "failed");
        assert_eq!(phase, "pending");
        let n: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'molecule.workflow.failed'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "exactly one failed event (the limbo one)");
        let resumed2 = restart_recovery(
            &f.engine.conn,
            &f.engine.instance_id,
            &f.engine.owner_token,
            "startup",
        )
        .unwrap();
        assert!(resumed2.is_empty(), "a second recovery must be a no-op");
    }

    #[test]
    fn w4_recovery_skips_instance_with_live_lease_held_by_another_engine() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w4-skip",
                "itsm.incident.created",
                json!([{"key": "w", "type": "wait.signal", "params": {"signalName": "go"}}]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w4-skip", "triggerEventId": "evt-w4-skip-1"}),
        );
        assert_eq!(inst["status"], "waiting");
        let inst_id = inst["id"].as_str().unwrap().to_string();
        // Crashed step, but the instance is owned by another live
        // engine (foreign token, lease far in the future).
        f.engine
            .conn
            .execute(
                "UPDATE workflow_steps SET status = 'running', attempt = 1, locked_by = 'other-engine', lease_expires_at = '2020-01-01T00:00:00Z' WHERE instance_id = ?1 AND step_key = 'w'",
                sqlparams![inst_id],
            )
            .unwrap();
        f.engine
            .conn
            .execute(
                "UPDATE workflow_instances SET status = 'running', owner_token = 'other-engine', instance_lease_expires_at = '2999-01-01T00:00:00Z' WHERE id = ?1",
                sqlparams![inst_id],
            )
            .unwrap();
        let resumed = restart_recovery(
            &f.engine.conn,
            &f.engine.instance_id,
            &f.engine.owner_token,
            "startup",
        )
        .unwrap();
        assert!(
            resumed.is_empty(),
            "a live lease held by another engine must skip recovery"
        );
        let status: String = f
            .engine
            .conn
            .query_row(
                "SELECT status FROM workflow_steps WHERE instance_id = ?1 AND step_key = 'w'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(status, "running");
        // Once the lease lapses, the next pass claims and recovers it.
        f.engine
            .conn
            .execute(
                "UPDATE workflow_instances SET instance_lease_expires_at = '2020-01-01T00:00:00Z' WHERE id = ?1",
                sqlparams![inst_id],
            )
            .unwrap();
        let resumed = restart_recovery(
            &f.engine.conn,
            &f.engine.instance_id,
            &f.engine.owner_token,
            "startup",
        )
        .unwrap();
        assert_eq!(resumed, vec![inst_id.clone()]);
        let status: String = f
            .engine
            .conn
            .query_row(
                "SELECT status FROM workflow_steps WHERE instance_id = ?1 AND step_key = 'w'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(status, "state-check");
    }

    #[test]
    fn unsupported_actions_refuse_honestly() {
        let f = Fixture::new();
        for (action, key) in [("automation.render", "render"), ("human.task", "task")] {
            let _ = f.ok(
                "workflow.definition.create",
                def_params(
                    &format!("wf-unsup-{key}"),
                    "itsm.incident.created",
                    json!([{"key": key, "type": action, "params": {}, "maxAttempts": 1}]),
                ),
            );
            let inst = f.ok(
                "workflow.start",
                json!({"sessionId": "tok-alice-admin", "definitionId": format!("wf-unsup-{key}"), "triggerEventId": format!("evt-unsup-{key}")}),
            );
            assert_eq!(
                inst["status"], "failed",
                "{action} must fail the instance, not succeed"
            );
            let steps = steps_of_instance(&f.engine.conn, inst["id"].as_str().unwrap()).unwrap();
            assert_eq!(
                steps[0].error_code.as_deref(),
                Some("UNSUPPORTED_CAPABILITY"),
                "{action} must report UNSUPPORTED_CAPABILITY"
            );
        }
    }

    #[test]
    fn outbox_emission_is_atomic_with_rollback() {
        // A workflow event emitted inside a transaction that rolls
        // back must not survive: emit into a savepoint, roll back,
        // and assert the outbox has no such event.
        let f = Fixture::new();
        let inst = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-atomic",
                "itsm.incident.created",
                json!([{"key": "n", "type": "notification.send", "params": {"to": ["alice-admin"]}}]),
            ),
        );
        let _ = inst;
        let before: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE event_type LIKE 'molecule.workflow.%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        f.engine
            .conn
            .execute_batch("SAVEPOINT wf_atomic_test")
            .unwrap();
        let r = (|| -> Result<(), ApiError> {
            let dummy = WorkflowInstance {
                id: "wf-inst-atomic".to_string(),
                definition_id: "wf-atomic".to_string(),
                definition_version: 1,
                status: "running".to_string(),
                trigger_event_id: "evt-atomic".to_string(),
                correlation_id: None,
                aggregate_type: None,
                aggregate_id: None,
                state_json: "{}".to_string(),
                current_step: None,
                started_by: "alice-admin".to_string(),
                authorized_by: None,
                created_at: now_str(),
                updated_at: now_str(),
                completed_at: None,
                interpreter_version: None,
                owner_token: None,
                owner_generation: 0,
                instance_lease_expires_at: None,
                compensation_phase: "not_started".to_string(),
                compensation_position: 0,
            };
            emit_instance_event(
                &f.engine,
                &dummy,
                "molecule.workflow.started",
                json!({"instanceId": "wf-inst-atomic", "definitionId": "wf-atomic", "definitionVersion": 1, "triggerEventId": "evt-atomic", "triggerEventType": "manual", "status": "running"}),
            )?;
            Err(ApiError::validation("deliberate rollback"))
        })();
        assert!(r.is_err());
        f.engine
            .conn
            .execute_batch("ROLLBACK TO SAVEPOINT wf_atomic_test; RELEASE SAVEPOINT wf_atomic_test")
            .unwrap();
        let after: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE event_type LIKE 'molecule.workflow.%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(before, after, "rolled-back workflow event must not survive");
    }

    #[test]
    fn eca_workflow_start_launches_and_unknown_definition_refused() {
        let f = Fixture::new();
        // A definition the ECA rule may launch.
        f.engine
            .conn
            .execute(
                "INSERT INTO workflow_definitions(id, version, name, enabled, trigger_json, steps_json, created_by, created_at) VALUES ('wf-eca-demo', 1, 'ECA demo', 1, ?, ?, 'alice-admin', ?)",
                sqlparams![
                    serde_json::to_string(&json!({"eventType": "itsm.incident.created"})).unwrap(),
                    serde_json::to_string(&json!({"steps": [{"key": "notify", "action": "notification.send", "params": {"recipients": ["bob-operator"], "title": "ECA", "body": "launched"}}]})).unwrap(),
                    now_str()
                ],
            )
            .unwrap();
        let insert_rule = |id: &str, definition_id: &str| {
            f.engine
                .conn
                .execute(
                    "INSERT INTO eca_rules(id, name, version, trigger_event_type, condition_json, actions_json, enabled, created_by, created_at, updated_at) VALUES (?1, ?2, 1, 'itsm.incident.created', '{\"all\":[]}', ?3, 1, 'alice-admin', ?4, ?4)",
                    sqlparams![
                        id,
                        id,
                        serde_json::to_string(&json!([{"type": "workflow.start", "definitionId": definition_id}])).unwrap(),
                        now_str()
                    ],
                )
                .unwrap();
        };
        insert_rule("eca-wf-good", "wf-eca-demo");
        insert_rule("eca-wf-bad", "wf-does-not-exist");
        // A delivered incident.created event for both rules to see.
        f.engine
            .conn
            .execute(
                "INSERT INTO itsm_outbox(event_id, event_type, event_version, occurred_at, producer, source, workspace, schema_id, entity_type, entity_id, aggregate_id, actor_json, correlation_id, causation_id, aggregate_sequence, payload_json, status, attempts, created_at) VALUES ('evt-eca-1', 'itsm.incident.created', 1, ?1, 'molecule-engine', 'molecule', 'default', 'itsm.incident.created/v1', 'incident', 'inc-eca-1', 'inc-eca-1', '{}', 'corr-eca-1', NULL, 1, '{\"number\":\"INC-000099\"}', 'dispatched', 0, ?1)",
                sqlparams![now_str()],
            )
            .unwrap();
        let row = crate::events::load_outbox_row(&f.engine.conn, "evt-eca-1").unwrap();
        crate::events::run_eca_rules(&f.engine, &row).unwrap();

        // The good rule launched exactly one instance, keyed on the
        // triggering event.
        let count: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM workflow_instances WHERE definition_id = 'wf-eca-demo' AND trigger_event_id = 'evt-eca-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "ECA workflow.start must launch the instance");
        // The bad rule recorded a failed action, not a crash: the
        // unknown definition is refused with a clear error.
        let runs: String = f
            .engine
            .conn
            .query_row(
                "SELECT actions_json FROM eca_rule_runs WHERE rule_id = 'eca-wf-bad' ORDER BY created_at DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let runs: Value = serde_json::from_str(&runs).unwrap();
        let action = &runs.as_array().unwrap()[0];
        assert_eq!(action["ok"], false);
        assert!(
            action["detail"]
                .as_str()
                .unwrap()
                .contains("does not exist"),
            "unknown definition refusal must say so: {action}"
        );
        let bad_instances: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM workflow_instances WHERE definition_id = 'wf-does-not-exist'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(bad_instances, 0);
    }

    // ------------------------------------------------------------------
    // W3: retries + idempotency (Gate 2)
    // ------------------------------------------------------------------

    fn w3_relay_step(key: &str, max_attempts: i64) -> Value {
        json!({"key": key, "type": "relay.job.submit", "params": {"capability": "inventory.collect"}, "maxAttempts": max_attempts})
    }

    fn w3_notify_step(key: &str) -> Value {
        json!({"key": key, "type": "notification.send", "params": {"to": ["alice-admin"]}, "maxAttempts": 3})
    }

    #[test]
    fn w3_relay_max_attempts_refused_at_validation() {
        let f = Fixture::new();
        // NB-1 Option B: a Relay step runs at most once.
        let err = f
            .call(
                "workflow.definition.create",
                def_params(
                    "wf-w3-relay-retry",
                    "itsm.incident.created",
                    json!([w3_relay_step("r", 3)]),
                ),
            )
            .unwrap_err();
        assert_eq!(err.code, crate::error::ErrorCode::ValidationFailed);
        assert!(
            err.message.contains("ADAPTER_NOT_RETRYABLE"),
            "unexpected: {}",
            err.message
        );
        // maxAttempts 1 saves fine (top level).
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w3-relay-ok",
                "itsm.incident.created",
                json!([w3_relay_step("r", 1)]),
            ),
        );
    }

    #[test]
    fn w3_relay_in_loop_and_parallel_refused_at_validation() {
        let f = Fixture::new();
        // Relay inside a loop (any depth: nested in a condition).
        let err = f
            .call(
                "workflow.definition.create",
                def_params(
                    "wf-w3-relay-loop",
                    "itsm.incident.created",
                    json!([{"key": "c", "type": "control.condition", "condition": {"field": "inputs.ok", "op": "==", "value": true}, "then": [{"key": "loop1", "type": "control.loop", "items": ["a"], "body": [w3_relay_step("r", 1)]}]}]),
                ),
            )
            .unwrap_err();
        assert!(
            err.message.contains("ADAPTER_NOT_RETRYABLE_IN_LOOP"),
            "unexpected: {}",
            err.message
        );
        // Relay inside a parallel branch.
        let err = f
            .call(
                "workflow.definition.create",
                def_params(
                    "wf-w3-relay-par",
                    "itsm.incident.created",
                    json!([{"key": "par1", "type": "control.parallel", "branches": [{"key": "a", "steps": [w3_relay_step("r", 1)]}]}]),
                ),
            )
            .unwrap_err();
        assert!(
            err.message.contains("ADAPTER_NOT_RETRYABLE_IN_PARALLEL"),
            "unexpected: {}",
            err.message
        );
        // Relay inside a loop in COMPENSATION is refused too (the
        // rule walks the whole definition).
        let err = f
            .call(
                "workflow.definition.create",
                def_params(
                    "wf-w3-relay-comp-loop",
                    "itsm.incident.created",
                    json!({"steps": [w3_notify_step("n")], "compensation": [{"key": "loop1", "type": "control.loop", "items": ["a"], "body": [w3_relay_step("r", 1)]}]}),
                ),
            )
            .unwrap_err();
        assert!(
            err.message.contains("ADAPTER_NOT_RETRYABLE_IN_LOOP"),
            "unexpected: {}",
            err.message
        );
        // NB-1 refuses only Relay in re-execution scopes:
        // notification.send (also "none") inside a loop or a
        // parallel branch SAVES — one effect per item/branch is the
        // intended effect, and re-execution of the same node is
        // stopped by the dispatch refusal (attempt > 1), the
        // non-retryable failure flags, and the 4C attestation.
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w3-notify-loop-ok",
                "itsm.incident.created",
                json!([{"key": "loop1", "type": "control.loop", "items": ["a"], "body": [w3_notify_step("n")]}]),
            ),
        );
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w3-notify-par-ok",
                "itsm.incident.created",
                json!([{"key": "par1", "type": "control.parallel", "branches": [{"key": "a", "steps": [w3_notify_step("n")]}]}]),
            ),
        );
    }

    #[test]
    fn w3_retry_scope_positive_controls() {
        let f = Fixture::new();
        // Non-idempotent actions are fine at top level and inside
        // control.condition (not a re-execution scope).
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w3-ok-cond",
                "itsm.incident.created",
                json!([
                    w3_notify_step("n"),
                    {"key": "c", "type": "control.condition", "condition": {"field": "inputs.ok", "op": "==", "value": true}, "then": [w3_relay_step("r", 1)], "else": []},
                ]),
            ),
        );
        // Local-only actions (itsm.change.*) may run inside a loop:
        // their effects are local transactions (Gate 2 §2.2).
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w3-ok-local-loop",
                "itsm.incident.created",
                json!([{"key": "loop1", "type": "control.loop", "items": ["a"], "body": [{"key": "c", "type": "itsm.change.checkConflicts", "params": {"changeId": "chg-x"}, "maxAttempts": 3}]}]),
            ),
        );
        // Waits may run inside a loop: they park the node and never
        // dispatch an external effect.
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w3-ok-wait-loop",
                "itsm.incident.created",
                json!([{"key": "loop1", "type": "control.loop", "items": ["a"], "body": [{"key": "w", "type": "wait.signal", "params": {"signalName": "go"}, "maxAttempts": 1}]}]),
            ),
        );
    }

    #[test]
    fn w3_dispatch_refusal_rules() {
        let f = Fixture::new();
        let conn = &f.engine.conn;
        // Relay, attempt 2 at top level: refused.
        let r = dispatch_refusal_for(conn, "relay.job.submit", "r", 2, None).unwrap();
        assert_eq!(
            r.as_ref().map(|(c, _)| c.as_str()),
            Some("ADAPTER_NOT_RETRYABLE")
        );
        // Relay, first attempt inside a loop iteration: refused.
        let r = dispatch_refusal_for(
            conn,
            "relay.job.submit",
            "r",
            1,
            Some("steps.loop1.iterations[0].steps.r"),
        )
        .unwrap();
        assert_eq!(
            r.as_ref().map(|(c, _)| c.as_str()),
            Some("ADAPTER_NOT_RETRYABLE_IN_LOOP")
        );
        // notification.send, first attempt inside a parallel branch:
        // allowed — one effect per branch is the intended effect
        // (NB-1 refuses only Relay in re-execution scopes).
        assert!(dispatch_refusal_for(
            conn,
            "notification.send",
            "n",
            1,
            Some("steps.par1.branches.a.steps.n"),
        )
        .unwrap()
        .is_none());
        // notification.send, second attempt inside a loop iteration:
        // refused by the attempt rule (never auto-retried).
        let r = dispatch_refusal_for(
            conn,
            "notification.send",
            "n",
            2,
            Some("steps.loop1.iterations[0].steps.n"),
        )
        .unwrap();
        assert_eq!(
            r.as_ref().map(|(c, _)| c.as_str()),
            Some("ADAPTER_NOT_RETRYABLE")
        );
        // First attempt at top level: no refusal (fast path, no
        // catalogue load needed).
        assert!(
            dispatch_refusal_for(conn, "notification.send", "n", 1, None)
                .unwrap()
                .is_none()
        );
        // Local-only actions are exempt even on retry / in a loop.
        assert!(
            dispatch_refusal_for(conn, "itsm.change.checkConflicts", "c", 2, None)
                .unwrap()
                .is_none()
        );
        assert!(dispatch_refusal_for(
            conn,
            "itsm.change.checkConflicts",
            "c",
            1,
            Some("steps.loop1.iterations[0].steps.c"),
        )
        .unwrap()
        .is_none());
        // Waits are exempt in a loop.
        assert!(dispatch_refusal_for(
            conn,
            "wait.signal",
            "w",
            1,
            Some("steps.loop1.iterations[0].steps.w"),
        )
        .unwrap()
        .is_none());
    }

    #[test]
    fn w3_checkstep_retry_needs_attestation_for_non_idempotent() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w3-attest",
                "itsm.incident.created",
                json!([w3_notify_step("n"), {"key": "w", "type": "wait.signal", "params": {"signalName": "go"}, "maxAttempts": 1}]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w3-attest", "triggerEventId": "evt-w3-attest-1"}),
        );
        assert_eq!(inst["status"], "waiting");
        let inst_id = inst["id"].as_str().unwrap().to_string();
        // Quarantine the notification step as state-check (as if the
        // engine had crashed mid-send).
        f.engine
            .conn
            .execute(
                "UPDATE workflow_steps SET status = 'state-check' WHERE instance_id = ?1 AND step_key = 'n'",
                sqlparams![inst_id],
            )
            .unwrap();
        // Retry with no note: refused — a notification.send retry
        // needs the operator's attestation (4C).
        let err = f
            .call(
                "workflow.checkStep",
                json!({"sessionId": "tok-alice-admin", "instanceId": inst_id, "stepKey": "n", "outcome": "retry", "note": ""}),
            )
            .unwrap_err();
        assert!(
            err.message.contains("attestation"),
            "unexpected: {}",
            err.message
        );
        // Retry with the attestation: accepted; the step runs again
        // (attempt 2, completed) and the instance stays on the
        // waiting step. (The instance row still reads "running"
        // here: the flat path returns early at the already-waiting
        // step without re-marking it — pre-existing behaviour, not
        // W3's concern.)
        let checked = f.ok(
            "workflow.checkStep",
            json!({"sessionId": "tok-alice-admin", "instanceId": inst_id, "stepKey": "n", "outcome": "retry", "note": "verified the notification was not delivered; safe to retry"}),
        );
        assert_eq!(checked["status"], "running");
        let (status, attempt): (String, i64) = f
            .engine
            .conn
            .query_row(
                "SELECT status, attempt FROM workflow_steps WHERE instance_id = ?1 AND step_key = 'n'",
                sqlparams![inst_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(status, "completed");
        assert_eq!(
            attempt, 1,
            "the attested retry re-executed the step (checkStep resets attempt to 0, so the re-run is attempt 1)"
        );
        // A wait step needs no attestation: it never dispatched an
        // external effect.
        f.engine
            .conn
            .execute(
                "UPDATE workflow_steps SET status = 'state-check' WHERE instance_id = ?1 AND step_key = 'w'",
                sqlparams![inst_id],
            )
            .unwrap();
        let checked = f.ok(
            "workflow.checkStep",
            json!({"sessionId": "tok-alice-admin", "instanceId": inst_id, "stepKey": "w", "outcome": "retry", "note": ""}),
        );
        assert_eq!(checked["status"], "waiting");
    }

    #[test]
    fn w3_checkstep_retry_needs_attestation_for_relay() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w3-attest-relay",
                "itsm.incident.created",
                json!([{"key": "w", "type": "wait.signal", "params": {"signalName": "go"}, "maxAttempts": 1}, w3_relay_step("r", 1)]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w3-attest-relay", "triggerEventId": "evt-w3-attest-relay-1"}),
        );
        assert_eq!(inst["status"], "waiting");
        let inst_id = inst["id"].as_str().unwrap().to_string();
        // The Relay step never ran (the wait is first); insert its
        // row as state-check, as if it had been quarantined.
        f.engine
            .conn
            .execute(
                "INSERT INTO workflow_steps(id, instance_id, step_key, status, attempt, max_attempts) VALUES (?1, ?2, 'r', 'state-check', 1, 1)",
                sqlparams![format!("wf-step-w3-relay-{}", inst_id), inst_id],
            )
            .unwrap();
        // Retry with no note: refused (Relay declares "none", 4C).
        let err = f
            .call(
                "workflow.checkStep",
                json!({"sessionId": "tok-alice-admin", "instanceId": inst_id, "stepKey": "r", "outcome": "retry", "note": ""}),
            )
            .unwrap_err();
        assert!(
            err.message.contains("attestation"),
            "unexpected: {}",
            err.message
        );
        // Retry with the attestation: accepted; the step returns to
        // pending with attempt reset (the wait still gates it, so it
        // does not execute yet).
        let checked = f.ok(
            "workflow.checkStep",
            json!({"sessionId": "tok-alice-admin", "instanceId": inst_id, "stepKey": "r", "outcome": "retry", "note": "checked the device directly; the job never landed, safe to retry"}),
        );
        assert_eq!(checked["status"], "waiting");
        let (status, attempt): (String, i64) = f
            .engine
            .conn
            .query_row(
                "SELECT status, attempt FROM workflow_steps WHERE instance_id = ?1 AND step_key = 'r'",
                sqlparams![inst_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(status, "pending");
        assert_eq!(attempt, 0);
    }

    #[test]
    fn w3_legacy_relay_definition_dispatch_refused_on_retry() {
        // A definition saved BEFORE W3 (Relay maxAttempts 3) cannot
        // be created through the save path any more — but an instance
        // pinned to one must still be safe: the dispatch refusal is
        // the backstop. Craft the legacy rows directly.
        let f = Fixture::new();
        f.engine
            .conn
            .execute(
                "INSERT INTO workflow_definitions(id, version, name, enabled, trigger_json, steps_json, created_by, created_at) VALUES ('wf-w3-legacy-relay', 1, 'Legacy relay', 1, '{\"eventType\":\"itsm.incident.created\",\"condition\":null}', '{\"steps\":[{\"key\":\"r\",\"type\":\"relay.job.submit\",\"params\":{\"capability\":\"inventory.collect\"},\"maxAttempts\":3}],\"compensation\":[]}', 'w3-test', '2026-12-05T00:00:00Z')",
                [],
            )
            .unwrap();
        f.engine
            .conn
            .execute(
                "INSERT INTO workflow_instances(id, definition_id, definition_version, status, trigger_event_id, correlation_id, aggregate_type, aggregate_id, state_json, current_step, started_by, authorized_by, created_at, updated_at, completed_at) VALUES ('wf-inst-w3-legacy', 'wf-w3-legacy-relay', 1, 'running', 'evt-w3-legacy', NULL, NULL, NULL, '{}', NULL, 'alice-admin', NULL, '2026-12-05T00:00:00Z', '2026-12-05T00:00:00Z', NULL)",
                [],
            )
            .unwrap();
        f.engine
            .conn
            .execute(
                "INSERT INTO workflow_steps(id, instance_id, step_key, status, attempt, max_attempts, next_attempt_at) VALUES ('wf-step-w3-legacy', 'wf-inst-w3-legacy', 'r', 'failed', 1, 3, '2020-01-01T00:00:00Z')",
                [],
            )
            .unwrap();
        let out = f.ok(
            "workflow.advance",
            json!({"sessionId": "tok-alice-admin", "instanceId": "wf-inst-w3-legacy"}),
        );
        assert_eq!(out["status"], "failed");
        let code: Option<String> = f
            .engine
            .conn
            .query_row(
                "SELECT error_code FROM workflow_steps WHERE instance_id = 'wf-inst-w3-legacy' AND step_key = 'r'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(code.as_deref(), Some("ADAPTER_NOT_RETRYABLE"));
        // The Relay job was never dispatched on the refused attempt.
        let jobs: i64 = f
            .engine
            .conn
            .query_row("SELECT COUNT(*) FROM relay_jobs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(jobs, 0);
    }

    #[test]
    fn w3_flat_running_step_not_duplicated() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w3-flat-run",
                "itsm.incident.created",
                json!([w3_notify_step("n"), {"key": "w", "type": "wait.signal", "params": {"signalName": "go"}, "maxAttempts": 1}]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w3-flat-run", "triggerEventId": "evt-w3-flat-run-1"}),
        );
        assert_eq!(inst["status"], "waiting");
        let inst_id = inst["id"].as_str().unwrap().to_string();
        let started_before: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'molecule.workflow.step_started' AND entity_id = ?1",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(started_before, 2);
        // Simulate a concurrent executor holding the wait step: the
        // row is 'running' with a live lease.
        f.engine
            .conn
            .execute(
                "UPDATE workflow_steps SET status = 'running', lease_expires_at = '2999-01-01T00:00:00Z' WHERE instance_id = ?1 AND step_key = 'w'",
                sqlparams![inst_id],
            )
            .unwrap();
        let out = f.ok(
            "workflow.advance",
            json!({"sessionId": "tok-alice-admin", "instanceId": inst_id}),
        );
        assert_eq!(out["status"], "waiting");
        let (status, attempt): (String, i64) = f
            .engine
            .conn
            .query_row(
                "SELECT status, attempt FROM workflow_steps WHERE instance_id = ?1 AND step_key = 'w'",
                sqlparams![inst_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(status, "running");
        assert_eq!(attempt, 1, "the in-progress step must not start again");
        let started_after: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'molecule.workflow.step_started' AND entity_id = ?1",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(started_after, 2, "no duplicate execution started");
        // An expired lease is fail-closed, never a blind re-execute.
        f.engine
            .conn
            .execute(
                "UPDATE workflow_steps SET status = 'running', lease_expires_at = '2020-01-01T00:00:00Z' WHERE instance_id = ?1 AND step_key = 'w'",
                sqlparams![inst_id],
            )
            .unwrap();
        let err = f
            .call(
                "workflow.advance",
                json!({"sessionId": "tok-alice-admin", "instanceId": inst_id}),
            )
            .unwrap_err();
        assert!(
            err.message.contains("expired lease"),
            "unexpected: {}",
            err.message
        );
    }

    #[test]
    fn w3_flat_completed_step_not_reexecuted() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w3-flat-done",
                "itsm.incident.created",
                json!([w3_notify_step("n"), {"key": "w", "type": "wait.signal", "params": {"signalName": "go"}, "maxAttempts": 1}]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w3-flat-done", "triggerEventId": "evt-w3-flat-done-1"}),
        );
        assert_eq!(inst["status"], "waiting");
        let inst_id = inst["id"].as_str().unwrap().to_string();
        let count_notified: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'itsm.notification.sent' AND entity_id = ?1",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count_notified, 1);
        let out = f.ok(
            "workflow.advance",
            json!({"sessionId": "tok-alice-admin", "instanceId": inst_id}),
        );
        assert_eq!(out["status"], "waiting");
        let count_after: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'itsm.notification.sent' AND entity_id = ?1",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count_after, 1, "the completed step must not send again");
        let attempt: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT attempt FROM workflow_steps WHERE instance_id = ?1 AND step_key = 'n'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(attempt, 1);
    }

    /// W5 (OD-12): per-step "completed compensation steps never
    /// re-run" proof. Seed a FAILED instance with phase `running`
    /// and a `completed` comp-1 node row (as if a first compensation
    /// run completed comp-1 and then crashed), then re-invoke the
    /// compensation run: comp-1 must NOT re-execute (no second
    /// step_started, its logical operation id unchanged) and comp-2
    /// must run exactly once. The K7 kill test proves the
    /// whole-run shape (crash mid-compensation, no second run);
    /// this proves the per-step resume.
    #[test]
    fn w5_compensation_resume_skips_completed_steps() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w5-resume",
                "itsm.incident.created",
                json!({
                    "steps": [{"key": "bad", "type": "automation.render", "params": {}, "maxAttempts": 1}],
                    "compensation": [
                        {"key": "comp-1", "type": "notification.send", "params": {"to": ["alice-admin"], "title": "comp 1", "body": "Compensation step 1."}},
                        {"key": "comp-2", "type": "notification.send", "params": {"to": ["alice-admin"], "title": "comp 2", "body": "Compensation step 2."}},
                    ],
                }),
            ),
        );
        // Seed a failed instance (phase `running`) directly — the
        // real start path would run compensation to completion, and
        // a crash point would hang this in-process test.
        let inst_id = format!("wf-inst-w5-resume-{}", crypto::new_uuid());
        let now = now_str();
        f.engine
            .conn
            .execute(
                "INSERT INTO workflow_instances(id, definition_id, definition_version, status, trigger_event_id, correlation_id, aggregate_type, aggregate_id, state_json, current_step, started_by, authorized_by, created_at, updated_at, completed_at, owner_token, instance_lease_expires_at, compensation_phase, compensation_position) VALUES (?1, 'wf-w5-resume', 1, 'failed', 'evt-w5-resume', NULL, NULL, NULL, '{\"input\":{},\"triggerEvent\":null,\"stepResults\":{},\"delegation\":null,\"uncertainSteps\":[],\"chainDepth\":0}', NULL, 'alice-admin', NULL, ?2, ?2, NULL, ?3, ?4, 'running', 0)",
                sqlparams![inst_id, now, f.engine.owner_token, instance_lease_until()],
            )
            .unwrap();
        // Seed comp-1 as already completed by the first run (with
        // its logical operation id and output, but NO step_started
        // / step_compensated events — those belong to the first run,
        // which this seed stands in for).
        let comp1_logical = format!("wf-node:{inst_id}:compensation.comp-1");
        let mut row = ensure_exec_node(
            &f.engine.conn,
            &inst_id,
            "compensation.comp-1",
            Some(""),
            "leaf",
            Some("notification.send"),
            Some("comp-1"),
            3,
        )
        .unwrap();
        row.status = "completed".to_string();
        row.attempt = 1;
        row.logical_operation_id = Some(comp1_logical.clone());
        row.output_ref = Some("\"sent\"".to_string());
        save_exec_node(&f.engine.conn, &row).unwrap();
        // Load the compensation tree from the definition and resume.
        let def = load_definition_version(&f.engine.conn, "wf-w5-resume", 1).unwrap();
        let (_, comp) = parse_steps_json(&def.steps_json).unwrap();
        let inst = load_instance(&f.engine.conn, &inst_id).unwrap();
        run_compensation(&f.engine, &inst, &comp);
        // comp-1 untouched: still completed, same logical id, and
        // no step_started / step_compensated event for it in this run.
        let row1 = load_exec_node(&f.engine.conn, &inst_id, "compensation.comp-1")
            .unwrap()
            .unwrap();
        assert_eq!(row1.status, "completed");
        assert_eq!(
            row1.logical_operation_id.as_deref(),
            Some(comp1_logical.as_str())
        );
        assert_eq!(row1.attempt, 1, "comp-1 must not re-execute");
        // comp-2 ran exactly once.
        let row2 = load_exec_node(&f.engine.conn, &inst_id, "compensation.comp-2")
            .unwrap()
            .unwrap();
        assert_eq!(row2.status, "completed");
        assert_eq!(row2.attempt, 1);
        let count = |event: &str, key: &str| -> i64 {
            f.engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = ?2 AND payload_json LIKE ?3",
                    sqlparams![inst_id, event, format!("%\"stepKey\":\"{key}\"%")],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(
            count("molecule.workflow.step_started", "comp-1"),
            0,
            "comp-1 must not re-execute"
        );
        assert_eq!(count("molecule.workflow.step_started", "comp-2"), 1);
        assert_eq!(
            count("molecule.workflow.step_compensated", "comp-1"),
            0,
            "no duplicate step_compensated for comp-1"
        );
        assert_eq!(count("molecule.workflow.step_compensated", "comp-2"), 1);
        let sent: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'itsm.notification.sent'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            sent, 1,
            "only comp-2's notification may be sent in the resume"
        );
        // The run finished: phase completed, position past the end,
        // and compensation.started was NOT re-emitted (it marks
        // that compensation began for this instance, once).
        let inst = load_instance(&f.engine.conn, &inst_id).unwrap();
        assert_eq!(inst.compensation_phase, "completed");
        assert_eq!(inst.compensation_position, 2);
        let started: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'molecule.workflow.compensation.started'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(started, 0, "a resume does not re-emit compensation.started");
        let completed: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'molecule.workflow.compensation.completed'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(completed, 1);
    }

    /// W5 (OD-12): an unresolved FORWARD node (uncertain) at
    /// failure sets `needs_intervention` and compensation waits —
    /// even though the definition has a non-empty compensation list.
    #[test]
    fn w5_fail_instance_needs_intervention_when_unresolved_forward_node() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w5-ni",
                "itsm.incident.created",
                json!({
                    "steps": [
                        {"key": "wait-go", "type": "wait.signal", "params": {"signalName": "go"}},
                        {"key": "bad", "type": "automation.render", "params": {}, "maxAttempts": 1},
                    ],
                    "compensation": [
                        {"key": "comp-1", "type": "notification.send", "params": {"to": ["alice-admin"], "title": "comp 1", "body": "Compensation step 1."}},
                    ],
                }),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w5-ni", "triggerEventId": "evt-w5-ni-1"}),
        );
        assert_eq!(inst["status"], "waiting");
        let inst_id = inst["id"].as_str().unwrap().to_string();
        // Seed an uncertain forward node for a step the run has not
        // reached (as if a crash left a relay dispatch unrecorded).
        let mut row = ensure_exec_node(
            &f.engine.conn,
            &inst_id,
            "steps.bad",
            Some(""),
            "leaf",
            Some("automation.render"),
            Some("bad"),
            1,
        )
        .unwrap();
        row.status = "uncertain".to_string();
        row.attempt = 1;
        row.logical_operation_id = Some(format!("wf-node:{inst_id}:steps.bad"));
        save_exec_node(&f.engine.conn, &row).unwrap();
        let inst = load_instance(&f.engine.conn, &inst_id).unwrap();
        fail_instance(&f.engine, &inst, "STEP_FAILED", "test failure");
        let inst = load_instance(&f.engine.conn, &inst_id).unwrap();
        assert_eq!(inst.status, "failed");
        assert_eq!(inst.compensation_phase, "needs_intervention");
        // No compensation ran: no compensation node rows, no
        // compensation.started event, no notification sent.
        let comp_rows: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path LIKE 'compensation.%'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(comp_rows, 0, "compensation must wait for resolution");
        let started: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'molecule.workflow.compensation.started'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(started, 0);
        let sent: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'itsm.notification.sent'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sent, 0);
        // The failed event carries the phase.
        let failed_payload: String = f
            .engine
            .conn
            .query_row(
                "SELECT payload_json FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'molecule.workflow.failed'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        let payload: Value = serde_json::from_str(&failed_payload).unwrap();
        assert_eq!(payload["compensationPhase"], "needs_intervention");
    }

    /// W5 (OD-12): a definition that cannot be loaded or parsed at
    /// fail time is NOT a silent empty compensation (the old
    /// `parse_steps_json(...).unwrap_or_default()` is withdrawn):
    /// the phase is `failed` and the reason names
    /// DEFINITION_UNAVAILABLE.
    #[test]
    fn w5_fail_instance_definition_unavailable_phase_failed() {
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w5-corrupt",
                "itsm.incident.created",
                json!({
                    "steps": [
                        {"key": "wait-go", "type": "wait.signal", "params": {"signalName": "go"}},
                    ],
                    "compensation": [
                        {"key": "comp-1", "type": "notification.send", "params": {"to": ["alice-admin"], "title": "comp 1", "body": "Compensation step 1."}},
                    ],
                }),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w5-corrupt", "triggerEventId": "evt-w5-corrupt-1"}),
        );
        assert_eq!(inst["status"], "waiting");
        let inst_id = inst["id"].as_str().unwrap().to_string();
        // Corrupt the stored definition directly (definitions are
        // immutable through the API once instances exist, so this
        // is a defence-in-depth path, not a normal save).
        f.engine
            .conn
            .execute(
                "UPDATE workflow_definitions SET steps_json = 'not json{{{' WHERE id = 'wf-w5-corrupt'",
                [],
            )
            .unwrap();
        let inst = load_instance(&f.engine.conn, &inst_id).unwrap();
        fail_instance(&f.engine, &inst, "STEP_FAILED", "test failure");
        let inst = load_instance(&f.engine.conn, &inst_id).unwrap();
        assert_eq!(inst.status, "failed");
        assert_eq!(inst.compensation_phase, "failed");
        // No compensation ran.
        let comp_rows: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path LIKE 'compensation.%'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(comp_rows, 0);
        let failed_payload: String = f
            .engine
            .conn
            .query_row(
                "SELECT payload_json FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'molecule.workflow.failed'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        let payload: Value = serde_json::from_str(&failed_payload).unwrap();
        assert_eq!(payload["compensationPhase"], "failed");
        assert_eq!(payload["compensationError"], "DEFINITION_UNAVAILABLE");
    }

    // --- Automation Studio Phase 2 W9 (issue #26, Gate 4) ---

    /// Minimal interpreter context for the conformance fixture: the
    /// trigger event is the fixture case's context, everything else
    /// is empty. The fixture only exercises `trigger.*` paths.
    fn w9_test_ctx(trigger_event: Value) -> InterpCtx {
        InterpCtx {
            instance_id: "wf-inst-w9-fixture".to_string(),
            definition_id: "wf-def-w9-fixture".to_string(),
            definition_version: 1,
            input: json!({}),
            trigger_event,
            step_outputs: std::collections::HashMap::new(),
            loop_outputs: std::collections::HashMap::new(),
            parallel_outputs: std::collections::HashMap::new(),
            vars: std::collections::HashMap::new(),
            current_items: std::collections::HashMap::new(),
            executed_leaves: 0,
            executed_steps_base: 0,
            compensation: false,
        }
    }

    /// Rewrite event-envelope field paths to workflow `trigger.*`
    /// paths, recursing into `all`/`any`/`not`. The fixture stores
    /// shared cases once, in event form; this is the harness's
    /// translation for the workflow side.
    fn w9_prefix_trigger_fields(cond: &Value) -> Value {
        let Some(obj) = cond.as_object() else {
            return cond.clone();
        };
        if let Some(all) = obj.get("all").and_then(|v| v.as_array()) {
            return json!({"all": all.iter().map(w9_prefix_trigger_fields).collect::<Vec<_>>()});
        }
        if let Some(any) = obj.get("any").and_then(|v| v.as_array()) {
            return json!({"any": any.iter().map(w9_prefix_trigger_fields).collect::<Vec<_>>()});
        }
        if let Some(not) = obj.get("not") {
            return json!({"not": w9_prefix_trigger_fields(not)});
        }
        let mut out = cond.clone();
        if let Some(field) = obj.get("field").and_then(|v| v.as_str()) {
            out["field"] = json!(format!("trigger.{field}"));
        }
        out
    }

    #[test]
    fn w9_expression_conformance_fixture() {
        let raw = include_str!("../fixtures/expression_conformance_v1.json");
        let fixture: Value = serde_json::from_str(raw).expect("conformance fixture parses as JSON");
        assert_eq!(fixture["version"], json!(1));
        // Shared section: both evaluators must agree with the
        // reference expectation (the fixture is generated against
        // events::eval_condition, G4-OD-2). The workflow run is
        // repeated to prove determinism.
        let shared = fixture["shared"].as_array().unwrap();
        assert!(
            shared.len() >= 70,
            "shared section shrank unexpectedly: {}",
            shared.len()
        );
        for case in shared {
            let id = case["id"].as_str().unwrap();
            let expected = case["expected"].as_bool().unwrap();
            let got_events = crate::events::eval_condition(&case["condition"], &case["context"]);
            assert_eq!(
                got_events, expected,
                "events::eval_condition disagrees with fixture {id} — the fixture is generated against the reference, so update the fixture, not the reference"
            );
            let wf_cond = w9_prefix_trigger_fields(&case["condition"]);
            let ctx = w9_test_ctx(case["context"].clone());
            let got_wf = workflow_eval_condition(&wf_cond, &ctx)
                .unwrap_or_else(|e| panic!("workflow evaluator failed on shared case {id}: {e}"));
            assert_eq!(
                got_wf, expected,
                "workflow evaluator disagrees with fixture {id}"
            );
            let ctx2 = w9_test_ctx(case["context"].clone());
            let again =
                workflow_eval_condition(&wf_cond, &ctx2).expect("determinism rerun must not fail");
            assert_eq!(
                again, got_wf,
                "workflow evaluator is non-deterministic on {id}"
            );
        }
        // Divergences: the documented missing-path difference
        // (events evaluates against Null; workflow fails with
        // CONDITION_EVAL_FAILED). Both sides are pinned.
        for case in fixture["divergences"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let ev = case["events_expected"].as_bool().unwrap();
            assert_eq!(
                crate::events::eval_condition(&case["condition"], &case["context"]),
                ev,
                "divergence {id}: events side moved"
            );
            let wf_cond = w9_prefix_trigger_fields(&case["condition"]);
            let ctx = w9_test_ctx(case["context"].clone());
            let err = workflow_eval_condition(&wf_cond, &ctx).expect_err(&format!(
                "divergence {id}: workflow evaluator must fail a missing field"
            ));
            assert!(
                err.message
                    .contains(case["workflow_expected"].as_str().unwrap()),
                "divergence {id}: workflow error does not name the expected failure: {}",
                err.message
            );
        }
        // Workflow-only section: specified behaviour of the 7 new v1
        // operators (no events counterpart).
        for case in fixture["workflow_only"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let expected = case["expected"].as_bool().unwrap();
            let ctx = w9_test_ctx(case["context"].clone());
            let got = workflow_eval_condition(&case["condition"], &ctx)
                .unwrap_or_else(|e| panic!("workflow-only case {id} failed: {e}"));
            assert_eq!(got, expected, "workflow-only case {id}");
        }
        // Unsupported section: validation refuses matches/changed,
        // and the evaluator never returns true for them.
        for case in fixture["unsupported"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let err = validate_workflow_condition(&case["condition"], "w9-fixture").unwrap_err();
            assert!(
                err.message
                    .contains(case["expected_error_contains"].as_str().unwrap()),
                "unsupported {id}: refusal does not name the deferral: {}",
                err.message
            );
            let ctx = w9_test_ctx(
                json!({"event_type": "molecule.test.event", "payload": {"summary": "network outage", "severity": "high"}}),
            );
            assert!(
                !workflow_eval_condition(&case["condition"], &ctx).unwrap_or(false),
                "unsupported {id}: evaluator must never return true"
            );
        }
    }

    #[test]
    fn w9_validate_workflow_condition_limits_and_deferrals() {
        // The 7 new v1 operators are accepted.
        for (op, value) in [
            ("not_in", json!(["a"])),
            ("missing", json!(null)),
            ("is_empty", json!(null)),
            ("is_true", json!(null)),
            ("is_false", json!(null)),
            ("starts_with", json!("drn-")),
            ("ends_with", json!("-01")),
        ] {
            let mut cond = json!({"field": "trigger.payload.x", "op": op});
            if !value.is_null() {
                cond["value"] = value;
            }
            assert!(
                validate_workflow_condition(&cond, "w9-new-op").is_ok(),
                "new operator {op} must validate: {cond}"
            );
        }
        // matches / changed are refused with a distinct deferral
        // message naming v1.1 (G4-OD-1 / G4-OD-3).
        let err = validate_workflow_condition(
            &json!({"field": "trigger.payload.s", "op": "matches", "value": "^a"}),
            "w9-matches",
        )
        .unwrap_err();
        assert!(err.message.contains("v1.1"), "matches: {}", err.message);
        assert!(err.message.contains("G4-OD-1"), "matches: {}", err.message);
        let err = validate_workflow_condition(
            &json!({"field": "trigger.payload.s", "op": "changed"}),
            "w9-changed",
        )
        .unwrap_err();
        assert!(err.message.contains("v1.1"), "changed: {}", err.message);
        assert!(err.message.contains("G4-OD-3"), "changed: {}", err.message);
        // in / not_in need an array value.
        let err = validate_workflow_condition(
            &json!({"field": "trigger.payload.s", "op": "not_in", "value": "a"}),
            "w9-notin",
        )
        .unwrap_err();
        assert!(err.message.contains("array"), "not_in: {}", err.message);
        // exists / missing take an optional boolean value only.
        let err = validate_workflow_condition(
            &json!({"field": "trigger.payload.s", "op": "missing", "value": "yes"}),
            "w9-missing",
        )
        .unwrap_err();
        assert!(err.message.contains("boolean"), "missing: {}", err.message);
        // Size boundary: exactly 4,000 serialized characters passes,
        // 4,001 fails with EXPRESSION_TOO_LARGE (Gate 4 §3.5).
        let base = json!({"field": "trigger.payload.note", "op": "==", "value": ""});
        let base_len = serde_json::to_string(&base).unwrap().len();
        let pad = "x".repeat(MAX_EXPRESSION_CHARS - base_len);
        let cond = json!({"field": "trigger.payload.note", "op": "==", "value": pad});
        assert_eq!(
            serde_json::to_string(&cond).unwrap().len(),
            MAX_EXPRESSION_CHARS
        );
        assert!(
            validate_workflow_condition(&cond, "w9-size").is_ok(),
            "exactly {MAX_EXPRESSION_CHARS} chars must pass"
        );
        let pad = "x".repeat(MAX_EXPRESSION_CHARS - base_len + 1);
        let cond = json!({"field": "trigger.payload.note", "op": "==", "value": pad});
        let err = validate_workflow_condition(&cond, "w9-size").unwrap_err();
        assert!(
            err.message.contains("EXPRESSION_TOO_LARGE"),
            "size: {}",
            err.message
        );
        // Depth boundary: 11 `not` levels around a leaf is depth 12
        // (passes); 12 `not` levels is depth 13 (EXPRESSION_TOO_DEEP).
        fn nest_not(cond: Value, n: usize) -> Value {
            let mut c = cond;
            for _ in 0..n {
                c = json!({"not": c});
            }
            c
        }
        let leaf = json!({"field": "trigger.payload.x", "op": "==", "value": 1});
        assert!(validate_workflow_condition(&nest_not(leaf.clone(), 11), "w9-depth").is_ok());
        assert_eq!(condition_depth(&nest_not(leaf.clone(), 11)), 12);
        let err = validate_workflow_condition(&nest_not(leaf, 12), "w9-depth").unwrap_err();
        assert!(
            err.message.contains("EXPRESSION_TOO_DEEP"),
            "depth: {}",
            err.message
        );
    }

    #[test]
    fn w9_workflow_eval_condition_depth_guard() {
        // Runtime re-check (defence in depth): a condition deeper
        // than the cap fails evaluation even when it bypasses
        // validation (e.g. a legacy-saved definition).
        fn nest_not(cond: Value, n: usize) -> Value {
            let mut c = cond;
            for _ in 0..n {
                c = json!({"not": c});
            }
            c
        }
        let leaf = json!({"field": "trigger.payload.x", "op": "==", "value": 1});
        let ctx = w9_test_ctx(json!({"event_type": "molecule.test.event", "payload": {"x": 1}}));
        assert!(
            !workflow_eval_condition(&nest_not(leaf.clone(), 11), &ctx).unwrap(),
            "11 nots around (x == 1): not(true) eleven times is false"
        );
        let err = workflow_eval_condition(&nest_not(leaf, 12), &ctx).unwrap_err();
        assert!(
            err.message.contains("CONDITION_EVAL_FAILED"),
            "depth guard: {}",
            err.message
        );
    }

    #[test]
    fn w9_invalid_paths_never_panic() {
        // Gate 4 A5: malformed paths resolve to `missing`, never a
        // panic and never an error escaping the evaluator as a crash.
        // A comparison on an invalid path fails evaluation
        // (CONDITION_EVAL_FAILED); `missing` is true for it; the
        // event evaluator evaluates it against Null (false).
        let event = json!({"event_type": "molecule.test.event", "payload": {"severity": "high", "tags": ["a"]}});
        let ctx = w9_test_ctx(event.clone());
        let long_segment = format!("trigger.payload.{}", "x".repeat(200));
        let fields: Vec<String> = vec![
            "".to_string(),
            ".".to_string(),
            "..".to_string(),
            "...".to_string(),
            "trigger.".to_string(),
            "trigger..severity".to_string(),
            "trigger.../../../etc/passwd".to_string(),
            "trigger.9lives.output".to_string(),
            "trigger.payload.".to_string(),
            long_segment,
            "trigger.payload.émoji".to_string(),
            "steps.../../../etc/passwd".to_string(),
            "trigger.payload.severity..x".to_string(),
        ];
        for field in &fields {
            let cond = json!({"field": field, "op": "missing"});
            assert!(
                workflow_eval_condition(&cond, &ctx).unwrap(),
                "missing must be true for invalid path {field:?}"
            );
            let cond = json!({"field": field, "op": "==", "value": "high"});
            assert!(
                workflow_eval_condition(&cond, &ctx).is_err(),
                "comparison on invalid path {field:?} must fail, not panic"
            );
            // The event evaluator never panics either; an invalid
            // path resolves to Null, so the comparison is false.
            let ev_field = field.strip_prefix("trigger.").unwrap_or(field);
            let cond = json!({"field": ev_field, "op": "==", "value": "high"});
            assert!(
                !crate::events::eval_condition(&cond, &event),
                "events evaluator must return false for invalid path {field:?}"
            );
        }
    }

    #[test]
    fn w9_secret_ref_in_branch_condition_refused_at_dispatch() {
        // Gate 4 A3: the sanctioned reference form SAVES (the
        // save-time scan allows it) but dispatch refuses it — the
        // instance fails, the condition node carries
        // UNRESOLVED_SECRET_REFERENCE, and the reference name appears
        // nowhere in the outbox or audit rows (A4).
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w9-cond-ref",
                "itsm.incident.created",
                json!([
                    {"key": "gate", "type": "control.condition",
                     "condition": {"field": "inputs.ok", "op": "==", "value": {"$secretRef": "db-password"}},
                     "then": [{"key": "n", "type": "notification.send", "params": {"to": ["alice-admin"]}, "maxAttempts": 1}], "else": []}
                ]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w9-cond-ref", "input": {"ok": true}, "triggerEventId": "evt-w9-cond-ref-1"}),
        );
        assert_eq!(inst["status"], "failed");
        let inst_id = inst["id"].as_str().unwrap().to_string();
        let row = load_exec_node(&f.engine.conn, &inst_id, "steps.gate")
            .unwrap()
            .expect("condition node row");
        assert_eq!(row.status, "failed");
        assert_eq!(
            row.error_code.as_deref(),
            Some("UNRESOLVED_SECRET_REFERENCE")
        );
        // Neither branch ran.
        assert!(
            load_exec_node(&f.engine.conn, &inst_id, "steps.gate.then.steps.n")
                .unwrap()
                .is_none()
        );
        // A4: the reference name is in none of the emitted or
        // audited surfaces.
        let leaks: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE payload_json LIKE '%db-password%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(leaks, 0, "reference name leaked into the outbox");
        let audit_leaks: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM audit WHERE reason LIKE '%db-password%' OR resource LIKE '%db-password%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(audit_leaks, 0, "reference name leaked into audit");
    }

    #[test]
    fn w9_secret_ref_in_loop_items_refused_at_dispatch() {
        // Gate 4 A3, loop placement: a $secretRef in the literal
        // loop items is refused at dispatch, never materialised
        // into iterations.
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w9-loop-ref",
                "itsm.incident.created",
                json!([
                    {"key": "loop1", "type": "control.loop",
                     "items": [{"$secretRef": "db-password"}],
                     "body": [{"key": "n", "type": "notification.send", "params": {"to": ["alice-admin"]}, "maxAttempts": 1}]}
                ]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w9-loop-ref", "input": {}, "triggerEventId": "evt-w9-loop-ref-1"}),
        );
        assert_eq!(inst["status"], "failed");
        let inst_id = inst["id"].as_str().unwrap().to_string();
        let row = load_exec_node(&f.engine.conn, &inst_id, "steps.loop1")
            .unwrap()
            .expect("loop node row");
        assert_eq!(row.status, "failed");
        assert_eq!(
            row.error_code.as_deref(),
            Some("UNRESOLVED_SECRET_REFERENCE")
        );
        // No iteration was materialised.
        let items: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM workflow_loop_items WHERE instance_id = ?1",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(items, 0, "refused loop must materialise no items");
    }

    #[test]
    fn w9_new_operators_drive_branches_end_to_end() {
        // The new v1 operators work through the real advance path:
        // starts_with takes the `then` branch; missing on an absent
        // input takes the `then` branch.
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w9-new-ops",
                "itsm.incident.created",
                json!([
                    {"key": "gate", "type": "control.condition",
                     "condition": {"field": "inputs.name", "op": "starts_with", "value": "drn-"},
                     "then": [{"key": "n", "type": "notification.send", "params": {"to": ["alice-admin"]}, "maxAttempts": 1}], "else": []},
                    {"key": "gate2", "type": "control.condition",
                     "condition": {"field": "inputs.absent", "op": "missing"},
                     "then": [{"key": "m", "type": "notification.send", "params": {"to": ["alice-admin"]}, "maxAttempts": 1}], "else": []}
                ]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w9-new-ops", "input": {"name": "drn-fgt-01"}, "triggerEventId": "evt-w9-new-ops-1"}),
        );
        assert_eq!(inst["status"], "completed");
        let inst_id = inst["id"].as_str().unwrap().to_string();
        let then_node = load_exec_node(&f.engine.conn, &inst_id, "steps.gate.then.steps.n")
            .unwrap()
            .expect("starts_with then-branch leaf");
        assert_eq!(then_node.status, "completed");
        let missing_node = load_exec_node(&f.engine.conn, &inst_id, "steps.gate2.then.steps.m")
            .unwrap()
            .expect("missing then-branch leaf");
        assert_eq!(missing_node.status, "completed");
    }

    #[test]
    fn w9_catalogue_v3_lists_v1_operators() {
        // Catalogue v3 (migration v28): 18 expression operators —
        // the 9 shared, the 7 new v1 operators, and matches/changed
        // listed supported:false (deferred to v1.1, G4-OD-1/G4-OD-3).
        let f = Fixture::new();
        let out = f.ok(
            "workflow.catalog.get",
            json!({"sessionId": "tok-alice-admin"}),
        );
        // Current catalogue is v4 (verify loop); the v3 operator
        // set is carried forward unchanged.
        assert_eq!(out["format"], json!("molecule-catalogue/8"));
        assert_eq!(out["catalogueVersion"], json!(8));
        let ops = out["expressionOperators"].as_array().unwrap();
        assert_eq!(ops.len(), 18);
        for sym in [
            "not_in",
            "missing",
            "is_empty",
            "is_true",
            "is_false",
            "starts_with",
            "ends_with",
        ] {
            let entry = ops
                .iter()
                .find(|o| o["symbol"].as_str() == Some(sym))
                .unwrap_or_else(|| panic!("catalogue is missing new operator {sym}"));
            assert!(
                entry
                    .get("supported")
                    .is_none_or(|v| v.as_bool() == Some(true)),
                "new operator {sym} must be listed supported: {entry}"
            );
        }
        for sym in ["matches", "changed"] {
            let entry = ops
                .iter()
                .find(|o| o["symbol"].as_str() == Some(sym))
                .unwrap_or_else(|| panic!("catalogue is missing deferred operator {sym}"));
            assert_eq!(
                entry["supported"],
                json!(false),
                "deferred operator {sym} must be listed supported:false"
            );
        }
    }

    // -----------------------------------------------------------------
    // W10 (Limits): plan §6 + OD-13 payload caps.
    // -----------------------------------------------------------------

    fn w10_set_var_step(key: &str, name: &str, value: Value) -> Value {
        json!({"key": key, "type": "control.set_variable",
               "params": {"name": name, "value": value}})
    }

    fn w10_executed_steps(f: &Fixture, inst_id: &str) -> i64 {
        persisted_executed_steps(&f.engine.conn, inst_id).unwrap()
    }

    fn w10_failed_event_count(f: &Fixture, error_code: &str) -> i64 {
        f.engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'molecule.workflow.failed' AND payload_json LIKE ?1",
                sqlparams![format!("%{error_code}%")],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[test]
    fn w10_executed_step_cap_stops_instance_compensation_still_runs() {
        // The 5,000-executed-steps cap: real completions increment
        // the persisted counter; at the cap the next leaf is
        // refused and the instance fails durably with the limit
        // recorded — and compensation still runs (exempt from the
        // check, still counted).
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w10-cap",
                "itsm.incident.created",
                json!({
                    "steps": [
                        {"key": "loop1", "type": "control.loop", "count": 1000,
                         "body": [w10_set_var_step("n", "n", json!(1))]}
                    ],
                    "compensation": [w10_set_var_step("undo", "undone", json!(true))],
                }),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w10-cap", "input": {}, "triggerEventId": "evt-w10-cap-1"}),
        );
        let inst_id = inst["id"].as_str().unwrap().to_string();
        assert_eq!(inst["status"], "running", "start advance is guard-bounded");
        // Real completions incremented the persisted counter, and
        // it agrees with the completed leaf rows.
        let completed_before: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM workflow_exec_nodes WHERE instance_id = ?1 AND kind = 'set_variable' AND status = 'completed' AND node_path LIKE 'steps.%'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            completed_before > 0,
            "some iterations completed in the start advance"
        );
        assert_eq!(
            w10_executed_steps(&f, &inst_id),
            completed_before,
            "persisted counter tracks real completions"
        );
        // Seed the durable counter to one below the cap (the state
        // a long-running instance would be in), then advance: one
        // more leaf completes, the next is refused.
        f.engine
            .conn
            .execute(
                "UPDATE workflow_instances SET executed_steps = 4999 WHERE id = ?1",
                sqlparams![inst_id],
            )
            .unwrap();
        let out = f.ok(
            "workflow.advance",
            json!({"sessionId": "tok-alice-admin", "instanceId": inst_id}),
        );
        assert_eq!(out["status"], "failed");
        assert_eq!(
            w10_failed_event_count(&f, "EXECUTED_STEP_LIMIT_EXCEEDED"),
            1
        );
        let completed_after: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM workflow_exec_nodes WHERE instance_id = ?1 AND kind = 'set_variable' AND status = 'completed' AND node_path LIKE 'steps.%'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            completed_after,
            completed_before + 1,
            "exactly one more leaf executed before the cap refused the next"
        );
        // Compensation ran despite the counter being at the cap,
        // and its completion incremented the counter past it
        // (4999 + 1 forward + 1 compensation = 5001).
        let undone: Option<String> = f
            .engine
            .conn
            .query_row(
                "SELECT value_json FROM workflow_variables WHERE instance_id = ?1 AND name = 'undone'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .optional()
            .unwrap();
        assert_eq!(undone.as_deref(), Some("true"), "compensation still ran");
        assert_eq!(w10_executed_steps(&f, &inst_id), 5001);
    }

    #[test]
    fn w10_executed_step_cap_legacy_flat_path() {
        // The cap also binds the legacy flat path (no control
        // steps): a signal completes the waiting leaf (counted),
        // then the next step is refused at the cap.
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w10-flat",
                "itsm.incident.created",
                json!([
                    {"key": "w", "type": "wait.signal", "params": {"signalName": "go"}, "maxAttempts": 1},
                    {"key": "n1", "type": "notification.send", "params": {"to": ["alice-admin"]}, "maxAttempts": 1},
                    {"key": "n2", "type": "notification.send", "params": {"to": ["alice-admin"]}, "maxAttempts": 1}
                ]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w10-flat", "input": {}, "triggerEventId": "evt-w10-flat-1"}),
        );
        let inst_id = inst["id"].as_str().unwrap().to_string();
        assert_eq!(inst["status"], "waiting");
        assert_eq!(
            w10_executed_steps(&f, &inst_id),
            0,
            "a waiting leaf has not completed"
        );
        f.engine
            .conn
            .execute(
                "UPDATE workflow_instances SET executed_steps = 4999 WHERE id = ?1",
                sqlparams![inst_id],
            )
            .unwrap();
        let out = f.ok(
            "workflow.signal",
            json!({"sessionId": "tok-alice-admin", "instanceId": inst_id, "name": "go", "payload": {}}),
        );
        assert_eq!(out["status"], "failed");
        assert_eq!(
            w10_failed_event_count(&f, "EXECUTED_STEP_LIMIT_EXCEEDED"),
            1
        );
        assert_eq!(
            w10_executed_steps(&f, &inst_id),
            5000,
            "the signal completion was the 5,000th executed step"
        );
        let n1_completed: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM workflow_steps WHERE instance_id = ?1 AND step_key = 'n1' AND status = 'completed'",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n1_completed, 0, "the refused step never executed");
    }

    #[test]
    fn w10_input_cap_refuses_oversize_start() {
        // OD-13: input ≤ 64 KiB serialized. At the cap accepted;
        // one byte over refused at start, no instance created.
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w10-input",
                "itsm.incident.created",
                json!([w10_set_var_step("a", "a", json!(1))]),
            ),
        );
        // {"pad":"..."} serializes to 10 + pad bytes.
        let at_cap = "x".repeat(MAX_INSTANCE_INPUT_BYTES - 10);
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w10-input",
                   "input": {"pad": at_cap}, "triggerEventId": "evt-w10-input-1"}),
        );
        assert_eq!(inst["status"], "completed");
        let over_cap = "x".repeat(MAX_INSTANCE_INPUT_BYTES - 9);
        let err = f
            .call(
                "workflow.start",
                json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w10-input",
                       "input": {"pad": over_cap}, "triggerEventId": "evt-w10-input-2"}),
            )
            .unwrap_err();
        assert!(
            err.message.contains("64 KiB"),
            "refusal names the limit: {}",
            err.message
        );
        let instances: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM workflow_instances WHERE definition_id = 'wf-w10-input'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(instances, 1, "the refused start created no instance");
    }

    #[test]
    fn w10_envelope_overflow_archived_delegation_capped() {
        // OD-13 at the write_instance_inputs choke point: an
        // oversized trigger envelope is archived content-addressed
        // (inputs row keeps hash + ref, never a truncated copy);
        // delegation > 16 KiB refuses; at-cap values pass.
        let f = Fixture::new();
        let big_envelope = json!({"pad": "x".repeat(70_000)});
        let big_str = big_envelope.to_string();
        assert!(big_str.len() > MAX_TRIGGER_ENVELOPE_BYTES);
        write_instance_inputs(
            &f.engine.conn,
            "wf-inst-w10-env-1",
            &json!({}),
            Some("evt-w10-env-1"),
            Some(&big_envelope),
            "wf-def-x",
            1,
            1,
            "alice-admin",
            None,
            None,
            0,
        )
        .unwrap();
        let hash = crypto::sha256_hex(&big_str);
        let (inline, reference): (Option<String>, Option<String>) = f
            .engine
            .conn
            .query_row(
                "SELECT trigger_envelope_json, trigger_envelope_ref FROM workflow_instance_inputs WHERE instance_id = 'wf-inst-w10-env-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(inline.is_none(), "oversized envelope is not stored inline");
        assert_eq!(reference.as_deref(), Some(hash.as_str()));
        let archived: String = f
            .engine
            .conn
            .query_row(
                "SELECT envelope_json FROM workflow_trigger_archive WHERE envelope_hash = ?1",
                sqlparams![hash],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(archived, big_str, "archive holds the full envelope");
        // A small envelope stays inline with no archive row.
        let small_envelope = json!({"eventType": "itsm.incident.created"});
        write_instance_inputs(
            &f.engine.conn,
            "wf-inst-w10-env-2",
            &json!({}),
            Some("evt-w10-env-2"),
            Some(&small_envelope),
            "wf-def-x",
            1,
            1,
            "alice-admin",
            None,
            None,
            0,
        )
        .unwrap();
        let (inline, reference): (Option<String>, Option<String>) = f
            .engine
            .conn
            .query_row(
                "SELECT trigger_envelope_json, trigger_envelope_ref FROM workflow_instance_inputs WHERE instance_id = 'wf-inst-w10-env-2'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(inline.as_deref(), Some(small_envelope.to_string().as_str()));
        assert!(reference.is_none());
        // Delegation: over the cap refused, at the cap accepted.
        let over = json!({"pad": "x".repeat(MAX_DELEGATION_BYTES - 9)});
        let err = write_instance_inputs(
            &f.engine.conn,
            "wf-inst-w10-env-3",
            &json!({}),
            None,
            None,
            "wf-def-x",
            1,
            1,
            "alice-admin",
            None,
            Some(&over),
            0,
        )
        .unwrap_err();
        assert!(err.message.contains("16 KiB"), "{}", err.message);
        let at_cap = json!({"pad": "x".repeat(MAX_DELEGATION_BYTES - 10)});
        write_instance_inputs(
            &f.engine.conn,
            "wf-inst-w10-env-4",
            &json!({}),
            None,
            None,
            "wf-def-x",
            1,
            1,
            "alice-admin",
            None,
            Some(&at_cap),
            0,
        )
        .unwrap();
    }

    #[test]
    fn w10_variable_value_cap() {
        // OD-13: a single variable value ≤ 4 KiB serialized. At
        // the cap stored; one byte over fails the instance
        // durably and stores nothing.
        let f = Fixture::new();
        // A string value serializes with quotes: len + 2.
        let at_cap = "x".repeat(MAX_VARIABLE_VALUE_BYTES - 2);
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w10-var-ok",
                "itsm.incident.created",
                json!([w10_set_var_step("s", "big", json!(at_cap))]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w10-var-ok", "input": {}, "triggerEventId": "evt-w10-var-1"}),
        );
        assert_eq!(inst["status"], "completed");
        let stored_len: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT LENGTH(CAST(value_json AS BLOB)) FROM workflow_variables WHERE name = 'big'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored_len, MAX_VARIABLE_VALUE_BYTES as i64);
        let over_cap = "x".repeat(MAX_VARIABLE_VALUE_BYTES - 1);
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w10-var-over",
                "itsm.incident.created",
                json!([w10_set_var_step("s", "big2", json!(over_cap))]),
            ),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w10-var-over", "input": {}, "triggerEventId": "evt-w10-var-2"}),
        );
        assert_eq!(inst["status"], "failed");
        assert_eq!(w10_failed_event_count(&f, "VARIABLE_LIMIT_EXCEEDED"), 1);
        let stored: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM workflow_variables WHERE name = 'big2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, 0, "the oversized value was never stored");
    }

    #[test]
    fn w10_variables_total_cap() {
        // OD-13: variables total ≤ 64 KiB per instance. Sixteen
        // 4 KiB values exactly fill it; the seventeenth is refused
        // and the instance fails durably.
        let f = Fixture::new();
        let value = "x".repeat(MAX_VARIABLE_VALUE_BYTES - 2);
        let steps: Vec<Value> = (0..17)
            .map(|i| w10_set_var_step(&format!("s{i}"), &format!("v{i}"), json!(value)))
            .collect();
        let _ = f.ok(
            "workflow.definition.create",
            def_params("wf-w10-vars-total", "itsm.incident.created", json!(steps)),
        );
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w10-vars-total", "input": {}, "triggerEventId": "evt-w10-vars-1"}),
        );
        let inst_id = inst["id"].as_str().unwrap().to_string();
        assert_eq!(inst["status"], "failed");
        assert_eq!(w10_failed_event_count(&f, "VARIABLE_LIMIT_EXCEEDED"), 1);
        let stored: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM workflow_variables WHERE instance_id = ?1",
                sqlparams![inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, 16, "exactly the at-cap variables were stored");
        assert_eq!(w10_executed_steps(&f, &inst_id), 16);
    }

    #[test]
    fn w10_output_detail_truncated_and_secret_rejected() {
        // OD-13 + Gate 4: a leaf detail is truncated to 4,000
        // chars before persistence; a secret-shaped detail is
        // refused (OUTPUT_REJECTED) and never persisted or emitted.
        let f = Fixture::new();
        let steps = json!([
            w10_set_var_step("a", "a", json!(1)),
            {"key": "w", "type": "wait.signal", "params": {"signalName": "{{inputs.sig}}"}, "maxAttempts": 1}
        ]);
        let _ = f.ok(
            "workflow.definition.create",
            def_params("wf-w10-output", "itsm.incident.created", steps),
        );
        // Truncation: detail "waiting for signal '<5000 x>'" is
        // 5,022 chars; the persisted output_ref is 4,000.
        let inst = f.ok(
            "workflow.start",
            json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w10-output",
                   "input": {"sig": "x".repeat(5000)}, "triggerEventId": "evt-w10-out-1"}),
        );
        let inst_id = inst["id"].as_str().unwrap().to_string();
        assert_eq!(inst["status"], "waiting");
        let row = load_exec_node(&f.engine.conn, &inst_id, "steps.w")
            .unwrap()
            .expect("wait node row");
        let output = row.output_ref.expect("waiting detail persisted");
        assert_eq!(output.chars().count(), MAX_OUTPUT_DETAIL_CHARS);
        assert_eq!(
            w10_executed_steps(&f, &inst_id),
            1,
            "only the set_variable completed"
        );
        let secret_sig = "AKIAIOSFODNN7EXAMPLE";
        // Secret-shaped detail: W12 Gate 4 start-input scan now
        // refuses a secret-shaped signal name at workflow.start,
        // before any instance/output exists — superseding the
        // earlier OUTPUT_REJECTED route for input-carried values.
        // The output-preparation refusal itself (for details
        // produced internally) is asserted directly below.
        let err = f
            .call(
                "workflow.start",
                json!({"sessionId": "tok-alice-admin", "definitionId": "wf-w10-output",
                       "input": {"sig": secret_sig}, "triggerEventId": "evt-w10-out-2"}),
            )
            .unwrap_err();
        assert_eq!(err.code, crate::error::ErrorCode::ValidationFailed);
        assert!(
            err.message.contains("input.sig"),
            "refusal names the field path: {}",
            err.message
        );
        assert!(
            !err.message.contains(secret_sig),
            "refusal echoed the secret-shaped value"
        );
        let leaked: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE payload_json LIKE '%' || ?1 || '%'",
                sqlparams![secret_sig],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(leaked, 0, "the secret never reached an event payload");
        // Internal detail path: prepare_output_detail still
        // refuses secret-shaped details (OUTPUT_REJECTED at the
        // call site) and truncates before scanning.
        let refusal =
            prepare_output_detail(&format!("waiting for signal '{secret_sig}'"), "w").unwrap_err();
        assert!(
            refusal.contains("steps.w.output") && !refusal.contains(secret_sig),
            "output refusal names field path only: {refusal}"
        );
    }

    #[test]
    fn w10_definition_step_count_cap() {
        // Plan §6: 500 definition steps. At the cap accepted, one
        // over refused at validation.
        let f = Fixture::new();
        let steps = |n: usize| -> Value {
            json!((0..n)
                .map(|i| w10_set_var_step(&format!("s{i}"), "n", json!(1)))
                .collect::<Vec<_>>())
        };
        let _ = f.ok(
            "workflow.definition.create",
            def_params("wf-w10-steps-500", "itsm.incident.created", steps(500)),
        );
        let err = f
            .call(
                "workflow.definition.create",
                def_params("wf-w10-steps-501", "itsm.incident.created", steps(501)),
            )
            .unwrap_err();
        assert!(err.message.contains("500"), "{}", err.message);
    }

    #[test]
    fn w10_definition_nesting_depth_cap() {
        // Plan §6: nesting depth 12. The cap counts step levels
        // (top-level steps are level 1): eleven nested conditions
        // around a leaf put the leaf at level 12 and are accepted;
        // twelve nested conditions put it at level 13 and are
        // refused at validation.
        fn nest(depth: usize) -> Value {
            let then = if depth == 1 {
                json!([w10_set_var_step("leaf", "n", json!(1))])
            } else {
                json!([nest(depth - 1)])
            };
            json!({"key": format!("c{depth}"), "type": "control.condition",
                   "condition": {"field": "inputs.ok", "op": "==", "value": true},
                   "then": then, "else": []})
        }
        let f = Fixture::new();
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w10-depth-ok",
                "itsm.incident.created",
                json!([nest(12)]),
            ),
        );
        let err = f
            .call(
                "workflow.definition.create",
                def_params(
                    "wf-w10-depth-over",
                    "itsm.incident.created",
                    json!([nest(13)]),
                ),
            )
            .unwrap_err();
        assert!(err.message.contains("depth"), "{}", err.message);
    }

    #[test]
    fn w10_definition_loop_and_branch_caps() {
        // Plan §6: 1,000 loop iterations (count and literal
        // items), 8 parallel branches per node.
        let f = Fixture::new();
        let loop_step = |extra: Value| -> Value {
            let mut step = json!({"key": "loop1", "type": "control.loop",
                                  "body": [w10_set_var_step("n", "n", json!(1))]});
            step.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            json!([step])
        };
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w10-loop-1000",
                "itsm.incident.created",
                loop_step(json!({"count": 1000})),
            ),
        );
        let err = f
            .call(
                "workflow.definition.create",
                def_params(
                    "wf-w10-loop-1001",
                    "itsm.incident.created",
                    loop_step(json!({"count": 1001})),
                ),
            )
            .unwrap_err();
        assert!(err.message.contains("1000"), "{}", err.message);
        let items = |n: usize| json!({"items": (0..n).map(|i| json!(i)).collect::<Vec<_>>()});
        let _ = f.ok(
            "workflow.definition.create",
            def_params(
                "wf-w10-items-1000",
                "itsm.incident.created",
                loop_step(items(1000)),
            ),
        );
        let err = f
            .call(
                "workflow.definition.create",
                def_params(
                    "wf-w10-items-1001",
                    "itsm.incident.created",
                    loop_step(items(1001)),
                ),
            )
            .unwrap_err();
        assert!(err.message.contains("1000"), "{}", err.message);
        let parallel = |n: usize| -> Value {
            json!([{"key": "par", "type": "control.parallel",
                    "branches": (0..n).map(|i| json!({"key": format!("b{i}"),
                        "steps": [w10_set_var_step(&format!("s{i}"), "n", json!(1))]})).collect::<Vec<_>>()}])
        };
        let _ = f.ok(
            "workflow.definition.create",
            def_params("wf-w10-branches-8", "itsm.incident.created", parallel(8)),
        );
        let err = f
            .call(
                "workflow.definition.create",
                def_params("wf-w10-branches-9", "itsm.incident.created", parallel(9)),
            )
            .unwrap_err();
        assert!(err.message.contains('8'), "{}", err.message);
    }

    #[test]
    fn w10_definition_size_and_attempts_caps() {
        // Plan §6: 256 KiB definition (measured on the serialized
        // steps value at validate_steps); maxAttempts 1..=10.
        let sized = |total: usize| -> Value {
            let probe = json!([w10_set_var_step("s", "big", json!(""))]);
            let base = probe.to_string().len();
            json!([w10_set_var_step(
                "s",
                "big",
                json!("x".repeat(total - base))
            )])
        };
        assert_eq!(
            sized(MAX_DEFINITION_BYTES).to_string().len(),
            MAX_DEFINITION_BYTES
        );
        validate_steps(&sized(MAX_DEFINITION_BYTES), false).unwrap();
        let err = validate_steps(&sized(MAX_DEFINITION_BYTES + 1), false).unwrap_err();
        assert!(err.message.contains("size limit"), "{}", err.message);
        let f = Fixture::new();
        let notify = |attempts: i64| -> Value {
            json!([{"key": "n", "type": "notification.send",
                    "params": {"to": ["alice-admin"]}, "maxAttempts": attempts}])
        };
        let _ = f.ok(
            "workflow.definition.create",
            def_params("wf-w10-attempts-10", "itsm.incident.created", notify(10)),
        );
        for (id, attempts) in [("wf-w10-attempts-11", 11), ("wf-w10-attempts-0", 0)] {
            let err = f
                .call(
                    "workflow.definition.create",
                    def_params(id, "itsm.incident.created", notify(attempts)),
                )
                .unwrap_err();
            assert!(
                err.message.contains("maxAttempts") || err.message.contains("attempt"),
                "{attempts}: {}",
                err.message
            );
        }
    }

    // --- Verify loop (#22/#1, D-V3/U4) checks steps ---

    #[test]
    fn checks_actions_supported_and_never_list_unchanged() {
        assert_eq!(SUPPORTED_ACTION_TYPES.len(), 15);
        assert!(is_supported_action_type("checks.precheck.run"));
        assert!(is_supported_action_type("checks.verify.run"));
        // The NEVER list is unchanged: itsm.change.verify stays on
        // it, and the new checks actions are not on it.
        assert!(is_never_action_type("itsm.change.verify"));
        assert!(!is_never_action_type("checks.precheck.run"));
        assert!(!is_never_action_type("checks.verify.run"));
        assert!(WORKFLOW_PERMISSIONS.contains(&"checks:read"));
        assert!(!WORKFLOW_PERMISSIONS.contains(&"checks:manage"));
        assert!(!WORKFLOW_PERMISSIONS.contains(&"checks:publish"));
    }

    #[test]
    fn checks_step_params_whitelist_refuses_verdict_writes() {
        let ok = json!({"packId": "pack-1", "packVersion": 2, "parameters": {},
                        "targetCiIds": ["ci-1"], "changeId": "chg-1",
                        "mode": "change-linked"});
        validate_checks_step_params("v", CHECKS_VERIFY_RUN, &ok).unwrap();
        for bad in [
            json!({"packId": "p", "targetCiIds": ["ci-1"], "verdict": "pass"}),
            json!({"packId": "p", "targetCiIds": ["ci-1"], "verificationState": "verified"}),
            json!({"packId": "p", "targetCiIds": ["ci-1"], "checkFinalVerdict": "pass"}),
            json!({"packId": "p", "targetCiIds": ["ci-1"], "results": []}),
        ] {
            let err = validate_checks_step_params("v", CHECKS_VERIFY_RUN, &bad).unwrap_err();
            assert!(
                err.message.contains("workflow.checks.request-and-observe"),
                "{}",
                err.message
            );
        }
        // Missing pack / targets, bad mode shapes.
        assert!(validate_checks_step_params(
            "v",
            CHECKS_VERIFY_RUN,
            &json!({"targetCiIds": ["ci-1"]})
        )
        .is_err());
        assert!(
            validate_checks_step_params("v", CHECKS_VERIFY_RUN, &json!({"packId": "p"})).is_err()
        );
        assert!(validate_checks_step_params(
            "v",
            CHECKS_VERIFY_RUN,
            &json!({"packId": "p", "targetCiIds": ["ci-1"], "mode": "device-health", "changeId": "c"})
        )
        .is_err());
        assert!(validate_checks_step_params(
            "pre",
            CHECKS_PRECHECK_RUN,
            &json!({"packId": "p", "targetCiIds": ["ci-1"], "mode": "change-linked"})
        )
        .is_err());
    }

    #[test]
    fn checks_verify_step_before_apply_refused() {
        let steps = json!([
            {"key": "verify", "type": "checks.verify.run",
             "params": {"packId": "p", "targetCiIds": ["ci-1"], "mode": "change-linked", "changeId": "chg-1"}},
            {"key": "apply", "type": "relay.job.submit",
             "params": {"capability": "config.fetch", "changeId": "chg-1"}, "maxAttempts": 1},
        ]);
        let err = validate_steps(&steps, false).unwrap_err();
        assert!(
            err.message.contains("before the apply step"),
            "{}",
            err.message
        );
        // After apply: fine. No identifiable apply step: not judged.
        let steps = json!([
            {"key": "apply", "type": "relay.job.submit",
             "params": {"capability": "config.fetch", "changeId": "chg-1"}, "maxAttempts": 1},
            {"key": "verify", "type": "checks.verify.run",
             "params": {"packId": "p", "targetCiIds": ["ci-1"], "mode": "change-linked", "changeId": "chg-1"}},
        ]);
        validate_steps(&steps, false).unwrap();
    }

    #[test]
    fn checks_outcome_pending_soak_waits_never_passes() {
        // Immediate PASS + pending soak -> Waiting with poll cursor.
        let value = json!({"runId": "run-1", "verdict": "pass",
                           "finalVerdict": null, "pendingSoak": true,
                           "state": "pending-soak"});
        match checks_run_outcome(
            CHECKS_VERIFY_RUN,
            &value,
            Some("chg-1"),
            Some("change-linked"),
            30,
        ) {
            StepOutcome::Waiting { kind, detail } => {
                assert_eq!(kind, "checks-run");
                assert_eq!(checks_detail_token(&detail, "runId").unwrap(), "run-1");
                assert_eq!(checks_detail_token(&detail, "changeId").unwrap(), "chg-1");
                assert_eq!(checks_detail_token(&detail, "pollSeconds").unwrap(), "30");
            }
            _ => panic!("pending soak must wait, never complete on the immediate verdict"),
        }
        // Final pass completes; final fail/unevaluated fail closed.
        let value = json!({"runId": "run-1", "verdict": "pass", "finalVerdict": "pass",
                           "pendingSoak": false, "state": "completed"});
        assert!(matches!(
            checks_run_outcome(
                CHECKS_VERIFY_RUN,
                &value,
                Some("chg-1"),
                Some("change-linked"),
                30
            ),
            StepOutcome::Completed { .. }
        ));
        for verdict in ["fail", "unevaluated"] {
            let value = json!({"runId": "run-2", "verdict": verdict,
                               "finalVerdict": verdict, "state": "completed"});
            match checks_run_outcome(CHECKS_VERIFY_RUN, &value, None, Some("device-health"), 30) {
                StepOutcome::Failed { retryable, .. } => assert!(!retryable),
                _ => panic!("final {verdict} must fail the step"),
            }
        }
        // No verdict at all is never a pass.
        let value = json!({"runId": "run-3", "state": "completed"});
        assert!(matches!(
            checks_run_outcome(CHECKS_VERIFY_RUN, &value, None, None, 30),
            StepOutcome::Failed { .. }
        ));
    }
}
