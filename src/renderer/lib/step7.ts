/**
 * ITSM Step 7 — adapter framework renderer helpers (presentation only).
 *
 * CONTRACT STATUS — READ BEFORE EDITING: the Rust engine owns the
 * Step 7 IPC contract (rust/src/itsm_step7.rs + migration v9). The
 * shapes in src/shared/ipc.ts are the verified live-handler shapes
 * (9 stdio integration tests in rust/tests/itsm_step7_tests.rs). The
 * helpers below are presentation only: labels, capability-state
 * wording, and snake_case/camelCase-tolerant normalizers. They never
 * hold secrets, never store credentials, and never invent state.
 *
 * Permissions (docs/itsm/MOLECULE_ITSM_PERMISSION_MATRIX.md §3.11):
 * - `integration:admin` (Admin only): instance/credential
 *   administration, trusted auto-import opt-in, plaintext-loopback
 *   setting, Layer-3 snapshot reads.
 * - `itsm.sync:manage` (Admin + Operator): mapping configuration,
 *   sync runs, review resolution, correlation linking.
 * Approver and Read-Only hold neither. The engine enforces both;
 * the UI only hides affordances it cannot use and shows the
 * engine's PERMISSION_DENIED explanation when a call is refused.
 *
 * Honesty rules for this page:
 * - No fake connections: a connection test reports the engine's
 *   typed result (reachable / auth / version) or its error code.
 * - No fake sync: sync counts come from the engine's run record.
 * - `https` is refused by this build (no TLS client crate yet —
 *   OPEN-7-1); only loopback stubs are verifiable in Step 7.
 * - The poller is inbound-only; there is no outbound send path and
 *   no webhook listener in Step 7.
 */

export const PERM_INTEGRATION_ADMIN = "integration:admin";
export const PERM_SYNC_MANAGE = "itsm.sync:manage";

/** Capability states are spec §6.2 verbatim (7 states). */
export const CAPABILITY_STATES = [
  "supported_verified",
  "supported_untested",
  "unsupported",
  "permission_denied",
  "not_configured",
  "temporarily_unavailable",
  "unknown",
] as const;

export type CapabilityState = (typeof CAPABILITY_STATES)[number];

export function capabilityStateLabel(state: string): string {
  switch (state) {
    case "supported_verified":
      return "Supported — verified";
    case "supported_untested":
      return "Supported — untested";
    case "unsupported":
      return "Unsupported";
    case "permission_denied":
      return "Permission denied";
    case "not_configured":
      return "Not configured";
    case "temporarily_unavailable":
      return "Temporarily unavailable";
    case "unknown":
      return "Unknown";
    default:
      return state;
  }
}

/** `unknown` never renders as supported and never permits a write. */
export function capabilityIsUsable(state: string): boolean {
  return state === "supported_verified" || state === "supported_untested";
}

export function adapterErrorLabel(code: string): string {
  switch (code) {
    case "connection_error":
      return "Connection error";
    case "authentication_error":
      return "Authentication error";
    case "version_error":
      return "Unsupported API version";
    case "validation_error":
      return "Validation error";
    case "rate_limited":
      return "Rate limited";
    case "not_found":
      return "Not found";
    case "conflict":
      return "Conflict";
    case "unsupported_capability":
      return "Unsupported capability";
    case "timeout":
      return "Timeout";
    case "unknown_error":
      return "Unknown error";
    default:
      return code;
  }
}

/** Which typed adapter errors are retryable (engine taxonomy). */
export function adapterErrorRetryable(code: string): boolean {
  return (
    code === "connection_error" ||
    code === "rate_limited" ||
    code === "timeout" ||
    code === "unknown_error"
  );
}

export function syncStateLabel(state: string): string {
  switch (state) {
    case "in_sync":
      return "In sync";
    case "pending":
      return "Pending";
    case "conflict":
      return "Conflict";
    case "manual_review":
      return "Manual review";
    case "disabled":
      return "Disabled";
    default:
      return state;
  }
}

export function reviewKindLabel(kind: string): string {
  switch (kind) {
    case "untrusted_import":
      return "Untrusted import — held for review";
    case "conflict":
      return "Sync conflict";
    case "quarantine":
      return "Quarantined field";
    default:
      return kind;
  }
}

export function reviewResolutionLabel(resolution: string): string {
  switch (resolution) {
    case "keep-local":
      return "Keep Molecule value";
    case "take-incoming":
      return "Take incoming value";
    case "merged":
      return "Merged value";
    case "import":
      return "Import";
    case "discard":
      return "Discard";
    default:
      return resolution;
  }
}

/** Accept either snake_case or camelCase wire shapes; the engine
 *  returns camelCase. Unknown extra fields are ignored. */
export function normInstance(row: Record<string, unknown>): Record<string, unknown> {
  const pick = (camel: string, snake: string): unknown =>
    row[camel] !== undefined ? row[camel] : row[snake];
  return {
    id: row.id,
    adapterKey: pick("adapterKey", "adapter_key"),
    displayName: pick("displayName", "display_name"),
    baseUrl: pick("baseUrl", "base_url"),
    apiVersion: pick("apiVersion", "api_version"),
    deployment: row.deployment,
    authMethod: pick("authMethod", "auth_method"),
    authSecretId: pick("authSecretId", "auth_secret_id"),
    enabled: row.enabled,
    allowPlaintextLoopback: pick("allowPlaintextLoopback", "allow_plaintext_loopback"),
    trustedAutoImport: pick("trustedAutoImport", "trusted_auto_import"),
    healthState: pick("healthState", "health_state"),
    lastTestedAt: pick("lastTestedAt", "last_tested_at"),
    lastTestResult: pick("lastTestResult", "last_test_result_json"),
    rateLimitUntil: pick("rateLimitUntil", "rate_limit_until"),
    consecutive429: pick("consecutive429", "consecutive_429"),
    createdAt: pick("createdAt", "created_at"),
    updatedAt: pick("updatedAt", "updated_at"),
    deletedAt: pick("deletedAt", "deleted_at"),
  };
}

/** A connection test that did not run must never render as passed. */
export function testOutcomeLabel(outcome: string | null | undefined): string {
  if (outcome === "success") return "Passed";
  if (outcome === "failed") return "Failed";
  return "Not tested";
}
