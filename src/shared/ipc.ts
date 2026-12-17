/**
 * Shared, typed, versioned IPC contracts between the Electron main process
 * (and the Rust AAA engine behind it) and the React renderer.
 *
 * These types are the ONLY shape the renderer may use to talk to privileged
 * operations. The renderer never touches the database or secrets directly.
 *
 * Versioning: every request/response carries `apiVersion: "1"`. A future
 * Rust engine must honour v1 until a v2 contract is added alongside it.
 *
 * Phase C status: the Electron main process spawns the Rust AAA engine
 * (`molecule-engine`) as a sidecar and speaks JSON-RPC 2.0 over stdio
 * (NDJSON). The methods below are the frozen Phase C contract
 * (docs/phase-c-contract.md). Every method added in Phase C is additive:
 * no v1 method name or shape was changed, except that `LoginResponse`
 * gained the optional `pendingSessionId` / `permissions` fields the
 * contract requires for the MFA handoff and backend-driven permissions.
 * The old required `sessionId` field is now optional because a login
 * that requires MFA returns a pending session id instead.
 */

export const API_VERSION = "1" as const;

export type ApiVersion = typeof API_VERSION;

export type ServiceState =
  | "running"
  | "stopped"
  | "degraded"
  | "unavailable"
  | "not-configured"
  /** The capability is not implemented by the engine in this phase
   *  (e.g. the TACACS+/RADIUS protocol servers). Never shown as
   *  running, never simulated. */
  | "not-implemented";

export type ErrorCode =
  | "AUTH_SERVICE_UNAVAILABLE"
  | "INVALID_CREDENTIALS"
  | "ACCOUNT_LOCKED"
  | "ACCOUNT_DISABLED"
  | "MFA_REQUIRED"
  | "MFA_INVALID"
  | "SESSION_EXPIRED"
  | "PASSWORD_CHANGE_REQUIRED"
  | "FIRST_ADMIN_REQUIRED"
  | "NOT_CONFIGURED"
  | "PERMISSION_DENIED"
  | "VALIDATION_FAILED"
  | "UNSUPPORTED_CAPABILITY"
  | "CONFLICT"
  | "STALE_FENCE_REJECTED"
  | "WAITING_COMPENSATION_PROHIBITED"
  | "LATE_RECONCILIATION_REFUSED_TERMINAL"
  | "COMPENSATION_BLOCKED_NEEDS_INTERVENTION"
  | "COMPENSATION_NOT_RESUMABLE"
  /** The engine is in maintenance mode (a self-update is in
   *  progress) and refuses NEW workflow executions until the update
   *  is promoted, rolled back, or cancelled (#35). */
  | "MAINTENANCE_MODE"
  | "RATE_LIMITED"
  | "UNKNOWN";

export interface ApiError {
  code: ErrorCode;
  /** User-safe message. Never contains secrets, tokens, or stack traces. */
  message: string;
}

export type ApiResult<T> =
  | { apiVersion: ApiVersion; ok: true; data: T }
  | { apiVersion: ApiVersion; ok: false; error: ApiError };

export function ok<T>(data: T): ApiResult<T> {
  return { apiVersion: API_VERSION, ok: true, data };
}

export function fail<T>(code: ErrorCode, message: string): ApiResult<T> {
  return { apiVersion: API_VERSION, ok: false, error: { code, message } };
}

/** JSON-RPC-shaped envelope (spec §2): the Rust engine speaks
 *  JSON-RPC over stdio; the Electron bridge mirrors that shape so the
 *  renderer contract does not change when the engine changes. */
export interface JsonRpcRequest {
  jsonrpc: "2.0";
  id: number;
  method: string;
  params?: Record<string, unknown>;
}

export interface JsonRpcResponse {
  jsonrpc: "2.0";
  id: number;
  result?: unknown;
  error?: { code: number; message: string };
}

export interface AppStatus {
  apiVersion: ApiVersion;
  appVersion: string;
  instanceId: string;
  backendAvailable: boolean;
  firstAdminRequired: boolean;
  designPreview: boolean;
}

/** Engine lifecycle event pushed from main to the renderer. */
export interface EngineStatusEvent {
  /** True when the engine is up and answering `app.ping`. */
  available: boolean;
  /** Short, user-safe description (never contains secrets). */
  detail: string;
}

export interface LoginRequest {
  username: string;
  password: string;
}

export interface LoginResponse {
  /**
   * Completed session id. Present only when MFA is NOT required.
   * When MFA is required, `pendingSessionId` is present instead and
   * `sessionId` is absent — the renderer must never invent one.
   */
  sessionId?: string;
  /** Pending session id for the MFA challenge. Present only when MFA is required. */
  pendingSessionId?: string;
  username: string;
  displayName: string;
  roles: string[];
  /** Granular permissions granted to this session, enforced by the engine. */
  permissions: string[];
  mfaRequired: boolean;
  /**
   * True when the login is a pending password-change session (Step 13):
   * the user must change their password before any full session
   * exists. `pendingSessionId` carries the single-use token for
   * `auth.changePassword`; `sessionId` is absent.
   */
  passwordChangeRequired?: boolean;
  /** True when the session's roles require MFA but the user has not
   *  enrolled yet (the engine reports this at login). */
  mfaSetupRequired?: boolean;
}

export interface MfaChallengeRequest {
  /** The pending session id returned by `auth.login` — never "". */
  sessionId: string;
  code: string;
  method: "totp" | "recovery-code";
}

export interface FirstAdminRequest {
  username: string;
  password: string;
  enableMfa: boolean;
}

export interface FirstAdminResponse {
  username: string;
  /** Recovery codes are returned ONCE, at creation, and never again. */
  recoveryCodes: string[];
  /** TOTP secret / provisioning URI, returned only when MFA was
   *  enabled at setup. Shown once, never again. */
  totpSecret?: string;
  totpUri?: string;
}

export interface ChangePasswordRequest {
  sessionId: string;
  /** Not required on the pending password-change path (Step 13):
   * the pending token already proves the password was verified at
   * login. Required on the full-session path. */
  currentPassword?: string;
  newPassword: string;
}

/** Step 13: `auth.changePassword` returns `{"changed": true}` on the
 * full-session path, and a `LoginResponse` (new session or fresh MFA
 * pending session) on the pending password-change path. */
export type ChangePasswordResponse =
  | { changed: true }
  | LoginResponse;

export interface MfaSetupResponse {
  /** TOTP secret (base32), shown ONCE at setup. Never logged. */
  totpSecret: string;
  /** TOTP provisioning URI, shown ONCE at setup. Never logged. */
  totpUri: string;
}

/** Returned by `auth.verifyMfaSetup`: MFA is enabled only after the
 *  first code verifies, and the recovery codes arrive here — not at
 *  setup. Shown ONCE, never again. */
export interface VerifyMfaSetupResponse {
  mfaEnabled: boolean;
  recoveryCodes: string[];
}

export interface RegenerateRecoveryCodesRequest {
  sessionId: string;
  /** Current password, required by the engine to issue new codes. */
  password: string;
}

export interface RegenerateRecoveryCodesResponse {
  recoveryCodes: string[];
}

export interface VerifyMfaSetupRequest {
  sessionId: string;
  code: string;
}

export interface SessionInfo {
  id: string;
  username: string;
  createdAt: string;
  lastActivityAt: string;
  expiresAt: string;
  authMethod: string;
  mfaVerified: boolean;
  state: "active" | "expired" | "revoked";
}

export interface UserSummary {
  username: string;
  displayName: string;
  roles: string[];
  status: "active" | "suspended" | "disabled";
  mfaEnabled: boolean;
  lastLoginAt: string | null;
  createdAt: string;
  /** Step 13: the user must change their password at next login. */
  mustChangePassword?: boolean;
}

export interface CreateUserRequest {
  sessionId: string;
  username: string;
  /** Initial password. Required by the engine (min length from the
   *  auth policy, default 12). The user changes it after first sign-in. */
  password: string;
  displayName: string;
  roles: string[];
  /** Step 13: force a password change at first login (the Users page
   * defaults this on for admin-created accounts). */
  mustChangePassword?: boolean;
}

export interface UpdateUserRequest {
  sessionId: string;
  username: string;
  displayName?: string;
  roles?: string[];
  /** Changing status to suspended/disabled revokes the user's
   *  sessions (engine behaviour). */
  status?: "active" | "suspended" | "disabled";
}

export interface HealthEntry {
  service: string;
  state: ServiceState;
  detail: string;
  lastCheckedAt: string | null;
}

export interface AuditEvent {
  id: string;
  actor: string;
  action: string;
  resource: string;
  timestamp: string;
  result: "success" | "failure" | "denied";
  reason?: string;
}

export interface AuditFilters {
  sessionId: string;
  actor?: string;
  action?: string;
  from?: string;
  to?: string;
}

export interface AuditChainVerification {
  valid: boolean;
  checked: number;
  /** First bad record id (engine also sends it as firstBadId). */
  brokenAt?: string | null;
  firstBadId?: string | null;
  detail: string;
}

/** Granular permission identifiers enforced by the engine (contract §Auth model). */
export const PERMISSIONS = [
  "aaa.intent:read",
  "aaa.intent:write",
  "aaa.apply:request",
  "change:approve",
  "device:backup:read",
  "audit:read",
  "user:admin",
  "role:admin",
  "secret:reference:read",
  "secret:reference:manage",
  "vault:admin",
  "vault:use",
  "session:revoke",
  "policy:admin",
  "service:admin",
  "itsm.incident:read",
  "itsm.incident:write",
  "itsm.change:read",
  "itsm.change:write",
  "itsm.change:approve",
  "itsm.change:execute",
  "itsm.change:verify",
  "itsm.custom-fields:manage",
  "itsm.record:delete",
  // ITSM Step 4 — problems, requests, CMDB, catalog, SLA, knowledge,
  // generic approvals (rust/src/itsm_step4.rs, migration v4). Minimal
  // additive set per D-01; see MOLECULE_ITSM_PERMISSION_MATRIX.md.
  "itsm.problem:read",
  "itsm.problem:write",
  "itsm.request:read",
  "itsm.request:write",
  "itsm.cmdb:read",
  "itsm.cmdb:write",
  "itsm.catalog:read",
  "itsm.catalog:write",
  "itsm.sla:read",
  "itsm.sla:manage",
  "itsm.knowledge:read",
  "itsm.knowledge:write",
  "itsm.approval:read",
  "itsm.approval:decide",
] as const;

export type Permission = (typeof PERMISSIONS)[number];

export interface Role {
  name: string;
  /** Display name (same as `name` for engine roles). */
  displayName?: string;
  description: string;
  /** Granular permission identifiers granted by this role. */
  permissions: string[];
  builtin: boolean;
}

export interface CreateRoleRequest {
  sessionId: string;
  name: string;
  description?: string;
  permissions: string[];
}

export interface UpdateRoleRequest {
  sessionId: string;
  name: string;
  description?: string;
  permissions?: string[];
}

/**
 * Authentication policy, as enforced by the engine. Field names here are
 * camelCase renderer names. The engine returns camelCase on both read
 * and write (`AuthPolicy` is `#[serde(rename_all = "camelCase")]`);
 * the bridge's `authPolicyFromWire` also tolerates snake_case keys, so
 * the renderer contract stays correct either way. See bridge.ts.
 */
export interface AuthPolicy {
  minPasswordLength: number;
  lockoutThreshold: number;
  lockoutMinutes: number;
  sessionIdleMinutes: number;
  sessionAbsoluteHours: number;
  /** Role names that must have MFA enrolled. */
  mfaRequiredRoles: string[];
  recoveryCodesCount: number;
}

export interface AaaPolicy {
  id: string;
  name: string;
  description: string;
  /** Vendor-neutral intent rules. The engine stores the rules value
   *  as opaque JSON; the renderer encodes its rich form fields as
   *  `key: value` strings, one per rule. The engine has no `enabled`
   *  flag for policies — there is no enable/disable in Phase C. */
  rules: string[];
  /** Present on list; absent on the create response. */
  createdAt?: string;
  /** Present on list; absent on the create response. */
  updatedAt?: string;
  createdBy?: string;
}

export interface CreateAaaPolicyRequest {
  sessionId: string;
  name: string;
  description?: string;
  rules: string[];
}

export interface UpdateAaaPolicyRequest {
  sessionId: string;
  id: string;
  name?: string;
  description?: string;
  rules?: string[];
}

export type ApprovalStatus = "pending" | "approved" | "rejected";

export interface Approval {
  id: string;
  title: string;
  description: string;
  requestedBy: string;
  /** Present on list; absent on the request response. */
  createdAt?: string;
  status: ApprovalStatus;
  decidedBy?: string | null;
  decidedAt?: string | null;
  /** Reason supplied with the approve/reject decision (or the request). */
  reason?: string | null;
}

export interface RequestApprovalRequest {
  sessionId: string;
  title: string;
  description: string;
}

export interface DecideApprovalRequest {
  sessionId: string;
  id: string;
  /** A reason is required for both approve and reject (contract). */
  reason: string;
}

/**
 * TACACS+/RADIUS configuration, exactly as the engine stores it
 * (opaque JSON in `service_config`). The protocol servers themselves
 * are NOT implemented in Phase C (contract §TACACS+/RADIUS scope):
 * these records are configuration + client registry only.
 * `protocolServer` is `"not-implemented"` while that holds — the UI
 * must show the protocol-server capability as not-implemented, never
 * as running.
 */
export interface TacacsConfig {
  enabled: boolean;
  port: number;
  timeoutSeconds: number;
  retries: number;
  singleConnection: boolean;
  serverGroups: string[];
  protocolServer?: string;
}

export interface SetTacacsConfigRequest {
  sessionId: string;
  enabled?: boolean;
  port?: number;
  timeoutSeconds?: number;
  retries?: number;
  singleConnection?: boolean;
  serverGroups?: string[];
}

export interface RadiusConfig {
  enabled: boolean;
  /** Listening port (default 1812; mirrors `authPort`). */
  port: number;
  authPort: number;
  accountingPort: number;
  timeoutSeconds: number;
  retries: number;
  serverGroups: string[];
  protocolServer?: string;
}

export interface SetRadiusConfigRequest {
  sessionId: string;
  enabled?: boolean;
  port?: number;
  authPort?: number;
  accountingPort?: number;
  timeoutSeconds?: number;
  retries?: number;
  serverGroups?: string[];
}

export interface AaaClient {
  id: string;
  name: string;
  /** Client address (IP or hostname). */
  address: string;
  /** Which protocol service this client is registered with. */
  service: "tacacs" | "radius";
  enabled: boolean;
  /** True when a shared secret is stored. The value itself is
   *  never returned by a read — only this boolean. */
  secretConfigured: boolean;
  createdAt: string;
  updatedAt: string;
}

/** Returned by addClient: client metadata only. The shared secret
 *  is write-only — supplied by the operator, never returned. */
export type AddClientResponse = AaaClient;

/** Returned by rotateClientSecret: metadata only, no plaintext. */
export interface RotateClientSecretResponse {
  id: string;
  secretConfigured: boolean;
  rotatedAt?: string;
}

export interface CreateClientRequest {
  sessionId: string;
  name: string;
  address: string;
  protocol: "tacacs" | "radius";
  /** Shared secret for this client, supplied by the operator.
   *  Write-only: never returned by any method. */
  sharedSecret: string;
}

export interface UpdateClientRequest {
  sessionId: string;
  id: string;
  name?: string;
  address?: string;
  enabled?: boolean;
}

export interface ServerGroup {
  id: string;
  name: string;
  /** Which protocol service this group belongs to. */
  service: "tacacs" | "radius";
  members: string[];
  description?: string;
  createdAt: string;
}

export interface CreateGroupRequest {
  sessionId: string;
  name: string;
  service: "tacacs" | "radius";
  members: string[];
  description?: string;
}

export interface UpdateGroupRequest {
  sessionId: string;
  id: string;
  name?: string;
  members?: string[];
  description?: string;
}

export interface AccountingRecord {
  id: string;
  /** Which protocol service recorded this: "tacacs" | "radius". */
  service: "tacacs" | "radius";
  username: string;
  /** Client (device) the record is about. */
  client: string;
  action: string;
  startedAt: string;
  stoppedAt: string | null;
  result: string;
  /** Extra detail recorded by the engine, if any. */
  details?: Record<string, unknown>;
}

export interface AccessDecision {
  id: string;
  actor: string;
  resource: string;
  /** Engine verdict string (e.g. "allow" / "deny"). */
  decision: string;
  reason: string;
  timestamp: string;
}

export interface SecurityEvent {
  id: string;
  eventType: string;
  /** Engine vocabulary: info/warning/critical, plus high from Relay
   *  host-key events. Kept open (string) so an unrecognised value
   *  reaches the UI as unknown instead of being type-erased. */
  severity: "info" | "warning" | "critical" | "high" | (string & {});
  actor: string;
  detail: string;
  timestamp: string;
  /** Step 13: who acknowledged the event, and when (null = unacknowledged). */
  acknowledgedBy?: string | null;
  acknowledgedAt?: string | null;
}

export interface SecretRef {
  id: string;
  name: string;
  kind: string;
  /** Where the secret is used / what it points at. */
  reference: string;
  createdBy: string;
  /** Present on list; absent on the create response. */
  createdAt?: string;
  /** Present on list; absent on the create response. */
  updatedAt?: string;
}

export interface CreateSecretRequest {
  sessionId: string;
  name: string;
  kind: string;
  reference?: string;
  /** Secret value. Accepted at creation only; never returned afterwards. */
  value: string;
}

export interface AppSettings {
  instanceName: string;
  auditRetentionDays: number;
  logLevel: string;
}

/** Method names exposed on the preload bridge. Every method returns an
 *  ApiResult; privileged methods are authorised by the Rust engine,
 *  never by the renderer. */
export type MoleculeMethod =
  | "app.getStatus"
  | "app.restartEngine"
  | "auth.login"
  | "auth.mfaChallenge"
  | "auth.setupFirstAdmin"
  | "auth.logout"
  | "auth.changePassword"
  | "auth.setupMfa"
  | "auth.verifyMfaSetup"
  | "auth.regenerateRecoveryCodes"
  | "auth.me"
  | "auth.adminResetPassword"
  | "auth.adminResetMfa"
  | "users.list"
  | "users.create"
  | "users.update"
  | "users.delete"
  | "users.suspend"
  | "users.reactivate"
  | "users.revokeSessions"
  | "roles.list"
  | "roles.create"
  | "roles.update"
  | "roles.delete"
  | "sessions.list"
  | "sessions.revoke"
  | "sessions.revokeAll"
  | "health.list"
  | "audit.list"
  | "audit.verifyChain"
  | "policies.getAuth"
  | "policies.setAuth"
  | "aaa.policies.list"
  | "aaa.policies.create"
  | "aaa.policies.update"
  | "aaa.approvals.list"
  | "aaa.approvals.request"
  | "aaa.approvals.approve"
  | "aaa.approvals.reject"
  | "aaa.tacacs.getConfig"
  | "aaa.tacacs.setConfig"
  | "aaa.tacacs.listClients"
  | "aaa.tacacs.addClient"
  | "aaa.tacacs.updateClient"
  | "aaa.tacacs.disableClient"
  | "aaa.tacacs.rotateClientSecret"
  | "aaa.tacacs.listAccounting"
  | "aaa.radius.getConfig"
  | "aaa.radius.setConfig"
  | "aaa.radius.listClients"
  | "aaa.radius.addClient"
  | "aaa.radius.updateClient"
  | "aaa.radius.disableClient"
  | "aaa.radius.rotateClientSecret"
  | "aaa.radius.listAccounting"
  | "aaa.groups.list"
  | "aaa.groups.create"
  | "aaa.groups.update"
  | "aaa.groups.delete"
  | "aaa.accounting.list"
  | "aaa.accessDecisions.list"
  | "aaa.securityEvents.list"
  | "aaa.securityEvents.acknowledge"
  | "aaa.secrets.list"
  | "aaa.secrets.create"
  | "aaa.secrets.rotate"
  | "aaa.secrets.delete"
  | "vault.status"
  | "vault.secrets.list"
  | "vault.secrets.create"
  | "vault.secrets.rotate"
  | "vault.secrets.revoke"
  | "vault.secrets.delete"
  | "vault.bindings.list"
  | "vault.bindings.bind"
  | "vault.bindings.unbind"
  | "vault.testSecret"
  | "vault.kek.rotate"
  | "vault.degraded.acknowledge"
  | "vault.audit.list"
  | "settings.get"
  | "settings.set"
  | "itsm.incident.list"
  | "itsm.incident.get"
  | "itsm.incident.create"
  | "itsm.incident.update"
  | "itsm.incident.transition"
  | "itsm.incident.assign"
  | "itsm.incident.escalate"
  | "itsm.incident.resolve"
  | "itsm.incident.close"
  | "itsm.incident.reopen"
  | "itsm.incident.cancel"
  | "itsm.incident.declareMajor"
  | "itsm.incident.clearMajor"
  | "itsm.incident.addComment"
  | "itsm.incident.addWorkNote"
  | "itsm.incident.addWatcher"
  | "itsm.incident.removeWatcher"
  | "itsm.incident.addAttachment"
  | "itsm.incident.listActivities"
  | "itsm.incident.listAttachments"
  | "itsm.incident.addLink"
  | "itsm.incident.removeLink"
  | "itsm.incident.setCustomFieldValue"
  | "itsm.incident.delete"
  | "itsm.customField.listDefinitions"
  | "itsm.customField.createDefinition"
  | "itsm.customField.updateDefinition"
  | "itsm.customField.deprecateDefinition"
  | "itsm.customField.migrateValues"
  | "itsm.outbox.status"
  | "itsm.outbox.list"
  | "itsm.outbox.dispatch"
  | "itsm.outbox.retry"
  | "itsm.outbox.discard"
  | "itsm.outbox.replay"
  | "events.list"
  | "events.get"
  | "events.schema.list"
  | "events.schema.get"
  | "events.dlq.list"
  | "events.rules.list"
  | "events.rules.get"
  | "events.rules.create"
  | "events.rules.update"
  | "events.rules.enable"
  | "events.rules.disable"
  | "events.rules.test"
  | "events.kafka.status"
  | "events.kafka.configure"
  | "search.query"
  | "search.status"
  | "search.reindex"
  | "search.reconcile"
  | "search.mappings.list"
  | "search.mappings.update"
  | "search.elasticsearch.configure"
  | "search.elasticsearch.getConfig"
  | "search.elasticsearch.disable"
  | "search.elasticsearch.probe"
  | "search.elasticsearch.rebuild"
  | "search.elasticsearch.reconcile"
  | "integration.adapters.list"
  | "integration.adapter.profile"
  | "integration.adapter.defaultMapping"
  | "integration.instance.create"
  | "integration.instance.list"
  | "integration.instance.get"
  | "integration.instance.update"
  | "integration.instance.delete"
  | "integration.instance.testConnection"
  | "integration.capabilities.list"
  | "integration.capabilities.discover"
  | "integration.mapping.create"
  | "integration.mapping.list"
  | "integration.mapping.get"
  | "integration.mapping.activate"
  | "integration.mapping.validate"
  | "integration.sync.run"
  | "integration.sync.listRuns"
  | "integration.sync.getRun"
  | "integration.review.list"
  | "integration.review.resolve"
  | "integration.correlation.list"
  | "integration.correlation.link"
  | "integration.snapshot.get"
  | "integration.generic.importOpenApi"
  | "integration.generic.listDefinitions"
  | "integration.generic.getDefinition"
  | "integration.generic.testConnection"
  | "integration.generic.dryRun"
  | "integration.health.list"
  | "itsm.change.list"
  | "itsm.change.get"
  | "itsm.change.create"
  | "itsm.change.createFromIncident"
  | "itsm.change.update"
  | "itsm.change.transition"
  | "itsm.change.requestApproval"
  | "itsm.change.decideApproval"
  | "itsm.change.revokeApproval"
  | "itsm.change.schedule"
  | "itsm.change.checkConflicts"
  | "itsm.change.startPrecheck"
  | "itsm.change.completePrecheck"
  | "itsm.change.recordBackup"
  | "itsm.change.dryRun"
  | "itsm.change.execute"
  | "itsm.change.recordExecution"
  | "itsm.change.rollback"
  | "itsm.change.verify"
  | "itsm.change.close"
  | "itsm.change.cancel"
  | "itsm.change.addComment"
  | "itsm.change.addWorkNote"
  | "itsm.change.addLink"
  | "itsm.change.removeLink"
  | "itsm.change.addAttachment"
  | "itsm.change.listAttachments"
  | "itsm.change.setCustomFieldValue"
  | "itsm.change.listActivities"
  | "itsm.change.listCalendar"
  | "itsm.change.addCalendarEntry"
  | "itsm.change.createTemplate"
  | "itsm.change.listTemplates"
  | "itsm.change.getTemplate"
  | "itsm.change.deactivateTemplate"
  | "itsm.change.delete"
  // ITSM Step 4 — native problems, service requests, catalog, CMDB,
  // SLA, knowledge, generic approvals (rust/src/itsm_step4.rs,
  // migration v4). 102 methods, additive under apiVersion "1".
  | "itsm.approval.list"
  | "itsm.approval.get"
  | "itsm.approval.decide"
  | "itsm.approval.revoke"
  | "itsm.problem.list"
  | "itsm.problem.get"
  | "itsm.problem.create"
  | "itsm.problem.createFromIncidents"
  | "itsm.problem.update"
  | "itsm.problem.transition"
  | "itsm.problem.resolve"
  | "itsm.problem.close"
  | "itsm.problem.reopen"
  | "itsm.problem.cancel"
  | "itsm.problem.assign"
  | "itsm.problem.recordRootCause"
  | "itsm.problem.markKnownError"
  | "itsm.problem.addWorkaround"
  | "itsm.problem.linkIncident"
  | "itsm.problem.unlinkIncident"
  | "itsm.problem.recurrence"
  | "itsm.problem.addActionItem"
  | "itsm.problem.updateActionItem"
  | "itsm.problem.addEvidence"
  | "itsm.problem.linkChange"
  | "itsm.problem.addComment"
  | "itsm.problem.listActivities"
  | "itsm.problem.delete"
  | "itsm.problem.createKnowledgeDraft"
  | "itsm.request.list"
  | "itsm.request.get"
  | "itsm.request.create"
  | "itsm.request.transition"
  | "itsm.request.triage"
  | "itsm.request.requestApproval"
  | "itsm.request.decideApproval"
  | "itsm.request.startFulfilment"
  | "itsm.request.updateTask"
  | "itsm.request.fulfil"
  | "itsm.request.close"
  | "itsm.request.reopen"
  | "itsm.request.cancel"
  | "itsm.request.addComment"
  | "itsm.request.addAttachment"
  | "itsm.request.listAttachments"
  | "itsm.request.listActivities"
  | "itsm.request.delete"
  | "itsm.request.createChange"
  | "itsm.catalog.list"
  | "itsm.catalog.get"
  | "itsm.catalog.listCategories"
  | "itsm.catalog.create"
  | "itsm.catalog.update"
  | "itsm.catalog.deactivate"
  | "itsm.catalog.activate"
  | "itsm.catalog.order"
  | "itsm.cmdb.listClasses"
  | "itsm.cmdb.getClass"
  | "itsm.cmdb.createClass"
  | "itsm.cmdb.listCis"
  | "itsm.cmdb.getCi"
  | "itsm.cmdb.createCi"
  | "itsm.cmdb.updateCi"
  | "itsm.cmdb.transitionCi"
  | "itsm.cmdb.deleteCi"
  | "itsm.cmdb.addRelationship"
  | "itsm.cmdb.removeRelationship"
  | "itsm.cmdb.listRelationships"
  | "itsm.cmdb.topology"
  | "itsm.cmdb.blastRadius"
  | "itsm.cmdb.findDuplicates"
  | "itsm.cmdb.mergeCis"
  | "itsm.cmdb.reconcileCandidate"
  | "itsm.cmdb.listReconConflicts"
  | "itsm.cmdb.resolveReconConflict"
  | "itsm.cmdb.setCustomFieldValue"
  | "itsm.sla.listPolicies"
  | "itsm.sla.getPolicy"
  | "itsm.sla.createPolicy"
  | "itsm.sla.updatePolicy"
  | "itsm.sla.deactivatePolicy"
  | "itsm.sla.listCalendars"
  | "itsm.sla.getCalendar"
  | "itsm.sla.createCalendar"
  | "itsm.sla.updateCalendar"
  | "itsm.sla.evaluate"
  | "itsm.sla.pause"
  | "itsm.sla.resume"
  | "itsm.sla.listEvaluations"
  | "itsm.knowledge.list"
  | "itsm.knowledge.get"
  | "itsm.knowledge.create"
  | "itsm.knowledge.update"
  | "itsm.knowledge.submitForReview"
  | "itsm.knowledge.publish"
  | "itsm.knowledge.requestApproval"
  | "itsm.knowledge.archive"
  | "itsm.knowledge.expire"
  | "itsm.knowledge.addFeedback"
  | "itsm.knowledge.linkRecord"
  | "itsm.knowledge.listRevisions"
  | "itsm.knowledge.delete"
  // ITSM Step 9 — decision intelligence foundation (migration v11,
  // rust/src/itsm_step9.rs, verified by 9 stdio integration tests in
  // rust/tests/itsm_step9_tests.rs). 26 methods, additive under
  // apiVersion "1". `intel:admin` (Admin only) administers models,
  // datasets and evaluations; decision reads/feedback reuse the
  // source record's own read/write permission; provider
  // list/health/status need only a valid session.
  | "intel.status"
  | "intel.provider.list"
  | "intel.provider.health"
  | "intel.features.extract"
  | "intel.decision.request"
  | "intel.decision.list"
  | "intel.decision.get"
  | "intel.feedback.record"
  | "intel.feedback.list"
  | "intel.model.list"
  | "intel.model.get"
  | "intel.model.register"
  | "intel.model.approve"
  | "intel.model.activate"
  | "intel.model.deprecate"
  | "intel.model.quarantine"
  | "intel.model.rollback"
  | "intel.dataset.create"
  | "intel.dataset.list"
  | "intel.dataset.get"
  | "intel.dataset.addRow"
  | "intel.dataset.quarantine"
  | "intel.dataset.unquarantine"
  | "intel.evaluation.run"
  | "intel.evaluation.list"
  | "intel.evaluation.get"
  // ITSM Step 10 — Laya prototype, evaluation-only (migration v12,
  // rust/src/itsm_step10.rs). 7 methods, additive under apiVersion
  // "1". `intel:admin` (Admin only) administers checkpoints and
  // runs; status/checkpoint reads need only a valid session.
  | "intel.prototype.status"
  | "intel.prototype.checkpoint.register"
  | "intel.prototype.checkpoint.list"
  | "intel.prototype.checkpoint.get"
  | "intel.prototype.run"
  | "intel.prototype.run.list"
  | "intel.prototype.run.get"
  // ITSM Step 12 — advanced intelligence (migration v14,
  // rust/src/itsm_step12.rs). 12 methods, additive under apiVersion
  // "1". `intel:admin` (Admin only) administers thresholds,
  // feedback summary, comparisons, calibrations and the gate run;
  // threshold reads and gate-verdict reads need only a valid session.
  | "intel.usecase.thresholds.get"
  | "intel.usecase.thresholds.set"
  | "intel.feedback.summary"
  | "intel.compare.run"
  | "intel.compare.list"
  | "intel.compare.get"
  | "intel.calibration.fit"
  | "intel.calibration.list"
  | "intel.calibration.get"
  | "intel.changerisk.gate"
  | "intel.changerisk.gate.list"
  | "intel.changerisk.gate.get"
  // ITSM Step 14 — workflow engine foundation (migration v16,
  // rust/src/workflow.rs). 17 methods, additive under apiVersion
  // "1". `workflow:read` (Admin/Operator/Read-Only) reads
  // definitions and instances; `workflow:manage` (Admin only)
  // creates/updates/enables/disables definitions and starts,
  // cancels, advances, processes timers and checks steps;
  // `workflow:signal` (Admin/Operator) delivers signals.
  // `workflow.recover` (Automation Studio Phase 2 W6) runs the
  // recovery pass: `workflow:recover` (Admin only) on the Admin
  // on-demand path; the maintenance tick authenticates with the
  // per-launch token instead of a session (actor
  // `system:maintenance`). `workflow.reconcile` /
  // `workflow.resume_compensation` / `workflow.releaseRelaySlot` /
  // `workflow.abandon_compensation` (Automation Studio Phase 2 W7)
  // are `workflow:manage`.
  | "workflow.definition.create"
  | "workflow.definition.update"
  | "inventory.list"
  | "inventory.create"
  | "inventory.update"
  | "inventory.observe"
  | "inventory.delete"
  | "inventory.get"
  | "inventory.validateStepIo"
  | "qapp.definition.list"
  | "qapp.definition.get"
  | "qapp.definition.create"
  | "qapp.definition.update"
  | "qapp.definition.publish"
  | "qapp.definition.deprecate"
  | "qapp.run"
  | "qapp.run.list"
  | "qapp.run.get"
  | "qapp.schema.describe"
  | "assurance.definition.list"
  | "assurance.definition.get"
  | "assurance.definition.create"
  | "assurance.definition.update"
  | "assurance.definition.publish"
  | "assurance.run"
  | "assurance.run.list"
  | "assurance.schedule.create"
  | "assurance.schedule.list"
  | "assurance.schedule.sweep"
  | "assurance.definition.export"
  | "assurance.definition.import"
  | "sot.site.list"
  | "sot.site.get"
  | "sot.site.create"
  | "sot.site.update"
  | "sot.site.delete"
  | "sot.device.list"
  | "sot.device.get"
  | "sot.device.create"
  | "sot.device.update"
  | "sot.device.delete"
  | "sot.interface.list"
  | "sot.interface.get"
  | "sot.interface.create"
  | "sot.interface.update"
  | "sot.interface.delete"
  | "sot.prefix.list"
  | "sot.prefix.get"
  | "sot.prefix.create"
  | "sot.prefix.update"
  | "sot.prefix.delete"
  | "sot.ip.list"
  | "sot.ip.get"
  | "sot.ip.create"
  | "sot.ip.update"
  | "sot.ip.delete"
  | "sot.vlan.list"
  | "sot.vlan.get"
  | "sot.vlan.create"
  | "sot.vlan.update"
  | "sot.vlan.delete"
  | "sot.vrf.list"
  | "sot.vrf.get"
  | "sot.vrf.create"
  | "sot.vrf.update"
  | "sot.vrf.delete"
  | "sot.customField.list"
  | "sot.customField.get"
  | "sot.customField.create"
  | "sot.customField.update"
  | "sot.customField.delete"
  | "sot.customField.setValue"
  | "sot.customField.listValues"
  | "sot.tag.list"
  | "sot.tag.create"
  | "sot.tag.delete"
  | "sot.tag.assign"
  | "sot.tag.unassign"
  | "sot.provenance.list"
  | "sot.provenance.setAuthority"
  | "sot.observed.record"
  | "sot.observed.list"
  | "sot.snapshot.create"
  | "sot.snapshot.list"
  | "sot.snapshot.get"
  | "sot.export"
  | "spine.changeset.create"
  | "spine.changeset.list"
  | "spine.changeset.get"
  | "spine.changeset.plan"
  | "spine.changeset.submit"
  | "spine.changeset.approve"
  | "spine.changeset.reject"
  | "spine.changeset.cancel"
  | "spine.target.list"
  | "spine.run.start"
  | "spine.run.list"
  | "spine.run.get"
  | "spine.run.reconcile"
  | "spine.lease.list"
  | "spine.lease.release"
  | "spine.journal.list"
  | "spine.reconcile"
  | "spine.driver.list"
  | "gitops.pipeline.create"
  | "gitops.pipeline.list"
  | "gitops.pipeline.get"
  | "gitops.reconcile"
  | "gitops.execute"
  | "gitops.finalize"
  | "gitops.status"
  | "gitops.policy.get"
  | "gitops.policy.set"
  | "gitops.intent.validate"
  | "gitops.intent.commit"
  | "gitops.pr.list" | "gitops.pr.get" | "gitops.pr.comment" | "gitops.pr.close"
  | "adapter.type.list"
  | "adapter.list"
  | "adapter.get"
  | "adapter.create"
  | "adapter.update"
  | "adapter.delete"
  | "adapter.health.check"
  | "adapter.sync"
  | "adapter.binding.list"
  | "adapter.conflict.list"
  | "adapter.customFieldRegistry.list"
  | "adapter.conflict.resolve"
  | "adapter.syncRun.list"
  | "adapter.itsm.ticket.list"
  | "adapter.itsm.ticket.get"
  | "adapter.itsm.approval.list"
  | "adapter.itsm.activity.list"
  | "adapter.itsm.stage.request"
  | "adapter.itsm.stage.decide"
  | "adapter.itsm.comment"
  | "adapter.itsm.approval.decide"
  | "adapter.itsm.wiring.create"
  | "adapter.itsm.wiring.list"
  | "adapter.itsm.wiring.delete"
  | "adapter.itsm.trigger.list"
  | "adapter.itsm.trigger.decide"
  | "adapter.itsm.trigger.tick"
  | "adapter.cron.list"
  | "adapter.cron.create"
  | "adapter.cron.update"
  | "adapter.cron.delete"
  | "adapter.cron.runNow"
  | "adapter.webhook.get"
  | "adapter.webhook.createOrRotate"
  | "adapter.webhook.disable"
  | "adapter.webhook.test"
  | "config.varSet.list"
  | "config.varSet.create"
  | "config.varSet.update"
  | "config.varSet.delete"
  | "config.render.create"
  | "config.render.list"
  | "config.render.get"
  | "config.drift.create"
  | "config.drift.list"
  | "config.drift.get"
  | "config.propose"
  | "push.status"
  | "push.killSwitch.set"
  | "push.labDevice.upsert"
  | "push.labDevice.list"
  | "push.record.list"
  | "automation.status"
  | "automation.plan.create"
  | "automation.plan.list"
  | "automation.plan.get"
  | "automation.record.list"
  | "writeback.status"
  | "writeback.field.register"
  | "writeback.field.list"
  | "writeback.binding.confirm"
  | "writeback.binding.list"
  | "writeback.binding.revoke"
  | "writeback.probe"
  | "writeback.labObject.upsert"
  | "writeback.proposal.create"
  | "writeback.proposal.list"
  | "writeback.proposal.get"
  | "writeback.outbox.list"
  | "writeback.reconcile"
  | "writeback.compensate"
  | "discovery.status"
  | "discovery.scope.create"
  | "discovery.scope.list"
  | "discovery.scope.get"
  | "discovery.scope.sign"
  | "discovery.labTarget.upsert"
  | "discovery.run.create"
  | "discovery.run.list"
  | "discovery.run.get"
  | "discovery.draft.list"
  | "discovery.draft.get"
  | "discovery.draft.promote"
  | "discovery.draft.reject" | "discovery.subnet.scan" | "discovery.subnet.list" | "discovery.subnet.import" | "discovery.csv.import"
  | "queen.status"
  | "queen.killSwitch.set"
  | "queen.subscription.create"
  | "queen.subscription.list"
  | "queen.subscription.setEnabled"
  | "queen.event.publish"
  | "queen.event.list"
  | "queen.event.get"
  | "queen.delivery.claim"
  | "queen.delivery.ack"
  | "queen.delivery.nack"
  | "queen.delivery.list"
  | "queen.dlq.list"
  | "queen.dlq.requeue"
  | "queen.replay"
  | "transport.status"
  | "transport.settings.set"
  | "transport.changes.list"
  | "git.repo.list"
  | "git.repo.get"
  | "git.repo.create"
  | "git.repo.update"
  | "git.repo.archive"
  | "git.repo.unarchive"
  | "git.repo.delete"
  | "git.tree.list"
  | "git.file.get"
  | "git.commit.list"
  | "git.commit.get"
  | "git.diff.get"
  | "git.ref.list"
  | "git.protection.list"
  | "git.protection.set"
  | "git.push_operations.list"
  | "git.clone_info"
  | "git.consumer.export"
  | "git.consumer.import_draft"
  | "git.consumer.pins"
  | "git.backup.create"
  | "git.backup.list"
  | "git.backup.restore"
  | "git.gc"
  | "git.quarantine.list"
  | "git.quarantine.purge"
  | "api.token.create"
  | "api.token.list"
  | "api.token.revoke"
  | "api.token.revokeAll"
  | "api.token.releaseQuarantine"
  | "api.token.policy.get"
  | "api.token.policy.set"
  | "api.posture.get"
  | "api.posture.set"
  | "workflow.definition.list"
  | "workflow.definition.get"
  | "workflow.definition.enable"
  | "workflow.definition.disable"
  | "workflow.catalog.get"
  | "workflow.start"
  | "workflow.signal"
  | "workflow.cancel"
  | "workflow.describe"
  | "workflow.getInstance"
  | "workflow.listInstances"
  | "workflow.advance"
  | "workflow.processTimers"
  | "workflow.checkStep"
  | "workflow.recover"
  | "workflow.reconcile"
  | "workflow.resume_compensation"
  | "workflow.releaseRelaySlot"
  | "workflow.abandon_compensation"
  // Self-update #35 — staged self-update with exclusive engine
  // handover and rollback. All `update.*` methods are Admin-only
  // (`update:admin`); the supervisor also calls them with the
  // per-launch maintenance token (actor `system:update`).
  // `app.updateRun` is the Electron-main supervisor entry point:
  // it drives the whole update (prepare → build in `staged` →
  // handover → restart → health → promote/rollback) and is only
  // callable from the main process's own IPC handler, never
  // directly from the renderer.
  | "update.check"
  | "update.prepare"
  | "update.status"
  | "update.set_stage"
  | "update.begin_maintenance"
  | "update.handover"
  | "update.health"
  | "update.rollback_decision"
  | "update.record_outcome"
  | "app.updateRun"
  // ITSM Step 16 — local Relay (migration v18). 37 methods,
  // additive under apiVersion "1". Permissions per the migration
  // v18 grants (authoritative; Relay Design §6.2 as built):
  // `relay:read` (Admin / Operator / Read-Only) reads health,
  // jobs, groups, nodes, host keys and evidence; `relay:manage`
  // (Admin only) administers groups, nodes, endpoints, host keys,
  // credentials and platform capabilities; `relay:submit` (Admin
  // only) submits and cancels jobs — when a `changeId` is given
  // the method also re-checks `itsm.change:execute`. The engine
  // is the authority; these names are the Step 16 method contract
  // the engine worker implements.
  | "relay.health"
  | "relay.worker.start"
  | "relay.job.submit"
  | "relay.job.get"
  | "relay.job.list"
  | "relay.job.cancel"
  | "relay.group.create"
  | "relay.group.list"
  | "relay.group.get"
  | "relay.group.addMember"
  | "relay.group.removeMember"
  | "relay.group.suspend"
  | "relay.group.revoke"
  | "relay.node.register"
  | "relay.node.list"
  | "relay.node.get"
  | "relay.node.suspend"
  | "relay.node.revoke"
  | "relay.hostkey.trust"
  | "relay.hostkey.list"
  | "relay.hostkey.rotate"
  | "relay.hostkey.revoke"
  | "relay.evidence.list"
  | "relay.evidence.get"
  | "relay.evidence.getChunk"
  | "relay.evidence.delete"
  | "relay.endpoint.create"
  | "relay.endpoint.list"
  | "relay.endpoint.get"
  | "relay.endpoint.update"
  | "relay.endpoint.retire"
  | "relay.device.setPlatformFacts"
  | "relay.device.getPlatformFacts"
  | "relay.device.setCredential"
  | "relay.device.listCredentials"
  | "relay.device.revokeCredential"
  | "relay.device.compareBaseline"
  | "relay.platform.listCapabilities"
  | "relay.platform.setCapability"
  // ITSM Step 17 — pre/post checks + TextFSM templates
  // (MOLECULE_ITSM_STEP17_CHECKS_DESIGN.md §§2–3, 7–8, 11).
  // Method contract as given to the engine worker; the engine
  // is the authority. `checks.pack.test` runs a draft pack
  // read-only against a lab CI; `checks.precheck.run` runs a
  // published pack version's `pre` phase. `unevaluated` is a
  // first-class result status alongside pass/fail/skip.
  | "checks.pack.create"
  | "checks.pack.get"
  | "checks.pack.list"
  | "checks.pack.update"
  | "checks.pack.publish"
  | "checks.pack.retire"
  | "checks.pack.test"
  | "checks.precheck.run"
  | "checks.verify.run"
  | "checks.rollback.execute"
  | "checks.run.get"
  | "checks.run.list"
  | "textfsm.template.create"
  | "textfsm.template.get"
  | "textfsm.template.list"
  | "textfsm.template.update"
  | "textfsm.template.publish"
  | "textfsm.template.retire"
  | "textfsm.template.validate"
  | "textfsm.template.testParse"
  | "textfsm.coverage";

