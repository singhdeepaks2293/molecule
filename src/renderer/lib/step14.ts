/**
 * ITSM Step 14 — workflow engine foundation renderer helpers
 * (presentation only).
 *
 * CONTRACT STATUS — READ BEFORE EDITING: the Rust engine owns the
 * Step 14 IPC contract (rust/src/workflow.rs + migration v16). The
 * shapes in src/shared/ipc.ts are the verified live-handler shapes
 * (`definition_json` / `instance_json` / `step_json` in
 * workflow.rs; 57-check smoke script scripts/step14-verify.mjs).
 * The helpers below are presentation only: labels, the action-type
 * lists copied from the engine's SUPPORTED_ACTION_TYPES /
 * NEVER_ACTION_TYPES, and honest capability wording. They never
 * hold secrets, never store credentials, and never invent state.
 *
 * Permissions (docs/itsm/MOLECULE_ITSM_STEP14_WORKFLOW.md §3):
 * - `workflow:read` (Admin/Operator/Read-Only): read definitions
 *   and instances.
 * - `workflow:manage` (Admin only): create/update/enable/disable
 *   definitions; start, cancel, advance, processTimers, checkStep.
 * - `workflow:signal` (Admin/Operator): deliver a named signal to
 *   a waiting instance.
 * Approver holds none of the three — the pages show the honest
 * "no permission" state for that role, not an empty list. The
 * engine enforces all of it; the UI only hides affordances it
 * cannot use and shows the engine's PERMISSION_DENIED explanation
 * when a call is refused.
 *
 * Honesty rules for these pages:
 * - No fake execution: `relay.job.submit` steps show "Relay not
 *   implemented — no real Relay yet (Step 15+)" and never render
 *   execution evidence; a step that failed with
 *   `RELAY_NOT_IMPLEMENTED` is shown as failed with that reason,
 *   never as a success.
 * - `automation.render` steps show "not supported until Step 17";
 *   `human.task` steps show "deferred — no human-task queue yet".
 * - A workflow instance that failed on a relay step shows the
 *   `RELAY_NOT_IMPLEMENTED` reason, not a success.
 * - `workflow.checkStep` outcomes are `completed` / `failed` /
 *   `retry` — the engine has no "skip" outcome, so the UI offers
 *   no skip. Advance never blindly re-executes a `state-check`
 *   step: the operator must check it first.
 * - Delegation is fail-closed: an absent, mismatched, expired, or
 *   revoked/suspended-executor delegation refuses the relay step
 *   (audited `workflow.delegation.refused`); the UI shows the
 *   delegation and its expiry wherever a relay step exists.
 * - Seed workflows come from the engine — never hardcoded.
 */

export const PERM_WORKFLOW_READ = "workflow:read";
export const PERM_WORKFLOW_MANAGE = "workflow:manage";
export const PERM_WORKFLOW_SIGNAL = "workflow:signal";

/** Action types a workflow step may name (Step 14 §9 — copied
 *  from `SUPPORTED_ACTION_TYPES` in rust/src/workflow.rs). Each
 *  maps to exactly one existing engine operation — never a back
 *  door. */
export const SUPPORTED_ACTION_TYPES = [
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
] as const;

/** Action types `system:workflow` must NEVER perform (Step 14 §6
 *  — copied from `NEVER_ACTION_TYPES` in rust/src/workflow.rs).
 *  Enforced at definition-save time AND at step-dispatch time;
 *  a denied attempt is audited with the rule named
 *  `workflow.never-list`. The create-definition dialog offers only
 *  supported types and refuses these with the rule named. */
export const NEVER_ACTION_TYPES = [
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
  "aaa.apply:request",
  "aaa.intent:write",
] as const;

export function isNeverActionType(actionType: string): boolean {
  if ((NEVER_ACTION_TYPES as readonly string[]).includes(actionType)) return true;
  // Fail-closed, as the engine does: any `aaa.*` operation or
  // anything naming secret material is on the NEVER list.
  return (
    actionType.startsWith("aaa.") ||
    actionType.startsWith("secret") ||
    actionType.includes("secret")
  );
}

export function isSupportedActionType(actionType: string): boolean {
  return (SUPPORTED_ACTION_TYPES as readonly string[]).includes(actionType);
}

/** Instance statuses the engine writes (`workflow_instances.status`). */
export const WORKFLOW_INSTANCE_STATUSES = [
  "running",
  "waiting",
  "completed",
  "failed",
  "cancelled",
] as const;

export function instanceStatusLabel(status: string): string {
  switch (status) {
    case "running":
      return "Running";
    case "waiting":
      return "Waiting";
    case "completed":
      return "Completed";
    case "failed":
      return "Failed";
    case "cancelled":
      return "Cancelled";
    default:
      return status;
  }
}

/** Step statuses the engine writes (`workflow_steps.status`). */
export function stepStatusLabel(status: string): string {
  switch (status) {
    case "pending":
      return "Pending";
    case "running":
      return "Running";
    case "waiting":
      return "Waiting";
    case "completed":
      return "Completed";
    case "failed":
      return "Failed";
    case "skipped":
      return "Skipped";
    case "state-check":
      return "State-check — uncertain after restart";
    default:
      return status;
  }
}

export function actionTypeLabel(actionType: string): string {
  switch (actionType) {
    case "sla.evaluate":
      return "Evaluate SLA";
    case "notification.send":
      return "Send notification";
    case "itsm.change.requestApproval":
      return "Request change approval";
    case "itsm.change.schedule":
      return "Schedule change";
    case "itsm.change.checkConflicts":
      return "Check change conflicts";
    case "itsm.change.startPrecheck":
      return "Start change precheck";
    case "itsm.change.completePrecheck":
      return "Complete change precheck";
    case "automation.render":
      return "Render automation";
    case "relay.job.submit":
      return "Submit relay job";
    case "wait.signal":
      return "Wait for signal";
    case "wait.timer":
      return "Wait for timer";
    case "wait.window":
      return "Wait for window";
    case "human.task":
      return "Human task";
    default:
      return actionType;
  }
}

