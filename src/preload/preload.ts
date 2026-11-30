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
  CreateChangeFromIncidentRequest,
  CreateChangeRequest,
  CreateChangeTemplateRequest,
  CreateClientRequest,
  CreateGroupRequest,
  CreateRoleRequest,
  CreateSecretRequest,
  CreateUserRequest,
  CreateIncidentRequest,
  CreateCustomFieldRequest,
  Change,
  ChangeActivity,
  ChangeAttachment,
  ChangeCalendarEntry,
  ChangeLink,
  ChangeTemplate,
  CheckChangeConflictsRequest,
  CheckChangeConflictsResponse,
  CompleteChangePrecheckRequest,
  CustomFieldDefinition,
  CustomFieldMigrationReport,
  DecideApprovalRequest,
  DecideChangeApprovalRequest,
  EngineStatusEvent,
  FirstAdminRequest,
  FirstAdminResponse,
  HealthEntry,
  Incident,
  IncidentActivity,
  IncidentAttachment,
  IncidentLink,
  IncidentPriority,
  IncidentResolutionCode,
  ListChangesRequest,
  ListChangesResponse,
  ListChangeCalendarRequest,
  ListIncidentsRequest,
  ListIncidentsResponse,
  AddChangeLinkRequest,
  RecordChangeExecutionRequest,
  RequestChangeApprovalRequest,
  RevokeChangeApprovalRequest,
  ScheduleChangeRequest,
  TransitionChangeRequest,
  UpdateChangeRequest,
  VerifyChangeRequest,
  LoginRequest,
  LoginResponse,
  MfaChallengeRequest,
  MfaSetupResponse,
  MoleculeApi,
  MoleculeMethod,
  OutboxDispatchResult,
  OutboxEvent,
  OutboxStatus,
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
  UpdateCustomFieldRequest,
  UpdateGroupRequest,
  UpdateIncidentRequest,
  UpdateRoleRequest,
  UpdateUserRequest,
  UserSummary,
  VerifyMfaSetupRequest,
  VerifyMfaSetupResponse,
  RequestApprovalRequest,
  TransitionIncidentRequest,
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
  // ----- ITSM Step 2: native incident management (pass-throughs only;
  // the Rust engine is the sole authority — see src/shared/ipc.ts). -----
  listIncidents: (req: ListIncidentsRequest) =>
    invoke<ListIncidentsResponse>("itsm.incident.list", { ...req }),
  getIncident: (req: { sessionId: string; id?: string; number?: string; includeDeleted?: boolean }) =>
    invoke<Incident>("itsm.incident.get", { ...req }),
  createIncident: (req: CreateIncidentRequest) =>
    invoke<Incident>("itsm.incident.create", { ...req }),
  updateIncident: (req: UpdateIncidentRequest) =>
    invoke<Incident>("itsm.incident.update", { ...req }),
  transitionIncident: (req: TransitionIncidentRequest) =>
    invoke<Incident>("itsm.incident.transition", { ...req }),
  assignIncident: (req: { sessionId: string; id?: string; number?: string; version: number; assigneeId?: string | null; assignmentGroup?: string | null }) =>
    invoke<Incident>("itsm.incident.assign", { ...req }),
  escalateIncident: (req: { sessionId: string; id?: string; number?: string; version: number; reason: string; toPriority?: IncidentPriority; assigneeId?: string | null; assignmentGroup?: string | null }) =>
    invoke<Incident>("itsm.incident.escalate", { ...req }),
  resolveIncident: (req: { sessionId: string; id?: string; number?: string; version: number; resolutionCode: IncidentResolutionCode; resolutionNotes?: string; duplicateOfId?: string; reason?: string }) =>
    invoke<Incident>("itsm.incident.resolve", { ...req }),
  closeIncident: (req: { sessionId: string; id?: string; number?: string; version: number; reason: string }) =>
    invoke<Incident>("itsm.incident.close", { ...req }),
  reopenIncident: (req: { sessionId: string; id?: string; number?: string; version: number; reason: string }) =>
    invoke<Incident>("itsm.incident.reopen", { ...req }),
  cancelIncident: (req: { sessionId: string; id?: string; number?: string; version: number; reason: string }) =>
    invoke<Incident>("itsm.incident.cancel", { ...req }),
  declareMajorIncident: (req: { sessionId: string; id?: string; number?: string; version: number; managerId: string; reason: string }) =>
    invoke<Incident>("itsm.incident.declareMajor", { ...req }),
  clearMajorIncident: (req: { sessionId: string; id?: string; number?: string; version: number; reason: string }) =>
    invoke<Incident>("itsm.incident.clearMajor", { ...req }),
  addIncidentComment: (req: { sessionId: string; id?: string; number?: string; body: string; visibility?: "internal" | "requester-visible" }) =>
    invoke<IncidentActivity>("itsm.incident.addComment", { ...req }),
  addIncidentWorkNote: (req: { sessionId: string; id?: string; number?: string; body: string }) =>
    invoke<IncidentActivity>("itsm.incident.addWorkNote", { ...req }),
  addIncidentWatcher: (req: { sessionId: string; id?: string; number?: string; userId: string }) =>
    invoke<Incident>("itsm.incident.addWatcher", { ...req }),
  removeIncidentWatcher: (req: { sessionId: string; id?: string; number?: string; userId: string }) =>
    invoke<Incident>("itsm.incident.removeWatcher", { ...req }),
  addIncidentAttachment: (req: { sessionId: string; id?: string; number?: string; fileName: string; sizeBytes?: number; contentHash?: string; externalRef: string }) =>
    invoke<IncidentAttachment>("itsm.incident.addAttachment", { ...req }),
  listIncidentActivities: (req: { sessionId: string; id?: string; number?: string; limit?: number; offset?: number }) =>
    invoke<IncidentActivity[]>("itsm.incident.listActivities", { ...req }),
  listIncidentAttachments: (req: { sessionId: string; id?: string; number?: string }) =>
    invoke<IncidentAttachment[]>("itsm.incident.listAttachments", { ...req }),
  addIncidentLink: (req: { sessionId: string; id?: string; number?: string; toIncidentId?: string; toIncidentNumber?: string; linkType: "duplicate-of" | "related-to" }) =>
    invoke<IncidentLink>("itsm.incident.addLink", { ...req }),
  removeIncidentLink: (req: { sessionId: string; id?: string; number?: string; linkId: string }) =>
    invoke<Incident>("itsm.incident.removeLink", { ...req }),
  setIncidentCustomFieldValue: (req: { sessionId: string; id?: string; number?: string; key: string; value: unknown }) =>
    invoke<Incident>("itsm.incident.setCustomFieldValue", { ...req }),
  deleteIncident: (req: { sessionId: string; id?: string; number?: string; reason: string }) =>
    invoke<{ id: string; number: string; deleted: boolean }>("itsm.incident.delete", { ...req }),
  listCustomFieldDefinitions: (req: { sessionId: string; recordType?: string; includeDeprecated?: boolean }) =>
    invoke<CustomFieldDefinition[]>("itsm.customField.listDefinitions", { ...req }),
  createCustomFieldDefinition: (req: CreateCustomFieldRequest) =>
    invoke<CustomFieldDefinition>("itsm.customField.createDefinition", { ...req }),
  updateCustomFieldDefinition: (req: UpdateCustomFieldRequest) =>
    invoke<CustomFieldDefinition>("itsm.customField.updateDefinition", { ...req }),
  deprecateCustomFieldDefinition: (req: { sessionId: string; id: string }) =>
    invoke<CustomFieldDefinition>("itsm.customField.deprecateDefinition", { ...req }),
  migrateCustomFieldValues: (req: { sessionId: string; id: string }) =>
    invoke<CustomFieldMigrationReport>("itsm.customField.migrateValues", { ...req }),
  getOutboxStatus: (req: { sessionId: string }) =>
    invoke<OutboxStatus>("itsm.outbox.status", { ...req }),
  listOutboxEvents: (req: { sessionId: string; status?: "pending" | "dispatched" | "failed" | "dead_letter"; limit?: number }) =>
    invoke<OutboxEvent[]>("itsm.outbox.list", { ...req }),
  dispatchOutbox: (req: { sessionId: string; limit?: number }) =>
    invoke<OutboxDispatchResult>("itsm.outbox.dispatch", { ...req }),
  // ----- ITSM Step 3: native change management (pass-throughs only;
  // the Rust engine is the sole authority — see src/shared/ipc.ts). -----
  listChanges: (req: ListChangesRequest) =>
    invoke<ListChangesResponse>("itsm.change.list", { ...req }),
  getChange: (req: { sessionId: string; id?: string; number?: string; includeDeleted?: boolean }) =>
    invoke<Change>("itsm.change.get", { ...req }),
  createChange: (req: CreateChangeRequest) =>
    invoke<Change>("itsm.change.create", { ...req }),
  createChangeFromIncident: (req: CreateChangeFromIncidentRequest) =>
    invoke<Change>("itsm.change.createFromIncident", { ...req }),
  updateChange: (req: UpdateChangeRequest) =>
    invoke<Change>("itsm.change.update", { ...req }),
  transitionChange: (req: TransitionChangeRequest) =>
    invoke<Change>("itsm.change.transition", { ...req }),
  requestChangeApproval: (req: RequestChangeApprovalRequest) =>
    invoke<Change>("itsm.change.requestApproval", { ...req }),
  decideChangeApproval: (req: DecideChangeApprovalRequest) =>
    invoke<Change>("itsm.change.decideApproval", { ...req }),
  revokeChangeApproval: (req: RevokeChangeApprovalRequest) =>
    invoke<Change>("itsm.change.revokeApproval", { ...req }),
  scheduleChange: (req: ScheduleChangeRequest) =>
    invoke<Change>("itsm.change.schedule", { ...req }),
  checkChangeConflicts: (req: CheckChangeConflictsRequest) =>
    invoke<CheckChangeConflictsResponse>("itsm.change.checkConflicts", { ...req }),
  startChangePrecheck: (req: { sessionId: string; id?: string; number?: string; version: number }) =>
    invoke<Change>("itsm.change.startPrecheck", { ...req }),
  completeChangePrecheck: (req: CompleteChangePrecheckRequest) =>
    invoke<Change>("itsm.change.completePrecheck", { ...req }),
  recordChangeBackup: (req: { sessionId: string; id?: string; number?: string; version: number; backupRef: string }) =>
    invoke<Change>("itsm.change.recordBackup", { ...req }),
  dryRunChange: (req: { sessionId: string; id?: string; number?: string; version: number }) =>
    invoke<Change>("itsm.change.dryRun", { ...req }),
  executeChange: (req: { sessionId: string; id?: string; number?: string; version: number; reason?: string }) =>
    invoke<Change>("itsm.change.execute", { ...req }),
  recordChangeExecution: (req: RecordChangeExecutionRequest) =>
    invoke<Change>("itsm.change.recordExecution", { ...req }),
  rollbackChange: (req: { sessionId: string; id?: string; number?: string; version: number; reason: string }) =>
    invoke<Change>("itsm.change.rollback", { ...req }),
  verifyChange: (req: VerifyChangeRequest) =>
    invoke<Change>("itsm.change.verify", { ...req }),
  closeChange: (req: { sessionId: string; id?: string; number?: string; version: number; reason: string; notes?: string }) =>
    invoke<Change>("itsm.change.close", { ...req }),
  cancelChange: (req: { sessionId: string; id?: string; number?: string; version: number; reason: string }) =>
    invoke<Change>("itsm.change.cancel", { ...req }),
  addChangeComment: (req: { sessionId: string; id?: string; number?: string; body: string; visibility?: "internal" | "requester-visible" }) =>
    invoke<ChangeActivity>("itsm.change.addComment", { ...req }),
  addChangeWorkNote: (req: { sessionId: string; id?: string; number?: string; body: string }) =>
    invoke<ChangeActivity>("itsm.change.addWorkNote", { ...req }),
  addChangeLink: (req: AddChangeLinkRequest) =>
    invoke<ChangeLink>("itsm.change.addLink", { ...req }),
  removeChangeLink: (req: { sessionId: string; id?: string; number?: string; linkId: string }) =>
    invoke<Change>("itsm.change.removeLink", { ...req }),
  addChangeAttachment: (req: { sessionId: string; id?: string; number?: string; fileName: string; sizeBytes?: number; contentHash?: string; externalRef: string }) =>
    invoke<ChangeAttachment>("itsm.change.addAttachment", { ...req }),
  setChangeCustomFieldValue: (req: { sessionId: string; id?: string; number?: string; key: string; value: unknown }) =>
    invoke<Change>("itsm.change.setCustomFieldValue", { ...req }),
  listChangeActivities: (req: { sessionId: string; id?: string; number?: string; limit?: number; offset?: number }) =>
    invoke<ChangeActivity[]>("itsm.change.listActivities", { ...req }),
  listChangeCalendar: (req: ListChangeCalendarRequest) =>
    invoke<ChangeCalendarEntry[]>("itsm.change.listCalendar", { ...req }),
  createChangeTemplate: (req: CreateChangeTemplateRequest) =>
    invoke<ChangeTemplate>("itsm.change.createTemplate", { ...req }),
  listChangeTemplates: (req: { sessionId: string; includeInactive?: boolean }) =>
    invoke<ChangeTemplate[]>("itsm.change.listTemplates", { ...req }),
  getChangeTemplate: (req: { sessionId: string; id?: string; version?: number }) =>
    invoke<ChangeTemplate>("itsm.change.getTemplate", { ...req }),
  deactivateChangeTemplate: (req: { sessionId: string; id: string; reason?: string }) =>
    invoke<ChangeTemplate>("itsm.change.deactivateTemplate", { ...req }),
  deleteChange: (req: { sessionId: string; id?: string; number?: string; reason: string }) =>
    invoke<{ id: string; number: string; deleted: boolean }>("itsm.change.delete", { ...req }),
  onEngineStatus: (cb: (event: EngineStatusEvent) => void) => {
    const listener = (_event: unknown, payload: EngineStatusEvent) => cb(payload);
    ipcRenderer.on("molecule:engine-status", listener);
    return () => {
      ipcRenderer.removeListener("molecule:engine-status", listener);
    };
  },
};

contextBridge.exposeInMainWorld("molecule", api);
