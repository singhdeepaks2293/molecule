/**
 * ITSM Step 4 — shared renderer helpers (presentation only).
 *
 * Covers problems (§4.3), service requests + catalog (§4.4/§4.6),
 * CMDB (§4.5, D-04 list-first), SLA (§4.7) and knowledge (§4.8)
 * from `docs/itsm/MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md`,
 * `MOLECULE_ITSM_CMDB_MODEL.md` and
 * `MOLECULE_ITSM_CMDB_SCOPE_NOTE.md`.
 *
 * CONTRACT STATUS — READ BEFORE EDITING: Track A landed the Step 4
 * engine (migration v4, commit 7e9e326; engine, commit 135d93a;
 * fixes, commit f90387e). The record shapes below are RECONCILED
 * AGAINST THE LIVE ENGINE — probed 2026-12-01 via six stdio
 * JSON-RPC probe runs against the real binary (see
 * `src/renderer/lib/step4Api.ts` for the method table). Field names
 * follow the engine serializers exactly. The engine is the sole
 * authority; if the engine and this file ever disagree, the engine
 * wins and this file is the bug.
 *
 * Known engine limitation, probed live: `itsm.sla.updatePolicy`
 * and `itsm.sla.updateCalendar` return UNKNOWN "Internal engine
 * error" (the SQL references an `updated_by` column the v4 tables
 * do not have — rust/src/itsm_step4.rs:7604 and :7912). The UI
 * wires the edit forms anyway and surfaces the failure honestly.
 *
 * No fake data: every "preview" row in this file is labelled
 * synthetic design-preview data and is only ever shown when
 * VITE_DESIGN_PREVIEW=1. With a real engine, lists come from the
 * engine or show an honest empty / unavailable state.
 */
import { formatDateTime } from "./itsm";

/** Re-export for pages that need the shared date formatter. */
export { formatDateTime };

/* ---------- Permissions (Step 1 permission matrix, D-01) ---------- */

export const PERM_PROBLEM_READ = "itsm.problem:read";
export const PERM_PROBLEM_WRITE = "itsm.problem:write";
export const PERM_REQUEST_READ = "itsm.request:read";
export const PERM_REQUEST_WRITE = "itsm.request:write";
export const PERM_CMDB_READ = "itsm.cmdb:read";
export const PERM_CMDB_WRITE = "itsm.cmdb:write";
export const PERM_CATALOG_READ = "itsm.catalog:read";
export const PERM_CATALOG_WRITE = "itsm.catalog:write";
export const PERM_SLA_READ = "itsm.sla:read";
export const PERM_SLA_MANAGE = "itsm.sla:manage";
export const PERM_KNOWLEDGE_READ = "itsm.knowledge:read";
export const PERM_KNOWLEDGE_WRITE = "itsm.knowledge:write";
export const PERM_APPROVAL_DECIDE = "itsm.approval:decide";
export const PERM_RECORD_DELETE = "itsm.record:delete";

/* ================= Problems (§4.3) ================= */

export type ProblemLifecycleState =
  | "new"
  | "investigating"
  | "root-cause-identified"
  | "known-error"
  | "fix-in-progress"
  | "resolved"
  | "closed"
  | "cancelled";

export type ProblemCauseCategory =
  | "hardware"
  | "software-bug"
  | "configuration"
  | "capacity"
  | "process"
  | "vendor"
  | "environmental"
  | "unknown";

export type ProblemResolutionCode =
  | "fixed"
  | "workaround-applied"
  | "known-error"
  | "vendor-fix"
  | "no-fault-found";

/** One incident linked to a problem, as embedded by the engine
 *  (`problem_json` — probed 2026-12-01). The engine embeds the
 *  incident's number, title and state, not a join row. */
export interface ProblemLinkedIncident {
  id: string;
  number: string;
  title: string;
  lifecycleState: string;
}

/** One activity entry on a problem, as returned by
 *  `itsm.problem.listActivities` (probed 2026-12-01). There is no
 *  problem id/number on the row; `kind` is an engine string and
 *  `body`/`visibility` are always present. */
export interface ProblemActivity {
  id: string;
  kind: string;
  actor: string;
  body: string;
  visibility: "internal" | "requester-visible";
  createdAt: string;
}

/** Action item on a problem — embedded in the problem record by
 *  the engine (`problem_json`, probed 2026-12-01). The engine key
 *  is `ownerId` (a username), the due field is `dueDate`, and the
 *  item carries `evidence`; there is no `assigneeId`, `dueAt` or
 *  `completedAt`. State starts at "pending". */
export interface ProblemActionItem {
  id: string;
  title: string;
  ownerId?: string | null;
  /* Engine update_action_item accepts pending / in-progress / done /
   *  blocked / cancelled (itsm_step4.rs:2707). */
  state: "pending" | "in-progress" | "done" | "blocked" | "cancelled";
  dueDate?: string | null;
  evidence?: string | null;
  createdBy: string;
  createdAt: string;
  updatedAt: string;
}

/** Evidence kind — the engine union (Track A v6, ipc.ts). */
export type ProblemEvidenceKind = "log" | "config" | "ticket" | "capture" | "other";

export function problemEvidenceKindLabel(k: ProblemEvidenceKind | string): string {
  switch (k) {
    case "log":
      return "Log";
    case "config":
      return "Config";
    case "ticket":
      return "Ticket";
    case "capture":
      return "Capture";
    case "other":
      return "Other";
    default:
      return k;
  }
}

/** Evidence reference on a problem — embedded in the problem
 *  record by the engine (`problem_json`, probed 2026-12-01). The
 *  engine key for the free-text note is `note`, and every row
 *  carries a `kind` from the engine union. */
export interface ProblemEvidence {
  id: string;
  kind: ProblemEvidenceKind;
  reference: string;
  note?: string | null;
  createdBy: string;
  createdAt: string;
}

export interface Problem {
  id: string;
  number: string;
  version: number;
  title: string;
  description: string;
  /* No `category` and no `priority`: neither the domain model
   * §2.3 nor the engine (itsm_problems has neither column) gives
   * problems one. */
  ownerId?: string | null;
  assignmentGroup?: string | null;
  /** Engine `investigation_team_json`. */
  investigationTeam: string[];
  lifecycleState: ProblemLifecycleState;
  approvalState: string;
  executionState: string;
  verificationState: string;
  rootCause?: string | null;
  causeCategory?: ProblemCauseCategory | null;
  workaround?: string | null;
  knownError: boolean;
  fixChangeId?: string | null;
  /** Engine `resolution_code` / `resolution_notes`. */
  resolutionCode?: ProblemResolutionCode | string | null;
  resolutionNotes?: string | null;
  impactAssessment?: string | null;
  trendNotes?: string | null;
  /** Engine `affected_services_json`. */
  affectedServices: string[];
  /** Engine `review_cadence_days` (default 30) / `next_review_at`.
   *  Domain model §2.3: problems carry a review cadence, not an
   *  incident-style response/resolution SLA. */
  reviewCadenceDays: number;
  nextReviewAt?: string | null;
  /** Incidents linked to this problem, embedded by the engine.
   *  Linking is problem-side only (`itsm.problem.linkIncident`
   *  also sets the incident's `linkedProblemId`). */
  linkedIncidents: ProblemLinkedIncident[];
  /** Engine `configuration_item_ids_json`. */
  configurationItemIds: string[];
  /** Action items, embedded by the engine. */
  actionItems: ProblemActionItem[];
  /** Evidence references, embedded by the engine. */
  evidence: ProblemEvidence[];
  reopenCount: number;
  cancelledReason?: string | null;
  resolvedAt?: string | null;
  closedAt?: string | null;
  source: string;
  externalId?: string | null;
  originSystem: string;
  originInstance: string;
  ownership: string;
  createdBy: string;
  createdAt: string;
  updatedBy: string;
  updatedAt: string;
  deletedAt?: string | null;
  deletedBy?: string | null;
  customFields: Record<string, unknown>;
}

export const PROBLEM_STATES: ProblemLifecycleState[] = [
  "new",
  "investigating",
  "root-cause-identified",
  "known-error",
  "fix-in-progress",
  "resolved",
  "closed",
  "cancelled",
];

export const PROBLEM_CAUSE_CATEGORIES: ProblemCauseCategory[] = [
  "hardware",
  "software-bug",
  "configuration",
  "capacity",
  "process",
  "vendor",
  "environmental",
  "unknown",
];

export const PROBLEM_RESOLUTION_CODES: ProblemResolutionCode[] = [
  "fixed",
  "workaround-applied",
  "known-error",
  "vendor-fix",
  "no-fault-found",
];

/** Legal next states per current state — ENGINE-ENFORCED, probed
 *  live 2026-12-01 (`transition_problem` in
 *  rust/src/itsm_step4.rs). The engine error names the legal next
 *  states when a transition is illegal; this map only decides
 *  which buttons the UI offers. Note: `closed` is NOT terminal —
 *  it reopens to `investigating` — and `resolved` also reopens to
 *  `investigating`. Root cause / known error / fix-in-progress are
 *  entered through their dedicated methods (`recordRootCause`,
 *  `markKnownError`, `linkChange` + transition), not through the
 *  generic transition. */
export const PROBLEM_ALLOWED_NEXT: Record<ProblemLifecycleState, ProblemLifecycleState[]> = {
  new: ["investigating", "cancelled"],
  investigating: ["root-cause-identified", "cancelled"],
  "root-cause-identified": ["known-error", "fix-in-progress", "cancelled"],
  "known-error": ["fix-in-progress", "resolved", "cancelled"],
  "fix-in-progress": ["resolved", "cancelled"],
  resolved: ["closed", "investigating", "cancelled"],
  closed: ["investigating"],
  cancelled: [],
};

