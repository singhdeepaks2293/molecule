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
  ChangePasswordResponse,
  CreateAaaPolicyRequest,
  CatalogCategoryCount,
  CatalogItem,
  CiBlastRadiusResult,
  CiReconcileResult,
  CmdbReconConflict,
  CiDuplicateResult,
  CiTopologyResult,
  CmdbClass,
  CmdbRelationship,
  ConfigurationItem,
  GenericApproval,
  KnowledgeArticle,
  KnowledgeRevision,
  Problem,
  ProblemActivity,
  ProblemRecurrence,
  RequestActivity,
  RequestAttachment,
  ServiceRequest,
  SlaCalendar,
  SlaEvaluateResult,
  SlaEvaluation,
  SlaPolicy,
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
  AddChangeCalendarEntryRequest,
  AddChangeCommentRequest,
  AddChangeLinkRequest,
  AddChangeWorkNoteRequest,
  CancelChangeRequest,
  ChangeCalendarResult,
  CloseChangeRequest,
  DeactivateChangeTemplateRequest,
  DeleteChangeRequest,
  DryRunChangeRequest,
  ExecuteChangeRequest,
  GetChangeTemplateRequest,
  ListChangeActivitiesRequest,
  ListChangeTemplatesRequest,
  ListChangeTemplatesResponse,
  RecordChangeBackupRequest,
  RecordChangeExecutionRequest,
  RemoveChangeLinkRequest,
  AddChangeAttachmentRequest,
  RequestChangeApprovalRequest,
  RevokeChangeApprovalRequest,
  RollbackChangeRequest,
  ScheduleChangeRequest,
  SetChangeCustomFieldValueRequest,
  StartPrecheckRequest,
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
  OutboxDiscardResult,
  OutboxEvent,
  OutboxReplayResult,
  OutboxRetryResult,
  OutboxStatus,
  DlqEntry,
  EcaRule,
  EcaRuleTestResult,
  EventSchema,
  EventsListResponse,
  KafkaStatus,
  SearchMapping,
  SearchQueryRequest,
  SearchQueryResponse,
  SearchReconcileResult,
  SearchRecordType,
  SearchReindexResult,
  SearchStatus,
  EsConfig,
  EsRebuildResult,
  EsReconcileResult,
  SearchElasticsearchState,
  IntegrationAdapter,
  IntegrationAdapterProfile,
  IntegrationCapability,
  IntegrationDefaultMapping,
  IntegrationConnectionTest,
  IntegrationCorrelation,
  IntegrationDryRun,
  IntegrationGenericDefinition,
  IntegrationHealth,
  IntegrationInstance,
  IntegrationMapping,
  IntegrationMappingDefinition,
  IntegrationReviewItem,
  IntegrationSelectedEndpoint,
  IntegrationSnapshot,
  IntegrationSyncRun,
  IntegrationSyncRunResult,
  IntelDataset,
  IntelDatasetCreateRequest,
  IntelDecision,
  IntelDecisionRequest,
  IntelEvaluation,
  IntelFeatures,
  IntelFeedback,
  IntelFeedbackRequest,
  IntelModel,
  IntelModelRegisterRequest,
  IntelCalibration,
  IntelComparison,
  IntelFeedbackSummary,
  IntelGateVerdict,
  IntelPrototypeCheckpoint,
  IntelPrototypeCheckpointRegisterRequest,
  IntelPrototypeRun,
  IntelPrototypeStatus,
  IntelUseCaseThresholds,
  IntelProvider,
  IntelStatus,
  WorkflowCatalog,
  WorkflowDefinition,
  WorkflowDelegation,
  WorkflowInstance,
  WorkflowInstanceDetail,
  WorkflowProcessTimersResult,
  RelayBaselineComparison,
  RelayCredentialRef,
  RelayEndpoint,
  RelayEvidence,
  RelayEvidenceChunk,
  RelayEvidenceListResponse,
  RelayGroup,
  RelayHealth,
  RelayHostKey,
  RelayJob,
  RelayJobDetail,
  RelayJobListResponse,
  RelayNode,
  RelayPlatformCapability,
  RelayPlatformFacts,
  CheckPack,
  CheckPackTestResult,
  CheckParameter,
  CheckRollbackResult,
  CheckRun,
  CheckVerifyMode,
  CheckSpec,
  TextFsmCoverage,
  TextFsmParseResult,
  TextFsmTemplate,
  TextFsmTemplateScope,
  TextFsmValidateResult,
  CreateIntegrationInstanceRequest,
  UpdateIntegrationInstanceRequest,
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
  UpdateCheckResult,
  UpdateClientRequest,
  UpdateCustomFieldRequest,
  UpdateGroupRequest,
  UpdateHealthResult,
  UpdateIncidentRequest,
  UpdateOperation,
  UpdatePrepareResult,
  UpdateRollbackDecisionResult,
  UpdateRoleRequest,
  UpdateRunResult,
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
  // Self-update #35 (Admin-only; the engine enforces `update:admin`).
  updateCheck: (req: { sessionId: string; repoDir?: string }) =>
    invoke<UpdateCheckResult>("update.check", { ...req }),
  updatePrepare: (req: { sessionId: string; repoDir?: string; tag?: string }) =>
    invoke<UpdatePrepareResult>("update.prepare", { ...req }),
  updateStatus: (req: { sessionId: string; operationId?: string }) =>
    invoke<{ operation: UpdateOperation | null }>("update.status", { ...req }),
  updateSetStage: (req: { sessionId: string; operationId: string; stage: string; result?: unknown }) =>
    invoke<{ operation: UpdateOperation }>("update.set_stage", { ...req }),
  updateBeginMaintenance: (req: { sessionId: string; operationId: string }) =>
    invoke<{ operation: UpdateOperation; maintenance: boolean }>("update.begin_maintenance", { ...req }),
  updateHandover: (req: { sessionId: string; operationId: string }) =>
    invoke<{ released: boolean; runningNodes: number; releasedInstances: number; reason?: string }>("update.handover", { ...req }),
  updateHealth: (req: { sessionId: string; operationId?: string; expectedCommit?: string; expectedSchema?: number; repoDir?: string }) =>
    invoke<UpdateHealthResult>("update.health", { ...req }),
  updateRollbackDecision: (req: { sessionId: string; candidateSchema: number; maxRollbackSchema: number; candidateAcceptedWrites?: boolean; migrationFailed?: boolean; verifiedBackupAvailable?: boolean }) =>
    invoke<UpdateRollbackDecisionResult>("update.rollback_decision", { ...req }),
  updateRecordOutcome: (req: { sessionId: string; operationId: string; outcome: string; failureReason?: string }) =>
    invoke<{ operation: UpdateOperation }>("update.record_outcome", { ...req }),
  updateRun: (req: { sessionId: string; tag?: string; operationId?: string; candidateCommit?: string }) =>
    invoke<UpdateRunResult>("app.updateRun", { ...req }),
  login: (req: LoginRequest) =>
    invoke<LoginResponse>("auth.login", { ...req }),
  mfaChallenge: (req: MfaChallengeRequest) =>
    invoke<LoginResponse>("auth.mfaChallenge", { ...req }),
  setupFirstAdmin: (req: FirstAdminRequest) =>
    invoke<FirstAdminResponse>("auth.setupFirstAdmin", { ...req }),
  logout: (sessionId: string) =>
    invoke<null>("auth.logout", { sessionId }),
  changePassword: (req: ChangePasswordRequest) =>
    invoke<ChangePasswordResponse>("auth.changePassword", { ...req }),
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
  deleteUser: (req: { sessionId: string; username: string }) =>
    invoke<null>("users.delete", { ...req }),
  adminResetPassword: (req: { sessionId: string; username: string; newPassword: string; mustChangePassword?: boolean }) =>
    invoke<null>("auth.adminResetPassword", { ...req }),
  adminResetMfa: (req: { sessionId: string; username: string }) =>
    invoke<null>("auth.adminResetMfa", { ...req }),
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
  acknowledgeSecurityEvent: (req: { sessionId: string; id: string }) =>
    invoke<SecurityEvent>("aaa.securityEvents.acknowledge", { ...req }),
  listSecrets: (req: { sessionId: string }) =>
    invoke<SecretRef[]>("aaa.secrets.list", { ...req }),
  createSecret: (req: CreateSecretRequest) =>
    invoke<SecretRef>("aaa.secrets.create", { ...req }),
  rotateSecret: (req: { sessionId: string; id: string; value: string }) =>
    invoke<null>("aaa.secrets.rotate", { ...req }),
  deleteSecret: (req: { sessionId: string; id: string }) =>
    invoke<null>("aaa.secrets.delete", { ...req }),
  vaultStatus: (req: { sessionId: string } & Record<string, unknown>) =>
    invoke<any>("vault.status", { ...req }),
  vaultListSecrets: (req: { sessionId: string } & Record<string, unknown>) =>
    invoke<any>("vault.secrets.list", { ...req }),
  vaultCreateSecret: (req: { sessionId: string } & Record<string, unknown>) =>
    invoke<any>("vault.secrets.create", { ...req }),
  vaultRotateSecret: (req: { sessionId: string } & Record<string, unknown>) =>
    invoke<any>("vault.secrets.rotate", { ...req }),
  vaultRevokeSecret: (req: { sessionId: string } & Record<string, unknown>) =>
    invoke<any>("vault.secrets.revoke", { ...req }),
  vaultDeleteSecret: (req: { sessionId: string } & Record<string, unknown>) =>
    invoke<any>("vault.secrets.delete", { ...req }),
  vaultListBindings: (req: { sessionId: string } & Record<string, unknown>) =>
    invoke<any>("vault.bindings.list", { ...req }),
  vaultBind: (req: { sessionId: string } & Record<string, unknown>) =>
    invoke<any>("vault.bindings.bind", { ...req }),
  vaultUnbind: (req: { sessionId: string } & Record<string, unknown>) =>
    invoke<any>("vault.bindings.unbind", { ...req }),
  vaultTestSecret: (req: { sessionId: string } & Record<string, unknown>) =>
    invoke<any>("vault.testSecret", { ...req }),
  vaultKekRotate: (req: { sessionId: string } & Record<string, unknown>) =>
    invoke<any>("vault.kek.rotate", { ...req }),
  vaultDegradedAcknowledge: (req: { sessionId: string } & Record<string, unknown>) =>
    invoke<any>("vault.degraded.acknowledge", { ...req }),
  vaultAuditList: (req: { sessionId: string } & Record<string, unknown>) =>
    invoke<any>("vault.audit.list", { ...req }),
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
  listOutboxEvents: (req: { sessionId: string; status?: "pending" | "dispatched" | "failed" | "dead_letter"; eventType?: string; entityId?: string; aggregateId?: string; limit?: number; offset?: number }) =>
    invoke<OutboxEvent[]>("itsm.outbox.list", { ...req }),
  dispatchOutbox: (req: { sessionId: string; limit?: number; consumer?: string }) =>
    invoke<OutboxDispatchResult>("itsm.outbox.dispatch", { ...req }),
  retryOutboxEvent: (req: { sessionId: string; eventId: string; reason: string }) =>
    invoke<OutboxRetryResult>("itsm.outbox.retry", { ...req }),
  discardOutboxEvent: (req: { sessionId: string; eventId: string; reason: string }) =>
    invoke<OutboxDiscardResult>("itsm.outbox.discard", { ...req }),
  replayOutbox: (req: { sessionId: string; reason: string; aggregateId?: string; eventType?: string; from?: string; to?: string; limit?: number }) =>
    invoke<OutboxReplayResult>("itsm.outbox.replay", { ...req }),
  // ----- ITSM Step 5: shared events (pass-throughs only; the Rust
  // engine is the sole authority — see src/shared/ipc.ts). -----
  listEvents: (req: { sessionId: string; module?: string; eventType?: string; aggregateId?: string; actorId?: string; from?: string; to?: string; limit?: number; offset?: number }) =>
    invoke<EventsListResponse>("events.list", { ...req }),
  getEvent: (req: { sessionId: string; eventId: string }) =>
    invoke<OutboxEvent>("events.get", { ...req }),
  listEventSchemas: (req: { sessionId: string; eventType?: string; prefix?: string }) =>
    invoke<EventSchema[]>("events.schema.list", { ...req }),
  getEventSchema: (req: { sessionId: string; eventType: string; version?: number }) =>
    invoke<EventSchema>("events.schema.get", { ...req }),
  listDlqEntries: (req: { sessionId: string; consumer?: string; eventType?: string; limit?: number }) =>
    invoke<DlqEntry[]>("events.dlq.list", { ...req }),
  listEcaRules: (req: { sessionId: string; triggerEventType?: string; enabled?: boolean }) =>
    invoke<EcaRule[]>("events.rules.list", { ...req }),
  getEcaRule: (req: { sessionId: string; ruleId: string }) =>
    invoke<EcaRule>("events.rules.get", { ...req }),
  createEcaRule: (req: { sessionId: string; id?: string; name: string; triggerEventType: string; condition: Record<string, unknown>; actions: Array<Record<string, unknown>> }) =>
    invoke<EcaRule>("events.rules.create", { ...req }),
  updateEcaRule: (req: { sessionId: string; ruleId: string; triggerEventType?: string; condition?: Record<string, unknown>; actions?: Array<Record<string, unknown>> }) =>
    invoke<EcaRule>("events.rules.update", { ...req }),
  enableEcaRule: (req: { sessionId: string; ruleId: string }) =>
    invoke<EcaRule>("events.rules.enable", { ...req }),
  disableEcaRule: (req: { sessionId: string; ruleId: string }) =>
    invoke<EcaRule>("events.rules.disable", { ...req }),
  testEcaRule: (req: { sessionId: string; eventId: string; ruleId?: string; rule?: { triggerEventType: string; condition?: Record<string, unknown>; actions?: Array<Record<string, unknown>> } }) =>
    invoke<EcaRuleTestResult>("events.rules.test", { ...req }),
  getKafkaStatus: (req: { sessionId: string }) =>
    invoke<KafkaStatus>("events.kafka.status", { ...req }),
  configureKafka: (req: { sessionId: string; broker: string; tls?: boolean; saslMechanism?: "none" | "plain" | "scram-sha-256" | "scram-sha-512"; saslUsername?: string; passwordSecretRef?: string }) =>
    invoke<KafkaStatus>("events.kafka.configure", { ...req }),
  // ----- ITSM Step 6: global search (pass-throughs only; the Rust
  // engine is the sole authority — see src/shared/ipc.ts). -----
  searchQuery: (req: SearchQueryRequest) =>
    invoke<SearchQueryResponse>("search.query", { ...req }),
  getSearchStatus: (req: { sessionId: string }) =>
    invoke<SearchStatus>("search.status", { ...req }),
  reindexSearch: (req: { sessionId: string; recordType?: SearchRecordType }) =>
    invoke<SearchReindexResult>("search.reindex", { ...req }),
  reconcileSearch: (req: { sessionId: string }) =>
    invoke<SearchReconcileResult>("search.reconcile", { ...req }),
  listSearchMappings: (req: { sessionId: string }) =>
    invoke<SearchMapping[]>("search.mappings.list", { ...req }),
  updateSearchMapping: (req: { sessionId: string; recordType: SearchRecordType; textFields?: string[]; filterFields?: string[]; neverIndexed?: string[] }) =>
    invoke<SearchMapping>("search.mappings.update", { ...req }),
  // ----- ITSM Step 11: Elasticsearch provider (pass-throughs only;
  // the Rust engine is the sole authority — see src/shared/ipc.ts).
  // All six require `search:admin`; the API key is a secret reference
  // only — its value is never returned by any of these. -----
  configureElasticsearch: (req: { sessionId: string; model?: "a" | "b"; baseUrl: string; apiKeySecretId: string; enabled?: boolean }) =>
    invoke<EsConfig>("search.elasticsearch.configure", { ...req }),
  getElasticsearchConfig: (req: { sessionId: string }) =>
    invoke<EsConfig>("search.elasticsearch.getConfig", { ...req }),
  disableElasticsearch: (req: { sessionId: string }) =>
    invoke<EsConfig>("search.elasticsearch.disable", { ...req }),
  probeElasticsearch: (req: { sessionId: string }) =>
    invoke<SearchElasticsearchState>("search.elasticsearch.probe", { ...req }),
  rebuildElasticsearch: (req: { sessionId: string; recordType?: SearchRecordType }) =>
    invoke<EsRebuildResult>("search.elasticsearch.rebuild", { ...req }),
  reconcileElasticsearch: (req: { sessionId: string }) =>
    invoke<EsReconcileResult>("search.elasticsearch.reconcile", { ...req }),
  // ----- ITSM Step 7: adapter framework (pass-throughs only; the
  // Rust engine is the sole authority — see src/shared/ipc.ts). -----
  listAdapters: (req: { sessionId: string }) =>
    invoke<{ adapters: IntegrationAdapter[] }>("integration.adapters.list", { ...req }),
  // ----- ITSM Step 8: platform adapters (pass-throughs only; the
  // Rust engine is the sole authority — see src/shared/ipc.ts). -----
  getAdapterProfile: (req: { sessionId: string; adapterKey: string }) =>
    invoke<IntegrationAdapterProfile>("integration.adapter.profile", { ...req }),
  getAdapterDefaultMapping: (req: { sessionId: string; adapterKey: string; aggregate?: string }) =>
    invoke<IntegrationDefaultMapping>("integration.adapter.defaultMapping", { ...req }),
  createIntegrationInstance: (req: CreateIntegrationInstanceRequest) =>
    invoke<IntegrationInstance>("integration.instance.create", { ...req }),
  listIntegrationInstances: (req: { sessionId: string; includeDeleted?: boolean }) =>
    invoke<{ instances: IntegrationInstance[] }>("integration.instance.list", { ...req }),
  getIntegrationInstance: (req: { sessionId: string; instanceId: string }) =>
    invoke<IntegrationInstance>("integration.instance.get", { ...req }),
  updateIntegrationInstance: (req: UpdateIntegrationInstanceRequest) =>
    invoke<IntegrationInstance>("integration.instance.update", { ...req }),
  deleteIntegrationInstance: (req: { sessionId: string; instanceId: string }) =>
    invoke<{ deleted: boolean; instanceId: string }>("integration.instance.delete", { ...req }),
  testIntegrationConnection: (req: { sessionId: string; instanceId: string; testPath?: string }) =>
    invoke<IntegrationConnectionTest>("integration.instance.testConnection", { ...req }),
  listCapabilities: (req: { sessionId: string; instanceId: string }) =>
    invoke<{ instanceId: string; capabilities: IntegrationCapability[] }>("integration.capabilities.list", { ...req }),
  discoverCapabilities: (req: { sessionId: string; instanceId: string }) =>
    invoke<{ instanceId: string; capabilities: IntegrationCapability[] }>("integration.capabilities.discover", { ...req }),
  createMapping: (req: { sessionId: string; instanceId: string; definition: IntegrationMappingDefinition }) =>
    invoke<IntegrationMapping>("integration.mapping.create", { ...req }),
  listMappings: (req: { sessionId: string; instanceId: string; aggregate?: string }) =>
    invoke<{ mappings: IntegrationMapping[] }>("integration.mapping.list", { ...req }),
  getMapping: (req: { sessionId: string; mappingId: string }) =>
    invoke<IntegrationMapping>("integration.mapping.get", { ...req }),
  activateMapping: (req: { sessionId: string; mappingId: string; reason: string }) =>
    invoke<IntegrationMapping>("integration.mapping.activate", { ...req }),
  validateMapping: (req: { sessionId: string; instanceId: string; definition: IntegrationMappingDefinition }) =>
    invoke<{ valid: boolean; errors: string[] }>("integration.mapping.validate", { ...req }),
  runSync: (req: { sessionId: string; instanceId: string; aggregate?: string }) =>
    invoke<IntegrationSyncRunResult>("integration.sync.run", { ...req }),
  listSyncRuns: (req: { sessionId: string; instanceId: string; limit?: number; offset?: number }) =>
    invoke<{ runs: IntegrationSyncRun[] }>("integration.sync.listRuns", { ...req }),
  getSyncRun: (req: { sessionId: string; runId: string }) =>
    invoke<IntegrationSyncRun>("integration.sync.getRun", { ...req }),
  listReviews: (req: { sessionId: string; instanceId?: string; status?: string; limit?: number; offset?: number }) =>
    invoke<{ reviews: IntegrationReviewItem[] }>("integration.review.list", { ...req }),
  resolveReview: (req: { sessionId: string; reviewId: string; resolution: string; reason: string; value?: unknown }) =>
    invoke<IntegrationReviewItem>("integration.review.resolve", { ...req }),
  listCorrelations: (req: { sessionId: string; instanceId?: string; recordType?: string; limit?: number; offset?: number }) =>
    invoke<{ correlations: IntegrationCorrelation[] }>("integration.correlation.list", { ...req }),
  linkCorrelation: (req: { sessionId: string; instanceId: string; recordType: string; moleculeId: string; externalId: string; externalUrl?: string }) =>
    invoke<IntegrationCorrelation>("integration.correlation.link", { ...req }),
  getSnapshot: (req: { sessionId: string; snapshotId: string }) =>
    invoke<IntegrationSnapshot>("integration.snapshot.get", { ...req }),
  importOpenApi: (req: { sessionId: string; instanceId: string; document: string; selectedEndpoints?: IntegrationSelectedEndpoint[]; allowWrite?: boolean; allowDelete?: boolean; pagination?: Record<string, unknown>; rateLimit?: Record<string, unknown> }) =>
    invoke<IntegrationGenericDefinition>("integration.generic.importOpenApi", { ...req }),
  listGenericDefinitions: (req: { sessionId: string; instanceId: string }) =>
    invoke<{ definitions: IntegrationGenericDefinition[] }>("integration.generic.listDefinitions", { ...req }),
  getGenericDefinition: (req: { sessionId: string; definitionId: string }) =>
    invoke<IntegrationGenericDefinition>("integration.generic.getDefinition", { ...req }),
  testGenericConnection: (req: { sessionId: string; definitionId: string; operationId: string; activate?: boolean }) =>
    invoke<IntegrationConnectionTest>("integration.generic.testConnection", { ...req }),
  dryRunGeneric: (req: { sessionId: string; definitionId: string; operationId: string; sampleResponse?: Record<string, unknown> }) =>
    invoke<IntegrationDryRun>("integration.generic.dryRun", { ...req }),
  listIntegrationHealth: (req: { sessionId: string }) =>
    invoke<{ health: IntegrationHealth[] }>("integration.health.list", { ...req }),
  // ----- ITSM Step 9: decision-intelligence foundation
  // (pass-throughs only; the Rust engine is the sole authority —
  // see src/shared/ipc.ts). -----
  getIntelStatus: (req: { sessionId: string }) =>
    invoke<IntelStatus>("intel.status", { ...req }),
  listIntelProviders: (req: { sessionId: string }) =>
    invoke<{ providers: IntelProvider[] }>("intel.provider.list", { ...req }),
  getIntelProviderHealth: (req: { sessionId: string; providerId: string }) =>
    invoke<{ providerId: string; health: string; reason: string; status: string; version: string }>("intel.provider.health", { ...req }),
  extractIntelFeatures: (req: { sessionId: string; recordType: string; recordId: string }) =>
    invoke<IntelFeatures>("intel.features.extract", { ...req }),
  requestIntelDecision: (req: IntelDecisionRequest) =>
    invoke<IntelDecision>("intel.decision.request", { ...req }),
  listIntelDecisions: (req: { sessionId: string; useCase?: string; state?: string; sourceRecordId?: string; limit?: number; offset?: number }) =>
    invoke<{ decisions: IntelDecision[]; total: number }>("intel.decision.list", { ...req }),
  getIntelDecision: (req: { sessionId: string; decisionId: string }) =>
    invoke<IntelDecision>("intel.decision.get", { ...req }),
  recordIntelFeedback: (req: IntelFeedbackRequest) =>
    invoke<IntelDecision>("intel.feedback.record", { ...req }),
  listIntelFeedback: (req: { sessionId: string; decisionId?: string; reviewer?: string; limit?: number }) =>
    invoke<{ feedback: IntelFeedback[]; total: number }>("intel.feedback.list", { ...req }),
  listIntelModels: (req: { sessionId: string; useCase?: string; status?: string }) =>
    invoke<{ models: IntelModel[]; total: number }>("intel.model.list", { ...req }),
  getIntelModel: (req: { sessionId: string; modelId: string; version: string }) =>
    invoke<IntelModel>("intel.model.get", { ...req }),
  registerIntelModel: (req: IntelModelRegisterRequest) =>
    invoke<IntelModel>("intel.model.register", { ...req }),
  approveIntelModel: (req: { sessionId: string; modelId: string; version: string; evaluationId: string; conditions?: string }) =>
    invoke<IntelModel>("intel.model.approve", { ...req }),
  activateIntelModel: (req: { sessionId: string; modelId: string; version: string }) =>
    invoke<IntelModel>("intel.model.activate", { ...req }),
  deprecateIntelModel: (req: { sessionId: string; modelId: string; version: string; reason: string }) =>
    invoke<IntelModel>("intel.model.deprecate", { ...req }),
  quarantineIntelModel: (req: { sessionId: string; modelId: string; version: string; reason: string }) =>
    invoke<IntelModel>("intel.model.quarantine", { ...req }),
  rollbackIntelModel: (req: { sessionId: string; modelId: string; version: string; reason: string }) =>
    invoke<IntelModel>("intel.model.rollback", { ...req }),
  createIntelDataset: (req: IntelDatasetCreateRequest) =>
    invoke<IntelDataset>("intel.dataset.create", { ...req }),
  listIntelDatasets: (req: { sessionId: string; useCase?: string; split?: string }) =>
    invoke<{ datasets: IntelDataset[]; total: number }>("intel.dataset.list", { ...req }),
  getIntelDataset: (req: { sessionId: string; datasetId: string }) =>
    invoke<IntelDataset>("intel.dataset.get", { ...req }),
  addIntelDatasetRow: (req: { sessionId: string; datasetId: string; recordType: string; recordId: string; label: Record<string, unknown>; source?: string }) =>
    invoke<{ datasetId: string; rowCount: number; rowId: string }>("intel.dataset.addRow", { ...req }),
  quarantineIntelDataset: (req: { sessionId: string; datasetId: string; reason: string }) =>
    invoke<IntelDataset>("intel.dataset.quarantine", { ...req }),
  unquarantineIntelDataset: (req: { sessionId: string; datasetId: string; reason: string }) =>
    invoke<IntelDataset>("intel.dataset.unquarantine", { ...req }),
  runIntelEvaluation: (req: { sessionId: string; useCase: string; modelId: string; version: string; datasetId: string; thresholds?: Record<string, number>; notes?: string }) =>
    invoke<IntelEvaluation>("intel.evaluation.run", { ...req }),
  listIntelEvaluations: (req: { sessionId: string; useCase?: string; modelId?: string; limit?: number; offset?: number }) =>
    invoke<{ evaluations: IntelEvaluation[]; total: number }>("intel.evaluation.list", { ...req }),
  getIntelEvaluation: (req: { sessionId: string; evaluationId: string }) =>
    invoke<IntelEvaluation>("intel.evaluation.get", { ...req }),
  // ----- ITSM Step 10: Laya prototype (evaluation-only)
  // (pass-throughs only; the Rust engine is the sole authority —
  // see src/shared/ipc.ts). -----
  getIntelPrototypeStatus: (req: { sessionId: string }) =>
    invoke<IntelPrototypeStatus>("intel.prototype.status", { ...req }),
  registerIntelPrototypeCheckpoint: (req: IntelPrototypeCheckpointRegisterRequest) =>
    invoke<IntelPrototypeCheckpoint>("intel.prototype.checkpoint.register", { ...req }),
  listIntelPrototypeCheckpoints: (req: { sessionId: string }) =>
    invoke<{ checkpoints: IntelPrototypeCheckpoint[]; total: number }>("intel.prototype.checkpoint.list", { ...req }),
  getIntelPrototypeCheckpoint: (req: { sessionId: string; checkpointId: string }) =>
    invoke<IntelPrototypeCheckpoint>("intel.prototype.checkpoint.get", { ...req }),
  runIntelPrototype: (req: { sessionId: string; useCase: string; providerId: string; datasetId: string; checkpointId?: string; thresholds?: Record<string, number>; notes?: string }) =>
    invoke<IntelPrototypeRun>("intel.prototype.run", { ...req }),
  listIntelPrototypeRuns: (req: { sessionId: string; useCase?: string; providerId?: string; status?: string }) =>
    invoke<{ runs: IntelPrototypeRun[]; total: number }>("intel.prototype.run.list", { ...req }),
  getIntelPrototypeRun: (req: { sessionId: string; runId: string }) =>
    invoke<IntelPrototypeRun>("intel.prototype.run.get", { ...req }),
  // ----- ITSM Step 12: advanced intelligence
  getIntelUseCaseThresholds: (req: { sessionId: string; useCase: string }) =>
    invoke<IntelUseCaseThresholds>("intel.usecase.thresholds.get", { ...req }),
  setIntelUseCaseThresholds: (req: { sessionId: string; useCase: string; thresholds: Record<string, number> }) =>
    invoke<IntelUseCaseThresholds>("intel.usecase.thresholds.set", { ...req }),
  getIntelFeedbackSummary: (req: { sessionId: string }) =>
    invoke<IntelFeedbackSummary>("intel.feedback.summary", { ...req }),
  runIntelComparison: (req: { sessionId: string; useCase: string; datasetId: string; providers?: string[]; thresholds?: Record<string, number>; notes?: string }) =>
    invoke<IntelComparison>("intel.compare.run", { ...req }),
  listIntelComparisons: (req: { sessionId: string; useCase?: string }) =>
    invoke<{ comparisons: IntelComparison[]; total: number }>("intel.compare.list", { ...req }),
  getIntelComparison: (req: { sessionId: string; comparisonId: string }) =>
    invoke<IntelComparison>("intel.compare.get", { ...req }),
  fitIntelCalibration: (req: { sessionId: string; useCase: string; datasetId: string; providerId?: string; notes?: string }) =>
    invoke<IntelCalibration>("intel.calibration.fit", { ...req }),
  listIntelCalibrations: (req: { sessionId: string; useCase?: string; providerId?: string }) =>
    invoke<{ calibrations: IntelCalibration[]; total: number }>("intel.calibration.list", { ...req }),
  getIntelCalibration: (req: { sessionId: string; calibrationId: string }) =>
    invoke<IntelCalibration>("intel.calibration.get", { ...req }),
  runIntelChangeRiskGate: (req: { sessionId: string; useCase?: string }) =>
    invoke<IntelGateVerdict>("intel.changerisk.gate", { ...req }),
  listIntelChangeRiskGateVerdicts: (req: { sessionId: string }) =>
    invoke<{ verdicts: IntelGateVerdict[]; total: number }>("intel.changerisk.gate.list", { ...req }),
  getIntelChangeRiskGateVerdict: (req: { sessionId: string; verdictId: string }) =>
    invoke<IntelGateVerdict>("intel.changerisk.gate.get", { ...req }),
  // ----- ITSM Step 14: workflow engine foundation
  // (pass-throughs only; the Rust engine is the sole authority —
  // see src/shared/ipc.ts). -----
  createWorkflowDefinition: (req: { sessionId: string; id?: string; name: string; trigger: { eventType: string; condition?: Record<string, unknown> | null }; steps: Array<{ key: string; type: string; params?: Record<string, unknown>; maxAttempts?: number }>; compensation?: Array<{ key: string; type: string; params?: Record<string, unknown>; maxAttempts?: number }>; enabled?: boolean }) =>
    invoke<WorkflowDefinition>("workflow.definition.create", { ...req }),
  updateWorkflowDefinition: (req: { sessionId: string; id: string; expectedVersion: number; name?: string; trigger?: { eventType: string; condition?: Record<string, unknown> | null }; steps?: Array<{ key: string; type: string; params?: Record<string, unknown>; maxAttempts?: number }>; compensation?: Array<{ key: string; type: string; params?: Record<string, unknown>; maxAttempts?: number }>; enabled?: boolean }) =>
    invoke<WorkflowDefinition>("workflow.definition.update", { ...req }),
  listInventory: (req: any) => invoke<any>("inventory.list", { ...req }),
  createInventory: (req: any) => invoke<any>("inventory.create", { ...req }),
  updateInventory: (req: any) => invoke<any>("inventory.update", { ...req }),
  observeInventory: (req: any) => invoke<any>("inventory.observe", { ...req }),
  deleteInventory: (req: any) => invoke<any>("inventory.delete", { ...req }),
  listQapps: (req: any) => invoke<any>("qapp.definition.list", { ...req }),
  getQapp: (req: any) => invoke<any>("qapp.definition.get", { ...req }),
  createQapp: (req: any) => invoke<any>("qapp.definition.create", { ...req }),
  updateQapp: (req: any) => invoke<any>("qapp.definition.update", { ...req }),
  publishQapp: (req: any) => invoke<any>("qapp.definition.publish", { ...req }),
  deprecateQapp: (req: any) => invoke<any>("qapp.definition.deprecate", { ...req }),
  runQapp: (req: any) => invoke<any>("qapp.run", { ...req }),
  listQappRuns: (req: any) => invoke<any>("qapp.run.list", { ...req }),
  describeQappSchema: (req: any) => invoke<any>("qapp.schema.describe", { ...req }),
  listAssurance: (req: any) => invoke<any>("assurance.definition.list", { ...req }),
  getAssurance: (req: any) => invoke<any>("assurance.definition.get", { ...req }),
  createAssurance: (req: any) => invoke<any>("assurance.definition.create", { ...req }),
  updateAssurance: (req: any) => invoke<any>("assurance.definition.update", { ...req }),
  publishAssurance: (req: any) => invoke<any>("assurance.definition.publish", { ...req }),
  runAssurance: (req: any) => invoke<any>("assurance.run", { ...req }),
  listAssuranceRuns: (req: any) => invoke<any>("assurance.run.list", { ...req }),
  createAssuranceSchedule: (req: any) => invoke<any>("assurance.schedule.create", { ...req }),
  listAssuranceSchedules: (req: any) => invoke<any>("assurance.schedule.list", { ...req }),
  sweepAssuranceSchedules: (req: any) => invoke<any>("assurance.schedule.sweep", { ...req }),
  exportAssurance: (req: any) => invoke<any>("assurance.definition.export", { ...req }),
  importAssurance: (req: any) => invoke<any>("assurance.definition.import", { ...req }),
  listGitRepos: (req: any) => invoke<any>("git.repo.list", { ...req }),
  getGitRepo: (req: any) => invoke<any>("git.repo.get", { ...req }),
  createGitRepo: (req: any) => invoke<any>("git.repo.create", { ...req }),
  updateGitRepo: (req: any) => invoke<any>("git.repo.update", { ...req }),
  archiveGitRepo: (req: any) => invoke<any>("git.repo.archive", { ...req }),
  unarchiveGitRepo: (req: any) => invoke<any>("git.repo.unarchive", { ...req }),
  deleteGitRepo: (req: any) => invoke<any>("git.repo.delete", { ...req }),
  listGitTree: (req: any) => invoke<any>("git.tree.list", { ...req }),
  getGitFile: (req: any) => invoke<any>("git.file.get", { ...req }),
  listGitCommits: (req: any) => invoke<any>("git.commit.list", { ...req }),
  getGitCommit: (req: any) => invoke<any>("git.commit.get", { ...req }),
  getGitDiff: (req: any) => invoke<any>("git.diff.get", { ...req }),
  listGitRefs: (req: any) => invoke<any>("git.ref.list", { ...req }),
  listGitProtection: (req: any) => invoke<any>("git.protection.list", { ...req }),
  setGitProtection: (req: any) => invoke<any>("git.protection.set", { ...req }),
  listGitPushOperations: (req: any) => invoke<any>("git.push_operations.list", { ...req }),
  getGitCloneInfo: (req: any) => invoke<any>("git.clone_info", { ...req }),
  exportGitConsumer: (req: any) => invoke<any>("git.consumer.export", { ...req }),
  importGitConsumerDraft: (req: any) => invoke<any>("git.consumer.import_draft", { ...req }),
  listGitConsumerPins: (req: any) => invoke<any>("git.consumer.pins", { ...req }),
  createGitBackup: (req: any) => invoke<any>("git.backup.create", { ...req }),
  listGitBackups: (req: any) => invoke<any>("git.backup.list", { ...req }),
  restoreGitBackup: (req: any) => invoke<any>("git.backup.restore", { ...req }),
  runGitGc: (req: any) => invoke<any>("git.gc", { ...req }),
  listGitQuarantine: (req: any) => invoke<any>("git.quarantine.list", { ...req }),
  purgeGitQuarantine: (req: any) => invoke<any>("git.quarantine.purge", { ...req }),
  sotSiteList: (req: any) => invoke<any>("sot.site.list", { ...req }),
  sotSiteGet: (req: any) => invoke<any>("sot.site.get", { ...req }),
  sotSiteCreate: (req: any) => invoke<any>("sot.site.create", { ...req }),
  sotSiteUpdate: (req: any) => invoke<any>("sot.site.update", { ...req }),
  sotSiteDelete: (req: any) => invoke<any>("sot.site.delete", { ...req }),
  sotDeviceList: (req: any) => invoke<any>("sot.device.list", { ...req }),
  sotDeviceGet: (req: any) => invoke<any>("sot.device.get", { ...req }),
  sotDeviceCreate: (req: any) => invoke<any>("sot.device.create", { ...req }),
  sotDeviceUpdate: (req: any) => invoke<any>("sot.device.update", { ...req }),
  sotDeviceDelete: (req: any) => invoke<any>("sot.device.delete", { ...req }),
  sotInterfaceList: (req: any) => invoke<any>("sot.interface.list", { ...req }),
  sotInterfaceGet: (req: any) => invoke<any>("sot.interface.get", { ...req }),
  sotInterfaceCreate: (req: any) => invoke<any>("sot.interface.create", { ...req }),
  sotInterfaceUpdate: (req: any) => invoke<any>("sot.interface.update", { ...req }),
  sotInterfaceDelete: (req: any) => invoke<any>("sot.interface.delete", { ...req }),
  sotPrefixList: (req: any) => invoke<any>("sot.prefix.list", { ...req }),
  sotPrefixGet: (req: any) => invoke<any>("sot.prefix.get", { ...req }),
  sotPrefixCreate: (req: any) => invoke<any>("sot.prefix.create", { ...req }),
  sotPrefixUpdate: (req: any) => invoke<any>("sot.prefix.update", { ...req }),
  sotPrefixDelete: (req: any) => invoke<any>("sot.prefix.delete", { ...req }),
  sotIpList: (req: any) => invoke<any>("sot.ip.list", { ...req }),
  sotIpGet: (req: any) => invoke<any>("sot.ip.get", { ...req }),
  sotIpCreate: (req: any) => invoke<any>("sot.ip.create", { ...req }),
  sotIpUpdate: (req: any) => invoke<any>("sot.ip.update", { ...req }),
  sotIpDelete: (req: any) => invoke<any>("sot.ip.delete", { ...req }),
  sotVlanList: (req: any) => invoke<any>("sot.vlan.list", { ...req }),
  sotVlanGet: (req: any) => invoke<any>("sot.vlan.get", { ...req }),
  sotVlanCreate: (req: any) => invoke<any>("sot.vlan.create", { ...req }),
  sotVlanUpdate: (req: any) => invoke<any>("sot.vlan.update", { ...req }),
  sotVlanDelete: (req: any) => invoke<any>("sot.vlan.delete", { ...req }),
  sotVrfList: (req: any) => invoke<any>("sot.vrf.list", { ...req }),
  sotVrfGet: (req: any) => invoke<any>("sot.vrf.get", { ...req }),
  sotVrfCreate: (req: any) => invoke<any>("sot.vrf.create", { ...req }),
  sotVrfUpdate: (req: any) => invoke<any>("sot.vrf.update", { ...req }),
  sotVrfDelete: (req: any) => invoke<any>("sot.vrf.delete", { ...req }),
  sotCustomFieldList: (req: any) => invoke<any>("sot.customField.list", { ...req }),
  sotCustomFieldCreate: (req: any) => invoke<any>("sot.customField.create", { ...req }),
  sotCustomFieldDelete: (req: any) => invoke<any>("sot.customField.delete", { ...req }),
  sotCustomFieldSetValue: (req: any) => invoke<any>("sot.customField.setValue", { ...req }),
  sotTagList: (req: any) => invoke<any>("sot.tag.list", { ...req }),
  sotTagCreate: (req: any) => invoke<any>("sot.tag.create", { ...req }),
  sotTagAssign: (req: any) => invoke<any>("sot.tag.assign", { ...req }),
  sotTagUnassign: (req: any) => invoke<any>("sot.tag.unassign", { ...req }),
  sotProvenanceList: (req: any) => invoke<any>("sot.provenance.list", { ...req }),
  sotObservedList: (req: any) => invoke<any>("sot.observed.list", { ...req }),
  sotSnapshotList: (req: any) => invoke<any>("sot.snapshot.list", { ...req }),
  sotSnapshotCreate: (req: any) => invoke<any>("sot.snapshot.create", { ...req }),
  sotExport: (req: any) => invoke<any>("sot.export", { ...req }),
  spineChangesetCreate: (req: any) => invoke<any>("spine.changeset.create", { ...req }),
  spineChangesetList: (req: any) => invoke<any>("spine.changeset.list", { ...req }),
  spineChangesetGet: (req: any) => invoke<any>("spine.changeset.get", { ...req }),
  spineChangesetPlan: (req: any) => invoke<any>("spine.changeset.plan", { ...req }),
  spineChangesetSubmit: (req: any) => invoke<any>("spine.changeset.submit", { ...req }),
  spineChangesetApprove: (req: any) => invoke<any>("spine.changeset.approve", { ...req }),
  spineChangesetReject: (req: any) => invoke<any>("spine.changeset.reject", { ...req }),
  spineChangesetCancel: (req: any) => invoke<any>("spine.changeset.cancel", { ...req }),
  spineTargetList: (req: any) => invoke<any>("spine.target.list", { ...req }),
  spineRunStart: (req: any) => invoke<any>("spine.run.start", { ...req }),
  spineRunList: (req: any) => invoke<any>("spine.run.list", { ...req }),
  spineRunGet: (req: any) => invoke<any>("spine.run.get", { ...req }),
  spineRunReconcile: (req: any) => invoke<any>("spine.run.reconcile", { ...req }),
  spineLeaseList: (req: any) => invoke<any>("spine.lease.list", { ...req }),
  spineLeaseRelease: (req: any) => invoke<any>("spine.lease.release", { ...req }),
  spineJournalList: (req: any) => invoke<any>("spine.journal.list", { ...req }),
  spineReconcile: (req: any) => invoke<any>("spine.reconcile", { ...req }),
  spineDriverList: (req: any) => invoke<any>("spine.driver.list", { ...req }),
  gitopsPipelineCreate: (req: any) => invoke<any>("gitops.pipeline.create", { ...req }),
  gitopsPipelineList: (req: any) => invoke<any>("gitops.pipeline.list", { ...req }),
  gitopsPipelineGet: (req: any) => invoke<any>("gitops.pipeline.get", { ...req }),
  gitopsReconcile: (req: any) => invoke<any>("gitops.reconcile", { ...req }),
  gitopsExecute: (req: any) => invoke<any>("gitops.execute", { ...req }),
  gitopsFinalize: (req: any) => invoke<any>("gitops.finalize", { ...req }),
  gitopsStatus: (req: any) => invoke<any>("gitops.status", { ...req }),
  gitopsPolicyGet: (req: any) => invoke<any>("gitops.policy.get", { ...req }),
  gitopsPolicySet: (req: any) => invoke<any>("gitops.policy.set", { ...req }),
  gitopsIntentValidate: (req: any) => invoke<any>("gitops.intent.validate", { ...req }),
  gitopsIntentCommit: (req: any) => invoke<any>("gitops.intent.commit", { ...req }),
  gitopsPrList: (req: any) => invoke<any>("gitops.pr.list", { ...req }),
  gitopsPrGet: (req: any) => invoke<any>("gitops.pr.get", { ...req }),
  gitopsPrComment: (req: any) => invoke<any>("gitops.pr.comment", { ...req }),
  gitopsPrClose: (req: any) => invoke<any>("gitops.pr.close", { ...req }),
  adapterTypeList: (req: any) => invoke<any>("adapter.type.list", { ...req }),
  adapterList: (req: any) => invoke<any>("adapter.list", { ...req }),
  adapterGet: (req: any) => invoke<any>("adapter.get", { ...req }),
  adapterCreate: (req: any) => invoke<any>("adapter.create", { ...req }),
  adapterUpdate: (req: any) => invoke<any>("adapter.update", { ...req }),
  adapterDelete: (req: any) => invoke<any>("adapter.delete", { ...req }),
  adapterHealthCheck: (req: any) => invoke<any>("adapter.health.check", { ...req }),
  adapterSync: (req: any) => invoke<any>("adapter.sync", { ...req }),
  adapterBindingList: (req: any) => invoke<any>("adapter.binding.list", { ...req }),
  adapterConflictList: (req: any) => invoke<any>("adapter.conflict.list", { ...req }),
  adapterCustomFieldRegistryList: (req: any) => invoke<any>("adapter.customFieldRegistry.list", { ...req }),
  adapterConflictResolve: (req: any) => invoke<any>("adapter.conflict.resolve", { ...req }),
  adapterSyncRunList: (req: any) => invoke<any>("adapter.syncRun.list", { ...req }),
  adapterItsmTicketList: (req: any) => invoke<any>("adapter.itsm.ticket.list", { ...req }),
  adapterItsmTicketGet: (req: any) => invoke<any>("adapter.itsm.ticket.get", { ...req }),
  adapterItsmApprovalList: (req: any) => invoke<any>("adapter.itsm.approval.list", { ...req }),
  adapterItsmActivityList: (req: any) => invoke<any>("adapter.itsm.activity.list", { ...req }),
  adapterItsmStageRequest: (req: any) => invoke<any>("adapter.itsm.stage.request", { ...req }),
  adapterItsmStageDecide: (req: any) => invoke<any>("adapter.itsm.stage.decide", { ...req }),
  adapterItsmComment: (req: any) => invoke<any>("adapter.itsm.comment", { ...req }),
  adapterItsmApprovalDecide: (req: any) => invoke<any>("adapter.itsm.approval.decide", { ...req }),
  adapterItsmWiringCreate: (req: any) => invoke<any>("adapter.itsm.wiring.create", { ...req }),
  adapterItsmWiringList: (req: any) => invoke<any>("adapter.itsm.wiring.list", { ...req }),
  adapterItsmWiringDelete: (req: any) => invoke<any>("adapter.itsm.wiring.delete", { ...req }),
  adapterItsmTriggerList: (req: any) => invoke<any>("adapter.itsm.trigger.list", { ...req }),
  adapterItsmTriggerDecide: (req: any) => invoke<any>("adapter.itsm.trigger.decide", { ...req }),
  adapterItsmTriggerTick: (req: any) => invoke<any>("adapter.itsm.trigger.tick", { ...req }),
  adapterCronList: (req: any) => invoke<any>("adapter.cron.list", { ...req }),
  adapterCronCreate: (req: any) => invoke<any>("adapter.cron.create", { ...req }),
  adapterCronUpdate: (req: any) => invoke<any>("adapter.cron.update", { ...req }),
  adapterCronDelete: (req: any) => invoke<any>("adapter.cron.delete", { ...req }),
  adapterCronRunNow: (req: any) => invoke<any>("adapter.cron.runNow", { ...req }),
  adapterWebhookGet: (req: any) => invoke<any>("adapter.webhook.get", { ...req }),
  adapterWebhookCreateOrRotate: (req: any) => invoke<any>("adapter.webhook.createOrRotate", { ...req }),
  adapterWebhookDisable: (req: any) => invoke<any>("adapter.webhook.disable", { ...req }),
  adapterWebhookTest: (req: any) => invoke<any>("adapter.webhook.test", { ...req }),
  discoverySubnetScan: (req: any) => invoke<any>("discovery.subnet.scan", { ...req }),
  discoverySubnetList: (req: any) => invoke<any>("discovery.subnet.list", { ...req }),
  discoverySubnetImport: (req: any) => invoke<any>("discovery.subnet.import", { ...req }),
  discoveryCsvImport: (req: any) => invoke<any>("discovery.csv.import", { ...req }),
  vaultSecretsList: (req: any) => invoke<any>("vault.secrets.list", { ...req }),
  configVarSetList: (req: any) => invoke<any>("config.varSet.list", { ...req }),
  configVarSetCreate: (req: any) => invoke<any>("config.varSet.create", { ...req }),
  configVarSetUpdate: (req: any) => invoke<any>("config.varSet.update", { ...req }),
  configVarSetDelete: (req: any) => invoke<any>("config.varSet.delete", { ...req }),
  configRenderCreate: (req: any) => invoke<any>("config.render.create", { ...req }),
  configRenderList: (req: any) => invoke<any>("config.render.list", { ...req }),
  configRenderGet: (req: any) => invoke<any>("config.render.get", { ...req }),
  configDriftCreate: (req: any) => invoke<any>("config.drift.create", { ...req }),
  configDriftList: (req: any) => invoke<any>("config.drift.list", { ...req }),
  configDriftGet: (req: any) => invoke<any>("config.drift.get", { ...req }),
  configPropose: (req: any) => invoke<any>("config.propose", { ...req }),
  pushStatus: (req: any) => invoke<any>("push.status", { ...req }),
  pushKillSwitchSet: (req: any) => invoke<any>("push.killSwitch.set", { ...req }),
  pushLabDeviceUpsert: (req: any) => invoke<any>("push.labDevice.upsert", { ...req }),
  pushLabDeviceList: (req: any) => invoke<any>("push.labDevice.list", { ...req }),
  pushRecordList: (req: any) => invoke<any>("push.record.list", { ...req }),
  automationStatus: (req: any) => invoke<any>("automation.status", { ...req }),
  automationPlanCreate: (req: any) => invoke<any>("automation.plan.create", { ...req }),
  automationPlanList: (req: any) => invoke<any>("automation.plan.list", { ...req }),
  automationPlanGet: (req: any) => invoke<any>("automation.plan.get", { ...req }),
  automationRecordList: (req: any) => invoke<any>("automation.record.list", { ...req }),
  writebackStatus: (req: any) => invoke<any>("writeback.status", { ...req }),
  writebackFieldRegister: (req: any) => invoke<any>("writeback.field.register", { ...req }),
  writebackFieldList: (req: any) => invoke<any>("writeback.field.list", { ...req }),
  writebackBindingConfirm: (req: any) => invoke<any>("writeback.binding.confirm", { ...req }),
  writebackBindingList: (req: any) => invoke<any>("writeback.binding.list", { ...req }),
  writebackBindingRevoke: (req: any) => invoke<any>("writeback.binding.revoke", { ...req }),
  writebackProbe: (req: any) => invoke<any>("writeback.probe", { ...req }),
  writebackLabObjectUpsert: (req: any) => invoke<any>("writeback.labObject.upsert", { ...req }),
  writebackProposalCreate: (req: any) => invoke<any>("writeback.proposal.create", { ...req }),
  writebackProposalList: (req: any) => invoke<any>("writeback.proposal.list", { ...req }),
  writebackProposalGet: (req: any) => invoke<any>("writeback.proposal.get", { ...req }),
  writebackOutboxList: (req: any) => invoke<any>("writeback.outbox.list", { ...req }),
  writebackReconcile: (req: any) => invoke<any>("writeback.reconcile", { ...req }),
  writebackCompensate: (req: any) => invoke<any>("writeback.compensate", { ...req }),
  discoveryStatus: (req: any) => invoke<any>("discovery.status", { ...req }),
  discoveryScopeCreate: (req: any) => invoke<any>("discovery.scope.create", { ...req }),
  discoveryScopeList: (req: any) => invoke<any>("discovery.scope.list", { ...req }),
  discoveryScopeGet: (req: any) => invoke<any>("discovery.scope.get", { ...req }),
  discoveryScopeSign: (req: any) => invoke<any>("discovery.scope.sign", { ...req }),
  discoveryLabTargetUpsert: (req: any) => invoke<any>("discovery.labTarget.upsert", { ...req }),
  discoveryRunCreate: (req: any) => invoke<any>("discovery.run.create", { ...req }),
  discoveryRunList: (req: any) => invoke<any>("discovery.run.list", { ...req }),
  discoveryRunGet: (req: any) => invoke<any>("discovery.run.get", { ...req }),
  discoveryDraftList: (req: any) => invoke<any>("discovery.draft.list", { ...req }),
  discoveryDraftGet: (req: any) => invoke<any>("discovery.draft.get", { ...req }),
  discoveryDraftPromote: (req: any) => invoke<any>("discovery.draft.promote", { ...req }),
  discoveryDraftReject: (req: any) => invoke<any>("discovery.draft.reject", { ...req }),
  queenStatus: (req: any) => invoke<any>("queen.status", { ...req }),
  queenKillSwitchSet: (req: any) => invoke<any>("queen.killSwitch.set", { ...req }),
  queenSubscriptionCreate: (req: any) => invoke<any>("queen.subscription.create", { ...req }),
  queenSubscriptionList: (req: any) => invoke<any>("queen.subscription.list", { ...req }),
  queenSubscriptionSetEnabled: (req: any) => invoke<any>("queen.subscription.setEnabled", { ...req }),
  queenEventPublish: (req: any) => invoke<any>("queen.event.publish", { ...req }),
  queenEventList: (req: any) => invoke<any>("queen.event.list", { ...req }),
  queenEventGet: (req: any) => invoke<any>("queen.event.get", { ...req }),
  queenDeliveryClaim: (req: any) => invoke<any>("queen.delivery.claim", { ...req }),
  queenDeliveryAck: (req: any) => invoke<any>("queen.delivery.ack", { ...req }),
  queenDeliveryNack: (req: any) => invoke<any>("queen.delivery.nack", { ...req }),
  queenDeliveryList: (req: any) => invoke<any>("queen.delivery.list", { ...req }),
  queenDlqList: (req: any) => invoke<any>("queen.dlq.list", { ...req }),
  queenDlqRequeue: (req: any) => invoke<any>("queen.dlq.requeue", { ...req }),
  queenReplay: (req: any) => invoke<any>("queen.replay", { ...req }),
  transportStatus: (req: any) => invoke<any>("transport.status", { ...req }),
  transportSettingsSet: (req: any) => invoke<any>("transport.settings.set", { ...req }),
  transportChangesList: (req: any) => invoke<any>("transport.changes.list", { ...req }),
  createApiToken: (req: any) => invoke<any>("api.token.create", { ...req }),
  listApiTokens: (req: any) => invoke<any>("api.token.list", { ...req }),
  revokeApiToken: (req: any) => invoke<any>("api.token.revoke", { ...req }),
  revokeAllApiTokens: (req: any) => invoke<any>("api.token.revokeAll", { ...req }),
  releaseApiTokenQuarantine: (req: any) => invoke<any>("api.token.releaseQuarantine", { ...req }),
  getApiTokenPolicy: (req: any) => invoke<any>("api.token.policy.get", { ...req }),
  setApiTokenPolicy: (req: any) => invoke<any>("api.token.policy.set", { ...req }),
  getApiPosture: (req: any) => invoke<any>("api.posture.get", { ...req }),
  setApiPosture: (req: any) => invoke<any>("api.posture.set", { ...req }),
  listWorkflowDefinitions: (req: { sessionId: string; enabled?: boolean }) =>
    invoke<WorkflowDefinition[]>("workflow.definition.list", { ...req }),
  getWorkflowDefinition: (req: { sessionId: string; id: string; version?: number }) =>
    invoke<WorkflowDefinition>("workflow.definition.get", { ...req }),
  enableWorkflowDefinition: (req: { sessionId: string; id: string; expectedVersion: number }) =>
    invoke<WorkflowDefinition>("workflow.definition.enable", { ...req }),
  disableWorkflowDefinition: (req: { sessionId: string; id: string; expectedVersion: number }) =>
    invoke<WorkflowDefinition>("workflow.definition.disable", { ...req }),
  startWorkflow: (req: { sessionId: string; definitionId: string; triggerEventId?: string; idempotencyKey?: string; input?: Record<string, unknown>; delegation?: WorkflowDelegation }) =>
    invoke<WorkflowInstance>("workflow.start", { ...req }),
  signalWorkflow: (req: { sessionId: string; instanceId: string; name: string; payload?: Record<string, unknown> }) =>
    invoke<WorkflowInstance>("workflow.signal", { ...req }),
  cancelWorkflow: (req: { sessionId: string; instanceId: string; reason: string }) =>
    invoke<WorkflowInstance>("workflow.cancel", { ...req }),
  describeWorkflow: (req: { sessionId: string; instanceId: string }) =>
    invoke<WorkflowInstanceDetail>("workflow.describe", { ...req }),
  getWorkflowInstance: (req: { sessionId: string; instanceId: string }) =>
    invoke<WorkflowInstance>("workflow.getInstance", { ...req }),
  listWorkflowInstances: (req: { sessionId: string; definitionId?: string; status?: string; limit?: number; offset?: number }) =>
    invoke<WorkflowInstance[]>("workflow.listInstances", { ...req }),
  advanceWorkflow: (req: { sessionId: string; instanceId: string }) =>
    invoke<WorkflowInstance>("workflow.advance", { ...req }),
  processWorkflowTimers: (req: { sessionId: string; limit?: number }) =>
    invoke<WorkflowProcessTimersResult>("workflow.processTimers", { ...req }),
  checkWorkflowStep: (req: { sessionId: string; instanceId: string; stepKey: string; outcome: "completed" | "failed" | "retry"; note?: string }) =>
    invoke<WorkflowInstance>("workflow.checkStep", { ...req }),
  // ----- Automation Studio Phase 1 (issue #26): Rust-owned
  // workflow catalogue (migration v24). -----
  getWorkflowCatalog: (req: { sessionId: string }) =>
    invoke<WorkflowCatalog>("workflow.catalog.get", { ...req }),
  // ----- ITSM Step 16: local Relay (pass-throughs only; the Rust
  // engine is the sole authority — see src/shared/ipc.ts). -----
  getRelayHealth: (req: { sessionId: string }) =>
    invoke<RelayHealth>("relay.health", { ...req }),
  startRelayWorker: (req: { sessionId: string }) =>
    invoke<RelayHealth>("relay.worker.start", { ...req }),
  submitRelayJob: (req: { sessionId: string; capability: string; targetCiId: string; endpointId?: string; groupId?: string; changeId?: string; idempotencyKey?: string }) =>
    invoke<RelayJob>("relay.job.submit", { ...req }),
  getRelayJob: (req: { sessionId: string; jobId: string }) =>
    invoke<RelayJobDetail>("relay.job.get", { ...req }),
  listRelayJobs: (req: { sessionId: string; state?: string; capability?: string; limit?: number; offset?: number }) =>
    invoke<RelayJobListResponse>("relay.job.list", { ...req }),
  cancelRelayJob: (req: { sessionId: string; jobId: string; reason: string }) =>
    invoke<RelayJob>("relay.job.cancel", { ...req }),
  createRelayGroup: (req: { sessionId: string; name: string; rolloutStage?: string; labOnly?: boolean }) =>
    invoke<RelayGroup>("relay.group.create", { ...req }),
  listRelayGroups: (req: { sessionId: string }) =>
    invoke<RelayGroup[]>("relay.group.list", { ...req }),
  getRelayGroup: (req: { sessionId: string; groupId: string }) =>
    invoke<RelayGroup>("relay.group.get", { ...req }),
  addRelayGroupMember: (req: { sessionId: string; groupId: string; ciId: string }) =>
    invoke<RelayGroup>("relay.group.addMember", { ...req }),
  removeRelayGroupMember: (req: { sessionId: string; groupId: string; ciId: string }) =>
    invoke<RelayGroup>("relay.group.removeMember", { ...req }),
  suspendRelayGroup: (req: { sessionId: string; groupId: string; reason?: string }) =>
    invoke<RelayGroup>("relay.group.suspend", { ...req }),
  revokeRelayGroup: (req: { sessionId: string; groupId: string; reason?: string }) =>
    invoke<RelayGroup>("relay.group.revoke", { ...req }),
  registerRelayNode: (req: { sessionId: string; name: string; endpointId?: string; groupId?: string }) =>
    invoke<RelayNode>("relay.node.register", { ...req }),
  listRelayNodes: (req: { sessionId: string; groupId?: string; state?: string }) =>
    invoke<RelayNode[]>("relay.node.list", { ...req }),
  getRelayNode: (req: { sessionId: string; nodeId: string }) =>
    invoke<RelayNode>("relay.node.get", { ...req }),
  suspendRelayNode: (req: { sessionId: string; nodeId: string; reason?: string }) =>
    invoke<RelayNode>("relay.node.suspend", { ...req }),
  revokeRelayNode: (req: { sessionId: string; nodeId: string; reason?: string }) =>
    invoke<RelayNode>("relay.node.revoke", { ...req }),
  trustRelayHostKey: (req: { sessionId: string; host: string; fingerprint: string; endpointId?: string; algorithm?: string }) =>
    invoke<RelayHostKey>("relay.hostkey.trust", { ...req }),
  listRelayHostKeys: (req: { sessionId: string; host?: string }) =>
    invoke<RelayHostKey[]>("relay.hostkey.list", { ...req }),
  rotateRelayHostKey: (req: { sessionId: string; hostKeyId: string; fingerprint: string; algorithm?: string }) =>
    invoke<RelayHostKey>("relay.hostkey.rotate", { ...req }),
  revokeRelayHostKey: (req: { sessionId: string; hostKeyId: string }) =>
    invoke<RelayHostKey>("relay.hostkey.revoke", { ...req }),
  listRelayEvidence: (req: { sessionId: string; jobId?: string; recordType?: string; recordId?: string; limit?: number; offset?: number }) =>
    invoke<RelayEvidenceListResponse>("relay.evidence.list", { ...req }),
  getRelayEvidence: (req: { sessionId: string; evidenceId: string }) =>
    invoke<RelayEvidence>("relay.evidence.get", { ...req }),
  getRelayEvidenceChunk: (req: { sessionId: string; evidenceId: string; offset: number; length?: number }) =>
    invoke<RelayEvidenceChunk>("relay.evidence.getChunk", { ...req }),
  deleteRelayEvidence: (req: { sessionId: string; evidenceId: string }) =>
    invoke<{ id: string; deleted: boolean }>("relay.evidence.delete", { ...req }),
  createRelayEndpoint: (req: { sessionId: string; ciId: string; kind: string; address: string; port?: number; transport?: string; tlsVerify?: boolean; isPrimary?: boolean }) =>
    invoke<RelayEndpoint>("relay.endpoint.create", { ...req }),
  listRelayEndpoints: (req: { sessionId: string; ciId?: string; kind?: string; state?: string }) =>
    invoke<RelayEndpoint[]>("relay.endpoint.list", { ...req }),
  getRelayEndpoint: (req: { sessionId: string; endpointId: string }) =>
    invoke<RelayEndpoint>("relay.endpoint.get", { ...req }),
  updateRelayEndpoint: (req: { sessionId: string; endpointId: string; host?: string; port?: number; platform?: string }) =>
    invoke<RelayEndpoint>("relay.endpoint.update", { ...req }),
  retireRelayEndpoint: (req: { sessionId: string; endpointId: string; reason?: string }) =>
    invoke<RelayEndpoint>("relay.endpoint.retire", { ...req }),
  setRelayPlatformFacts: (req: { sessionId: string; ciId: string; platform: string; platformVersion?: string; model?: string; serial?: string }) =>
    invoke<RelayPlatformFacts>("relay.device.setPlatformFacts", { ...req }),
  getRelayPlatformFacts: (req: { sessionId: string; ciId: string }) =>
    invoke<RelayPlatformFacts>("relay.device.getPlatformFacts", { ...req }),
  setRelayCredential: (req: { sessionId: string; ciId: string; secretRef: string; endpointId?: string; username?: string; kind?: string; privilege?: string }) =>
    invoke<RelayCredentialRef>("relay.device.setCredential", { ...req }),
  listRelayCredentials: (req: { sessionId: string; ciId: string }) =>
    invoke<RelayCredentialRef[]>("relay.device.listCredentials", { ...req }),
  revokeRelayCredential: (req: { sessionId: string; credentialId: string; reason?: string }) =>
    invoke<RelayCredentialRef>("relay.device.revokeCredential", { ...req }),
  compareRelayBaseline: (req: { sessionId: string; ciId: string; baselineId?: string }) =>
    invoke<RelayBaselineComparison>("relay.device.compareBaseline", { ...req }),
  listRelayCapabilities: (req: { sessionId: string; platform?: string }) =>
    invoke<RelayPlatformCapability[]>("relay.platform.listCapabilities", { ...req }),
  setRelayCapability: (req: { sessionId: string; platform: string; capability: string; supported: boolean }) =>
    invoke<RelayPlatformCapability>("relay.platform.setCapability", { ...req }),
  // ----- ITSM Step 17: pre/post checks + TextFSM templates
  // (pass-throughs only; the Rust engine is the sole authority
  // — see src/shared/ipc.ts). -----
  createCheckPack: (req: { sessionId: string; name: string; changeType: string; platform: string; parameters?: CheckParameter[]; pre?: CheckSpec[]; post?: CheckSpec[]; sourceYaml?: string }) =>
    invoke<CheckPack>("checks.pack.create", { ...req }),
  getCheckPack: (req: { sessionId: string; packId: string; version?: number }) =>
    invoke<CheckPack>("checks.pack.get", { ...req }),
  listCheckPacks: (req: { sessionId: string; platform?: string; changeType?: string; status?: string }) =>
    invoke<CheckPack[]>("checks.pack.list", { ...req }),
  updateCheckPack: (req: { sessionId: string; packId: string; version: number; parameters?: CheckParameter[]; pre?: CheckSpec[]; post?: CheckSpec[]; sourceYaml?: string }) =>
    invoke<CheckPack>("checks.pack.update", { ...req }),
  publishCheckPack: (req: { sessionId: string; packId: string; version: number }) =>
    invoke<CheckPack>("checks.pack.publish", { ...req }),
  retireCheckPack: (req: { sessionId: string; packId: string; version: number; reason?: string }) =>
    invoke<CheckPack>("checks.pack.retire", { ...req }),
  testCheckPack: (req: { sessionId: string; packId: string; version: number; targetCiId: string; parameters?: Record<string, unknown> }) =>
    invoke<CheckPackTestResult>("checks.pack.test", { ...req }),
  runPrecheck: (req: { sessionId: string; packId: string; packVersion: number; targetCiId?: string; targetCiIds?: string[]; parameters?: Record<string, unknown>; changeId?: string }) =>
    invoke<CheckRun>("checks.precheck.run", { ...req }),
  runVerify: (req: { sessionId: string; packId: string; packVersion?: number; targetCiId?: string; targetCiIds?: string[]; parameters?: Record<string, unknown>; changeId?: string; preRunId?: string; phase?: "post" | "soak"; mode: CheckVerifyMode }) =>
    invoke<CheckRun>("checks.verify.run", { ...req }),
  executeCheckRollback: (req: { sessionId: string; changeId: string; runId?: string; targetCiIds?: string[] }) =>
    invoke<CheckRollbackResult>("checks.rollback.execute", { ...req }),
  getCheckRun: (req: { sessionId: string; runId: string }) =>
    invoke<CheckRun>("checks.run.get", { ...req }),
  listCheckRuns: (req: { sessionId: string; changeId?: string; packId?: string; limit?: number; offset?: number }) =>
    invoke<CheckRun[]>("checks.run.list", { ...req }),
  createTextFsmTemplate: (req: { sessionId: string; name: string; platform: string; command: string; scope: TextFsmTemplateScope; scopeId?: string; body: string; baseBuiltinVersion?: number }) =>
    invoke<TextFsmTemplate>("textfsm.template.create", { ...req }),
  getTextFsmTemplate: (req: { sessionId: string; templateId: string; version?: number }) =>
    invoke<TextFsmTemplate>("textfsm.template.get", { ...req }),
  listTextFsmTemplates: (req: { sessionId: string; platform?: string; command?: string; scope?: string; status?: string }) =>
    invoke<TextFsmTemplate[]>("textfsm.template.list", { ...req }),
  updateTextFsmTemplate: (req: { sessionId: string; templateId: string; version: number; body?: string; name?: string; command?: string; scopeId?: string; baseBuiltinVersion?: number }) =>
    invoke<TextFsmTemplate>("textfsm.template.update", { ...req }),
  publishTextFsmTemplate: (req: { sessionId: string; templateId: string; version: number }) =>
    invoke<TextFsmTemplate>("textfsm.template.publish", { ...req }),
  retireTextFsmTemplate: (req: { sessionId: string; templateId: string; version: number; reason?: string }) =>
    invoke<TextFsmTemplate>("textfsm.template.retire", { ...req }),
  validateTextFsmTemplate: (req: { sessionId: string; body: string; platform?: string; command?: string }) =>
    invoke<TextFsmValidateResult>("textfsm.template.validate", { ...req }),
  testParseTextFsmTemplate: (req: { sessionId: string; platform: string; command: string; output: string; body?: string }) =>
    invoke<TextFsmParseResult>("textfsm.template.testParse", { ...req }),
  getTextFsmCoverage: (req: { sessionId: string; platform: string }) =>
    invoke<TextFsmCoverage>("textfsm.coverage", { ...req }),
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
  startChangePrecheck: (req: StartPrecheckRequest) =>
    invoke<Change>("itsm.change.startPrecheck", { ...req }),
  completeChangePrecheck: (req: CompleteChangePrecheckRequest) =>
    invoke<Change>("itsm.change.completePrecheck", { ...req }),
  recordChangeBackup: (req: RecordChangeBackupRequest) =>
    invoke<Change>("itsm.change.recordBackup", { ...req }),
  dryRunChange: (req: DryRunChangeRequest) =>
    invoke<Change>("itsm.change.dryRun", { ...req }),
  executeChange: (req: ExecuteChangeRequest) =>
    invoke<Change>("itsm.change.execute", { ...req }),
  recordChangeExecution: (req: RecordChangeExecutionRequest) =>
    invoke<Change>("itsm.change.recordExecution", { ...req }),
  rollbackChange: (req: RollbackChangeRequest) =>
    invoke<Change>("itsm.change.rollback", { ...req }),
  verifyChange: (req: VerifyChangeRequest) =>
    invoke<Change>("itsm.change.verify", { ...req }),
  closeChange: (req: CloseChangeRequest) =>
    invoke<Change>("itsm.change.close", { ...req }),
  cancelChange: (req: CancelChangeRequest) =>
    invoke<Change>("itsm.change.cancel", { ...req }),
  addChangeComment: (req: AddChangeCommentRequest) =>
    invoke<ChangeActivity>("itsm.change.addComment", { ...req }),
  addChangeWorkNote: (req: AddChangeWorkNoteRequest) =>
    invoke<ChangeActivity>("itsm.change.addWorkNote", { ...req }),
  addChangeLink: (req: AddChangeLinkRequest) =>
    invoke<ChangeLink>("itsm.change.addLink", { ...req }),
  removeChangeLink: (req: RemoveChangeLinkRequest) =>
    invoke<Change>("itsm.change.removeLink", { ...req }),
  addChangeAttachment: (req: AddChangeAttachmentRequest) =>
    invoke<ChangeAttachment>("itsm.change.addAttachment", { ...req }),
  listChangeAttachments: (req: { sessionId: string; id?: string; number?: string }) =>
    invoke<ChangeAttachment[]>("itsm.change.listAttachments", { ...req }),
  setChangeCustomFieldValue: (req: SetChangeCustomFieldValueRequest) =>
    invoke<Change>("itsm.change.setCustomFieldValue", { ...req }),
  listChangeActivities: (req: ListChangeActivitiesRequest) =>
    invoke<ChangeActivity[]>("itsm.change.listActivities", { ...req }),
  listChangeCalendar: (req: ListChangeCalendarRequest) =>
    invoke<ChangeCalendarResult>("itsm.change.listCalendar", { ...req }),
  addChangeCalendarEntry: (req: AddChangeCalendarEntryRequest) =>
    invoke<ChangeCalendarEntry>("itsm.change.addCalendarEntry", { ...req }),
  createChangeTemplate: (req: CreateChangeTemplateRequest) =>
    invoke<ChangeTemplate>("itsm.change.createTemplate", { ...req }),
  listChangeTemplates: (req: ListChangeTemplatesRequest) =>
    invoke<ListChangeTemplatesResponse>("itsm.change.listTemplates", { ...req }),
  getChangeTemplate: (req: GetChangeTemplateRequest) =>
    invoke<ChangeTemplate>("itsm.change.getTemplate", { ...req }),
  deactivateChangeTemplate: (req: DeactivateChangeTemplateRequest) =>
    invoke<ChangeTemplate>("itsm.change.deactivateTemplate", { ...req }),
  deleteChange: (req: DeleteChangeRequest) =>
    invoke<{ id: string; number: string; deleted: boolean }>("itsm.change.delete", { ...req }),
  // ----- ITSM Step 4: problems, requests, catalog, CMDB, SLA,
  // knowledge, generic approvals (pass-throughs only; the Rust
  // engine is the sole authority — see src/shared/ipc.ts). -----
  listGenericApprovals: (req: Parameters<MoleculeApi["listGenericApprovals"]>[0]) =>
    invoke<GenericApproval[]>("itsm.approval.list", { ...req }),
  getGenericApproval: (req: Parameters<MoleculeApi["getGenericApproval"]>[0]) =>
    invoke<GenericApproval>("itsm.approval.get", { ...req }),
  decideGenericApproval: (req: Parameters<MoleculeApi["decideGenericApproval"]>[0]) =>
    invoke<GenericApproval>("itsm.approval.decide", { ...req }),
  revokeGenericApproval: (req: Parameters<MoleculeApi["revokeGenericApproval"]>[0]) =>
    invoke<GenericApproval>("itsm.approval.revoke", { ...req }),
  listProblems: (req: Parameters<MoleculeApi["listProblems"]>[0]) =>
    invoke<Problem[]>("itsm.problem.list", { ...req }),
  getProblem: (req: Parameters<MoleculeApi["getProblem"]>[0]) =>
    invoke<Problem>("itsm.problem.get", { ...req }),
  createProblem: (req: Parameters<MoleculeApi["createProblem"]>[0]) =>
    invoke<Problem>("itsm.problem.create", { ...req }),
  createProblemFromIncidents: (req: Parameters<MoleculeApi["createProblemFromIncidents"]>[0]) =>
    invoke<Problem>("itsm.problem.createFromIncidents", { ...req }),
  updateProblem: (req: Parameters<MoleculeApi["updateProblem"]>[0]) =>
    invoke<Problem>("itsm.problem.update", { ...req }),
  transitionProblem: (req: Parameters<MoleculeApi["transitionProblem"]>[0]) =>
    invoke<Problem>("itsm.problem.transition", { ...req }),
  resolveProblem: (req: Parameters<MoleculeApi["resolveProblem"]>[0]) =>
    invoke<Problem>("itsm.problem.resolve", { ...req }),
  closeProblem: (req: Parameters<MoleculeApi["closeProblem"]>[0]) =>
    invoke<Problem>("itsm.problem.close", { ...req }),
  reopenProblem: (req: Parameters<MoleculeApi["reopenProblem"]>[0]) =>
    invoke<Problem>("itsm.problem.reopen", { ...req }),
  cancelProblem: (req: Parameters<MoleculeApi["cancelProblem"]>[0]) =>
    invoke<Problem>("itsm.problem.cancel", { ...req }),
  assignProblem: (req: Parameters<MoleculeApi["assignProblem"]>[0]) =>
    invoke<Problem>("itsm.problem.assign", { ...req }),
  recordProblemRootCause: (req: Parameters<MoleculeApi["recordProblemRootCause"]>[0]) =>
    invoke<Problem>("itsm.problem.recordRootCause", { ...req }),
  markProblemKnownError: (req: Parameters<MoleculeApi["markProblemKnownError"]>[0]) =>
    invoke<Problem>("itsm.problem.markKnownError", { ...req }),
  addProblemWorkaround: (req: Parameters<MoleculeApi["addProblemWorkaround"]>[0]) =>
    invoke<Problem>("itsm.problem.addWorkaround", { ...req }),
  linkProblemIncident: (req: Parameters<MoleculeApi["linkProblemIncident"]>[0]) =>
    invoke<Problem>("itsm.problem.linkIncident", { ...req }),
  unlinkProblemIncident: (req: Parameters<MoleculeApi["unlinkProblemIncident"]>[0]) =>
    invoke<Problem>("itsm.problem.unlinkIncident", { ...req }),
  linkProblemChange: (req: Parameters<MoleculeApi["linkProblemChange"]>[0]) =>
    invoke<Problem>("itsm.problem.linkChange", { ...req }),
  getProblemRecurrence: (req: Parameters<MoleculeApi["getProblemRecurrence"]>[0]) =>
    invoke<ProblemRecurrence>("itsm.problem.recurrence", { ...req }),
  addProblemActionItem: (req: Parameters<MoleculeApi["addProblemActionItem"]>[0]) =>
    invoke<Problem>("itsm.problem.addActionItem", { ...req }),
  updateProblemActionItem: (req: Parameters<MoleculeApi["updateProblemActionItem"]>[0]) =>
    invoke<Problem>("itsm.problem.updateActionItem", { ...req }),
  addProblemEvidence: (req: Parameters<MoleculeApi["addProblemEvidence"]>[0]) =>
    invoke<Problem>("itsm.problem.addEvidence", { ...req }),
  addProblemComment: (req: Parameters<MoleculeApi["addProblemComment"]>[0]) =>
    invoke<Problem>("itsm.problem.addComment", { ...req }),
  listProblemActivities: (req: Parameters<MoleculeApi["listProblemActivities"]>[0]) =>
    invoke<ProblemActivity[]>("itsm.problem.listActivities", { ...req }),
  deleteProblem: (req: Parameters<MoleculeApi["deleteProblem"]>[0]) =>
    invoke<{ id: string; number: string; deleted: boolean }>("itsm.problem.delete", { ...req }),
  createProblemKnowledgeDraft: (req: Parameters<MoleculeApi["createProblemKnowledgeDraft"]>[0]) =>
    invoke<KnowledgeArticle>("itsm.problem.createKnowledgeDraft", { ...req }),
  listRequests: (req: Parameters<MoleculeApi["listRequests"]>[0]) =>
    invoke<ServiceRequest[]>("itsm.request.list", { ...req }),
  getRequest: (req: Parameters<MoleculeApi["getRequest"]>[0]) =>
    invoke<ServiceRequest>("itsm.request.get", { ...req }),
  createRequest: (req: Parameters<MoleculeApi["createRequest"]>[0]) =>
    invoke<ServiceRequest>("itsm.request.create", { ...req }),
  transitionRequest: (req: Parameters<MoleculeApi["transitionRequest"]>[0]) =>
    invoke<ServiceRequest>("itsm.request.transition", { ...req }),
  triageRequest: (req: Parameters<MoleculeApi["triageRequest"]>[0]) =>
    invoke<ServiceRequest>("itsm.request.triage", { ...req }),
  requestRequestApproval: (req: Parameters<MoleculeApi["requestRequestApproval"]>[0]) =>
    invoke<ServiceRequest>("itsm.request.requestApproval", { ...req }),
  decideRequestApproval: (req: Parameters<MoleculeApi["decideRequestApproval"]>[0]) =>
    invoke<GenericApproval>("itsm.request.decideApproval", { ...req }),
  startRequestFulfilment: (req: Parameters<MoleculeApi["startRequestFulfilment"]>[0]) =>
    invoke<ServiceRequest>("itsm.request.startFulfilment", { ...req }),
  updateRequestTask: (req: Parameters<MoleculeApi["updateRequestTask"]>[0]) =>
    invoke<ServiceRequest>("itsm.request.updateTask", { ...req }),
  fulfilRequest: (req: Parameters<MoleculeApi["fulfilRequest"]>[0]) =>
    invoke<ServiceRequest>("itsm.request.fulfil", { ...req }),
  closeRequest: (req: Parameters<MoleculeApi["closeRequest"]>[0]) =>
    invoke<ServiceRequest>("itsm.request.close", { ...req }),
  reopenRequest: (req: Parameters<MoleculeApi["reopenRequest"]>[0]) =>
    invoke<ServiceRequest>("itsm.request.reopen", { ...req }),
  cancelRequest: (req: Parameters<MoleculeApi["cancelRequest"]>[0]) =>
    invoke<ServiceRequest>("itsm.request.cancel", { ...req }),
  addRequestComment: (req: Parameters<MoleculeApi["addRequestComment"]>[0]) =>
    invoke<ServiceRequest>("itsm.request.addComment", { ...req }),
  addRequestAttachment: (req: Parameters<MoleculeApi["addRequestAttachment"]>[0]) =>
    invoke<ServiceRequest>("itsm.request.addAttachment", { ...req }),
  listRequestAttachments: (req: Parameters<MoleculeApi["listRequestAttachments"]>[0]) =>
    invoke<RequestAttachment[]>("itsm.request.listAttachments", { ...req }),
  listRequestActivities: (req: Parameters<MoleculeApi["listRequestActivities"]>[0]) =>
    invoke<RequestActivity[]>("itsm.request.listActivities", { ...req }),
  deleteRequest: (req: Parameters<MoleculeApi["deleteRequest"]>[0]) =>
    invoke<{ id: string; number: string; deleted: boolean }>("itsm.request.delete", { ...req }),
  createChangeFromRequest: (req: Parameters<MoleculeApi["createChangeFromRequest"]>[0]) =>
    invoke<Change>("itsm.request.createChange", { ...req }),
  listCatalogItems: (req: Parameters<MoleculeApi["listCatalogItems"]>[0]) =>
    invoke<CatalogItem[]>("itsm.catalog.list", { ...req }),
  getCatalogItem: (req: Parameters<MoleculeApi["getCatalogItem"]>[0]) =>
    invoke<CatalogItem>("itsm.catalog.get", { ...req }),
  listCatalogCategories: (req: Parameters<MoleculeApi["listCatalogCategories"]>[0]) =>
    invoke<CatalogCategoryCount[]>("itsm.catalog.listCategories", { ...req }),
  createCatalogItem: (req: Parameters<MoleculeApi["createCatalogItem"]>[0]) =>
    invoke<CatalogItem>("itsm.catalog.create", { ...req }),
  updateCatalogItem: (req: Parameters<MoleculeApi["updateCatalogItem"]>[0]) =>
    invoke<CatalogItem>("itsm.catalog.update", { ...req }),
  deactivateCatalogItem: (req: Parameters<MoleculeApi["deactivateCatalogItem"]>[0]) =>
    invoke<CatalogItem>("itsm.catalog.deactivate", { ...req }),
  activateCatalogItem: (req: Parameters<MoleculeApi["activateCatalogItem"]>[0]) =>
    invoke<CatalogItem>("itsm.catalog.activate", { ...req }),
  orderCatalogItem: (req: Parameters<MoleculeApi["orderCatalogItem"]>[0]) =>
    invoke<ServiceRequest>("itsm.catalog.order", { ...req }),
  listCmdbClasses: (req: Parameters<MoleculeApi["listCmdbClasses"]>[0]) =>
    invoke<CmdbClass[]>("itsm.cmdb.listClasses", { ...req }),
  getCmdbClass: (req: Parameters<MoleculeApi["getCmdbClass"]>[0]) =>
    invoke<CmdbClass>("itsm.cmdb.getClass", { ...req }),
  listCis: (req: Parameters<MoleculeApi["listCis"]>[0]) =>
    invoke<ConfigurationItem[]>("itsm.cmdb.listCis", { ...req }),
  getCi: (req: Parameters<MoleculeApi["getCi"]>[0]) =>
    invoke<ConfigurationItem>("itsm.cmdb.getCi", { ...req }),
  createCi: (req: Parameters<MoleculeApi["createCi"]>[0]) =>
    invoke<ConfigurationItem>("itsm.cmdb.createCi", { ...req }),
  updateCi: (req: Parameters<MoleculeApi["updateCi"]>[0]) =>
    invoke<ConfigurationItem>("itsm.cmdb.updateCi", { ...req }),
  transitionCi: (req: Parameters<MoleculeApi["transitionCi"]>[0]) =>
    invoke<ConfigurationItem>("itsm.cmdb.transitionCi", { ...req }),
  deleteCi: (req: Parameters<MoleculeApi["deleteCi"]>[0]) =>
    invoke<{ id: string; number: string; deleted: boolean }>("itsm.cmdb.deleteCi", { ...req }),
  addCiRelationship: (req: Parameters<MoleculeApi["addCiRelationship"]>[0]) =>
    invoke<CmdbRelationship>("itsm.cmdb.addRelationship", { ...req }),
  removeCiRelationship: (req: Parameters<MoleculeApi["removeCiRelationship"]>[0]) =>
    invoke<{ id: string; deleted: boolean }>("itsm.cmdb.removeRelationship", { ...req }),
  listCiRelationships: (req: Parameters<MoleculeApi["listCiRelationships"]>[0]) =>
    invoke<CmdbRelationship[]>("itsm.cmdb.listRelationships", { ...req }),
  getCiTopology: (req: Parameters<MoleculeApi["getCiTopology"]>[0]) =>
    invoke<CiTopologyResult>("itsm.cmdb.topology", { ...req }),
  getCiBlastRadius: (req: Parameters<MoleculeApi["getCiBlastRadius"]>[0]) =>
    invoke<CiBlastRadiusResult>("itsm.cmdb.blastRadius", { ...req }),
  findCiDuplicates: (req: Parameters<MoleculeApi["findCiDuplicates"]>[0]) =>
    invoke<CiDuplicateResult>("itsm.cmdb.findDuplicates", { ...req }),
  mergeCis: (req: Parameters<MoleculeApi["mergeCis"]>[0]) =>
    invoke<ConfigurationItem>("itsm.cmdb.mergeCis", { ...req }),
  listSlaPolicies: (req: Parameters<MoleculeApi["listSlaPolicies"]>[0]) =>
    invoke<SlaPolicy[]>("itsm.sla.listPolicies", { ...req }),
  getSlaPolicy: (req: Parameters<MoleculeApi["getSlaPolicy"]>[0]) =>
    invoke<SlaPolicy>("itsm.sla.getPolicy", { ...req }),
  createSlaPolicy: (req: Parameters<MoleculeApi["createSlaPolicy"]>[0]) =>
    invoke<SlaPolicy>("itsm.sla.createPolicy", { ...req }),
  updateSlaPolicy: (req: Parameters<MoleculeApi["updateSlaPolicy"]>[0]) =>
    invoke<SlaPolicy>("itsm.sla.updatePolicy", { ...req }),
  deactivateSlaPolicy: (req: Parameters<MoleculeApi["deactivateSlaPolicy"]>[0]) =>
    invoke<SlaPolicy>("itsm.sla.deactivatePolicy", { ...req }),
  listSlaCalendars: (req: Parameters<MoleculeApi["listSlaCalendars"]>[0]) =>
    invoke<SlaCalendar[]>("itsm.sla.listCalendars", { ...req }),
  getSlaCalendar: (req: Parameters<MoleculeApi["getSlaCalendar"]>[0]) =>
    invoke<SlaCalendar>("itsm.sla.getCalendar", { ...req }),
  createSlaCalendar: (req: Parameters<MoleculeApi["createSlaCalendar"]>[0]) =>
    invoke<SlaCalendar>("itsm.sla.createCalendar", { ...req }),
  updateSlaCalendar: (req: Parameters<MoleculeApi["updateSlaCalendar"]>[0]) =>
    invoke<SlaCalendar>("itsm.sla.updateCalendar", { ...req }),
  evaluateSla: (req: Parameters<MoleculeApi["evaluateSla"]>[0]) =>
    invoke<SlaEvaluateResult>("itsm.sla.evaluate", { ...req }),
  pauseSla: (req: Parameters<MoleculeApi["pauseSla"]>[0]) =>
    invoke<{ entityId: string; entityType: string; slaPaused: boolean }>("itsm.sla.pause", { ...req }),
  resumeSla: (req: Parameters<MoleculeApi["resumeSla"]>[0]) =>
    invoke<{ entityId: string; entityType: string; pausedMinutes: number; slaPaused: boolean }>("itsm.sla.resume", { ...req }),
  listSlaEvaluations: (req: Parameters<MoleculeApi["listSlaEvaluations"]>[0]) =>
    invoke<SlaEvaluation[]>("itsm.sla.listEvaluations", { ...req }),
  listKnowledgeArticles: (req: Parameters<MoleculeApi["listKnowledgeArticles"]>[0]) =>
    invoke<KnowledgeArticle[]>("itsm.knowledge.list", { ...req }),
  getKnowledgeArticle: (req: Parameters<MoleculeApi["getKnowledgeArticle"]>[0]) =>
    invoke<KnowledgeArticle>("itsm.knowledge.get", { ...req }),
  createKnowledgeArticle: (req: Parameters<MoleculeApi["createKnowledgeArticle"]>[0]) =>
    invoke<KnowledgeArticle>("itsm.knowledge.create", { ...req }),
  updateKnowledgeArticle: (req: Parameters<MoleculeApi["updateKnowledgeArticle"]>[0]) =>
    invoke<KnowledgeArticle>("itsm.knowledge.update", { ...req }),
  submitKnowledgeForReview: (req: Parameters<MoleculeApi["submitKnowledgeForReview"]>[0]) =>
    invoke<KnowledgeArticle>("itsm.knowledge.submitForReview", { ...req }),
  publishKnowledgeArticle: (req: Parameters<MoleculeApi["publishKnowledgeArticle"]>[0]) =>
    invoke<KnowledgeArticle>("itsm.knowledge.publish", { ...req }),
  requestKnowledgeApproval: (req: Parameters<MoleculeApi["requestKnowledgeApproval"]>[0]) =>
    invoke<GenericApproval>("itsm.knowledge.requestApproval", { ...req }),
  archiveKnowledgeArticle: (req: Parameters<MoleculeApi["archiveKnowledgeArticle"]>[0]) =>
    invoke<KnowledgeArticle>("itsm.knowledge.archive", { ...req }),
  expireKnowledgeArticle: (req: Parameters<MoleculeApi["expireKnowledgeArticle"]>[0]) =>
    invoke<KnowledgeArticle>("itsm.knowledge.expire", { ...req }),
  addKnowledgeFeedback: (req: Parameters<MoleculeApi["addKnowledgeFeedback"]>[0]) =>
    invoke<KnowledgeArticle>("itsm.knowledge.addFeedback", { ...req }),
  linkKnowledgeRecord: (req: Parameters<MoleculeApi["linkKnowledgeRecord"]>[0]) =>
    invoke<KnowledgeArticle>("itsm.knowledge.linkRecord", { ...req }),
  listKnowledgeRevisions: (req: Parameters<MoleculeApi["listKnowledgeRevisions"]>[0]) =>
    invoke<KnowledgeRevision[]>("itsm.knowledge.listRevisions", { ...req }),
  deleteKnowledgeArticle: (req: Parameters<MoleculeApi["deleteKnowledgeArticle"]>[0]) =>
    invoke<{ id: string; number: string; deleted: boolean }>("itsm.knowledge.delete", { ...req }),
  createCmdbClass: (req: Parameters<MoleculeApi["createCmdbClass"]>[0]) =>
    invoke<CmdbClass>("itsm.cmdb.createClass", { ...req }),
  reconcileCiCandidate: (req: Parameters<MoleculeApi["reconcileCiCandidate"]>[0]) =>
    invoke<CiReconcileResult>("itsm.cmdb.reconcileCandidate", { ...req }),
  listReconConflicts: (req: Parameters<MoleculeApi["listReconConflicts"]>[0]) =>
    invoke<CmdbReconConflict[]>("itsm.cmdb.listReconConflicts", { ...req }),
  resolveReconConflict: (req: Parameters<MoleculeApi["resolveReconConflict"]>[0]) =>
    invoke<{ id: string; state: string; chosenSource: string }>("itsm.cmdb.resolveReconConflict", { ...req }),
  setStep4CustomFieldValue: (req: Parameters<MoleculeApi["setStep4CustomFieldValue"]>[0]) =>
    invoke<{ recordType: string; recordId: string; key: string; value: unknown }>("itsm.cmdb.setCustomFieldValue", { ...req }),
  onEngineStatus: (cb: (event: EngineStatusEvent) => void) => {
    const listener = (_event: unknown, payload: EngineStatusEvent) => cb(payload);
    ipcRenderer.on("molecule:engine-status", listener);
    return () => {
      ipcRenderer.removeListener("molecule:engine-status", listener);
    };
  },
};

contextBridge.exposeInMainWorld("molecule", api);
