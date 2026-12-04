/**
 * ITSM Step 16 — local Relay renderer helpers (presentation only).
 *
 * CONTRACT STATUS — READ BEFORE EDITING: the Rust engine owns the
 * Step 16 IPC contract (migration v18; Relay Design §6.2 PROPOSED
 * methods + permissions). The shapes in src/shared/ipc.ts are the
 * Step 16 brief's contract as given to the engine worker. The
 * helpers below are presentation only: labels, the capability
 * lists, and honest capability wording. They never hold secrets,
 * never store credentials, and never invent state.
 *
 * Permissions (Relay Design §6.2, PROPOSED — to confirm in the
 * Step 16 brief; the engine enforces all of it, the UI only hides
 * affordances it cannot use and shows the engine's
 * PERMISSION_DENIED explanation when a call is refused):
 * - `relay:read` (Admin / Operator / Read-Only): read health,
 *   jobs, groups, nodes, host keys, evidence.
 * - `relay:manage` (Admin only): administer groups, nodes,
 *   endpoints, host keys, credentials, platform capabilities.
 * - `relay:submit` (Admin only, per the migration v18 grants):
 *   submit and cancel jobs — when a `changeId` is given the
 *   method also re-checks `itsm.change:execute`, it does not
 *   replace it.
 * Approver holds none of the three — the page shows the honest
 * "no permission" state for that role, not an empty list.
 *
 * Honesty rules for this page:
 * - No fake execution: the submit form offers READ-ONLY
 *   capabilities only. Write capabilities (`config.apply`,
 *   `config.rollback`) are shown as honestly not-implemented in
 *   Step 16, disabled with the explanation — never offered, never
 *   submitted.
 * - No fake green: `relay-runtime-not-installed` is reported as
 *   the runtime being absent, with the explanation, never as a
 *   healthy worker.
 * - No simulated success: until the engine implements the
 *   `relay.*` methods, every call returns the engine's honest
 *   refusal (unknown method) and the page shows that error, never
 *   invented rows.
 * - Evidence: redacted artifacts are shown as redacted, never
 *   rendered; chunked artifacts are fetched sequentially and
 *   assembled in order; content is rendered as text, never
 *   executed.
 * - Remote Relay, rendering (`plan.render`), apply/rollback,
 *   `verify.run` and discovery are NOT Step 16 — they are shown
 *   as not-implemented, disabled with explanations, never as
 *   working controls.
 */

export const PERM_RELAY_READ = "relay:read";
export const PERM_RELAY_MANAGE = "relay:manage";
export const PERM_RELAY_JOB_SUBMIT = "relay:submit";
export const PERM_RELAY_HOSTKEY_TRUST = "relay:hostkey_trust";

/** Read-only capabilities the Step 16 submit form offers
 *  (Relay Design §7 — read-only jobs may run after reconnect if
 *  unexpired; change execution NEVER auto-runs). `compareBaseline`
 *  is NOT a job capability: it is the separate method
 *  `relay.device.compareBaseline` (engine-verified by
 *  scripts/step16-verify.mjs), with no submit-form entry — the
 *  engine returns UNSUPPORTED_CAPABILITY if it is submitted as
 *  a job, so offering it here would be a dead control. */
export const READ_ONLY_CAPABILITIES = [
  "inventory.collect",
  "config.fetch",
  "config.backup",
] as const;

export type ReadOnlyCapability = (typeof READ_ONLY_CAPABILITIES)[number];

export function capabilityLabel(capability: string): string {
  switch (capability) {
    case "inventory.collect":
      return "Inventory collect";
    case "config.fetch":
      return "Config fetch";
    case "config.backup":
      return "Config backup";
    case "compareBaseline":
      return "Compare baseline";
    case "config.apply":
      return "Config apply";
    case "config.rollback":
      return "Config rollback";
    case "config.diff":
      return "Config diff";
    case "config.dryrun":
      return "Config dry-run";
    case "interface.status":
      return "Interface status";
    case "plan.render":
      return "Plan render";
    case "precheck.run":
      return "Precheck run";
    case "verify.run":
      return "Verify run";
    default:
      return capability;
  }
}

/** Write capabilities Step 16 does NOT offer. Shown disabled
 *  with this explanation — never submitted, never faked. */