// ---------------------------------------------------------------------------
// Self-update #35 — staged self-update with exclusive engine handover
// and rollback (rust/src/update.rs). All `update.*` methods are
// Admin-only (`update:admin`); the supervisor also calls them with
// the per-launch maintenance token (actor `system:update`).
// ---------------------------------------------------------------------------

/** `update.check` — lightweight availability check (on-demand
 *  only; no background auto-check). `checked: false` means the
 *  remote could not be reached (the UI shows "couldn't check"). */
export interface UpdateCheckResult {
  checked: boolean;
  available: boolean;
  currentCommit?: string;
  candidateCommit?: string;
  reason?: string;
}

/** The release manifest (Q5): component-aware restart
 *  classification for a candidate. Docs/tests = no restart,
 *  engine = engine restart, unknown = conservative full restart. */
export interface ReleaseManifest {
  version: string;
  commit: string;
  previousCommit: string;
  components: string[];
  buildTargets: string[];
  engineRestart: boolean;
  electronRestart: boolean;
  rendererReload: boolean;
  migrationRequired: boolean;
  /** Explicit schema expectation: "bump" | "unchanged" |
   *  "data-only" | "unknown". Absent on legacy manifests. */
  schemaExpectation?: "bump" | "unchanged" | "data-only" | "unknown";
  minCompatibleSchema: number;
  maxRollbackSchema: number;
  longStartup: boolean;
}

/** One row of `update_operations` (migration v27), as returned by
 *  `update.status` / `update.prepare` / `update.set_stage` /
 *  `update.begin_maintenance` / `update.record_outcome`. */
export interface UpdateOperation {
  operationId: string;
  state: string;
  requestedBy: string;
  requestedAt: string;
  remoteUrl: string;
  branch: string;
  previousCommit: string | null;
  candidateCommit: string | null;
  tag: string | null;
  verificationResult: unknown;
  buildResult: unknown;
  preflightResult: unknown;
  migrationResult: unknown;
  handoverResult: unknown;
  healthResult: unknown;
  activationResult: unknown;
  failureReason: string | null;
  manifest: ReleaseManifest | null;
  createdAt: string;
  updatedAt: string;
}

/** `update.prepare` — when an update is available the manifest +
 *  changed paths are returned; when already up to date the
 *  current/candidate commits are returned instead. */
export type UpdatePrepareResult =
  | { available: true; operation: UpdateOperation; manifest: ReleaseManifest; changedPaths: string[] }
  | { available: false; operation: UpdateOperation; currentCommit: string; candidateCommit: string };

/** One layer of the `update.health` report (Q6). */
export interface UpdateHealthLayer {
  name: string;
  passed: boolean;
  detail: string;
}

/** `update.health` — the layered health report (process →
 *  protocol → version → DB → ownership → recovery → application). */
export interface UpdateHealthResult {
  passed: boolean;
  layers: UpdateHealthLayer[];
  schemaVersion: number;
  appVersion: string;
}

/** The schema-aware rollback decision (Q6). */
export type RollbackDecision =
  | "restart_previous"
  | "restore_backup_then_restart_previous"
  | "recovery";

/** `update.rollback_decision` — the pure decision + its inputs. */
export interface UpdateRollbackDecisionResult {
  decision: RollbackDecision;
  candidateSchema: number;
  maxRollbackSchema: number;
  candidateAcceptedWrites: boolean;
  migrationFailed: boolean;
  verifiedBackupAvailable: boolean;
}

/** `app.updateRun` — the supervisor run's terminal outcome. */
export interface UpdateRunResult {
  outcome: "promoted" | "rolled_back" | "recovery" | "failed" | "cancelled";
  operation: UpdateOperation;
  detail?: string;
}

/** Raw bridge contract (preload ↔ main). Methods that need a session
 *  take it explicitly in the request object; the renderer-side wrapper
 *  in `src/renderer/lib/api.ts` injects the in-memory session id so
 *  pages never handle tokens themselves. */
