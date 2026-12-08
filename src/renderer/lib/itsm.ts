/**
 * ITSM Step 2 — shared renderer helpers (presentation only).
 *
 * Every rule here mirrors the engine (rust/src/itsm.rs, contract
 * docs/phase-c-contract.md "ITSM Step 2"). The engine is the sole
 * authority: the UI only ever offers actions the engine accepts, and
 * surfaces engine refusals verbatim. If the engine and this file ever
 * disagree, the engine wins and this file is the bug.
 */
import type {
  Change,
  ChangeActivityKind,
  ChangeApprovalPolicy,
  ChangeApprovalPolicyType,
  ChangeApprovalState,
  ChangeCalendarEntryKind,
  ChangeCheckResult,
  ChangeConflictKind,
  ChangeExecutionState,
  ChangeFailureKind,
  ChangeLifecycleState,
  ChangeLinkTargetType,
  ChangeLinkType,
  ChangeOrigin,
  ChangeRiskLevel,
  ChangeStepState,
  ChangeTemplate,
  ChangeType,
  ChangeVerificationState,
  IncidentCategory,
  IncidentLifecycleState,
  IncidentPriority,
  IncidentResolutionCode,
  Role,
  RollbackState,
  UserSummary,
} from "../../shared/ipc";
import { PREVIEW_INCIDENT } from "./api";

/** Re-exported so pages import all ITSM preview rows from one place. */
export {
  PREVIEW_CALENDAR,
  PREVIEW_CHANGE,
  PREVIEW_CHANGES,
  PREVIEW_TEMPLATES,
} from "./api";

/** Split a comma-separated free-text list into trimmed ids
 *  (CI references, CI scope, deciders). Empty entries are dropped. */
export function parseIds(value: string): string[] {
  return value
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
}

/** Users who may be assigned an incident: active, and holding
 *  `itsm.incident:write` through one of their roles (the engine
 *  validates the same rule on assign — this only narrows the picker). */
export function assignableUsers(users: UserSummary[], roles: Role[]): UserSummary[] {
  const writeRoles = new Set(
    roles
      .filter((r) => r.permissions.includes("itsm.incident:write"))
      .map((r) => r.name),
  );
  return users.filter(
    (u) => u.status === "active" && u.roles.some((r) => writeRoles.has(r)),
  );
}

/** Users who may be assigned a change: active, and holding
 *  `itsm.change:write` through one of their roles (the engine
 *  validates the same rule on assign — this only narrows the picker). */
export function assignableChangeUsers(users: UserSummary[], roles: Role[]): UserSummary[] {
  const writeRoles = new Set(
    roles
      .filter((r) => r.permissions.includes("itsm.change:write"))
      .map((r) => r.name),
  );
  return users.filter(
    (u) => u.status === "active" && u.roles.some((r) => writeRoles.has(r)),
  );
}

/** Labelled synthetic rows for design preview only (list page). */
export const PREVIEW_INCIDENTS = [
  PREVIEW_INCIDENT,
  {
    ...PREVIEW_INCIDENT,
    id: "preview-inc-2",
    number: "INC-000002",
    version: 1,
    title: "VPN drops for remote users (preview)",
    description: "Preview incident: intermittent VPN disconnects.",
    category: "network.vpn" as IncidentCategory,
    impact: 3,
    urgency: 3,
    priority: "P4" as IncidentPriority,
    effectivePriority: "P4" as IncidentPriority,
    assigneeId: null,
    assignmentGroup: null,
    lifecycleState: "new" as IncidentLifecycleState,
    workStartedAt: null,
    firstResponseAt: null,
    tags: ["preview"],
    createdAt: "2026-11-30T10:02:00Z",
    updatedAt: "2026-11-30T10:02:00Z",
    createdBy: "preview-admin",
    updatedBy: "preview-admin",
  },
];

export const INCIDENT_CATEGORIES: IncidentCategory[] = [
  "network.device-down",
  "network.link-down",
  "network.latency-loss",
  "network.vpn",
  "network.wireless",
  "network.dns-dhcp",
  "network.aaa-auth",
  "network.firewall",
  "network.routing-switching",
  "network.capacity",
  "service.application",
  "service.security-event",
  "other",
];

export const INCIDENT_STATES: IncidentLifecycleState[] = [
  "new",
  "triaged",
  "in-progress",
  "pending",
  "resolved",
  "closed",
  "cancelled",
];

export const INCIDENT_PRIORITIES: IncidentPriority[] = ["P1", "P2", "P3", "P4", "P5"];