/**
 * Honest capability note for an action type: what the step can
 * actually do in Step 14. Returns null when the action runs for
 * real. Never renders execution evidence for a step that cannot
 * execute.
 */
export function actionCapabilityNote(actionType: string): string | null {
  switch (actionType) {
    case "relay.job.submit":
      return "Relay not implemented — no real Relay yet (Step 15+). The step validates the delegation and then refuses with RELAY_NOT_IMPLEMENTED; it never writes execution evidence.";
    case "automation.render":
      return "Not supported until Step 17 — no template renderer exists yet. The step refuses with UNSUPPORTED_CAPABILITY rather than rendering nothing.";
    case "human.task":
      return "Deferred — no human-task queue exists yet. The step refuses with UNSUPPORTED_CAPABILITY instead of pretending a human was tasked.";
    default:
      return null;
  }
}

/** The 20 `molecule.workflow.*` event types (Step 14 §6), in the
 *  order a timeline reads them. */
export const WORKFLOW_EVENT_TYPES = [
  "molecule.workflow.definition_created",
  "molecule.workflow.definition_updated",
  "molecule.workflow.enabled",
  "molecule.workflow.disabled",
  "molecule.workflow.trigger_matched",
  "molecule.workflow.trigger_skipped_duplicate",
  "molecule.workflow.started",
  "molecule.workflow.step_started",
  "molecule.workflow.step_completed",
  "molecule.workflow.step_failed",
  "molecule.workflow.step_retried",
  "molecule.workflow.waiting",
  "molecule.workflow.signal_received",
  "molecule.workflow.timer_fired",
  "molecule.workflow.compensation_started",
  "molecule.workflow.compensation_completed",
  "molecule.workflow.completed",
  "molecule.workflow.failed",
  "molecule.workflow.cancelled",
  "molecule.workflow.resumed_after_restart",
] as const;

export function workflowEventLabel(eventType: string): string {
  switch (eventType) {
    case "molecule.workflow.definition_created":
      return "Definition created";
    case "molecule.workflow.definition_updated":
      return "Definition updated";
    case "molecule.workflow.enabled":
      return "Definition enabled";
    case "molecule.workflow.disabled":
      return "Definition disabled";
    case "molecule.workflow.trigger_matched":
      return "Trigger matched";
    case "molecule.workflow.trigger_skipped_duplicate":
      return "Trigger skipped — duplicate";
    case "molecule.workflow.started":
      return "Instance started";
    case "molecule.workflow.step_started":
      return "Step started";
    case "molecule.workflow.step_completed":
      return "Step completed";
    case "molecule.workflow.step_failed":
      return "Step failed";
    case "molecule.workflow.step_retried":
      return "Step retried";
    case "molecule.workflow.waiting":
      return "Waiting";
    case "molecule.workflow.signal_received":
      return "Signal received";
    case "molecule.workflow.timer_fired":
      return "Timer fired";
    case "molecule.workflow.compensation_started":
      return "Compensation started";
    case "molecule.workflow.compensation_completed":
      return "Compensation completed";
    case "molecule.workflow.completed":
      return "Instance completed";
    case "molecule.workflow.failed":
      return "Instance failed";
    case "molecule.workflow.cancelled":
      return "Instance cancelled";
    case "molecule.workflow.resumed_after_restart":
      return "Resumed after restart";
    default:
      return eventType;
  }
}

/** `workflow.checkStep` outcomes — the engine's only three. There
 *  is no "skip": an uncertain step is either confirmed completed,
 *  confirmed failed, or safe to retry. */
export const CHECK_STEP_OUTCOMES = ["completed", "failed", "retry"] as const;

export type CheckStepOutcome = (typeof CHECK_STEP_OUTCOMES)[number];

export function checkStepOutcomeLabel(outcome: CheckStepOutcome): string {
  switch (outcome) {
    case "completed":
      return "Completed — the step's effect landed despite the restart";
    case "failed":
      return "Failed — the step's effect did not land; the instance fails";
    case "retry":
      return "Retry — safe to run again; the step returns to pending";
    default:
      return outcome;
  }
}

/** True when an RFC 3339 expiry is in the past. A delegation past
 *  its expiry refuses the relay step (fail-closed). */
export function isExpired(expiresAt: string | null | undefined): boolean {
  if (!expiresAt) return false;
  const date = new Date(expiresAt);
  if (Number.isNaN(date.getTime())) return false;
  return date.getTime() <= Date.now();
}

/** Read a delegation out of an instance's raw `state` JSON, or
 *  null when the instance carries none. */
export function delegationOf(
  state: Record<string, unknown> | null | undefined,
): { executor: string; changeId: string; expiresAt: string } | null {
  if (!state) return null;
  const raw = state.delegation;
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const d = raw as Record<string, unknown>;
  if (
    typeof d.executor !== "string" ||
    typeof d.changeId !== "string" ||
    typeof d.expiresAt !== "string"
  ) {
    return null;
  }
  return { executor: d.executor, changeId: d.changeId, expiresAt: d.expiresAt };
}

/** Step keys in `state.uncertainSteps` (restart recovery). */
export function uncertainStepKeys(
  state: Record<string, unknown> | null | undefined,
): string[] {
  if (!state) return [];
  const raw = state.uncertainSteps;
  if (!Array.isArray(raw)) return [];
  return raw.filter((x): x is string => typeof x === "string");
}