export function problemResolutionCodeLabel(c: ProblemResolutionCode | string | null | undefined): string {
  switch (c) {
    case "fixed":
      return "Fixed";
    case "workaround-applied":
      return "Workaround applied";
    case "known-error":
      return "Known error";
    case "vendor-fix":
      return "Vendor fix";
    case "no-fault-found":
      return "No fault found";
    default:
      return c ?? "Not resolved";
  }
}

export function problemStateLabel(s: ProblemLifecycleState | string): string {
  switch (s) {
    case "new":
      return "New";
    case "investigating":
      return "Investigating";
    case "root-cause-identified":
      return "Root Cause Identified";
    case "known-error":
      return "Known Error";
    case "fix-in-progress":
      return "Fix in Progress";
    case "resolved":
      return "Resolved";
    case "closed":
      return "Closed";
    case "cancelled":
      return "Cancelled";
    default:
      return "Unknown state";
  }
}

export function problemCauseLabel(c: ProblemCauseCategory | string | null | undefined): string {
  switch (c) {
    case "hardware":
      return "Hardware";
    case "software-bug":
      return "Software bug";
    case "configuration":
      return "Configuration";
    case "capacity":
      return "Capacity";
    case "process":
      return "Process";
    case "vendor":
      return "Vendor";
    case "environmental":
      return "Environmental";
    case "unknown":
      return "Unknown";
    default:
      return c ? "Unknown cause" : "Not recorded";
  }
}

export function problemActivityKindLabel(k: string): string {
  switch (k) {
    case "created":
      return "Created";
    case "transition":
      return "State change";
    case "comment":
      return "Comment";
    case "root-cause":
      return "Root cause recorded";
    case "known-error":
      return "Known error declared";
    case "link":
      return "Linked";
    case "unlink":
      return "Unlinked";
    case "reopened":
      return "Reopened";
    case "cancelled":
      return "Cancelled";
    default:
      return k.replace(/[-_]/g, " ").replace(/\b\w/g, (c) => c.toUpperCase());
  }
}

/** Gate text shown next to a transition the UI cannot offer yet
 *  because a prerequisite is missing (engine-enforced, probed
 *  2026-12-01). The dedicated dialogs (`recordRootCause`,
 *  `markKnownError`, resolve) collect their own prerequisites;
 *  this gate covers the generic transition path. */
export function problemTransitionGate(
  problem: Problem,
  to: ProblemLifecycleState,
): string | null {
  if (to === "investigating" && problem.linkedIncidents.length === 0) {
    return "Investigating requires an owner and at least one linked incident (or a documented proactive trigger).";
  }
  if (to === "root-cause-identified" && !problem.rootCause?.trim()) {
    return "Root Cause Identified requires a root-cause statement and a cause category — record the root cause first.";
  }
  if (to === "known-error" && !problem.workaround?.trim()) {
    return "Known Error requires a workaround — declare it with the workaround first.";
  }
  if (to === "fix-in-progress" && !problem.fixChangeId) {
    return "Fix in Progress requires a linked fix change — the fix is a change, never an unrecorded action.";
  }
  return null;
}

/* ================= Service requests (§4.4) ================= */

export type RequestLifecycleState =
  | "submitted"
  | "triaged"
  | "awaiting-approval"
  | "approved"
  | "in-fulfilment"
  | "fulfilled"
  | "closed"
  | "rejected"
  | "cancelled";

export type FulfilmentTaskState =
  | "pending"
  | "in-progress"
  | "done"
  | "blocked"
  | "skipped";

/** One fulfilment task on a request, as embedded by the engine
 *  (`request_json` — probed 2026-12-01). Tasks are materialised
 *  by `itsm.request.startFulfilment` from the catalog item's
 *  task titles; the order response carries an empty list. The
 *  engine key is `ownerId` (the item's fulfilment group), the
 *  task carries its `position`, and there is no `description`,
 *  `assigneeId` or `completedAt`. `skippedReason` is the `reason`
 *  passed to `updateTask` when the task was skipped (engine
 *  emits it since Track A v6). */
export interface FulfilmentTask {
  id: string;
  position: number;
  title: string;
  ownerId?: string | null;
  state: FulfilmentTaskState;
  /** Ids of tasks that must be done before this one can start. */
  dependsOn: string[];
  evidence?: string | null;
  skippedReason?: string | null;
  createdBy: string;
  createdAt: string;
  updatedAt: string;
}

/** One activity entry on a request, as returned by
 *  `itsm.request.listActivities` (probed 2026-12-01). Same shape
 *  as ProblemActivity: no request id/number on the row, `kind`
 *  is an engine string, `body`/`visibility` always present. */
export interface RequestActivity {
  id: string;
  kind: string;
  actor: string;
  body: string;
  visibility: "internal" | "requester-visible";
  createdAt: string;
}

/** One attachment reference on a request, as returned by
 *  `itsm.request.listAttachments` (probed 2026-12-01).
 *  Attachments are references only (fileName, size, SHA-256
 *  contentHash, externalRef) — never file blobs. */
export interface RequestAttachment {
  id: string;
  fileName: string;
  sizeBytes: number;
  contentHash: string;
  externalRef: string;
  uploadedBy: string;
  uploadedAt: string;
}

export interface ServiceRequest {
  id: string;
  number: string;
  version: number;
  title: string;
  description: string;
  catalogItemId?: string | null;
  catalogItemVersion?: number | null;
  /** Engine `request_type`: the catalog item id (e.g. "cat-vlan")
   *  for catalog orders, "uncatalogued" otherwise — NOT the
   *  category. */
  requestType: string;
  requesterId: string;
  requestedForId?: string | null;
  assigneeId?: string | null;
  assignmentGroup?: string | null;
  lifecycleState: RequestLifecycleState;
  approvalState: string;
  /** Engine `approval_instance_id` (reusable approval service). */
  approvalInstanceId?: string | null;
  executionState: string;
  verificationState: string;
  requestedFields: Record<string, unknown>;
  fulfilmentTasks: FulfilmentTask[];
  fulfilmentEvidence?: string | null;
  cost?: number | null;
  costCurrency?: string | null;
  dueDate?: string | null;
  slaPolicyId?: string | null;
  responseDueAt?: string | null;
  fulfilmentDueAt?: string | null;
  responseBreached: boolean;
  fulfilmentBreached: boolean;
  slaPaused: boolean;
  totalPausedMinutes: number;
  slaStatus?: string | null;
  slaEvaluatedAt?: string | null;
  slaPauseStartedAt?: string | null;
  linkedChangeId?: string | null;
  linkedIncidentId?: string | null;
  /** Engine `configuration_item_ids_json`. */
  configurationItemIds: string[];
  /** Engine `rejected_reason` (not `rejectionReason`). */
  rejectedReason?: string | null;
  cancelledReason?: string | null;
  /** Engine `closed_reason`. */
  closedReason?: string | null;
  reopenCount: number;
  /** Engine `fulfilled_at` (not `resolvedAt` — requests fulfil). */
  fulfilledAt?: string | null;
  closedAt?: string | null;
  source: string;
  externalId?: string | null;
  originSystem: string;
  originInstance: string;
  ownership: string;
  createdBy: string;
  createdAt: string;
  updatedBy: string;
  updatedAt: string;
  deletedAt?: string | null;
  deletedBy?: string | null;
  customFields: Record<string, unknown>;
}

export const REQUEST_STATES: RequestLifecycleState[] = [
  "submitted",
  "triaged",
  "awaiting-approval",
  "approved",
  "in-fulfilment",
  "fulfilled",
  "closed",
  "rejected",
  "cancelled",
];

/** Legal next states per current state — ENGINE-ENFORCED, probed
 *  live 2026-12-01 (`transition_request` in
 *  rust/src/itsm_step4.rs). Note: `closed` is NOT terminal — it
 *  reopens to `in-fulfilment` — and `fulfilled` also returns to
 *  `in-fulfilment`. Triage / approval / fulfilment are entered
 *  through their dedicated methods (`triage`, `requestApproval`,
 *  `decideApproval`, `startFulfilment`), not the generic
 *  transition. */
export const REQUEST_ALLOWED_NEXT: Record<RequestLifecycleState, RequestLifecycleState[]> = {
  submitted: ["triaged", "cancelled"],
  triaged: ["awaiting-approval", "approved", "cancelled"],
  "awaiting-approval": ["approved", "rejected", "cancelled"],
  approved: ["in-fulfilment", "cancelled"],
  "in-fulfilment": ["fulfilled", "cancelled"],
  fulfilled: ["closed", "in-fulfilment"],
  closed: ["in-fulfilment"],
  rejected: [],
  cancelled: [],
};

export function requestStateLabel(s: RequestLifecycleState): string {
  switch (s) {
    case "submitted":
      return "Submitted";
    case "triaged":
      return "Triaged";
    case "awaiting-approval":
      return "Awaiting Approval";
    case "approved":
      return "Approved";
    case "in-fulfilment":
      return "In Fulfilment";
    case "fulfilled":
      return "Fulfilled";
    case "closed":
      return "Closed";
    case "rejected":
      return "Rejected";
    case "cancelled":
      return "Cancelled";
    default:
      return "Unknown state";
  }
}

export function fulfilmentTaskStateLabel(s: FulfilmentTaskState): string {
  switch (s) {
    case "pending":
      return "Pending";
    case "in-progress":
      return "In Progress";
    case "done":
      return "Done";
    case "blocked":
      return "Blocked";
    case "skipped":
      return "Skipped";
  }
}

