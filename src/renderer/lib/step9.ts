/**
 * ITSM Step 9 — decision-intelligence foundation renderer helpers
 * (presentation only).
 *
 * CONTRACT STATUS — READ BEFORE EDITING: the Rust engine owns the
 * Step 9 IPC contract (rust/src/itsm_step9.rs + migration v11). The
 * shapes in src/shared/ipc.ts are the verified live-handler shapes
 * (9 stdio integration tests in rust/tests/itsm_step9_tests.rs). The
 * helpers below are presentation only: labels and honest empty-state
 * wording. They never hold secrets, never store credentials, and
 * never invent state.
 *
 * Permissions (docs/itsm/MOLECULE_ITSM_PERMISSION_MATRIX.md §3.11):
 * - `intel:admin` (Admin only): model/dataset/evaluation
 *   administration (register, approve, activate, deprecate,
 *   quarantine, rollback, dataset create/quarantine, evaluation
 *   runs, feedback list).
 * - Decision reads and feedback reuse the source record's own
 *   read/write permission (e.g. `itsm.incident:read` /
 *   `itsm.incident:write`); provider list/health/status need only
 *   a valid session.
 * The engine enforces all of it; the UI only hides affordances it
 * cannot use and shows the engine's PERMISSION_DENIED explanation
 * when a call is refused.
 *
 * Honesty rules for this page:
 * - No fake inference: the only implemented provider is `rules`
 *   (in-process deterministic rules — no model, no network).
 *   `laya-onnx` and `onnx-local` render as not-configured stubs
 *   (Step 10 prototype concern; no `ort` crate in Step 9 — OPEN-9-1).
 * - No fake scores: the rules provider carries no confidence; a
 *   decision shows its rule evidence, not a model score.
 * - Change-risk is gated (S-14) and never produces a score.
 * - D-08: cloud inference is local-only; the allow-list starts
 *   empty and no cloud path is built in Step 9.
 * - Feedback never auto-applies: accepting or rejecting a
 *   suggestion records feedback for later evaluation only — the
 *   source record is never changed by a decision.
 * - The low-risk auto-acceptance list starts empty (contracts
 *   §5.2): every decision requires human review.
 */

export const PERM_INTEL_ADMIN = "intel:admin";

/** Decision states per contracts §6 — the only four the engine
 *  writes (rust/src/itsm_step9.rs STATE_*). A human review is
 *  recorded as `humanDecision` (accepted / edited / rejected) on
 *  the decision; it does not change `state`. */
export const DECISION_STATES = [
  "proposed",
  "abstained",
  "rejected_by_validation",
  "failed",
] as const;

export function decisionStateLabel(state: string): string {
  switch (state) {
    case "proposed":
      return "Proposed — awaiting review";
    case "abstained":
      return "Abstained";
    case "rejected_by_validation":
      return "Rejected by validation";
    case "failed":
      return "Failed";
    default:
      return "Unknown state";
  }
}

/** Only `proposed` decisions are awaiting a human review. */
export function decisionNeedsReview(state: string): boolean {
  return state === "proposed";
}

export function useCaseStatusLabel(status: string): string {
  switch (status) {
    case "active":
      return "Active";
    case "gated":
      return "Gated — not yet available";
    case "disabled":
      return "Disabled";
    default:
      return "Unknown status";
  }
}

export function providerStatusLabel(status: string): string {
  switch (status) {
    case "implemented":
      return "Implemented";
    case "not-configured":
      return "Not configured";
    case "not-implemented":
      return "Not implemented";
    default:
      return "Unknown status";
  }
}

export function providerHealthLabel(health: string): string {
  switch (health) {
    case "available":
      return "Available";
    case "unavailable":
      return "Unavailable";
    case "degraded":
      return "Degraded";
    case "unknown":
      return "Unknown";
    default:
      return "Unknown health";
  }
}

export function feedbackOutcomeLabel(outcome: string): string {
  switch (outcome) {
    case "accepted":
      return "Accepted";
    case "edited":
      return "Accepted with edits";
    case "rejected":
      return "Rejected";
    default:
      return "Unknown outcome";
  }
}

/** Coded feedback reasons (engine-validated; required on
 *  edit/reject). */
export const FEEDBACK_REASONS = [
  "wrong_category",
  "wrong_duplicate",
  "missing_context",
  "outdated_information",
  "duplicate_not_actual",
  "other",
] as const;

export function feedbackReasonLabel(reason: string): string {
  switch (reason) {
    case "wrong_category":
      return "Wrong category";
    case "wrong_duplicate":
      return "Wrong duplicate";
    case "missing_context":
      return "Missing context";
    case "outdated_information":
      return "Outdated information";
    case "duplicate_not_actual":
      return "Not actually a duplicate";
    case "other":
      return "Other";
    default:
      return "Unknown reason";
  }
}

export function modelStatusLabel(status: string): string {
  switch (status) {
    case "proposed":
      return "Proposed";
    case "approved":
      return "Approved";
    case "active":
      return "Active";
    case "deprecated":
      return "Deprecated";
    case "quarantined":
      return "Quarantined";
    default:
      return "Unknown status";
  }
}

export function datasetStatusLabel(status: string): string {
  switch (status) {
    case "active":
      return "Active";
    case "quarantined":
      return "Quarantined — data incident, under review";
    default:
      return "Unknown status";
  }
}

export function datasetSplitLabel(split: string): string {
  switch (split) {
    case "train":
      return "Train";
    case "calibration":
      return "Calibration";
    case "held-out":
      return "Held-out";
    default:
      return "Unknown split";
  }
}

/** A duplicate candidate's score is a similarity in [0, 1] — never
 *  a confidence. Rendered as a percentage of the 0.35 threshold
 *  scale, labelled as similarity. */
export function similarityLabel(score: number | null | undefined): string {
  if (score === null || score === undefined || Number.isNaN(score)) return "—";
  return `${Math.round(score * 100)}% similar`;
}

/** Classification alternatives from the rules provider carry a
 *  rule score, not a probability — label them as such. */
export function ruleScoreLabel(score: number | null | undefined): string {
  if (score === null || score === undefined || Number.isNaN(score)) return "—";
  return `rule score ${score}`;
}

export function evaluationPassedLabel(passed: boolean): string {
  return passed ? "Passed" : "Did not pass";
}

/** Format a metric in [0, 1] as a percentage, or "—" when absent. */
export function metricLabel(value: unknown): string {
  if (typeof value !== "number" || Number.isNaN(value)) return "—";
  return `${Math.round(value * 100)}%`;
}