/** Legal next states per current state (engine `allowed_next`). */
export const ALLOWED_NEXT: Record<IncidentLifecycleState, IncidentLifecycleState[]> = {
  new: ["triaged", "resolved", "cancelled"],
  triaged: ["in-progress", "resolved", "cancelled"],
  "in-progress": ["pending", "resolved", "cancelled"],
  pending: ["in-progress", "resolved", "cancelled"],
  resolved: ["closed", "in-progress", "cancelled"],
  closed: ["new"],
  cancelled: [],
};

export function stateLabel(state: IncidentLifecycleState): string {
  switch (state) {
    case "new":
      return "New";
    case "triaged":
      return "Triaged";
    case "in-progress":
      return "In Progress";
    case "pending":
      return "Pending";
    case "resolved":
      return "Resolved";
    case "closed":
      return "Closed";
    case "cancelled":
      return "Cancelled";
  }
}

/** Whether this move is a reopen (resolved → in-progress, closed → new). */
export function isReopen(
  from: IncidentLifecycleState,
  to: IncidentLifecycleState,
): boolean {
  return (
    (from === "resolved" && to === "in-progress") ||
    (from === "closed" && to === "new")
  );
}

/** Priority derived from impact × urgency (engine `derive_priority`, domain model §1.4). */
export function derivePriority(impact: number, urgency: number): IncidentPriority {
  if (impact === 1 && urgency <= 2) return "P1";
  if (impact === 2 && urgency === 1) return "P1";
  if (impact === 1 && urgency === 3) return "P2";
  if (impact === 2 && urgency === 2) return "P2";
  if (impact === 3 && urgency === 1) return "P2";
  if (impact === 1 && urgency === 4) return "P3";
  if (impact === 2 && urgency === 3) return "P3";
  if (impact === 3 && urgency === 2) return "P3";
  if (impact === 4 && urgency === 1) return "P3";
  if (impact === 2 && urgency === 4) return "P4";
  if (impact === 3 && urgency === 3) return "P4";
  if (impact === 4 && urgency === 2) return "P4";
  return "P5";
}

export function priorityRank(p: IncidentPriority): number {
  return Number(p.slice(1));
}

export const IMPACT_LABELS: Record<number, string> = {
  1: "1 — Enterprise-wide",
  2: "2 — Multiple teams/sites",
  3: "3 — Single team/site",
  4: "4 — Single user/device",
};

export const URGENCY_LABELS: Record<number, string> = {
  1: "1 — Critical",
  2: "2 — High",
  3: "3 — Medium",
  4: "4 — Low",
};

export const ALL_RESOLUTION_CODES: IncidentResolutionCode[] = [
  "fixed",
  "fixed-by-change",
  "workaround-applied",
  "duplicate",
  "not-an-incident",
  "resolved-by-requester",
  "vendor-fix",
  "no-fault-found",
  "known-error",
];

/** Codes the engine accepts straight from new/triaged (nothing diagnosed yet). */
export const EARLY_RESOLUTION_CODES: IncidentResolutionCode[] = [
  "duplicate",
  "not-an-incident",
  "resolved-by-requester",
];

/**
 * Codes that exist in the closed list but the engine refuses because
 * the record they require does not exist yet. They are shown disabled
 * with the reason — never offered as working options.
 * (`fixed-by-change` was here in Step 2; changes exist since Step 3,
 * so it is now wired with a CHG number. `known-error` was here until
 * Step 4: the problem engine has landed, so the resolve dialog now
 * takes a problem number, links the incident to it, and resolves —
 * the engine reads the stored linked problem and refuses unless it
 * is itself a known error.)
 */
export const UNAVAILABLE_RESOLUTION_CODES: Partial<
  Record<IncidentResolutionCode, string>
> = {};

export function resolutionCodesForState(
  state: IncidentLifecycleState,
): IncidentResolutionCode[] {
  if (state === "new" || state === "triaged") return EARLY_RESOLUTION_CODES;
  return ALL_RESOLUTION_CODES;
}

export function resolutionCodeLabel(code: IncidentResolutionCode): string {
  switch (code) {
    case "fixed":
      return "Fixed";
    case "fixed-by-change":
      return "Fixed by change";
    case "workaround-applied":
      return "Workaround applied";
    case "duplicate":
      return "Duplicate";
    case "not-an-incident":
      return "Not an incident";
    case "resolved-by-requester":
      return "Resolved by requester";
    case "vendor-fix":
      return "Vendor fix";
    case "no-fault-found":
      return "No fault found";
    case "known-error":
      return "Known error";
  }
}

/** Pending reasons the engine accepts. `awaiting-change` requires a
 *  linked change (CHG number) since Step 3. */