export function requestActivityKindLabel(k: string): string {
  switch (k) {
    case "created":
      return "Created";
    case "transition":
      return "State change";
    case "comment":
      return "Comment";
    case "approval":
      return "Approval";
    case "task":
      return "Fulfilment task";
    case "link":
      return "Linked";
    case "reopened":
      return "Reopened";
    case "cancelled":
      return "Cancelled";
    default:
      return k.replace(/[-_]/g, " ").replace(/\b\w/g, (c) => c.toUpperCase());
  }
}

/** Whether a task may start: every dependency is done or skipped. */
export function fulfilmentTaskBlockedBy(
  task: FulfilmentTask,
  tasks: FulfilmentTask[],
): FulfilmentTask[] {
  const byId = new Map(tasks.map((t) => [t.id, t]));
  return (task.dependsOn ?? [])
    .map((id) => byId.get(id))
    .filter((t): t is FulfilmentTask => !!t && t.state !== "done" && t.state !== "skipped");
}

/** A request may be fulfilled only when every non-skipped task is done. */
export function requestFulfilmentReady(request: ServiceRequest): boolean {
  return request.fulfilmentTasks.every(
    (t) => t.state === "done" || t.state === "skipped",
  );
}

/* ================= CMDB (§4.5, D-04) ================= */

/** Phase-1 concrete classes (D-04): device, server, service,
 *  network, application. The full class tree (CMDB Model §2.1)
 *  also has Endpoint / OperatingSystem / Location / Organisation /
 *  Document-Policy branches — deferred, not deleted. */
export type CiClass =
  | "device"
  | "server"
  | "service"
  | "network"
  | "application";

export const CI_CLASSES: CiClass[] = [
  "device",
  "server",
  "service",
  "network",
  "application",
];

/** Concrete subclasses the CMDB Model §2.1 lists under the five
 *  phase-1 classes. The UI offers these as the class picker; the
 *  engine's class definitions are authoritative. */
/* Reconciled against migration v4: the seeds use kebab-case class
 *  names. `network` is an ABSTRACT parent in the seeds — a CI is
 *  never class `network` itself, only link / vlan / subnet /
 *  ip-address / vpn-tunnel. `device`, `server`, `service` and
 *  `application` are concrete; their children are listed here.
 *  The engine's `itsm_cmdb_classes` rows are authoritative; this
 *  map is the UI's fallback until `listCiClasses` lands. */
export const CI_CLASS_CHILDREN: Record<CiClass, string[]> = {
  device: ["switch", "router", "firewall", "wireless-controller", "access-point"],
  server: ["physical-server", "virtual-machine"],
  service: ["network-service", "service-offering"],
  network: ["link", "vlan", "subnet", "ip-address", "vpn-tunnel"],
  application: ["business-application"],
};

/** Display names for the v4 seed classes (seed `display_name`). */
export const CI_CLASS_LABELS: Record<string, string> = {
  "configuration-item": "Configuration Item",
  hardware: "Hardware",
  "network-device": "Network Device",
  device: "Device",
  switch: "Switch",
  router: "Router",
  firewall: "Firewall",
  "wireless-controller": "Wireless Controller",
  "access-point": "Access Point",
  server: "Server",
  "physical-server": "Physical Server",
  "virtual-machine": "Virtual Machine",
  logical: "Logical",
  service: "Service",
  "network-service": "Network Service",
  "service-offering": "Service Offering",
  network: "Network",
  link: "Link",
  vlan: "VLAN",
  subnet: "Subnet",
  "ip-address": "IP Address",
  "vpn-tunnel": "VPN Tunnel",
  application: "Application",
  "business-application": "Business Application",
};

export type CiStatus =
  | "operational"
  | "degraded"
  | "down"
  | "maintenance"
  | "decommissioned"
  | "unknown";

export type CiOperationalState = "in-service" | "out-of-service" | "standby";

export type CiCriticality = "low" | "medium" | "high" | "critical";

export type CiLifecycleState =
  | "proposed"
  | "active"
  | "maintenance"
  | "decommissioned"
  | "superseded"
  | "cancelled";

export type CiConfidence =
  | "unverified"
  | "single-source"
  | "multi-source"
  | "verified";

/** One record linked to a CI, as embedded by the engine
 *  (`ci_json` — probed 2026-12-01). */
export interface CiLinkedRecord {
  recordType: "incident" | "change";
  recordId: string;
  number: string;
}

export interface ConfigurationItem {
  id: string;
  number: string;
  version: number;
  name: string;
  displayName?: string | null;
  description?: string | null;
  ciClass: string;
  ciClassVersion: number;
  /** Typed attributes per the class definition. Unknown keys are
   *  refused at creation; values are validated per type.
   *  Attributes are INHERITED through the parent chain (a switch
   *  accepts `managementIp`/`model`/`osVersion` from
   *  `network-device`). */
  attributes: Record<string, unknown>;
  status: CiStatus;
  operationalState: CiOperationalState;
  criticality: CiCriticality;
  ownerId?: string | null;
  ownerGroup?: string | null;
  /** Phase 1: plain-text site (Location classes deferred, scope
   *  note §2.2). */
  site?: string | null;
  serialNumber?: string | null;
  assetTag?: string | null;
  discoverySource?: string | null;
  lastVerifiedAt?: string | null;
  confidence: CiConfidence;
  lifecycleState: CiLifecycleState;
  supersededById?: string | null;
  /** Relationships this CI participates in, embedded by the
   *  engine with `role` ("from"/"to") and `otherCiId` from this
   *  CI's point of view. */
  relationships: CiRelationship[];
  /** Incidents/changes linked to this CI, embedded by the engine. */
  linkedRecords: CiLinkedRecord[];
  source: string;
  externalId?: string | null;
  originSystem: string;
  originInstance: string;
  ownership: string;
  createdBy: string;
  createdAt: string;
  updatedBy: string;
  updatedAt: string;
  deletedAt?: string | null;
  deletedBy?: string | null;
  customFields: Record<string, unknown>;
}

export type CiRelationshipType =
  | "depends-on"
  | "hosted-on"
  | "connected-to"
  | "member-of";

export const CI_RELATIONSHIP_TYPES: CiRelationshipType[] = [
  "depends-on",
  "hosted-on",
  "connected-to",
  "member-of",
];

/** One CMDB relationship, as returned by the engine (probed
 *  2026-12-01). `listRelationships` rows carry `attributes` and
 *  no `role`/`otherCiId`; the relationships embedded in a CI
 *  (`ci_json`) add `role` ("from"/"to") and `otherCiId` from that
 *  CI's point of view. The `fromCiName`/`toCiName`/`fromCiNumber`/
 *  `toCiNumber` fields are resolved by the UI from the CI ids. */
export interface CiRelationship {
  id: string;
  type: CiRelationshipType;
  fromCiId: string;
  toCiId: string;
  attributes?: Record<string, unknown> | null;
  /** Present only on the relationships embedded in a CI. */
  role?: "from" | "to";
  /** Present only on the relationships embedded in a CI. */
  otherCiId?: string;
  fromCiName?: string | null;
  toCiName?: string | null;
  fromCiNumber?: string | null;
  toCiNumber?: string | null;
  createdBy: string;
  createdAt: string;
}

/** One CMDB class definition, as returned by the engine
 *  (`cmdb_class_json` — probed 2026-12-01). The engine key is
 *  `className` (there is no `id`), and the row carries its
 *  `lifecycleStates` and `abstract` flag. Attributes include
 *  inherited ones. */
export interface CiClassDefinition {
  className: string;
  parentClass?: string | null;
  displayName: string;
  description?: string | null;
  /* Seed shape: {"key","label","type","required","minValue?",
   *  "maxValue?"}. Types include ip-address / subnet /
   *  ci-reference (scope note OPEN-2 resolved by the seeds: the
   *  typed fields ARE in v4). */
  attributes: Array<{
    key: string;
    label: string;
    type: string;
    required: boolean;
    minValue?: number | null;
    maxValue?: number | null;
  }>;
  /* Seed shape: a plain list of relationship type names. */
  allowedRelationships: CiRelationshipType[];
  lifecycleStates: CiLifecycleState[];
  abstract: boolean;
  version: number;
  active: boolean;
}

export const CI_STATUSES: CiStatus[] = [
  "operational",
  "degraded",
  "down",
  "maintenance",
  "decommissioned",
  "unknown",
];

/** Statuses the create form may offer (probed 2026-12-01): the
 *  engine refuses `operational` on create — "A CI whose state has
 *  never been confirmed is 'unknown', never 'operational'". */
export const CI_CREATE_STATUSES: CiStatus[] = [
  "unknown",
  "degraded",
  "down",
  "maintenance",
  "decommissioned",
];

export const CI_LIFECYCLE_STATES: CiLifecycleState[] = [
  "proposed",
  "active",
  "maintenance",
  "decommissioned",
  "superseded",
  "cancelled",
];

export const CI_CRITICALITIES: CiCriticality[] = [
  "low",
  "medium",
  "high",
  "critical",
];

/** Legal next states per current state — ENGINE-ENFORCED, probed
 *  live 2026-12-01 (`transition_ci` in rust/src/itsm_step4.rs).
 *  Two engine rules the transition dialog must honour: activating
 *  a CI requires an owner (`ownerId` or `ownerGroup`), and
 *  returning from maintenance requires a re-confirmed status
 *  (`operational`/`degraded`/`down`). */
export const CI_ALLOWED_NEXT: Record<CiLifecycleState, CiLifecycleState[]> = {
  proposed: ["active", "cancelled"],
  active: ["maintenance", "decommissioned", "superseded"],
  maintenance: ["active", "decommissioned"],
  decommissioned: [],
  superseded: [],
  cancelled: [],
};

