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
  IncidentCategory,
  IncidentLifecycleState,
  IncidentPriority,
  IncidentResolutionCode,
  Role,
  UserSummary,
} from "../../shared/ipc";
import { PREVIEW_INCIDENT } from "./api";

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