export interface MoleculeApi {
  getStatus(): Promise<ApiResult<AppStatus>>;
  restartEngine(): Promise<ApiResult<null>>;
  // Self-update #35 (Admin-only; the engine enforces `update:admin`).
  updateCheck(req: { sessionId: string; repoDir?: string }): Promise<ApiResult<UpdateCheckResult>>;
  updatePrepare(req: { sessionId: string; repoDir?: string; tag?: string }): Promise<ApiResult<UpdatePrepareResult>>;
  updateStatus(req: { sessionId: string; operationId?: string }): Promise<ApiResult<{ operation: UpdateOperation | null }>>;
  updateSetStage(req: { sessionId: string; operationId: string; stage: string; result?: unknown }): Promise<ApiResult<{ operation: UpdateOperation }>>;
  updateBeginMaintenance(req: { sessionId: string; operationId: string }): Promise<ApiResult<{ operation: UpdateOperation; maintenance: boolean }>>;
  updateHandover(req: { sessionId: string; operationId: string }): Promise<ApiResult<{ released: boolean; runningNodes: number; releasedInstances: number; reason?: string }>>;
  updateHealth(req: { sessionId: string; operationId?: string; expectedCommit?: string; expectedSchema?: number; repoDir?: string }): Promise<ApiResult<UpdateHealthResult>>;
  updateRollbackDecision(req: { sessionId: string; candidateSchema: number; maxRollbackSchema: number; candidateAcceptedWrites?: boolean; migrationFailed?: boolean; verifiedBackupAvailable?: boolean }): Promise<ApiResult<UpdateRollbackDecisionResult>>;
  updateRecordOutcome(req: { sessionId: string; operationId: string; outcome: string; failureReason?: string }): Promise<ApiResult<{ operation: UpdateOperation }>>;
  /** The supervisor run (main process only): drives the whole
   *  update (prepare → build in `staged` → handover → restart →
   *  health → promote/rollback). Pass `operationId` to reuse an
   *  operation the renderer already prepared (to show the
   *  classification); otherwise the supervisor prepares fresh. */
  updateRun(req: { sessionId: string; tag?: string; operationId?: string }): Promise<ApiResult<UpdateRunResult>>;
  login(req: LoginRequest): Promise<ApiResult<LoginResponse>>;
  mfaChallenge(req: MfaChallengeRequest): Promise<ApiResult<LoginResponse>>;
  setupFirstAdmin(req: FirstAdminRequest): Promise<ApiResult<FirstAdminResponse>>;
  logout(sessionId: string): Promise<ApiResult<null>>;
  /** Step 13: `{"changed": true}` on the full-session path, a
   * `LoginResponse` (new session or fresh MFA pending session) on
   * the pending password-change path. */
  changePassword(req: ChangePasswordRequest): Promise<ApiResult<ChangePasswordResponse>>;
  setupMfa(req: { sessionId: string }): Promise<ApiResult<MfaSetupResponse>>;
  verifyMfaSetup(req: VerifyMfaSetupRequest): Promise<ApiResult<VerifyMfaSetupResponse>>;
  regenerateRecoveryCodes(req: RegenerateRecoveryCodesRequest): Promise<ApiResult<RegenerateRecoveryCodesResponse>>;
  /** Refresh of the current session (roles/permissions) — Step 13:
   * now implemented in the engine, no longer best-effort. */
  me(req: { sessionId: string }): Promise<ApiResult<LoginResponse>>;
  listUsers(req: { sessionId: string }): Promise<ApiResult<UserSummary[]>>;
  createUser(req: CreateUserRequest): Promise<ApiResult<UserSummary>>;
  updateUser(req: UpdateUserRequest): Promise<ApiResult<UserSummary>>;
  deleteUser(req: { sessionId: string; username: string }): Promise<ApiResult<null>>;
  /** Step 13: admin password reset (temporary password + forced
   * change on next login) and admin MFA reset (clears enrolment so
   * the user re-enrols). Both are for OTHER users; self-service
   * equivalents are changePassword / the MFA pages. */
  adminResetPassword(req: { sessionId: string; username: string; newPassword: string; mustChangePassword?: boolean }): Promise<ApiResult<null>>;
  adminResetMfa(req: { sessionId: string; username: string }): Promise<ApiResult<null>>;
  suspendUser(req: { sessionId: string; username: string }): Promise<ApiResult<UserSummary>>;
  reactivateUser(req: { sessionId: string; username: string }): Promise<ApiResult<UserSummary>>;
  revokeUserSessions(req: { sessionId: string; username: string }): Promise<ApiResult<null>>;
  listRoles(req: { sessionId: string }): Promise<ApiResult<Role[]>>;
  createRole(req: CreateRoleRequest): Promise<ApiResult<Role>>;
  updateRole(req: UpdateRoleRequest): Promise<ApiResult<Role>>;
  deleteRole(req: { sessionId: string; name: string }): Promise<ApiResult<null>>;
  listSessions(req: { sessionId: string }): Promise<ApiResult<SessionInfo[]>>;
  revokeSession(req: { sessionId: string; targetSessionId: string }): Promise<ApiResult<null>>;
  revokeAllSessions(req: { sessionId: string }): Promise<ApiResult<null>>;
  listHealth(): Promise<ApiResult<HealthEntry[]>>;
  listAudit(req: AuditFilters): Promise<ApiResult<AuditEvent[]>>;
  verifyAuditChain(req: { sessionId: string }): Promise<ApiResult<AuditChainVerification>>;
  getAuthPolicy(req: { sessionId: string }): Promise<ApiResult<AuthPolicy>>;
  setAuthPolicy(req: AuthPolicy & { sessionId: string }): Promise<ApiResult<AuthPolicy>>;
  listAaaPolicies(req: { sessionId: string }): Promise<ApiResult<AaaPolicy[]>>;
  createAaaPolicy(req: CreateAaaPolicyRequest): Promise<ApiResult<AaaPolicy>>;
  updateAaaPolicy(req: UpdateAaaPolicyRequest): Promise<ApiResult<AaaPolicy>>;
  listApprovals(req: { sessionId: string }): Promise<ApiResult<Approval[]>>;
  requestApproval(req: RequestApprovalRequest): Promise<ApiResult<Approval>>;
  approveApproval(req: DecideApprovalRequest): Promise<ApiResult<Approval>>;
  rejectApproval(req: DecideApprovalRequest): Promise<ApiResult<Approval>>;
  getTacacsConfig(req: { sessionId: string }): Promise<ApiResult<TacacsConfig>>;
  setTacacsConfig(req: SetTacacsConfigRequest): Promise<ApiResult<TacacsConfig>>;
  listTacacsClients(req: { sessionId: string }): Promise<ApiResult<AaaClient[]>>;
  addTacacsClient(req: CreateClientRequest): Promise<ApiResult<AddClientResponse>>;
  updateTacacsClient(req: UpdateClientRequest): Promise<ApiResult<AaaClient>>;
  disableTacacsClient(req: { sessionId: string; id: string }): Promise<ApiResult<null>>;
  rotateTacacsClientSecret(req: { sessionId: string; id: string; sharedSecret: string }): Promise<ApiResult<RotateClientSecretResponse>>;
  listTacacsAccounting(req: { sessionId: string }): Promise<ApiResult<AccountingRecord[]>>;
  getRadiusConfig(req: { sessionId: string }): Promise<ApiResult<RadiusConfig>>;
  setRadiusConfig(req: SetRadiusConfigRequest): Promise<ApiResult<RadiusConfig>>;
  listRadiusClients(req: { sessionId: string }): Promise<ApiResult<AaaClient[]>>;
  addRadiusClient(req: CreateClientRequest): Promise<ApiResult<AddClientResponse>>;
  updateRadiusClient(req: UpdateClientRequest): Promise<ApiResult<AaaClient>>;
  disableRadiusClient(req: { sessionId: string; id: string }): Promise<ApiResult<null>>;
  rotateRadiusClientSecret(req: { sessionId: string; id: string; sharedSecret: string }): Promise<ApiResult<RotateClientSecretResponse>>;
  listRadiusAccounting(req: { sessionId: string }): Promise<ApiResult<AccountingRecord[]>>;
  listGroups(req: { sessionId: string }): Promise<ApiResult<ServerGroup[]>>;
  createGroup(req: CreateGroupRequest): Promise<ApiResult<ServerGroup>>;
  updateGroup(req: UpdateGroupRequest): Promise<ApiResult<ServerGroup>>;
  deleteGroup(req: { sessionId: string; id: string }): Promise<ApiResult<null>>;
  listAccounting(req: { sessionId: string }): Promise<ApiResult<AccountingRecord[]>>;
  listAccessDecisions(req: { sessionId: string }): Promise<ApiResult<AccessDecision[]>>;
  listSecurityEvents(req: { sessionId: string }): Promise<ApiResult<SecurityEvent[]>>;
  /** Step 13: acknowledge one security event (triage marker, not a deletion). */
  acknowledgeSecurityEvent(req: { sessionId: string; id: string }): Promise<ApiResult<SecurityEvent>>;
  listSecrets(req: { sessionId: string }): Promise<ApiResult<SecretRef[]>>;
  createSecret(req: CreateSecretRequest): Promise<ApiResult<SecretRef>>;
  rotateSecret(req: { sessionId: string; id: string; value: string }): Promise<ApiResult<null>>;
  deleteSecret(req: { sessionId: string; id: string }): Promise<ApiResult<null>>;
  // Vault Phase 1 (issue #36): metadata-only; values never returned.
  vaultStatus(req: { sessionId: string } & Record<string, unknown>): Promise<ApiResult<any>>;
  vaultListSecrets(req: { sessionId: string } & Record<string, unknown>): Promise<ApiResult<any>>;
  vaultCreateSecret(req: { sessionId: string } & Record<string, unknown>): Promise<ApiResult<any>>;
  vaultRotateSecret(req: { sessionId: string } & Record<string, unknown>): Promise<ApiResult<any>>;
  vaultRevokeSecret(req: { sessionId: string } & Record<string, unknown>): Promise<ApiResult<any>>;
  vaultDeleteSecret(req: { sessionId: string } & Record<string, unknown>): Promise<ApiResult<any>>;
  vaultListBindings(req: { sessionId: string } & Record<string, unknown>): Promise<ApiResult<any>>;
  vaultBind(req: { sessionId: string } & Record<string, unknown>): Promise<ApiResult<any>>;
  vaultUnbind(req: { sessionId: string } & Record<string, unknown>): Promise<ApiResult<any>>;
  vaultTestSecret(req: { sessionId: string } & Record<string, unknown>): Promise<ApiResult<any>>;
  vaultKekRotate(req: { sessionId: string } & Record<string, unknown>): Promise<ApiResult<any>>;
  vaultDegradedAcknowledge(req: { sessionId: string } & Record<string, unknown>): Promise<ApiResult<any>>;
  vaultAuditList(req: { sessionId: string } & Record<string, unknown>): Promise<ApiResult<any>>;
  getSettings(req: { sessionId: string }): Promise<ApiResult<AppSettings>>;
  setSettings(req: AppSettings & { sessionId: string }): Promise<ApiResult<AppSettings>>;
  // ----- ITSM Step 2: native incident management -----
  listIncidents(req: ListIncidentsRequest): Promise<ApiResult<ListIncidentsResponse>>;
  getIncident(req: { sessionId: string; id?: string; number?: string; includeDeleted?: boolean }): Promise<ApiResult<Incident>>;
  createIncident(req: CreateIncidentRequest): Promise<ApiResult<Incident>>;
  updateIncident(req: UpdateIncidentRequest): Promise<ApiResult<Incident>>;
  transitionIncident(req: TransitionIncidentRequest): Promise<ApiResult<Incident>>;
  assignIncident(req: { sessionId: string; id?: string; number?: string; version: number; assigneeId?: string | null; assignmentGroup?: string | null }): Promise<ApiResult<Incident>>;
  escalateIncident(req: { sessionId: string; id?: string; number?: string; version: number; reason: string; toPriority?: IncidentPriority; assigneeId?: string | null; assignmentGroup?: string | null }): Promise<ApiResult<Incident>>;
  resolveIncident(req: { sessionId: string; id?: string; number?: string; version: number; resolutionCode: IncidentResolutionCode; resolutionNotes?: string; duplicateOfId?: string; changeId?: string; changeNumber?: string; reason?: string }): Promise<ApiResult<Incident>>;
  closeIncident(req: { sessionId: string; id?: string; number?: string; version: number; reason: string }): Promise<ApiResult<Incident>>;
  reopenIncident(req: { sessionId: string; id?: string; number?: string; version: number; reason: string }): Promise<ApiResult<Incident>>;
  cancelIncident(req: { sessionId: string; id?: string; number?: string; version: number; reason: string }): Promise<ApiResult<Incident>>;
  declareMajorIncident(req: { sessionId: string; id?: string; number?: string; version: number; managerId: string; reason: string }): Promise<ApiResult<Incident>>;
  clearMajorIncident(req: { sessionId: string; id?: string; number?: string; version: number; reason: string }): Promise<ApiResult<Incident>>;
  addIncidentComment(req: { sessionId: string; id?: string; number?: string; body: string; visibility?: "internal" | "requester-visible" }): Promise<ApiResult<IncidentActivity>>;
  addIncidentWorkNote(req: { sessionId: string; id?: string; number?: string; body: string }): Promise<ApiResult<IncidentActivity>>;
  addIncidentWatcher(req: { sessionId: string; id?: string; number?: string; userId: string }): Promise<ApiResult<Incident>>;
  removeIncidentWatcher(req: { sessionId: string; id?: string; number?: string; userId: string }): Promise<ApiResult<Incident>>;
  addIncidentAttachment(req: { sessionId: string; id?: string; number?: string; fileName: string; sizeBytes?: number; contentHash?: string; externalRef: string }): Promise<ApiResult<IncidentAttachment>>;
  listIncidentActivities(req: { sessionId: string; id?: string; number?: string; limit?: number; offset?: number }): Promise<ApiResult<IncidentActivity[]>>;
  listIncidentAttachments(req: { sessionId: string; id?: string; number?: string }): Promise<ApiResult<IncidentAttachment[]>>;
  addIncidentLink(req: { sessionId: string; id?: string; number?: string; toIncidentId?: string; toIncidentNumber?: string; linkType: "duplicate-of" | "related-to" }): Promise<ApiResult<IncidentLink>>;
  removeIncidentLink(req: { sessionId: string; id?: string; number?: string; linkId: string }): Promise<ApiResult<Incident>>;
  setIncidentCustomFieldValue(req: { sessionId: string; id?: string; number?: string; key: string; value: unknown }): Promise<ApiResult<Incident>>;
  deleteIncident(req: { sessionId: string; id?: string; number?: string; reason: string }): Promise<ApiResult<{ id: string; number: string; deleted: boolean }>>;
  listCustomFieldDefinitions(req: { sessionId: string; recordType?: CustomFieldRecordType; includeDeprecated?: boolean }): Promise<ApiResult<CustomFieldDefinition[]>>;
  createCustomFieldDefinition(req: CreateCustomFieldRequest): Promise<ApiResult<CustomFieldDefinition>>;
  updateCustomFieldDefinition(req: UpdateCustomFieldRequest): Promise<ApiResult<CustomFieldDefinition>>;
  deprecateCustomFieldDefinition(req: { sessionId: string; id: string }): Promise<ApiResult<CustomFieldDefinition>>;
  migrateCustomFieldValues(req: { sessionId: string; id: string }): Promise<ApiResult<CustomFieldMigrationReport>>;
  getOutboxStatus(req: { sessionId: string }): Promise<ApiResult<OutboxStatus>>;
  listOutboxEvents(req: { sessionId: string; status?: "pending" | "dispatched" | "failed" | "dead_letter"; eventType?: string; entityId?: string; aggregateId?: string; limit?: number; offset?: number }): Promise<ApiResult<OutboxEvent[]>>;
  dispatchOutbox(req: { sessionId: string; limit?: number; consumer?: string }): Promise<ApiResult<OutboxDispatchResult>>;
  retryOutboxEvent(req: { sessionId: string; eventId: string; reason: string }): Promise<ApiResult<OutboxRetryResult>>;
  discardOutboxEvent(req: { sessionId: string; eventId: string; reason: string }): Promise<ApiResult<OutboxDiscardResult>>;
  replayOutbox(req: { sessionId: string; reason: string; aggregateId?: string; eventType?: string; from?: string; to?: string; limit?: number }): Promise<ApiResult<OutboxReplayResult>>;
  // ----- ITSM Step 5: shared events (engine: rust/src/events.rs) -----
  listEvents(req: { sessionId: string; module?: string; eventType?: string; aggregateId?: string; actorId?: string; from?: string; to?: string; limit?: number; offset?: number }): Promise<ApiResult<EventsListResponse>>;
  getEvent(req: { sessionId: string; eventId: string }): Promise<ApiResult<OutboxEvent>>;
  listEventSchemas(req: { sessionId: string; eventType?: string; prefix?: string }): Promise<ApiResult<EventSchema[]>>;
  getEventSchema(req: { sessionId: string; eventType: string; version?: number }): Promise<ApiResult<EventSchema>>;
  listDlqEntries(req: { sessionId: string; consumer?: string; eventType?: string; limit?: number }): Promise<ApiResult<DlqEntry[]>>;
  listEcaRules(req: { sessionId: string; triggerEventType?: string; enabled?: boolean }): Promise<ApiResult<EcaRule[]>>;
  getEcaRule(req: { sessionId: string; ruleId: string }): Promise<ApiResult<EcaRule>>;
  createEcaRule(req: { sessionId: string; id?: string; name: string; triggerEventType: string; condition: Record<string, unknown>; actions: Array<Record<string, unknown>> }): Promise<ApiResult<EcaRule>>;
  updateEcaRule(req: { sessionId: string; ruleId: string; triggerEventType?: string; condition?: Record<string, unknown>; actions?: Array<Record<string, unknown>> }): Promise<ApiResult<EcaRule>>;
  enableEcaRule(req: { sessionId: string; ruleId: string }): Promise<ApiResult<EcaRule>>;
  disableEcaRule(req: { sessionId: string; ruleId: string }): Promise<ApiResult<EcaRule>>;
  testEcaRule(req: { sessionId: string; eventId: string; ruleId?: string; rule?: { triggerEventType: string; condition?: Record<string, unknown>; actions?: Array<Record<string, unknown>> } }): Promise<ApiResult<EcaRuleTestResult>>;
  getKafkaStatus(req: { sessionId: string }): Promise<ApiResult<KafkaStatus>>;
  configureKafka(req: { sessionId: string; broker: string; tls?: boolean; saslMechanism?: "none" | "plain" | "scram-sha-256" | "scram-sha-512"; saslUsername?: string; passwordSecretRef?: string }): Promise<ApiResult<KafkaStatus>>;
  // ----- ITSM Step 6: global search (SQLite FTS5). Engine methods
  // are `search.query` / `search.status` / `search.reindex` /
  // `search.reconcile` / `search.mappings.list` /
  // `search.mappings.update` (see the Step 6 block above
  // KafkaStatus). Reindex/reconcile/mappings.update require
  // `search:admin`; search.query is permission-aware per record
  // class (no `search:read` permission exists — matrix §3.10). -----
  searchQuery(req: SearchQueryRequest): Promise<ApiResult<SearchQueryResponse>>;
  getSearchStatus(req: { sessionId: string }): Promise<ApiResult<SearchStatus>>;
  reindexSearch(req: { sessionId: string; recordType?: SearchRecordType }): Promise<ApiResult<SearchReindexResult>>;
  reconcileSearch(req: { sessionId: string }): Promise<ApiResult<SearchReconcileResult>>;
  listSearchMappings(req: { sessionId: string }): Promise<ApiResult<SearchMapping[]>>;
  updateSearchMapping(req: { sessionId: string; recordType: SearchRecordType; textFields?: string[]; filterFields?: string[]; neverIndexed?: string[] }): Promise<ApiResult<SearchMapping>>;
  // ----- ITSM Step 11: Elasticsearch provider (Model B first).
  // All six require `search:admin` (no new permission — Step 11
  // decision). The API key is a secret reference only; its value is
  // never returned by any of these. -----
  configureElasticsearch(req: { sessionId: string; model?: "a" | "b"; baseUrl: string; apiKeySecretId: string; enabled?: boolean }): Promise<ApiResult<EsConfig>>;
  getElasticsearchConfig(req: { sessionId: string }): Promise<ApiResult<EsConfig>>;
  disableElasticsearch(req: { sessionId: string }): Promise<ApiResult<EsConfig>>;
  probeElasticsearch(req: { sessionId: string }): Promise<ApiResult<SearchElasticsearchState>>;
  rebuildElasticsearch(req: { sessionId: string; recordType?: SearchRecordType }): Promise<ApiResult<EsRebuildResult>>;
  reconcileElasticsearch(req: { sessionId: string }): Promise<ApiResult<EsReconcileResult>>;
  // ----- ITSM Step 7: adapter framework (migration v9,
  // rust/src/itsm_step7.rs; verified by 9 stdio integration tests in
  // rust/tests/itsm_step7_tests.rs). `integration:admin` (Admin only)
  // administers instances/credentials/trusted auto-import and reads
  // Layer-3 snapshots; `itsm.sync:manage` (Admin + Operator)
  // configures mappings, runs sync, and resolves review items. The
  // poller is inbound-only; no outbound send path and no webhook
  // listener ship in Step 7. https is refused in this build (no TLS
  // client crate yet — OPEN-7-1); verifiable connections run against
  // loopback stubs only. -----
  listAdapters(req: { sessionId: string }): Promise<ApiResult<{ adapters: IntegrationAdapter[] }>>;
  getAdapterProfile(req: { sessionId: string; adapterKey: string }): Promise<ApiResult<IntegrationAdapterProfile>>;
  getAdapterDefaultMapping(req: { sessionId: string; adapterKey: string; aggregate?: string }): Promise<ApiResult<IntegrationDefaultMapping>>;
  createIntegrationInstance(req: CreateIntegrationInstanceRequest): Promise<ApiResult<IntegrationInstance>>;
  listIntegrationInstances(req: { sessionId: string; includeDeleted?: boolean }): Promise<ApiResult<{ instances: IntegrationInstance[] }>>;
  getIntegrationInstance(req: { sessionId: string; instanceId: string }): Promise<ApiResult<IntegrationInstance>>;
  updateIntegrationInstance(req: UpdateIntegrationInstanceRequest): Promise<ApiResult<IntegrationInstance>>;
  deleteIntegrationInstance(req: { sessionId: string; instanceId: string }): Promise<ApiResult<{ deleted: boolean; instanceId: string }>>;
  testIntegrationConnection(req: { sessionId: string; instanceId: string; testPath?: string }): Promise<ApiResult<IntegrationConnectionTest>>;
  listCapabilities(req: { sessionId: string; instanceId: string }): Promise<ApiResult<{ instanceId: string; capabilities: IntegrationCapability[] }>>;
  discoverCapabilities(req: { sessionId: string; instanceId: string }): Promise<ApiResult<{ instanceId: string; capabilities: IntegrationCapability[] }>>;
  createMapping(req: { sessionId: string; instanceId: string; definition: IntegrationMappingDefinition }): Promise<ApiResult<IntegrationMapping>>;
  listMappings(req: { sessionId: string; instanceId: string; aggregate?: string }): Promise<ApiResult<{ mappings: IntegrationMapping[] }>>;
  getMapping(req: { sessionId: string; mappingId: string }): Promise<ApiResult<IntegrationMapping>>;
  activateMapping(req: { sessionId: string; mappingId: string; reason: string }): Promise<ApiResult<IntegrationMapping>>;
  validateMapping(req: { sessionId: string; instanceId: string; definition: IntegrationMappingDefinition }): Promise<ApiResult<{ valid: boolean; errors: string[] }>>;
  runSync(req: { sessionId: string; instanceId: string; aggregate?: string }): Promise<ApiResult<IntegrationSyncRunResult>>;
  listSyncRuns(req: { sessionId: string; instanceId: string; limit?: number; offset?: number }): Promise<ApiResult<{ runs: IntegrationSyncRun[] }>>;
  getSyncRun(req: { sessionId: string; runId: string }): Promise<ApiResult<IntegrationSyncRun>>;
  listReviews(req: { sessionId: string; instanceId?: string; status?: string; limit?: number; offset?: number }): Promise<ApiResult<{ reviews: IntegrationReviewItem[] }>>;
  resolveReview(req: { sessionId: string; reviewId: string; resolution: string; reason: string; value?: unknown }): Promise<ApiResult<IntegrationReviewItem>>;
  listCorrelations(req: { sessionId: string; instanceId?: string; recordType?: string; limit?: number; offset?: number }): Promise<ApiResult<{ correlations: IntegrationCorrelation[] }>>;
  linkCorrelation(req: { sessionId: string; instanceId: string; recordType: string; moleculeId: string; externalId: string; externalUrl?: string }): Promise<ApiResult<IntegrationCorrelation>>;
  getSnapshot(req: { sessionId: string; snapshotId: string }): Promise<ApiResult<IntegrationSnapshot>>;
  importOpenApi(req: { sessionId: string; instanceId: string; document: string; selectedEndpoints?: IntegrationSelectedEndpoint[]; allowWrite?: boolean; allowDelete?: boolean; pagination?: Record<string, unknown>; rateLimit?: Record<string, unknown> }): Promise<ApiResult<IntegrationGenericDefinition>>;
  listGenericDefinitions(req: { sessionId: string; instanceId: string }): Promise<ApiResult<{ definitions: IntegrationGenericDefinition[] }>>;
  getGenericDefinition(req: { sessionId: string; definitionId: string }): Promise<ApiResult<IntegrationGenericDefinition>>;
  testGenericConnection(req: { sessionId: string; definitionId: string; operationId: string; activate?: boolean }): Promise<ApiResult<IntegrationConnectionTest>>;
  dryRunGeneric(req: { sessionId: string; definitionId: string; operationId: string; sampleResponse?: Record<string, unknown> }): Promise<ApiResult<IntegrationDryRun>>;
  listIntegrationHealth(req: { sessionId: string }): Promise<ApiResult<{ health: IntegrationHealth[] }>>;
  // ----- ITSM Step 9: decision-intelligence foundation (migration
  // v11, rust/src/itsm_step9.rs; verified by 9 stdio integration
  // tests in rust/tests/itsm_step9_tests.rs). Providers: `rules`
  // (implemented, in-process deterministic rules — no model, no
  // network); `laya-onnx` and `onnx-local` are honest
  // `not-configured` stubs (Step 10 prototype concern; no `ort`
  // crate in Step 9 — OPEN-9-1). D-08: cloud inference is
  // local-only; the allow-list starts empty and no cloud path is
  // built. S-14: change-risk is gated and never produces a score.
  // Decision reads/feedback reuse the source record's permission;
  // model/dataset/evaluation administration needs `intel:admin`
  // (Admin only). Feedback never auto-applies — it is recorded
  // for later evaluation only. -----
  getIntelStatus(req: { sessionId: string }): Promise<ApiResult<IntelStatus>>;
  listIntelProviders(req: { sessionId: string }): Promise<ApiResult<{ providers: IntelProvider[] }>>;
  getIntelProviderHealth(req: { sessionId: string; providerId: string }): Promise<ApiResult<{ providerId: string; health: string; reason: string; status: string; version: string }>>;
  extractIntelFeatures(req: { sessionId: string; recordType: string; recordId: string }): Promise<ApiResult<IntelFeatures>>;
  requestIntelDecision(req: IntelDecisionRequest): Promise<ApiResult<IntelDecision>>;
  listIntelDecisions(req: { sessionId: string; useCase?: string; state?: string; sourceRecordId?: string; limit?: number; offset?: number }): Promise<ApiResult<{ decisions: IntelDecision[]; total: number }>>;
  getIntelDecision(req: { sessionId: string; decisionId: string }): Promise<ApiResult<IntelDecision>>;
  recordIntelFeedback(req: IntelFeedbackRequest): Promise<ApiResult<IntelDecision>>;
  listIntelFeedback(req: { sessionId: string; decisionId?: string; reviewer?: string; limit?: number }): Promise<ApiResult<{ feedback: IntelFeedback[]; total: number }>>;
  listIntelModels(req: { sessionId: string; useCase?: string; status?: string }): Promise<ApiResult<{ models: IntelModel[]; total: number }>>;
  getIntelModel(req: { sessionId: string; modelId: string; version: string }): Promise<ApiResult<IntelModel>>;
  registerIntelModel(req: IntelModelRegisterRequest): Promise<ApiResult<IntelModel>>;
  approveIntelModel(req: { sessionId: string; modelId: string; version: string; evaluationId: string; conditions?: string }): Promise<ApiResult<IntelModel>>;
  activateIntelModel(req: { sessionId: string; modelId: string; version: string }): Promise<ApiResult<IntelModel>>;
  deprecateIntelModel(req: { sessionId: string; modelId: string; version: string; reason: string }): Promise<ApiResult<IntelModel>>;
  quarantineIntelModel(req: { sessionId: string; modelId: string; version: string; reason: string }): Promise<ApiResult<IntelModel>>;
  rollbackIntelModel(req: { sessionId: string; modelId: string; version: string; reason: string }): Promise<ApiResult<IntelModel>>;
  createIntelDataset(req: IntelDatasetCreateRequest): Promise<ApiResult<IntelDataset>>;
  listIntelDatasets(req: { sessionId: string; useCase?: string; split?: string }): Promise<ApiResult<{ datasets: IntelDataset[]; total: number }>>;
  getIntelDataset(req: { sessionId: string; datasetId: string }): Promise<ApiResult<IntelDataset>>;
  addIntelDatasetRow(req: { sessionId: string; datasetId: string; recordType: string; recordId: string; label: Record<string, unknown>; source?: string }): Promise<ApiResult<{ datasetId: string; rowCount: number; rowId: string }>>;
  quarantineIntelDataset(req: { sessionId: string; datasetId: string; reason: string }): Promise<ApiResult<IntelDataset>>;
  unquarantineIntelDataset(req: { sessionId: string; datasetId: string; reason: string }): Promise<ApiResult<IntelDataset>>;
  runIntelEvaluation(req: { sessionId: string; useCase: string; modelId: string; version: string; datasetId: string; thresholds?: Record<string, number>; notes?: string }): Promise<ApiResult<IntelEvaluation>>;
  listIntelEvaluations(req: { sessionId: string; useCase?: string; modelId?: string; limit?: number; offset?: number }): Promise<ApiResult<{ evaluations: IntelEvaluation[]; total: number }>>;
  getIntelEvaluation(req: { sessionId: string; evaluationId: string }): Promise<ApiResult<IntelEvaluation>>;
  // ----- ITSM Step 10: Laya prototype, evaluation-only (migration
  // v12, rust/src/itsm_step10.rs). -----
  getIntelPrototypeStatus(req: { sessionId: string }): Promise<ApiResult<IntelPrototypeStatus>>;
  registerIntelPrototypeCheckpoint(req: IntelPrototypeCheckpointRegisterRequest): Promise<ApiResult<IntelPrototypeCheckpoint>>;
  listIntelPrototypeCheckpoints(req: { sessionId: string }): Promise<ApiResult<{ checkpoints: IntelPrototypeCheckpoint[]; total: number }>>;
  getIntelPrototypeCheckpoint(req: { sessionId: string; checkpointId: string }): Promise<ApiResult<IntelPrototypeCheckpoint>>;
  runIntelPrototype(req: { sessionId: string; useCase: string; providerId: string; datasetId: string; checkpointId?: string; thresholds?: Record<string, number>; notes?: string }): Promise<ApiResult<IntelPrototypeRun>>;
  listIntelPrototypeRuns(req: { sessionId: string; useCase?: string; providerId?: string; status?: string }): Promise<ApiResult<{ runs: IntelPrototypeRun[]; total: number }>>;
  getIntelPrototypeRun(req: { sessionId: string; runId: string }): Promise<ApiResult<IntelPrototypeRun>>;
  getIntelUseCaseThresholds(req: { sessionId: string; useCase: string }): Promise<ApiResult<IntelUseCaseThresholds>>;
  setIntelUseCaseThresholds(req: { sessionId: string; useCase: string; thresholds: Record<string, number> }): Promise<ApiResult<IntelUseCaseThresholds>>;
  getIntelFeedbackSummary(req: { sessionId: string }): Promise<ApiResult<IntelFeedbackSummary>>;
  runIntelComparison(req: { sessionId: string; useCase: string; datasetId: string; providers?: string[]; thresholds?: Record<string, number>; notes?: string }): Promise<ApiResult<IntelComparison>>;
  listIntelComparisons(req: { sessionId: string; useCase?: string }): Promise<ApiResult<{ comparisons: IntelComparison[]; total: number }>>;
  getIntelComparison(req: { sessionId: string; comparisonId: string }): Promise<ApiResult<IntelComparison>>;
  fitIntelCalibration(req: { sessionId: string; useCase: string; datasetId: string; providerId?: string; notes?: string }): Promise<ApiResult<IntelCalibration>>;
  listIntelCalibrations(req: { sessionId: string; useCase?: string; providerId?: string }): Promise<ApiResult<{ calibrations: IntelCalibration[]; total: number }>>;
  getIntelCalibration(req: { sessionId: string; calibrationId: string }): Promise<ApiResult<IntelCalibration>>;
  runIntelChangeRiskGate(req: { sessionId: string; useCase?: string }): Promise<ApiResult<IntelGateVerdict>>;
  listIntelChangeRiskGateVerdicts(req: { sessionId: string }): Promise<ApiResult<{ verdicts: IntelGateVerdict[]; total: number }>>;
  getIntelChangeRiskGateVerdict(req: { sessionId: string; verdictId: string }): Promise<ApiResult<IntelGateVerdict>>;
  // ----- ITSM Step 14: workflow engine foundation (migration v16,
  // rust/src/workflow.rs; verified by scripts/step14-verify.mjs).
  // `workflow:read` (Admin/Operator/Read-Only) reads definitions
  // and instances; `workflow:manage` (Admin only) creates/updates/
  // enables/disables definitions and starts, cancels, advances,
  // processes timers and checks steps; `workflow:signal`
  // (Admin/Operator) delivers signals. Approver holds none of the
  // three, so every call refuses PERMISSION_DENIED for that role.
  // `workflow.start` is idempotent by (definitionId,
  // triggerEventId) and returns the existing instance with
  // `duplicate: true` on a re-start. `workflow.checkStep` outcome
  // is `completed` | `failed` | `retry` — the only way past
  // `state-check`; `workflow.advance` refuses while a step is in
  // `state-check`. -----
  createWorkflowDefinition(req: { sessionId: string; id?: string; name: string; trigger: { eventType: string; condition?: Record<string, unknown> | null }; steps: Array<{ key: string; type: string; params?: Record<string, unknown>; maxAttempts?: number; actionVersion?: string }> | { format: "molecule-flow/1"; schemaVersion?: number; catalogueVersion?: number; description?: string; inputs?: Record<string, unknown>; variables?: Record<string, unknown>; steps: Array<{ key: string; type: string; params?: Record<string, unknown>; maxAttempts?: number; actionVersion?: string }>; compensation?: Array<{ key: string; type: string; params?: Record<string, unknown>; maxAttempts?: number; actionVersion?: string }>; outputs?: Record<string, unknown> }; compensation?: Array<{ key: string; type: string; params?: Record<string, unknown>; maxAttempts?: number; actionVersion?: string }>; enabled?: boolean; format?: "molecule-flow/1"; schemaVersion?: number; catalogueVersion?: number; description?: string; inputs?: Record<string, unknown>; variables?: Record<string, unknown>; outputs?: Record<string, unknown> }): Promise<ApiResult<WorkflowDefinition>>;
  updateWorkflowDefinition(req: { sessionId: string; id: string; expectedVersion: number; name?: string; trigger?: { eventType: string; condition?: Record<string, unknown> | null }; steps?: Array<{ key: string; type: string; params?: Record<string, unknown>; maxAttempts?: number; actionVersion?: string }> | { format: "molecule-flow/1"; schemaVersion?: number; catalogueVersion?: number; description?: string; inputs?: Record<string, unknown>; variables?: Record<string, unknown>; steps: Array<{ key: string; type: string; params?: Record<string, unknown>; maxAttempts?: number; actionVersion?: string }>; compensation?: Array<{ key: string; type: string; params?: Record<string, unknown>; maxAttempts?: number; actionVersion?: string }>; outputs?: Record<string, unknown> }; compensation?: Array<{ key: string; type: string; params?: Record<string, unknown>; maxAttempts?: number; actionVersion?: string }>; enabled?: boolean; keyRenames?: Record<string, string>; format?: "molecule-flow/1"; schemaVersion?: number; catalogueVersion?: number; description?: string; inputs?: Record<string, unknown>; variables?: Record<string, unknown>; outputs?: Record<string, unknown> }): Promise<ApiResult<WorkflowDefinition>>;
  listInventory(req: { sessionId: string; limit?: number; cursor?: string }): Promise<ApiResult<{ items: InventoryItem[]; nextCursor: string | null }>>;
  createInventory(req: { sessionId: string; kind: string; name: string; site?: string; declared?: Record<string, unknown> }): Promise<ApiResult<InventoryItem>>;
  updateInventory(req: { sessionId: string; id: string; kind?: string; name?: string; site?: string; declared?: Record<string, unknown> }): Promise<ApiResult<InventoryItem>>;
  observeInventory(req: { sessionId: string; id: string; observed: Record<string, unknown> }): Promise<ApiResult<InventoryItem>>;
  deleteInventory(req: { sessionId: string; id: string }): Promise<ApiResult<{ deleted: boolean }>>;
  listQapps(req: { sessionId: string }): Promise<ApiResult<{ items: QappDefinition[]; total: number }>>;
  listAssurance(req: any): Promise<ApiResult<any>>;
  getAssurance(req: any): Promise<ApiResult<any>>;
  createAssurance(req: any): Promise<ApiResult<any>>;
  updateAssurance(req: any): Promise<ApiResult<any>>;
  publishAssurance(req: any): Promise<ApiResult<any>>;
  runAssurance(req: any): Promise<ApiResult<any>>;
  listAssuranceRuns(req: any): Promise<ApiResult<any>>;
  createAssuranceSchedule(req: any): Promise<ApiResult<any>>;
  listAssuranceSchedules(req: any): Promise<ApiResult<any>>;
  sweepAssuranceSchedules(req: any): Promise<ApiResult<any>>;
  exportAssurance(req: any): Promise<ApiResult<any>>;
  importAssurance(req: any): Promise<ApiResult<any>>;
  // #78 Git module (S1, transport off): payloads documented in docs/schema/09-git.md
  listGitRepos(req: any): Promise<ApiResult<any>>;
  getGitRepo(req: any): Promise<ApiResult<any>>;
  createGitRepo(req: any): Promise<ApiResult<any>>;
  updateGitRepo(req: any): Promise<ApiResult<any>>;
  archiveGitRepo(req: any): Promise<ApiResult<any>>;
  unarchiveGitRepo(req: any): Promise<ApiResult<any>>;
  deleteGitRepo(req: any): Promise<ApiResult<any>>;
  listGitTree(req: any): Promise<ApiResult<any>>;
  getGitFile(req: any): Promise<ApiResult<any>>;
  listGitCommits(req: any): Promise<ApiResult<any>>;
  getGitCommit(req: any): Promise<ApiResult<any>>;
  getGitDiff(req: any): Promise<ApiResult<any>>;
  listGitRefs(req: any): Promise<ApiResult<any>>;
  listGitProtection(req: any): Promise<ApiResult<any>>;
  setGitProtection(req: any): Promise<ApiResult<any>>;
  listGitPushOperations(req: any): Promise<ApiResult<any>>;
  getGitCloneInfo(req: any): Promise<ApiResult<any>>;
  // #78 S3 consumers: export / import-draft / pins (09-git.md)
  exportGitConsumer(req: any): Promise<ApiResult<any>>;
  importGitConsumerDraft(req: any): Promise<ApiResult<any>>;
  listGitConsumerPins(req: any): Promise<ApiResult<any>>;
  // #78 S4 backup/restore/gc/quarantine (09-git.md)
  createGitBackup(req: any): Promise<ApiResult<any>>;
  listGitBackups(req: any): Promise<ApiResult<any>>;
  restoreGitBackup(req: any): Promise<ApiResult<any>>;
  runGitGc(req: any): Promise<ApiResult<any>>;
  listGitQuarantine(req: any): Promise<ApiResult<any>>;
  purgeGitQuarantine(req: any): Promise<ApiResult<any>>;
  // #34 API tokens T1: docs/schema/10-public-api.md (verify is internal-only, not exposed)
  createApiToken(req: any): Promise<ApiResult<any>>;
  listApiTokens(req: any): Promise<ApiResult<any>>;
  revokeApiToken(req: any): Promise<ApiResult<any>>;
  revokeAllApiTokens(req: any): Promise<ApiResult<any>>;
  releaseApiTokenQuarantine(req: any): Promise<ApiResult<any>>;
  getApiTokenPolicy(req: any): Promise<ApiResult<any>>;
  setApiTokenPolicy(req: any): Promise<ApiResult<any>>;
  // #34 T2 transport posture: { posture: { git: {enabled,
  // ackExpiresAt, ackCidr, ackBy}, api: {...} }, isApiAdmin,
  // httpFlagSet }. Set: { surface: "git", enabled?,
  // ackPlaintextDays? (<=30), ackCidr?, revokeAck? } — api:admin.
  getApiPosture(req: any): Promise<ApiResult<any>>;
  setApiPosture(req: any): Promise<ApiResult<any>>;
  // #83 T1 SoT core: docs/schema/11-sot.md
  sotSiteList(req: any): Promise<ApiResult<any>>;
  sotSiteGet(req: any): Promise<ApiResult<any>>;
  sotSiteCreate(req: any): Promise<ApiResult<any>>;
  sotSiteUpdate(req: any): Promise<ApiResult<any>>;
  sotSiteDelete(req: any): Promise<ApiResult<any>>;
  sotDeviceList(req: any): Promise<ApiResult<any>>;
  sotDeviceGet(req: any): Promise<ApiResult<any>>;
  sotDeviceCreate(req: any): Promise<ApiResult<any>>;
  sotDeviceUpdate(req: any): Promise<ApiResult<any>>;
  sotDeviceDelete(req: any): Promise<ApiResult<any>>;
  sotInterfaceList(req: any): Promise<ApiResult<any>>;
  sotInterfaceGet(req: any): Promise<ApiResult<any>>;
  sotInterfaceCreate(req: any): Promise<ApiResult<any>>;
  sotInterfaceUpdate(req: any): Promise<ApiResult<any>>;
  sotInterfaceDelete(req: any): Promise<ApiResult<any>>;
  sotPrefixList(req: any): Promise<ApiResult<any>>;
  sotPrefixGet(req: any): Promise<ApiResult<any>>;
  sotPrefixCreate(req: any): Promise<ApiResult<any>>;
  sotPrefixUpdate(req: any): Promise<ApiResult<any>>;
  sotPrefixDelete(req: any): Promise<ApiResult<any>>;
  sotIpList(req: any): Promise<ApiResult<any>>;
  sotIpGet(req: any): Promise<ApiResult<any>>;
  sotIpCreate(req: any): Promise<ApiResult<any>>;
  sotIpUpdate(req: any): Promise<ApiResult<any>>;
  sotIpDelete(req: any): Promise<ApiResult<any>>;
  sotVlanList(req: any): Promise<ApiResult<any>>;
  sotVlanGet(req: any): Promise<ApiResult<any>>;
  sotVlanCreate(req: any): Promise<ApiResult<any>>;
  sotVlanUpdate(req: any): Promise<ApiResult<any>>;
  sotVlanDelete(req: any): Promise<ApiResult<any>>;
  sotVrfList(req: any): Promise<ApiResult<any>>;
  sotVrfGet(req: any): Promise<ApiResult<any>>;
  sotVrfCreate(req: any): Promise<ApiResult<any>>;
  sotVrfUpdate(req: any): Promise<ApiResult<any>>;
  sotVrfDelete(req: any): Promise<ApiResult<any>>;
  sotCustomFieldList(req: any): Promise<ApiResult<any>>;
  sotCustomFieldCreate(req: any): Promise<ApiResult<any>>;
  sotCustomFieldDelete(req: any): Promise<ApiResult<any>>;
  sotCustomFieldSetValue(req: any): Promise<ApiResult<any>>;
  sotTagList(req: any): Promise<ApiResult<any>>;
  sotTagCreate(req: any): Promise<ApiResult<any>>;
  sotTagAssign(req: any): Promise<ApiResult<any>>;
  sotTagUnassign(req: any): Promise<ApiResult<any>>;
  sotProvenanceList(req: any): Promise<ApiResult<any>>;
  sotObservedList(req: any): Promise<ApiResult<any>>;
  sotSnapshotList(req: any): Promise<ApiResult<any>>;
  sotSnapshotCreate(req: any): Promise<ApiResult<any>>;
  sotExport(req: any): Promise<ApiResult<any>>;
  spineChangesetCreate(req: any): Promise<ApiResult<any>>;
  spineChangesetList(req: any): Promise<ApiResult<any>>;
  spineChangesetGet(req: any): Promise<ApiResult<any>>;
  spineChangesetPlan(req: any): Promise<ApiResult<any>>;
  spineChangesetSubmit(req: any): Promise<ApiResult<any>>;
  spineChangesetApprove(req: any): Promise<ApiResult<any>>;
  spineChangesetReject(req: any): Promise<ApiResult<any>>;
  spineChangesetCancel(req: any): Promise<ApiResult<any>>;
  spineTargetList(req: any): Promise<ApiResult<any>>;
  spineRunStart(req: any): Promise<ApiResult<any>>;
  spineRunList(req: any): Promise<ApiResult<any>>;
  spineRunGet(req: any): Promise<ApiResult<any>>;
  spineRunReconcile(req: any): Promise<ApiResult<any>>;
  spineLeaseList(req: any): Promise<ApiResult<any>>;
  spineLeaseRelease(req: any): Promise<ApiResult<any>>;
  spineJournalList(req: any): Promise<ApiResult<any>>;
  spineReconcile(req: any): Promise<ApiResult<any>>;
  spineDriverList(req: any): Promise<ApiResult<any>>;
  gitopsPipelineCreate(req: any): Promise<ApiResult<any>>;
  gitopsPipelineList(req: any): Promise<ApiResult<any>>;
  gitopsPipelineGet(req: any): Promise<ApiResult<any>>;
  gitopsReconcile(req: any): Promise<ApiResult<any>>;
  gitopsExecute(req: any): Promise<ApiResult<any>>;
  gitopsFinalize(req: any): Promise<ApiResult<any>>;
  gitopsStatus(req: any): Promise<ApiResult<any>>;
  gitopsPolicyGet(req: any): Promise<ApiResult<any>>;
  gitopsPolicySet(req: any): Promise<ApiResult<any>>;
  gitopsIntentValidate(req: any): Promise<ApiResult<any>>;
  gitopsIntentCommit(req: any): Promise<ApiResult<any>>;
  gitopsPrList(req: any): Promise<ApiResult<any>>;
  gitopsPrGet(req: any): Promise<ApiResult<any>>;
  gitopsPrComment(req: any): Promise<ApiResult<any>>;
  gitopsPrClose(req: any): Promise<ApiResult<any>>;
  adapterTypeList(req: any): Promise<ApiResult<any>>;
  adapterList(req: any): Promise<ApiResult<any>>;
  adapterGet(req: any): Promise<ApiResult<any>>;
  adapterCreate(req: any): Promise<ApiResult<any>>;
  adapterUpdate(req: any): Promise<ApiResult<any>>;
  adapterDelete(req: any): Promise<ApiResult<any>>;
  adapterHealthCheck(req: any): Promise<ApiResult<any>>;
  adapterSync(req: any): Promise<ApiResult<any>>;
  adapterBindingList(req: any): Promise<ApiResult<any>>;
  adapterConflictList(req: any): Promise<ApiResult<any>>;
  adapterCustomFieldRegistryList(req: any): Promise<ApiResult<any>>;
  adapterConflictResolve(req: any): Promise<ApiResult<any>>;
  adapterSyncRunList(req: any): Promise<ApiResult<any>>;
  adapterItsmTicketList(req: any): Promise<ApiResult<any>>;
  adapterItsmTicketGet(req: any): Promise<ApiResult<any>>;
  adapterItsmApprovalList(req: any): Promise<ApiResult<any>>;
  adapterItsmActivityList(req: any): Promise<ApiResult<any>>;
  adapterItsmStageRequest(req: any): Promise<ApiResult<any>>;
  adapterItsmStageDecide(req: any): Promise<ApiResult<any>>;
  adapterItsmComment(req: any): Promise<ApiResult<any>>;
  adapterItsmApprovalDecide(req: any): Promise<ApiResult<any>>;
  adapterItsmWiringCreate(req: any): Promise<ApiResult<any>>;
  adapterItsmWiringList(req: any): Promise<ApiResult<any>>;
  adapterItsmWiringDelete(req: any): Promise<ApiResult<any>>;
  adapterItsmTriggerList(req: any): Promise<ApiResult<any>>;
  adapterItsmTriggerDecide(req: any): Promise<ApiResult<any>>;
  adapterItsmTriggerTick(req: any): Promise<ApiResult<any>>;
  adapterCronList(req: any): Promise<ApiResult<any>>;
  adapterCronCreate(req: any): Promise<ApiResult<any>>;
  adapterCronUpdate(req: any): Promise<ApiResult<any>>;
  adapterCronDelete(req: any): Promise<ApiResult<any>>;
  adapterCronRunNow(req: any): Promise<ApiResult<any>>;
  adapterWebhookGet(req: any): Promise<ApiResult<any>>;
  adapterWebhookCreateOrRotate(req: any): Promise<ApiResult<any>>;
  adapterWebhookDisable(req: any): Promise<ApiResult<any>>;
  adapterWebhookTest(req: any): Promise<ApiResult<any>>;
  discoverySubnetScan(req: any): Promise<ApiResult<any>>;
  discoverySubnetList(req: any): Promise<ApiResult<any>>;
  discoverySubnetImport(req: any): Promise<ApiResult<any>>;
  discoveryCsvImport(req: any): Promise<ApiResult<any>>;
  vaultSecretsList(req: any): Promise<ApiResult<any>>;
  configVarSetList(req: any): Promise<ApiResult<any>>;
  configVarSetCreate(req: any): Promise<ApiResult<any>>;
  configVarSetUpdate(req: any): Promise<ApiResult<any>>;
  configVarSetDelete(req: any): Promise<ApiResult<any>>;
  configRenderCreate(req: any): Promise<ApiResult<any>>;
  configRenderList(req: any): Promise<ApiResult<any>>;
  configRenderGet(req: any): Promise<ApiResult<any>>;
  configDriftCreate(req: any): Promise<ApiResult<any>>;
  configDriftList(req: any): Promise<ApiResult<any>>;
  configDriftGet(req: any): Promise<ApiResult<any>>;
  configPropose(req: any): Promise<ApiResult<any>>;
  pushStatus(req: any): Promise<ApiResult<any>>;
  pushKillSwitchSet(req: any): Promise<ApiResult<any>>;
  pushLabDeviceUpsert(req: any): Promise<ApiResult<any>>;
  pushLabDeviceList(req: any): Promise<ApiResult<any>>;
  pushRecordList(req: any): Promise<ApiResult<any>>;
  automationStatus(req: any): Promise<ApiResult<any>>;
  automationPlanCreate(req: any): Promise<ApiResult<any>>;
  automationPlanList(req: any): Promise<ApiResult<any>>;
  automationPlanGet(req: any): Promise<ApiResult<any>>;
  automationRecordList(req: any): Promise<ApiResult<any>>;
  writebackStatus(req: any): Promise<ApiResult<any>>;
  writebackFieldRegister(req: any): Promise<ApiResult<any>>;
  writebackFieldList(req: any): Promise<ApiResult<any>>;
  writebackBindingConfirm(req: any): Promise<ApiResult<any>>;
  writebackBindingList(req: any): Promise<ApiResult<any>>;
  writebackBindingRevoke(req: any): Promise<ApiResult<any>>;
  writebackProbe(req: any): Promise<ApiResult<any>>;
  writebackLabObjectUpsert(req: any): Promise<ApiResult<any>>;
  writebackProposalCreate(req: any): Promise<ApiResult<any>>;
  writebackProposalList(req: any): Promise<ApiResult<any>>;
  writebackProposalGet(req: any): Promise<ApiResult<any>>;
  writebackOutboxList(req: any): Promise<ApiResult<any>>;
  writebackReconcile(req: any): Promise<ApiResult<any>>;
  writebackCompensate(req: any): Promise<ApiResult<any>>;
  discoveryStatus(req: any): Promise<ApiResult<any>>;
  discoveryScopeCreate(req: any): Promise<ApiResult<any>>;
  discoveryScopeList(req: any): Promise<ApiResult<any>>;
  discoveryScopeGet(req: any): Promise<ApiResult<any>>;
  discoveryScopeSign(req: any): Promise<ApiResult<any>>;
  discoveryLabTargetUpsert(req: any): Promise<ApiResult<any>>;
  discoveryRunCreate(req: any): Promise<ApiResult<any>>;
  discoveryRunList(req: any): Promise<ApiResult<any>>;
  discoveryRunGet(req: any): Promise<ApiResult<any>>;
  discoveryDraftList(req: any): Promise<ApiResult<any>>;
  discoveryDraftGet(req: any): Promise<ApiResult<any>>;
  discoveryDraftPromote(req: any): Promise<ApiResult<any>>;
  discoveryDraftReject(req: any): Promise<ApiResult<any>>;
  queenStatus(req: any): Promise<ApiResult<any>>;
  queenKillSwitchSet(req: any): Promise<ApiResult<any>>;
  queenSubscriptionCreate(req: any): Promise<ApiResult<any>>;
  queenSubscriptionList(req: any): Promise<ApiResult<any>>;
  queenSubscriptionSetEnabled(req: any): Promise<ApiResult<any>>;
  queenEventPublish(req: any): Promise<ApiResult<any>>;
  queenEventList(req: any): Promise<ApiResult<any>>;
  queenEventGet(req: any): Promise<ApiResult<any>>;
  queenDeliveryClaim(req: any): Promise<ApiResult<any>>;
  queenDeliveryAck(req: any): Promise<ApiResult<any>>;
  queenDeliveryNack(req: any): Promise<ApiResult<any>>;
  queenDeliveryList(req: any): Promise<ApiResult<any>>;
  queenDlqList(req: any): Promise<ApiResult<any>>;
  queenDlqRequeue(req: any): Promise<ApiResult<any>>;
  queenReplay(req: any): Promise<ApiResult<any>>;
  transportStatus(req: any): Promise<ApiResult<any>>;
  transportSettingsSet(req: any): Promise<ApiResult<any>>;
  transportChangesList(req: any): Promise<ApiResult<any>>;
  getQapp(req: { sessionId: string; id: string }): Promise<ApiResult<QappDefinitionDetail>>;
  createQapp(req: { sessionId: string } & QappVersionInput & { slug: string; name: string; description?: string }): Promise<ApiResult<QappDefinitionDetail>>;
  updateQapp(req: { sessionId: string; id: string } & Partial<QappVersionInput> & { name?: string; description?: string }): Promise<ApiResult<QappDefinitionDetail>>;
  publishQapp(req: { sessionId: string; id: string; version?: number }): Promise<ApiResult<QappDefinitionDetail>>;
  deprecateQapp(req: { sessionId: string; id: string }): Promise<ApiResult<QappDefinitionDetail>>;
  runQapp(req: { sessionId: string; id: string; version?: number; input?: Record<string, unknown> }): Promise<ApiResult<QappRun>>;
  listQappRuns(req: { sessionId: string; definitionId?: string }): Promise<ApiResult<{ items: QappRun[]; total: number }>>;
  describeQappSchema(req: { sessionId: string }): Promise<ApiResult<Record<string, unknown>>>;
  listWorkflowDefinitions(req: { sessionId: string; enabled?: boolean }): Promise<ApiResult<WorkflowDefinition[]>>;
  getWorkflowDefinition(req: { sessionId: string; id: string; version?: number }): Promise<ApiResult<WorkflowDefinition>>;
  enableWorkflowDefinition(req: { sessionId: string; id: string; expectedVersion: number }): Promise<ApiResult<WorkflowDefinition>>;
  disableWorkflowDefinition(req: { sessionId: string; id: string; expectedVersion: number }): Promise<ApiResult<WorkflowDefinition>>;
  startWorkflow(req: { sessionId: string; definitionId: string; triggerEventId?: string; idempotencyKey?: string; input?: Record<string, unknown>; delegation?: WorkflowDelegation }): Promise<ApiResult<WorkflowInstance>>;
  signalWorkflow(req: { sessionId: string; instanceId: string; name: string; payload?: Record<string, unknown> }): Promise<ApiResult<WorkflowInstance>>;
  cancelWorkflow(req: { sessionId: string; instanceId: string; reason: string }): Promise<ApiResult<WorkflowInstance>>;
  describeWorkflow(req: { sessionId: string; instanceId: string }): Promise<ApiResult<WorkflowInstanceDetail>>;
  getWorkflowInstance(req: { sessionId: string; instanceId: string }): Promise<ApiResult<WorkflowInstance>>;
  listWorkflowInstances(req: { sessionId: string; definitionId?: string; status?: string; limit?: number; offset?: number }): Promise<ApiResult<WorkflowInstance[]>>;
  advanceWorkflow(req: { sessionId: string; instanceId: string }): Promise<ApiResult<WorkflowInstance>>;
  processWorkflowTimers(req: { sessionId: string; limit?: number }): Promise<ApiResult<WorkflowProcessTimersResult>>;
  checkWorkflowStep(req: { sessionId: string; instanceId: string; stepKey: string; outcome: "completed" | "failed" | "retry"; note?: string }): Promise<ApiResult<WorkflowInstance>>;
  // ----- Automation Studio Phase 1 (issue #26): Rust-owned
  // workflow catalogue (migration v24). The renderer consumes it
  // via this method and must never duplicate these lists. -----
  getWorkflowCatalog(req: { sessionId: string }): Promise<ApiResult<WorkflowCatalog>>;
  // ----- ITSM Step 16: local Relay (migration v18; Relay Design
  // §6.2 PROPOSED methods + permissions). The engine is the sole
  // authority; the UI only calls these through getApi() and shows
  // the engine's refusal when a call is refused or unimplemented.
  // Param shapes are the Step 16 brief's contract — adapt to the
  // engine's actual shape if it differs; never invent fields. -----
  getRelayHealth(req: { sessionId: string }): Promise<ApiResult<RelayHealth>>;
  startRelayWorker(req: { sessionId: string }): Promise<ApiResult<RelayHealth>>;
  submitRelayJob(req: { sessionId: string; capability: string; targetCiId: string; endpointId?: string; groupId?: string; changeId?: string; idempotencyKey?: string; planRef?: string; platformHint?: string; apply?: { mode: "shadow"|"real"; canary?: boolean; ops: Array<Record<string, unknown>> } }): Promise<ApiResult<RelayJob>>;
  getRelayJob(req: { sessionId: string; jobId: string }): Promise<ApiResult<RelayJobDetail>>;
  listRelayJobs(req: { sessionId: string; state?: string; capability?: string; limit?: number; offset?: number }): Promise<ApiResult<RelayJobListResponse>>;
  cancelRelayJob(req: { sessionId: string; jobId: string; reason: string }): Promise<ApiResult<RelayJob>>;
  createRelayGroup(req: { sessionId: string; name: string; rolloutStage?: string; labOnly?: boolean }): Promise<ApiResult<RelayGroup>>;
  listRelayGroups(req: { sessionId: string }): Promise<ApiResult<RelayGroup[]>>;
  getRelayGroup(req: { sessionId: string; groupId: string }): Promise<ApiResult<RelayGroup>>;
  addRelayGroupMember(req: { sessionId: string; groupId: string; ciId: string }): Promise<ApiResult<RelayGroup>>;
  removeRelayGroupMember(req: { sessionId: string; groupId: string; ciId: string }): Promise<ApiResult<RelayGroup>>;
  suspendRelayGroup(req: { sessionId: string; groupId: string; reason?: string }): Promise<ApiResult<RelayGroup>>;
  revokeRelayGroup(req: { sessionId: string; groupId: string; reason?: string }): Promise<ApiResult<RelayGroup>>;
  registerRelayNode(req: { sessionId: string; name: string; endpointId?: string; groupId?: string }): Promise<ApiResult<RelayNode>>;
  listRelayNodes(req: { sessionId: string; groupId?: string; state?: string }): Promise<ApiResult<RelayNode[]>>;
  getRelayNode(req: { sessionId: string; nodeId: string }): Promise<ApiResult<RelayNode>>;
  suspendRelayNode(req: { sessionId: string; nodeId: string; reason?: string }): Promise<ApiResult<RelayNode>>;
  revokeRelayNode(req: { sessionId: string; nodeId: string; reason?: string }): Promise<ApiResult<RelayNode>>;
  trustRelayHostKey(req: { sessionId: string; host: string; fingerprint: string; endpointId?: string; algorithm?: string }): Promise<ApiResult<RelayHostKey>>;
  listRelayHostKeys(req: { sessionId: string; host?: string }): Promise<ApiResult<RelayHostKey[]>>;
  rotateRelayHostKey(req: { sessionId: string; hostKeyId: string; fingerprint: string; algorithm?: string }): Promise<ApiResult<RelayHostKey>>;
  revokeRelayHostKey(req: { sessionId: string; hostKeyId: string }): Promise<ApiResult<RelayHostKey>>;
  listRelayEvidence(req: { sessionId: string; jobId?: string; recordType?: string; recordId?: string; limit?: number; offset?: number }): Promise<ApiResult<RelayEvidenceListResponse>>;
  getRelayEvidence(req: { sessionId: string; evidenceId: string }): Promise<ApiResult<RelayEvidence>>;
  getRelayEvidenceChunk(req: { sessionId: string; evidenceId: string; offset: number; length?: number }): Promise<ApiResult<RelayEvidenceChunk>>;
  deleteRelayEvidence(req: { sessionId: string; evidenceId: string }): Promise<ApiResult<{ id: string; deleted: boolean }>>;
  createRelayEndpoint(req: { sessionId: string; ciId: string; kind: string; address: string; port?: number; transport?: string; tlsVerify?: boolean; isPrimary?: boolean }): Promise<ApiResult<RelayEndpoint>>;
  listRelayEndpoints(req: { sessionId: string; ciId?: string; kind?: string; state?: string }): Promise<ApiResult<RelayEndpoint[]>>;
  getRelayEndpoint(req: { sessionId: string; endpointId: string }): Promise<ApiResult<RelayEndpoint>>;
  updateRelayEndpoint(req: { sessionId: string; endpointId: string; address?: string; port?: number; transport?: string; kind?: string; isPrimary?: boolean; state?: string }): Promise<ApiResult<RelayEndpoint>>;
  retireRelayEndpoint(req: { sessionId: string; endpointId: string; reason?: string }): Promise<ApiResult<RelayEndpoint>>;
  setRelayPlatformFacts(req: { sessionId: string; ciId: string; platform: string; platformVersion?: string; model?: string; serial?: string }): Promise<ApiResult<RelayPlatformFacts>>;
  getRelayPlatformFacts(req: { sessionId: string; ciId: string }): Promise<ApiResult<RelayPlatformFacts>>;
  setRelayCredential(req: { sessionId: string; ciId: string; secretRef: string; endpointId?: string; username?: string; kind?: string; privilege?: string }): Promise<ApiResult<RelayCredentialRef>>;
  listRelayCredentials(req: { sessionId: string; ciId: string }): Promise<ApiResult<RelayCredentialRef[]>>;
  revokeRelayCredential(req: { sessionId: string; credentialId: string; reason?: string }): Promise<ApiResult<RelayCredentialRef>>;
  compareRelayBaseline(req: { sessionId: string; ciId: string; baselineId?: string }): Promise<ApiResult<RelayBaselineComparison>>;
  listRelayCapabilities(req: { sessionId: string; platform?: string }): Promise<ApiResult<RelayPlatformCapability[]>>;
  setRelayCapability(req: { sessionId: string; platform: string; capability: string; supported: boolean }): Promise<ApiResult<RelayPlatformCapability>>;
  // ----- ITSM Step 17: pre/post checks + TextFSM templates
  // (MOLECULE_ITSM_STEP17_CHECKS_DESIGN.md §§2–3, 7–8, 11).
  // The engine is the sole authority; the UI only calls these
  // through getApi() and shows the engine's refusal when a call
  // is refused or unimplemented. Param shapes are the Step 17
  // brief's contract — adapt to the engine's actual shape if it
  // differs; never invent fields. `update` is draft-only (the
  // engine refuses it on a published version); publish creates
  // a new immutable version; retire only stops new attachments.
  // There is no delete for published versions. -----
  createCheckPack(req: { sessionId: string; name: string; changeType: string; platform: string; parameters?: CheckParameter[]; pre?: CheckSpec[]; post?: CheckSpec[]; sourceYaml?: string }): Promise<ApiResult<CheckPack>>;
  getCheckPack(req: { sessionId: string; packId: string; version?: number }): Promise<ApiResult<CheckPack>>;
  listCheckPacks(req: { sessionId: string; platform?: string; changeType?: string; status?: string }): Promise<ApiResult<CheckPack[]>>;
  updateCheckPack(req: { sessionId: string; packId: string; version: number; parameters?: CheckParameter[]; pre?: CheckSpec[]; post?: CheckSpec[]; sourceYaml?: string }): Promise<ApiResult<CheckPack>>;
  publishCheckPack(req: { sessionId: string; packId: string; version: number }): Promise<ApiResult<CheckPack>>;
  retireCheckPack(req: { sessionId: string; packId: string; version: number; reason?: string }): Promise<ApiResult<CheckPack>>;
  testCheckPack(req: { sessionId: string; packId: string; version: number; targetCiId: string; parameters?: Record<string, unknown> }): Promise<ApiResult<CheckPackTestResult>>;
  runPrecheck(req: { sessionId: string; packId: string; packVersion: number; endpointId?: string; targetCiId?: string; targetCiIds?: string[]; parameters?: Record<string, unknown>; changeId?: string }): Promise<ApiResult<CheckRun>>;
  /** #22/#1 verify loop: post/soak phase. `mode` defaults to
   *  device-health in the UI; change-linked requires changeId. */
  runVerify(req: { sessionId: string; packId: string; packVersion?: number; endpointId?: string; targetCiId?: string; targetCiIds?: string[]; parameters?: Record<string, unknown>; changeId?: string; preRunId?: string; phase?: "post" | "soak"; mode: CheckVerifyMode }): Promise<ApiResult<CheckRun>>;
  /** Restore pre-change configuration for ALL devices on the change. */
  executeCheckRollback(req: { sessionId: string; changeId: string; runId?: string; targetCiIds?: string[] }): Promise<ApiResult<CheckRollbackResult>>;
  getCheckRun(req: { sessionId: string; runId: string }): Promise<ApiResult<CheckRun>>;
  listCheckRuns(req: { sessionId: string; changeId?: string; packId?: string; limit?: number; offset?: number }): Promise<ApiResult<CheckRun[]>>;
  createTextFsmTemplate(req: { sessionId: string; name: string; platform: string; command: string; scope: TextFsmTemplateScope; scopeId?: string; body: string; baseBuiltinVersion?: number }): Promise<ApiResult<TextFsmTemplate>>;
  getTextFsmTemplate(req: { sessionId: string; templateId: string; version?: number }): Promise<ApiResult<TextFsmTemplate>>;
  listTextFsmTemplates(req: { sessionId: string; platform?: string; command?: string; scope?: string; status?: string }): Promise<ApiResult<TextFsmTemplate[]>>;
  updateTextFsmTemplate(req: { sessionId: string; templateId: string; version: number; body?: string; name?: string; command?: string; scopeId?: string; baseBuiltinVersion?: number }): Promise<ApiResult<TextFsmTemplate>>;
  publishTextFsmTemplate(req: { sessionId: string; templateId: string; version: number }): Promise<ApiResult<TextFsmTemplate>>;
  retireTextFsmTemplate(req: { sessionId: string; templateId: string; version: number; reason?: string }): Promise<ApiResult<TextFsmTemplate>>;
  validateTextFsmTemplate(req: { sessionId: string; body: string; platform?: string; command?: string }): Promise<ApiResult<TextFsmValidateResult>>;
  testParseTextFsmTemplate(req: { sessionId: string; platform: string; command: string; output: string; body?: string }): Promise<ApiResult<TextFsmParseResult>>;
  getTextFsmCoverage(req: { sessionId: string; platform: string }): Promise<ApiResult<TextFsmCoverage>>;
  // ----- ITSM Step 3: native change management -----
  // Engine-verified (Track B, 2026-12-01, rust/src/itsm.rs): approval
  // / execution / verification methods return the updated Change
  // record, with the latest approval instance embedded as
  // `change.approval` — there is no separate getApproval method.
  // `addCalendarEntry` is engine method 37, beyond the 33 contracted
  // names (it creates maintenance / blackout / freeze entries).
  listChanges(req: ListChangesRequest): Promise<ApiResult<ListChangesResponse>>;
  getChange(req: { sessionId: string; id?: string; number?: string; includeDeleted?: boolean }): Promise<ApiResult<Change>>;
  createChange(req: CreateChangeRequest): Promise<ApiResult<Change>>;
  createChangeFromIncident(req: CreateChangeFromIncidentRequest): Promise<ApiResult<Change>>;
  updateChange(req: UpdateChangeRequest): Promise<ApiResult<Change>>;
  transitionChange(req: TransitionChangeRequest): Promise<ApiResult<Change>>;
  requestChangeApproval(req: RequestChangeApprovalRequest): Promise<ApiResult<Change>>;
  decideChangeApproval(req: DecideChangeApprovalRequest): Promise<ApiResult<Change>>;
  revokeChangeApproval(req: RevokeChangeApprovalRequest): Promise<ApiResult<Change>>;
  scheduleChange(req: ScheduleChangeRequest): Promise<ApiResult<Change>>;
  checkChangeConflicts(req: CheckChangeConflictsRequest): Promise<ApiResult<CheckChangeConflictsResponse>>;
  startChangePrecheck(req: StartPrecheckRequest): Promise<ApiResult<Change>>;
  completeChangePrecheck(req: CompleteChangePrecheckRequest): Promise<ApiResult<Change>>;
  recordChangeBackup(req: RecordChangeBackupRequest): Promise<ApiResult<Change>>;
  dryRunChange(req: DryRunChangeRequest): Promise<ApiResult<Change>>;
  executeChange(req: ExecuteChangeRequest): Promise<ApiResult<Change>>;
  recordChangeExecution(req: RecordChangeExecutionRequest): Promise<ApiResult<Change>>;
  rollbackChange(req: RollbackChangeRequest): Promise<ApiResult<Change>>;
  verifyChange(req: VerifyChangeRequest): Promise<ApiResult<Change>>;
  closeChange(req: CloseChangeRequest): Promise<ApiResult<Change>>;
  cancelChange(req: CancelChangeRequest): Promise<ApiResult<Change>>;
  addChangeComment(req: AddChangeCommentRequest): Promise<ApiResult<ChangeActivity>>;
  addChangeWorkNote(req: AddChangeWorkNoteRequest): Promise<ApiResult<ChangeActivity>>;
  addChangeLink(req: AddChangeLinkRequest): Promise<ApiResult<ChangeLink>>;
  removeChangeLink(req: RemoveChangeLinkRequest): Promise<ApiResult<Change>>;
  addChangeAttachment(req: AddChangeAttachmentRequest): Promise<ApiResult<ChangeAttachment>>;
  listChangeAttachments(req: { sessionId: string; id?: string; number?: string }): Promise<ApiResult<ChangeAttachment[]>>;
  setChangeCustomFieldValue(req: SetChangeCustomFieldValueRequest): Promise<ApiResult<Change>>;
  listChangeActivities(req: ListChangeActivitiesRequest): Promise<ApiResult<ChangeActivity[]>>;
  listChangeCalendar(req: ListChangeCalendarRequest): Promise<ApiResult<ChangeCalendarResult>>;
  addChangeCalendarEntry(req: AddChangeCalendarEntryRequest): Promise<ApiResult<ChangeCalendarEntry>>;
  createChangeTemplate(req: CreateChangeTemplateRequest): Promise<ApiResult<ChangeTemplate>>;
  listChangeTemplates(req: ListChangeTemplatesRequest): Promise<ApiResult<ListChangeTemplatesResponse>>;
  getChangeTemplate(req: GetChangeTemplateRequest): Promise<ApiResult<ChangeTemplate>>;
  deactivateChangeTemplate(req: DeactivateChangeTemplateRequest): Promise<ApiResult<ChangeTemplate>>;
  deleteChange(req: DeleteChangeRequest): Promise<ApiResult<{ id: string; number: string; deleted: boolean }>>;
  // ----- ITSM Step 4: problems, requests, catalog, CMDB, SLA,
  // knowledge, generic approvals (Track B reconciliation,
  // 2026-12-01 — every name/shape probed live against the engine
  // in rust/src/itsm_step4.rs, commit f90387e; see the probe
  // notes in src/renderer/lib/itsmStep4.ts). Lists return bare
  // arrays. Sub-object mutations (addActionItem, addEvidence,
  // addComment, updateActionItem, updateTask, addAttachment)
  // return the FULL parent record, not the sub-object. Deletes
  // require a `reason` and return { id, number, deleted }.
  // User references (ownerId, verifiedBy, reviewerId, …) are
  // usernames, not UUIDs. Every successful mutation bumps
  // `version`; callers must use the version from the latest
  // response (the engine silently ignores unknown update fields
  // but still bumps the version).
  listGenericApprovals(req: { sessionId: string; recordType?: "problem" | "request" | "knowledge"; state?: string }): Promise<ApiResult<GenericApproval[]>>;
  getGenericApproval(req: { sessionId: string; id: string }): Promise<ApiResult<GenericApproval>>;
  decideGenericApproval(req: { sessionId: string; approvalId: string; decision?: "approve" | "reject"; reason?: string; delegateTo?: string; stepIndex?: number; expectedVersion: number }): Promise<ApiResult<GenericApproval>>;
  revokeGenericApproval(req: { sessionId: string; approvalId: string; reason: string; expectedVersion: number }): Promise<ApiResult<GenericApproval>>;
  listProblems(req: { sessionId: string; lifecycleState?: ProblemLifecycleState; ownerId?: string; knownError?: boolean; id?: string; number?: string }): Promise<ApiResult<Problem[]>>;
  getProblem(req: { sessionId: string; id?: string; number?: string }): Promise<ApiResult<Problem>>;
  createProblem(req: { sessionId: string; title: string; description?: string; ownerId?: string; assignmentGroup?: string; investigationTeam?: string[]; configurationItemIds?: string[]; affectedServices?: string[]; trendNotes?: string; impactAssessment?: string; reviewCadenceDays?: number; linkedIncidentIds?: string[] }): Promise<ApiResult<Problem>>;
  createProblemFromIncidents(req: { sessionId: string; incidentIds: string[]; title: string; description?: string; ownerId?: string; assignmentGroup?: string }): Promise<ApiResult<Problem>>;
  updateProblem(req: { sessionId: string; id?: string; number?: string; version: number; title?: string; description?: string; assignmentGroup?: string; impactAssessment?: string; trendNotes?: string; reviewCadenceDays?: number; configurationItemIds?: string[] }): Promise<ApiResult<Problem>>;
  transitionProblem(req: { sessionId: string; id?: string; number?: string; version: number; toState: ProblemLifecycleState; reason?: string; proactiveTrigger?: boolean }): Promise<ApiResult<Problem>>;
  resolveProblem(req: { sessionId: string; id?: string; number?: string; version: number; resolutionCode: ProblemResolutionCode; resolutionNotes: string; verifiedBy: string }): Promise<ApiResult<Problem>>;
  closeProblem(req: { sessionId: string; id?: string; number?: string; version: number; reason: string }): Promise<ApiResult<Problem>>;
  reopenProblem(req: { sessionId: string; id?: string; number?: string; version: number; reason: string }): Promise<ApiResult<Problem>>;
  cancelProblem(req: { sessionId: string; id?: string; number?: string; version: number; reason: string }): Promise<ApiResult<Problem>>;
  assignProblem(req: { sessionId: string; id?: string; number?: string; version: number; ownerId?: string; assignmentGroup?: string }): Promise<ApiResult<Problem>>;
  recordProblemRootCause(req: { sessionId: string; id?: string; number?: string; version: number; rootCause: string; causeCategory: ProblemCauseCategory; unknownExplanation?: string }): Promise<ApiResult<Problem>>;
  markProblemKnownError(req: { sessionId: string; id?: string; number?: string; version: number; workaround: string; fixChangeId?: string }): Promise<ApiResult<Problem>>;
  addProblemWorkaround(req: { sessionId: string; id?: string; number?: string; version: number; workaround: string }): Promise<ApiResult<Problem>>;
  linkProblemIncident(req: { sessionId: string; id?: string; number?: string; version?: number; incidentId: string }): Promise<ApiResult<Problem>>;
  unlinkProblemIncident(req: { sessionId: string; id?: string; number?: string; version?: number; incidentId: string }): Promise<ApiResult<Problem>>;
  linkProblemChange(req: { sessionId: string; id?: string; number?: string; version?: number; changeId: string }): Promise<ApiResult<Problem>>;
  getProblemRecurrence(req: { sessionId: string; id?: string; number?: string }): Promise<ApiResult<ProblemRecurrence>>;
  addProblemActionItem(req: { sessionId: string; id?: string; number?: string; version: number; title: string; ownerId?: string; dueDate?: string }): Promise<ApiResult<Problem>>;
  updateProblemActionItem(req: { sessionId: string; id?: string; number?: string; version: number; actionItemId: string; state?: "pending" | "in-progress" | "done" | "cancelled"; evidence?: string }): Promise<ApiResult<Problem>>;
  addProblemEvidence(req: { sessionId: string; id?: string; number?: string; version: number; kind: string; reference: string; note?: string }): Promise<ApiResult<Problem>>;
  addProblemComment(req: { sessionId: string; id?: string; number?: string; version: number; body: string; visibility?: "internal" | "requester-visible" }): Promise<ApiResult<Problem>>;
  listProblemActivities(req: { sessionId: string; id?: string; number?: string }): Promise<ApiResult<ProblemActivity[]>>;
  deleteProblem(req: { sessionId: string; id?: string; number?: string; reason: string }): Promise<ApiResult<{ id: string; number: string; deleted: boolean }>>;
  createProblemKnowledgeDraft(req: { sessionId: string; id?: string; number?: string; version: number }): Promise<ApiResult<KnowledgeArticle>>;
  listRequests(req: { sessionId: string; lifecycleState?: RequestLifecycleState; requesterId?: string; catalogItemId?: string; uncatalogued?: boolean; id?: string; number?: string }): Promise<ApiResult<ServiceRequest[]>>;
  getRequest(req: { sessionId: string; id?: string; number?: string }): Promise<ApiResult<ServiceRequest>>;
  createRequest(req: { sessionId: string; title: string; description?: string; requesterId?: string; requestedForId?: string; configurationItemIds?: string[]; dueDate?: string; linkedIncidentId?: string; catalogItemId?: string; catalogItemVersion?: number; requestedFields?: Record<string, unknown> }): Promise<ApiResult<ServiceRequest>>;
  transitionRequest(req: { sessionId: string; id?: string; number?: string; version: number; toState: RequestLifecycleState; reason?: string; uncatalogued?: string }): Promise<ApiResult<ServiceRequest>>;
  triageRequest(req: { sessionId: string; id?: string; number?: string; version: number; reason?: string; uncatalogued?: string }): Promise<ApiResult<ServiceRequest>>;
  requestRequestApproval(req: { sessionId: string; id?: string; number?: string; version: number }): Promise<ApiResult<ServiceRequest>>;
  decideRequestApproval(req: { sessionId: string; approvalId: string; decision: "approve" | "reject"; reason: string; stepIndex?: number; expectedVersion: number }): Promise<ApiResult<GenericApproval>>;
  startRequestFulfilment(req: { sessionId: string; id?: string; number?: string; version: number }): Promise<ApiResult<ServiceRequest>>;
  updateRequestTask(req: { sessionId: string; id?: string; number?: string; version: number; taskId: string; state: FulfilmentTaskState; evidence?: string; reason?: string }): Promise<ApiResult<ServiceRequest>>;
  fulfilRequest(req: { sessionId: string; id?: string; number?: string; version: number; fulfilmentEvidence: string; reason?: string }): Promise<ApiResult<ServiceRequest>>;
  closeRequest(req: { sessionId: string; id?: string; number?: string; version: number; reason: string }): Promise<ApiResult<ServiceRequest>>;
  reopenRequest(req: { sessionId: string; id?: string; number?: string; version: number; reason: string }): Promise<ApiResult<ServiceRequest>>;
  cancelRequest(req: { sessionId: string; id?: string; number?: string; version: number; reason: string }): Promise<ApiResult<ServiceRequest>>;
  addRequestComment(req: { sessionId: string; id?: string; number?: string; version: number; body: string; visibility?: "internal" | "requester-visible" }): Promise<ApiResult<ServiceRequest>>;
  addRequestAttachment(req: { sessionId: string; id?: string; number?: string; version: number; fileName: string; sizeBytes: number; contentHash: string; externalRef: string }): Promise<ApiResult<ServiceRequest>>;
  listRequestAttachments(req: { sessionId: string; id?: string; number?: string }): Promise<ApiResult<RequestAttachment[]>>;
  listRequestActivities(req: { sessionId: string; id?: string; number?: string }): Promise<ApiResult<RequestActivity[]>>;
  deleteRequest(req: { sessionId: string; id?: string; number?: string; reason: string }): Promise<ApiResult<{ id: string; number: string; deleted: boolean }>>;
  createChangeFromRequest(req: { sessionId: string; id?: string; number?: string; version: number; taskId?: string; title?: string; description?: string; changeType?: ChangeType; riskLevel?: ChangeRiskLevel }): Promise<ApiResult<Change>>;
  listCatalogItems(req: { sessionId: string; category?: string; includeInactive?: boolean }): Promise<ApiResult<CatalogItem[]>>;
  getCatalogItem(req: { sessionId: string; id: string; version?: number }): Promise<ApiResult<CatalogItem>>;
  listCatalogCategories(req: { sessionId: string }): Promise<ApiResult<CatalogCategoryCount[]>>;
  createCatalogItem(req: { sessionId: string; id: string; name: string; description?: string; category: string; subcategory?: string; formFields?: CatalogFormField[]; approvalRequired?: boolean; policy?: Record<string, unknown>; fulfilmentType?: "manual" | "automated" | "mixed"; fulfilmentTasks?: Array<Record<string, unknown>>; expectedDurationMinutes?: number; fulfilmentGroup?: string; cost?: number; costCurrency?: string; slaPolicyId?: string; ownerGroup?: string; supportGroup?: string; visibleToRoles?: string[] }): Promise<ApiResult<CatalogItem>>;
  updateCatalogItem(req: { sessionId: string; id: string; expectedVersion: number; name?: string; description?: string; category?: string; subcategory?: string | null; formFields?: CatalogFormField[]; approvalRequired?: boolean; policy?: Record<string, unknown>; fulfilmentType?: "manual" | "automated" | "mixed"; fulfilmentTasks?: Array<Record<string, unknown>>; expectedDurationMinutes?: number | null; fulfilmentGroup?: string | null; cost?: number | null; costCurrency?: string | null; slaPolicyId?: string | null; ownerGroup?: string | null; supportGroup?: string | null; visibleToRoles?: string[] }): Promise<ApiResult<CatalogItem>>;
  deactivateCatalogItem(req: { sessionId: string; id: string; expectedVersion: number }): Promise<ApiResult<CatalogItem>>;
  activateCatalogItem(req: { sessionId: string; id: string; expectedVersion: number }): Promise<ApiResult<CatalogItem>>;
  orderCatalogItem(req: { sessionId: string; catalogItemId: string; catalogItemVersion?: number; title?: string; description?: string; requesterId?: string; requestedForId?: string; configurationItemIds?: string[]; dueDate?: string; linkedIncidentId?: string; requestedFields?: Record<string, unknown> }): Promise<ApiResult<ServiceRequest>>;
  listCmdbClasses(req: { sessionId: string }): Promise<ApiResult<CmdbClass[]>>;
  getCmdbClass(req: { sessionId: string; className: string }): Promise<ApiResult<CmdbClass>>;
  createCmdbClass(req: { sessionId: string; className: string; parentClass?: string; displayName: string; description?: string; attributes?: CmdbClassAttribute[]; allowedRelationships?: string[]; abstract?: boolean }): Promise<ApiResult<CmdbClass>>;
  listCis(req: { sessionId: string; ciClass?: string; lifecycleState?: CiLifecycleState; status?: string; criticality?: string; site?: string; ownerId?: string; query?: string; id?: string; number?: string }): Promise<ApiResult<ConfigurationItem[]>>;
  getCi(req: { sessionId: string; id?: string; number?: string }): Promise<ApiResult<ConfigurationItem>>;
  createCi(req: { sessionId: string; ciClass: string; name: string; displayName?: string; description?: string; attributes?: Record<string, unknown>; status?: string; operationalState?: string; criticality?: string; ownerId?: string; ownerGroup?: string; site?: string; serialNumber?: string; assetTag?: string; discoverySource?: string }): Promise<ApiResult<ConfigurationItem>>;
  updateCi(req: { sessionId: string; id?: string; number?: string; version: number; name?: string; status?: string; criticality?: string; serialNumber?: string; assetTag?: string; site?: string; ownerId?: string; attributes?: Record<string, unknown> }): Promise<ApiResult<ConfigurationItem>>;
  transitionCi(req: { sessionId: string; id?: string; number?: string; version: number; toState: CiLifecycleState; reason?: string; status?: string; supersededById?: string }): Promise<ApiResult<ConfigurationItem>>;
  deleteCi(req: { sessionId: string; id?: string; number?: string; reason: string }): Promise<ApiResult<{ id: string; number: string; deleted: boolean }>>;
  addCiRelationship(req: { sessionId: string; type: CmdbRelationshipType; fromCiId: string; toCiId: string }): Promise<ApiResult<CmdbRelationship>>;
  removeCiRelationship(req: { sessionId: string; id: string }): Promise<ApiResult<{ id: string; deleted: boolean }>>;
  listCiRelationships(req: { sessionId: string; ciId: string; type?: CmdbRelationshipType }): Promise<ApiResult<CmdbRelationship[]>>;
  getCiTopology(req: { sessionId: string; ciId: string; direction?: "upstream" | "downstream" | "both"; depth?: number; types?: string[] }): Promise<ApiResult<CiTopologyResult>>;
  getCiBlastRadius(req: { sessionId: string; ciId: string; depth?: number }): Promise<ApiResult<CiBlastRadiusResult>>;
  findCiDuplicates(req: { sessionId: string; ciId: string }): Promise<ApiResult<CiDuplicateResult>>;
  mergeCis(req: { sessionId: string; winnerCiId: string; loserCiId: string; reason: string }): Promise<ApiResult<ConfigurationItem>>;
  reconcileCiCandidate(req: { sessionId: string; ciClass: string; name: string; source: string; externalId?: string; serialNumber?: string; assetTag?: string; site?: string; attributes?: Record<string, unknown> }): Promise<ApiResult<CiReconcileResult>>;
  listReconConflicts(req: { sessionId: string; ciId?: string; state?: string }): Promise<ApiResult<CmdbReconConflict[]>>;
  resolveReconConflict(req: { sessionId: string; conflictId: string; chosenSource: "local" | "incoming"; reason: string }): Promise<ApiResult<{ id: string; state: string; chosenSource: string }>>;
  setStep4CustomFieldValue(req: { sessionId: string; recordType: "problem" | "request" | "ci" | "catalog" | "knowledge"; recordId: string; key: string; value: unknown; version?: number }): Promise<ApiResult<{ recordType: string; recordId: string; key: string; value: unknown }>>;
  listSlaPolicies(req: { sessionId: string; recordType?: "incident" | "request"; includeInactive?: boolean }): Promise<ApiResult<SlaPolicy[]>>;
  getSlaPolicy(req: { sessionId: string; id: string }): Promise<ApiResult<SlaPolicy>>;
  createSlaPolicy(req: { sessionId: string; id: string; name: string; recordType: "incident" | "request"; calendarId: string; responseMinutes?: Record<string, number>; resolutionMinutes?: Record<string, number>; fulfilmentMinutes?: Record<string, number>; warningPercent?: number; scope?: Record<string, unknown>; escalation?: Record<string, unknown>; pauseOnPendingRequester?: boolean }): Promise<ApiResult<SlaPolicy>>;
  updateSlaPolicy(req: { sessionId: string; id: string; version: number; name?: string; responseMinutes?: Record<string, number>; resolutionMinutes?: Record<string, number>; fulfilmentMinutes?: Record<string, number>; warningPercent?: number; scope?: Record<string, unknown>; escalation?: Record<string, unknown>; calendarId?: string; pauseOnPendingRequester?: boolean }): Promise<ApiResult<SlaPolicy>>;
  deactivateSlaPolicy(req: { sessionId: string; id: string }): Promise<ApiResult<SlaPolicy>>;
  listSlaCalendars(req: { sessionId: string }): Promise<ApiResult<SlaCalendar[]>>;
  getSlaCalendar(req: { sessionId: string; id: string }): Promise<ApiResult<SlaCalendar>>;
  createSlaCalendar(req: { sessionId: string; id: string; name: string; timezone: string; offsetMinutes: number; dstTransitions?: Array<{ at: string; offsetMinutesAfter: number }>; workingHours?: Record<string, [number, number]>; holidays?: Array<{ date: string; name?: string }> }): Promise<ApiResult<SlaCalendar>>;
  updateSlaCalendar(req: { sessionId: string; id: string; version: number; name?: string; timezone?: string; offsetMinutes?: number; dstTransitions?: Array<{ at: string; offsetMinutesAfter: number }>; workingHours?: Record<string, [number, number]>; holidays?: Array<{ date: string; name?: string }> }): Promise<ApiResult<SlaCalendar>>;
  evaluateSla(req: { sessionId: string; entityType: "incident" | "request"; entityId: string; asOf?: string; rebaseline?: boolean }): Promise<ApiResult<SlaEvaluateResult>>;
  pauseSla(req: { sessionId: string; entityType: "incident" | "request"; entityId: string; reason?: string }): Promise<ApiResult<{ entityId: string; entityType: string; slaPaused: boolean }>>;
  resumeSla(req: { sessionId: string; entityType: "incident" | "request"; entityId: string }): Promise<ApiResult<{ entityId: string; entityType: string; pausedMinutes: number; slaPaused: boolean }>>;
  listSlaEvaluations(req: { sessionId: string; entityType?: "incident" | "request"; entityId?: string; state?: string }): Promise<ApiResult<SlaEvaluation[]>>;
  listKnowledgeArticles(req: { sessionId: string; state?: KnowledgeState; category?: string; visibility?: "internal" | "requester-visible" }): Promise<ApiResult<KnowledgeArticle[]>>;
  getKnowledgeArticle(req: { sessionId: string; id?: string; number?: string; version?: number }): Promise<ApiResult<KnowledgeArticle>>;
  createKnowledgeArticle(req: { sessionId: string; title: string; summary?: string; body: string; category?: string; tags?: string[]; visibility?: "internal" | "requester-visible"; reviewDueAt?: string; sourceProblemId?: string }): Promise<ApiResult<KnowledgeArticle>>;
  updateKnowledgeArticle(req: { sessionId: string; id?: string; number?: string; title?: string; summary?: string; body?: string; category?: string; tags?: string[]; visibility?: "internal" | "requester-visible" }): Promise<ApiResult<KnowledgeArticle>>;
  submitKnowledgeForReview(req: { sessionId: string; id?: string; number?: string }): Promise<ApiResult<KnowledgeArticle>>;
  publishKnowledgeArticle(req: { sessionId: string; id?: string; number?: string; reviewerId: string; approvalId?: string }): Promise<ApiResult<KnowledgeArticle>>;
  requestKnowledgeApproval(req: { sessionId: string; id?: string; number?: string }): Promise<ApiResult<GenericApproval>>;
  archiveKnowledgeArticle(req: { sessionId: string; id?: string; number?: string }): Promise<ApiResult<KnowledgeArticle>>;
  expireKnowledgeArticle(req: { sessionId: string; id?: string; number?: string }): Promise<ApiResult<KnowledgeArticle>>;
  addKnowledgeFeedback(req: { sessionId: string; id?: string; number?: string; version?: number; helpful: boolean; note?: string }): Promise<ApiResult<KnowledgeArticle>>;
  linkKnowledgeRecord(req: { sessionId: string; id?: string; number?: string; targetType: string; targetId: string }): Promise<ApiResult<KnowledgeArticle>>;
  listKnowledgeRevisions(req: { sessionId: string; id?: string; number?: string }): Promise<ApiResult<KnowledgeRevision[]>>;
  deleteKnowledgeArticle(req: { sessionId: string; id?: string; number?: string; reason: string }): Promise<ApiResult<{ id: string; number: string; deleted: boolean }>>;
  /** Subscribe to engine lifecycle events pushed from main. Optional: absent in a plain browser. */
  onEngineStatus?: (
    cb: (event: EngineStatusEvent) => void,
  ) => () => void;
}

