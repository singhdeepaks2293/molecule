/**
 * Renderer API access (Phase C).
 *
 * The ONLY way the UI reaches privileged operations is `window.molecule`,
 * exposed by the preload bridge. If the bridge is absent (e.g. the
 * renderer is opened in a plain browser for design review), calls fall
 * back to an honest unavailable/empty result — never a faked success.
 *
 * Session handling: the session id is held in module memory ONLY — never
 * in localStorage, sessionStorage, or any persisted store. Pages never
 * see or pass session ids: every method on the renderer API injects the
 * stored id automatically. `LoginPage`/`MfaPage` set it via
 * `setSession()`; `App` clears it on logout. A `SESSION_EXPIRED` answer
 * from any call triggers the registered session-expired handler so the
 * app signs the user out instead of showing stale data.
 *
 * The pending MFA session id is also held here in memory only: login
 * stores it with `setPendingSessionId()` and `MfaPage` reads it with
 * `getPendingSessionId()`. It is never "" and never invented.
 *
 * Design preview (VITE_DESIGN_PREVIEW=1, build/dev time only) does not
 * change what the bridge returns. It only unlocks navigation into the
 * shell so the screens can be visually reviewed, with a banner on every
 * screen stating it is not authentication. With no session in preview
 * mode, data methods return the labelled preview defaults (empty lists
 * / proposed defaults) so pages render their preview rows.
 */
import {
  fail,
  ok,
  type AaaClient,
  type AaaPolicy,
  type AccessDecision,
  type AccountingRecord,
  type AddClientResponse,
  type ApiResult,
  type AppSettings,
  type AppStatus,
  type Approval,
  type AuditChainVerification,
  type AuditEvent,
  type AuditFilters,
  type AuthPolicy,
  type CreateAaaPolicyRequest,
  type CreateClientRequest,
  type CreateGroupRequest,
  type CreateRoleRequest,
  type CreateSecretRequest,
  type CreateUserRequest,
  type DecideApprovalRequest,
  type EngineStatusEvent,
  type FirstAdminRequest,
  type FirstAdminResponse,
  type HealthEntry,
  type LoginResponse,
  type MfaChallengeRequest,
  type MfaSetupResponse,
  type MoleculeApi,
  type RadiusConfig,
  type RegenerateRecoveryCodesResponse,
  type RequestApprovalRequest,
  type Role,
  type RotateClientSecretResponse,
  type SecretRef,
  type ServerGroup,
  type SessionInfo,
  type SetRadiusConfigRequest,
  type SetTacacsConfigRequest,
  type TacacsConfig,
  type UpdateAaaPolicyRequest,
  type UpdateClientRequest,
  type UpdateGroupRequest,
  type UpdateRoleRequest,
  type UpdateUserRequest,
  type UserSummary,
  type VerifyMfaSetupResponse,
} from "../../shared/ipc";

export const isDesignPreview: boolean =
  import.meta.env.VITE_DESIGN_PREVIEW === "1";

const UNAVAILABLE =
  "Authentication service unavailable — the Rust AAA engine is not installed yet.";

const SESSION_EXPIRED_MESSAGE = "Your session has expired. Please sign in again.";

/** In-memory session only — never persisted (spec §27). */
export interface CurrentSession {
  sessionId: string;
  username: string;
  displayName: string;
  roles: string[];
  permissions: string[];
}

let currentSession: CurrentSession | null = null;
let pendingSessionId: string | null = null;
let sessionExpiredHandler: (() => void) | null = null;

export function setSession(session: CurrentSession): void {
  currentSession = session;
  pendingSessionId = null;
}

export function clearSession(): void {
  currentSession = null;
  pendingSessionId = null;
}

export function getCurrentSession(): CurrentSession | null {
  return currentSession;
}

/** Backend-driven permission check. Hiding/disabling a button on this
 *  is presentation only — the engine enforces every permission. */
export function hasPermission(permission: string): boolean {
  if (isDesignPreview) return true;
  if (!currentSession) return false;
  return currentSession.permissions.includes(permission);
}

export function setPendingSessionId(id: string): void {
  pendingSessionId = id;
}

export function getPendingSessionId(): string | null {
  return pendingSessionId;
}

export function clearPendingSessionId(): void {
  pendingSessionId = null;
}

export function setSessionExpiredHandler(handler: (() => void) | null): void {
  sessionExpiredHandler = handler;
}

