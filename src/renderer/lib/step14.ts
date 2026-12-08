/**
 * ITSM Step 14 — workflow engine foundation renderer helpers
 * (presentation only).
 *
 * CONTRACT STATUS — READ BEFORE EDITING: the Rust engine owns the
 * Step 14 IPC contract (rust/src/workflow.rs + migration v16). The
 * shapes in src/shared/ipc.ts are the verified live-handler shapes
 * (`definition_json` / `instance_json` / `step_json` in
 * workflow.rs; 66-check smoke script scripts/step14-verify.mjs).
 * Since Automation Studio Phase 1 (issue #26, migration v24) the
 * action catalogue is Rust-owned data in SQLite, served by
 * `workflow.catalog.get`: the helpers below READ the catalogue
 * (passed in by the pages) and never duplicate its lists. The
 * Step 14 copies of SUPPORTED_ACTION_TYPES / NEVER_ACTION_TYPES
 * were removed in Phase 1 — they had already drifted once
 * (`secrets.read` in the smoke script vs `secret.read` in the
 * engine). The helpers below are presentation only: labels and
 * honest capability wording. They never hold secrets, never store
 * credentials, and never invent state.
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
 * - No fake execution: `relay.job.submit` runs for real against the
 *   Relay (Step 16) under a human delegation; a failed relay step
 *   shows the job's failure code, never a success.
 * - `automation.render` steps show "not supported — no template
 *   renderer exists"; `human.task` steps show "deferred — no
 *   human-task queue yet". Nothing here renders execution evidence
 *   for a step that cannot execute.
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

import type { WorkflowCatalog } from "../../shared/ipc";

export const PERM_WORKFLOW_READ = "workflow:read";
export const PERM_WORKFLOW_MANAGE = "workflow:manage";
export const PERM_WORKFLOW_SIGNAL = "workflow:signal";

/** Action types from the Rust-owned catalogue (migration v24).
 *  The catalogue is the single source of truth; when it has not
 *  loaded yet this returns [] and the editor falls back to a
 *  free-text action type (the engine remains authoritative at save
 *  time). */
export function catalogueActionTypes(
  catalogue: WorkflowCatalog | null | undefined,
): string[] {
  return catalogue ? catalogue.actions.map((a) => a.type) : [];
}

/** True when the action type is on the workflow NEVER list. The
 *  catalogue's neverList is authoritative; when no catalogue is
 *  loaded yet, the engine's fail-closed rule applies (any `aaa.*`
 *  operation or anything naming secret material is NEVER), so the
 *  UI can never offer a dangerous type while the catalogue loads. */
export function isNeverActionType(
  actionType: string,
  catalogue?: WorkflowCatalog | null,
): boolean {
  if (catalogue && catalogue.neverList.some((n) => n.type === actionType)) return true;
  return (
    actionType.startsWith("aaa.") ||
    actionType.startsWith("secret") ||
    actionType.includes("secret")
  );
}

/** The catalogue's stated reason for a NEVER-list entry, or null
 *  when the type is not NEVER-listed in the catalogue. */
export function neverListReason(
  actionType: string,
  catalogue?: WorkflowCatalog | null,
): string | null {
  const entry = catalogue?.neverList.find((n) => n.type === actionType);
  return entry ? entry.reason : null;
}

/** True when the catalogue lists the action type. With no
 *  catalogue loaded this is false — callers must skip the
 *  supported-check (not refuse the type) until the catalogue
 *  arrives, because the engine is authoritative at save time. */
export function isSupportedActionType(
  actionType: string,
  catalogue?: WorkflowCatalog | null,
): boolean {
  if (!catalogue) return false;
  return catalogue.actions.some((a) => a.type === actionType);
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
      // Fail closed: an unrecognised engine status is unknown,
      // never echoed raw or treated as a known/healthy state.
      return "Unknown state";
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
      return "Unknown state";
  }
}

/** Display name for an action type, from the Rust-owned catalogue
 *  (migration v24). With no catalogue loaded this returns the raw
 *  type string — never a hardcoded label, so the renderer cannot
 *  drift from the catalogue. */
export function actionTypeLabel(
  actionType: string,
  catalogue?: WorkflowCatalog | null,
): string {
  const found = catalogue?.actions.find((a) => a.type === actionType);
  if (found) return found.displayName;
  const control = catalogue?.controlSteps.find((c) => c.type === actionType);
  if (control) return control.displayName;
  return actionType;
}

/**
 * Honest capability note for an action type, from the Rust-owned
 * catalogue: what the step can actually do. Returns null when the
 * action runs for real. Never renders execution evidence for a step
 * that cannot execute. With no catalogue loaded, the two actions
 * known-unsupported in the engine fall back to their honest notes;
 * `relay.job.submit` has no note — it runs for real against the
 * Relay (Step 16) under a human delegation.
 */
export function actionCapabilityNote(
  actionType: string,
  catalogue?: WorkflowCatalog | null,
): string | null {
  const found = catalogue?.actions.find((a) => a.type === actionType);
  if (found) return found.supported ? null : found.supportNote;
  switch (actionType) {
    case "automation.render":
      return "Not supported — no template renderer exists. The step refuses with UNSUPPORTED_CAPABILITY rather than rendering nothing.";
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