export function ciClassLabel(c: string): string {
  return CI_CLASS_LABELS[c] ?? c;
}

export function ciStatusLabel(s: CiStatus): string {
  switch (s) {
    case "operational":
      return "Operational";
    case "degraded":
      return "Degraded";
    case "down":
      return "Down";
    case "maintenance":
      return "Maintenance";
    case "decommissioned":
      return "Decommissioned";
    case "unknown":
      return "Unknown";
    default:
      return "Unknown status";
  }
}

export function ciLifecycleLabel(s: CiLifecycleState): string {
  switch (s) {
    case "proposed":
      return "Proposed";
    case "active":
      return "Active";
    case "maintenance":
      return "Maintenance";
    case "decommissioned":
      return "Decommissioned";
    case "superseded":
      return "Superseded";
    case "cancelled":
      return "Cancelled";
    default:
      return "Unknown lifecycle";
  }
}

export function ciCriticalityLabel(c: CiCriticality): string {
  switch (c) {
    case "low":
      return "Low";
    case "medium":
      return "Medium";
    case "high":
      return "High";
    case "critical":
      return "Critical";
    default:
      return "Unknown criticality";
  }
}

export function ciConfidenceLabel(c: CiConfidence): string {
  switch (c) {
    case "unverified":
      return "Unverified";
    case "single-source":
      return "Single source";
    case "multi-source":
      return "Multi-source";
    case "verified":
      return "Verified";
    default:
      return "Unknown confidence";
  }
}

export function ciRelationshipLabel(t: CiRelationshipType): string {
  switch (t) {
    case "depends-on":
      return "Depends on";
    case "hosted-on":
      return "Hosted on";
    case "connected-to":
      return "Connected to";
    case "member-of":
      return "Member of";
    default:
      return "Unknown relationship";
  }
}

/** Result types for the CMDB traversal / duplicate / recurrence /
 *  SLA-evaluate calls — defined once in `src/shared/ipc.ts`
 *  (probed wire shapes) and re-exported here for the pages. */
export type {
  CatalogCategoryCount,
  CiBlastRadiusResult,
  CiDuplicateCandidate,
  CiDuplicateResult,
  CiReconcileResult,
  CiTopologyResult,
  CmdbReconConflict,
  ProblemRecurrence,
  SlaEvaluateResult,
} from "../../shared/ipc";

/** Directional reading of a relationship from one CI's point of
 *  view (scope note §5.1). `connected-to` is symmetric: stored
 *  once, readable from either end. */
export function relationshipDirectionLabel(
  rel: CiRelationship,
  ciId: string,
): string {
  if (rel.type === "connected-to") return "Connected to";
  if (rel.fromCiId === ciId) {
    switch (rel.type) {
      case "depends-on":
        return "Depends on";
      case "hosted-on":
        return "Hosted on";
      case "member-of":
        return "Member of";
    }
  }
  switch (rel.type) {
    case "depends-on":
      return "Depended on by";
    case "hosted-on":
      return "Hosts";
    case "member-of":
      return "Has member";
  }
}

/* ================= Service catalog (§4.6) ================= */

/* Engine vocabulary (probed 2026-12-01): text / integer / enum /
 *  date / boolean / ip-address / subnet / user-reference /
 *  ci-reference (+ the UI's mac-address / hostname /
 *  secret-reference for admin-defined items). The JSON key is
 *  `type`, not `fieldType`; integer/enum carry minValue/maxValue.
 *  Only `key`/`label`/`type`/`required`/`options`/`minValue`/
 *  `maxValue`/`maxLength` survive the engine's validator —
 *  `helpText`, `defaultValue` and conditional-field keys
 *  (`dependsOnKey`/`dependsOnValue`) are DROPPED on create/update
 *  and never round-trip, so the UI does not offer them: a rule
 *  the engine cannot store must not be editable. (Needs a
 *  Track A / user decision if conditional fields must persist.) */
export type CatalogFieldType =
  | "text"
  | "integer"
  | "enum"
  | "date"
  | "boolean"
  | "ip-address"
  | "subnet"
  | "user-reference"
  | "ci-reference"
  | "mac-address"
  | "hostname"
  | "secret-reference";

export interface CatalogFieldDefinition {
  key: string;
  label: string;
  type: CatalogFieldType;
  /** Absent on the wire when the field was created without it. */
  required?: boolean;
  options?: string[];
  minValue?: number | null;
  maxValue?: number | null;
  maxLength?: number | null;
}

export interface CatalogItem {
  id: string;
  name: string;
  description: string;
  category: string;
  subcategory?: string | null;
  version: number;
  active: boolean;
  ownerGroup?: string | null;
  supportGroup?: string | null;
  /* Engine `form_fields_json` → `formFields` (camelCase convention). */
  formFields: CatalogFieldDefinition[];
  approvalRequired: boolean;
  /** Engine `approval_policy_json` — a policy object, not an id.
   *  Seed shape: {"type":"single","steps":[{"deciders":{"roles":
   *  ["Approver"]}}],"expiryMinutes":4320}. */
  approvalPolicy?: CatalogApprovalPolicy | null;
  /** Engine `auto_approve_when_json` — a JSON rule, not a string. */
  autoApproveWhen?: Record<string, unknown> | null;
  fulfilmentType: "manual" | "automated" | "mixed";
  fulfilmentTasks: Array<{ title: string; dependsOn?: string[] }>;
  /** Engine `expected_duration_minutes` — minutes, not a string. */
  expectedDurationMinutes?: number | null;
  fulfilmentGroup?: string | null;
  cost?: number | null;
  costCurrency?: string | null;
  slaPolicyId?: string | null;
  visibleToRoles: string[];
  createdBy: string;
  createdAt: string;
  updatedAt: string;
  /** Engine `deactivated_at` / `deactivated_by`. */
  deactivatedAt?: string | null;
  deactivatedBy?: string | null;
}

/** Approval policy as stored in `approval_policy_json` (probed
 *  2026-12-01). NOTE: the create/update INPUT key is `policy`;
 *  the output key is `approvalPolicy`. Types: single /
 *  sequential / parallel / quorum (`quorumThreshold` required
 *  for quorum). Default when omitted: single-step Approver,
 *  expiry 4320 minutes. */
export interface CatalogApprovalPolicy {
  type?: string;
  steps?: Array<{
    deciders?: { roles?: string[]; users?: string[] };
  }>;
  expiryMinutes?: number;
  quorumThreshold?: number;
}

export const CATALOG_CATEGORIES = [
  "network",
  "access",
  "software",
  "hardware",
  "information",
] as const;

export function catalogFieldTypeLabel(t: CatalogFieldType): string {
  switch (t) {
    case "text":
      return "Text";
    case "integer":
      return "Integer";
    case "enum":
      return "Choice";
    case "date":
      return "Date";
    case "boolean":
      return "Yes / No";
    case "ip-address":
      return "IP address";
    case "subnet":
      return "Subnet";
    case "user-reference":
      return "User";
    case "ci-reference":
      return "Configuration item";
    case "mac-address":
      return "MAC address";
    case "hostname":
      return "Hostname";
    case "secret-reference":
      return "Secret reference";
    default:
      return "Unknown field type";
  }
}

export function fulfilmentTypeLabel(t: CatalogItem["fulfilmentType"]): string {
  switch (t) {
    case "manual":
      return "Manual";
    case "automated":
      return "Automated";
    case "mixed":
      return "Mixed";
    default:
      return "Unknown fulfilment";
  }
}

/* NOTE: there is no `catalogFieldVisible` helper any more.
 *  Conditional form fields (`dependsOnKey`/`dependsOnValue`) do
 *  not round-trip through the engine validator (probed
 *  2026-12-01), so the order form renders every field the item
 *  defines. Restoring conditional fields needs an engine change
 *  that persists them. */

/* ================= SLA (§4.7) ================= */

/* Engine (`itsm_sla_policies`, probed 2026-12-01): three
 *  separate per-priority minute maps — `response_minutes_json`,
 *  `resolution_minutes_json`, `fulfilment_minutes_json` — keyed
 *  UPPERCASE `P1`..`P5` (lowercase `p1` is refused), one
 *  `scope_json` object, `warning_percent`, `pause_on_pending_
 *  requester`, `escalation_json`. `recordType` is validated to
 *  `incident` | `request` — problems carry a review cadence
 *  instead, never an SLA policy. No description column, no
 *  created/updated-by columns. */
export interface SlaPolicy {
  id: string;
  name: string;
  recordType: "incident" | "request";
  /** Engine `scope_json` ({} = any record of the type). */
  scope: Record<string, unknown>;
  /** Engine `response_minutes_json`, keyed UPPERCASE P1..P5. */
  responseMinutes: Record<string, number>;
  /** Engine `resolution_minutes_json` (incidents). */
  resolutionMinutes: Record<string, number>;
  /** Engine `fulfilment_minutes_json` (requests). */
  fulfilmentMinutes: Record<string, number>;
  calendarId: string;
  /** UI join: the calendar's name, resolved by the UI from the
   *  loaded calendars — the engine returns no `calendarName`. */
  calendarName?: string | null;
  /** Engine `warning_percent` (default 75, must be 1–99). */
  warningPercent: number;
  /** Engine `pause_on_pending_requester`. */
  pauseOnPendingRequester: boolean;
  /** Engine `escalation_json`, e.g. {"warningNotify":["assignment-
   *  group"],"breachNotify":["assignment-group","manager"]}. */
  escalation: Record<string, unknown>;
  active: boolean;
  version: number;
}

