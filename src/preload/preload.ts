import { contextBridge, ipcRenderer } from "electron";
import type {
  ApiResult,
  AppStatus,
  AuditChainVerification,
  AuditEvent,
  AuditFilters,
  AaaClient,
  AaaPolicy,
  AccessDecision,
  AccountingRecord,
  AddClientResponse,
  Approval,
  AppSettings,
  AuthPolicy,
  ChangePasswordRequest,
  CreateAaaPolicyRequest,
  CreateClientRequest,
  CreateGroupRequest,
  CreateRoleRequest,
  CreateSecretRequest,
  CreateUserRequest,
  DecideApprovalRequest,
  EngineStatusEvent,
  FirstAdminRequest,
  FirstAdminResponse,
  HealthEntry,
  LoginRequest,
  LoginResponse,
  MfaChallengeRequest,
  MfaSetupResponse,
  MoleculeApi,
  MoleculeMethod,
  RadiusConfig,
  RegenerateRecoveryCodesRequest,
  RegenerateRecoveryCodesResponse,
  Role,
  RotateClientSecretResponse,
  SecretRef,
  SecurityEvent,
  ServerGroup,
  SessionInfo,
  SetRadiusConfigRequest,
  SetTacacsConfigRequest,
  TacacsConfig,
  UpdateAaaPolicyRequest,
  UpdateClientRequest,
  UpdateGroupRequest,
  UpdateRoleRequest,
  UpdateUserRequest,
  UserSummary,
  VerifyMfaSetupRequest,
  VerifyMfaSetupResponse,
  RequestApprovalRequest,
} from "../shared/ipc";

/**
 * Restricted preload bridge (spec §2). Only the explicitly listed
 * operations are exposed. The renderer gets no direct database access,
 * no secret access, and no Node/Electron internals. Session ids are
 * passed through as opaque values the renderer holds in memory only;
 * the engine is the sole authority that validates them.
 */
function invoke<T>(
  method: MoleculeMethod,
  params?: Record<string, unknown>,
): Promise<ApiResult<T>> {
  return ipcRenderer.invoke("molecule:invoke", method, params) as Promise<
    ApiResult<T>
  >;
}

