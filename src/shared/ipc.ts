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
  | "settings.set";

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
  /** Subscribe to engine lifecycle events pushed from main. Optional: absent in a plain browser. */
  onEngineStatus?: (
    cb: (event: EngineStatusEvent) => void,
  ) => () => void;
}

declare global {
  interface Window {
    molecule?: MoleculeApi;
  }
}
