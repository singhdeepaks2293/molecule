/**
 * Step 12 presentation labels (rust/src/itsm_step12.rs + migration
 * v14). The engine is the authority; this file only turns its
 * values into words. Nothing here invents a result: a blocked
 * comparison entry has no metrics, a fitted temperature is a
 * recorded analysis artifact (never applied to live decisions), and
 * a change-risk gate verdict of `refused` is the honest outcome
 * until all three gate conditions are met.
 */

export function calibrationStatusLabel(status: string): string {
  switch (status) {
    case "fitted":
      return "Fitted";
    case "not-applicable":
      return "Not applicable";
    case "blocked":
      return "Blocked — no runtime";
    case "insufficient_data":
      return "Insufficient data";
    default:
      return status;
  }
}

export function gateVerdictLabel(verdict: string): string {
  switch (verdict) {
    case "refused":
      return "Refused — gate not met";
    case "met":
      return "Met";
    default:
      return verdict;
  }
}

export function gateConditionLabel(id: string): string {
  switch (id) {
    case "history":
      return "Sufficient historical data";
    case "evaluation":
      return "Held-out evaluation passed";
    case "calibration":
      return "Calibration / abstention demonstrated";
    default:
      return id;
  }
}

/** One-line summary of a comparison's rules-baseline entry. */
export function comparisonSummary(comparison: {
  results: { providers: { providerId: string; status: string; headlineF1: number | null }[] };
}): string {
  const rules = comparison.results.providers.find((p) => p.providerId === "rules");
  if (!rules || rules.status !== "completed" || rules.headlineF1 === null) {
    return "Rules baseline did not complete";
  }
  const blocked = comparison.results.providers.filter((p) => p.status === "blocked").length;
  return `Rules F1 ${rules.headlineF1.toFixed(3)}${blocked > 0 ? ` · ${blocked} provider${blocked === 1 ? "" : "s"} blocked (not evaluated)` : ""}`;
}