/**
 * ITSM Step 2 — native incident management (rust/src/itsm.rs, migration
 * v2). All methods are additive under apiVersion "1". Incidents only;
 * changes / problems / requests / CMDB are later steps.
 *
 * State machine (domain model §1.2): new → triaged → in-progress →
 * pending → in-progress → resolved → closed; cancelled from any
 * non-terminal state; reopen from resolved (→ in-progress) and from
 * closed (→ new, with reopenCount). Escalation raises priority, it does
 * not change lifecycle state. approvalState is always "not-required",
 * executionState and verificationState are always "not-applicable" in
 * Step 2 — no method can advance them.
 */
export type IncidentLifecycleState =
  | "new"
  | "triaged"
  | "in-progress"
  | "pending"
  | "resolved"
  | "closed"
  | "cancelled";

export type IncidentPriority = "P1" | "P2" | "P3" | "P4" | "P5";

export type IncidentCategory =
  | "network.device-down"
  | "network.link-down"
  | "network.latency-loss"
  | "network.vpn"
  | "network.wireless"
  | "network.dns-dhcp"
  | "network.aaa-auth"
  | "network.firewall"
  | "network.routing-switching"
  | "network.capacity"
  | "service.application"
  | "service.security-event"
  | "other";

export type IncidentResolutionCode =
  | "fixed"
  | "fixed-by-change"
  | "workaround-applied"
  | "duplicate"
  | "not-an-incident"
  | "resolved-by-requester"
  | "vendor-fix"
  | "no-fault-found"
  | "known-error";