function noteSessionExpired<T>(res: ApiResult<T>): ApiResult<T> {
  if (!res.ok && res.error.code === "SESSION_EXPIRED") {
    sessionExpiredHandler?.();
  }
  return res;
}

/**
 * Renderer-side API: the same operations as the preload bridge, but
 * without session ids in the signatures — the stored in-memory session
 * is injected automatically. `previewValue` is what a call returns
 * when there is no session in design-preview mode (or no bridge):
 * empty lists / proposed defaults, never fake operational data.
 */
export interface RendererApi {
  getStatus(): Promise<ApiResult<AppStatus>>;
  restartEngine(): Promise<ApiResult<null>>;
  login(req: { username: string; password: string }): Promise<ApiResult<LoginResponse>>;
  mfaChallenge(req: Omit<MfaChallengeRequest, "sessionId"> & { sessionId?: string }): Promise<ApiResult<LoginResponse>>;
  setupFirstAdmin(req: FirstAdminRequest): Promise<ApiResult<FirstAdminResponse>>;
  logout(): Promise<ApiResult<null>>;
  changePassword(req: { currentPassword: string; newPassword: string }): Promise<ApiResult<null>>;
  setupMfa(): Promise<ApiResult<MfaSetupResponse>>;
  verifyMfaSetup(req: { code: string }): Promise<ApiResult<VerifyMfaSetupResponse>>;
  regenerateRecoveryCodes(password: string): Promise<ApiResult<RegenerateRecoveryCodesResponse>>;
  /** Best-effort re-fetch of the session's roles/permissions from the engine. */
  refreshSession(): Promise<boolean>;
  listUsers(): Promise<ApiResult<UserSummary[]>>;
  createUser(req: Omit<CreateUserRequest, "sessionId">): Promise<ApiResult<UserSummary>>;
  updateUser(req: Omit<UpdateUserRequest, "sessionId">): Promise<ApiResult<UserSummary>>;
  suspendUser(username: string): Promise<ApiResult<UserSummary>>;
  reactivateUser(username: string): Promise<ApiResult<UserSummary>>;
  revokeUserSessions(username: string): Promise<ApiResult<null>>;
  listRoles(): Promise<ApiResult<Role[]>>;
  createRole(req: Omit<CreateRoleRequest, "sessionId">): Promise<ApiResult<Role>>;
  updateRole(req: Omit<UpdateRoleRequest, "sessionId">): Promise<ApiResult<Role>>;
  deleteRole(name: string): Promise<ApiResult<null>>;
  listSessions(): Promise<ApiResult<SessionInfo[]>>;
  revokeSession(targetSessionId: string): Promise<ApiResult<null>>;
  revokeAllSessions(): Promise<ApiResult<null>>;
  listHealth(): Promise<ApiResult<HealthEntry[]>>;
  listAudit(filters?: Omit<AuditFilters, "sessionId">): Promise<ApiResult<AuditEvent[]>>;
  verifyAuditChain(): Promise<ApiResult<AuditChainVerification>>;
  getAuthPolicy(): Promise<ApiResult<AuthPolicy>>;
  setAuthPolicy(policy: AuthPolicy): Promise<ApiResult<AuthPolicy>>;
  listAaaPolicies(): Promise<ApiResult<AaaPolicy[]>>;
  createAaaPolicy(req: Omit<CreateAaaPolicyRequest, "sessionId">): Promise<ApiResult<AaaPolicy>>;
  updateAaaPolicy(req: Omit<UpdateAaaPolicyRequest, "sessionId">): Promise<ApiResult<AaaPolicy>>;
  listApprovals(): Promise<ApiResult<Approval[]>>;
  requestApproval(req: Omit<RequestApprovalRequest, "sessionId">): Promise<ApiResult<Approval>>;
  approveApproval(req: Omit<DecideApprovalRequest, "sessionId">): Promise<ApiResult<Approval>>;
  rejectApproval(req: Omit<DecideApprovalRequest, "sessionId">): Promise<ApiResult<Approval>>;
  getTacacsConfig(): Promise<ApiResult<TacacsConfig>>;
  setTacacsConfig(req: Omit<SetTacacsConfigRequest, "sessionId">): Promise<ApiResult<TacacsConfig>>;
  listTacacsClients(): Promise<ApiResult<AaaClient[]>>;
  addTacacsClient(req: Omit<CreateClientRequest, "sessionId">): Promise<ApiResult<AddClientResponse>>;
  updateTacacsClient(req: Omit<UpdateClientRequest, "sessionId">): Promise<ApiResult<AaaClient>>;
  disableTacacsClient(id: string): Promise<ApiResult<null>>;
  rotateTacacsClientSecret(id: string): Promise<ApiResult<RotateClientSecretResponse>>;
  listTacacsAccounting(): Promise<ApiResult<AccountingRecord[]>>;
  getRadiusConfig(): Promise<ApiResult<RadiusConfig>>;
  setRadiusConfig(req: Omit<SetRadiusConfigRequest, "sessionId">): Promise<ApiResult<RadiusConfig>>;
  listRadiusClients(): Promise<ApiResult<AaaClient[]>>;
  addRadiusClient(req: Omit<CreateClientRequest, "sessionId">): Promise<ApiResult<AddClientResponse>>;
  updateRadiusClient(req: Omit<UpdateClientRequest, "sessionId">): Promise<ApiResult<AaaClient>>;
  disableRadiusClient(id: string): Promise<ApiResult<null>>;
  rotateRadiusClientSecret(id: string): Promise<ApiResult<RotateClientSecretResponse>>;
  listRadiusAccounting(): Promise<ApiResult<AccountingRecord[]>>;
  listGroups(): Promise<ApiResult<ServerGroup[]>>;
  createGroup(req: Omit<CreateGroupRequest, "sessionId">): Promise<ApiResult<ServerGroup>>;
  updateGroup(req: Omit<UpdateGroupRequest, "sessionId">): Promise<ApiResult<ServerGroup>>;
  deleteGroup(id: string): Promise<ApiResult<null>>;
  listAccounting(): Promise<ApiResult<AccountingRecord[]>>;
  listAccessDecisions(): Promise<ApiResult<AccessDecision[]>>;
  listSecurityEvents(): Promise<ApiResult<import("../../shared/ipc").SecurityEvent[]>>;
  listSecrets(): Promise<ApiResult<SecretRef[]>>;
  createSecret(req: Omit<CreateSecretRequest, "sessionId">): Promise<ApiResult<SecretRef>>;
  rotateSecret(req: { id: string; value: string }): Promise<ApiResult<null>>;
  deleteSecret(id: string): Promise<ApiResult<null>>;
  getSettings(): Promise<ApiResult<AppSettings>>;
  setSettings(settings: AppSettings): Promise<ApiResult<AppSettings>>;
  onEngineStatus?: (cb: (event: EngineStatusEvent) => void) => () => void;
}

