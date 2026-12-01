/**
 * Step 10 presentation labels (rust/src/itsm_step10.rs + migration
 * v12). The engine is the authority; this file only turns its
 * values into words. Nothing here invents a result: a blocked run
 * has no metrics, and calibration for the rules classifier is
 * honestly "not applicable" because the rules provider carries no
 * confidence.
 */

/** Recommended prototype checkpoint (classic multilingual encoder). */
export const PROTOTYPE_CHECKPOINT_RECOMMENDED =
  "convaiinnovations/laya-multilingual";

export function prototypeRunStatusLabel(status: string): string {
  switch (status) {
    case "completed":
      return "Completed";
    case "blocked":
      return "Blocked — no runtime";
    case "failed":
      return "Failed";
    default:
      return status;
  }
}

export function prototypeCalibrationLabel(status: string): string {
  switch (status) {
    case "computed":
      return "Computed";
    case "not-applicable":
      return "Not applicable";
    default:
      return status;
  }
}

export function prototypeCheckpointStatusLabel(status: string): string {
  switch (status) {
    case "proposed":
      return "Proposed";
    case "evaluating":
      return "Evaluating";
    case "approved":
      return "Approved";
    case "rejected":
      return "Rejected";
    default:
      return status;
  }
}

/** One-line summary of a prototype run's headline result. */
export function prototypeRunSummary(run: {
  status: string;
  metrics: Record<string, unknown> | null;
  blockedReason: string | null;
}): string {
  if (run.status === "blocked") return "Blocked — no metrics recorded";
  const m = run.metrics ?? {};
  const f1 =
    typeof m.macroF1 === "number"
      ? m.macroF1
      : typeof m.f1 === "number"
        ? m.f1
        : null;
  const mrr = typeof m.meanReciprocalRank === "number" ? m.meanReciprocalRank : null;
  const parts: string[] = [];
  if (f1 !== null) parts.push(`F1 ${f1.toFixed(3)}`);
  if (mrr !== null) parts.push(`MRR ${mrr.toFixed(3)}`);
  if (typeof m.abstentionRate === "number") {
    parts.push(`abstention ${(m.abstentionRate * 100).toFixed(1)}%`);
  }
  return parts.length > 0 ? parts.join(" · ") : "Completed — see details";
}