export type IncidentPendingReason =
  | "awaiting-requester"
  | "awaiting-vendor"
  | "awaiting-change"
  | "awaiting-maintenance";

export interface IncidentCustomFieldValue {
  value: unknown;
  /** Definition version the value was validated against. */
  definitionVersion: number;
  /** True when an enum value's option has since been retired; the
   *  value is kept, never deleted or coerced. */
  optionRetired: boolean;
}

export interface IncidentLink {
  id: string;
  toIncidentId: string;
  toIncidentNumber?: string | null;
  linkType: "duplicate-of" | "related-to";
  createdBy: string;
  createdAt: string;
}

export interface Incident {
  id: string;
  /** Human-readable number, e.g. INC-000001. Never reused. */
  number: string;
  /** Optimistic-concurrency version; starts at 1, +1 per mutation.
   *  Update/transition calls must pass the version read or receive
   *  CONFLICT. */
  version: number;
  title: string;
  description: string;
  category: IncidentCategory;
  subcategory?: string | null;
  service?: string | null;
  /** Always null in Step 2 (no CMDB yet — Step 4). */
  configurationItemId?: string | null;
  impact: number;
  urgency: number;
  /** Engine-derived from impact × urgency. */
  priority: IncidentPriority;
  /** Effective priority: the override when set, else `priority`. */
  effectivePriority: IncidentPriority;
  priorityOverride?: IncidentPriority | null;
  priorityOverrideBy?: string | null;
  priorityOverrideReason?: string | null;
  reporterId: string;
  reportedForId?: string | null;
  assigneeId?: string | null;
  assignmentGroup?: string | null;
  watchers: string[];
  lifecycleState: IncidentLifecycleState;
  approvalState: "not-required";
  executionState: "not-applicable";
  verificationState: "not-applicable";
  syncState: Record<string, unknown>;
  resolutionCode?: IncidentResolutionCode | null;
  resolutionNotes?: string | null;
  duplicateOfId?: string | null;
  workStartedAt?: string | null;
  firstResponseAt?: string | null;
  resolvedAt?: string | null;
  closedAt?: string | null;
  cancelledReason?: string | null;
  reopenCount: number;
  majorIncident: boolean;
  majorIncidentManagerId?: string | null;
  parentIncidentId?: string | null;
  /** Always null in Step 2 (problems are Step 4). */
  linkedProblemId?: string | null;
  linkedIncidentIds: string[];
  links: IncidentLink[];
  /** Always null in Step 2 (no SLA policies yet — Step 4). SLA
   *  targets/due/breach fields below are stored as data only; there
   *  is no SLA evaluation engine in Step 2. */
  slaPolicyId?: string | null;
  responseDueAt?: string | null;
  resolutionDueAt?: string | null;
  responseBreached: boolean;
  resolutionBreached: boolean;
  slaPaused: boolean;
  totalPausedMinutes: number;
  /** Engine SLA verdict: "evaluated" | "no-policy" | null (never evaluated). */
  slaStatus?: string | null;
  slaEvaluatedAt?: string | null;
  slaPauseStartedAt?: string | null;
  pendingReason?: IncidentPendingReason | null;
  tags: string[];
  source: "ui" | "api" | "sdk";
  externalId?: string | null;
  originSystem: string;
  originInstance: string;
  /** "molecule" for every Step 2 record; "external" mirrors are
   *  read-only for every role (S-01). */
  ownership: string;
  createdBy: string;
  createdAt: string;
  updatedBy: string;
  updatedAt: string;
  deletedAt?: string | null;
  deletedBy?: string | null;
  customFields: Record<string, IncidentCustomFieldValue>;
}

export interface CreateIncidentRequest {
  sessionId: string;
  title: string;
  description?: string;
  category: IncidentCategory;
  impact: number;
  urgency: number;
  subcategory?: string;
  service?: string;
  reportedForId?: string;
  assigneeId?: string;
  assignmentGroup?: string;
  tags?: string[];
  source?: "ui" | "api" | "sdk";
  /** Custom-field values, keyed by field key. */
  customFields?: Record<string, unknown>;
}

export interface UpdateIncidentRequest {
  sessionId: string;
  id?: string;
  number?: string;
  /** Required (optimistic concurrency). */
  version: number;
  title?: string;
  description?: string;
  category?: IncidentCategory;
  subcategory?: string | null;
  service?: string | null;
  impact?: number;
  urgency?: number;
  reportedForId?: string | null;
  assigneeId?: string | null;
  assignmentGroup?: string | null;
  parentIncidentId?: string | null;
  tags?: string[];
  /** Set (requires priorityOverrideReason) or clear (null). */
  priorityOverride?: IncidentPriority | null;
  priorityOverrideReason?: string;
}

export interface TransitionIncidentRequest {
  sessionId: string;
  id?: string;
  number?: string;
  /** Required (optimistic concurrency). */
  version: number;
  toState: IncidentLifecycleState;
  reason?: string;
  resolutionCode?: IncidentResolutionCode;
  resolutionNotes?: string;
  duplicateOfId?: string;
  pendingReason?: IncidentPendingReason;
  /** Linked change (Step 3): required for pendingReason
   *  `awaiting-change`. Id or number (`CHG-000001`). */
  changeId?: string;
  changeNumber?: string;
  assigneeId?: string | null;
  assignmentGroup?: string | null;
}

export interface ListIncidentsRequest {
  sessionId: string;
  lifecycleState?: IncidentLifecycleState;
  priority?: IncidentPriority;
  category?: IncidentCategory;
  assigneeId?: string;
  majorIncident?: boolean;
  includeDeleted?: boolean;
  limit?: number;
  offset?: number;
}

export interface ListIncidentsResponse {
  incidents: Incident[];
  total: number;
  limit: number;
  offset: number;
}

export interface IncidentActivity {
  id: string;
  incidentId: string;
  incidentNumber: string;
  kind: "comment" | "work-note" | "state-change" | "assignment" | "system";
  actor: string;
  body: string;
  visibility: "internal" | "requester-visible";
  createdAt: string;
}

export interface IncidentAttachment {
  id: string;
  incidentId: string;
  incidentNumber: string;
  fileName: string;
  sizeBytes: number;
  contentHash: string;
  /** Remote reference only (S-05); never file contents. */
  externalRef: string;
  uploadedBy: string;
  uploadedAt: string;
}

export type CustomFieldType =
  | "text" | "textarea" | "number" | "integer" | "decimal" | "date"
  | "datetime" | "enum" | "multi-choice" | "boolean" | "duration"
  | "url" | "email" | "ip-address" | "subnet" | "mac-address"
  | "hostname" | "ci-reference" | "user-reference" | "record-reference";
export type CustomFieldRecordType =
  | "incident" | "change" | "problem" | "request" | "ci" | "catalog" | "knowledge";

export interface CustomFieldDefinition {
  id: string;
  recordType: CustomFieldRecordType;
  key: string;
  label: string;
  fieldType: CustomFieldType;
  required: boolean;
  options: string[];
  minValue?: string | null;
  maxValue?: string | null;
  maxLength?: number | null;
  status: "active" | "deprecated";
  version: number;
  createdBy: string;
  createdAt: string;
  updatedAt: string;
}

export interface CreateCustomFieldRequest {
  sessionId: string;
  recordType?: CustomFieldRecordType;
  key: string;
  label: string;
  fieldType: CustomFieldType;
  required?: boolean;
  options?: string[];
  minValue?: number | string;
  maxValue?: number | string;
  maxLength?: number;
}

export interface UpdateCustomFieldRequest {
  sessionId: string;
  id: string;
  label?: string;
  required?: boolean;
  options?: string[];
  minValue?: number | string;
  maxValue?: number | string;
  maxLength?: number;
}

export interface CustomFieldMigrationReport {
  definitionId: string;
  key: string;
  definitionVersion: number;
  checked: number;
  valid: number;
  invalid: Array<{ recordId: string; value: unknown; definitionVersion: number; reason: string }>;
  retiredOptions: Array<{ recordId: string; value: unknown; definitionVersion: number; reason: string }>;
  note: string;
}

/** Versioned outbox event envelope (event architecture doc §4). */
export interface OutboxEvent {
  event_id: string;
  event_type: string;
  event_version: number;
  occurred_at: string;
  producer: string;
  source: string;
  workspace: string;
  entity: { type: string; id: string; aggregate_id: string };
  actor: { type: string; id: string; roles: string[] };
  correlation_id?: string | null;
  causation_id?: string | null;
  aggregate_sequence: number;
  payload: Record<string, unknown>;
  metadata: { schema_id: string; instance_id: string; api_version: string };
  status: "pending" | "dispatched" | "failed" | "dead_letter";
  attempts: number;
  dispatched_at?: string | null;
}

export interface OutboxStatus {
  pending: number;
  dispatched: number;
  failed: number;
  deadLetter: number;
  total: number;
  oldestPending?: { eventId: string; eventType: string; occurredAt: string } | null;
  oldestPendingAgeSeconds?: number | null;
  /** Step 5: pending deliveries per consumer (eca / local-sweep / kafka). */
  perConsumerPending: Record<string, number>;
  /** Step 5: dead-letter delivery rows (not just dead-letter events). */
  deadLetterDeliveries: number;
}

export interface OutboxDispatchResult {
  dispatched: string[];
  dispatchedCount: number;
  /** Step 5: events that exhausted retries (or hit a terminal error) in this sweep. */
  deadLettered: string[];
  remainingPending: number;
  /** Step 5: consumers that received deliveries in this sweep. */
  consumers: string[];
  /** Step 5: dispatched event ids per consumer. */
  perConsumer: Record<string, string[]>;
  note: string;
}

/**
 * ITSM Step 5 — shared events (docs/itsm/MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md
 * §§4–7, 9, 11; MOLECULE_ITSM_EVENT_CATALOGUE.md §§2, 10, 11, 15). All methods
 * are additive under apiVersion "1". The Rust engine is the authority;
 * every shape below mirrors rust/src/events.rs as landed by Track A.
 */
export interface EventSchema {
  eventType: string;
  version: number;
  schemaId: string;
  compatibility: string;
  createdAt: string;
  supersededBy?: string | null;
  /** Declared payload fields (schema.get only). */
  fields?: string[];
}

export interface EventsListResponse {
  events: OutboxEvent[];
  limit: number;
  offset: number;
}

export interface DlqEntry {
  eventId: string;
  consumer: string;
  status: "dead_letter";
  attempts: number;
  lastError?: string | null;
  createdAt: string;
  eventType: string;
}

export interface EcaRule {
  id: string;
  name: string;
  version: number;
  triggerEventType: string;
  /** Condition tree: {all|any|not} groups, or a leaf {field, op, value}. */
  condition: Record<string, unknown>;
  /** Actions: only {type: "sla.evaluate"} and {type: "notification.send", to, subjectRef}. */
  actions: Array<Record<string, unknown>>;
  enabled: boolean;
  createdBy: string;
  createdAt: string;
  updatedAt: string;
}

export interface EcaRuleTestResult {
  ruleId?: string | null;
  eventId: string;
  matched: boolean;
  actionsWouldFire: Array<Record<string, unknown>>;
  note: string;
}

export interface KafkaStatus {
  state: "not-configured" | "configured-no-client" | "connected" | "degraded" | "unavailable";
  configured: boolean;
  broker?: string;
  tls?: boolean;
  saslMechanism?: string;
  saslUsername?: string;
  passwordSecretRef?: string | null;
  note: string;
}

/* ------------------------------------------------------------------ */
/* ITSM Step 6 — global search (SQLite FTS5).                          */
/*                                                                     */
/* CONTRACT STATUS — READ BEFORE EDITING: Track A (Rust engine) owns
/* the Step 6 engine methods. LANDED 2026-12-01 (commit 662a43f +
/* Step 6 engine fixes): `rust/src/search.rs` + migration v8 are
/* committed, `mod search` is in main.rs, and the handlers
/* (`search.query` / `search.status` / `search.reindex` /
/* `search.reconcile` / `search.mappings.list` /
/* `search.mappings.update`) are wired in handlers.rs and verified
/* by 11 stdio integration tests in rust/tests/itsm_step6_tests.rs
/* (53 unit tests in search.rs). The wire shapes below are the
/* verified live-handler shapes; the renderer normalizers in
/* src/renderer/lib/search.ts accept both snake_case and camelCase
/* wire shapes (plus the engine's `molecule_id` / `source_id` /
/* `status` field names), and the UI adapts to the ENGINE if Track
/* A lands different names/shapes — never the other way round.     */
/*                                                                     */
/* Reconciled from search.rs (engine is the authority):               */
/* - 11 record types, NOT 10: `role` is indexed too (RECORD_TYPES,   */
/*   build_role, v1 mapping seed). `SearchRecordType` gains `role`.   */
/* - No `search:read` permission (confirmed in the search.rs header  */
/*   + read_permission/can_read): per-class `:read`, with any-of      */
/*   gates for user/device/role. The UI never gates the search box.   */
/* - `search:admin` gates reindex / reconcile / mapping updates      */
/*   (PERM_SEARCH_ADMIN in search.rs, seeded in ALL_PERMISSIONS).    */
/* - Elasticsearch health is `{state: "not-configured", note}` with  */
/*   the Step 11 note (elasticsearch_health()).                       */
/* - `search.query` does a bounded synchronous catch-up (cap 200)    */
/*   and returns remaining lag; snippets are built from the          */
/*   re-fetched record's permitted fields only, escaped, max 200     */
/*   chars; candidates failing re-fetch/revalidation are dropped     */
/*   silently (no hidden-result counts).                              */
/*                                                                     */
/* Permissions (docs/itsm/MOLECULE_ITSM_PERMISSION_MATRIX.md §3.10):  */
/* `search.query` is permission-aware per record class — it uses the  */
/* `:read` permission of each class searched, and the engine filters  */
/* results to records the caller may read. There is NO `search:read`  */
/* permission and the UI must not gate the search box on one.         */
/* `search.reindex` / `search.reconcile` / mappings management       */
/* require `search:admin` (Admin only). `search.status` and
/* `search.mappings.list` are session-readable by any signed-in user
/* (counts are null for types the caller cannot read — Track A
/* 2026-12-01: the UI's Admin-only gate on status can be loosened).   */
/* `search.query` does a bounded synchronous catch-up (cap 200
/* events/call) before the FTS5 query and returns the remaining lag.
/* No search history is kept: a query string is sent to the engine   */
/* only, never stored, never logged.                                  */
/* ------------------------------------------------------------------ */

/* ------------------------------------------------------------------ */
/* ITSM Step 11 — Elasticsearch provider (Model B first).             */
/*                                                                     */
/* CONTRACT STATUS — READ BEFORE EDITING: Track A (Rust engine) owns  */
/* the Step 11 engine methods. LANDED 2026-12-01:                     */
/* `rust/src/elasticsearch.rs` + migration v13 are committed, `mod    */
/* elasticsearch` is in main.rs, and the handlers                     */
/* (`search.elasticsearch.configure` / `getConfig` / `disable` /      */
/* `probe` / `rebuild` / `reconcile`) are wired in handlers.rs and    */
/* verified by stdio integration tests in                             */
/* rust/tests/itsm_step11_tests.rs. The wire shapes below are the     */
/* verified live-handler shapes; the renderer normalizers in          */
/* src/renderer/lib/search.ts accept both snake_case and camelCase    */
/* wire shapes, and the UI adapts to the ENGINE if Track A lands      */
/* different names/shapes — never the other way round.                */
/*                                                                     */
/* Reconciled from elasticsearch.rs (engine is the authority):        */
/* - The provider is Elasticsearch 9.5.7 pinned (Model B compose)    */
/*   with OpenSearch 3.10.1 as the evaluated Apache 2.0 alternative;  */
/*   the bundling gate OPEN-11-1 (licence sign-off) is still open —   */
/*   the UI shows the gate note from `search.status` and must never   */
/*   present Model B as shipped/approved.                              */
/* - D-10 degradation, for real: ES configured → ES primary, FTS5    */
/*   maintained in parallel; ES down → `search.query` returns         */
/*   `provider: "fts5"`, `degraded: true`, and the D-10 notice        */
/*   "search degraded — Elasticsearch unavailable" (never stale ES    */
/*   results as current). `search.status` reports `degraded` + the    */
/*   notice the same way.                                              */
/* - No new permission: all six ES methods require `search:admin`     */
/*   (Admin only). The API key is a secret *reference* only           */
/*   (`apiKeySecretId`); the value is never returned, logged, or      */
/*   emitted. `search.elasticsearch.configure` live-probes and        */
/*   reports the honest outcome — a saved config for a stopped node   */
/*   reports `unavailable`, not healthy.                               */
/* - `search.query` provider is now `"fts5" | "elasticsearch"`; the   */
/*   empty-query path returns the computed provider/degraded too.     */
/* - Prefix search is NOT an ES v1 feature (FTS5 `term*` has no ES    */
/*   equivalent in this step) — the UI must not promise it when the    */
/*   provider is Elasticsearch. Phrase search and `fuzziness: AUTO`   */
/*   are ES-side; FTS5 has no fuzziness.                               */
/* ------------------------------------------------------------------ */

/** Record types the global search can return (11 — see above: the
 *  engine indexes `role` too). */
export type SearchRecordType =
  | "incident"
  | "change"
  | "problem"
  | "request"
  | "cmdb"
  | "knowledge"
  | "audit"
  | "user"
  | "device"
  | "secret"
  | "role";

export interface SearchResult {
  recordType: SearchRecordType;
  /** Engine record id (UUID). The human number is `number`. */
  recordId: string;
  /** Human record number (INC-000001, CHG-…, KB-…, CI-…) or null
   *  for types without one (audit, user, device, secret, role). */
  number: string | null;
  title: string;
  /** Plain-text excerpt. Rendered as text only — never as HTML. */
  snippet: string;
  /** Record lifecycle/state string, or null when the type has none. */
  state: string | null;
  /** Engine relevance rank (ordering only; not shown as a score). */
  rank: number;
  updatedAt: string | null;
}

export interface SearchQueryRequest {
  sessionId: string;
  query: string;
  recordTypes?: SearchRecordType[];
  state?: string;
  assignee?: string;
  owner?: string;
  category?: string;
  dateFrom?: string;
  dateTo?: string;
  limit?: number;
  offset?: number;
}

export interface SearchQueryResponse {
  results: SearchResult[];
  total: number;
  /** Events the index is behind at query time (0 = up to date). */
  lag: number;
  provider: "fts5" | "elasticsearch";
  degraded: boolean;
  /** D-10 notice when degraded ("search degraded — Elasticsearch
   *  unavailable"), else null. Rendered verbatim by the UI. */
  degradationNotice?: string | null;
}

/** Elasticsearch provider state as reported by `search.status`
 *  (Step 11, `health_json` in rust/src/elasticsearch.rs). Every
 *  field is the engine's cached state — no network call is made to
 *  produce it. `counts` is null until a probe/rebuild has populated
 *  it; `model`/`baseUrl` are null while not configured. */
export interface SearchElasticsearchState {
  state: "not-configured" | "available" | "degraded" | "unavailable" | string;
  note: string;
  model: "a" | "b" | null;
  baseUrl: string | null;
  indexName: string;
  /** True when an API-key secret id is set — the value is never returned. */
  apiKeyConfigured: boolean;
  lastIndexedEventId: string | null;
  pendingDocuments: number;
  lastError: string | null;
  lastProbeAt: string | null;
  consecutiveFailures: number;
  counts: Record<string, number> | null;
  schemaVersion: number;
  pinnedVersion: string;
  /** Bundling-gate note (OPEN-11-1): Model B cannot ship until
   *  licence sign-off + OpenSearch evaluation. */
  bundlingGate: string;
  /** Live-probe extras (probe/configure only): cluster version and
   *  cluster health as reported by the cluster. */
  clusterVersion?: string | null;
  clusterHealth?: unknown;
}

export interface SearchStatus {
  provider: "fts5" | "elasticsearch";
  elasticsearch: SearchElasticsearchState;
  counts: Record<SearchRecordType, number | null>;
  lastIndexedEventId: string | null;
  pendingEvents: number;
  lag: number;
  integrity: string;
  schemaVersion: number | null;
  mappingVersions: Record<string, number | null>;
  /** Engine extras (optional for forward-compat): FTS5 provider
   *  capabilities, backfill progress, stale-mapping drift count,
   *  bundled SQLite version, redaction pattern-list version, and
   *  whether the recorded schema matches the engine's expectation. */
  capabilities?: {
    providerId: string;
    rankingModel: string;
    bm25TitleWeight: number;
    bm25BodyWeight: number;
    prefixSearch: boolean;
    phraseSearch: boolean;
    faceting: boolean;
    fuzzyMatching: boolean;
    languages: string[];
  };
  backfill?: { done: boolean; indexed: number; total: number };
  staleMappingRows?: number;
  sqliteVersion?: string;
  redactionVersion?: number;
  schemaCurrent?: boolean;
  degraded?: boolean;
  /** D-10 notice when `degraded` is true, else null. */
  degradationNotice?: string | null;
}

/** Elasticsearch provider configuration (Step 11). The API-key
 *  *value* is never in this shape — only the secret-id reference
 *  (`apiKeySecretId`), exactly as Step 7/8 return secret references.
 *  `clusterVersion` appears on configure/probe responses when the
 *  live probe reached the cluster. */
export interface EsConfig {
  enabled: boolean;
  model: "a" | "b";
  baseUrl: string;
  apiKeySecretId: string | null;
  indexName: string;
  clusterVersion?: string | null;
  /** Extra fields `config_json` returns (state snapshot, never a value). */
  apiKeyConfigured?: boolean;
  state?: string | null;
  note?: string | null;
  lastError?: string | null;
  lastProbeAt?: string | null;
  pendingDocuments?: number | null;
  pinnedVersion?: string | null;
  openSearchAlternativeVersion?: string | null;
}

export interface EsConfigureRequest {
  model?: "a" | "b";
  baseUrl: string;
  apiKeySecretId: string;
  enabled?: boolean;
}

/** Full ES rebuild result (`search.elasticsearch.rebuild`). */
export interface EsRebuildResult {
  recordType: string | null;
  indexed: number;
  skipped: number;
  total: number;
  durationMs: number;
  status: string;
  drift: number;
}

/** ES reconcile result (`search.elasticsearch.reconcile`). */
export interface EsReconcileResult {
  checked: number;
  missing: number;
  stale: number;
  removed: number;
  drift: number;
}

export interface SearchReindexResult {
  recordType: string | null;
  indexed: number | null;
  durationMs: number | null;
  /** Engine extras (optional for forward-compat): total records in
   *  scope, records skipped (e.g. redaction failures), remaining
   *  drift after the post-rebuild reconcile, and the completion
   *  status (`completed` | `completed-with-drift`). */
  total?: number | null;
  skipped?: number | null;
  drift?: number | null;
  /** #79: records still to rebuild; status is `running` while > 0
   *  (reindex is chunked so it cannot wedge the engine). */
  remaining?: number | null;
  status?: string | null;
  /** Step 11: the ES side of the rebuild when ES is configured
   *  (`{status: "completed" | "deferred", ...}` — `deferred` with a
   *  note when the ES rebuild could not run; never a silent success). */
  elasticsearch?: {
    status?: string | null;
    note?: string | null;
    recordType?: string | null;
    indexed?: number | null;
    skipped?: number | null;
    total?: number | null;
    durationMs?: number | null;
    drift?: number | null;
  } | null;
}

export interface SearchReconcileResult {
  checked: number;
  missing: number;
  stale: number;
  removed: number;
  drift: number;
}

export interface SearchMapping {
  recordType: string;
  mappingVersion: number | null;
  textFields: string[];
  filterFields: string[];
  neverIndexed: string[];
}

/* ------------------------------------------------------------------ */
/* ITSM Step 7 — adapter framework (migration v9).                     */
/*                                                                     */
/* CONTRACT STATUS: the Rust engine (rust/src/itsm_step7.rs) is the   */
/* authority; the shapes below are the verified live-handler shapes   */
/* (9 stdio integration tests, rust/tests/itsm_step7_tests.rs).       */
/*                                                                     */
/* - Registry: 10 adapters; `generic-rest` is `implemented` in Step 7
 *   and the 7 Step 8 platform adapters are `implemented` in Step 8
 *   (migration v10); SMAX stays `not-implemented`, gated (S-08), and
 *   custom SDK is post-v1 (S-09).                                 */
/* - Capability states are spec §6.2 verbatim (7 states); `unknown`   */
/*   never renders as supported and never permits a write.             */
/* - Secrets are references only (`authSecretId`); values are never   */
/*   returned, logged, or emitted. Snapshots (Layer 3) are Admin-only */
/*   reads and never appear in list responses.                         */
/* - The poller is inbound-only. No outbound send path, no webhook    */
/*   listener in Step 7.                                               */
/* ------------------------------------------------------------------ */

/** One registered adapter (versioned registry, migration v9 seed). */
export interface IntegrationAdapter {
  adapterKey: string;
  name: string;
  platform: string;
  adapterVersion: string;
  apiVersions: string[];
  minApiVersion: string;
  capabilities: string[];
  eventTypes: string[];
  implementation: "implemented" | "not-implemented";
  notes: string;
}

/** One auth method a Step 8 platform adapter accepts (profile data
 *  only — header shapes and secret *forms*, never values). */
export interface IntegrationAuthMethod {
  method: string;
  header: string;
  secretForm: string;
  notes: string;
}

/** One capability declaration in a Step 8 adapter profile (spec §6.2
 *  state + dossier basis; `limits` lists the limits — there is no
 *  `partial` state). */
export interface IntegrationCapabilityDecl {
  capability: string;
  state: string;
  basis: string;
  limits: string[];
}

/** Full per-platform adapter profile
 *  (`integration.adapter.profile`, Step 8, `rust/src/itsm_step8.rs`).
 *  `dossierCapabilities` is populated only for the gated SMAX adapter
 *  (dossier findings for display; the adapter itself is gated). */
export interface IntegrationAdapterProfile {
  adapterKey: string;
  name: string;
  adapterVersion: string;
  apiVersions: string[];
  minApiVersion: string;
  implementation: "implemented" | "not-implemented";
  gated: boolean;
  gateReason: string | null;
  authMethods: IntegrationAuthMethod[];
  listPath: string;
  testPath: string;
  pagination: string;
  pageSize: number;
  envelopeKeys: string[];
  acceptHeader: string | null;
  defaultRetryAfterSeconds: number;
  errorNotes: string;
  rateLimitNotes: string;
  capabilities: IntegrationCapabilityDecl[];
  dossierCapabilities: IntegrationCapabilityDecl[];
  conditions: string;
  dossierBasis: string;
  confidence: string;
}

/** Default incident mapping for a Step 8 adapter
 *  (`integration.adapter.defaultMapping`). A starting template, not
 *  a verified schema — field names, choice values, and statuses are
 *  per-tenant; unmapped enum values are flagged, never guessed. */
export interface IntegrationDefaultMapping {
  adapterKey: string;
  aggregate: string;
  definition: IntegrationMappingDefinition;
  basis: string;
  confidence: string;
  note: string;
}

export interface IntegrationInstance {
  id: string;
  adapterKey: string;
  displayName: string;
  baseUrl: string;
  apiVersion: string;
  deployment: string;
  authMethod: string;
  /** Secret reference only — never a credential value. */
  authSecretId: string | null;
  enabled: boolean;
  /** D-18: plaintext HTTP only to loopback, behind this setting. */
  allowPlaintextLoopback: boolean;
  /** S-02: explicit audited Admin opt-in; starts false. */
  trustedAutoImport: boolean;
  directionDefaults: Record<string, unknown>;
  ownership: Record<string, unknown>;
  healthState: string;
  lastTestedAt: string | null;
  lastTestResult: IntegrationConnectionTest | null;
  rateLimitUntil: string | null;
  consecutive429: number;
  createdBy: string;
  createdAt: string;
  updatedBy: string;
  updatedAt: string;
  deletedAt: string | null;
  deletedBy: string | null;
}

export interface CreateIntegrationInstanceRequest {
  sessionId: string;
  adapterKey: string;
  displayName: string;
  baseUrl: string;
  apiVersion: string;
  deployment?: string;
  authMethod?: "api-key" | "bearer" | "basic" | "ar-jwt" | "rest-api-key" | "samanage";
  authSecretId?: string;
  allowPlaintextLoopback?: boolean;
}

export interface UpdateIntegrationInstanceRequest {
  sessionId: string;
  instanceId: string;
  displayName?: string;
  enabled?: boolean;
  /** Requires `integration:admin`. */
  allowPlaintextLoopback?: boolean;
  /** Requires `integration:admin` + a passed tenant verification +
   *  an active mapping (S-02 trust criteria). */
  trustedAutoImport?: boolean;
  /** Requires `integration:admin`. */
  authSecretId?: string;
}

/** Typed connection-test report (not a bare boolean). */
export interface IntegrationConnectionTest {
  instanceId?: string;
  definitionId?: string;
  operationId?: string;
  testId?: string;
  outcome: "success" | "failed";
  reachable: boolean;
  authOk: boolean;
  versionOk: boolean;
  versionReported: string | null;
  latencyMs: number;
  errorCode?: string;
  errorMessage?: string;
  retryable?: boolean;
  retryAfterSeconds?: number;
  healthState?: string;
  status?: string | null;
}