/* Engine (`itsm_sla_calendars`, probed 2026-12-01):
 *  `working_hours_json` maps weekday number (0 = Sunday) to a
 *  [startMinutes, endMinutes] pair — minutes since midnight, not
 *  "HH:MM" strings. {} means 24x7. `dst` is "fixed-offset" or
 *  "explicit-transitions"; `offsetMinutes` is REQUIRED on create
 *  (minutes east of UTC, e.g. 330 for Asia/Kolkata). No
 *  created/updated-by columns. */
export interface SlaCalendarWorkingHours {
  [weekday: string]: [number, number];
}

export interface SlaHoliday {
  date: string;
  name?: string;
}

export interface SlaCalendar {
  id: string;
  name: string;
  timezone: string;
  /** Engine `offset_minutes` (e.g. 330 for Asia/Kolkata). */
  offsetMinutes: number;
  dst: "fixed-offset" | "explicit-transitions";
  dstTransitions: Array<{ at: string; offsetMinutesAfter: number }>;
  workingHours: SlaCalendarWorkingHours;
  holidays: SlaHoliday[];
  version: number;
  active: boolean;
}

/** One SLA evaluation row, as returned by
 *  `itsm.sla.listEvaluations` (probed 2026-12-01). One row per
 *  (entity, target); `entityId` is a UUID — the UI resolves it
 *  to an INC-/REQ- number for display and links. `state` starts
 *  at "active" for live evaluations; the engine writes only
 *  active | warning | breached | met (Track A v6, ipc.ts) —
 *  there is no "on-track" or "paused" evaluation state. There
 *  is no `recordNumber`, `policyName`, `createdAt` or
 *  `overByMinutes` on the row — "over by" is derived from the
 *  stored `dueAt`/`breachedAt` only (see `slaOverByMinutes`). */
export type SlaEvaluationState = "active" | "warning" | "breached" | "met";

export interface SlaEvaluation {
  id: string;
  entityType: "incident" | "request";
  entityId: string;
  policyId: string;
  target: "response" | "resolution" | "fulfilment";
  dueAt?: string | null;
  state: SlaEvaluationState;
  warnedAt?: string | null;
  breachedAt?: string | null;
  pausedTotalMinutes: number;
  pauseStartedAt?: string | null;
  evaluatedAt: string;
  policyVersion?: number | null;
  calendarId?: string | null;
  calendarVersion?: number | null;
  targetMinutes?: number | null;
  warningPercent?: number | null;
  pauseOnPendingRequester?: boolean | null;
}

/** "Over by" minutes for a breached evaluation, from the STORED
 *  `dueAt`/`breachedAt` only — never the renderer clock. Null
 *  when the evaluation has not breached. */
export function slaOverByMinutes(ev: SlaEvaluation): number | null {
  if (!ev.breachedAt || !ev.dueAt) return null;
  return Math.max(
    0,
    Math.round(
      (new Date(ev.breachedAt).getTime() - new Date(ev.dueAt).getTime()) / 60000,
    ),
  );
}

export interface SlaStatus {
  /** Engine verdict: "evaluated" | "no-policy" | null/undefined = never evaluated (unknown, not no-policy). */
  slaStatus?: string | null;
  slaEvaluatedAt?: string | null;
  policyId?: string | null;
  policyName?: string | null;
  responseDueAt?: string | null;
  resolutionDueAt?: string | null;
  fulfilmentDueAt?: string | null;
  responseBreached: boolean;
  resolutionBreached: boolean;
  fulfilmentBreached: boolean;
  paused: boolean;
  totalPausedMinutes: number;
}

/** Breach / warning state for one deadline, from the engine's own
 *  clock data only — the renderer never computes SLA from its own
 *  clock (domain model §5.3). `warningAt` is supplied by the
 *  engine when it provides one; otherwise only breach is shown. */
export function slaDeadlineTone(
  dueAt: string | null | undefined,
  breached: boolean,
  warningAt?: string | null,
  nowIso?: string,
): "danger" | "warning" | "ok" | "muted" {
  if (breached) return "danger";
  if (!dueAt) return "muted";
  if (warningAt && nowIso && nowIso >= warningAt) return "warning";
  return "ok";
}

/* ================= Knowledge (§4.8) ================= */

export type KnowledgeLifecycleState =
  | "draft"
  | "review"
  | "published"
  | "expired"
  | "archived";

export type KnowledgeVisibility = "internal" | "requester-visible";

/* Engine (`itsm_knowledge_revisions`, probed 2026-12-01):
 *  title/summary/body/category/tags/visibility/state/author/
 *  reviewer/review-due/published all live on the REVISION, not
 *  the article row. The state after `submitForReview` is
 *  "review" (not "in-review"). No `change_note` column — the UI
 *  does not ask for one on edit. */
export interface KnowledgeRevision {
  id: string;
  articleId: string;
  version: number;
  title: string;
  summary: string;
  body: string;
  category: string;
  tags: string[];
  visibility: KnowledgeVisibility;
  state: KnowledgeLifecycleState;
  authorId: string;
  reviewerId?: string | null;
  reviewDueAt?: string | null;
  publishedAt?: string | null;
  createdAt: string;
}

/** One link from an article to another record, as returned by
 *  the engine (`knowledge_json` — probed 2026-12-01). */
export interface KnowledgeLink {
  id: string;
  articleVersion: number;
  targetType: string;
  targetId: string;
  createdBy: string;
  createdAt: string;
}

/* Article row + its CURRENT revision, exactly as the engine
 *  returns it (`knowledge_json` — probed 2026-12-01). The article
 *  row carries id, number, current_version, state, visibility and
 *  the feedback COUNTS only (`helpfulVotes`/`notHelpfulVotes` —
 *  `addFeedback` stores a note but there is no list endpoint, so
 *  the Feedback tab shows counts + a submit form, never a list of
 *  notes). Revision history comes from `listRevisions`, not from
 *  this record. */
export interface KnowledgeArticle {
  id: string;
  number: string;
  /** Engine `current_version`. */
  currentVersion: number;
  state: KnowledgeLifecycleState;
  visibility: KnowledgeVisibility;
  /** The current revision (nested by the engine). */
  revision: KnowledgeRevision;
  helpfulVotes: number;
  notHelpfulVotes: number;
  reviewOverdue: boolean;
  links: KnowledgeLink[];
  createdBy: string;
  createdAt: string;
  updatedBy: string;
  updatedAt: string;
  deletedAt?: string | null;
  deletedBy?: string | null;
  customFields: Record<string, unknown>;
}

export const KNOWLEDGE_STATES: KnowledgeLifecycleState[] = [
  "draft",
  "review",
  "published",
  "expired",
  "archived",
];

/* No KNOWLEDGE_ALLOWED_NEXT map: the engine has NO generic
 *  knowledge transition — lifecycle moves through dedicated
 *  methods (`submitForReview`, `publish`, `requestApproval`,
 *  `archive`, `expire`), and the detail page offers them from the
 *  current state directly. `publish` takes `reviewerId` (SoD:
 *  reviewer ≠ author, engine-enforced as PERMISSION_DENIED) and
 *  an optional `approvalId` — pass it when a pending approval for
 *  the article is known, otherwise publish does NOT gate on a
 *  pending approval. `expire` works only from `published`. */

export function knowledgeStateLabel(s: KnowledgeLifecycleState): string {
  switch (s) {
    case "draft":
      return "Draft";
    case "review":
      return "In Review";
    case "published":
      return "Published";
    case "expired":
      return "Expired";
    case "archived":
      return "Archived";
    default:
      return "Unknown state";
  }
}

export function knowledgeVisibilityLabel(v: KnowledgeVisibility): string {
  switch (v) {
    case "internal":
      return "Internal only";
    case "requester-visible":
      return "Requester-visible";
    default:
      return "Unknown visibility";
  }
}

/* ---------- Create-from-incident prefill (in-memory only) ----------
 * The Incident detail page sets this, then navigates to
 * /app/problems; the Problems page consumes it once to open the
 * pre-filled create form. Never persisted. Mirrors the change
 * prefill in lib/itsm.ts. */
export interface ProblemPrefill {
  origin: "incident";
  incidentNumber: string;
  incidentId: string;
  title: string;
  description: string;
  /* No category: problems have none (see Problem above). */
}

let pendingProblemPrefill: ProblemPrefill | null = null;

export function setPendingProblemPrefill(prefill: ProblemPrefill): void {
  pendingProblemPrefill = prefill;
}

export function takePendingProblemPrefill(): ProblemPrefill | null {
  const prefill = pendingProblemPrefill;
  pendingProblemPrefill = null;
  return prefill;
}

/* ================= Design-preview rows =================
 * Labelled synthetic data, shown ONLY when VITE_DESIGN_PREVIEW=1.
 * Never real operational data. */

/** Base provenance block shared by every preview row. */
const PREVIEW_BASE = {
  version: 1,
  source: "ui",
  externalId: null,
  originSystem: "molecule",
  originInstance: "preview",
  ownership: "molecule",
  createdBy: "preview-admin",
  createdAt: "2026-11-30T09:00:00Z",
  updatedBy: "preview-admin",
  updatedAt: "2026-11-30T09:00:00Z",
  deletedAt: null,
  deletedBy: null,
  customFields: {} as Record<string, unknown>,
};