const api: MoleculeApi = {
  getStatus: () => invoke<AppStatus>("app.getStatus"),
  restartEngine: () => invoke<null>("app.restartEngine"),
  login: (req: LoginRequest) =>
    invoke<LoginResponse>("auth.login", { ...req }),
  mfaChallenge: (req: MfaChallengeRequest) =>
    invoke<LoginResponse>("auth.mfaChallenge", { ...req }),
  setupFirstAdmin: (req: FirstAdminRequest) =>
    invoke<FirstAdminResponse>("auth.setupFirstAdmin", { ...req }),
  logout: (sessionId: string) =>
    invoke<null>("auth.logout", { sessionId }),
  changePassword: (req: ChangePasswordRequest) =>
    invoke<null>("auth.changePassword", { ...req }),
  setupMfa: (req: { sessionId: string }) =>
    invoke<MfaSetupResponse>("auth.setupMfa", { ...req }),
  verifyMfaSetup: (req: VerifyMfaSetupRequest) =>
    invoke<VerifyMfaSetupResponse>("auth.verifyMfaSetup", { ...req }),
  regenerateRecoveryCodes: (req: RegenerateRecoveryCodesRequest) =>
    invoke<RegenerateRecoveryCodesResponse>("auth.regenerateRecoveryCodes", { ...req }),
  me: (req: { sessionId: string }) =>
    invoke<LoginResponse>("auth.me", { ...req }),
  listUsers: (req: { sessionId: string }) =>
    invoke<UserSummary[]>("users.list", { ...req }),
  createUser: (req: CreateUserRequest) =>
    invoke<UserSummary>("users.create", { ...req }),
  updateUser: (req: UpdateUserRequest) =>
    invoke<UserSummary>("users.update", { ...req }),
  suspendUser: (req: { sessionId: string; username: string }) =>
    invoke<UserSummary>("users.suspend", { ...req }),
  reactivateUser: (req: { sessionId: string; username: string }) =>
    invoke<UserSummary>("users.reactivate", { ...req }),
  revokeUserSessions: (req: { sessionId: string; username: string }) =>
    invoke<null>("users.revokeSessions", { ...req }),
  listRoles: (req: { sessionId: string }) =>
    invoke<Role[]>("roles.list", { ...req }),
  createRole: (req: CreateRoleRequest) =>
    invoke<Role>("roles.create", { ...req }),
  updateRole: (req: UpdateRoleRequest) =>
    invoke<Role>("roles.update", { ...req }),
  deleteRole: (req: { sessionId: string; name: string }) =>
    invoke<null>("roles.delete", { ...req }),
  listSessions: (req: { sessionId: string }) =>
    invoke<SessionInfo[]>("sessions.list", { ...req }),
  revokeSession: (req: { sessionId: string; targetSessionId: string }) =>
    invoke<null>("sessions.revoke", { ...req }),
  revokeAllSessions: (req: { sessionId: string }) =>
    invoke<null>("sessions.revokeAll", { ...req }),
  listHealth: () => invoke<HealthEntry[]>("health.list"),
  listAudit: (req: AuditFilters) =>
    invoke<AuditEvent[]>("audit.list", { ...req }),
  verifyAuditChain: (req: { sessionId: string }) =>
    invoke<AuditChainVerification>("audit.verifyChain", { ...req }),
  getAuthPolicy: (req: { sessionId: string }) =>
    invoke<AuthPolicy>("policies.getAuth", { ...req }),
  setAuthPolicy: (req: AuthPolicy & { sessionId: string }) =>
    invoke<AuthPolicy>("policies.setAuth", { ...req }),
  listAaaPolicies: (req: { sessionId: string }) =>
    invoke<AaaPolicy[]>("aaa.policies.list", { ...req }),
  createAaaPolicy: (req: CreateAaaPolicyRequest) =>
    invoke<AaaPolicy>("aaa.policies.create", { ...req }),
  updateAaaPolicy: (req: UpdateAaaPolicyRequest) =>
    invoke<AaaPolicy>("aaa.policies.update", { ...req }),
  listApprovals: (req: { sessionId: string }) =>
    invoke<Approval[]>("aaa.approvals.list", { ...req }),
  requestApproval: (req: RequestApprovalRequest) =>
    invoke<Approval>("aaa.approvals.request", { ...req }),
  approveApproval: (req: DecideApprovalRequest) =>
    invoke<Approval>("aaa.approvals.approve", { ...req }),
  rejectApproval: (req: DecideApprovalRequest) =>
    invoke<Approval>("aaa.approvals.reject", { ...req }),
  getTacacsConfig: (req: { sessionId: string }) =>
    invoke<TacacsConfig>("aaa.tacacs.getConfig", { ...req }),
  setTacacsConfig: (req: SetTacacsConfigRequest) =>
    invoke<TacacsConfig>("aaa.tacacs.setConfig", { ...req }),
  listTacacsClients: (req: { sessionId: string }) =>
    invoke<AaaClient[]>("aaa.tacacs.listClients", { ...req }),
  addTacacsClient: (req: CreateClientRequest) =>
    invoke<AddClientResponse>("aaa.tacacs.addClient", { ...req }),
  updateTacacsClient: (req: UpdateClientRequest) =>
    invoke<AaaClient>("aaa.tacacs.updateClient", { ...req }),
  disableTacacsClient: (req: { sessionId: string; id: string }) =>
    invoke<null>("aaa.tacacs.disableClient", { ...req }),
  rotateTacacsClientSecret: (req: { sessionId: string; id: string }) =>
    invoke<RotateClientSecretResponse>("aaa.tacacs.rotateClientSecret", { ...req }),
  listTacacsAccounting: (req: { sessionId: string }) =>
    invoke<AccountingRecord[]>("aaa.tacacs.listAccounting", { ...req }),
  getRadiusConfig: (req: { sessionId: string }) =>
    invoke<RadiusConfig>("aaa.radius.getConfig", { ...req }),
  setRadiusConfig: (req: SetRadiusConfigRequest) =>
    invoke<RadiusConfig>("aaa.radius.setConfig", { ...req }),
  listRadiusClients: (req: { sessionId: string }) =>
    invoke<AaaClient[]>("aaa.radius.listClients", { ...req }),
  addRadiusClient: (req: CreateClientRequest) =>
    invoke<AddClientResponse>("aaa.radius.addClient", { ...req }),
  updateRadiusClient: (req: UpdateClientRequest) =>
    invoke<AaaClient>("aaa.radius.updateClient", { ...req }),
  disableRadiusClient: (req: { sessionId: string; id: string }) =>
    invoke<null>("aaa.radius.disableClient", { ...req }),
  rotateRadiusClientSecret: (req: { sessionId: string; id: string }) =>
    invoke<RotateClientSecretResponse>("aaa.radius.rotateClientSecret", { ...req }),
  listRadiusAccounting: (req: { sessionId: string }) =>
    invoke<AccountingRecord[]>("aaa.radius.listAccounting", { ...req }),
  listGroups: (req: { sessionId: string }) =>
    invoke<ServerGroup[]>("aaa.groups.list", { ...req }),
  createGroup: (req: CreateGroupRequest) =>
    invoke<ServerGroup>("aaa.groups.create", { ...req }),
  updateGroup: (req: UpdateGroupRequest) =>
    invoke<ServerGroup>("aaa.groups.update", { ...req }),
  deleteGroup: (req: { sessionId: string; id: string }) =>
    invoke<null>("aaa.groups.delete", { ...req }),
  listAccounting: (req: { sessionId: string }) =>
    invoke<AccountingRecord[]>("aaa.accounting.list", { ...req }),
  listAccessDecisions: (req: { sessionId: string }) =>
    invoke<AccessDecision[]>("aaa.accessDecisions.list", { ...req }),
  listSecurityEvents: (req: { sessionId: string }) =>
    invoke<SecurityEvent[]>("aaa.securityEvents.list", { ...req }),
  listSecrets: (req: { sessionId: string }) =>
    invoke<SecretRef[]>("aaa.secrets.list", { ...req }),
  createSecret: (req: CreateSecretRequest) =>
    invoke<SecretRef>("aaa.secrets.create", { ...req }),
  rotateSecret: (req: { sessionId: string; id: string; value: string }) =>
    invoke<null>("aaa.secrets.rotate", { ...req }),
  deleteSecret: (req: { sessionId: string; id: string }) =>
    invoke<null>("aaa.secrets.delete", { ...req }),
  getSettings: (req: { sessionId: string }) =>
    invoke<AppSettings>("settings.get", { ...req }),
  setSettings: (req: AppSettings & { sessionId: string }) =>
    invoke<AppSettings>("settings.set", { ...req }),
  onEngineStatus: (cb: (event: EngineStatusEvent) => void) => {
    const listener = (_event: unknown, payload: EngineStatusEvent) => cb(payload);
    ipcRenderer.on("molecule:engine-status", listener);
    return () => {
      ipcRenderer.removeListener("molecule:engine-status", listener);
    };
  },
};

contextBridge.exposeInMainWorld("molecule", api);