/** One per-instance, per-capability state (spec §6.2). */
export interface IntegrationCapability {
  instanceId: string;
  capability: string;
  state:
    | "supported_verified"
    | "supported_untested"
    | "unsupported"
    | "permission_denied"
    | "not_configured"
    | "temporarily_unavailable"
    | "unknown";
  limits: string[];
  verifiedAt: string | null;
  basis: string;
  updatedAt: string | null;
}

export interface IntegrationMappingField {
  source: string;
  canonical: string;
  extensionKey?: string;
  transform: "copy" | "enum" | "constant" | "ignore";
  enumMap?: Record<string, string>;
  unmappedBehaviour?: "flag";
  constant?: unknown;
  direction: "inbound" | "outbound" | "bidirectional" | "read-only-mirror" | "disabled";
  owner: "external" | "molecule";
}

export interface IntegrationMappingDefinition {
  aggregate: "incident" | "change" | "problem" | "request" | "ci" | "knowledge";
  fields: IntegrationMappingField[];
  requiredCanonical?: string[];
}

export interface IntegrationMapping {
  id: string;
  instanceId: string;
  aggregate: string;
  version: number;
  status: "draft" | "active" | "superseded";
  definition: IntegrationMappingDefinition;
  createdBy: string;
  createdAt: string;
  approvedBy: string | null;
  approvedAt: string | null;
  supersededAt: string | null;
}

export interface IntegrationSyncCounts {
  imported: number;
  updated: number;
  skipped: number;
  conflicts: number;
  needsReview: number;
  blocked: number;
  rejected: number;
  quarantinedFields: number;
}

export interface IntegrationSyncRun {
  id: string;
  instanceId: string;
  kind: string;
  direction: string;
  status: string;
  mappingVersion: number | null;
  definitionVersion: number | null;
  startedAt: string;
  finishedAt: string | null;
  counts: IntegrationSyncCounts;
  errorCode: string | null;
  errorMessage: string | null;
  durationMs: number | null;
  startedBy: string;
}

export interface IntegrationSyncRunResult {
  runId: string;
  instanceId: string;
  status: string;
  counts: IntegrationSyncCounts;
  errorCode?: string;
  errorMessage?: string;
}

/** One manual-review queue item: old / incoming / current /
 *  ownership / proposed resolution, all five, always (sync §5). */
export interface IntegrationReviewItem {
  id: string;
  instanceId: string;
  recordType: string;
  moleculeId: string | null;
  externalId: string | null;
  kind: string;
  field: string | null;
  oldValue: unknown;
  incomingValue: unknown;
  currentValue: unknown;
  ownership: string | null;
  proposedResolution: string | null;
  reason: string;
  status: string;
  syncRunId: string | null;
  snapshotId: string | null;
  createdAt: string;
  resolvedBy: string | null;
  resolvedAt: string | null;
  resolution: string | null;
  resolutionNote: string | null;
}

/** 1:1 correlation per instance (S-01). */
export interface IntegrationCorrelation {
  id: string;
  instanceId: string;
  recordType: string;
  moleculeId: string;
  externalId: string;
  externalUrl: string | null;
  direction: string;
  fieldDirection: Record<string, unknown>;
  ownership: Record<string, unknown>;
  syncState: string;
  lastSyncAt: string | null;
  lastExternalVersion: string | null;
  lastSynced: Record<string, unknown>;
  loopCount: number;
  createdBy: string;
  createdAt: string;
  updatedAt: string;
  disabledReason: string | null;
}

/** Layer-3 source snapshot (Admin-only read). */
export interface IntegrationSnapshot {
  id: string;
  correlationId: string | null;
  instanceId: string;
  externalId: string;
  recordType: string;
  fetchedAt: string;
  fetchMethod: string;
  payload: Record<string, unknown> | null;
  payloadBytes: number;
  createdAt: string;
}

export interface IntegrationSelectedEndpoint {
  method: string;
  path: string;
  operationId?: string;
  capability: string;
}

/** Versioned generic connector definition (OpenAPI). */
export interface IntegrationGenericDefinition {
  id: string;
  instanceId: string;
  version: number;
  status: "draft" | "tested" | "active" | "superseded" | "disabled" | "retired";
  openapiHash: string;
  openapiVersion: string;
  document?: Record<string, unknown> | null;
  selectedEndpoints: IntegrationSelectedEndpoint[];
  allowlist: string[];
  allowWrite: boolean;
  allowDelete: boolean;
  pagination: Record<string, unknown>;
  rateLimit: Record<string, unknown>;
  createdBy: string;
  createdAt: string;
  testedAt: string | null;
  testedBy: string | null;
  supersededAt: string | null;
  availableOperations?: IntegrationSelectedEndpoint[];
}

export interface IntegrationDryRun {
  definitionId: string;
  operationId: string;
  request: { method: string; url: string; headers: { name: string; value: string }[]; body: unknown };
  wouldProduce: Record<string, unknown>;
  note: string;
}

export interface IntegrationHealth {
  instanceId: string;
  adapterKey: string;
  displayName: string;
  healthState: string;
  lastTestedAt: string | null;
  lastTestResult: IntegrationConnectionTest | null;
  rateLimitUntil: string | null;
  consecutive429: number;
  lastSyncAt: string | null;
  failedRuns: number;
  openReviews: number;
  openQuarantine: number;
  /** The outbox DLQ is global in Step 5 (no per-instance column),
   *  so this figure is a global total with its scope named. */
  outboxDeadLetterTotal: number;
  outboxDeadLetterScope: string;
}

/* ------------------------------------------------------------------ */
/* ITSM Step 9 — decision-intelligence foundation (migration v11).    */
/*                                                                     */
/* Reconciled from rust/src/itsm_step9.rs (engine is the authority):   */
/* - Providers: `rules` is `implemented` (in-process deterministic    */
/*   rules — no model, no network); `laya-onnx` and `onnx-local` are */
/*   honest `not-configured` stubs (Step 10 prototype concern; no    */
/*   `ort` crate in Step 9 — OPEN-9-1). Health is computed live from */
/*   the provider object, not the stored seed columns.                */
/* - Use cases: `incident.duplicate_detection` +                     */
/*   `incident.classification` are `active` on the rules provider;    */
/*   `change.risk` is `gated` (S-14: historical data + held-out      */
/*   evaluation + calibration/abstention) and never produces a score. */
/* - Features are allow-list-only per record type, redacted           */
/*   fail-closed (Step 6 `search::redact_text`); identifiers are     */
/*   SHA-256-hashed (first 16 hex). Non-allow-listed fields never     */
/*   appear.                                                           */
/* - Decisions: states per contracts §6 (`proposed`, `abstained`,     */
/*   `rejected_by_validation`, `failed`, …). Feedback never           */
/*   auto-applies — it is recorded for later evaluation only; a      */
/*   second feedback record on one decision is a CONFLICT.            */
/* - Datasets (S-20): splits `train` / `calibration` / `held-out`    */
/*   are disjoint per use case; a secret-shaped label quarantines    */
/*   the dataset as a data incident (audited, `intel.dataset          */
/*   .secret_found`). Label string values that exactly equal an      */
/*   existing record id are foreign-key references, not secrets,     */
/*   and are neutralised before the scan; the stored label keeps the */
/*   real id (or evaluation MRR could never match it).                */
/* - Evaluation: held-out only (a train split is refused);           */
/*   thresholds are fixed before the run (defaults minPrecision      */
/*   0.70, minRecall 0.60, minF1 0.65, maxFPR 0.25, maxAbstention     */
/*   0.50). Baseline is the rules provider itself — margin 0 by       */
/*   construction, recorded with the note.                            */
/* - D-08: cloud inference is local-only; the allow-list starts      */
/*   empty and no cloud path is built in Step 9. Contracts §5.2:     */
/*   the low-risk auto-acceptance list starts empty — every decision */
/*   requires human review.                                           */
/* - Permissions (matrix §3.11): `intel:admin` (Admin only)          */
/*   administers models, datasets and evaluations; decision reads    */
/*   and feedback reuse the source record's own read/write           */
/*   permission; provider list/health/status need only a session.    */
/* ------------------------------------------------------------------ */

/** One registered intelligence provider (`intel.provider.list`). */
export interface IntelProvider {
  providerId: string;
  displayName: string;
  kind: "rule_based" | "ml" | "statistical" | string;
  status: "implemented" | "not-configured" | string;
  version: string;
  adapterVersion: string;
  capabilities: unknown;
  useCases: unknown;
  enabled: boolean;
  health: string;
  healthReason: string;
  notes: string;
}

/** One intelligence use case (`intel.status`). */
export interface IntelUseCase {
  useCase: string;
  decisionType: string;
  providerId: string | null;
  status: "active" | "gated" | string;
  schemaVersion: number;
  gateReason: string;
}

/** Intelligence summary (`intel.status`). */
export interface IntelStatus {
  featureExtractorVersion: number;
  harnessVersion: string;
  providers: IntelProvider[];
  useCases: IntelUseCase[];
  counts: {
    decisionsByState: Record<string, number>;
    models: number;
    datasets: number;
    datasetRows: number;
    evaluations: number;
    feedback: number;
    // Step 10 prototype counts (migration v12).
    prototypeCheckpoints: number;
    prototypeRuns: number;
    // Step 12 counts (migration v14).
    comparisons: number;
    calibrations: number;
    gateVerdicts: number;
  };
  cloudInference: { allowed: boolean; activeProviders: string[]; note: string };
  autoAcceptance: { enabledUseCases: string[]; note: string };
}

/** Allow-listed, redacted feature set for one record
 *  (`intel.features.extract`). `fields` holds exactly the
 *  allow-listed columns for the record type — nothing else. */
export interface IntelFeatures {
  extractorVersion: number;
  recordType: string;
  recordId: string;
  recordVersion: number;
  fields: Record<string, unknown>;
  tokens: string[];
}

/** One intelligence decision (`intel.decision.*`). `state` is per
 *  contracts §6; `confidence` is absent for the rules provider
 *  (rule-based: no confidence — evidence is rule id + facts).
 *  `feedback` is the latest feedback on this decision, if any. */
export interface IntelDecision {
  decisionId: string;
  useCase: string;
  schemaVersion: number;
  decisionType: string;
  state: string;
  kind: string | null;
  providerId: string | null;
  providerVersion: string | null;
  modelId: string | null;
  modelVersion: string | null;
  featureExtractorVersion: number;
  sourceRecord: { type: string; id: string; version: number };
  request: Record<string, unknown>;
  result: Record<string, unknown>;
  evidence: Record<string, unknown>;
  validationStatus: string;
  validationReason: string;
  durationMs: number;
  requestedBy: string;
  requestedAt: string;
  triggerEventId: string | null;
  expiresAt: string | null;
  humanDecision: string | null;
  humanDecisionBy: string | null;
  humanDecisionAt: string | null;
  confidence?: number;
  auditRecordId?: string;
  feedback?: IntelFeedback;
}

/** Request a decision (`intel.decision.request`). `recordVersion`
 *  must match the record's current version (else CONFLICT);
 *  `decisionId` is an optional caller-supplied idempotency key. */
export interface IntelDecisionRequest {
  sessionId: string;
  recordType: string;
  recordId: string;
  recordVersion: number;
  useCase: string;
  schemaVersion?: number;
  decisionId?: string;
}

/** One feedback record (`intel.feedback.*`). `finalDecision` is
 *  `accepted` | `edited` | `rejected`; `correctionReason` is
 *  required on edit/reject. */
export interface IntelFeedback {
  feedbackId: string;
  decisionId: string;
  finalDecision: string;
  correctionReason: string;
  note: string;
  reviewer: string;
  createdAt: string;
  useCase?: string;
}

/** Record feedback on a decision (`intel.feedback.record`). */
export interface IntelFeedbackRequest {
  sessionId: string;
  decisionId: string;
  finalDecision: "accepted" | "edited" | "rejected";
  correctionReason?: string;
  note?: string;
}

/** One model card (`intel.model.*`). Status: `proposed` →
 *  `approved` → `active`; `deprecated` / `quarantined` are terminal
 *  until a rollback re-activates an approved/deprecated version. */
export interface IntelModel {
  id: string;
  modelId: string;
  version: string;
  useCase: string;
  kind: "rule_based" | "statistical" | "ml";
  runtime: "rules" | "statistical" | "onnx" | "laya-adapter";
  status: string;
  owner: string;
  inputSchemaVersion: number;
  outputSchemaVersion: number;
  featureExtractorVersion: number;
  licence: string;
  trainingProvenance: Record<string, unknown>;
  evaluationSummary: Record<string, unknown>;
  minRecords: number | null;
  calibrationStatus: string;
  integritySha256: string | null;
  registeredBy: string;
  approvedBy: string | null;
  approvedAt: string | null;
  approvalConditions: string;
  evaluationId: string | null;
  activatedAt: string | null;
  reviewDueAt: string | null;
  limitations: string;
  createdAt: string;
  updatedAt: string;
}

/** Register a model card (`intel.model.register`). Approval needs a
 *  passed evaluation for this exact version + separation of duties
 *  (approver ≠ owner/registrant). */
export interface IntelModelRegisterRequest {
  sessionId: string;
  modelId: string;
  version: string;
  useCase: string;
  kind: "rule_based" | "statistical" | "ml";
  runtime: "rules" | "statistical" | "onnx" | "laya-adapter";
  owner: string;
  licence?: string;
  trainingProvenance?: Record<string, unknown>;
  limitations?: string;
  minRecords?: number;
  calibrationStatus?: "calibrated" | "uncalibrated" | "not-applicable";
}

/** One dataset row (`intel.dataset.get`). `label` is the
 *  caller-supplied label (the original — record references intact);
 *  `features` is the redacted allow-listed snapshot at ingest. */
export interface IntelDatasetRow {
  recordId: string;
  recordType: string;
  recordVersion: number;
  label: Record<string, unknown>;
  features: Record<string, unknown>;
  source: string;
  addedBy: string;
  addedAt: string;
}

/** One versioned dataset (`intel.dataset.*`). Splits are disjoint
 *  per use case (S-20); `status` is `active` or `quarantined`. */
export interface IntelDataset {
  id: string;
  datasetId: string;
  useCase: string;
  split: "train" | "calibration" | "held-out";
  version: number;
  status: string;
  provenance: Record<string, unknown>;
  rowCount: number;
  createdBy: string;
  createdAt: string;
  quarantinedAt: string | null;
  quarantineReason: string;
  rows: IntelDatasetRow[];
}

/** Create a dataset (`intel.dataset.create`). */
export interface IntelDatasetCreateRequest {
  sessionId: string;
  useCase: string;
  split: "train" | "calibration" | "held-out";
  provenance?: Record<string, unknown>;
}

/** One held-out evaluation (`intel.evaluation.*`). `metrics` holds
 *  per-class precision/recall/F1 (classification) or
 *  precision/recall/F1/MRR (duplicate detection) plus abstention
 *  rate, false-positive rate, coverage and latency p50/p95. */
export interface IntelEvaluation {
  evaluationId: string;
  useCase: string;
  modelId: string;
  modelVersion: string;
  datasetId: string;
  datasetVersion: number;
  harnessVersion: string;
  thresholds: Record<string, number>;
  metrics: Record<string, unknown>;
  baselineMetrics: Record<string, unknown>;
  baselineMargin: number | null;
  calibrationStatus: string;
  passed: boolean;
  rowsEvaluated: number;
  rowsSkipped: number;
  evaluatedBy: string;
  evaluatedAt: string;
  notes: string;
}

/* ITSM Step 10 — Laya prototype, evaluation-only (migration v12).  */
/* Reconciled from rust/src/itsm_step10.rs (engine is the authority): */
/* - The runtime is `not-configured` until the OPEN-9-1 crate        */
/*   approval lands: no `ort` / `laya-onnx` / tokenizer crate, no    */
/*   ONNX Runtime binary, no checkpoint artifact loaded. A run       */
/*   against `laya-onnx` / `onnx-local` is recorded as `blocked`     */
/*   with the ordered load checklist; metrics stay null, never       */
/*   invented.                                                        */
/* - Checkpoints are identity records only (checkpoint id, repo      */
/*   revision, licence, pinned opset 18, source URL, artifact        */
/*   SHA-256 — null until hash-verified, never "verified" — export   */
/*   provenance). Only Apache 2.0 + opset 18 are accepted.            */
/* - Prototype runs report on held-out datasets only; `change.risk`  */
/*   is refused (gated, S-14). A `rules` run computes real metrics   */
/*   plus calibration analysis (duplicate score bins + ECE-style     */
/*   error; classification is `not-applicable` — the rules provider  */
/*   carries no confidence) and abstention analysis, and the margin  */
/*   against the latest Step 9 rules evaluation for the same use     */
/*   case + dataset (null when none exists yet).                      */
/* - Evaluation-only: Laya production wiring needs a second explicit */
/*   approval after prototype evaluation (standing gate 2026-12-01). */
/*   The rules provider stays active; no cloud inference path.       */
/* ------------------------------------------------------------------ */

/** One registered prototype checkpoint identity (`intel.prototype.checkpoint.*`). `sha256` is null until a real artifact is hash-verified. */
export interface IntelPrototypeCheckpoint {
  id: string;
  checkpointId: string;
  revision: string | null;
  licence: string;
  opset: number;
  sourceUrl: string;
  sha256: string | null;
  artifactSizeBytes: number | null;
  exportProvenance: Record<string, unknown>;
  status: "proposed" | string;
  registeredBy: string;
  registeredAt: string;
  notes: string;
}

/** Register a prototype checkpoint identity (`intel.prototype.checkpoint.register`). */
export interface IntelPrototypeCheckpointRegisterRequest {
  sessionId: string;
  checkpointId: string;
  revision?: string;
  licence: string;
  opset?: number;
  sourceUrl: string;
  sha256?: string;
  artifactSizeBytes?: number;
  exportProvenance?: Record<string, unknown>;
  notes?: string;
}

/** One prototype harness run (`intel.prototype.run.*`). `metrics` / `calibration` / `abstention` are null on a `blocked` run; `passed` is null there too. */
export interface IntelPrototypeRun {
  id: string;
  runId: string;
  useCase: string;
  providerId: string;
  checkpointId: string | null;
  datasetId: string;
  datasetVersion: number;
  harnessVersion: string;
  status: "completed" | "blocked" | "failed" | string;
  blockedReason: string | null;
  metrics: Record<string, unknown> | null;
  calibration: Record<string, unknown> | null;
  abstention: Record<string, unknown> | null;
  baselineMetrics: Record<string, unknown> | null;
  baselineMargin: number | null;
  thresholds: Record<string, number>;
  passed: boolean | null;
  rowsEvaluated: number;
  rowsSkipped: number;
  evaluatedBy: string;
  evaluatedAt: string;
  notes: string;
}

/** Prototype harness status (`intel.prototype.status`). */
export interface IntelPrototypeStatus {
  harnessVersion: string;
  evaluationOnly: boolean;
  activeProvider: string;
  runtime: {
    provider: string;
    state: string;
    blockedReason: string;
    missingCrates: string[];
    loadChecklist: Record<string, unknown>;
  };
  checkpoint: IntelPrototypeCheckpoint | null;
  recommendedCheckpoint: string;
  counts: { checkpoints: number; runs: number; completedRuns: number; blockedRuns: number };
  productionWiring: { allowed: boolean; note: string };
  cloudInference: { allowed: boolean; note: string };
}

/** Stored per-use-case thresholds (`intel.usecase.thresholds.*`, Step 12). `thresholds` is the use-case row's stored JSON: the source of truth evaluation, comparison and the rules provider read. */
export interface IntelUseCaseThresholds {
  useCase: string;
  decisionType: string;
  providerId: string | null;
  status: string;
  schemaVersion: number;
  thresholds: Record<string, number>;
  gateReason: string;
  previousThresholds?: Record<string, number | null>;
  updatedBy?: string;
  updatedAt?: string;
}

/** One use case's feedback aggregates (`intel.feedback.summary`, Step 12). `acceptanceRate` is null until feedback exists; `recommendation` is advisory text only — the report changes nothing. */
export interface IntelFeedbackSummaryUseCase {
  useCase: string;
  decisions: number;
  feedback: number;
  accepted: number;
  edited: number;
  rejected: number;
  acceptanceRate: number | null;
  awaitingReview: number;
  topCorrectionReasons: { reason: string; count: number }[];
  lastEvaluationAt: string | null;
  newFeedbackSinceLastEvaluation: number;
  recommendation: string;
}

/** Feedback aggregates (`intel.feedback.summary`, Step 12). */
export interface IntelFeedbackSummary {
  perUseCase: IntelFeedbackSummaryUseCase[];
  perModel: { modelId: string; version: string; useCase: string; feedback: number; accepted: number; edited: number; rejected: number }[];
  totalFeedback: number;
  note: string;
}

/** One provider's entry in a model comparison (`intel.compare.*`, Step 12). `metrics` / `headlineF1` / `passed` / `marginVsBaseline` are null on a `blocked` entry — a blocked provider was not evaluated, never faked. */
export interface IntelComparisonProviderResult {
  providerId: string;
  status: "completed" | "blocked" | string;
  metrics: Record<string, unknown> | null;
  headlineF1: number | null;
  passed: boolean | null;
  marginVsBaseline: number | null;
  rowsEvaluated: number;
  rowsSkipped: number;
  blockedReason: string | null;
  marginNote?: string;
}

/** One model-comparison run (`intel.compare.*`, Step 12). The rules baseline margin is 0 by construction (Step 9). */
export interface IntelComparison {
  comparisonId: string;
  useCase: string;
  datasetId: string;
  datasetVersion: number;
  harnessVersion: string;
  thresholds: Record<string, number>;
  results: { providers: IntelComparisonProviderResult[] };
  baselineProvider: string;
  evaluatedBy: string;
  evaluatedAt: string;
  notes: string;
}

/** One calibration fit (`intel.calibration.*`, Step 12). `temperature` / `eceBefore` / `eceAfter` are null unless `status` is `fitted`; `blockedReason` is set only when `status` is `blocked`. A fitted temperature is a recorded analysis artifact — it is NOT applied to live decisions. */
export interface IntelCalibration {
  calibrationId: string;
  useCase: string;
  providerId: string;
  datasetId: string;
  datasetVersion: number;
  method: string;
  status: "fitted" | "not-applicable" | "blocked" | "insufficient_data" | string;
  temperature: number | null;
  eceBefore: number | null;
  eceAfter: number | null;
  bins: { bin: string; n: number; meanScore: number | null; observedPrecision: number | null }[];
  blockedReason: string | null;
  rowsEvaluated: number;
  rowsSkipped: number;
  fittedBy: string;
  fittedAt: string;
  notes: string;
}

/** One change-risk gate condition (`intel.changerisk.gate*`, Step 12). */
export interface IntelGateCondition {
  id: string;
  label: string;
  met: boolean;
  detail: string;
}

/** One change-risk gate verdict (`intel.changerisk.gate*`, Step 12). `verdict` is `refused` unless every condition is met; recording a `met` verdict does not itself un-gate the use case. */
export interface IntelGateVerdict {
  verdictId: string;
  useCase: string;
  verdict: "refused" | "met" | string;
  conditions: IntelGateCondition[];
  evidence: Record<string, unknown>;
  evaluatedBy: string;
  evaluatedAt: string;
  notes: string;
}

// ---------------------------------------------------------------------------
// ITSM Step 14 — workflow engine foundation (migration v16,
// rust/src/workflow.rs; verified by scripts/step14-verify.mjs).
// Shapes are the engine's camelCase JSON exactly as
// `definition_json` / `instance_json` / `step_json` emit them.
// `state` is the instance's raw `state_json` (input, triggerEvent,
// delegation, uncertainSteps). No field here is invented: a step's
// `errorCode` is the engine's refusal code (e.g.
// `RELAY_NOT_IMPLEMENTED`), never a UI guess.
// ---------------------------------------------------------------------------

/** One step as declared in a workflow definition. `params` is the
 *  step's raw JSON params object. `actionVersion` is the pinned
 *  catalogue action version (canonical `molecule-flow/1`
 *  definitions only; legacy steps omit it). */
/** Qapp (#31): versioned pure-Python analysis definition.
 *  Published versions are immutable; output is propose-only data. */
export interface QappInventoryRead { kind?: string; fields: string[]; limit?: number }
export interface QappVersionInput {
  source: string;
  inputSchema?: Record<string, unknown>;
  outputSchema?: Record<string, unknown>;
  inventoryReads?: QappInventoryRead[];
  outputKind?: "analysis" | "proposedChangeSet";
  timeoutSeconds?: number;
  changeNote?: string;
}
export interface QappDefinition {
  id: string; slug: string; name: string; description: string; owner: string;
  lifecycle: "draft" | "published" | "deprecated"; currentVersion: number;
  createdAt: string; updatedAt: string;
}
export interface QappVersion {
  definitionId: string; version: number; source: string; sourceSha256: string;
  inputSchema: Record<string, unknown>; outputSchema: Record<string, unknown>;
  inventoryReads: QappInventoryRead[]; outputKind: "analysis" | "proposedChangeSet";
  timeoutSeconds: number; author: string; publishedAt: string | null;
  changeNote: string; createdAt: string;
}
export interface QappDefinitionDetail extends QappDefinition { versions: QappVersion[] }
export interface QappRun {
  id: string; definitionId: string; version: number; sourceSha256: string;
  inputSha256: string; inventorySnapshotSha256: string | null;
  output: unknown; status: "completed" | "failed";
  errorCode: string | null; errorMessage: string | null;
  actor: string; origin: string; workflowInstanceId: string | null;
  workflowStepKey: string | null; startedAt: string; finishedAt: string;
  durationMs: number;
}
export interface InventoryItem { id: string; kind: string; name: string; site: string | null; declared: Record<string, unknown>; observed: Record<string, unknown>; createdAt: string; updatedAt: string }
export interface WorkflowDefinitionStep {
  key: string;
  type: string;
  params: Record<string, unknown>;
  maxAttempts: number;
  actionVersion?: string;
  condition?: Record<string, unknown> | null;
  then?: WorkflowDefinitionStep[];
  else?: WorkflowDefinitionStep[];
  items?: unknown;
  count?: number;
  body?: WorkflowDefinitionStep[];
  branches?: Array<{ key: string; steps: WorkflowDefinitionStep[] }>;
  failFast?: boolean;
  name?: string;
  value?: unknown;
}

/** One workflow definition (latest version per id from
 *  `workflow.definition.list`; `workflow.definition.get` adds
 *  `versions`). `condition` is the trigger condition JSON, or null.
 *  `schemaVersion` is 0 for legacy definitions and 1 for canonical
 *  `molecule-flow/1` definitions; the `format` / `catalogueVersion`
 *  / `description` / `inputs` / `variables` / `outputs` /
 *  `authoredBy` fields are present only on canonical rows. */
export interface WorkflowDefinition {
  id: string;
  version: number;
  name: string;
  enabled: boolean;
  schemaVersion: number;
  format?: string;
  catalogueVersion?: number;
  description?: string;
  inputs?: Record<string, unknown>;
  variables?: Record<string, unknown>;
  outputs?: Record<string, unknown>;
  authoredBy?: string;
  triggerEventType: string;
  condition: Record<string, unknown> | null;
  steps: WorkflowDefinitionStep[];
  compensation: WorkflowDefinitionStep[];
  createdBy: string;
  createdAt: string;
  versions?: WorkflowDefinitionVersion[];
}

export interface WorkflowDefinitionVersion {
  version: number;
  enabled: boolean;
  createdBy: string;
  createdAt: string;
  schemaVersion: number;
}

/** The Rust-owned workflow catalogue (Automation Studio Phase 1,
 *  migration v24), as returned by `workflow.catalog.get`. The
 *  renderer consumes it and must never duplicate these lists. */
export interface WorkflowCatalogAction {
  type: string;
  version: string;
  versions: string[];
  displayName: string;
  category: string;
  description: string;
  inputSchema: Record<string, unknown>;
  outputSchema: Record<string, unknown>;
  requiredPermissions: string[];
  requiresDelegation: boolean;
  supported: boolean;
  supportNote: string | null;
  simulation: { supported: boolean; note: string };
}

export interface WorkflowCatalogNeverEntry {
  type: string;
  reason: string;
}

export interface WorkflowCatalogControlStep {
  type: string;
  displayName: string;
  description: string;
}

export interface WorkflowCatalogTriggerType {
  type: string;
  supported: boolean;
  description?: string;
  note?: string;
}

export interface WorkflowCatalogOperator {
  name: string;
  symbol: string;
  description: string;
}

export interface WorkflowCatalog {
  format: string;
  catalogueVersion: number;
  notes: string[];
  actions: WorkflowCatalogAction[];
  neverList: WorkflowCatalogNeverEntry[];
  controlSteps: WorkflowCatalogControlStep[];
  triggerTypes: WorkflowCatalogTriggerType[];
  expressionOperators: WorkflowCatalogOperator[];
  relayCapabilities: string[];
}

/** A delegation recorded on an instance at `workflow.start` time:
 *  a human executor authorizes the execution phase for one specific
 *  change until `expiresAt`. The relay step re-validates it at
 *  dispatch and fails closed when it is absent, mismatched,
 *  expired, or the executor is suspended/revoked or lacks either
 *  permission (OPEN-14-2: no delegate/rotate method exists yet). */
export interface WorkflowDelegation {
  executor: string;
  changeId: string;
  expiresAt: string;
}

/** One workflow instance. `state` is the raw instance state JSON
 *  (input, triggerEvent, delegation, uncertainSteps); `duplicate`
 *  is set only on an idempotent re-start. */
export interface WorkflowInstance {
  id: string;
  definitionId: string;
  definitionVersion: number;
  status: string;
  triggerEventId: string;
  correlationId: string | null;
  aggregateType: string | null;
  aggregateId: string | null;
  currentStep: string | null;
  startedBy: string;
  authorizedBy: string | null;
  createdAt: string;
  updatedAt: string;
  completedAt: string | null;
  state: Record<string, unknown>;
  duplicate?: boolean;
}

/** One workflow step row (from `workflow.describe`). `status` is
 *  one of pending / running / waiting / completed / failed /
 *  skipped / state-check; `errorCode` is the engine's refusal code. */
export interface WorkflowStepRow {
  id: string;
  instanceId: string;
  stepKey: string;
  status: string;
  attempt: number;
  maxAttempts: number;
  nextAttemptAt: string | null;
  idempotencyKey: string | null;
  lockedBy: string | null;
  leaseExpiresAt: string | null;
  inputRef: string | null;
  outputRef: string | null;
  errorCode: string | null;
}

export interface WorkflowTimer {
  id: string;
  fireAt: string;
  purpose: string;
  fired: boolean;
}

export interface WorkflowSignal {
  id: number;
  name: string;
  payload: Record<string, unknown>;
  consumed: boolean;
  createdAt: string;
}

/** `workflow.describe`: instance + pinned definition + steps +
 *  timers + signals. */
export interface WorkflowInstanceDetail extends WorkflowInstance {
  definition: WorkflowDefinition;
  steps: WorkflowStepRow[];
  timers: WorkflowTimer[];
  signals: WorkflowSignal[];
}

/** `workflow.processTimers` result. */
export interface WorkflowProcessTimersResult {
  fired: string[];
  firedCount: number;
}

// ---------------------------------------------------------------------------
// ITSM Step 16 — local Relay (migration v18; Relay Design §6).
// Shapes below are the Step 16 method contract as briefed to the
// engine worker. Result shapes marked GIVEN come from the Step 16
// brief verbatim (relay.health / relay.job.submit / relay.job.list /
// relay.job.get / relay.evidence.get / relay.evidence.getChunk);
// the rest are the brief's stated fields plus the minimal
// surrounding fields a list/detail page needs, and MUST be adapted
// to the engine's actual shape if it differs — never by inventing
// data in the UI. The engine is the authority; this file must
// match it exactly once it lands.
// ---------------------------------------------------------------------------

/** `relay.health` result (GIVEN shape). `runtime.state` is one of
 *  `bundled` / `provisioning` / `relay-runtime-not-installed` /
 *  `degraded` (Packaging doc §3): `relay-runtime-not-installed`
 *  means no Python runtime is available and no job can run — the
 *  UI reports it honestly, never as a green health. */
export interface RelayHealth {
  worker: { state: string; pid?: number | null; version?: string | null };
  runtime: { state: string; pythonPath?: string | null; venvReady?: boolean };
  jobs: { active: number; total: number };
  /** Stale/duplicate/late worker results ignored by dispatchId
   *  matching (issue #16, §6.3). */
  staleResultsIgnored?: number;
}

/** One Relay job row (GIVEN shape for `relay.job.submit`).
 *  `id` is the row id; `jobId` is the job's public id. */
export interface RelayJob {
  id: string;
  jobId: string;
  capability: string;
  state: string;
  targetCiId: string;
  endpointId?: string | null;
  groupId?: string | null;
  changeId?: string | null;
  idempotencyKey: string;
  failureKind?: string | null;
  failureCode?: string | null;
  /** Job-level envelope rejection (issue #16, §3.6): present
   *  only when the job failed via a worker rejection — the
   *  engine-composed safe message + fixed check id. Null
   *  otherwise. */
  rejection?: {
    reasonKey: string;
    stage: string;
    checkId: string;
    failureCode: string;
    offendingField?: string | null;
    message: string;
    redispatched?: boolean;
  } | null;
  createdAt: string;
  updatedAt?: string | null;
  completedAt?: string | null;
}

/** `relay.job.list` result (GIVEN shape). */
export interface RelayJobListResponse {
  jobs: RelayJob[];
  total: number;
}

/** One per-target result inside `relay.job.get` (GIVEN shape).
 *  `timing` fields are optional: the engine may report only the
 *  fields it records. */
export interface RelayJobTarget {
  ciId: string;
  status: string;
  failureKind?: string | null;
  failureCode?: string | null;
  evidenceRefs: string[];
  timing?: {
    startedAt?: string | null;
    completedAt?: string | null;
    durationMs?: number | null;
  } | null;
  summary?: string | null;
  /** Per-target rejection details (issue #16, §5.2): present
   *  only when the target was rejected — {stage, checkId,
   *  reasonKey, offendingField}, engine-constructed. */
  details?: {
    stage?: string;
    checkId?: string;
    reasonKey?: string;
    offendingField?: string | null;
  } | null;
}

/** One lifecycle event inside `relay.job.get` (GIVEN shape:
 *  `events: [...]`). `type` / `at` are tolerated aliases for
 *  `eventType` / `createdAt` — the engine's exact field names
 *  are confirmed when it lands; the UI renders whichever is
 *  present and never invents an event. */
export interface RelayJobEvent {
  eventType?: string;
  type?: string;
  createdAt?: string;
  at?: string;
  detail?: Record<string, unknown> | null;
}