export const PREVIEW_PROBLEM: Problem = {
  ...PREVIEW_BASE,
  id: "preview-prb-1",
  number: "PRB-000001",
  title: "Recurring uplink flaps on Site B core switch (preview)",
  description:
    "Preview problem: the Site B core uplink has flapped three times this week; incidents INC-000001 and INC-000004 share the same symptom.",
  ownerId: "preview-neteng-1",
  assignmentGroup: "Network Operations",
  investigationTeam: ["preview-neteng-1"],
  lifecycleState: "root-cause-identified",
  approvalState: "not-required",
  executionState: "not-applicable",
  verificationState: "not-applicable",
  rootCause: "Preview root cause: faulty SFP module on the uplink port; replacement ordered.",
  causeCategory: "hardware",
  workaround: "Preview workaround: fail over to the secondary uplink until the SFP is replaced.",
  knownError: true,
  fixChangeId: null,
  resolutionCode: null,
  resolutionNotes: null,
  impactAssessment: "Preview impact: Site B loses its primary uplink; secondary carries the load.",
  trendNotes: "Preview trend: flaps cluster on weekday mornings.",
  affectedServices: ["Site B core network"],
  reviewCadenceDays: 30,
  nextReviewAt: "2026-12-30T09:00:00Z",
  linkedIncidents: [
    {
      id: "preview-inc-1",
      number: "INC-000001",
      title: "Uplink flap on Site B core switch (preview)",
      lifecycleState: "resolved",
    },
  ],
  configurationItemIds: ["preview-ci-switch-b"],
  actionItems: [
    {
      id: "preview-prb-action-1",
      title: "Replace the faulty SFP module on the uplink port",
      ownerId: "preview-neteng-1",
      state: "in-progress",
      dueDate: "2026-12-03T17:00:00Z",
      evidence: null,
      createdBy: "preview-admin",
      createdAt: "2026-11-30T09:30:00Z",
      updatedAt: "2026-11-30T09:30:00Z",
    },
    {
      id: "preview-prb-action-2",
      title: "Confirm the secondary uplink carries the load during the swap",
      ownerId: "preview-neteng-1",
      state: "pending",
      dueDate: "2026-12-03T17:00:00Z",
      evidence: null,
      createdBy: "preview-admin",
      createdAt: "2026-11-30T09:30:00Z",
      updatedAt: "2026-11-30T09:30:00Z",
    },
  ],
  evidence: [
    {
      id: "preview-prb-ev-1",
      kind: "log",
      reference: "syslog site-b-core-01, interface Te1/0/1 error counters",
      note: "Preview evidence: CRC errors climb before each flap.",
      createdBy: "preview-neteng-1",
      createdAt: "2026-11-30T09:35:00Z",
    },
  ],
  reopenCount: 0,
  cancelledReason: null,
  resolvedAt: null,
  closedAt: null,
};

export const PREVIEW_PROBLEMS: Problem[] = [
  PREVIEW_PROBLEM,
  {
    ...PREVIEW_PROBLEM,
    id: "preview-prb-2",
    number: "PRB-000002",
    title: "VPN gateway CPU saturation at peak hours (preview)",
    description: "Preview problem: VPN gateway CPU exceeds 90% between 09:00 and 10:00.",
    lifecycleState: "investigating",
    rootCause: null,
    causeCategory: null,
    workaround: null,
    knownError: false,
    linkedIncidents: [],
    actionItems: [],
    evidence: [],
    createdAt: "2026-11-30T10:00:00Z",
    updatedAt: "2026-11-30T10:00:00Z",
  },
];

export const PREVIEW_REQUEST: ServiceRequest = {
  ...PREVIEW_BASE,
  id: "preview-req-1",
  number: "REQ-000001",
  title: "Provision VLAN 120 for Site B lab (preview)",
  description: "Preview request: new access VLAN for the Site B lab segment.",
  catalogItemId: "cat-vlan",
  catalogItemVersion: 1,
  requestType: "cat-vlan",
  requesterId: "preview-neteng-1",
  requestedForId: null,
  assigneeId: "preview-neteng-1",
  assignmentGroup: "Network Operations",
  lifecycleState: "in-fulfilment",
  approvalState: "approved",
  approvalInstanceId: null,
  executionState: "in-progress",
  verificationState: "not-verified",
  requestedFields: {
    vlan_id: 120,
    vlan_name: "LAB-B",
    sites: "Site B",
    svi: false,
  },
  fulfilmentTasks: [
    {
      id: "preview-task-1",
      position: 0,
      title: "Verify no VLAN id collision in CMDB for the site",
      ownerId: "preview-neteng-1",
      state: "done",
      dependsOn: [],
      evidence: "Preview evidence: no VLAN 120 at Site B.",
      createdBy: "preview-neteng-1",
      createdAt: "2026-11-30T10:30:00Z",
      updatedAt: "2026-11-30T11:00:00Z",
    },
    {
      id: "preview-task-2",
      position: 1,
      title: "Create the VLAN on the named switches",
      ownerId: "preview-neteng-1",
      state: "in-progress",
      dependsOn: ["preview-task-1"],
      evidence: null,
      createdBy: "preview-neteng-1",
      createdAt: "2026-11-30T10:30:00Z",
      updatedAt: "2026-11-30T10:30:00Z",
    },
    {
      id: "preview-task-3",
      position: 2,
      title: "Verify the VLAN is present on the named devices",
      ownerId: "preview-neteng-1",
      state: "pending",
      dependsOn: ["preview-task-2"],
      evidence: null,
      createdBy: "preview-neteng-1",
      createdAt: "2026-11-30T10:30:00Z",
      updatedAt: "2026-11-30T10:30:00Z",
    },
  ],
  fulfilmentEvidence: null,
  cost: null,
  costCurrency: null,
  dueDate: "2026-12-02T17:00:00Z",
  slaPolicyId: "sla-request-standard",
  responseDueAt: "2026-11-30T13:00:00Z",
  fulfilmentDueAt: "2026-12-02T17:00:00Z",
  responseBreached: false,
  fulfilmentBreached: false,
  slaPaused: false,
  totalPausedMinutes: 0,
  linkedChangeId: null,
  linkedIncidentId: null,
  configurationItemIds: ["preview-ci-switch-b"],
  rejectedReason: null,
  cancelledReason: null,
  closedReason: null,
  reopenCount: 0,
  fulfilledAt: null,
  closedAt: null,
};

export const PREVIEW_REQUESTS: ServiceRequest[] = [PREVIEW_REQUEST];

export const PREVIEW_CI: ConfigurationItem = {
  ...PREVIEW_BASE,
  id: "preview-ci-switch-b",
  number: "CI-000001",
  name: "site-b-core-01",
  displayName: "Site B Core Switch 01",
  description: "Preview CI: core switch at Site B.",
  ciClass: "switch",
  ciClassVersion: 1,
  attributes: {
    managementIp: "10.0.1.1",
    model: "PreviewSwitch 9300",
    osVersion: "17.9.1",
    portCount: 48,
  },
  status: "degraded",
  operationalState: "in-service",
  criticality: "high",
  ownerId: "preview-neteng-1",
  ownerGroup: "Network Operations",
  site: "Site B",
  serialNumber: "PREVIEW-SN-0001",
  assetTag: "PREVIEW-AST-0001",
  discoverySource: "manual",
  lastVerifiedAt: "2026-11-30T09:00:00Z",
  confidence: "single-source",
  lifecycleState: "active",
  supersededById: null,
  relationships: [],
  linkedRecords: [],
};

export const PREVIEW_CIS: ConfigurationItem[] = [
  PREVIEW_CI,
  {
    ...PREVIEW_CI,
    id: "preview-ci-vlan-120",
    number: "CI-000002",
    name: "vlan-120-site-b",
    displayName: "VLAN 120 — Site B lab",
    description: "Preview CI: lab VLAN at Site B.",
    ciClass: "vlan",
    attributes: { vlanId: 120 },
    status: "operational",
    criticality: "medium",
    serialNumber: null,
    assetTag: null,
    lastVerifiedAt: null,
    confidence: "unverified",
  },
  {
    ...PREVIEW_CI,
    id: "preview-ci-vpn",
    number: "CI-000003",
    name: "vpn-service",
    displayName: "VPN Service",
    description: "Preview CI: remote-access VPN service.",
    ciClass: "network-service",
    attributes: {},
    status: "operational",
    criticality: "critical",
    serialNumber: null,
    assetTag: null,
    lastVerifiedAt: "2026-11-30T08:00:00Z",
    confidence: "multi-source",
  },
];

export const PREVIEW_CI_RELATIONSHIPS: CiRelationship[] = [
  {
    id: "preview-rel-1",
    type: "depends-on",
    fromCiId: "preview-ci-vpn",
    toCiId: "preview-ci-switch-b",
    fromCiName: "vpn-service",
    toCiName: "site-b-core-01",
    fromCiNumber: "CI-000003",
    toCiNumber: "CI-000001",
    attributes: null,
    createdBy: "preview-admin",
    createdAt: "2026-11-30T09:00:00Z",
  },
  {
    id: "preview-rel-2",
    type: "hosted-on",
    fromCiId: "preview-ci-vlan-120",
    toCiId: "preview-ci-switch-b",
    fromCiName: "vlan-120-site-b",
    toCiName: "site-b-core-01",
    fromCiNumber: "CI-000002",
    toCiNumber: "CI-000001",
    attributes: null,
    createdBy: "preview-admin",
    createdAt: "2026-11-30T09:00:00Z",
  },
];

/** The 10 seeded network catalog items — verbatim from migration
 *  v4 (`itsm_catalog_items` seeds). Field keys, approval policies,
 *  fulfilment tasks and durations are the seed values, so the
 *  design preview shows exactly what the real engine seeds. */