export const PENDING_REASONS = [
  "awaiting-requester",
  "awaiting-vendor",
  "awaiting-change",
  "awaiting-maintenance",
] as const;

export type PendingReason = (typeof PENDING_REASONS)[number];

export function pendingReasonLabel(reason: string): string {
  switch (reason) {
    case "awaiting-requester":
      return "Awaiting requester";
    case "awaiting-vendor":
      return "Awaiting vendor";
    case "awaiting-change":
      return "Awaiting change";
    case "awaiting-maintenance":
      return "Awaiting maintenance";
    default:
      return reason;
  }
}

export function formatDateTime(value: string | null | undefined): string {
  if (!value) return "Not recorded";
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
}

export function formatBytes(sizeBytes: number): string {
  if (sizeBytes < 1024) return `${sizeBytes} B`;
  if (sizeBytes < 1024 * 1024) return `${(sizeBytes / 1024).toFixed(1)} KiB`;
  return `${(sizeBytes / (1024 * 1024)).toFixed(1)} MiB`;
}

/** Permissions for ITSM Step 2 (D-01 minimal additive set). */
export const PERM_INCIDENT_READ = "itsm.incident:read";
export const PERM_INCIDENT_WRITE = "itsm.incident:write";
export const PERM_CUSTOM_FIELDS = "itsm.custom-fields:manage";
export const PERM_RECORD_DELETE = "itsm.record:delete";

/* ---------- ITSM Step 3 — change management ---------- */
/* Engine-verified (Track B, 2026-12-01, rust/src/itsm.rs). The
 * engine is the sole authority; these helpers only decide which
 * buttons the UI disables and what reason it names. */

export const PERM_CHANGE_READ = "itsm.change:read";
export const PERM_CHANGE_WRITE = "itsm.change:write";
export const PERM_CHANGE_APPROVE = "itsm.change:approve";
export const PERM_CHANGE_EXECUTE = "itsm.change:execute";
export const PERM_CHANGE_VERIFY = "itsm.change:verify";
/** The execution gate also requires this AAA permission alongside
 *  `itsm.change:execute` (engine §6.1). */
export const PERM_APPLY_REQUEST = "aaa.apply:request";

export const CHANGE_TYPES: ChangeType[] = ["standard", "normal", "emergency"];

export const CHANGE_LIFECYCLE_STATES: ChangeLifecycleState[] = [
  "draft",
  "pending-approval",
  "approved",
  "scheduled",
  "in-execution",
  "executed",
  "verified",
  "closed",
  "rejected",
  "failed",
  "cancelled",
];

export const CHANGE_RISK_LEVELS: ChangeRiskLevel[] = [
  "low",
  "medium",
  "high",
  "critical",
];

export const CHANGE_APPROVAL_STATES: ChangeApprovalState[] = [
  "not-required",
  "pending",
  "approved",
  "rejected",
  "expired",
  "revoked",
  "revalidation-required",
  "retrospective-pending",
];

export const CHANGE_EXECUTION_STATES: ChangeExecutionState[] = [
  "not-executed",
  "precheck-in-progress",
  "precheck-passed",
  "precheck-failed",
  "in-execution",
  "executed",
  "failed",
];

export const CHANGE_VERIFICATION_STATES: ChangeVerificationState[] = [
  "not-verified",
  "verified",
  "verification-failed",
];

export const CHANGE_FAILURE_KINDS: ChangeFailureKind[] = [
  "connectivity",
  "protocol-response",
  "authentication",
  "authorization",
  "command-acceptance",
  "resulting-state",
];

export const CHANGE_LINK_TYPES: ChangeLinkType[] = [
  "relates-to",
  "fixed-by-change",
  "caused-by",
  "blocks",
  "depends-on",
];

export const CHANGE_LINK_TARGET_TYPES: ChangeLinkTargetType[] = [
  "incident",
  "problem",
  "request",
  "ci",
];

/** Lifecycle moves the UI performs via the generic `transition`
 *  method. The engine allows ONLY these (plus the no-op
 *  draft → pending-approval confirmation and the approved →
 *  scheduled / verified → closed / any → cancelled moves, which
 *  the UI performs through the dedicated `schedule` / `close` /
 *  `cancel` methods instead). Approval moves go through
 *  requestApproval / decideApproval; execution moves go through
 *  execute / recordExecution; verification goes through verify. */
export const TRANSITION_MOVES: Partial<
  Record<ChangeLifecycleState, ChangeLifecycleState[]>
> = {
  executed: ["in-execution"],
  failed: ["draft"],
};

