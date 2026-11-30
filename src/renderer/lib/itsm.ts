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
  ChangeApprovalState,
  ChangeCalendarEntryKind,
  ChangeExecutionState,
  ChangeLifecycleState,
  ChangeOrigin,
  ChangeRiskLevel,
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
  PREVIEW_CALENDAR_ENTRIES,
  PREVIEW_CHANGE,
  PREVIEW_CHANGES,
  PREVIEW_TEMPLATES,
} from "./api";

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
 * Codes that exist in the closed list but the engine refuses in Step 2
 * because the record they require does not exist yet. They are shown
 * disabled with the reason — never offered as working options.
 */
export const UNAVAILABLE_RESOLUTION_CODES: Partial<
  Record<IncidentResolutionCode, string>
> = {
  "fixed-by-change":
    "Requires a linked change record — changes are Step 3, so this code cannot be used yet.",
  "known-error":
    "Requires a linked problem record — problems are Step 4, so this code cannot be used yet.",
};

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

export const PENDING_REASONS = [
  "awaiting-requester",
  "awaiting-vendor",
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

/** Pending reasons the engine accepts in Step 2. `awaiting-change` is
 *  refused (no change records exist yet — changes are Step 3). */
export const UNAVAILABLE_PENDING_REASON =
  "Awaiting change requires a linked change record — changes are Step 3, so this reason cannot be used yet.";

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

export const PERM_CHANGE_READ = "itsm.change:read";
export const PERM_CHANGE_WRITE = "itsm.change:write";
export const PERM_CHANGE_APPROVE = "itsm.change:approve";
export const PERM_CHANGE_EXECUTE = "itsm.change:execute";
export const PERM_CHANGE_VERIFY = "itsm.change:verify";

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
];

/** Direct lifecycle moves the UI may offer as buttons. Approval
 *  moves (draft → pending-approval, pending-approval → approved /
 *  rejected) go through requestApproval / decideApproval, not
 *  through the generic transition — the approval service is the
 *  authority there. Verified → closed goes through `close` only;
 *  executed → verified goes through `verify` only. */
export const ALLOWED_NEXT_CHANGE: Record<
  ChangeLifecycleState,
  ChangeLifecycleState[]
> = {
  draft: ["pending-approval", "cancelled"],
  "pending-approval": ["cancelled"],
  approved: ["scheduled", "in-execution", "cancelled"],
  scheduled: ["in-execution", "cancelled"],
  "in-execution": ["executed", "failed", "cancelled"],
  executed: ["in-execution", "cancelled"],
  verified: ["in-execution", "cancelled"],
  closed: [],
  rejected: [],
  failed: ["in-execution", "cancelled"],
  cancelled: [],
};

/** Transitions the UI performs via the generic `transition` method
 *  (the rest have dedicated methods). */
export const DIRECT_TRANSITIONS: Partial<
  Record<ChangeLifecycleState, ChangeLifecycleState[]>
> = {
  approved: ["scheduled", "cancelled"],
  scheduled: ["in-execution", "cancelled"],
  "in-execution": ["executed", "failed", "cancelled"],
  executed: ["in-execution", "cancelled"],
  verified: ["in-execution", "cancelled"],
  failed: ["in-execution", "cancelled"],
};

export function changeTypeLabel(t: ChangeType): string {
  switch (t) {
    case "standard":
      return "Standard";
    case "normal":
      return "Normal";
    case "emergency":
      return "Emergency";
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
  }
}

export function changeExecutionLabel(s: ChangeExecutionState): string {
  switch (s) {
    case "not-executed":
      return "Not executed";
    case "in-progress":
      return "In progress";
    case "executed":
      return "Executed";
    case "failed":
      return "Failed";
    case "not-applicable":
      return "Not applicable";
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
    case "not-applicable":
      return "Not applicable";
  }
}

export function changeRiskLabel(r: ChangeRiskLevel): string {
  switch (r) {
    case "low":
      return "Low";
    case "medium":
      return "Medium";
    case "high":
      return "High";
    case "critical":
      return "Critical";
  }
}