export const NOT_IMPLEMENTED_CAPABILITIES: { capability: string; reason: string }[] = [
  {
    capability: "config.apply",
    reason: "Not in Step 16 — change execution is not offered by this build. Apply runs only under a validated delegation and a passed execution gate, which the Step 16 UI does not submit.",
  },
  {
    capability: "config.rollback",
    reason: "Not in Step 16 — rollback is not offered by this build. A rollback is a change execution like an apply and needs the same gate.",
  },
  {
    capability: "plan.render",
    reason: "Not in Step 16 — no template renderer exists yet (rendering is Step 17). The render capability is not offered here.",
  },
  {
    capability: "verify.run",
    reason: "Not in Step 16 — post-apply verification is not offered by this build.",
  },
];

/** Job states the engine writes (Relay Design §6). */
export const RELAY_JOB_STATES = [
  "created",
  "validated",
  "dispatched",
  "acknowledged",
  "running",
  "completed",
  "failed",
  "expired",
  "cancelled",
  "rejected",
  "evaluated",
  "closed",
] as const;

/** Terminal job states — no further transition is expected. */
export const RELAY_JOB_TERMINAL_STATES = [
  "completed",
  "failed",
  "expired",
  "cancelled",
  "rejected",
  "closed",
] as const;

export function isRelayJobTerminal(state: string): boolean {
  return (RELAY_JOB_TERMINAL_STATES as readonly string[]).includes(state);
}

/** States in which an operator may cancel a job (Relay Design
 *  §6 — a cancel that arrives after the result was sent is a
 *  no-op; the engine enforces that, the UI only hides the button
 *  once the job is terminal). */
export function isRelayJobCancellable(state: string): boolean {
  return !isRelayJobTerminal(state);
}

export function jobStateLabel(state: string): string {
  switch (state) {
    case "created":
      return "Created";
    case "validated":
      return "Validated";
    case "dispatched":
      return "Dispatched";
    case "acknowledged":
      return "Acknowledged";
    case "running":
      return "Running";
    case "completed":
      return "Completed";
    case "failed":
      return "Failed";
    case "expired":
      return "Expired";
    case "cancelled":
      return "Cancelled";
    case "rejected":
      return "Rejected";
    case "evaluated":
      return "Evaluated";
    case "closed":
      return "Closed";
    default:
      return state;
  }
}

/** The six failure kinds (Relay Design §9 — engine-defined,
 *  verified in the change model). */
export const RELAY_FAILURE_KINDS = [
  "connectivity",
  "authentication",
  "authorization",
  "command-acceptance",
  "resulting-state",
  "protocol-response",
] as const;

export function failureKindLabel(kind: string | null | undefined): string {
  if (!kind) return "—";
  switch (kind) {
    case "connectivity":
      return "Connectivity";
    case "authentication":
      return "Authentication";
    case "authorization":
      return "Authorization";
    case "command-acceptance":
      return "Command acceptance";
    case "resulting-state":
      return "Resulting state";
    case "protocol-response":
      return "Protocol response";
    default:
      return kind;
  }
}

/** The job-level rejection object the engine exposes on
 *  `RelayJob.rejection` when a job failed via a worker envelope
 *  rejection (issue #16, Relay Design §3.6): the engine-composed
 *  safe message + the fixed check id — never worker text.
 *  `redispatched` is true only when the accepted rejection
 *  answered an ack-timeout re-dispatch. */
export interface RejectionInfo {
  reasonKey: string;
  stage: string;
  checkId: string;
  failureCode: string;
  offendingField?: string | null;
  message: string;
  redispatched?: boolean;
}

/** Failure codes that mean "rejected by the worker before
 *  target execution" (issue #16, §3.5): the seven ENVELOPE_*
 *  codes plus CAPABILITY_NOT_SUPPORTED (check 5 reuses it). A
 *  job whose failureCode is in this set is shown under the
 *  "rejected" pseudo-state — the engine never stores
 *  "rejected" as a job state (D3: stored status stays
 *  "closed"), so the filter is computed from the code, not
 *  from a stored state. */
export const REJECTION_FAILURE_CODES = new Set([
  "CAPABILITY_NOT_SUPPORTED",
  "ENVELOPE_BAD_SIGNATURE",
  "ENVELOPE_EXPIRED",
  "ENVELOPE_NONCE_REPLAY",
  "ENVELOPE_WRONG_GROUP",
  "ENVELOPE_PLAN_UNEXPECTED",
  "ENVELOPE_PLAN_REQUIRED",
  "ENVELOPE_MALFORMED",
]);