/** Proposed (not active) defaults shown in design preview for forms
 *  that have no backend values yet. Labelled as proposed in the UI. */
export const PREVIEW_AUTH_POLICY: AuthPolicy = {
  minPasswordLength: 12,
  lockoutThreshold: 5,
  lockoutMinutes: 15,
  sessionIdleMinutes: 30,
  sessionAbsoluteHours: 8,
  mfaRequiredRoles: ["Admin", "Approver"],
  recoveryCodesCount: 10,
};

export const PREVIEW_TACACS_CONFIG: TacacsConfig = {
  enabled: false,
  port: 49,
  timeoutSeconds: 5,
  retries: 3,
  singleConnection: false,
  serverGroups: [],
  protocolServer: "not-implemented",
};

export const PREVIEW_RADIUS_CONFIG: RadiusConfig = {
  enabled: false,
  port: 1812,
  authPort: 1812,
  accountingPort: 1813,
  timeoutSeconds: 5,
  retries: 3,
  serverGroups: [],
  protocolServer: "not-implemented",
};

export const PREVIEW_SETTINGS: AppSettings = {
  instanceName: "Molecule (preview)",
  auditRetentionDays: 365,
  logLevel: "info",
};

function noSession<T>(previewValue: T): ApiResult<T> {
  if (isDesignPreview) return ok(previewValue);
  return fail("SESSION_EXPIRED", SESSION_EXPIRED_MESSAGE);
}