export const PREVIEW_CATALOG_ITEMS: CatalogItem[] = [
  {
    id: "cat-vlan",
    name: "VLAN creation",
    description: "Provision a VLAN id at a site, on the named switches.",
    category: "network",
    subcategory: "vlan",
    version: 1,
    active: true,
    ownerGroup: "network-operations",
    supportGroup: "network-operations",
    formFields: [
      { key: "vlan_id", label: "VLAN ID", type: "integer", required: true, minValue: 1, maxValue: 4094 },
      { key: "vlan_name", label: "VLAN name", type: "text", required: true },
      { key: "sites", label: "Sites / switches", type: "text", required: true },
      { key: "svi", label: "Create SVI", type: "boolean", required: false },
    ],
    approvalRequired: false,
    approvalPolicy: null,
    autoApproveWhen: null,
    fulfilmentType: "manual",
    fulfilmentTasks: [
      { title: "Verify no VLAN id collision in CMDB for the site" },
      { title: "Create the VLAN on the named switches" },
      { title: "Verify the VLAN is present on the named devices" },
    ],
    expectedDurationMinutes: 120,
    fulfilmentGroup: "network-operations",
    cost: null,
    costCurrency: null,
    slaPolicyId: "sla-request-standard",
    visibleToRoles: ["Admin", "Network Engineer-Operator", "Read-Only", "Approver"],
    createdBy: "system",
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
  },
  {
    id: "cat-firewall-rule",
    name: "Firewall rule",
    description: "Add a firewall rule (source / destination / service / action). Temporary rules carry a real expiry date.",
    category: "network",
    subcategory: "firewall",
    version: 1,
    active: true,
    ownerGroup: "network-operations",
    supportGroup: "network-operations",
    formFields: [
      { key: "source", label: "Source", type: "text", required: true },
      { key: "destination", label: "Destination", type: "text", required: true },
      { key: "service", label: "Service / port", type: "text", required: true },
      { key: "action", label: "Action", type: "enum", required: true, options: ["allow", "deny"] },
      { key: "expiry_date", label: "Expiry date (temporary rules)", type: "date", required: false },
      { key: "justification", label: "Business justification", type: "text", required: true },
    ],
    approvalRequired: true,
    approvalPolicy: { type: "single", steps: [{ deciders: { roles: ["Approver"] } }], expiryMinutes: 4320 },
    autoApproveWhen: null,
    fulfilmentType: "manual",
    fulfilmentTasks: [
      { title: "Review business justification" },
      { title: "Add the rule to the firewall policy" },
      { title: "Verify the rule is present and note the hit-count baseline" },
      { title: "Schedule expiry review when an expiry date is set" },
    ],
    expectedDurationMinutes: 240,
    fulfilmentGroup: "network-operations",
    cost: null,
    costCurrency: null,
    slaPolicyId: "sla-request-standard",
    visibleToRoles: ["Admin", "Network Engineer-Operator", "Read-Only", "Approver"],
    createdBy: "system",
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
  },
  {
    id: "cat-vpn-access",
    name: "VPN access",
    description: "Grant VPN access to a user/device. MFA status is inherited from the auth policy.",
    category: "network",
    subcategory: "vpn",
    version: 1,
    active: true,
    ownerGroup: "network-operations",
    supportGroup: "network-operations",
    formFields: [
      { key: "user_id", label: "User", type: "user-reference", required: true },
      { key: "device", label: "Device", type: "text", required: true },
      { key: "expiry_date", label: "Expiry date", type: "date", required: false },
    ],
    approvalRequired: false,
    approvalPolicy: null,
    autoApproveWhen: null,
    fulfilmentType: "manual",
    fulfilmentTasks: [
      { title: "Confirm MFA status for the user" },
      { title: "Add the user to the VPN group" },
      { title: "Verify group membership" },
    ],
    expectedDurationMinutes: 60,
    fulfilmentGroup: "network-operations",
    cost: null,
    costCurrency: null,
    slaPolicyId: "sla-request-standard",
    visibleToRoles: ["Admin", "Network Engineer-Operator", "Read-Only", "Approver"],
    createdBy: "system",
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
  },
  {
    id: "cat-dns-dhcp",
    name: "DNS / DHCP change",
    description: "Change a DNS record or DHCP scope value. Production-scope changes route via change management.",
    category: "network",
    subcategory: "dns-dhcp",
    version: 1,
    active: true,
    ownerGroup: "network-operations",
    supportGroup: "network-operations",
    formFields: [
      { key: "record", label: "Record or scope", type: "text", required: true },
      { key: "old_value", label: "Old value", type: "text", required: true },
      { key: "new_value", label: "New value", type: "text", required: true },
    ],
    approvalRequired: true,
    approvalPolicy: { type: "single", steps: [{ deciders: { roles: ["Approver"] } }], expiryMinutes: 4320 },
    autoApproveWhen: null,
    fulfilmentType: "manual",
    fulfilmentTasks: [
      { title: "Validate old and new values" },
      { title: "Apply the DNS/DHCP change" },
      { title: "Verify by forward/reverse lookup or observed lease" },
    ],
    expectedDurationMinutes: 120,
    fulfilmentGroup: "network-operations",
    cost: null,
    costCurrency: null,
    slaPolicyId: "sla-request-standard",
    visibleToRoles: ["Admin", "Network Engineer-Operator", "Read-Only", "Approver"],
    createdBy: "system",
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
  },
  {
    id: "cat-port-activation",
    name: "Port activation",
    description: "Activate a switch port on a VLAN with 802.1X posture.",
    category: "network",
    subcategory: "port",
    version: 1,
    active: true,
    ownerGroup: "network-operations",
    supportGroup: "network-operations",
    formFields: [
      { key: "switch_ci_id", label: "Switch CI", type: "ci-reference", required: true },
      { key: "port", label: "Port", type: "text", required: true },
      { key: "vlan_id", label: "VLAN ID", type: "integer", required: true, minValue: 1, maxValue: 4094 },
      { key: "speed", label: "Speed / duplex", type: "enum", required: false, options: ["auto", "10M", "100M", "1G", "10G"] },
      { key: "dot1x", label: "802.1X enabled", type: "boolean", required: false },
    ],
    approvalRequired: false,
    approvalPolicy: null,
    autoApproveWhen: null,
    fulfilmentType: "manual",
    fulfilmentTasks: [
      { title: "Verify the port and target VLAN" },
      { title: "Configure the port" },
      { title: "Verify the port is up, on the correct VLAN, with the expected auth state" },
    ],
    expectedDurationMinutes: 60,
    fulfilmentGroup: "network-operations",
    cost: null,
    costCurrency: null,
    slaPolicyId: "sla-request-standard",
    visibleToRoles: ["Admin", "Network Engineer-Operator", "Read-Only", "Approver"],
    createdBy: "system",
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
  },
  {
    id: "cat-ip-allocation",
    name: "IP allocation",
    description: "Allocate an IP address from a subnet. Overlap with an existing allocation is a hard refusal.",
    category: "network",
    subcategory: "ipam",
    version: 1,
    active: true,
    ownerGroup: "network-operations",
    supportGroup: "network-operations",
    formFields: [
      { key: "subnet", label: "Subnet", type: "subnet", required: true },
      { key: "address", label: "Requested address", type: "ip-address", required: true },
      { key: "purpose", label: "Purpose", type: "text", required: true },
      { key: "expiry_date", label: "Expiry date", type: "date", required: false },
    ],
    approvalRequired: false,
    approvalPolicy: null,
    autoApproveWhen: null,
    fulfilmentType: "manual",
    fulfilmentTasks: [
      { title: "Check for overlap with existing allocations in CMDB" },
      { title: "Create the IpAddress CI for the allocation" },
      { title: "Record the allocation against the subnet" },
    ],
    expectedDurationMinutes: 60,
    fulfilmentGroup: "network-operations",
    cost: null,
    costCurrency: null,
    slaPolicyId: "sla-request-standard",
    visibleToRoles: ["Admin", "Network Engineer-Operator", "Read-Only", "Approver"],
    createdBy: "system",
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
  },
  {
    id: "cat-wireless-access",
    name: "Wireless access",
    description: "Grant wireless access (SSID, user/device, location, expiry).",
    category: "network",
    subcategory: "wireless",
    version: 1,
    active: true,
    ownerGroup: "network-operations",
    supportGroup: "network-operations",
    formFields: [
      { key: "ssid", label: "SSID", type: "text", required: true },
      { key: "user_id", label: "User", type: "user-reference", required: true },
      { key: "location", label: "Location", type: "text", required: true },
      { key: "expiry_date", label: "Expiry date", type: "date", required: false },
    ],
    approvalRequired: false,
    approvalPolicy: null,
    autoApproveWhen: null,
    fulfilmentType: "manual",
    fulfilmentTasks: [
      { title: "Confirm the user and SSID" },
      { title: "Add the user/device to the wireless access list" },
      { title: "Verify association or controller record" },
    ],
    expectedDurationMinutes: 60,
    fulfilmentGroup: "network-operations",
    cost: null,
    costCurrency: null,
    slaPolicyId: "sla-request-standard",
    visibleToRoles: ["Admin", "Network Engineer-Operator", "Read-Only", "Approver"],
    createdBy: "system",
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
  },
  {
    id: "cat-circuit",
    name: "Circuit provisioning",
    description: "Provision or change a carrier circuit (long-lead item).",
    category: "network",
    subcategory: "circuit",
    version: 1,
    active: true,
    ownerGroup: "network-operations",
    supportGroup: "network-operations",
    formFields: [
      { key: "carrier", label: "Carrier", type: "text", required: true },
      { key: "circuit_id", label: "Circuit ID", type: "text", required: true },
      { key: "bandwidth_mbps", label: "Bandwidth (Mbps)", type: "integer", required: true, minValue: 1 },
      { key: "endpoints", label: "Endpoints", type: "text", required: true },
      { key: "required_date", label: "Required date", type: "date", required: false },
    ],
    approvalRequired: true,
    approvalPolicy: { type: "single", steps: [{ deciders: { roles: ["Approver"] } }], expiryMinutes: 10080 },
    autoApproveWhen: null,
    fulfilmentType: "manual",
    fulfilmentTasks: [
      { title: "Place the carrier order" },
      { title: "Record the carrier order reference" },
      { title: "Verify link state when the circuit is delivered" },
    ],
    expectedDurationMinutes: 10080,
    fulfilmentGroup: "network-operations",
    cost: null,
    costCurrency: null,
    slaPolicyId: "sla-request-standard",
    visibleToRoles: ["Admin", "Network Engineer-Operator", "Read-Only", "Approver"],
    createdBy: "system",
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
  },
  {
    id: "cat-device-onboarding",
    name: "Device onboarding",
    description: "Onboard a device: inventory it in the CMDB and take a backup. Credentials are secret references only, never plaintext.",
    category: "network",
    subcategory: "onboarding",
    version: 1,
    active: true,
    ownerGroup: "network-operations",
    supportGroup: "network-operations",
    formFields: [
      { key: "device_type", label: "Device type", type: "enum", required: true, options: ["switch", "router", "firewall", "wireless-controller", "access-point", "server"] },
      { key: "serial", label: "Serial number", type: "text", required: true },
      { key: "site", label: "Site", type: "text", required: true },
      { key: "management_ip", label: "Management IP", type: "ip-address", required: true },
    ],
    approvalRequired: false,
    approvalPolicy: null,
    autoApproveWhen: null,
    fulfilmentType: "manual",
    fulfilmentTasks: [
      { title: "Verify the device is reachable" },
      { title: "Create the CI in the CMDB" },
      { title: "Take a backup of the device" },
    ],
    expectedDurationMinutes: 240,
    fulfilmentGroup: "network-operations",
    cost: null,
    costCurrency: null,
    slaPolicyId: "sla-request-standard",
    visibleToRoles: ["Admin", "Network Engineer-Operator", "Read-Only", "Approver"],
    createdBy: "system",
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
  },
  {
    id: "cat-network-maintenance",
    name: "Network maintenance",
    description: "Request network maintenance in a window (routes to a controlled change).",
    category: "network",
    subcategory: "maintenance",
    version: 1,
    active: true,
    ownerGroup: "network-operations",
    supportGroup: "network-operations",
    formFields: [
      { key: "window", label: "Maintenance window", type: "text", required: true },
      { key: "affected_cis", label: "Affected CIs", type: "text", required: true },
      { key: "work_description", label: "Work description", type: "text", required: true },
    ],
    approvalRequired: true,
    approvalPolicy: { type: "single", steps: [{ deciders: { roles: ["Approver"] } }], expiryMinutes: 4320 },
    autoApproveWhen: null,
    fulfilmentType: "manual",
    fulfilmentTasks: [
      { title: "Create a controlled change for the maintenance" },
      { title: "Notify affected users" },
      { title: "Verify services after the window" },
    ],
    expectedDurationMinutes: 480,
    fulfilmentGroup: "network-operations",
    cost: null,
    costCurrency: null,
    slaPolicyId: "sla-request-standard",
    visibleToRoles: ["Admin", "Network Engineer-Operator", "Read-Only", "Approver"],
    createdBy: "system",
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
  },
];