/** True when the job failed via a worker envelope rejection
 *  (issue #16): the "rejected" filter predicate. */
export function isRelayJobRejected(job: { failureCode?: string | null }): boolean {
  return !!job.failureCode && REJECTION_FAILURE_CODES.has(job.failureCode);
}

/** Display label for an envelope check id (issue #16, §3.5). */
export function rejectionLabel(checkId: string): string {
  switch (checkId) {
    case "envelope_check_0":
      return "Malformed envelope";
    case "envelope_check_1":
      return "Signature";
    case "envelope_check_2":
      return "Expiry";
    case "envelope_check_3":
      return "Nonce replay";
    case "envelope_check_4":
      return "Relay group";
    case "envelope_check_5":
      return "Capability support";
    case "envelope_check_6":
      return "Check plan";
    default:
      return checkId;
  }
}

/** Rollout stages for Relay groups (Relay Design §6.1/§13). */
export const ROLLOUT_STAGES = ["canary", "site", "region"] as const;

export function rolloutStageLabel(stage: string): string {
  switch (stage) {
    case "canary":
      return "Canary";
    case "site":
      return "Site";
    case "region":
      return "Region";
    default:
      return stage;
  }
}

/** Runtime states `relay.health` reports (Packaging doc §3). */
export function runtimeStateLabel(state: string): string {
  switch (state) {
    case "bundled":
      return "Bundled — interpreter present, venv ready";
    case "provisioning":
      return "Provisioning — first-run venv build in progress";
    case "relay-runtime-not-installed":
      return "Relay runtime not installed";
    case "degraded":
      return "Degraded — venv present but a package import failed";
    default:
      return state;
  }
}

/** Honest explanation for the runtime state. The
 *  not-installed state is never rendered as healthy. */
export function runtimeStateExplanation(state: string): string {
  switch (state) {
    case "bundled":
      return "The bundled Python interpreter is present and the Relay venv is ready. Jobs can be dispatched to the local worker.";
    case "provisioning":
      return "The Relay venv is being built from the bundled interpreter. Jobs cannot run until provisioning finishes — retry shortly.";
    case "relay-runtime-not-installed":
      return "No Python runtime is available, so no Relay job can run. The Relay reports this honestly: the worker is not installed, not merely idle. In the Docker image the runtime is baked in at build time (Dockerfile.web); in the Electron package it arrives with the bundled interpreter (Packaging doc §5). If you see this in a built image, the image build did not include the Relay runtime.";
    case "degraded":
      return "The venv is present but a package import failed. The failing package is named by the engine — the worker does not silently work around it, and jobs are refused until it is fixed.";
    default:
      return "Unknown runtime state reported by the engine.";
  }
}

export function workerStateLabel(state: string): string {
  switch (state) {
    case "running":
      return "Running";
    case "stopped":
      return "Stopped";
    case "crashed":
      return "Crashed";
    case "unresponsive":
      return "Unresponsive";
    case "not-installed":
      return "Not installed";
    default:
      return state;
  }
}

/** Chunk size the evidence viewer requests per
 *  `relay.evidence.getChunk` call (64 KiB). The engine may
 *  return a shorter chunk; the viewer advances by the returned
 *  length, never by the request. */
export const EVIDENCE_CHUNK_SIZE = 65536;

/** Safety bound on chunked assembly: at most this many chunks
 *  are fetched for one artifact. Past it the viewer stops and
 *  says so, rather than looping forever on a misbehaving engine. */
export const EVIDENCE_MAX_CHUNKS = 512;

/** Decode one base64 chunk to text. Chunk bytes are UTF-8 text
 *  (evidence content is text); a chunk that is not valid UTF-8
 *  decodes lossily rather than failing the whole artifact. */
export function decodeEvidenceChunk(base64: string): string {
  if (!base64) return "";
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return new TextDecoder("utf-8", { fatal: false }).decode(bytes);
}

/** Mint a client-side idempotency key for `relay.job.submit`.
 *  The engine records it on the job row; a re-submit with the
 *  same key is a duplicate, not a second job. */
export function newIdempotencyKey(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  return `relay-${Date.now().toString(36)}-${Math.floor(Math.random() * 0xffffffff).toString(36)}`;
}