/** Human label for a transition move. */
export function transitionMoveLabel(
  from: ChangeLifecycleState,
  to: ChangeLifecycleState,
): string {
  if (from === "executed" && to === "in-execution") return "Rework";
  if (from === "failed" && to === "draft") return "Re-plan";
  return `${changeLifecycleLabel(from)} → ${changeLifecycleLabel(to)}`;
}

export function changeTypeLabel(t: ChangeType): string {
  switch (t) {
    case "standard":
      return "Standard";
    case "normal":
      return "Normal";
    case "emergency":
      return "Emergency";
    default:
      return "Unknown type";
  }
}

export function changeLifecycleLabel(s: ChangeLifecycleState): string {
  switch (s) {
    case "draft":
      return "Draft";
    case "pending-approval":
      return "Pending approval";
    case "approved":
      return "Approved";
    case "scheduled":
      return "Scheduled";
    case "in-execution":
      return "In execution";
    case "executed":
      return "Executed";
    case "verified":
      return "Verified";
    case "closed":
      return "Closed";
    case "rejected":
      return "Rejected";
    case "failed":
      return "Failed";
    case "cancelled":
      return "Cancelled";
    default:
      return "Unknown state";
  }
}

export function changeApprovalLabel(s: ChangeApprovalState): string {
  switch (s) {
    case "not-required":
      return "Not required";
    case "pending":
      return "Pending";
    case "approved":
      return "Approved";
    case "rejected":
      return "Rejected";
    case "expired":
      return "Expired";
    case "revoked":
      return "Revoked";
    case "revalidation-required":
      return "Revalidation required";
    case "retrospective-pending":
      return "Retrospective approval pending";
    default:
      return "Unknown approval";
  }
}

export function changeExecutionLabel(s: ChangeExecutionState): string {
  switch (s) {
    case "not-executed":
      return "Not executed";
    case "precheck-in-progress":
      return "Precheck in progress";
    case "precheck-passed":
      return "Precheck passed";
    case "precheck-failed":
      return "Precheck failed";
    case "in-execution":
      return "In execution";
    case "executed":
      return "Executed";
    case "failed":
      return "Failed";
    default:
      return "Unknown execution";
  }
}

export function changeVerificationLabel(s: ChangeVerificationState): string {
  switch (s) {
    case "not-verified":
      return "Not verified";
    case "verified":
      return "Verified";
    case "verification-failed":
      return "Verification failed";
    default:
      return "Unknown verification";
  }
}

export function changeRiskLabel(r: ChangeRiskLevel | null): string {
  if (!r) return "Not assessed";
  switch (r) {
    case "low":
      return "Low";
    case "medium":
      return "Medium";
    case "high":
      return "High";
    case "critical":
      return "Critical";
    default:
      return "Unknown risk";
  }
}

export function rollbackLabel(r: RollbackState): string {
  switch (r) {
    case "not-required":
      return "Not required";
    case "in-progress":
      return "In progress";
    case "completed":
      return "Completed";
    case "failed":
      return "Failed";
    case "not-supported":
      return "Not supported";
  }
}

export function changeOriginLabel(o: ChangeOrigin): string {
  switch (o) {
    case "incident":
      return "From incident";
    case "problem":
      return "From problem";
    case "request":
      return "From service request";
    case "standalone":
      return "Standalone";
    case "standard-template":
      return "Standard template";
  }
}

export function changeConflictKindLabel(k: ChangeConflictKind): string {
  switch (k) {
    case "ci-overlap":
      return "CI overlap";
    case "maintenance-overlap":
      return "Maintenance overlap";
    case "freeze-overlap":
      return "Freeze / blackout overlap";
    case "calendar-overlap":
      return "Calendar overlap";
    case "approval-deadline":
      return "Approval deadline";
    default:
      return "Unknown conflict";
  }
}

export function changeCalendarKindLabel(k: ChangeCalendarEntryKind): string {
  switch (k) {
    case "maintenance":
      return "Maintenance window";
    case "blackout":
      return "Blackout";
    case "freeze":
      return "Freeze";
    default:
      return "Unknown entry kind";
  }
}

export function changeCheckResultLabel(r: ChangeCheckResult): string {
  switch (r) {
    case "pending":
      return "Pending";
    case "passed":
      return "Passed";
    case "failed":
      return "Failed";
    case "not-applicable":
      return "Not applicable";
  }
}

export function changeStepStateLabel(s: ChangeStepState): string {
  switch (s) {
    case "pending":
      return "Pending";
    case "done":
      return "Done";
    case "failed":
      return "Failed";
    case "skipped":
      return "Skipped";
  }
}