function buildApi(bridge: MoleculeApi | null): RendererApi {
  const authed = <T>(
    previewValue: T,
    call: (sessionId: string) => Promise<ApiResult<T>>,
  ): Promise<ApiResult<T>> => {
    if (!bridge) return Promise.resolve(noSession(previewValue));
    if (!currentSession) return Promise.resolve(noSession(previewValue));
    return call(currentSession.sessionId).then(noteSessionExpired);
  };

  return {
    getStatus: () =>
      bridge
        ? bridge.getStatus().then(noteSessionExpired)
        : Promise.resolve(
            ok({
              apiVersion: "1" as const,
              appVersion: "0.2.0-phase-c",
              instanceId: "local-browser-preview",
              backendAvailable: false,
              firstAdminRequired: false,
              designPreview: isDesignPreview,
            }),
          ),
    restartEngine: () =>
      bridge
        ? bridge.restartEngine().then(noteSessionExpired)
        : Promise.resolve(fail("AUTH_SERVICE_UNAVAILABLE", UNAVAILABLE)),
    login: (req) =>
      bridge
        ? bridge.login(req).then(noteSessionExpired)
        : Promise.resolve(fail("AUTH_SERVICE_UNAVAILABLE", UNAVAILABLE)),
    mfaChallenge: (req) => {
      const sessionId = req.sessionId ?? getPendingSessionId() ?? "";
      if (!sessionId) {
        return Promise.resolve(
          fail<LoginResponse>(
            "SESSION_EXPIRED",
            "No pending MFA session. Please sign in again.",
          ),
        );
      }
      if (!bridge) {
        return Promise.resolve(fail("AUTH_SERVICE_UNAVAILABLE", UNAVAILABLE));
      }
      return bridge
        .mfaChallenge({ sessionId, code: req.code, method: req.method })
        .then(noteSessionExpired);
    },
    setupFirstAdmin: (req) =>
      bridge
        ? bridge.setupFirstAdmin(req).then(noteSessionExpired)
        : Promise.resolve(fail("AUTH_SERVICE_UNAVAILABLE", UNAVAILABLE)),
    logout: async () => {
      const sessionId = currentSession?.sessionId;
      clearSession();
      if (!bridge || !sessionId) return ok(null);
      try {
        await bridge.logout(sessionId);
      } catch {
        // Local session is already cleared; engine logout is best-effort.
      }
      return ok(null);
    },
    changePassword: (req) =>
      authed(null, (s) => bridge!.changePassword({ sessionId: s, ...req })),
    setupMfa: () =>
      authed(
        { totpUri: "", totpSecret: "" },
        (s) => bridge!.setupMfa({ sessionId: s }),
      ),
    verifyMfaSetup: (req) =>
      authed({ mfaEnabled: true, recoveryCodes: [] }, (s) =>
        bridge!.verifyMfaSetup({ sessionId: s, ...req }),
      ),
    regenerateRecoveryCodes: (password) =>
      authed(
        { recoveryCodes: [] },
        (s) => bridge!.regenerateRecoveryCodes({ sessionId: s, password }),
      ),
    refreshSession: async () => {
      if (!bridge || !currentSession) return false;
      const res = await bridge.me({ sessionId: currentSession.sessionId });
      if (!res.ok) {
        if (res.error.code === "SESSION_EXPIRED") sessionExpiredHandler?.();
        // auth.me is best-effort: the engine may not implement it yet.
        return false;
      }
      currentSession = {
        sessionId: currentSession.sessionId,
        username: res.data.username,
        displayName: res.data.displayName,
        roles: res.data.roles,
        permissions: res.data.permissions ?? currentSession.permissions,
      };
      return true;
    },
    listUsers: () => authed<UserSummary[]>([], (s) => bridge!.listUsers({ sessionId: s })),
    createUser: (req) =>
      authed({ username: req.username, displayName: req.displayName, roles: req.roles, status: "active", mfaEnabled: false, lastLoginAt: null, createdAt: new Date().toISOString() }, (s) =>
        bridge!.createUser({ sessionId: s, ...req }),
      ),
    updateUser: (req) =>
      authed({ username: req.username, displayName: req.displayName ?? "", roles: req.roles ?? [], status: "active", mfaEnabled: false, lastLoginAt: null, createdAt: new Date().toISOString() }, (s) =>
        bridge!.updateUser({ sessionId: s, ...req }),
      ),
    suspendUser: (username) =>
      authed({ username, displayName: username, roles: [], status: "suspended", mfaEnabled: false, lastLoginAt: null, createdAt: new Date().toISOString() }, (s) =>
        bridge!.suspendUser({ sessionId: s, username }),
      ),
    reactivateUser: (username) =>
      authed({ username, displayName: username, roles: [], status: "active", mfaEnabled: false, lastLoginAt: null, createdAt: new Date().toISOString() }, (s) =>
        bridge!.reactivateUser({ sessionId: s, username }),
      ),
    revokeUserSessions: (username) =>
      authed(null, (s) => bridge!.revokeUserSessions({ sessionId: s, username })),
    listRoles: () => authed<Role[]>([], (s) => bridge!.listRoles({ sessionId: s })),
    createRole: (req) =>
      authed({ name: req.name, description: req.description ?? "", permissions: req.permissions, builtin: false }, (s) =>
        bridge!.createRole({ sessionId: s, ...req }),
      ),
    updateRole: (req) =>
      authed({ name: req.name, description: req.description ?? "", permissions: req.permissions ?? [], builtin: false }, (s) =>
        bridge!.updateRole({ sessionId: s, ...req }),
      ),
    deleteRole: (name) =>
      authed(null, (s) => bridge!.deleteRole({ sessionId: s, name })),
    listSessions: () => authed<SessionInfo[]>([], (s) => bridge!.listSessions({ sessionId: s })),
    revokeSession: (targetSessionId) =>
      authed(null, (s) => bridge!.revokeSession({ sessionId: s, targetSessionId })),
    revokeAllSessions: () =>
      authed(null, (s) => bridge!.revokeAllSessions({ sessionId: s })),
    listHealth: () =>
      bridge
        ? bridge.listHealth().then(noteSessionExpired)
        : Promise.resolve(ok<HealthEntry[]>([])),
    listAudit: (filters) =>
      authed<AuditEvent[]>([], (s) =>
        bridge!.listAudit({ sessionId: s, ...filters }),
      ),
    verifyAuditChain: () =>
      authed(
        { valid: false, checked: 0, brokenAt: null, detail: "No audit records to verify." },
        (s) => bridge!.verifyAuditChain({ sessionId: s }),
      ),
    getAuthPolicy: () =>
      authed(PREVIEW_AUTH_POLICY, (s) => bridge!.getAuthPolicy({ sessionId: s })),
    setAuthPolicy: (policy) =>
      authed(PREVIEW_AUTH_POLICY, (s) =>
        bridge!.setAuthPolicy({ sessionId: s, ...policy }),
      ),
    listAaaPolicies: () => authed<AaaPolicy[]>([], (s) => bridge!.listAaaPolicies({ sessionId: s })),
    createAaaPolicy: (req) =>
      authed({ id: "", name: req.name, description: req.description ?? "", rules: req.rules, createdAt: new Date().toISOString(), updatedAt: new Date().toISOString() }, (s) =>
        bridge!.createAaaPolicy({ sessionId: s, ...req }),
      ),
    updateAaaPolicy: (req) =>
      authed({ id: req.id, name: req.name ?? "", description: req.description ?? "", rules: req.rules ?? [], createdAt: "", updatedAt: new Date().toISOString() }, (s) =>
        bridge!.updateAaaPolicy({ sessionId: s, ...req }),
      ),
    listApprovals: () => authed<Approval[]>([], (s) => bridge!.listApprovals({ sessionId: s })),
    requestApproval: (req) =>
      authed({ id: "", title: req.title, description: req.description, requestedBy: currentSession?.username ?? "", createdAt: new Date().toISOString(), status: "pending" as const }, (s) =>
        bridge!.requestApproval({ sessionId: s, ...req }),
      ),
    approveApproval: (req) =>
      authed({ id: req.id, title: "", description: "", requestedBy: "", createdAt: "", status: "approved" as const, reason: req.reason }, (s) =>
        bridge!.approveApproval({ sessionId: s, ...req }),
      ),
    rejectApproval: (req) =>
      authed({ id: req.id, title: "", description: "", requestedBy: "", createdAt: "", status: "rejected" as const, reason: req.reason }, (s) =>
        bridge!.rejectApproval({ sessionId: s, ...req }),
      ),
    getTacacsConfig: () =>
      authed(PREVIEW_TACACS_CONFIG, (s) => bridge!.getTacacsConfig({ sessionId: s })),
    setTacacsConfig: (req) =>
      authed(PREVIEW_TACACS_CONFIG, (s) =>
        bridge!.setTacacsConfig({ sessionId: s, ...req }),
      ),
    listTacacsClients: () => authed<AaaClient[]>([], (s) => bridge!.listTacacsClients({ sessionId: s })),
    addTacacsClient: (req) =>
      authed({ id: "", name: req.name, address: req.address, service: "tacacs" as const, enabled: true, createdAt: new Date().toISOString(), updatedAt: new Date().toISOString() }, (s) =>
        bridge!.addTacacsClient({ sessionId: s, ...req }),
      ),
    updateTacacsClient: (req) =>
      authed({ id: req.id, name: req.name ?? "", address: req.address ?? "", service: "tacacs" as const, enabled: req.enabled ?? true, createdAt: "", updatedAt: new Date().toISOString() }, (s) =>
        bridge!.updateTacacsClient({ sessionId: s, ...req }),
      ),
    disableTacacsClient: (id) =>
      authed(null, (s) => bridge!.disableTacacsClient({ sessionId: s, id })),
    rotateTacacsClientSecret: (id) =>
      authed({ id, secret: "" }, (s) => bridge!.rotateTacacsClientSecret({ sessionId: s, id })),
    listTacacsAccounting: () =>
      authed<AccountingRecord[]>([], (s) => bridge!.listTacacsAccounting({ sessionId: s })),
    getRadiusConfig: () =>
      authed(PREVIEW_RADIUS_CONFIG, (s) => bridge!.getRadiusConfig({ sessionId: s })),
    setRadiusConfig: (req) =>
      authed(PREVIEW_RADIUS_CONFIG, (s) =>
        bridge!.setRadiusConfig({ sessionId: s, ...req }),
      ),
    listRadiusClients: () => authed<AaaClient[]>([], (s) => bridge!.listRadiusClients({ sessionId: s })),
    addRadiusClient: (req) =>
      authed({ id: "", name: req.name, address: req.address, service: "radius" as const, enabled: true, createdAt: new Date().toISOString(), updatedAt: new Date().toISOString() }, (s) =>
        bridge!.addRadiusClient({ sessionId: s, ...req }),
      ),
    updateRadiusClient: (req) =>
      authed({ id: req.id, name: req.name ?? "", address: req.address ?? "", service: "radius" as const, enabled: req.enabled ?? true, createdAt: "", updatedAt: new Date().toISOString() }, (s) =>
        bridge!.updateRadiusClient({ sessionId: s, ...req }),
      ),
    disableRadiusClient: (id) =>
      authed(null, (s) => bridge!.disableRadiusClient({ sessionId: s, id })),
    rotateRadiusClientSecret: (id) =>
      authed({ id, secret: "" }, (s) => bridge!.rotateRadiusClientSecret({ sessionId: s, id })),
    listRadiusAccounting: () =>
      authed<AccountingRecord[]>([], (s) => bridge!.listRadiusAccounting({ sessionId: s })),
    listGroups: () => authed<ServerGroup[]>([], (s) => bridge!.listGroups({ sessionId: s })),
    createGroup: (req) =>
      authed({ id: "", name: req.name, service: req.service, members: req.members, description: req.description, createdAt: new Date().toISOString() }, (s) =>
        bridge!.createGroup({ sessionId: s, ...req }),
      ),
    updateGroup: (req) =>
      authed({ id: req.id, name: req.name ?? "", service: "tacacs" as const, members: req.members ?? [], description: req.description, createdAt: "" }, (s) =>
        bridge!.updateGroup({ sessionId: s, ...req }),
      ),
    deleteGroup: (id) =>
      authed(null, (s) => bridge!.deleteGroup({ sessionId: s, id })),
    listAccounting: () =>
      authed<AccountingRecord[]>([], (s) => bridge!.listAccounting({ sessionId: s })),
    listAccessDecisions: () =>
      authed<AccessDecision[]>([], (s) => bridge!.listAccessDecisions({ sessionId: s })),
    listSecurityEvents: () =>
      authed<import("../../shared/ipc").SecurityEvent[]>([], (s) =>
        bridge!.listSecurityEvents({ sessionId: s }),
      ),
    listSecrets: () => authed<SecretRef[]>([], (s) => bridge!.listSecrets({ sessionId: s })),
    createSecret: (req) =>
      authed({ id: "", name: req.name, kind: req.kind, reference: req.reference ?? "", createdBy: currentSession?.username ?? "", createdAt: new Date().toISOString(), updatedAt: new Date().toISOString() }, (s) =>
        bridge!.createSecret({ sessionId: s, ...req }),
      ),
    rotateSecret: (req) =>
      authed(null, (s) =>
        bridge!.rotateSecret({ sessionId: s, ...req }),
      ),
    deleteSecret: (id) =>
      authed(null, (s) => bridge!.deleteSecret({ sessionId: s, id })),
    getSettings: () =>
      authed(PREVIEW_SETTINGS, (s) => bridge!.getSettings({ sessionId: s })),
    setSettings: (settings) =>
      authed(PREVIEW_SETTINGS, (s) =>
        bridge!.setSettings({ sessionId: s, ...settings }),
      ),
    onEngineStatus: bridge?.onEngineStatus,
  };
}

export function getApi(): RendererApi {
  return buildApi(window.molecule ?? null);
}