/** `relay.job.get` result (GIVEN shape). */
export interface RelayJobDetail {
  job: RelayJob;
  targets: RelayJobTarget[];
  events: RelayJobEvent[];
}

/** One Relay group. `rolloutStage` is one of `canary` / `site` /
 *  `region`; `labOnly` marks a lab-only group (Step 16 jobs run
 *  against lab targets only). */
export interface RelayGroup {
  id: string;
  name: string;
  rolloutStage: string;
  labOnly: boolean;
  state?: string;
  memberCount?: number;
  memberNodeIds?: string[];
  createdAt?: string;
  updatedAt?: string;
}

/** One Relay node. `lastHeartbeat` is null when the node has
 *  never checked in. */
export interface RelayNode {
  id: string;
  name?: string;
  state: string;
  groupId?: string | null;
  lastHeartbeat?: string | null;
  version?: string | null;
  capabilities?: string[];
  createdAt?: string;
}

/** One trusted host key. Trusting is type-to-confirm in the UI;
 *  the fingerprint is shown, never hidden. */
export interface RelayHostKey {
  id: string;
  host: string;
  fingerprint: string;
  algorithm?: string;
  trustedBy?: string | null;
  trustedAt?: string;
  endpointId?: string | null;
  state?: string;
}

/** One evidence record (GIVEN shape for `relay.evidence.get`).
 *  `content` is the text for artifacts ≤ 512 KiB and null when
 *  `requiresChunked` is true — the UI then fetches chunks via
 *  `relay.evidence.getChunk`. `redacted` means the artifact was
 *  redacted at store time: the UI shows it as redacted and never
 *  renders raw secret material. */
export interface RelayEvidence {
  id: string;
  sha256: string;
  kind: string;
  recordType: string;
  recordId: string;
  sizeBytes: number;
  content: string | null;
  requiresChunked: boolean;
  redacted?: boolean;
  createdAt?: string;
}

/** `relay.evidence.list` result — mirrors the `relay.job.list`
 *  `{ jobs, total }` shape. */
export interface RelayEvidenceListResponse {
  evidence: RelayEvidence[];
  total: number;
}

/** One evidence chunk (GIVEN shape). `base64` is the chunk bytes
 *  base64-encoded; the UI decodes sequentially from `offset`. */
export interface RelayEvidenceChunk {
  evidenceId: string;
  offset: number;
  length: number;
  base64: string;
}

/** One Relay endpoint (device connection record). */
export interface RelayEndpoint {
  id: string; ciId: string; kind: string; address: string; host?: string;
  port?: number | null; transport?: string; tlsVerify?: boolean; isPrimary?: boolean;
  state?: string; createdAt?: string;
}

/** Platform facts recorded for a CI. */
export interface RelayPlatformFacts {
  ciId: string;
  platform?: string | null;
  facts: Record<string, unknown>;
  updatedAt?: string;
}

/** A credential reference bound to a CI. The reference names the
 *  secret; the value is never returned to the renderer. */
export interface RelayCredentialRef {
  id: string;
  ciId: string;
  endpointId?: string | null;
  kind?: string; privilege?: string;
  credentialRef: string;
  state?: string;
  createdAt?: string;
  revokedAt?: string | null;
}

/** Baseline comparison result for a CI. `eligible` is true when
 *  the chosen baseline passed the eligibility check (Step 17
 *  release FIX 3: a failed or incomplete inventory never qualifies).
 */
export interface RelayBaselineComparison {
  ciId: string;
  baselineId?: string | null;
  eligible: boolean;
  matches: boolean;
  comparedAt?: string;
  differences: Array<Record<string, unknown>>;
}

/** One platform capability entry. */
export interface RelayPlatformCapability {
  platform: string;
  capability: string;
  supported: boolean;
  updatedAt?: string;
}

// ---------------------------------------------------------------------------
// ITSM Step 17 — pre/post checks + TextFSM templates
// (MOLECULE_ITSM_STEP17_CHECKS_DESIGN.md §§2–3, 7–8, 11).
// Shapes are the Step 17 brief's contract as given to the engine
// worker. Optional fields are tolerated where the engine's exact
// field names are confirmed when it lands; the UI renders
// whichever is present and never invents a pack, run or template.
// ---------------------------------------------------------------------------

/** Pack / template lifecycle status (design §2.1, §8.4). A
 *  published version is immutable; retire only stops new
 *  attachments — already-approved changes keep running it. */
export type CheckPackStatus = "draft" | "published" | "retired";

/** Severity (`on_fail`, design §2.3). `block` fails the phase,
 *  `warn` is recorded and never blocks, `halt` is post-checks
 *  only and halts the change in `verification failed`. */
export type CheckSeverity = "block" | "warn" | "halt";

/** Check result status (design §3.4). `unevaluated` is the
 *  fourth status: the check could not be judged — never a pass,
 *  never a fail. */
export type CheckResultStatus = "pass" | "fail" | "skip" | "unevaluated";

/** Check phase: `pre` runs at change creation and immediately
 *  before apply; `post` / `soak` are `verify.run` (Step 18). */
export type CheckPhase = "pre" | "post" | "soak" | "test";
export type CheckVerifyMode = "change-linked" | "device-health";
export type CheckDimension = "configuration" | "operational";
export type CheckDimensionState = "pass" | "fail" | "unevaluated" | "not-applicable" | "not_applicable";
export type CheckRollbackState = "offered" | "authorized" | "executing" | "executed" | "verified" | "failed" | "not-required" | "not_required";
export type CheckRestoreOutcome = "fully-restored" | "partially-restored" | "not-restored" | "fully_restored" | "partially_restored" | "not_restored";

/** Phase verdict. `unevaluated` means at least one check could
 *  not be judged; `all_pass` treats it as not-ok. */
export type CheckVerdict = "pass" | "fail" | "unevaluated";

/** Declared parameter types (design §8.2). Parameters never
 *  carry secrets: a parameter may name a credential by
 *  reference, never a secret value. */
export type CheckParameterType = "ip" | "number" | "cidr" | "string" | "enum" | "boolean";

export interface CheckParameter {
  name: string;
  type: CheckParameterType;
  required?: boolean;
  description?: string;
  enumValues?: string[];
  default?: unknown;
}

/** One check spec (design §2.1). `collect` names a capability,
 *  never a raw command string. `parse` is `raw` (default) or
 *  `textfsm:<name>`; the engine resolves the effective template
 *  at job time (device > group > global > built-in). `row` /
 *  `no_row` expectations require `parse: textfsm`. `assert` is
 *  the fact-assertion / output-matcher form (design §3.1);
 *  `test` + `field` / `where` / `expect` / `op` / `value` is
 *  the structured form (design §3.2). */
export interface CheckSpec {
  name: string;
  description?: string;
  collect: string;
  parse?: string;
  assert?: string;
  test?: string;
  field?: string;
  where?: Record<string, string>;
  row?: Record<string, unknown>;
  expect?: unknown;
  op?: string;
  value?: unknown;
  min?: number;
  max?: number;
  on_fail: CheckSeverity;
  on_missing?: "skip" | "fail";
  wait_up_to?: number;
  timeout?: number;
  sensitive?: boolean;
  /** D-V14 dimension; absent = engine/pack classification. */
  dimension?: CheckDimension;
}

/** One immutable pack version (design §11 `check_pack_versions`).
 *  `parameters_json` / `pre_json` / `post_json` arrive as parsed
 *  arrays; `source_yaml` is the YAML as written, stored with the
 *  version so the editor starts from the real file. */
export interface CheckPackVersion {
  id: string;
  packId: string;
  version: number;
  parameters: CheckParameter[];
  pre: CheckSpec[];
  post: CheckSpec[];
  sourceYaml?: string | null;
  status: CheckPackStatus;
  createdBy?: string | null;
  createdAt?: string;
}

/** A check pack (design §11 `check_packs`): the unit of
 *  authoring, testing, publishing and versioning. A change
 *  references a pack version, never "the latest". */
export interface CheckPack {
  id: string;
  name: string;
  changeType: string;
  platform: string;
  currentVersion: number;
  status?: CheckPackStatus;
  createdBy?: string | null;
  createdAt?: string;
  /** The current version, when the engine embeds it. */
  current?: CheckPackVersion | null;
  versions?: CheckPackVersion[];
}

/** One check verdict inside a run (design §3.4, §6.4).
 *  `expected` / `observed` are the judged values; `reason` is
 *  the machine-readable unevaluated reason (`no_template`,
 *  `parse_failed`, `collection_failed`,
 *  `template_hash_mismatch`) when the status is `unevaluated`. */
export interface CheckDiffRow {
  key?: string;
  change?: "added" | "removed" | "changed" | string;
  kind?: string;
  field?: string;
  pre?: unknown;
  post?: unknown;
  before?: unknown;
  after?: unknown;
  row?: Record<string, unknown>;
  fields?: Array<{ field: string; pre?: unknown; post?: unknown; before?: unknown; after?: unknown }>;
}
export interface CheckCompareDiff {
  parsed?: CheckDiffRow[] | { added?: unknown[]; removed?: unknown[]; changed?: unknown[]; rows?: CheckDiffRow[] };
  parsedRows?: CheckDiffRow[];
  rowsAdded?: unknown[];
  rowsRemoved?: unknown[];
  rowsChanged?: unknown[];
  raw?: string | null;
  rawDiff?: string | null;
  rawUnavailableReason?: string | null;
  rawComparisonUnavailable?: boolean;
  sensitive?: boolean;
}
export interface CheckResult {
  checkName: string;
  status: CheckResultStatus;
  reason?: string | null;
  expected?: unknown;
  observed?: unknown;
  evidenceIds?: string[];
  durationMs?: number | null;
  dimension?: CheckDimension | string | null;
  targetCiId?: string | null;
  soakDueAt?: string | null;
  soakState?: string | null;
  soakRunId?: string | null;
  mandatory?: boolean;
  diff?: CheckCompareDiff | null;
  parsedDiff?: CheckCompareDiff["parsed"];
  rawDiff?: string | null;
  rawUnavailableReason?: string | null;
  parseDebug?: unknown;
  debug?: unknown;
}

export interface CheckRollbackDevice {
  ciId?: string;
  id?: string;
  name?: string;
  targetCiId?: string;
  outcome?: string;
  state?: string;
  message?: string | null;
}
export interface CheckRollbackInfo {
  state?: CheckRollbackState | string | null;
  status?: string | null;
  lifecycle?: string | null;
  offeredAt?: string | null;
  authorizedAt?: string | null;
  executedAt?: string | null;
  verifiedAt?: string | null;
  outcome?: CheckRestoreOutcome | string | null;
  restoreOutcome?: CheckRestoreOutcome | string | null;
  devices?: CheckRollbackDevice[];
  targetCiIds?: string[];
  message?: string | null;
}
export interface CheckRollbackResult extends CheckRollbackInfo {
  changeId?: string;
  runId?: string;
  verdict?: CheckVerdict | string;
}

/** One phase run. Verify fields are optional/tolerant: older
 *  pre/test runs omit them, and the UI must never invent a final
 *  verdict, dimension, soak, or rollback state the engine did
 *  not return. Snake-case aliases are tolerated at render time. */
export interface CheckRun {
  runId: string;
  id?: string;
  changeId?: string | null;
  packId: string;
  packVersion: number;
  phase: CheckPhase;
  targetCiId?: string | null;
  targetCiIds?: string[];
  verdict: CheckVerdict;
  state?: string;
  results: CheckResult[];
  startedAt?: string;
  finishedAt?: string | null;
  message?: string | null;
  mode?: CheckVerifyMode | string | null;
  parentRunId?: string | null;
  preRunId?: string | null;
  immediateVerdict?: CheckVerdict | string | null;
  immediateRunId?: string | null;
  finalVerdict?: CheckVerdict | string | null;
  finalRunId?: string | null;
  verificationFailureReason?: string | { kind?: string; code?: string; message?: string } | null;
  failureReason?: string | { kind?: string; code?: string; message?: string } | null;
  dimensions?: Partial<Record<CheckDimension, CheckDimensionState | string>> | Array<{ dimension: string; state?: string; verdict?: string; applicable?: boolean }> | null;
  configurationVerdict?: string | null;
  operationalVerdict?: string | null;
  pendingSoaks?: Array<{ checkName?: string; dueAt?: string | null; soakDueAt?: string | null; state?: string; mandatory?: boolean; targetCiId?: string }>;
  soakState?: string | null;
  rollback?: CheckRollbackInfo | null;
  rollbackState?: string | null;
  restoreOutcome?: CheckRestoreOutcome | string | null;
  devices?: CheckRollbackDevice[];
  diff?: CheckCompareDiff | null;
}

/** `checks.pack.test` result: the draft pack run read-only
 *  against a lab CI, per check expected vs observed. */
export interface CheckPackTestResult {
  packId: string;
  version: number;
  targetCiId: string;
  verdict: CheckVerdict;
  results: CheckResult[];
  message?: string | null;
  runId?: string;
  phase?: string;
  publishGate?: { satisfied?: boolean; blockedBy?: string[]; message?: string } | null;
  parseDebug?: unknown;
}

/** Template scope (design §7.3). Resolution order at job
 *  time: device > group > global > built-in. */
export type TextFsmTemplateScope = "device" | "group" | "global" | "builtin";

/** Template version status — same lifecycle as packs. */
export type TextFsmTemplateStatus = "draft" | "published" | "retired";

/** One immutable template version (design §11
 *  `textfsm_template_versions`). `body_sha256` is the
 *  envelope hash (§7.5); `base_builtin_version` is the
 *  built-in version the override was written against (§7.8). */
export interface TextFsmTemplateVersion {
  id: string;
  templateId: string;
  version: number;
  body: string;
  bodySha256?: string;
  baseBuiltinVersion?: number | null;
  staleFlag?: boolean;
  status: TextFsmTemplateStatus;
  createdBy?: string | null;
  createdAt?: string;
}

/** A TextFSM template (design §11 `textfsm_templates`).
 *  `staleFlag` means "built-in updated — re-test" (§7.8): the
 *  override keeps working, with `baseBuiltinVersion` (what it
 *  was written against) and `builtinVersion` (the current
 *  built-in) both shown. `body` / `values` are present when the
 *  engine returns the current version's body and its Value
 *  field list — the row-key auto-fill source for check packs. */
export interface TextFsmTemplate {
  id: string;
  name: string;
  platform: string;
  command: string;
  scope: TextFsmTemplateScope;
  scopeId?: string | null;
  currentVersion: number;
  status?: TextFsmTemplateStatus;
  baseBuiltinVersion?: number | null;
  builtinVersion?: number | null;
  staleFlag?: boolean;
  body?: string | null;
  values?: string[];
  createdBy?: string | null;
  createdAt?: string;
  current?: TextFsmTemplateVersion | null;
  versions?: TextFsmTemplateVersion[];
}

/** `textfsm.template.validate` result. `values` is the Value
 *  field list — the auto-fill source for row keys in the pack
 *  editor. */
export interface TextFsmValidateResult {
  valid: boolean;
  errors: string[];
  values: string[];
}

/** `textfsm.template.testParse` result (mirrors VireoNet POST
 *  /textfsm/parse). `source` is which template resolved
 *  (`user` | `ntc` | `inline` | the scope that won); `error`
 *  carries the parse failure when `ok` is false. */
export interface TextFsmParseResult {
  ok: boolean;
  rows: Record<string, unknown>[];
  headers: string[];
  template: string;
  source: string;
  platform?: string;
  error?: string | null;
}

/** One command's template coverage at one scope (design
 *  §7.7): which template wins there, if any. */
export interface TextFsmCoverageScope {
  templateId?: string;
  name?: string;
  version?: number;
}

/** One command in `textfsm.coverage`: which scopes have a
 *  template and which checks use it. A command with no
 *  template at any scope is a gap — listed, never hidden. */
export interface TextFsmCoverageCommand {
  command: string;
  device?: TextFsmCoverageScope | null;
  group?: TextFsmCoverageScope | null;
  global?: TextFsmCoverageScope | null;
  builtin?: TextFsmCoverageScope | null;
  hasTemplate: boolean;
  checks: Array<{ packId: string; packName?: string; checkName: string }>;
}

/** `textfsm.coverage` result: per platform, commands used by
 *  check packs with template coverage at each scope. */
export interface TextFsmCoverage {
  platform: string;
  commands: TextFsmCoverageCommand[];
}

export interface OutboxRetryResult {
  eventId: string;
  retried: boolean;
  status: "pending";
}

export interface OutboxDiscardResult {
  eventId: string;
  discarded: boolean;
  status: "dead_letter";
}

export interface OutboxReplayResult {
  replayed: string[];
  replayedCount: number;
  note: string;
}

/**
 * ITSM Step 3 — native change management (docs/itsm/
 * MOLECULE_ITSM_CHANGE_MANAGEMENT.md §§1–9; permission matrix §3.2;
 * SoD note). All methods are additive under apiVersion "1".
 *
 * ENGINE-VERIFIED SHAPES (Track B, 2026-12-01 — reconciled against
 * rust/src/itsm.rs as landed by Track A, commits e854df0 + f30a282).
 * Every field below mirrors `change_json` / `load_approval` /
 * `TemplateRow::json` / the handler params in the engine; the
 * engine is the authority and this file must match it exactly.
 *
 * - Numbering `CHG-000001`, sequential, never reused; optimistic
 *   concurrency via `version` (starts at 1), CONFLICT on stale
 *   version — `version` is REQUIRED by update / transition /
 *   requestApproval / schedule / close / cancel / delete, and NOT
 *   checked by the other mutating methods (precheck, backup,
 *   dry-run, execute, recordExecution, rollback, verify, comments,
 *   links, attachments, custom fields, revoke).
 * - Four states stay separate and are never collapsed into one
 *   "status": `lifecycleState`, `approvalState`, `executionState`,
 *   `verificationState`, plus `rollbackState` (incl. `not-supported`
 *   where rollback is unavailable — never `completed` without a
 *   rollback having run). Execution states include the precheck
 *   states (`precheck-in-progress` / `precheck-passed` /
 *   `precheck-failed`); there is no `in-progress` execution state
 *   and no `not-applicable` execution/verification state.
 * - Approval / execution / verification methods return the updated
 *   `Change`, with the latest approval instance embedded as
 *   `approval` (no separate getApproval method exists). The
 *   approval policy is an inline object (`approvalPolicy`), never
 *   a policy id: `{ type: single|sequential|parallel,
 *   deciders|steps, expiryMinutes?, allowsRetrospective? }`;
 *   `quorum` is refused by the engine (SoD R7 deferred).
 *   `requestApproval` moves draft → pending-approval and returns
 *   the change; `decideApproval` drives pending → approved /
 *   rejected (or advances a sequential step, or records a
 *   delegation via `delegateTo`) and returns the change.
 * - `transition` covers ONLY: executed → in-execution (rework,
 *   requires `reason`), failed → draft (re-plan, requires
 *   `reason`), approved → scheduled (delegates to the schedule
 *   rules), verified → closed (delegates to the close rules), any
 *   non-terminal → cancelled (delegates to the cancel rules), and
 *   draft → pending-approval as a no-op confirmation. Everything
 *   else is illegal — scheduled → in-execution, in-execution →
 *   executed/failed and executed → verified go through `execute` /
 *   `recordExecution` / `verify` instead.
 * - Execution gate (engine §6.1, checked at execute time): the
 *   executor needs BOTH `itsm.change:execute` AND
 *   `aaa.apply:request`; the approval must still be valid; the
 *   scheduled window must be open (unless `unscheduled`); no
 *   conflicts may be open at the gate; a dry-run must have passed
 *   (or been recorded not-supported) where any step supports it;
 *   a backup must be recorded where any step supports it; a
 *   failed / in-progress precheck blocks execution. Emergency
 *   retrospective execution needs `allowsRetrospective: true` on
 *   the policy plus `retrospectiveReason`; without it the engine
 *   still executes but records a `policyViolation` (never
 *   pretends the change was approved).
 * - `dryRun` / `startPrecheck` / `completePrecheck` /
 *   `recordBackup` / `recordExecution` record their reports on
 *   the change (`dryRunResult`, `checks` with kind `precheck`,
 *   `backupRef`, `executionLog`) and return the updated record.
 *   Precheck checks are started with `startPrecheck` (`checks:
 *   [{name, required?}]`) and completed with `completePrecheck`
 *   (`results: [{name, result, evidence?}]`); verification checks
 *   are recorded with `verify` (`checks: [{name, result,
 *   evidence?, reason?}]` — a `not-applicable` check requires a
 *   reason). `recordExecution` takes `steps: [{position, outcome,
 *   detail?, failureKind?}]` and only the executor who started
 *   the execution may record outcomes; any failed step moves the
 *   change to `failed`.
 * - Links are generic (`ChangeLink`): targetType incident /
 *   problem / request / ci, targetId is the id or number the
 *   caller supplied (no `targetNumber` field exists). Problems
 *   are Step 4, so a problem reference is stored unresolved — the
 *   UI labels it as such and never renders a fake problem. The
 *   `fixed-by-change` link created by `createFromIncident` is
 *   provenance and cannot be removed.
 * - `configurationItemIds` are free-text CI references in Step 3
 *   (no CMDB until Step 4); the engine validates format only.
 * - Conflicts live in `checkConflicts` / `listCalendar` results,
 *   NOT on the change record: kinds are `ci-overlap`,
 *   `maintenance-overlap`, `freeze-overlap` (blackout and freeze
 *   both map here), `calendar-overlap`, `approval-deadline`.
 *   Freeze/blackout overlap is a hard refusal at schedule time;
 *   other conflicts need `overrideConflicts=true` plus
 *   `overrideReason`.
 * - `listCalendar` returns `{ from, to, changes,
 *   maintenanceWindows, blackoutPeriods, freezePeriods,
 *   conflicts }`, not a flat entry list. `addCalendarEntry`
 *   (engine method 37, beyond the 33 contracted names) creates
 *   maintenance / blackout / freeze entries.
 * - Templates: `createTemplate` always creates a NEW template id
 *   at version 1 — there is no updateTemplate and no way to mint
 *   version 2 of an existing id, so the UI's "new version" is a
 *   duplicate-as-new-template. Steps are structured objects, not
 *   strings; `allowedCiScope` is an array; `allowedWindows` are
 *   `{start, end}` instants; there is no `updatedAt` /
 *   `preApprovedBy` / `preApprovedAt` on a template.
 * - Changes have NO assignee (no `assigneeId` /
 *   `assignmentGroup` anywhere in the engine, and `list` accepts
 *   no assignee filter). `origin` is engine-derived
 *   (standard-template / problem / standalone / incident) and is
 *   not an input to `create`.
 * - Attachments are metadata-only references (`externalRef`
 *   required); `listAttachments` lists them (added in Step 3
 *   verification — the Step 3 contract shipped write-only).
 * - `delete` soft-deletes and requires `version` + `reason`.
 */
export type ChangeType = "standard" | "normal" | "emergency";

/** Engine-derived origin (create passes "standalone"; the engine
 *  rewrites to "standard-template" for template instances and to
 *  "problem" for problem-driven creation; createFromIncident
 *  passes "incident"). Never an input to create. */
export type ChangeOrigin =
  | "incident"
  | "problem"
  | "request"
  | "standalone"
  | "standard-template";

/** Lifecycle (§4): draft → pending-approval → approved → scheduled →
 *  in-execution → executed → verified → closed; rejected / failed /
 *  cancelled as shown. Terminal: closed, cancelled, rejected. */
export type ChangeLifecycleState =
  | "draft"
  | "pending-approval"
  | "approved"
  | "scheduled"
  | "in-execution"
  | "executed"
  | "verified"
  | "closed"
  | "rejected"
  | "failed"
  | "cancelled";

export type ChangeApprovalState =
  | "not-required"
  | "pending"
  | "approved"
  | "rejected"
  | "expired"
  | "revoked"
  | "revalidation-required"
  | "retrospective-pending";

/** Engine execution states: precheck runs through its own states;
 *  there is no "in-progress" and no "not-applicable". */
export type ChangeExecutionState =
  | "not-executed"
  | "precheck-in-progress"
  | "precheck-passed"
  | "precheck-failed"
  | "in-execution"
  | "executed"
  | "failed";

/** Engine verification states: "not-verified" from creation; a
 *  failed verification sends the change back to in-execution with
 *  "verification-failed". No "not-applicable" state exists. */
export type ChangeVerificationState =
  | "not-verified"
  | "verified"
  | "verification-failed";

export type ChangeRiskLevel = "low" | "medium" | "high" | "critical";

/** `not-supported` is the honest value where rollback is unavailable
 *  (backout declared not-applicable) — the UI must never show a
 *  "Roll back" button for such a change. */
export type RollbackState =
  | "not-required"
  | "in-progress"
  | "completed"
  | "failed"
  | "not-supported";

export type ChangeApprovalPolicyType =
  | "single"
  | "sequential"
  | "parallel"
  | "pre-approved-template";

/** Inline approval policy object (engine `parse_policy`). `quorum`
 *  is refused. Sequential policies use `steps` (array of decider
 *  arrays, 1–10 steps); single/parallel use `deciders` (1–50).
 *  `expiryMinutes` defaults to 1440; `allowsRetrospective` gates
 *  the emergency retrospective path. */
/** A stored approval policy on a change record: the inline policy
 *  object, or the empty object when none was supplied (the engine's
 *  `change_json` emits `{}` for a missing policy). Request payloads
 *  still use `ChangeApprovalPolicy` with a required `type`. */
export type StoredChangeApprovalPolicy =
  | ChangeApprovalPolicy
  | Record<string, never>;

export interface ChangeApprovalPolicy {
  type: ChangeApprovalPolicyType;
  deciders?: string[];
  steps?: string[][];
  expiryMinutes?: number;
  allowsRetrospective?: boolean;
  materialFields?: string[];
  /** Pre-approved-template instances only (engine-recorded). */
  templateId?: string;
  templateVersion?: number;
  preApprovedBy?: string;
  approvalPolicyId?: string | null;
}

export interface ChangeApprovalDelegation {
  from: string;
  to: string;
  at: string;
}

export interface ChangeApprovalDecision {
  id: string;
  stepIndex: number;
  decider: string;
  decision: "approve" | "reject";
  reason: string;
  /** When the decision was recorded via a delegation. */
  delegatedFrom?: string | null;
  decidedAt: string;
}

export type ChangeApprovalInstanceState =
  | "pending"
  | "approved"
  | "rejected"
  | "expired"
  | "revoked"
  | "superseded"
  | "revalidation-required";

/** One approval instance for a change (engine `load_approval`).
 *  `deciders` is the CURRENT step's decider list; `decisions`
 *  holds every decision recorded so far. Standard changes
 *  instantiated from a pre-approved template carry a
 *  `pre-approved-template` instance so the audit trail shows why
 *  no human approved the instance. */
export interface ChangeApprovalInstance {
  id: string;
  changeId: string;
  policyType: ChangeApprovalPolicyType;
  policy: ChangeApprovalPolicy;
  state: ChangeApprovalInstanceState;
  currentStep: number;
  /** Usernames eligible to decide the current step. */
  deciders: string[];
  decisions: ChangeApprovalDecision[];
  delegations: ChangeApprovalDelegation[];
  expiresAt?: string | null;
  requestedBy: string;
  requestedAt: string;
  decidedAt?: string | null;
  decidedBy?: string | null;
  revokedBy?: string | null;
  revokedReason?: string | null;
  /** True for a pre-approved-template instance. */
  preApprovedTemplate: boolean;
  templateId?: string | null;
  templateVersion?: number | null;
  revalidationReason?: string | null;
  version: number;
  eligible?: boolean;
  blockReason?: string | null;
}

export type ChangeStepState = "pending" | "done" | "failed" | "skipped";

export interface ChangeStep {
  id: string;
  position: number;
  title: string;
  ciId?: string | null;
  action: string;
  expectedOutcome: string;
  state: ChangeStepState;
  dryRunSupported: boolean;
  backupSupported: boolean;
  lockoutRisk: boolean;
  detail: string;
}

/** A step as supplied at creation / in a template (engine
 *  `parse_steps`): title required; the rest default
 *  (dryRunSupported / backupSupported default true, lockoutRisk
 *  defaults false). At most 200 steps. */
export interface ChangeStepDraft {
  title: string;
  ciId?: string;
  action?: string;
  expectedOutcome?: string;
  dryRunSupported?: boolean;
  backupSupported?: boolean;
  lockoutRisk?: boolean;
}

export type ChangeCheckKind = "precheck" | "verification";

export type ChangeCheckResult =
  | "pending"
  | "passed"
  | "failed"
  | "not-applicable";

export interface ChangeCheck {
  id: string;
  kind: ChangeCheckKind;
  name: string;
  required: boolean;
  result: ChangeCheckResult;
  evidence: string;
  checkedBy?: string | null;
  checkedAt?: string | null;
}

export interface ChangeExecutionLogEntry {
  id: string;
  stepPosition?: number | null;
  stepTitle?: string | null;
  startedAt: string;
  finishedAt?: string | null;
  outcome: "success" | "failed" | "skipped-with-reason";
  failureKind?: string | null;
  detail: string;
  actor: string;
  createdAt: string;
}

export type ChangeFailureKind =
  | "connectivity"
  | "protocol-response"
  | "authentication"
  | "authorization"
  | "command-acceptance"
  | "resulting-state";

export interface ChangeDryRunResult {
  passed: boolean;
  notSupported: boolean;
  reasonCode?: string | null;
  reason?: string | null;
  /** Human-readable diff / preview of what would change. */
  diff?: string | null;
  runAt: string;
  runBy: string;
}

/** Recorded when an emergency change executes without approval
 *  and without a covering retrospective policy (engine §6.1). */
export interface ChangePolicyViolation {
  kind: string;
  reasonCode: string;
  recordedAt: string;
  recordedBy: string;
}

export type ChangeConflictKind =
  | "ci-overlap"
  | "maintenance-overlap"
  | "freeze-overlap"
  | "calendar-overlap"
  | "approval-deadline";

/** One stored open conflict (engine `store_conflicts` /
 *  `open_conflicts_of`). `otherNumber` is the other change's
 *  number for ci-overlap, or the calendar entry's name. */
export interface ChangeConflict {
  id: string;
  kind: ChangeConflictKind;
  otherType: string;
  otherId: string;
  otherNumber?: string | null;
  sharedCiIds: string[];
  overlapStart: string;
  overlapEnd: string;
  state: "open" | "overridden-with-reason";
}

export interface CheckChangeConflictsResponse {
  changeId: string;
  number: string;
  windowStart: string;
  windowEnd: string;
  conflicts: ChangeConflict[];
  /** True when a freeze/blackout overlap or any other conflict is
   *  present (the schedule gate treats freeze as a hard refusal). */
  blocked: boolean;
  checkedAt: string;
}

export type ChangeCalendarEntryKind = "maintenance" | "blackout" | "freeze";

export interface ChangeCalendarEntry {
  id: string;
  kind: ChangeCalendarEntryKind;
  name: string;
  ciScope: string[];
  start: string;
  end: string;
  timezone: string;
  owner: string;
  reason: string;
  active: boolean;
  createdBy: string;
  createdAt: string;
}

export interface ChangeCalendarResult {
  from: string;
  to: string;
  changes: Change[];
  maintenanceWindows: ChangeCalendarEntry[];
  blackoutPeriods: ChangeCalendarEntry[];
  freezePeriods: ChangeCalendarEntry[];
  conflicts: ChangeConflict[];
}

export type ChangeLinkTargetType = "incident" | "problem" | "request" | "ci";

export type ChangeLinkType =
  | "relates-to"
  | "fixed-by-change"
  | "caused-by"
  | "blocks"
  | "depends-on";

/** A link (engine `itsm_change_links`). `targetId` is the id or
 *  number the caller supplied — there is no separate number field.
 *  For a problem target this is the stored-unresolved reference
 *  (problems are Step 4). */
export interface ChangeLink {
  id: string;
  targetType: ChangeLinkTargetType;
  targetId: string;
  linkType: ChangeLinkType;
  createdBy: string;
  createdAt: string;
}

export type ChangeActivityKind =
  | "created"
  | "approval-requested"
  | "approval-decision"
  | "approval-delegated"
  | "approval-revoked"
  | "scheduled"
  | "execution-started"
  | "rework"
  | "replan"
  | "rollback"
  | "verification"
  | "cancelled"
  | "closed"
  | "comment"
  | "work-note"
  | "deviation"
  | "revalidation-required";

export interface ChangeActivity {
  id: string;
  changeId: string;
  changeNumber: string;
  kind: ChangeActivityKind;
  actor: string;
  body: string;
  visibility: "internal" | "requester-visible";
  createdAt: string;
}

export interface ChangeAttachment {
  id: string;
  changeId: string;
  changeNumber: string;
  fileName: string;
  sizeBytes: number;
  contentHash: string;
  /** Remote reference only (S-05); never file contents. */
  externalRef: string;
  uploadedBy: string;
  uploadedAt: string;
}

/** A change record (engine `change_json`, exact field set). No
 *  assignee exists in the engine. Nullable text fields are null
 *  until filled — the engine allows a draft with no assessed risk
 *  (`riskLevel: null`); the approval requirements (§4) are enforced
 *  at `requestApproval` time, not at creation. */
export interface Change {
  id: string;
  /** Human-readable number, e.g. CHG-000001. Never reused. */
  number: string;
  /** Optimistic-concurrency version; starts at 1, +1 per mutation. */
  version: number;
  title: string;
  description: string;
  changeType: ChangeType;
  origin: ChangeOrigin;
  templateId?: string | null;
  templateVersion?: number | null;
  requesterId: string;
  lifecycleState: ChangeLifecycleState;
  approvalState: ChangeApprovalState;
  executionState: ChangeExecutionState;
  verificationState: ChangeVerificationState;
  rollbackState: RollbackState;
  riskLevel: ChangeRiskLevel | null;
  riskAssessment: string | null;
  impactAssessment: string | null;
  implementationPlan: string | null;
  verificationPlan: string | null;
  backoutPlan: string | null;
  backoutNotApplicable: boolean;
  backoutNotApplicableReason?: string | null;
  /** Free-text CI references in Step 3 (no CMDB until Step 4). */
  configurationItemIds: string[];
  noCi: boolean;
  noCiReason?: string | null;
  scheduledStart?: string | null;
  scheduledEnd?: string | null;
  windowTimezone?: string | null;
  /** Standard on-demand: skips scheduling, executes directly. */
  unscheduled: boolean;
  executedAt?: string | null;
  executedBy?: string | null;
  verifiedAt?: string | null;
  verifiedBy?: string | null;
  /** Inline approval policy object ({} when none supplied). */
  approvalPolicy: StoredChangeApprovalPolicy;
  approvalInstanceId?: string | null;
  /** Latest approval instance, or null when none exists. */
  approval: ChangeApprovalInstance | null;
  conflictCheckedAt?: string | null;
  dryRunResult?: ChangeDryRunResult | null;
  backupRef?: string | null;
  policyViolation?: ChangePolicyViolation | null;
  cancelledReason?: string | null;
  closedReason?: string | null;
  closureNotes?: string | null;
  failureKind?: string | null;
  failureNote?: string | null;
  linkedIncidentIds: string[];
  /** Stored-unresolved problem references (problems are Step 4). */
  linkedProblemIds: string[];
  linkedRequestIds: string[];
  /** Deviation description when a standard instance deviates
   *  from its template (routes as Normal); null otherwise. */
  deviationFromTemplate?: string | null;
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
  steps: ChangeStep[];
  checks: ChangeCheck[];
  links: ChangeLink[];
  executionLog: ChangeExecutionLogEntry[];
  customFields: Record<string, IncidentCustomFieldValue>;
}