export function changeActivityKindLabel(k: ChangeActivityKind): string {
  switch (k) {
    case "created":
      return "Created";
    case "approval-requested":
      return "Approval requested";
    case "approval-decision":
      return "Approval decision";
    case "approval-delegated":
      return "Approval delegated";
    case "approval-revoked":
      return "Approval revoked";
    case "scheduled":
      return "Scheduled";
    case "execution-started":
      return "Execution started";
    case "rework":
      return "Rework";
    case "replan":
      return "Re-planned";
    case "rollback":
      return "Rollback";
    case "verification":
      return "Verification";
    case "cancelled":
      return "Cancelled";
    case "closed":
      return "Closed";
    case "comment":
      return "Comment";
    case "work-note":
      return "Work note";
    case "deviation":
      return "Template deviation";
    case "revalidation-required":
      return "Revalidation required";
  }
}

export function changeLinkTypeLabel(t: ChangeLinkType): string {
  switch (t) {
    case "relates-to":
      return "Relates to";
    case "fixed-by-change":
      return "Fixed by change";
    case "caused-by":
      return "Caused by";
    case "blocks":
      return "Blocks";
    case "depends-on":
      return "Depends on";
  }
}

export function changeFailureKindLabel(k: ChangeFailureKind): string {
  switch (k) {
    case "connectivity":
      return "Connectivity";
    case "protocol-response":
      return "Protocol response";
    case "authentication":
      return "Authentication";
    case "authorization":
      return "Authorization";
    case "command-acceptance":
      return "Command acceptance";
    case "resulting-state":
      return "Resulting state";
  }
}

/** Approval policy type labels. `quorum` is refused by the engine
 *  (SoD R7 deferred) and is never offered. */
export function changePolicyTypeLabel(
  t: ChangeApprovalPolicyType,
): string {
  switch (t) {
    case "single":
      return "Single approver";
    case "sequential":
      return "Sequential";
    case "parallel":
      return "Parallel (all must approve)";
    case "pre-approved-template":
      return "Pre-approved template";
    default:
      return "Unknown policy";
  }
}

/** Deciders for a given step of a policy (engine
 *  `policy_step_deciders`). */
export function policyStepDeciders(
  policy: ChangeApprovalPolicy,
  step: number,
): string[] {
  if (policy.type === "sequential") {
    return policy.steps?.[step] ?? [];
  }
  return policy.deciders ?? [];
}

/** Build an inline approval policy object for create /
 *  requestApproval / update (engine `parse_policy`). */
export function buildChangePolicy(
  type: "single" | "sequential" | "parallel",
  deciders: string[],
  steps: string[][],
  expiryMinutes: number,
  allowsRetrospective: boolean,
): ChangeApprovalPolicy {
  const policy: ChangeApprovalPolicy = { type, expiryMinutes };
  if (type === "sequential") {
    policy.steps = steps;
  } else {
    policy.deciders = deciders;
  }
  if (allowsRetrospective) policy.allowsRetrospective = true;
  return policy;
}

/* ---------- Separation of duties (presentation only) ----------
 * The engine enforces R1–R5; these helpers only decide which
 * buttons the UI disables and what reason it names. If the engine
 * and this file ever disagree, the engine wins. */
export function isChangeRequester(change: Change, username: string): boolean {
  return change.requesterId === username || change.createdBy === username;
}

/** Deciders of the CURRENT approval step (the instance's deciders
 *  list is refreshed by the engine as sequential steps advance). */
export function currentStepDeciders(change: Change): string[] {
  return change.approval?.deciders ?? [];
}

/** Whether the user has already recorded a decision on the current
 *  approval instance (directly, or as a delegate of a decider). */
export function hasDecidedApproval(
  change: Change,
  username: string,
): boolean {
  return (
    change.approval?.decisions.some(
      (d) => d.decider === username || d.delegatedFrom === username,
    ) ?? false
  );
}

/** Whether the user may decide the current step: a named decider,
 *  or a recorded delegate of one. */
export function isChangeDecider(change: Change, username: string): boolean {
  const inst = change.approval;
  if (!inst) return false;
  if (inst.deciders.includes(username)) return true;
  return inst.delegations.some(
    (d) => d.to === username && inst.deciders.includes(d.from),
  );
}

/** Whether the user approved this change (any decision of
 *  "approve" on the current instance). */
export function isChangeApprover(change: Change, username: string): boolean {
  return (
    change.approval?.decisions.some(
      (d) => d.decider === username && d.decision === "approve",
    ) ?? false
  );
}