export const PREVIEW_SLA_POLICIES: SlaPolicy[] = [
  {
    id: "sla-incident-default",
    name: "Default incident SLA",
    recordType: "incident",
    scope: {},
    responseMinutes: { P1: 15, P2: 30, P3: 60, P4: 240, P5: 480 },
    resolutionMinutes: { P1: 240, P2: 480, P3: 1440, P4: 4320, P5: 10080 },
    fulfilmentMinutes: {},
    calendarId: "cal-24x7",
    calendarName: "24x7",
    warningPercent: 75,
    pauseOnPendingRequester: true,
    escalation: { warningNotify: ["assignment-group"], breachNotify: ["assignment-group", "manager"] },
    active: true,
    version: 1,
  },
  {
    id: "sla-request-standard",
    name: "Standard request SLA",
    recordType: "request",
    scope: {},
    responseMinutes: { P1: 60, P2: 120, P3: 240, P4: 480, P5: 1440 },
    resolutionMinutes: {},
    fulfilmentMinutes: { P1: 240, P2: 480, P3: 1440, P4: 4320, P5: 10080 },
    calendarId: "cal-business",
    calendarName: "Business hours (Asia/Kolkata)",
    warningPercent: 75,
    pauseOnPendingRequester: false,
    escalation: { warningNotify: ["assignment-group"], breachNotify: ["assignment-group", "manager"] },
    active: true,
    version: 1,
  },
];

export const PREVIEW_SLA_CALENDARS: SlaCalendar[] = [
  {
    id: "cal-24x7",
    name: "24x7",
    timezone: "UTC",
    offsetMinutes: 0,
    dst: "fixed-offset",
    dstTransitions: [],
    workingHours: {},
    holidays: [],
    version: 1,
    active: true,
  },
  {
    id: "cal-business",
    name: "Business hours (Asia/Kolkata)",
    timezone: "Asia/Kolkata",
    offsetMinutes: 330,
    dst: "fixed-offset",
    dstTransitions: [],
    workingHours: { "1": [540, 1020], "2": [540, 1020], "3": [540, 1020], "4": [540, 1020], "5": [540, 1020] },
    holidays: [],
    version: 1,
    active: true,
  },
];

/** Preview SLA evaluation rows — the wire shape from
 *  `itsm.sla.listEvaluations` (probed 2026-12-01). `entityId` is
 *  a UUID; the UI resolves it to an INC-/REQ- number for display.
 *  "Over by" is derived from the stored `dueAt`/`breachedAt`
 *  (see `slaOverByMinutes`), never stored on the row. */
export const PREVIEW_SLA_EVALUATIONS: SlaEvaluation[] = [
  {
    id: "preview-eval-1",
    entityType: "incident",
    entityId: "preview-inc-2",
    policyId: "sla-incident-default",
    target: "response",
    dueAt: "2026-11-30T09:47:00Z",
    state: "breached",
    warnedAt: "2026-11-30T10:14:00Z",
    breachedAt: "2026-11-30T10:32:00Z",
    pausedTotalMinutes: 0,
    pauseStartedAt: null,
    evaluatedAt: "2026-11-30T10:32:00Z",
  },
];

export const PREVIEW_KNOWLEDGE_ARTICLE: KnowledgeArticle = {
  ...PREVIEW_BASE,
  id: "preview-kb-1",
  number: "KB-000001",
  currentVersion: 1,
  state: "published",
  visibility: "internal",
  revision: {
    id: "preview-kb-rev-1",
    articleId: "preview-kb-1",
    version: 1,
    title: "Uplink flapping on Site B core — diagnosis and workaround (preview)",
    summary: "Preview article: how to recognise the SFP fault behind the Site B uplink flaps and fail over to the secondary uplink.",
    body: "Preview body: 1. Check the interface error counters. 2. Swap the SFP with a known-good unit. 3. Fail over to the secondary uplink while the replacement ships.",
    category: "network.link-down",
    tags: ["uplink", "sfp", "site-b"],
    visibility: "internal",
    state: "published",
    authorId: "preview-neteng-1",
    reviewerId: "preview-approver-1",
    reviewDueAt: "2027-05-30T09:00:00Z",
    publishedAt: "2026-11-30T09:00:00Z",
    createdAt: "2026-11-30T09:00:00Z",
  },
  helpfulVotes: 3,
  notHelpfulVotes: 0,
  reviewOverdue: false,
  links: [
    {
      id: "preview-kb-link-1",
      articleVersion: 1,
      targetType: "problem",
      targetId: "preview-prb-1",
      createdBy: "preview-neteng-1",
      createdAt: "2026-11-30T09:00:00Z",
    },
  ],
};

/** The current revision of the preview article, for the revision
 *  history tab in design preview (real history comes from
 *  `listRevisions`). */
export const PREVIEW_KNOWLEDGE_REVISIONS: KnowledgeRevision[] = [
  PREVIEW_KNOWLEDGE_ARTICLE.revision,
];

export const PREVIEW_KNOWLEDGE: KnowledgeArticle[] = [
  PREVIEW_KNOWLEDGE_ARTICLE,
  {
    ...PREVIEW_KNOWLEDGE_ARTICLE,
    id: "preview-kb-2",
    number: "KB-000002",
    state: "draft",
    revision: {
      id: "preview-kb-rev-2",
      articleId: "preview-kb-2",
      version: 1,
      title: "VPN gateway CPU saturation — first checks (preview)",
      summary: "Preview article: first checks when the VPN gateway CPU saturates at peak hours.",
      body: "Preview body: check session counts, then crypto throughput, then the top talkers.",
      category: "network.vpn",
      tags: ["vpn", "cpu"],
      visibility: "internal",
      state: "draft",
      authorId: "preview-neteng-1",
      reviewerId: null,
      reviewDueAt: null,
      publishedAt: null,
      createdAt: "2026-11-30T10:00:00Z",
    },
    helpfulVotes: 0,
    notHelpfulVotes: 0,
    links: [],
    createdAt: "2026-11-30T10:00:00Z",
    updatedAt: "2026-11-30T10:00:00Z",
  },
];
