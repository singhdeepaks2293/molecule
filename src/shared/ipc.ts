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
  | "CONFLICT"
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
  currentPassword: string;
  newPassword: string;
}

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
}

export interface CreateUserRequest {
  sessionId: string;
  username: string;
  /** Initial password. Required by the engine (min length from the
   *  auth policy, default 12). The user changes it after first sign-in. */
  password: string;
  displayName: string;
  roles: string[];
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
  brokenAt?: string | null;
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
  createdAt: string;
  updatedAt: string;
}

/** Returned by addClient: the client plus its shared secret, exactly
 *  once. The secret is never returned again — the caller must show it
 *  once and then forget it. */
export interface AddClientResponse extends AaaClient {
  secret?: string;
}

/** Returned by rotateClientSecret: the engine generates the new
 *  secret itself and returns it exactly once. */
export interface RotateClientSecretResponse {
  id: string;
  secret: string;
}

export interface CreateClientRequest {
  sessionId: string;
  name: string;
  address: string;
  protocol: "tacacs" | "radius";
  /** Shared secret for this client. If omitted the engine generates
   *  one and returns it once. Never returned by any read method. */
  sharedSecret?: string;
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
  severity: "info" | "warning" | "critical";
  actor: string;
  detail: string;
  timestamp: string;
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
  | "users.list"
  | "users.create"
  | "users.update"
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
  | "aaa.secrets.list"
  | "aaa.secrets.create"
  | "aaa.secrets.rotate"
  | "aaa.secrets.delete"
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
  | "itsm.change.setCustomFieldValue"
  | "itsm.change.listActivities"
  | "itsm.change.listCalendar"
  | "itsm.change.createTemplate"
  | "itsm.change.listTemplates"
  | "itsm.change.getTemplate"
  | "itsm.change.deactivateTemplate"
  | "itsm.change.delete";

/** Raw bridge contract (preload ↔ main). Methods that need a session
 *  take it explicitly in the request object; the renderer-side wrapper
 *  in `src/renderer/lib/api.ts` injects the in-memory session id so
 *  pages never handle tokens themselves. */
export interface MoleculeApi {
  getStatus(): Promise<ApiResult<AppStatus>>;
  restartEngine(): Promise<ApiResult<null>>;
  login(req: LoginRequest): Promise<ApiResult<LoginResponse>>;
  mfaChallenge(req: MfaChallengeRequest): Promise<ApiResult<LoginResponse>>;
  setupFirstAdmin(req: FirstAdminRequest): Promise<ApiResult<FirstAdminResponse>>;
  logout(sessionId: string): Promise<ApiResult<null>>;
  changePassword(req: ChangePasswordRequest): Promise<ApiResult<null>>;
  setupMfa(req: { sessionId: string }): Promise<ApiResult<MfaSetupResponse>>;
  verifyMfaSetup(req: VerifyMfaSetupRequest): Promise<ApiResult<VerifyMfaSetupResponse>>;
  regenerateRecoveryCodes(req: RegenerateRecoveryCodesRequest): Promise<ApiResult<RegenerateRecoveryCodesResponse>>;
  /** Best-effort refresh of the current session (roles/permissions). */
  me(req: { sessionId: string }): Promise<ApiResult<LoginResponse>>;
  listUsers(req: { sessionId: string }): Promise<ApiResult<UserSummary[]>>;
  createUser(req: CreateUserRequest): Promise<ApiResult<UserSummary>>;
  updateUser(req: UpdateUserRequest): Promise<ApiResult<UserSummary>>;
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
  rotateTacacsClientSecret(req: { sessionId: string; id: string }): Promise<ApiResult<RotateClientSecretResponse>>;
  listTacacsAccounting(req: { sessionId: string }): Promise<ApiResult<AccountingRecord[]>>;
  getRadiusConfig(req: { sessionId: string }): Promise<ApiResult<RadiusConfig>>;
  setRadiusConfig(req: SetRadiusConfigRequest): Promise<ApiResult<RadiusConfig>>;
  listRadiusClients(req: { sessionId: string }): Promise<ApiResult<AaaClient[]>>;
  addRadiusClient(req: CreateClientRequest): Promise<ApiResult<AddClientResponse>>;
  updateRadiusClient(req: UpdateClientRequest): Promise<ApiResult<AaaClient>>;
  disableRadiusClient(req: { sessionId: string; id: string }): Promise<ApiResult<null>>;
  rotateRadiusClientSecret(req: { sessionId: string; id: string }): Promise<ApiResult<RotateClientSecretResponse>>;
  listRadiusAccounting(req: { sessionId: string }): Promise<ApiResult<AccountingRecord[]>>;
  listGroups(req: { sessionId: string }): Promise<ApiResult<ServerGroup[]>>;
  createGroup(req: CreateGroupRequest): Promise<ApiResult<ServerGroup>>;
  updateGroup(req: UpdateGroupRequest): Promise<ApiResult<ServerGroup>>;
  deleteGroup(req: { sessionId: string; id: string }): Promise<ApiResult<null>>;
  listAccounting(req: { sessionId: string }): Promise<ApiResult<AccountingRecord[]>>;
  listAccessDecisions(req: { sessionId: string }): Promise<ApiResult<AccessDecision[]>>;
  listSecurityEvents(req: { sessionId: string }): Promise<ApiResult<SecurityEvent[]>>;
  listSecrets(req: { sessionId: string }): Promise<ApiResult<SecretRef[]>>;
  createSecret(req: CreateSecretRequest): Promise<ApiResult<SecretRef>>;
  rotateSecret(req: { sessionId: string; id: string; value: string }): Promise<ApiResult<null>>;
  deleteSecret(req: { sessionId: string; id: string }): Promise<ApiResult<null>>;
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
  resolveIncident(req: { sessionId: string; id?: string; number?: string; version: number; resolutionCode: IncidentResolutionCode; resolutionNotes?: string; duplicateOfId?: string; reason?: string }): Promise<ApiResult<Incident>>;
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
  listCustomFieldDefinitions(req: { sessionId: string; recordType?: string; includeDeprecated?: boolean }): Promise<ApiResult<CustomFieldDefinition[]>>;
  createCustomFieldDefinition(req: CreateCustomFieldRequest): Promise<ApiResult<CustomFieldDefinition>>;
  updateCustomFieldDefinition(req: UpdateCustomFieldRequest): Promise<ApiResult<CustomFieldDefinition>>;
  deprecateCustomFieldDefinition(req: { sessionId: string; id: string }): Promise<ApiResult<CustomFieldDefinition>>;
  migrateCustomFieldValues(req: { sessionId: string; id: string }): Promise<ApiResult<CustomFieldMigrationReport>>;
  getOutboxStatus(req: { sessionId: string }): Promise<ApiResult<OutboxStatus>>;
  listOutboxEvents(req: { sessionId: string; status?: "pending" | "dispatched" | "failed" | "dead_letter"; limit?: number }): Promise<ApiResult<OutboxEvent[]>>;
  dispatchOutbox(req: { sessionId: string; limit?: number }): Promise<ApiResult<OutboxDispatchResult>>;
  // ----- ITSM Step 3: native change management -----
  // Contract assumption (Track B, 2026-12-01): approval / execution /
  // verification methods return the updated Change record, with the
  // approval instance embedded (`change.approvalInstance`) — there is
  // no separate getApproval method in the Step 3 contract, so the
  // instance can only reach the UI embedded in the record. Track A
  // to confirm or correct when the engine lands; see the Step 3
  // section below for the other shape assumptions.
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
  startChangePrecheck(req: { sessionId: string; id?: string; number?: string; version: number }): Promise<ApiResult<Change>>;
  completeChangePrecheck(req: CompleteChangePrecheckRequest): Promise<ApiResult<Change>>;
  recordChangeBackup(req: { sessionId: string; id?: string; number?: string; version: number; backupRef: string }): Promise<ApiResult<Change>>;
  dryRunChange(req: { sessionId: string; id?: string; number?: string; version: number }): Promise<ApiResult<Change>>;
  executeChange(req: { sessionId: string; id?: string; number?: string; version: number; reason?: string }): Promise<ApiResult<Change>>;
  recordChangeExecution(req: RecordChangeExecutionRequest): Promise<ApiResult<Change>>;
  rollbackChange(req: { sessionId: string; id?: string; number?: string; version: number; reason: string }): Promise<ApiResult<Change>>;
  verifyChange(req: VerifyChangeRequest): Promise<ApiResult<Change>>;
  closeChange(req: { sessionId: string; id?: string; number?: string; version: number; reason: string; notes?: string }): Promise<ApiResult<Change>>;
  cancelChange(req: { sessionId: string; id?: string; number?: string; version: number; reason: string }): Promise<ApiResult<Change>>;
  addChangeComment(req: { sessionId: string; id?: string; number?: string; body: string; visibility?: "internal" | "requester-visible" }): Promise<ApiResult<ChangeActivity>>;
  addChangeWorkNote(req: { sessionId: string; id?: string; number?: string; body: string }): Promise<ApiResult<ChangeActivity>>;
  addChangeLink(req: AddChangeLinkRequest): Promise<ApiResult<ChangeLink>>;
  removeChangeLink(req: { sessionId: string; id?: string; number?: string; linkId: string }): Promise<ApiResult<Change>>;
  addChangeAttachment(req: { sessionId: string; id?: string; number?: string; fileName: string; sizeBytes?: number; contentHash?: string; externalRef: string }): Promise<ApiResult<ChangeAttachment>>;
  setChangeCustomFieldValue(req: { sessionId: string; id?: string; number?: string; key: string; value: unknown }): Promise<ApiResult<Change>>;
  listChangeActivities(req: { sessionId: string; id?: string; number?: string; limit?: number; offset?: number }): Promise<ApiResult<ChangeActivity[]>>;
  listChangeCalendar(req: ListChangeCalendarRequest): Promise<ApiResult<ChangeCalendarEntry[]>>;
  createChangeTemplate(req: CreateChangeTemplateRequest): Promise<ApiResult<ChangeTemplate>>;
  listChangeTemplates(req: { sessionId: string; includeInactive?: boolean }): Promise<ApiResult<ChangeTemplate[]>>;
  getChangeTemplate(req: { sessionId: string; id?: string; version?: number }): Promise<ApiResult<ChangeTemplate>>;
  deactivateChangeTemplate(req: { sessionId: string; id: string; reason?: string }): Promise<ApiResult<ChangeTemplate>>;
  deleteChange(req: { sessionId: string; id?: string; number?: string; reason: string }): Promise<ApiResult<{ id: string; number: string; deleted: boolean }>>;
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

export type CustomFieldType = "text" | "number" | "date" | "enum" | "boolean";

export interface CustomFieldDefinition {
  id: string;
  recordType: string;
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
  recordType?: string;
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
}

export interface OutboxDispatchResult {
  dispatched: string[];
  dispatchedCount: number;
  remainingPending: number;
  /** Local consumers registered in this phase (none in Step 2). */
  consumers: string[];
  note: string;
}

/**
 * ITSM Step 3 — native change management (docs/itsm/
 * MOLECULE_ITSM_CHANGE_MANAGEMENT.md §§1–9; permission matrix §3.2;
 * SoD note). All methods are additive under apiVersion "1".
 *
 * CONTRACT ASSUMPTIONS (Track B, 2026-12-01 — Track A had not
 * landed when this UI was built; reconcile against the engine's
 * Step 3 section in docs/phase-c-contract.md when it lands):
 * - Numbering `CHG-000001`, sequential per type, never reused;
 *   optimistic concurrency via `version` (starts at 1), CONFLICT on
 *   stale version — mirroring incidents.
 * - Four states stay separate and are never collapsed into one
 *   "status": `lifecycleState`, `approvalState`, `executionState`,
 *   `verificationState`, plus `rollbackState` (incl. `not-supported`
 *   where rollback is unavailable — never `completed` without a
 *   rollback having run).
 * - Approval / execution / verification methods return the updated
 *   `Change`, with the approval instance embedded as
 *   `approvalInstance` (no separate getApproval method exists in
 *   the Step 3 contract). `requestApproval` moves draft →
 *   pending-approval; `decideApproval` drives pending → approved /
 *   rejected via the instance; direct `transition` covers the other
 *   lifecycle moves (approved → scheduled, scheduled →
 *   in-execution, in-execution → executed/failed, executed →
 *   verified via `verify` only, verified → closed via `close`
 *   only — see `ALLOWED_NEXT_CHANGE` in src/renderer/lib/itsm.ts).
 * - `dryRun` / `startPrecheck` / `completePrecheck` /
 *   `recordBackup` / `recordExecution` record their reports on the
 *   change (`dryRunResult`, `precheck`, `backupRef`,
 *   `executionLog`) and return the updated record; a failed
 *   dry-run / precheck blocks execution at the engine gate.
 * - Links are generic (`ChangeLink`): a change may link to another
 *   change, an incident, or a problem reference. Problems are
 *   Step 4, so a problem reference is stored unresolved — the UI
 *   labels it as such and never renders a fake problem.
 * - `configurationItemIds` are free-text CI references in Step 3
 *   (no CMDB until Step 4); the engine validates format only.
 * - `listCalendar` returns calendar entries derived from scheduled
 *   changes plus any maintenance windows / blackout / freeze /
 *   CAB / approval-deadline entries the engine knows about; the UI
 *   renders only what the engine returns and says so when a kind
 *   has no entries.
 * - Templates: editing creates a new version (there is no
 *   updateTemplate method); `deactivateTemplate` retires a
 *   template without deleting in-flight instances.
 */
export type ChangeType = "standard" | "normal" | "emergency";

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
  | "revalidation-required";

export type ChangeExecutionState =
  | "not-executed"
  | "in-progress"
  | "executed"
  | "failed"
  | "not-applicable";

export type ChangeVerificationState =
  | "not-verified"
  | "verified"
  | "verification-failed"
  | "not-applicable";

export type ChangeRiskLevel = "low" | "medium" | "high" | "critical";

/** `not-supported` is the honest value where rollback is unavailable
 *  (change doc §6.5) — the UI must never show a "Roll back" button
 *  for such a change. */
export type RollbackState =
  | "not-required"
  | "pending"
  | "in-progress"
  | "completed"
  | "failed"
  | "not-supported";

export interface ChangeApprovalDecision {
  id: string;
  deciderId: string;
  decision: "approved" | "rejected";
  reason: string;
  decidedAt: string;
  /** When the decision was recorded via a delegation. */
  delegatedFrom?: string | null;
}

export type ChangeApprovalInstanceState =
  | "pending"
  | "approved"
  | "rejected"
  | "expired"
  | "revoked"
  | "revalidation-required";

/** One approval instance for a change (shared approval service,
 *  domain model §7, as applied by the change doc §5). Standard
 *  changes instantiated from a pre-approved template carry a
 *  `pre-approved-template` instance so the audit trail shows why no
 *  human approved the instance. */
export interface ChangeApprovalInstance {
  id: string;
  changeId: string;
  changeNumber: string;
  /** "pre-approved-template" for template pre-approval, else the policy id/name. */
  policyId?: string | null;
  policyName?: string | null;
  kind: "policy" | "pre-approved-template";
  state: ChangeApprovalInstanceState;
  requestedBy: string;
  requestedAt: string;
  expiresAt?: string | null;
  /** Usernames eligible to decide this instance. */
  deciders: string[];
  decisions: ChangeApprovalDecision[];
  delegations: Array<{ from: string; to: string; at: string }>;
  /** Pinned template + version for a pre-approved-template instance. */
  preApprovedTemplate?: { templateId: string; templateVersion: number } | null;
  revokedBy?: string | null;
  revokedAt?: string | null;
  revokeReason?: string | null;
}

export interface ChangeExecutionLogEntry {
  step: string;
  startedAt: string;
  finishedAt?: string | null;
  outcome: "success" | "failed" | "skipped-with-reason";
  detail: string;
  actor: string;
}

export interface DryRunResult {
  passed: boolean;
  /** Human-readable diff / preview of what would change. */
  diff?: string | null;
  runAt: string;
  runBy: string;
  detail?: string | null;
}

export interface ChangePrecheckCheck {
  name: string;
  outcome: "passed" | "failed" | "not-applicable" | "not-supported";
  detail: string;
}

export interface ChangePrecheck {
  status: "not-started" | "in-progress" | "passed" | "failed";
  startedAt?: string | null;
  completedAt?: string | null;
  startedBy?: string | null;
  checks: ChangePrecheckCheck[];
}

export interface ChangeVerificationCheck {
  name: string;
  outcome: "passed" | "failed" | "not-applicable";
  evidence?: string | null;
}

export type ChangeConflictKind =
  | "ci-overlap"
  | "freeze"
  | "blackout"
  | "maintenance-window";

export interface ChangeConflict {
  id: string;
  kind: ChangeConflictKind;
  /** The other change this one overlaps (ci-overlap only). */
  otherChangeNumber?: string | null;
  otherChangeTitle?: string | null;
  sharedCiIds: string[];
  overlapStart: string;
  overlapEnd: string;
  state: "open" | "resolved" | "overridden-with-reason";
  detail: string;
  resolvedBy?: string | null;
  resolvedAt?: string | null;
  overrideReason?: string | null;
}

export type ChangeCalendarEntryKind =
  | "change"
  | "maintenance-window"
  | "blackout"
  | "freeze"
  | "cab-meeting"
  | "approval-deadline";

export interface ChangeCalendarEntry {
  id: string;
  kind: ChangeCalendarEntryKind;
  title: string;
  start: string;
  end: string;
  timezone?: string | null;
  changeNumber?: string | null;
  riskLevel?: ChangeRiskLevel | null;
  lifecycleState?: ChangeLifecycleState | null;
  hasConflict: boolean;
  detail?: string | null;
}

export interface ChangeLink {
  id: string;
  targetType: "change" | "incident" | "problem" | "request";
  targetId: string;
  /** Human-readable number/reference where one exists. For a
   *  problem target this is the stored-unresolved reference
   *  (problems are Step 4). */
  targetNumber?: string | null;
  linkType: "related-to" | "caused-by" | "fixes" | "duplicate-of";
  createdBy: string;
  createdAt: string;
}

export interface ChangeActivity {
  id: string;
  changeId: string;
  changeNumber: string;
  kind:
    | "comment"
    | "work-note"
    | "state-change"
    | "assignment"
    | "approval"
    | "execution"
    | "verification"
    | "system";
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
  linkedIncidentIds: string[];
  /** Stored-unresolved problem references (problems are Step 4). */
  linkedProblemIds: string[];
  linkedRequestIds: string[];
  /** Free-text CI references in Step 3 (no CMDB until Step 4). */
  configurationItemIds: string[];
  noCi: boolean;
  noCiReason?: string | null;
  riskLevel: ChangeRiskLevel;
  riskAssessment: string;
  impactAssessment: string;
  implementationPlan: string;
  verificationPlan: string;
  backoutPlan?: string | null;
  backoutNotApplicable: boolean;
  backoutNotApplicableReason?: string | null;
  scheduledStart?: string | null;
  scheduledEnd?: string | null;
  windowTimezone?: string | null;
  lifecycleState: ChangeLifecycleState;
  approvalState: ChangeApprovalState;
  executionState: ChangeExecutionState;
  verificationState: ChangeVerificationState;
  rollbackState: RollbackState;
  approvalPolicyId?: string | null;
  approvalInstanceId?: string | null;
  /** Embedded approval instance (see the contract-assumption note
   *  above) — null when no approval has been requested. */
  approvalInstance?: ChangeApprovalInstance | null;
  requesterId: string;
  assigneeId?: string | null;
  assignmentGroup?: string | null;
  executedAt?: string | null;
  executedBy?: string | null;
  verifiedAt?: string | null;
  verifiedBy?: string | null;
  executionLog: ChangeExecutionLogEntry[];
  dryRunResult?: DryRunResult | null;
  backupRef?: string | null;
  precheck?: ChangePrecheck | null;
  verificationChecks: ChangeVerificationCheck[];
  verificationEvidence?: string | null;
  conflictCheckedAt?: string | null;
  /** Last conflict check result (empty when no check has run). */
  conflicts: ChangeConflict[];
  links: ChangeLink[];
  customFields: Record<string, IncidentCustomFieldValue>;
  closureNotes?: string | null;
  cancelledReason?: string | null;
  rejectedReason?: string | null;
  failureNote?: string | null;
  createdBy: string;
  createdAt: string;
  updatedBy: string;
  updatedAt: string;
  deletedAt?: string | null;
  deletedBy?: string | null;
}

export interface CreateChangeRequest {
  sessionId: string;
  title: string;
  description?: string;
  changeType: ChangeType;
  origin?: ChangeOrigin;
  templateId?: string;
  templateVersion?: number;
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
  approvalPolicyId?: string;
  assigneeId?: string;
  assignmentGroup?: string;
  /** Custom-field values, keyed by field key. */
  customFields?: Record<string, unknown>;
}

export interface CreateChangeFromIncidentRequest {
  sessionId: string;
  incidentId?: string;
  incidentNumber?: string;
  /** Overrides for the pre-filled values taken from the incident.
   *  Any field not supplied here is pre-filled from the incident
   *  (title, description, affected CIs, urgency/impact context) or
   *  left at the engine default; the change still needs its own
   *  approval for its type. */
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
  approvalPolicyId?: string;
  assigneeId?: string;
  assignmentGroup?: string;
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
  templateId?: string | null;
  templateVersion?: number | null;
  riskLevel?: ChangeRiskLevel;
  riskAssessment?: string;
  impactAssessment?: string;
  implementationPlan?: string;
  verificationPlan?: string;
  backoutPlan?: string | null;
  backoutNotApplicable?: boolean;
  backoutNotApplicableReason?: string | null;
  configurationItemIds?: string[];
  noCi?: boolean;
  noCiReason?: string | null;
  scheduledStart?: string | null;
  scheduledEnd?: string | null;
  windowTimezone?: string | null;
  approvalPolicyId?: string | null;
  assigneeId?: string | null;
  assignmentGroup?: string | null;
}

export interface TransitionChangeRequest {
  sessionId: string;
  id?: string;
  number?: string;
  /** Required (optimistic concurrency). */
  version: number;
  toState: ChangeLifecycleState;
  reason?: string;
}

export interface RequestChangeApprovalRequest {
  sessionId: string;
  id?: string;
  number?: string;
  version: number;
  approvalPolicyId?: string;
}

export interface DecideChangeApprovalRequest {
  sessionId: string;
  id?: string;
  number?: string;
  approvalInstanceId?: string;
  decision: "approve" | "reject";
  /** A reason is required for both approve and reject. */
  reason: string;
}

export interface RevokeChangeApprovalRequest {
  sessionId: string;
  id?: string;
  number?: string;
  version?: number;
  reason: string;
}

export interface ScheduleChangeRequest {
  sessionId: string;
  id?: string;
  number?: string;
  version: number;
  scheduledStart: string;
  scheduledEnd: string;
  windowTimezone: string;
  /** Override an overridable (CI-overlap) conflict, with a reason. */
  overrideConflicts?: boolean;
  overrideReason?: string;
}

export interface CheckChangeConflictsRequest {
  sessionId: string;
  id?: string;
  number?: string;
  scheduledStart: string;
  scheduledEnd: string;
  windowTimezone?: string;
  configurationItemIds?: string[];
}

export interface CheckChangeConflictsResponse {
  conflicts: ChangeConflict[];
  checkedAt: string;
}

export interface CompleteChangePrecheckRequest {
  sessionId: string;
  id?: string;
  number?: string;
  version: number;
  outcome: "passed" | "failed";
  checks?: ChangePrecheckCheck[];
  detail?: string;
}

export interface RecordChangeExecutionRequest {
  sessionId: string;
  id?: string;
  number?: string;
  step: string;
  outcome: "success" | "failed" | "skipped-with-reason";
  detail?: string;
}

export interface VerifyChangeRequest {
  sessionId: string;
  id?: string;
  number?: string;
  version: number;
  checks: ChangeVerificationCheck[];
  evidence?: string;
  reason?: string;
}

export interface AddChangeLinkRequest {
  sessionId: string;
  id?: string;
  number?: string;
  targetType: "change" | "incident" | "problem" | "request";
  toChangeNumber?: string;
  toIncidentNumber?: string;
  /** Stored unresolved (problems are Step 4). */
  toProblemRef?: string;
  toRequestId?: string;
  linkType: "related-to" | "caused-by" | "fixes" | "duplicate-of";
}

export interface ListChangesRequest {
  sessionId: string;
  lifecycleState?: ChangeLifecycleState;
  approvalState?: ChangeApprovalState;
  executionState?: ChangeExecutionState;
  verificationState?: ChangeVerificationState;
  changeType?: ChangeType;
  riskLevel?: ChangeRiskLevel;
  assigneeId?: string;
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
  from: string;
  to: string;
}

/** A standard-change template (change doc §8). Editing creates a
 *  new version; in-flight instances keep theirs. */
export interface ChangeTemplate {
  id: string;
  name: string;
  description: string;
  version: number;
  active: boolean;
  steps: string[];
  verificationPlan: string;
  backoutPlan: string;
  riskLevel: ChangeRiskLevel;
  allowedWindows?: string[];
  allowedCiScope?: string | null;
  approvalPolicyId?: string | null;
  /** Who/what pre-approved the template (CAB or policy decision). */
  preApprovedBy?: string | null;
  preApprovedAt?: string | null;
  createdBy: string;
  createdAt: string;
  updatedAt: string;
}

export interface CreateChangeTemplateRequest {
  sessionId: string;
  name: string;
  description?: string;
  steps: string[];
  verificationPlan?: string;
  backoutPlan?: string;
  riskLevel: ChangeRiskLevel;
  allowedWindows?: string[];
  allowedCiScope?: string;
  approvalPolicyId?: string;
  preApprovedBy?: string;
}

declare global {
  interface Window {
    molecule?: MoleculeApi;
  }
}