export function isChangeExecutor(change: Change, username: string): boolean {
  return change.executedBy === username;
}

/** "High-risk" for SoD R2 (engine `is_high_risk`): riskLevel high
 *  or critical. An approver of a high-risk change may not execute
 *  it. */
export function isHighRiskChange(change: Change): boolean {
  return change.riskLevel === "high" || change.riskLevel === "critical";
}

/** Users who may be named as approval deciders: active, and
 *  holding `itsm.change:approve` through one of their roles (the
 *  engine validates the same rule at request time — this only
 *  narrows the picker). */
export function changeApproverUsers(
  users: UserSummary[],
  roles: Role[],
): UserSummary[] {
  const approveRoles = new Set(
    roles
      .filter((r) => r.permissions.includes("itsm.change:approve"))
      .map((r) => r.name),
  );
  return users.filter(
    (u) => u.status === "active" && u.roles.some((r) => approveRoles.has(r)),
  );
}

/** Whether the signed-in user may decide this change's pending
 *  approval. Returns the blocking reason, or null when deciding is
 *  allowed (permission-wise; the engine still enforces). */
export function approvalBlockReason(
  change: Change,
  username: string,
  canApprove: boolean,
): string | null {
  if (!canApprove) return "Requires the itsm.change:approve permission.";
  if (change.approvalState !== "pending" || !change.approval)
    return "This change has no pending approval to decide.";
  if (change.approval.state !== "pending")
    return `The approval instance is ${change.approval.state} — only a pending instance can be decided.`;
  if (isChangeRequester(change, username))
    return "You requested this change — the requester cannot approve their own change (separation of duties, rule R1).";
  if (!isChangeDecider(change, username))
    return "You are not a decider on this change's current approval step.";
  if (hasDecidedApproval(change, username))
    return "You have already recorded a decision on this approval.";
  return null;
}

/** One gate item for the execution readiness checklist (engine
 *  §6.1). `ok` is false when the gate would refuse; the engine
 *  re-checks everything at execute time, including conflicts. */
export interface ExecutionGateItem {
  key: string;
  label: string;
  ok: boolean;
  detail: string;
}

export function executionGateChecklist(
  change: Change,
  now: Date = new Date(),
): ExecutionGateItem[] {
  const isEmergency = change.changeType === "emergency";
  const retrospective = change.approvalState === "retrospective-pending";
  const approvalOk =
    change.approvalState === "approved" ||
    retrospective ||
    (isEmergency &&
      (change.approvalPolicy.allowsRetrospective === true ||
        change.lifecycleState === "draft" ||
        change.lifecycleState === "pending-approval"));
  const stateOk = [
    "scheduled",
    "approved",
    "draft",
    "pending-approval",
  ].includes(change.lifecycleState);
  const windowOk = change.unscheduled
    ? true
    : change.scheduledStart != null &&
      change.scheduledEnd != null &&
      now >= new Date(change.scheduledStart) &&
      now <= new Date(change.scheduledEnd);
  const dryApplies = change.steps.some((s) => s.dryRunSupported);
  const dryOk =
    !dryApplies ||
    change.dryRunResult?.passed === true ||
    change.dryRunResult?.notSupported === true;
  const backupApplies = change.steps.some((s) => s.backupSupported);
  const backupOk =
    !backupApplies ||
    (change.backupRef !== null &&
      change.backupRef !== undefined &&
      change.backupRef.trim() !== "");
  const precheckOk =
    change.executionState !== "precheck-failed" &&
    change.executionState !== "precheck-in-progress";
  return [
    {
      key: "approval",
      label: "Approval",
      ok: approvalOk,
      detail: retrospective
        ? "Retrospective approval is pending — execution already ran under the retrospective path."
        : change.approvalState === "approved"
          ? "Approval is valid."
          : isEmergency && change.approvalPolicy.allowsRetrospective === true
            ? "Emergency retrospective path: the policy allows execution before approval."
            : isEmergency
              ? "Emergency change with no covering retrospective policy — execution will be recorded as a policy violation."
              : `Approval is ${changeApprovalLabel(change.approvalState)} — execution requires an approved approval.`,
    },
    {
      key: "state",
      label: "Lifecycle state",
      ok: stateOk,
      detail: stateOk
        ? `Change is ${changeLifecycleLabel(change.lifecycleState)}.`
        : `Execution runs from scheduled/approved, or draft/pending-approval for an emergency retrospective (this change is ${changeLifecycleLabel(change.lifecycleState)}).`,
    },
    {
      key: "window",
      label: "Scheduled window",
      ok: windowOk,
      detail: change.unscheduled
        ? "Unscheduled (standard on-demand) — no window required."
        : change.scheduledStart === null || change.scheduledEnd === null
          ? "No scheduled window — schedule the change first, or mark it unscheduled."
          : windowOk
            ? "The scheduled window is open now."
            : "The scheduled window is not open now — executing outside the window is refused.",
    },
    {
      key: "dry-run",
      label: "Dry-run",
      ok: dryOk,
      detail: !dryApplies
        ? "No step declares dry-run support — no dry-run required."
        : change.dryRunResult?.notSupported === true
          ? `Dry-run recorded as not supported: ${change.dryRunResult.reason ?? "no reason recorded"}.`
          : change.dryRunResult?.passed === true
            ? `Dry-run passed (${change.dryRunResult.runBy}, ${formatDateTime(change.dryRunResult.runAt)}).`
            : change.dryRunResult
              ? "Dry-run failed — a failed dry-run blocks execution."
              : "Dry-run has not been recorded — dry-run first is the default where it applies.",
    },
    {
      key: "backup",
      label: "Backup",
      ok: backupOk,
      detail: !backupApplies
        ? "No step declares backup support — no backup required."
        : backupOk
          ? `Backup recorded: ${change.backupRef}.`
          : "No backup recorded — backup before apply is the default where it applies.",
    },
    {
      key: "precheck",
      label: "Precheck",
      ok: precheckOk,
      detail:
        change.executionState === "precheck-failed"
          ? "Precheck failed — resolve the failing checks first."
          : change.executionState === "precheck-in-progress"
            ? "Precheck is still in progress — complete it first."
            : change.executionState === "precheck-passed"
              ? "Precheck passed."
              : "No precheck has run (only required where it was started).",
    },
  ];
}