export interface CreateChangeRequest {
  sessionId: string;
  title: string;
  description?: string;
  changeType: ChangeType;
  templateId?: string;
  templateVersion?: number;
  /** Single problem reference, stored unresolved (Step 4). */
  problemId?: string;
  linkedIncidentIds?: string[];
  /** Problem reference(s), stored unresolved (problems are Step 4). */
  linkedProblemIds?: string[];
  linkedRequestIds?: string[];
  configurationItemIds?: string[];
  noCi?: boolean;
  noCiReason?: string;
  riskLevel?: ChangeRiskLevel;
  riskAssessment?: string;
  impactAssessment?: string;
  implementationPlan?: string;
  verificationPlan?: string;
  backoutPlan?: string;
  backoutNotApplicable?: boolean;
  backoutNotApplicableReason?: string;
  scheduledStart?: string;
  scheduledEnd?: string;
  windowTimezone?: string;
  unscheduled?: boolean;
  /** Inline approval policy object (single/sequential/parallel). */
  policy?: ChangeApprovalPolicy;
  steps?: ChangeStepDraft[];
  /** #22: published check pack pinned at creation; engine runs pre phase. */
  checkPackId?: string;
  checkPackVersion?: number;
  checkParameters?: Record<string, unknown>;
}

export interface CreateChangeFromIncidentRequest {
  sessionId: string;
  incidentId?: string;
  incidentNumber?: string;
  /** Overrides for the pre-filled values taken from the incident.
   *  Title/description are pre-filled from the incident when not
   *  supplied here; the affected CI is merged in; the change still
   *  needs its own approval for its type. */
  title?: string;
  description?: string;
  changeType?: ChangeType;
  templateId?: string;
  templateVersion?: number;
  riskLevel?: ChangeRiskLevel;
  riskAssessment?: string;
  impactAssessment?: string;
  implementationPlan?: string;
  verificationPlan?: string;
  backoutPlan?: string;
  backoutNotApplicable?: boolean;
  backoutNotApplicableReason?: string;
  configurationItemIds?: string[];
  noCi?: boolean;
  noCiReason?: string;
  scheduledStart?: string;
  scheduledEnd?: string;
  windowTimezone?: string;
  unscheduled?: boolean;
  policy?: ChangeApprovalPolicy;
  steps?: ChangeStepDraft[];
  linkedProblemIds?: string[];
  linkedRequestIds?: string[];
  checkPackId?: string;
  checkPackVersion?: number;
  checkParameters?: Record<string, unknown>;
}

export interface UpdateChangeRequest {
  sessionId: string;
  id?: string;
  number?: string;
  /** Required (optimistic concurrency). */
  version: number;
  title?: string;
  description?: string;
  changeType?: ChangeType;
  riskLevel?: ChangeRiskLevel;
  riskAssessment?: string;
  impactAssessment?: string;
  implementationPlan?: string;
  verificationPlan?: string;
  backoutPlan?: string;
  backoutNotApplicable?: boolean;
  backoutNotApplicableReason?: string;
  configurationItemIds?: string[];
  noCi?: boolean;
  noCiReason?: string;
  scheduledStart?: string;
  scheduledEnd?: string;
  windowTimezone?: string;
  unscheduled?: boolean;
  /** Steps may only be replaced while the change is in draft. */
  steps?: ChangeStepDraft[];
  /** Replacement inline approval policy object. */
  policy?: ChangeApprovalPolicy;
}

export interface TransitionChangeRequest {
  sessionId: string;
  id?: string;
  number?: string;
  /** Required (optimistic concurrency). */
  version: number;
  toState: ChangeLifecycleState;
  /** Required for rework (executed → in-execution) and re-plan
   *  (failed → draft). */
  reason?: string;
}

export interface RequestChangeApprovalRequest {
  sessionId: string;
  id?: string;
  number?: string;
  /** Required (optimistic concurrency). */
  version: number;
  /** Inline approval policy object; when omitted the policy
   *  stored on the change (from creation) is used, and the call
   *  is refused when no policy is stored. */
  policy?: ChangeApprovalPolicy;
}

export interface DecideChangeApprovalRequest {
  sessionId: string;
  id?: string;
  number?: string;
  approvalId?: string;
  /** Optional: required for approve/reject, but must be omitted
   *  for a pure delegation call (delegateTo only) — the engine
   *  returns before reading decision/reason when delegateTo is
   *  present. */
  decision?: "approve" | "reject";
  /** A reason is required for both approve and reject; omitted
   *  for a pure delegation call. */
  reason?: string;
  /** Delegation (SoD R5): records that the caller delegates their
   *  decider slot to another user; decides nothing. */
  delegateTo?: string;
  expectedVersion: number;
}

export interface RevokeChangeApprovalRequest {
  sessionId: string;
  id?: string;
  number?: string;
  approvalId?: string;
  expectedVersion: number;
  reason: string;
  returnTo?: "draft" | "pending-approval";
}

export interface ScheduleChangeRequest {
  sessionId: string;
  id?: string;
  number?: string;
  /** Required (optimistic concurrency). */
  version: number;
  /** Optional window to set before scheduling (both or neither). */
  scheduledStart?: string;
  scheduledEnd?: string;
  windowTimezone?: string;
  /** Override non-freeze conflicts, with a reason (audited). */
  overrideConflicts?: boolean;
  overrideReason?: string;
}

export interface CheckChangeConflictsRequest {
  sessionId: string;
  id?: string;
  number?: string;
  /** Window to check; when omitted the change's stored window
   *  is used (and the call is refused when it has none). */
  scheduledStart?: string;
  scheduledEnd?: string;
}

export interface StartPrecheckRequest {
  sessionId: string;
  id?: string;
  number?: string;
  checks: Array<{ name: string; required?: boolean }>;
}

export interface CompleteChangePrecheckRequest {
  sessionId: string;
  id?: string;
  number?: string;
  results: Array<{
    name: string;
    result: "passed" | "failed" | "not-applicable";
    evidence?: string;
  }>;
}

export interface RecordChangeBackupRequest {
  sessionId: string;
  id?: string;
  number?: string;
  backupRef: string;
}

export interface DryRunChangeRequest {
  sessionId: string;
  id?: string;
  number?: string;
  /** One of: `passed` (boolean), or `notSupported: true` with
   *  a `reason`. */
  passed?: boolean;
  notSupported?: boolean;
  reason?: string;
  diff?: string;
}

export interface ExecuteChangeRequest {
  sessionId: string;
  id?: string;
  number?: string;
  /** Required for an emergency retrospective execution whose
   *  policy allows it; recorded as the violation reason when the
   *  policy does not. */
  retrospectiveReason?: string;
}

export interface RecordChangeExecutionRequest {
  sessionId: string;
  id?: string;
  number?: string;
  steps: Array<{
    position?: number;
    outcome: "success" | "failed" | "skipped-with-reason";
    detail?: string;
    failureKind?: ChangeFailureKind;
  }>;
}

export interface RollbackChangeRequest {
  sessionId: string;
  id?: string;
  number?: string;
  reason: string;
  outcome: "completed" | "failed";
}

export interface VerifyChangeRequest {
  sessionId: string;
  id?: string;
  number?: string;
  checks: Array<{
    name: string;
    result: "passed" | "failed" | "not-applicable";
    evidence?: string;
    /** Required when result is "not-applicable". */
    reason?: string;
  }>;
}

export interface CloseChangeRequest {
  sessionId: string;
  id?: string;
  number?: string;
  /** Required (optimistic concurrency). */
  version: number;
  reason: string;
  closureNotes?: string;
}

export interface CancelChangeRequest {
  sessionId: string;
  id?: string;
  number?: string;
  /** Required (optimistic concurrency). */
  version: number;
  reason: string;
}

export interface AddChangeCommentRequest {
  sessionId: string;
  id?: string;
  number?: string;
  body: string;
  visibility?: "internal" | "requester-visible";
}

export interface AddChangeWorkNoteRequest {
  sessionId: string;
  id?: string;
  number?: string;
  body: string;
}

export interface AddChangeLinkRequest {
  sessionId: string;
  id?: string;
  number?: string;
  targetType: ChangeLinkTargetType;
  /** Incident id or number; problem/request reference; CI id. */
  targetId: string;
  linkType: ChangeLinkType;
}

export interface RemoveChangeLinkRequest {
  sessionId: string;
  id?: string;
  number?: string;
  linkId: string;
}

export interface AddChangeAttachmentRequest {
  sessionId: string;
  id?: string;
  number?: string;
  fileName: string;
  sizeBytes?: number;
  contentHash?: string;
  externalRef: string;
}

export interface SetChangeCustomFieldValueRequest {
  sessionId: string;
  id?: string;
  number?: string;
  key: string;
  value: unknown;
}

export interface ListChangeActivitiesRequest {
  sessionId: string;
  id?: string;
  number?: string;
  limit?: number;
  offset?: number;
}

export interface DeleteChangeRequest {
  sessionId: string;
  id?: string;
  number?: string;
  /** Required (optimistic concurrency). */
  version: number;
  reason: string;
}

export interface ListChangesRequest {
  sessionId: string;
  lifecycleState?: ChangeLifecycleState;
  approvalState?: ChangeApprovalState;
  executionState?: ChangeExecutionState;
  verificationState?: ChangeVerificationState;
  changeType?: ChangeType;
  riskLevel?: ChangeRiskLevel;
  requesterId?: string;
  includeDeleted?: boolean;
  limit?: number;
  offset?: number;
}

export interface ListChangesResponse {
  changes: Change[];
  total: number;
  limit: number;
  offset: number;
}

export interface ListChangeCalendarRequest {
  sessionId: string;
  from?: string;
  to?: string;
}

export interface AddChangeCalendarEntryRequest {
  sessionId: string;
  kind: ChangeCalendarEntryKind;
  name: string;
  start: string;
  end: string;
  timezone?: string;
  ciScope?: string[];
  owner?: string;
  reason?: string;
}

/** A standard-change template (engine `TemplateRow::json`).
 *  `createTemplate` always creates a NEW id at version 1 — there
 *  is no updateTemplate and no way to mint version 2 of an
 *  existing id. Steps are structured objects; `allowedCiScope` is
 *  an array; `allowedWindows` are `{start, end}` instants. */
export interface ChangeTemplate {
  id: string;
  version: number;
  name: string;
  description: string;
  steps: ChangeStepDraft[];
  verificationPlan: string;
  backoutPlan: string;
  riskLevel: ChangeRiskLevel;
  allowedCiScope: string[];
  allowedWindows: Array<{ start: string; end: string }>;
  approvalPolicyId?: string | null;
  active: boolean;
  createdBy: string;
  createdAt: string;
}

export interface CreateChangeTemplateRequest {
  sessionId: string;
  name: string;
  description?: string;
  /** At least one step is required (structured objects). */
  steps: ChangeStepDraft[];
  verificationPlan?: string;
  backoutPlan?: string;
  /** Defaults to "medium" in the engine. */
  riskLevel?: ChangeRiskLevel;
  allowedCiScope?: string[];
  allowedWindows?: Array<{ start: string; end: string }>;
  approvalPolicyId?: string;
}

export interface ListChangeTemplatesRequest {
  sessionId: string;
  includeInactive?: boolean;
}

export interface ListChangeTemplatesResponse {
  templates: ChangeTemplate[];
  total: number;
}

export interface GetChangeTemplateRequest {
  sessionId: string;
  id: string;
  version?: number;
}

export interface DeactivateChangeTemplateRequest {
  sessionId: string;
  id: string;
}


/**
 * ITSM Step 4 — native problems, service requests, catalog, CMDB, SLA,
 * knowledge, generic approvals (rust/src/itsm_step4.rs, migration v4).
 * All methods are additive under apiVersion "1". The engine is the
 * authority; this section mirrors `problem_json` / `request_json` /
 * `catalog_json` / `ci_json` / `policy_json` / `calendar_json` /
 * `kb_json` / `approval_json` in rust/src/itsm_step4.rs.
 *
 * DOCUMENTED BEHAVIOUR / LIMITS (contract §Step 4):
 * - Numbers are sequential per type (`PRB-`, `REQ-`, `KB-`,
 *   CI numbers), never reused; `version` starts at 1 and optimistic
 *   concurrency applies to update/transition/resolve/close/reopen/
 *   cancel (and setCustomFieldValue), CONFLICT on a stale version.
 * - `recordRootCause` itself moves a problem to
 *   `root-cause-identified`; there is no legal transition call after
 *   it. Problems have NO generic `update` of lifecycle — use
 *   `transition` / the named actions.
 * - Requests have NO generic update method (deliberate); transitions
 *   and the named actions cover it. Requests have NO priority field;
 *   SLA evaluation for requests uses P3 as the documented default.
 * - `triage` takes `uncatalogued` as a non-empty STRING
 *   description, not a boolean.
 * - SLA calendars carry a fixed UTC offset plus an explicit
 *   admin-supplied `dstTransitions` list; with transitions the
 *   arithmetic is DST-correct across them, without them the calendar
 *   is honestly fixed-offset (`dst: "fixed-offset"`). No chrono-tz —
 *   adding it is an open item for user approval, never a silent
 *   crate change. Working hours are assumed outside the 00:00–04:00
 *   local window where DST gaps/repeats live.
 * - CMDB stored relationship types are exactly depends-on,
 *   hosted-on, connected-to, member-of; `runs` is a derived inverse
 *   view of hosted-on, never stored. `located-in`, `managed-by`,
 *   `provides`, `uses`, `redundant-with` are deferred (no endpoint
 *   classes / no Step 4 consumer distinguishes them).
 * - Reconciliation NEVER silently overwrites and NEVER auto-merges;
 *   disagreements become open recon conflicts; `verified`
 *   confidence requires a human/operator confirmation.
 * - Knowledge publish requires a reviewer != author (SoD,
 *   engine-enforced). Articles are plain-text columns so Step 6
 *   FTS5 can index them later; there is NO search in Step 4.
 * - Outbox payloads carry ids/states/codes only — no free text, no
 *   secrets (contract §Outbox).
 */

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
 *  (`problem_json` in rust/src/itsm_step4.rs — probed 2026-12-01:
 *  the engine embeds the incident's number, title and state, not
 *  a join row). */
export interface ProblemLinkedIncident {
  id: string;
  number: string;
  title: string;
  lifecycleState: string;
}

/** Action item on a problem, as embedded by the engine
 *  (`problem_json` — probed 2026-12-01). The engine key is
 *  `ownerId` (a username), the due field is `dueDate`, and the
 *  item carries `evidence`; there is no `assigneeId`, `dueAt` or
 *  `completedAt`. State starts at "pending". */
export interface ProblemActionItem {
  id: string;
  title: string;
  ownerId?: string | null;
  state: "pending" | "in-progress" | "done" | "blocked" | "cancelled";
  dueDate?: string | null;
  evidence?: string | null;
  createdBy: string;
  createdAt: string;
  updatedAt: string;
}

/** Evidence reference on a problem, as embedded by the engine
 *  (`problem_json` — probed 2026-12-01). The engine key for the
 *  free-text note is `note`, and every row carries a `kind`. */
export interface ProblemEvidence {
  id: string;
  kind: "log" | "config" | "ticket" | "capture" | "other";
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
  lifecycleState: ProblemLifecycleState;
  approvalState: string;
  executionState: string;
  verificationState: string;
  ownerId?: string | null;
  assignmentGroup?: string | null;
  investigationTeam: string[];
  causeCategory?: ProblemCauseCategory | null;
  rootCause?: string | null;
  workaround?: string | null;
  knownError: boolean;
  impactAssessment?: string | null;
  trendNotes?: string | null;
  fixChangeId?: string | null;
  resolutionCode?: ProblemResolutionCode | null;
  resolutionNotes?: string | null;
  resolvedAt?: string | null;
  closedAt?: string | null;
  cancelledReason?: string | null;
  reopenCount: number;
  reviewCadenceDays: number;
  nextReviewAt?: string | null;
  configurationItemIds: string[];
  affectedServices: string[];
  /** Record source: "manual" | "incident" | "trend" | "monitoring". */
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
  linkedIncidents: ProblemLinkedIncident[];
  actionItems: ProblemActionItem[];
  evidence: ProblemEvidence[];
  customFields: Record<string, unknown>;
}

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
 *  `assigneeId`, `skippedReason` or `completedAt`. */
export interface FulfilmentTask {
  id: string;
  position: number;
  title: string;
  ownerId?: string | null;
  /** Task ids this task depends on; order is enforced by the engine. */
  dependsOn: string[];
  state: FulfilmentTaskState;
  evidence?: string | null;
  /** Retained skip reason (migration v6); null unless the task is
   *  currently skipped. A skip requires a reason, which used to be
   *  validated and then discarded. */
  skippedReason?: string | null;
  createdBy: string;
  createdAt: string;
  updatedAt: string;
}

export interface ServiceRequest {
  id: string;
  number: string;
  version: number;
  title: string;
  description: string;
  catalogItemId?: string | null;
  catalogItemVersion?: number | null;
  requestType: string;
  requesterId: string;
  requestedForId?: string | null;
  assigneeId?: string | null;
  assignmentGroup?: string | null;
  lifecycleState: RequestLifecycleState;
  approvalState: string;
  executionState: string;
  verificationState: string;
  approvalInstanceId?: string | null;
  requestedFields: Record<string, unknown>;
  fulfilmentEvidence?: string | null;
  cost?: number | null;
  costCurrency?: string | null;
  dueDate?: string | null;
  responseDueAt?: string | null;
  fulfilmentDueAt?: string | null;
  responseBreached: boolean;
  fulfilmentBreached: boolean;
  slaPaused: boolean;
  totalPausedMinutes: number;
  slaPolicyId?: string | null;
  /** Engine SLA verdict: "evaluated" | "no-policy" | null (never evaluated). */
  slaStatus?: string | null;
  slaEvaluatedAt?: string | null;
  slaPauseStartedAt?: string | null;
  configurationItemIds: string[];
  linkedChangeId?: string | null;
  linkedIncidentId?: string | null;
  cancelledReason?: string | null;
  rejectedReason?: string | null;
  closedReason?: string | null;
  reopenCount: number;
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
  fulfilmentTasks: FulfilmentTask[];
  customFields: Record<string, unknown>;
}

/** One typed field on a catalog item's order form, as stored by
 *  the engine (`catalog_json` — probed 2026-12-01). Only
 *  `key`/`label`/`type`/`required`/`options`/`minValue`/
 *  `maxValue`/`maxLength` survive the engine's validator;
 *  `dependsOnKey`/`dependsOnValue`/`helpText`/`defaultValue` are
 *  dropped on create/update, so conditional fields and help text
 *  never round-trip through the real engine. */
export interface CatalogFormField {
  key: string;
  label: string;
  type: CatalogFieldType;
  required?: boolean;
  options?: string[];
  minValue?: number | null;
  maxValue?: number | null;
  maxLength?: number | null;
}

export interface CatalogItem {
  id: string;
  /** Items are versioned: (id, version) is the key; in-flight
   *  requests keep the version they were ordered at. */
  version: number;
  name: string;
  description: string;
  category: string;
  subcategory?: string | null;
  active: boolean;
  ownerGroup?: string | null;
  supportGroup?: string | null;
  formFields: CatalogFormField[];
  approvalRequired: boolean;
  /** Inline approval policy object, never a policy id; null when
   *  the item needs no approval. */
  approvalPolicy?: CatalogApprovalPolicy | null;
  autoApproveWhen?: Record<string, unknown> | null;
  fulfilmentType: "manual" | "automated" | "mixed";
  fulfilmentTasks: Array<{ title: string; dependsOn?: string[] }>;
  expectedDurationMinutes?: number | null;
  fulfilmentGroup?: string | null;
  cost?: number | null;
  costCurrency?: string | null;
  slaPolicyId?: string | null;
  visibleToRoles: string[];
  createdBy: string;
  createdAt: string;
  updatedAt: string;
  deactivatedAt?: string | null;
  deactivatedBy?: string | null;
}

/** One typed attribute on a CMDB class definition, as returned
 *  by the engine (`cmdb_class_json` — probed 2026-12-01). */
export interface CmdbClassAttribute {
  key: string;
  label: string;
  type: string;
  required: boolean;
  minValue?: number | null;
  maxValue?: number | null;
}

/** A CMDB class definition, as returned by the engine
 *  (`cmdb_class_json` — probed 2026-12-01). The engine key is
 *  `className` (there is no `id`), the parent key is
 *  `parentClass`, and the row carries its `lifecycleStates`.
 *  `attributes` include inherited ones (walked from the parent
 *  chain by the engine). */
export interface CmdbClass {
  className: string;
  parentClass?: string | null;
  displayName: string;
  description?: string | null;
  /** True when the class is abstract (not directly instantiable). */
  abstract: boolean;
  active: boolean;
  /** Typed attribute schema, inherited attributes included. */
  attributes: CmdbClassAttribute[];
  /** Relationship types this class may participate in (subset of
   *  the four stored types). */
  allowedRelationships: string[];
  lifecycleStates: string[];
  version: number;
}

export type CmdbRelationshipType =
  | "depends-on"
  | "hosted-on"
  | "connected-to"
  | "member-of";

/** One CMDB relationship, as returned by the engine (probed
 *  2026-12-01). `listRelationships` rows carry `attributes` and
 *  no `role`/`otherCiId`; the relationships embedded in a CI
 *  (`ci_json`) add `role` ("from"/"to") and `otherCiId` from
 *  that CI's point of view. */
export interface CmdbRelationship {
  id: string;
  fromCiId: string;
  toCiId: string;
  type: CmdbRelationshipType;
  attributes: Record<string, unknown>;
  /** Present only on the relationships embedded in a CI. */
  role?: "from" | "to";
  /** Present only on the relationships embedded in a CI. */
  otherCiId?: string;
  createdBy: string;
  createdAt: string;
}

export type CiLifecycleState =
  | "proposed"
  | "active"
  | "maintenance"
  | "decommissioned"
  | "superseded"
  | "cancelled";

/** CI operational status (engine-validated enum, probed
 *  2026-12-01). "operational" is refused on create without a
 *  confirmation event — new CIs start "unknown". */
export type CiStatus =
  | "operational"
  | "degraded"
  | "down"
  | "maintenance"
  | "decommissioned"
  | "unknown";

export type CiOperationalState = "in-service" | "out-of-service" | "standby";

export type CiConfidence =
  | "unverified"
  | "single-source"
  | "multi-source"
  | "verified";

/** Catalog form-field type vocabulary (probed 2026-12-01). */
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

/** Approval policy as stored in a catalog item's
 *  `approval_policy_json` (probed 2026-12-01). The create/update
 *  INPUT key is `policy`; the output key is `approvalPolicy`. */
export interface CatalogApprovalPolicy {
  type?: string;
  steps?: Array<{
    deciders?: { roles?: string[]; users?: string[] };
  }>;
  expiryMinutes?: number;
  quorumThreshold?: number;
}

export interface ConfigurationItem {
  id: string;
  number: string;
  version: number;
  ciClass: string;
  ciClassVersion: number;
  name: string;
  displayName?: string | null;
  description?: string | null;
  attributes: Record<string, unknown>;
  /** Operational status: "operational" is refused without
   *  confirmation — new CIs start "unknown". */
  status: CiStatus;
  operationalState: CiOperationalState;
  criticality: "low" | "medium" | "high" | "critical";
  ownerId?: string | null;
  ownerGroup?: string | null;
  site?: string | null;
  serialNumber?: string | null;
  assetTag?: string | null;
  discoverySource?: string | null;
  lastVerifiedAt?: string | null;
  confidence: CiConfidence;
  lifecycleState: CiLifecycleState;
  supersededById?: string | null;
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
  relationships: CmdbRelationship[];
  linkedRecords: Array<{
    recordType: "incident" | "change";
    recordId: string;
    number: string;
  }>;
  customFields: Record<string, unknown>;
}

export interface SlaCalendar {
  id: string;
  name: string;
  timezone: string;
  offsetMinutes: number;
  dst: "fixed-offset" | "explicit-transitions";
  dstTransitions: Array<{ at: string; offsetMinutesAfter: number }>;
  /** Working hours keyed by weekday ("0"=Sunday.. "6"=Saturday) as
   *  [startMinute, endMinute] pairs; empty means 24x7. */
  /* Non-working days are omitted, not null — the engine validator
   *  refuses null entries (validate_working_hours). */
  workingHours: Record<string, [number, number]>;
  holidays: Array<{ date: string; name?: string }>;
  active: boolean;
  version: number;
}

export interface SlaPolicy {
  id: string;
  name: string;
  recordType: "incident" | "request";
  scope: Record<string, unknown>;
  responseMinutes: Record<string, number>;
  resolutionMinutes: Record<string, number>;
  fulfilmentMinutes: Record<string, number>;
  calendarId: string;
  warningPercent: number;
  pauseOnPendingRequester: boolean;
  escalation: Record<string, unknown>;
  active: boolean;
  version: number;
}

export interface SlaEvaluation {
  id: string;
  entityType: "incident" | "request";
  entityId: string;
  policyId: string;
  target: "response" | "resolution" | "fulfilment";
  dueAt?: string | null;
  /** Engine evaluation `state`: rows start at "active"; the
   *  engine writes only "active" | "warning" | "breached" |
   *  "met" — there is no "on-track" or "paused" state in the
   *  engine (verified in rust/src/itsm_step4.rs). */
  state: "active" | "warning" | "breached" | "met";
  warnedAt?: string | null;
  breachedAt?: string | null;
  pausedTotalMinutes: number;
  pauseStartedAt?: string | null;
  evaluatedAt: string;
  /** Pinned baseline (v32): policy/calendar versions + target the
   *  record was baselined under; null on pre-v32 rows. */
  policyVersion?: number | null;
  calendarId?: string | null;
  calendarVersion?: number | null;
  targetMinutes?: number | null;
  warningPercent?: number | null;
  pauseOnPendingRequester?: boolean | null;
}

export type KnowledgeState =
  | "draft"
  | "review"
  | "published"
  | "expired"
  | "archived";

export interface KnowledgeRevision {
  id: string;
  articleId: string;
  version: number;
  title: string;
  summary: string;
  body: string;
  category: string;
  tags: string[];
  visibility: "internal" | "requester-visible";
  state: KnowledgeState;
  authorId: string;
  reviewerId?: string | null;
  reviewDueAt?: string | null;
  publishedAt?: string | null;
  createdAt: string;
}

export interface KnowledgeArticle {
  id: string;
  number: string;
  currentVersion: number;
  state: KnowledgeState;
  visibility: "internal" | "requester-visible";
  createdBy: string;
  createdAt: string;
  updatedBy: string;
  updatedAt: string;
  deletedAt?: string | null;
  deletedBy?: string | null;
  /** The current revision (every edit creates a new one). */
  revision: KnowledgeRevision;
  helpfulVotes: number;
  notHelpfulVotes: number;
  /** True when published and past its review date — flagged, never
   *  silently unpublished. */
  reviewOverdue: boolean;
  links: Array<{
    id: string;
    articleVersion: number;
    targetType: string;
    targetId: string;
    createdBy: string;
    createdAt: string;
  }>;
  customFields: Record<string, unknown>;
}

export type ApprovalPolicyType = "single" | "sequential" | "parallel" | "quorum";

export interface ApprovalDecision {
  id: string;
  stepIndex: number;
  decider: string;
  decision: "approve" | "reject";
  reason?: string | null;
  delegatedFrom?: string | null;
  decidedAt: string;
}

export interface GenericApproval {
  id: string;
  recordType: "problem" | "request" | "knowledge";
  recordId: string;
  recordNumber?: string | null;
  policyType: ApprovalPolicyType;
  policy: Record<string, unknown>;
  state: "pending" | "approved" | "rejected" | "revoked" | "expired";
  /** Present on the decide/decideApproval response: the outcome
   *  of the decision just recorded. Absent on list/get rows. */
  outcome?: "approved" | "rejected" | null;
  currentStep: number;
  deciders: Array<Record<string, unknown>>;
  delegations: Array<Record<string, unknown>>;
  expiresAt?: string | null;
  requestedBy: string;
  requestedAt: string;
  decidedAt?: string | null;
  decidedBy?: string | null;
  revokedBy?: string | null;
  revokedReason?: string | null;
  decisions: ApprovalDecision[];
  version: number;
  eligible?: boolean;
  blockReason?: string | null;
  eligibleStepIndex?: number | null;
}


/** One activity entry on a problem, as returned by
 *  `itsm.problem.listActivities` (probed 2026-12-01). There is
 *  no problem id/number on the row; `kind` is an engine string
 *  ("created", "transition", "comment", …) and `body`/`visibility`
 *  are always present. */
export interface ProblemActivity {
  id: string;
  kind: string;
  actor: string;
  body: string;
  visibility: "internal" | "requester-visible";
  createdAt: string;
}

/** One activity entry on a request, as returned by
 *  `itsm.request.listActivities` (probed 2026-12-01). Same shape
 *  as ProblemActivity. */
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

/** Recurrence report for a problem, as returned by
 *  `itsm.problem.recurrence` (probed 2026-12-01): the same data
 *  as the problem's embedded linked incidents. */
export interface ProblemRecurrence {
  problemId: string;
  number: string;
  incidentCount: number;
  incidents: ProblemLinkedIncident[];
}

/** One node in a `itsm.cmdb.topology` result (probed 2026-12-01). */
export interface CiTopologyNode {
  id: string;
  number: string;
  ciClass: string;
  name: string;
  status: string;
  criticality: string;
  lifecycleState: string;
}

/** One edge in a `itsm.cmdb.topology` result. */
export interface CiTopologyEdge {
  fromCiId: string;
  toCiId: string;
  type: string;
}

/** Result of `itsm.cmdb.topology` (probed 2026-12-01). `partial`
 *  is true only when a frontier node has a followable
 *  relationship to an excluded node. */
export interface CiTopologyResult {
  ciId: string;
  number: string;
  direction: "upstream" | "downstream" | "both";
  depth: number;
  nodes: CiTopologyNode[];
  edges: CiTopologyEdge[];
  partial: boolean;
  traversedTypes: string[];
}

/** One CI in a `itsm.cmdb.blastRadius` result (probed 2026-12-01). */
export interface CiBlastRadiusAffected {
  id: string;
  number: string;
  ciClass: string;
  name: string;
  status: string;
  criticality: string;
}

/** Result of `itsm.cmdb.blastRadius` (probed 2026-12-01): the
 *  rule is transitive depends-on/hosted-on downstream only. */
export interface CiBlastRadiusResult {
  ciId: string;
  number: string;
  rule: string;
  depth: number;
  partial: boolean;
  affectedCount: number;
  affected: CiBlastRadiusAffected[];
}

/** One duplicate candidate, as returned by
 *  `itsm.cmdb.findDuplicates` (probed 2026-12-01). */
export interface CiDuplicateCandidate {
  ciId: string;
  number: string;
  matchRule: string;
}

/** Result of `itsm.cmdb.findDuplicates` (probed 2026-12-01). */
export interface CiDuplicateResult {
  ciId: string;
  number: string;
  candidates: CiDuplicateCandidate[];
}

/** One target evaluated by `itsm.sla.evaluate` (probed
 *  2026-12-01). `dueAt`/`warnedAt`/`breachedAt` are computed by
 *  the engine's own clock; the renderer never computes them. */
export interface SlaEvaluateTarget {
  target: "response" | "resolution" | "fulfilment";
  targetMinutes: number;
  dueAt?: string | null;
  state: string;
  elapsedMinutes: number;
  warnedAt?: string | null;
  breachedAt?: string | null;
  policyVersion?: number | null;
  calendarVersion?: number | null;
  pinned?: boolean;
}

/** Result of `itsm.sla.evaluate` (probed 2026-12-01). Evaluating
 *  also writes the due dates onto the record itself. */
export interface SlaEvaluateResult {
  entityType: "incident" | "request";
  entityId: string;
  /** "evaluated" | "no-policy" — no-policy is an engine verdict. */
  status?: string;
  note?: string;
  slaPolicyId?: string | null;
  policyVersion?: number | null;
  currentPolicyVersion?: number | null;
  pinned?: boolean;
  rebaselined?: boolean;
  pauseOnPendingRequester?: boolean;
  slaPaused?: boolean;
  policyName?: string | null;
  calendarId?: string | null;
  calendarTimezone?: string | null;
  evaluatedAt: string;
  targets: SlaEvaluateTarget[];
}

/** One row of `itsm.cmdb.listReconConflicts` (probed from source
 *  2026-12-01: rust/src/itsm_step4.rs `list_recon_conflicts`).
 *  Reconciliation conflicts are created by
 *  `itsm.cmdb.reconcileCandidate` when an incoming record matches
 *  an existing CI but disagrees on an attribute. */
export interface CmdbReconConflict {
  id: string;
  ciId: string;
  attribute: string;
  values: Record<string, unknown>;
  state: string;
  resolution?: Record<string, unknown> | null;
  source: string;
  createdBy: string;
  createdAt: string;
  resolvedBy?: string | null;
  resolvedAt?: string | null;
}

/** Result of `itsm.cmdb.reconcileCandidate` (source 2026-12-01):
 *  `outcome` is "created" when no CI matched, "matched" when an
 *  existing CI was found (and any attribute disagreements were
 *  recorded as open recon conflicts, counted in
 *  `conflictsCreated`). */
export interface CiReconcileResult {
  outcome: string;
  matchRule?: string | null;
  ci: ConfigurationItem;
  conflictsCreated: number;
}

/** One row of `itsm.catalog.listCategories` (probed 2026-12-01):
 *  all 10 seeded items share category "network". */
export interface CatalogCategoryCount {
  category: string;
  itemCount: number;
}

declare global {
  interface Window {
    molecule?: MoleculeApi;
  }
}