export function rollbackLabel(r: RollbackState): string {
  switch (r) {
    case "not-required":
      return "Not required";
    case "pending":
      return "Pending";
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

export function changeCalendarKindLabel(k: ChangeCalendarEntryKind): string {
  switch (k) {
    case "change":
      return "Change";
    case "maintenance-window":
      return "Maintenance window";
    case "blackout":
      return "Blackout";
    case "freeze":
      return "Freeze";
    case "cab-meeting":
      return "CAB meeting";
    case "approval-deadline":
      return "Approval deadline";
  }
}

/* ---------- Separation of duties (presentation only) ----------
 * The engine enforces R1–R5 (SoD note); these helpers only decide
 * which buttons the UI disables and what reason it names. If the
 * engine and this file ever disagree, the engine wins. */
export function isChangeRequester(change: Change, username: string): boolean {
  return change.requesterId === username || change.createdBy === username;
}

export function hasDecidedApproval(
  change: Change,
  username: string,
): boolean {
  return (
    change.approvalInstance?.decisions.some((d) => d.deciderId === username) ??
    false
  );
}

export function isChangeDecider(change: Change, username: string): boolean {
  return change.approvalInstance?.deciders.includes(username) ?? false;
}

export function isChangeApprover(change: Change, username: string): boolean {
  return (
    change.approvalInstance?.decisions.some(
      (d) => d.deciderId === username && d.decision === "approved",
    ) ?? false
  );
}

export function isChangeExecutor(change: Change, username: string): boolean {
  return change.executedBy === username;
}

/** "High-risk" for SoD R2 (proposed in the SoD note §1, OPEN-1):
 *  riskLevel high or critical. An approver of a high-risk change
 *  may not execute it. */
export function isHighRiskChange(change: Change): boolean {
  return change.riskLevel === "high" || change.riskLevel === "critical";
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
  if (change.approvalState !== "pending" || !change.approvalInstance)
    return "This change has no pending approval to decide.";
  if (isChangeRequester(change, username))
    return "You requested this change — the requester cannot approve their own change (separation of duties, rule R1).";
  if (!isChangeDecider(change, username))
    return "You are not a decider on this change's approval policy.";
  if (hasDecidedApproval(change, username))
    return "You have already recorded a decision on this approval.";
  return null;
}

/** Whether the signed-in user may execute this change. Returns the
 *  blocking reason, or null when execution is allowed
 *  (permission-wise; the engine still enforces the gate). */
export function executionBlockReason(
  change: Change,
  username: string,
  canExecute: boolean,
): string | null {
  if (!canExecute) return "Requires the itsm.change:execute permission.";
  if (isChangeApprover(change, username) && isHighRiskChange(change))
    return "You approved this high-risk change — the approver cannot execute it (separation of duties, rule R2).";
  if (
    change.lifecycleState !== "approved" &&
    change.lifecycleState !== "scheduled"
  )
    return `Only an approved or scheduled change can be executed (this change is ${changeLifecycleLabel(change.lifecycleState)}).`;
  if (change.approvalState !== "approved")
    return `The approval is ${changeApprovalLabel(change.approvalState)} — execution requires an approved approval.`;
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

/** Material fields (change doc §5.6): editing one after approval
 *  voids the approval (revalidation-required). Shown to the operator
 *  before they edit, so nobody is surprised. */
export const MATERIAL_FIELDS = [
  "configurationItemIds",
  "scheduledStart",
  "scheduledEnd",
  "implementationPlan",
  "riskLevel",
  "changeType",
] as const;

/* ---------- Create-from-incident prefill (in-memory only) ----------
 * The Incident detail page sets this, then navigates to /app/changes;
 * the Changes page consumes it once to open the pre-filled create
 * form. Never persisted. */
export interface ChangePrefill {
  origin: "incident";
  incidentNumber: string;
  incidentId: string;
  title: string;
  description: string;
  configurationItemIds: string[];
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