/** Whether the signed-in user may execute this change. Returns the
 *  blocking reason, or null when execution is allowed
 *  (permission-wise; the engine still enforces the gate). */
export function executionBlockReason(
  change: Change,
  username: string,
  canExecute: boolean,
  canApply: boolean,
): string | null {
  if (!canExecute) return "Requires the itsm.change:execute permission.";
  if (!canApply)
    return "Requires the aaa.apply:request permission alongside itsm.change:execute (execution gate).";
  if (isChangeApprover(change, username) && isHighRiskChange(change))
    return "You approved this high-risk change — the approver cannot execute it (separation of duties, rule R2).";
  if (
    change.lifecycleState !== "approved" &&
    change.lifecycleState !== "scheduled" &&
    !(change.changeType === "emergency" &&
      (change.lifecycleState === "draft" ||
        change.lifecycleState === "pending-approval"))
  )
    return `Execution runs from scheduled/approved, or draft/pending-approval for an emergency retrospective (this change is ${changeLifecycleLabel(change.lifecycleState)}).`;
  if (
    change.approvalState !== "approved" &&
    change.approvalState !== "retrospective-pending" &&
    !(change.changeType === "emergency")
  )
    return `The approval is ${changeApprovalLabel(change.approvalState)} — execution requires an approved approval.`;
  return null;
}

/** Whether the signed-in user may record execution outcomes:
 *  only the executor who started the execution may (engine). */
export function recordExecutionBlockReason(
  change: Change,
  username: string,
  canExecute: boolean,
): string | null {
  if (!canExecute) return "Requires the itsm.change:execute permission.";
  if (change.lifecycleState !== "in-execution")
    return `Execution outcomes can only be recorded while in-execution (this change is ${changeLifecycleLabel(change.lifecycleState)}).`;
  if (change.executedBy !== username)
    return "Only the executor who started this execution may record its outcomes.";
  return null;
}

/** Whether the signed-in user may verify this change. Returns the
 *  blocking reason, or null when verification is allowed
 *  (permission-wise; the engine still enforces). */
export function verificationBlockReason(
  change: Change,
  username: string,
  canVerify: boolean,
): string | null {
  if (!canVerify) return "Requires the itsm.change:verify permission.";
  if (isChangeExecutor(change, username))
    return "You executed this change — the executor cannot verify their own work (separation of duties, rule R3).";
  if (change.lifecycleState !== "executed")
    return `Only an executed change can be verified (this change is ${changeLifecycleLabel(change.lifecycleState)}).`;
  if (change.executionState !== "executed")
    return `Execution is ${changeExecutionLabel(change.executionState)} — verification requires an executed change.`;
  return null;
}

/** Whether the signed-in user may roll this change back. */
export function rollbackBlockReason(
  change: Change,
  username: string,
  canExecute: boolean,
): string | null {
  if (!canExecute) return "Requires the itsm.change:execute permission.";
  if (
    change.lifecycleState !== "failed" &&
    change.lifecycleState !== "executed"
  )
    return `Rollback can only run from failed or executed (this change is ${changeLifecycleLabel(change.lifecycleState)}).`;
  if (change.rollbackState === "not-supported")
    return "Rollback is not supported for this change — the backout plan declared no rollback and the approval accepted that; no rollback is promised.";
  void username;
  return null;
}

/** Material fields (engine MATERIAL_FIELDS, change doc §5.6): a
 *  material edit after approval sets `revalidation-required`; a
 *  material edit while approval is pending is refused outright.
 *  Shown to the operator before they edit, so nobody is surprised. */
export const MATERIAL_FIELDS = [
  "configurationItemIds",
  "scheduledStart",
  "scheduledEnd",
  "implementationPlan",
  "riskLevel",
  "changeType",
] as const;

/** Mirror of the engine's standard-template deviation check
 *  (`template_deviation`): CI outside the allowed scope, risk
 *  above the template ceiling, window outside the allowed windows
 *  (instants, not clock times), or extra/different steps. Returns
 *  the deviation description, or null when the instance matches
 *  the template. */
export function templateDeviation(
  template: ChangeTemplate,
  input: {
    configurationItemIds: string[];
    scheduledStart: string | null;
    scheduledEnd: string | null;
    steps: Array<{ title: string }>;
    riskLevel: ChangeRiskLevel | null;
  },
): string | null {
  const scope = template.allowedCiScope;
  if (scope.length > 0) {
    for (const ci of input.configurationItemIds) {
      if (!scope.includes(ci)) {
        return `configuration item '${ci}' is outside the template's allowed CI scope`;
      }
    }
  }
  if (input.riskLevel) {
    const rank = (r: ChangeRiskLevel): number =>
      r === "low" ? 1 : r === "medium" ? 2 : r === "high" ? 3 : 4;
    if (rank(input.riskLevel) > rank(template.riskLevel)) {
      return `risk level '${input.riskLevel}' exceeds the template ceiling '${template.riskLevel}'`;
    }
  }
  if (template.allowedWindows.length > 0) {
    if (input.scheduledStart && input.scheduledEnd) {
      const s = Date.parse(input.scheduledStart);
      const e = Date.parse(input.scheduledEnd);
      if (Number.isNaN(s) || Number.isNaN(e)) {
        return "scheduled window is not a valid instant";
      }
      const inside = template.allowedWindows.some((w) => {
        const ws = Date.parse(w.start);
        const we = Date.parse(w.end);
        return !Number.isNaN(ws) && !Number.isNaN(we) && s >= ws && e <= we;
      });
      if (!inside) {
        return "scheduled window is outside the template's allowed windows";
      }
    }
  }
  if (input.steps.length > template.steps.length) {
    return `instance has ${input.steps.length} steps, template has ${template.steps.length} (extra steps void pre-approval)`;
  }
  for (let i = 0; i < input.steps.length; i += 1) {
    const title = input.steps[i]?.title ?? "";
    const tTitle = template.steps[i]?.title ?? "";
    if (title !== tTitle) {
      return `step ${i + 1} title '${title}' differs from the template step '${tTitle}'`;
    }
  }
  return null;
}

/* ---------- Create-from-incident prefill (in-memory only) ----------
 * The Incident detail page sets this, then navigates to /app/changes;
 * the Changes page consumes it once to open the pre-filled create
 * form. Never persisted. */
export interface ChangePrefill {
  origin: "incident" | "problem" | "request";
  incidentNumber?: string;
  problemNumber?: string;
  requestNumber?: string;
  incidentId?: string;
  problemId?: string;
  requestId?: string;
  title: string;
  description: string;
  configurationItemIds: string[];
}

/** Human label for a prefill's source record. */
export function changePrefillSourceLabel(prefill: ChangePrefill): string {
  switch (prefill.origin) {
    case "incident":
      return `incident ${prefill.incidentNumber ?? ""}`;
    case "problem":
      return `problem ${prefill.problemNumber ?? ""}`;
    case "request":
      return `request ${prefill.requestNumber ?? ""}`;
  }
}

let pendingChangePrefill: ChangePrefill | null = null;

export function setPendingChangePrefill(prefill: ChangePrefill): void {
  pendingChangePrefill = prefill;
}

export function takePendingChangePrefill(): ChangePrefill | null {
  const prefill = pendingChangePrefill;
  pendingChangePrefill = null;
  return prefill;
}
