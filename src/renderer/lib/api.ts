/**
 * Renderer API access (Phase C).
 *
 * The UI reaches privileged operations through `window.molecule`,
 * exposed by the preload bridge — or, when the renderer runs in a
 * plain browser (Docker web serving), through the same-origin web
 * bridge (`lib/webBridge.ts`), which POSTs to /api/rpc. Both bridges
 * implement the same `MoleculeApi` surface and return the engine's
 * `ApiResult` envelope verbatim; the engine is the sole authority in
 * both cases. If neither bridge is present (e.g. the renderer is
 * opened in a plain browser for design review), calls fall back to
 * an honest unavailable/empty result — never a faked success.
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
  CatalogCategoryCount,
  CatalogItem,
  CiBlastRadiusResult,
  CiDuplicateResult,
  CiReconcileResult,
  CiTopologyResult,
  CmdbClass,
  CmdbReconConflict,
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
  type AaaClient,
  type AaaPolicy,
  type AccessDecision,
  type AccountingRecord,
  type AddChangeAttachmentRequest,
  type AddChangeCalendarEntryRequest,
  type AddChangeCommentRequest,
  type AddChangeLinkRequest,
  type AddChangeWorkNoteRequest,
  type CancelChangeRequest,
  type ChangeCalendarResult,
  type ChangePasswordResponse,
  type CloseChangeRequest,
  type DeleteChangeRequest,
  type DryRunChangeRequest,
  type ExecuteChangeRequest,
  type ListChangeTemplatesResponse,
  type RecordChangeBackupRequest,
  type RemoveChangeLinkRequest,
  type RollbackChangeRequest,
  type SetChangeCustomFieldValueRequest,
  type StartPrecheckRequest,
  type AddClientResponse,
  type ApiResult,
  type AppSettings,
  type AppStatus,
  type Approval,
  type AuditChainVerification,
  type AuditEvent,
  type AuditFilters,
  type AuthPolicy,
  type Change,
  type ChangeActivity,
  type ChangeAttachment,
  type ChangeCalendarEntry,
  type ChangeLink,
  type ChangeTemplate,
  type CheckChangeConflictsRequest,
  type CheckChangeConflictsResponse,
  type CompleteChangePrecheckRequest,
  type CreateAaaPolicyRequest,
  type CreateChangeFromIncidentRequest,
  type CreateChangeRequest,
  type CreateChangeTemplateRequest,
  type CreateClientRequest,
  type CreateCustomFieldRequest,
  type CreateGroupRequest,
  type CreateIncidentRequest,
  type CreateRoleRequest,
  type CreateSecretRequest,
  type CreateUserRequest,
  type CustomFieldDefinition,
  CustomFieldRecordType,
  type CustomFieldMigrationReport,
  type DecideApprovalRequest,
  type DecideChangeApprovalRequest,
  type EngineStatusEvent,
  type EsConfig,
  type EsConfigureRequest,
  type EsRebuildResult,
  type EsReconcileResult,
  type FirstAdminRequest,
  type FirstAdminResponse,
  type HealthEntry,
  type Incident,
  type IncidentActivity,
  type IncidentAttachment,
  type IncidentLink,
  type ListChangesRequest,
  type ListChangesResponse,
  type ListIncidentsRequest,
  type ListIncidentsResponse,
  type LoginResponse,
  type MfaChallengeRequest,
  type MfaSetupResponse,
  type MoleculeApi,
  type OutboxDispatchResult,
  type OutboxEvent,
  type OutboxStatus,
  type RadiusConfig,
  type RecordChangeExecutionRequest,
  type RegenerateRecoveryCodesResponse,
  type RequestApprovalRequest,
  type RequestChangeApprovalRequest,
  type RevokeChangeApprovalRequest,
  type Role,
  type RotateClientSecretResponse,
  type ScheduleChangeRequest,
  type SearchMapping,
  type SearchElasticsearchState,
  type SearchQueryRequest,
  type SearchQueryResponse,
  type SearchReconcileResult,
  type SearchRecordType,
  type SearchReindexResult,
  type SearchStatus,
  type IntegrationAdapter,
  type IntegrationAdapterProfile,
  type IntegrationCapability,
  type IntegrationDefaultMapping,
  type IntegrationConnectionTest,
  type IntegrationCorrelation,
  type IntegrationDryRun,
  type IntegrationGenericDefinition,
  type IntegrationHealth,
  type IntegrationInstance,
  type IntegrationMapping,
  type IntegrationMappingDefinition,
  type IntegrationReviewItem,
  type IntegrationSelectedEndpoint,
  type IntegrationSnapshot,
  type IntegrationSyncRun,
  type IntegrationSyncRunResult,
  type IntelDataset,
  type IntelDatasetCreateRequest,
  type IntelDecision,
  type IntelDecisionRequest,
  type IntelEvaluation,
  type IntelFeatures,
  type IntelFeedback,
  type IntelFeedbackRequest,
  type IntelModel,
  type IntelModelRegisterRequest,
  type IntelCalibration,
  type IntelComparison,
  type IntelFeedbackSummary,
  type IntelGateVerdict,
  type IntelPrototypeCheckpoint,
  type IntelPrototypeCheckpointRegisterRequest,
  type IntelPrototypeRun,
  type IntelPrototypeStatus,
  type IntelUseCaseThresholds,
  type IntelProvider,
  type IntelStatus,
  type CreateIntegrationInstanceRequest,
  type UpdateIntegrationInstanceRequest,
  type SecretRef,
  type ServerGroup,
  type SessionInfo,
  type SetRadiusConfigRequest,
  type SetTacacsConfigRequest,
  type TacacsConfig,
  type TransitionChangeRequest,
  type TransitionIncidentRequest,
  type UpdateAaaPolicyRequest,
  type UpdateChangeRequest,
  type UpdateCheckResult,
  type UpdateClientRequest,
  type UpdateCustomFieldRequest,
  type UpdateGroupRequest,
  type UpdateHealthResult,
  type UpdateIncidentRequest,
  type UpdateOperation,
  type UpdatePrepareResult,
  type UpdateRoleRequest,
  type UpdateRunResult,
  type UpdateUserRequest,
  type UserSummary,
  type VerifyChangeRequest,
  type VerifyMfaSetupResponse,
  type WorkflowCatalog,
  type InventoryItem,
  type QappDefinition,
  type QappDefinitionDetail,
  type QappRun,
  type QappVersionInput,
  type WorkflowDefinition,
  type WorkflowInstance,
  type WorkflowInstanceDetail,
  type WorkflowProcessTimersResult,
  type RelayBaselineComparison,
  type RelayCredentialRef,
  type RelayEndpoint,
  type RelayEvidence,
  type RelayEvidenceChunk,
  type RelayEvidenceListResponse,
  type RelayGroup,
  type RelayHealth,
  type RelayHostKey,
  type RelayJob,
  type RelayJobDetail,
  type RelayJobListResponse,
  type RelayNode,
  type RelayPlatformCapability,
  type RelayPlatformFacts,
  type CheckPack,
  type CheckPackTestResult,
  type CheckRollbackResult,
  type CheckRun,
  type TextFsmCoverage,
  type TextFsmParseResult,
  type TextFsmTemplate,
  type TextFsmValidateResult,
} from "../../shared/ipc";
import {
  normalizeDlqList,
  normalizeEcaRule,
  normalizeEcaRuleList,
  normalizeEcaTestResult,
  normalizeEventList,
  normalizeEventSchema,
  normalizeEventSchemaList,
  normalizeKafkaStatus,
  normalizeOutboxActionResult,
  normalizeReplayResult,
  normalizeSingleEvent,
  type DlqListResult,
  type EcaRule,
  type EcaTestResult,
  type EventListFilters,
  type EventListResult,
  type EventSchemaEntry,
  type KafkaStatus,
  type OutboxActionResult,
  type ReplayResult,
  type Step5Event,
} from "./step5";
import {
  normalizeEsConfig,
  normalizeEsRebuild,
  normalizeEsReconcile,
  normalizeSearchElasticsearch,
  normalizeSearchMapping,
  normalizeSearchReconcile,
  normalizeSearchReindex,
  normalizeSearchResponse,
  normalizeSearchStatus,
} from "./search";
import {
  createWebBridge,
  invokeUpdaterStatus,
  invokeOperatorRecover,
  type DockerUpdateRunResult,
  type OperatorRecoverResult,
  type UpdaterStatus,
} from "./webBridge";

export type { DockerUpdateRunResult, OperatorRecoverResult, UpdaterApproval, UpdaterStatus } from "./webBridge";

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
let passwordChangeRequiredHandler: (() => void) | null = null;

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

/**
 * Step 13: fired when any engine call fails with
 * PASSWORD_CHANGE_REQUIRED — the user's account was flagged (admin
 * password reset or temporary password) after the session was
 * created. The handler routes to the change-password page; the
 * session itself stays valid for exactly that call.
 */
export function setPasswordChangeRequiredHandler(handler: (() => void) | null): void {
  passwordChangeRequiredHandler = handler;
}

function noteSessionExpired<T>(res: ApiResult<T>): ApiResult<T> {
  if (!res.ok && res.error.code === "SESSION_EXPIRED") {
    sessionExpiredHandler?.();
  }
  if (!res.ok && res.error.code === "PASSWORD_CHANGE_REQUIRED") {
    passwordChangeRequiredHandler?.();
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
  // Self-update #35 (Admin-only; the engine enforces `update:admin`).
  updateCheck(): Promise<ApiResult<UpdateCheckResult>>;
  updatePrepare(req?: { tag?: string }): Promise<ApiResult<UpdatePrepareResult>>;
  updateStatus(req?: { operationId?: string }): Promise<ApiResult<{ operation: UpdateOperation | null }>>;
  updateHealth(req?: { operationId?: string }): Promise<ApiResult<UpdateHealthResult>>;
  /** The supervisor run. Electron: long-running, returns only at the
   *  terminal outcome. Docker/web (adapter #35): returns immediately
   *  with acceptance (witnessed approval + run request forwarded to
   *  the updater sidecar) or a structured unavailable/refused
   *  result; the UI polls `updateStatus`. Pass `operationId` +
   *  `candidateCommit` from the prepared operation so approval binds
   *  to exactly the candidate the Admin confirmed. */
  updateRun(req?: {
    tag?: string;
    operationId?: string;
    candidateCommit?: string;
  }): Promise<ApiResult<UpdateRunResult | DockerUpdateRunResult>>;
  /** Docker adapter #35 availability probe (`app.updaterStatus`,
   *  web-server intercepted). On Electron returns a structured
   *  NOT_WEB_MODE unavailable — the desktop supervisor needs no
   *  sidecar and must not be disabled by this probe. */
  updaterStatus(): Promise<ApiResult<UpdaterStatus>>;
  /** Evidence-bound operator recovery for a gated/needsOperator
   *  deployment (Docker/web only; update:admin verified server-side). */
  operatorRecover(operationId?: string): Promise<ApiResult<OperatorRecoverResult>>;
  login(req: { username: string; password: string }): Promise<ApiResult<LoginResponse>>;
  mfaChallenge(req: Omit<MfaChallengeRequest, "sessionId"> & { sessionId?: string }): Promise<ApiResult<LoginResponse>>;
  setupFirstAdmin(req: FirstAdminRequest): Promise<ApiResult<FirstAdminResponse>>;
  logout(): Promise<ApiResult<null>>;
  /** Step 13: `{"changed": true}` is normalised to `null` by the
   *  bridge on the full-session path; a LoginResponse is impossible
   *  here because the caller already holds a full session. */
  changePassword(req: { currentPassword: string; newPassword: string }): Promise<ApiResult<ChangePasswordResponse | null>>;
  /**
   * Step 13: the pending password-change path (login returned
   * `passwordChangeRequired`). The pending session id comes from the
   * login response (memory only); no current password is needed —
   * the pending token proves the password was verified at login.
   * Returns a LoginResponse (new session, or a fresh MFA pending
   * session) or `{"changed": true}`.
   */
  changePasswordWithPending(req: { sessionId: string; newPassword: string }): Promise<ApiResult<ChangePasswordResponse>>;
  setupMfa(): Promise<ApiResult<MfaSetupResponse>>;
  verifyMfaSetup(req: { code: string }): Promise<ApiResult<VerifyMfaSetupResponse>>;
  regenerateRecoveryCodes(password: string): Promise<ApiResult<RegenerateRecoveryCodesResponse>>;
  /** Re-fetch of the session's roles/permissions from the engine (Step 13: implemented as `auth.me`, no longer best-effort). */
  refreshSession(): Promise<boolean>;
  listUsers(): Promise<ApiResult<UserSummary[]>>;
  createUser(req: Omit<CreateUserRequest, "sessionId">): Promise<ApiResult<UserSummary>>;
  updateUser(req: Omit<UpdateUserRequest, "sessionId">): Promise<ApiResult<UserSummary>>;
  /** Step 13: hard delete (another admin must do it; self-delete and last-admin delete are refused by the engine). */
  deleteUser(username: string): Promise<ApiResult<null>>;
  /** Step 13: admin password reset (temporary password + forced change) and admin MFA reset (clears enrolment). Both are for OTHER users. */
  adminResetPassword(req: { username: string; newPassword: string; mustChangePassword?: boolean }): Promise<ApiResult<null>>;
  adminResetMfa(username: string): Promise<ApiResult<null>>;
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
  rotateTacacsClientSecret(id: string, sharedSecret: string): Promise<ApiResult<RotateClientSecretResponse>>;
  listTacacsAccounting(): Promise<ApiResult<AccountingRecord[]>>;
  getRadiusConfig(): Promise<ApiResult<RadiusConfig>>;
  setRadiusConfig(req: Omit<SetRadiusConfigRequest, "sessionId">): Promise<ApiResult<RadiusConfig>>;
  listRadiusClients(): Promise<ApiResult<AaaClient[]>>;
  addRadiusClient(req: Omit<CreateClientRequest, "sessionId">): Promise<ApiResult<AddClientResponse>>;
  updateRadiusClient(req: Omit<UpdateClientRequest, "sessionId">): Promise<ApiResult<AaaClient>>;
  disableRadiusClient(id: string): Promise<ApiResult<null>>;
  rotateRadiusClientSecret(id: string, sharedSecret: string): Promise<ApiResult<RotateClientSecretResponse>>;
  listRadiusAccounting(): Promise<ApiResult<AccountingRecord[]>>;
  listGroups(): Promise<ApiResult<ServerGroup[]>>;
  createGroup(req: Omit<CreateGroupRequest, "sessionId">): Promise<ApiResult<ServerGroup>>;
  updateGroup(req: Omit<UpdateGroupRequest, "sessionId">): Promise<ApiResult<ServerGroup>>;
  deleteGroup(id: string): Promise<ApiResult<null>>;
  listAccounting(): Promise<ApiResult<AccountingRecord[]>>;
  listAccessDecisions(): Promise<ApiResult<AccessDecision[]>>;
  listSecurityEvents(): Promise<ApiResult<import("../../shared/ipc").SecurityEvent[]>>;
  /** Step 13: acknowledge one security event (triage marker). */
  acknowledgeSecurityEvent(id: string): Promise<ApiResult<import("../../shared/ipc").SecurityEvent>>;
  listSecrets(): Promise<ApiResult<SecretRef[]>>;
  createSecret(req: Omit<CreateSecretRequest, "sessionId">): Promise<ApiResult<SecretRef>>;
  rotateSecret(req: { id: string; value: string }): Promise<ApiResult<null>>;
  deleteSecret(id: string): Promise<ApiResult<null>>;
  vaultStatus(req?: Record<string, unknown>): Promise<ApiResult<any>>;
  vaultListSecrets(req?: Record<string, unknown>): Promise<ApiResult<any>>;
  vaultCreateSecret(req?: Record<string, unknown>): Promise<ApiResult<any>>;
  vaultRotateSecret(req?: Record<string, unknown>): Promise<ApiResult<any>>;
  vaultRevokeSecret(req?: Record<string, unknown>): Promise<ApiResult<any>>;
  vaultDeleteSecret(req?: Record<string, unknown>): Promise<ApiResult<any>>;
  vaultListBindings(req?: Record<string, unknown>): Promise<ApiResult<any>>;
  vaultBind(req?: Record<string, unknown>): Promise<ApiResult<any>>;
  vaultUnbind(req?: Record<string, unknown>): Promise<ApiResult<any>>;
  vaultTestSecret(req?: Record<string, unknown>): Promise<ApiResult<any>>;
  vaultKekRotate(req?: Record<string, unknown>): Promise<ApiResult<any>>;
  vaultDegradedAcknowledge(req?: Record<string, unknown>): Promise<ApiResult<any>>;
  vaultAuditList(req?: Record<string, unknown>): Promise<ApiResult<any>>;
  getSettings(): Promise<ApiResult<AppSettings>>;
  setSettings(settings: AppSettings): Promise<ApiResult<AppSettings>>;
  // ----- ITSM Step 2: native incident management -----
  listIncidents(filters?: Omit<ListIncidentsRequest, "sessionId">): Promise<ApiResult<ListIncidentsResponse>>;
  getIncident(number: string): Promise<ApiResult<Incident>>;
  createIncident(req: Omit<CreateIncidentRequest, "sessionId">): Promise<ApiResult<Incident>>;
  updateIncident(req: Omit<UpdateIncidentRequest, "sessionId">): Promise<ApiResult<Incident>>;
  transitionIncident(req: Omit<TransitionIncidentRequest, "sessionId">): Promise<ApiResult<Incident>>;
  assignIncident(req: Omit<Parameters<MoleculeApi["assignIncident"]>[0], "sessionId">): Promise<ApiResult<Incident>>;
  escalateIncident(req: Omit<Parameters<MoleculeApi["escalateIncident"]>[0], "sessionId">): Promise<ApiResult<Incident>>;
  resolveIncident(req: Omit<Parameters<MoleculeApi["resolveIncident"]>[0], "sessionId">): Promise<ApiResult<Incident>>;
  closeIncident(req: Omit<Parameters<MoleculeApi["closeIncident"]>[0], "sessionId">): Promise<ApiResult<Incident>>;
  reopenIncident(req: Omit<Parameters<MoleculeApi["reopenIncident"]>[0], "sessionId">): Promise<ApiResult<Incident>>;
  cancelIncident(req: Omit<Parameters<MoleculeApi["cancelIncident"]>[0], "sessionId">): Promise<ApiResult<Incident>>;
  declareMajorIncident(req: Omit<Parameters<MoleculeApi["declareMajorIncident"]>[0], "sessionId">): Promise<ApiResult<Incident>>;
  clearMajorIncident(req: Omit<Parameters<MoleculeApi["clearMajorIncident"]>[0], "sessionId">): Promise<ApiResult<Incident>>;
  addIncidentComment(req: Omit<Parameters<MoleculeApi["addIncidentComment"]>[0], "sessionId">): Promise<ApiResult<IncidentActivity>>;
  addIncidentWorkNote(req: Omit<Parameters<MoleculeApi["addIncidentWorkNote"]>[0], "sessionId">): Promise<ApiResult<IncidentActivity>>;
  addIncidentWatcher(req: Omit<Parameters<MoleculeApi["addIncidentWatcher"]>[0], "sessionId">): Promise<ApiResult<Incident>>;
  removeIncidentWatcher(req: Omit<Parameters<MoleculeApi["removeIncidentWatcher"]>[0], "sessionId">): Promise<ApiResult<Incident>>;
  addIncidentAttachment(req: Omit<Parameters<MoleculeApi["addIncidentAttachment"]>[0], "sessionId">): Promise<ApiResult<IncidentAttachment>>;
  listIncidentActivities(number: string): Promise<ApiResult<IncidentActivity[]>>;
  listIncidentAttachments(number: string): Promise<ApiResult<IncidentAttachment[]>>;
  addIncidentLink(req: Omit<Parameters<MoleculeApi["addIncidentLink"]>[0], "sessionId">): Promise<ApiResult<IncidentLink>>;
  removeIncidentLink(req: Omit<Parameters<MoleculeApi["removeIncidentLink"]>[0], "sessionId">): Promise<ApiResult<Incident>>;
  setIncidentCustomFieldValue(req: Omit<Parameters<MoleculeApi["setIncidentCustomFieldValue"]>[0], "sessionId">): Promise<ApiResult<Incident>>;
  deleteIncident(req: Omit<Parameters<MoleculeApi["deleteIncident"]>[0], "sessionId">): Promise<ApiResult<{ id: string; number: string; deleted: boolean }>>;
  listCustomFieldDefinitions(includeDeprecated?: boolean, recordType?: CustomFieldRecordType): Promise<ApiResult<CustomFieldDefinition[]>>;
  createCustomFieldDefinition(req: Omit<CreateCustomFieldRequest, "sessionId">): Promise<ApiResult<CustomFieldDefinition>>;
  updateCustomFieldDefinition(req: Omit<UpdateCustomFieldRequest, "sessionId">): Promise<ApiResult<CustomFieldDefinition>>;
  deprecateCustomFieldDefinition(id: string): Promise<ApiResult<CustomFieldDefinition>>;
  migrateCustomFieldValues(id: string): Promise<ApiResult<CustomFieldMigrationReport>>;
  getOutboxStatus(): Promise<ApiResult<OutboxStatus>>;
  listOutboxEvents(status?: "pending" | "dispatched" | "failed" | "dead_letter"): Promise<ApiResult<OutboxEvent[]>>;
  dispatchOutbox(limit?: number): Promise<ApiResult<OutboxDispatchResult>>;
  // ----- ITSM Step 5: shared events, outbox/DLQ/replay, ECA rules,
  // Kafka status. The bridge methods are Track A's to add to
  // `MoleculeApi`/preload; until they land, `buildApi` reports an
  // honest "not exposed yet" failure instead of faking data (see
  // `Step5Bridge` below and `lib/step5.ts`). -----
  listEvents(filters?: EventListFilters): Promise<ApiResult<EventListResult>>;
  getEvent(eventId: string): Promise<ApiResult<Step5Event>>;
  listEventSchemas(): Promise<ApiResult<EventSchemaEntry[]>>;
  getEventSchema(eventType: string, version?: number): Promise<ApiResult<EventSchemaEntry>>;
  listOutboxEventsExtended(filters?: {
    status?: "pending" | "dispatched" | "failed" | "dead_letter";
    eventType?: string;
    limit?: number;
    offset?: number;
  }): Promise<ApiResult<OutboxEvent[]>>;
  retryOutboxEvent(eventId: string, reason: string): Promise<ApiResult<OutboxActionResult>>;
  discardOutboxEvent(eventId: string, reason: string): Promise<ApiResult<OutboxActionResult>>;
  replayOutbox(req: {
    aggregateId?: string;
    eventType?: string;
    from?: string;
    to?: string;
    reason: string;
    limit?: number;
  }): Promise<ApiResult<ReplayResult>>;
  listDlqEntries(filters?: {
    consumer?: string;
    eventType?: string;
    limit?: number;
    offset?: number;
  }): Promise<ApiResult<DlqListResult>>;
  listEcaRules(): Promise<ApiResult<EcaRule[]>>;
  getEcaRule(id: string): Promise<ApiResult<EcaRule>>;
  createEcaRule(req: {
    id?: string;
    name: string;
    triggerEventType: string;
    condition: unknown;
    actions: unknown[];
  }): Promise<ApiResult<EcaRule>>;
  updateEcaRule(req: {
    id: string;
    triggerEventType?: string;
    condition?: unknown;
    actions?: unknown[];
  }): Promise<ApiResult<EcaRule>>;
  enableEcaRule(id: string): Promise<ApiResult<EcaRule>>;
  disableEcaRule(id: string): Promise<ApiResult<EcaRule>>;
  testEcaRule(req: {
    ruleId?: string;
    rule?: unknown;
    eventId: string;
  }): Promise<ApiResult<EcaTestResult>>;
  getKafkaStatus(): Promise<ApiResult<KafkaStatus>>;
  // ----- ITSM Step 6: global search (SQLite FTS5). Bridge methods
  // are typed on `MoleculeApi` (ipc.ts) and the preload pass-throughs
  // exist; the engine methods are Track A's to land. `searchQuery`
  // is permission-aware per record class (no `search:read` gate);
  // reindex/reconcile require `search:admin`. -----
  searchQuery(req: Omit<SearchQueryRequest, "sessionId">): Promise<ApiResult<SearchQueryResponse>>;
  getSearchStatus(): Promise<ApiResult<SearchStatus>>;
  reindexSearch(recordType?: SearchRecordType): Promise<ApiResult<SearchReindexResult>>;
  reconcileSearch(): Promise<ApiResult<SearchReconcileResult>>;
  listSearchMappings(): Promise<ApiResult<SearchMapping[]>>;
  // ----- ITSM Step 11: Elasticsearch provider (Model B first).
  // All six require `search:admin`. The API key is a secret
  // reference only — its value is never returned. -----
  configureElasticsearch(req: Omit<EsConfigureRequest, "sessionId">): Promise<ApiResult<EsConfig>>;
  getElasticsearchConfig(): Promise<ApiResult<EsConfig>>;
  disableElasticsearch(): Promise<ApiResult<EsConfig>>;
  probeElasticsearch(): Promise<ApiResult<SearchElasticsearchState>>;
  rebuildElasticsearch(recordType?: SearchRecordType): Promise<ApiResult<EsRebuildResult>>;
  reconcileElasticsearch(): Promise<ApiResult<EsReconcileResult>>;
  // ----- ITSM Step 7: adapter framework. Engine is the authority
  // (rust/src/itsm_step7.rs); `integration:admin` administers
  // instances/credentials/trusted auto-import and reads snapshots;
  // `itsm.sync:manage` configures mappings, runs sync, and resolves
  // review items. The poller is inbound-only; no outbound send path
  // and no webhook listener ship in Step 7. -----
  listAdapters(): Promise<ApiResult<IntegrationAdapter[]>>;
  // ----- ITSM Step 8: platform adapters (pass-throughs; the engine
  // is the authority, rust/src/itsm_step8.rs). Profiles and default
  // mappings are read-only; the poller stays inbound-only and no
  // webhook listener ships. -----
  getAdapterProfile(adapterKey: string): Promise<ApiResult<IntegrationAdapterProfile>>;
  getAdapterDefaultMapping(adapterKey: string, aggregate?: string): Promise<ApiResult<IntegrationDefaultMapping>>;
  createIntegrationInstance(req: Omit<CreateIntegrationInstanceRequest, "sessionId">): Promise<ApiResult<IntegrationInstance>>;
  listIntegrationInstances(includeDeleted?: boolean): Promise<ApiResult<IntegrationInstance[]>>;
  getIntegrationInstance(instanceId: string): Promise<ApiResult<IntegrationInstance>>;
  updateIntegrationInstance(req: Omit<UpdateIntegrationInstanceRequest, "sessionId">): Promise<ApiResult<IntegrationInstance>>;
  deleteIntegrationInstance(instanceId: string): Promise<ApiResult<{ deleted: boolean; instanceId: string }>>;
  testIntegrationConnection(instanceId: string, testPath?: string): Promise<ApiResult<IntegrationConnectionTest>>;
  listCapabilities(instanceId: string): Promise<ApiResult<IntegrationCapability[]>>;
  discoverCapabilities(instanceId: string): Promise<ApiResult<IntegrationCapability[]>>;
  createMapping(instanceId: string, definition: IntegrationMappingDefinition): Promise<ApiResult<IntegrationMapping>>;
  listMappings(instanceId: string, aggregate?: string): Promise<ApiResult<IntegrationMapping[]>>;
  getMapping(mappingId: string): Promise<ApiResult<IntegrationMapping>>;
  activateMapping(mappingId: string, reason: string): Promise<ApiResult<IntegrationMapping>>;
  validateMapping(instanceId: string, definition: IntegrationMappingDefinition): Promise<ApiResult<{ valid: boolean; errors: string[] }>>;
  runSync(instanceId: string, aggregate?: string): Promise<ApiResult<IntegrationSyncRunResult>>;
  listSyncRuns(instanceId: string, limit?: number, offset?: number): Promise<ApiResult<IntegrationSyncRun[]>>;
  getSyncRun(runId: string): Promise<ApiResult<IntegrationSyncRun>>;
  listReviews(instanceId?: string, status?: string, limit?: number, offset?: number): Promise<ApiResult<IntegrationReviewItem[]>>;
  resolveReview(reviewId: string, resolution: string, reason: string, value?: unknown): Promise<ApiResult<IntegrationReviewItem>>;
  listCorrelations(instanceId?: string, recordType?: string, limit?: number, offset?: number): Promise<ApiResult<IntegrationCorrelation[]>>;
  linkCorrelation(instanceId: string, recordType: string, moleculeId: string, externalId: string, externalUrl?: string): Promise<ApiResult<IntegrationCorrelation>>;
  getSnapshot(snapshotId: string): Promise<ApiResult<IntegrationSnapshot>>;
  importOpenApi(instanceId: string, document: string, selectedEndpoints?: IntegrationSelectedEndpoint[], allowWrite?: boolean, allowDelete?: boolean, pagination?: Record<string, unknown>, rateLimit?: Record<string, unknown>): Promise<ApiResult<IntegrationGenericDefinition>>;
  listGenericDefinitions(instanceId: string): Promise<ApiResult<IntegrationGenericDefinition[]>>;
  getGenericDefinition(definitionId: string): Promise<ApiResult<IntegrationGenericDefinition>>;
  testGenericConnection(definitionId: string, operationId: string, activate?: boolean): Promise<ApiResult<IntegrationConnectionTest>>;
  dryRunGeneric(definitionId: string, operationId: string, sampleResponse?: Record<string, unknown>): Promise<ApiResult<IntegrationDryRun>>;
  listIntegrationHealth(): Promise<ApiResult<IntegrationHealth[]>>;
  // ----- ITSM Step 9: decision-intelligence foundation. The engine
  // is the authority (rust/src/itsm_step9.rs); `rules` is the only
  // implemented provider in Step 9 — `laya-onnx` / `onnx-local` are
  // honest not-configured stubs. `intel:admin` (Admin only)
  // administers models, datasets and evaluations; decision reads and
  // feedback reuse the source record's own permission. Feedback never
  // auto-applies. D-08: no cloud inference path exists. -----
  getIntelStatus(): Promise<ApiResult<IntelStatus>>;
  listIntelProviders(): Promise<ApiResult<IntelProvider[]>>;
  getIntelProviderHealth(providerId: string): Promise<ApiResult<{ providerId: string; health: string; reason: string; status: string; version: string }>>;
  extractIntelFeatures(recordType: string, recordId: string): Promise<ApiResult<IntelFeatures>>;
  requestIntelDecision(req: Omit<IntelDecisionRequest, "sessionId">): Promise<ApiResult<IntelDecision>>;
  listIntelDecisions(filters?: { useCase?: string; state?: string; sourceRecordId?: string; limit?: number; offset?: number }): Promise<ApiResult<IntelDecision[]>>;
  getIntelDecision(decisionId: string): Promise<ApiResult<IntelDecision>>;
  recordIntelFeedback(req: Omit<IntelFeedbackRequest, "sessionId">): Promise<ApiResult<IntelDecision>>;
  listIntelFeedback(filters?: { decisionId?: string; reviewer?: string; limit?: number }): Promise<ApiResult<IntelFeedback[]>>;
  listIntelModels(filters?: { useCase?: string; status?: string }): Promise<ApiResult<IntelModel[]>>;
  getIntelModel(modelId: string, version: string): Promise<ApiResult<IntelModel>>;
  registerIntelModel(req: Omit<IntelModelRegisterRequest, "sessionId">): Promise<ApiResult<IntelModel>>;
  approveIntelModel(modelId: string, version: string, evaluationId: string, conditions?: string): Promise<ApiResult<IntelModel>>;
  activateIntelModel(modelId: string, version: string): Promise<ApiResult<IntelModel>>;
  deprecateIntelModel(modelId: string, version: string, reason: string): Promise<ApiResult<IntelModel>>;
  quarantineIntelModel(modelId: string, version: string, reason: string): Promise<ApiResult<IntelModel>>;
  rollbackIntelModel(modelId: string, version: string, reason: string): Promise<ApiResult<IntelModel>>;
  createIntelDataset(req: Omit<IntelDatasetCreateRequest, "sessionId">): Promise<ApiResult<IntelDataset>>;
  listIntelDatasets(filters?: { useCase?: string; split?: string }): Promise<ApiResult<IntelDataset[]>>;
  getIntelDataset(datasetId: string): Promise<ApiResult<IntelDataset>>;
  addIntelDatasetRow(datasetId: string, recordType: string, recordId: string, label: Record<string, unknown>, source?: string): Promise<ApiResult<{ datasetId: string; rowCount: number; rowId: string }>>;
  quarantineIntelDataset(datasetId: string, reason: string): Promise<ApiResult<IntelDataset>>;
  unquarantineIntelDataset(datasetId: string, reason: string): Promise<ApiResult<IntelDataset>>;
  runIntelEvaluation(req: Omit<Parameters<MoleculeApi["runIntelEvaluation"]>[0], "sessionId">): Promise<ApiResult<IntelEvaluation>>;
  // ----- ITSM Step 10: Laya prototype (evaluation-only)
  getIntelPrototypeStatus(): Promise<ApiResult<IntelPrototypeStatus>>;
  listIntelPrototypeCheckpoints(): Promise<ApiResult<IntelPrototypeCheckpoint[]>>;
  getIntelPrototypeCheckpoint(checkpointId: string): Promise<ApiResult<IntelPrototypeCheckpoint>>;
  registerIntelPrototypeCheckpoint(req: Omit<IntelPrototypeCheckpointRegisterRequest, "sessionId">): Promise<ApiResult<IntelPrototypeCheckpoint>>;
  runIntelPrototype(req: Omit<Parameters<MoleculeApi["runIntelPrototype"]>[0], "sessionId">): Promise<ApiResult<IntelPrototypeRun>>;
  listIntelPrototypeRuns(filters?: { useCase?: string; providerId?: string; status?: string }): Promise<ApiResult<IntelPrototypeRun[]>>;
  getIntelPrototypeRun(runId: string): Promise<ApiResult<IntelPrototypeRun>>;
  getIntelUseCaseThresholds(useCase: string): Promise<ApiResult<IntelUseCaseThresholds>>;
  setIntelUseCaseThresholds(req: { useCase: string; thresholds: Record<string, number> }): Promise<ApiResult<IntelUseCaseThresholds>>;
  getIntelFeedbackSummary(): Promise<ApiResult<IntelFeedbackSummary>>;
  runIntelComparison(req: { useCase: string; datasetId: string; providers?: string[]; thresholds?: Record<string, number>; notes?: string }): Promise<ApiResult<IntelComparison>>;
  listIntelComparisons(filters?: { useCase?: string }): Promise<ApiResult<IntelComparison[]>>;
  getIntelComparison(comparisonId: string): Promise<ApiResult<IntelComparison>>;
  fitIntelCalibration(req: { useCase: string; datasetId: string; providerId?: string; notes?: string }): Promise<ApiResult<IntelCalibration>>;
  listIntelCalibrations(filters?: { useCase?: string; providerId?: string }): Promise<ApiResult<IntelCalibration[]>>;
  getIntelCalibration(calibrationId: string): Promise<ApiResult<IntelCalibration>>;
  runIntelChangeRiskGate(): Promise<ApiResult<IntelGateVerdict>>;
  listIntelChangeRiskGateVerdicts(): Promise<ApiResult<IntelGateVerdict[]>>;
  getIntelChangeRiskGateVerdict(verdictId: string): Promise<ApiResult<IntelGateVerdict>>;
  listIntelEvaluations(filters?: { useCase?: string; modelId?: string; limit?: number; offset?: number }): Promise<ApiResult<IntelEvaluation[]>>;
  getIntelEvaluation(evaluationId: string): Promise<ApiResult<IntelEvaluation>>;
  // ----- ITSM Step 14: workflow engine foundation. The engine is
  // the authority (rust/src/workflow.rs); `workflow:read`
  // (Admin/Operator/Read-Only) reads definitions and instances,
  // `workflow:manage` (Admin only) administers them and starts /
  // cancels / advances / checks steps, `workflow:signal`
  // (Admin/Operator) delivers signals. Approver holds none of the
  // three. `startWorkflow` is idempotent by (definitionId,
  // triggerEventId); a re-start returns the existing instance with
  // `duplicate: true`. -----
  listInventory(limit?: number, cursor?: string): Promise<ApiResult<{ items: InventoryItem[]; nextCursor: string | null }>>;
  createInventory(req: { kind: string; name: string; site?: string; declared?: Record<string, unknown> }): Promise<ApiResult<InventoryItem>>;
  updateInventory(req: { id: string; kind?: string; name?: string; site?: string; declared?: Record<string, unknown> }): Promise<ApiResult<InventoryItem>>;
  observeInventory(req: { id: string; observed: Record<string, unknown> }): Promise<ApiResult<InventoryItem>>;
  deleteInventory(id: string): Promise<ApiResult<{ deleted: boolean }>>;
  listQapps(): Promise<ApiResult<{ items: QappDefinition[]; total: number }>>;
  listAssurance(req?: any): Promise<ApiResult<any>>;
  getAssurance(req?: any): Promise<ApiResult<any>>;
  createAssurance(req?: any): Promise<ApiResult<any>>;
  updateAssurance(req?: any): Promise<ApiResult<any>>;
  publishAssurance(req?: any): Promise<ApiResult<any>>;
  runAssurance(req?: any): Promise<ApiResult<any>>;
  listAssuranceRuns(req?: any): Promise<ApiResult<any>>;
  createAssuranceSchedule(req?: any): Promise<ApiResult<any>>;
  listAssuranceSchedules(req?: any): Promise<ApiResult<any>>;
  sweepAssuranceSchedules(req?: any): Promise<ApiResult<any>>;
  exportAssurance(req?: any): Promise<ApiResult<any>>;
  importAssurance(req?: any): Promise<ApiResult<any>>;
  // #78 Git module (S1): see docs/schema/09-git.md for contracts
  listGitRepos(req?: any): Promise<ApiResult<any>>;
  getGitRepo(req?: any): Promise<ApiResult<any>>;
  createGitRepo(req?: any): Promise<ApiResult<any>>;
  updateGitRepo(req?: any): Promise<ApiResult<any>>;
  archiveGitRepo(req?: any): Promise<ApiResult<any>>;
  unarchiveGitRepo(req?: any): Promise<ApiResult<any>>;
  deleteGitRepo(req?: any): Promise<ApiResult<any>>;
  listGitTree(req?: any): Promise<ApiResult<any>>;
  getGitFile(req?: any): Promise<ApiResult<any>>;
  listGitCommits(req?: any): Promise<ApiResult<any>>;
  getGitCommit(req?: any): Promise<ApiResult<any>>;
  getGitDiff(req?: any): Promise<ApiResult<any>>;
  listGitRefs(req?: any): Promise<ApiResult<any>>;
  listGitProtection(req?: any): Promise<ApiResult<any>>;
  setGitProtection(req?: any): Promise<ApiResult<any>>;
  listGitPushOperations(req?: any): Promise<ApiResult<any>>;
  getGitCloneInfo(req?: any): Promise<ApiResult<any>>;
  exportGitConsumer(req?: any): Promise<ApiResult<any>>;
  importGitConsumerDraft(req?: any): Promise<ApiResult<any>>;
  listGitConsumerPins(req?: any): Promise<ApiResult<any>>;
  createGitBackup(req?: any): Promise<ApiResult<any>>;
  listGitBackups(req?: any): Promise<ApiResult<any>>;
  restoreGitBackup(req?: any): Promise<ApiResult<any>>;
  runGitGc(req?: any): Promise<ApiResult<any>>;
  listGitQuarantine(req?: any): Promise<ApiResult<any>>;
  purgeGitQuarantine(req?: any): Promise<ApiResult<any>>;
  // #34 API tokens T1
  // #83 T1 SoT core (docs/schema/11-sot.md)
  sotSiteList(req?: any): Promise<ApiResult<any>>;
  sotSiteGet(req?: any): Promise<ApiResult<any>>;
  sotSiteCreate(req?: any): Promise<ApiResult<any>>;
  sotSiteUpdate(req?: any): Promise<ApiResult<any>>;
  sotSiteDelete(req?: any): Promise<ApiResult<any>>;
  sotDeviceList(req?: any): Promise<ApiResult<any>>;
  sotDeviceGet(req?: any): Promise<ApiResult<any>>;
  sotDeviceCreate(req?: any): Promise<ApiResult<any>>;
  sotDeviceUpdate(req?: any): Promise<ApiResult<any>>;
  sotDeviceDelete(req?: any): Promise<ApiResult<any>>;
  sotInterfaceList(req?: any): Promise<ApiResult<any>>;
  sotInterfaceGet(req?: any): Promise<ApiResult<any>>;
  sotInterfaceCreate(req?: any): Promise<ApiResult<any>>;
  sotInterfaceUpdate(req?: any): Promise<ApiResult<any>>;
  sotInterfaceDelete(req?: any): Promise<ApiResult<any>>;
  sotPrefixList(req?: any): Promise<ApiResult<any>>;
  sotPrefixGet(req?: any): Promise<ApiResult<any>>;
  sotPrefixCreate(req?: any): Promise<ApiResult<any>>;
  sotPrefixUpdate(req?: any): Promise<ApiResult<any>>;
  sotPrefixDelete(req?: any): Promise<ApiResult<any>>;
  sotIpList(req?: any): Promise<ApiResult<any>>;
  sotIpGet(req?: any): Promise<ApiResult<any>>;
  sotIpCreate(req?: any): Promise<ApiResult<any>>;
  sotIpUpdate(req?: any): Promise<ApiResult<any>>;
  sotIpDelete(req?: any): Promise<ApiResult<any>>;
  sotVlanList(req?: any): Promise<ApiResult<any>>;
  sotVlanGet(req?: any): Promise<ApiResult<any>>;
  sotVlanCreate(req?: any): Promise<ApiResult<any>>;
  sotVlanUpdate(req?: any): Promise<ApiResult<any>>;
  sotVlanDelete(req?: any): Promise<ApiResult<any>>;
  sotVrfList(req?: any): Promise<ApiResult<any>>;
  sotVrfGet(req?: any): Promise<ApiResult<any>>;
  sotVrfCreate(req?: any): Promise<ApiResult<any>>;
  sotVrfUpdate(req?: any): Promise<ApiResult<any>>;
  sotVrfDelete(req?: any): Promise<ApiResult<any>>;
  sotCustomFieldList(req?: any): Promise<ApiResult<any>>;
  sotCustomFieldCreate(req?: any): Promise<ApiResult<any>>;
  sotCustomFieldDelete(req?: any): Promise<ApiResult<any>>;
  sotCustomFieldSetValue(req?: any): Promise<ApiResult<any>>;
  sotTagList(req?: any): Promise<ApiResult<any>>;
  sotTagCreate(req?: any): Promise<ApiResult<any>>;
  sotTagAssign(req?: any): Promise<ApiResult<any>>;
  sotTagUnassign(req?: any): Promise<ApiResult<any>>;
  sotProvenanceList(req?: any): Promise<ApiResult<any>>;
  sotObservedList(req?: any): Promise<ApiResult<any>>;
  sotSnapshotList(req?: any): Promise<ApiResult<any>>;
  sotSnapshotCreate(req?: any): Promise<ApiResult<any>>;
  sotExport(req?: any): Promise<ApiResult<any>>;
  spineChangesetCreate(req?: any): Promise<ApiResult<any>>;
  spineChangesetList(req?: any): Promise<ApiResult<any>>;
  spineChangesetGet(req?: any): Promise<ApiResult<any>>;
  spineChangesetPlan(req?: any): Promise<ApiResult<any>>;
  spineChangesetSubmit(req?: any): Promise<ApiResult<any>>;
  spineChangesetApprove(req?: any): Promise<ApiResult<any>>;
  spineChangesetReject(req?: any): Promise<ApiResult<any>>;
  spineChangesetCancel(req?: any): Promise<ApiResult<any>>;
  spineTargetList(req?: any): Promise<ApiResult<any>>;
  spineRunStart(req?: any): Promise<ApiResult<any>>;
  spineRunList(req?: any): Promise<ApiResult<any>>;
  spineRunGet(req?: any): Promise<ApiResult<any>>;
  spineRunReconcile(req?: any): Promise<ApiResult<any>>;
  spineLeaseList(req?: any): Promise<ApiResult<any>>;
  spineLeaseRelease(req?: any): Promise<ApiResult<any>>;
  spineJournalList(req?: any): Promise<ApiResult<any>>;
  spineReconcile(req?: any): Promise<ApiResult<any>>;
  spineDriverList(req?: any): Promise<ApiResult<any>>;
  gitopsPipelineCreate(req?: any): Promise<ApiResult<any>>;
  gitopsPipelineList(req?: any): Promise<ApiResult<any>>;
  gitopsPipelineGet(req?: any): Promise<ApiResult<any>>;
  gitopsReconcile(req?: any): Promise<ApiResult<any>>;
  gitopsExecute(req?: any): Promise<ApiResult<any>>;
  gitopsFinalize(req?: any): Promise<ApiResult<any>>;
  gitopsStatus(req?: any): Promise<ApiResult<any>>;
  gitopsPolicyGet(req?: any): Promise<ApiResult<any>>;
  gitopsPolicySet(req?: any): Promise<ApiResult<any>>;
  gitopsIntentValidate(req?: any): Promise<ApiResult<any>>;
  gitopsIntentCommit(req?: any): Promise<ApiResult<any>>;
  gitopsPrList(req?: any): Promise<ApiResult<any>>;
  gitopsPrGet(req?: any): Promise<ApiResult<any>>;
  gitopsPrComment(req?: any): Promise<ApiResult<any>>;
  gitopsPrClose(req?: any): Promise<ApiResult<any>>;
  adapterTypeList(req?: any): Promise<ApiResult<any>>;
  adapterList(req?: any): Promise<ApiResult<any>>;
  adapterGet(req?: any): Promise<ApiResult<any>>;
  adapterCreate(req?: any): Promise<ApiResult<any>>;
  adapterUpdate(req?: any): Promise<ApiResult<any>>;
  adapterDelete(req?: any): Promise<ApiResult<any>>;
  adapterHealthCheck(req?: any): Promise<ApiResult<any>>;
  adapterSync(req?: any): Promise<ApiResult<any>>;
  adapterBindingList(req?: any): Promise<ApiResult<any>>;
  adapterConflictList(req?: any): Promise<ApiResult<any>>;
  adapterCustomFieldRegistryList(req?: any): Promise<ApiResult<any>>;
  adapterConflictResolve(req?: any): Promise<ApiResult<any>>;
  adapterSyncRunList(req?: any): Promise<ApiResult<any>>;
  adapterItsmTicketList(req?: any): Promise<ApiResult<any>>;
  adapterItsmTicketGet(req?: any): Promise<ApiResult<any>>;
  adapterItsmApprovalList(req?: any): Promise<ApiResult<any>>;
  adapterItsmActivityList(req?: any): Promise<ApiResult<any>>;
  adapterItsmStageRequest(req?: any): Promise<ApiResult<any>>;
  adapterItsmStageDecide(req?: any): Promise<ApiResult<any>>;
  adapterItsmComment(req?: any): Promise<ApiResult<any>>;
  adapterItsmApprovalDecide(req?: any): Promise<ApiResult<any>>;
  adapterItsmWiringCreate(req?: any): Promise<ApiResult<any>>;
  adapterItsmWiringList(req?: any): Promise<ApiResult<any>>;
  adapterItsmWiringDelete(req?: any): Promise<ApiResult<any>>;
  adapterItsmTriggerList(req?: any): Promise<ApiResult<any>>;
  adapterItsmTriggerDecide(req?: any): Promise<ApiResult<any>>;
  adapterItsmTriggerTick(req?: any): Promise<ApiResult<any>>;
  adapterCronList(req?: any): Promise<ApiResult<any>>;
  adapterCronCreate(req?: any): Promise<ApiResult<any>>;
  adapterCronUpdate(req?: any): Promise<ApiResult<any>>;
  adapterCronDelete(req?: any): Promise<ApiResult<any>>;
  adapterCronRunNow(req?: any): Promise<ApiResult<any>>;
  adapterWebhookGet(req?: any): Promise<ApiResult<any>>;
  adapterWebhookCreateOrRotate(req?: any): Promise<ApiResult<any>>;
  adapterWebhookDisable(req?: any): Promise<ApiResult<any>>;
  adapterWebhookTest(req?: any): Promise<ApiResult<any>>;
  discoverySubnetScan(req?: any): Promise<ApiResult<any>>;
  discoverySubnetList(req?: any): Promise<ApiResult<any>>;
  discoverySubnetImport(req?: any): Promise<ApiResult<any>>;
  discoveryCsvImport(req?: any): Promise<ApiResult<any>>;
  vaultSecretsList(req?: any): Promise<ApiResult<any>>;
  configVarSetList(req?: any): Promise<ApiResult<any>>;
  configVarSetCreate(req?: any): Promise<ApiResult<any>>;
  configVarSetUpdate(req?: any): Promise<ApiResult<any>>;
  configVarSetDelete(req?: any): Promise<ApiResult<any>>;
  configRenderCreate(req?: any): Promise<ApiResult<any>>;
  configRenderList(req?: any): Promise<ApiResult<any>>;
  configRenderGet(req?: any): Promise<ApiResult<any>>;
  configDriftCreate(req?: any): Promise<ApiResult<any>>;
  configDriftList(req?: any): Promise<ApiResult<any>>;
  configDriftGet(req?: any): Promise<ApiResult<any>>;
  configPropose(req?: any): Promise<ApiResult<any>>;
  pushStatus(req?: any): Promise<ApiResult<any>>;
  pushKillSwitchSet(req?: any): Promise<ApiResult<any>>;
  pushLabDeviceUpsert(req?: any): Promise<ApiResult<any>>;
  pushLabDeviceList(req?: any): Promise<ApiResult<any>>;
  pushRecordList(req?: any): Promise<ApiResult<any>>;
  automationStatus(req?: any): Promise<ApiResult<any>>;
  automationPlanCreate(req?: any): Promise<ApiResult<any>>;
  automationPlanList(req?: any): Promise<ApiResult<any>>;
  automationPlanGet(req?: any): Promise<ApiResult<any>>;
  automationRecordList(req?: any): Promise<ApiResult<any>>;
  writebackStatus(req?: any): Promise<ApiResult<any>>;
  writebackFieldRegister(req?: any): Promise<ApiResult<any>>;
  writebackFieldList(req?: any): Promise<ApiResult<any>>;
  writebackBindingConfirm(req?: any): Promise<ApiResult<any>>;
  writebackBindingList(req?: any): Promise<ApiResult<any>>;
  writebackBindingRevoke(req?: any): Promise<ApiResult<any>>;
  writebackProbe(req?: any): Promise<ApiResult<any>>;
  writebackLabObjectUpsert(req?: any): Promise<ApiResult<any>>;
  writebackProposalCreate(req?: any): Promise<ApiResult<any>>;
  writebackProposalList(req?: any): Promise<ApiResult<any>>;
  writebackProposalGet(req?: any): Promise<ApiResult<any>>;
  writebackOutboxList(req?: any): Promise<ApiResult<any>>;
  writebackReconcile(req?: any): Promise<ApiResult<any>>;
  writebackCompensate(req?: any): Promise<ApiResult<any>>;
  discoveryStatus(req?: any): Promise<ApiResult<any>>;
  discoveryScopeCreate(req?: any): Promise<ApiResult<any>>;
  discoveryScopeList(req?: any): Promise<ApiResult<any>>;
  discoveryScopeGet(req?: any): Promise<ApiResult<any>>;
  discoveryScopeSign(req?: any): Promise<ApiResult<any>>;
  discoveryLabTargetUpsert(req?: any): Promise<ApiResult<any>>;
  discoveryRunCreate(req?: any): Promise<ApiResult<any>>;
  discoveryRunList(req?: any): Promise<ApiResult<any>>;
  discoveryRunGet(req?: any): Promise<ApiResult<any>>;
  discoveryDraftList(req?: any): Promise<ApiResult<any>>;
  discoveryDraftGet(req?: any): Promise<ApiResult<any>>;
  discoveryDraftPromote(req?: any): Promise<ApiResult<any>>;
  discoveryDraftReject(req?: any): Promise<ApiResult<any>>;
  queenStatus(req?: any): Promise<ApiResult<any>>;
  queenKillSwitchSet(req?: any): Promise<ApiResult<any>>;
  queenSubscriptionCreate(req?: any): Promise<ApiResult<any>>;
  queenSubscriptionList(req?: any): Promise<ApiResult<any>>;
  queenSubscriptionSetEnabled(req?: any): Promise<ApiResult<any>>;
  queenEventPublish(req?: any): Promise<ApiResult<any>>;
  queenEventList(req?: any): Promise<ApiResult<any>>;
  queenEventGet(req?: any): Promise<ApiResult<any>>;
  queenDeliveryClaim(req?: any): Promise<ApiResult<any>>;
  queenDeliveryAck(req?: any): Promise<ApiResult<any>>;
  queenDeliveryNack(req?: any): Promise<ApiResult<any>>;
  queenDeliveryList(req?: any): Promise<ApiResult<any>>;
  queenDlqList(req?: any): Promise<ApiResult<any>>;
  queenDlqRequeue(req?: any): Promise<ApiResult<any>>;
  queenReplay(req?: any): Promise<ApiResult<any>>;
  transportStatus(req?: any): Promise<ApiResult<any>>;
  transportSettingsSet(req?: any): Promise<ApiResult<any>>;
  transportChangesList(req?: any): Promise<ApiResult<any>>;
  createApiToken(req?: any): Promise<ApiResult<any>>;
  listApiTokens(req?: any): Promise<ApiResult<any>>;
  revokeApiToken(req?: any): Promise<ApiResult<any>>;
  revokeAllApiTokens(req?: any): Promise<ApiResult<any>>;
  releaseApiTokenQuarantine(req?: any): Promise<ApiResult<any>>;
  getApiTokenPolicy(req?: any): Promise<ApiResult<any>>;
  setApiTokenPolicy(req?: any): Promise<ApiResult<any>>;
  getApiPosture(req?: any): Promise<ApiResult<any>>;
  setApiPosture(req?: any): Promise<ApiResult<any>>;
  getQapp(id: string): Promise<ApiResult<QappDefinitionDetail>>;
  createQapp(req: QappVersionInput & { slug: string; name: string; description?: string }): Promise<ApiResult<QappDefinitionDetail>>;
  updateQapp(req: { id: string } & Partial<QappVersionInput> & { name?: string; description?: string }): Promise<ApiResult<QappDefinitionDetail>>;
  publishQapp(id: string, version?: number): Promise<ApiResult<QappDefinitionDetail>>;
  deprecateQapp(id: string): Promise<ApiResult<QappDefinitionDetail>>;
  runQapp(req: { id: string; version?: number; input?: Record<string, unknown> }): Promise<ApiResult<QappRun>>;
  listQappRuns(definitionId?: string): Promise<ApiResult<{ items: QappRun[]; total: number }>>;
  listWorkflowDefinitions(enabled?: boolean): Promise<ApiResult<WorkflowDefinition[]>>;
  getWorkflowDefinition(id: string, version?: number): Promise<ApiResult<WorkflowDefinition>>;
  createWorkflowDefinition(req: Omit<Parameters<MoleculeApi["createWorkflowDefinition"]>[0], "sessionId">): Promise<ApiResult<WorkflowDefinition>>;
  updateWorkflowDefinition(req: Omit<Parameters<MoleculeApi["updateWorkflowDefinition"]>[0], "sessionId">): Promise<ApiResult<WorkflowDefinition>>;
  enableWorkflowDefinition(id: string, expectedVersion: number): Promise<ApiResult<WorkflowDefinition>>;
  disableWorkflowDefinition(id: string, expectedVersion: number): Promise<ApiResult<WorkflowDefinition>>;
  startWorkflow(req: Omit<Parameters<MoleculeApi["startWorkflow"]>[0], "sessionId">): Promise<ApiResult<WorkflowInstance>>;
  signalWorkflow(req: Omit<Parameters<MoleculeApi["signalWorkflow"]>[0], "sessionId">): Promise<ApiResult<WorkflowInstance>>;
  cancelWorkflow(req: Omit<Parameters<MoleculeApi["cancelWorkflow"]>[0], "sessionId">): Promise<ApiResult<WorkflowInstance>>;
  describeWorkflow(instanceId: string): Promise<ApiResult<WorkflowInstanceDetail>>;
  getWorkflowInstance(instanceId: string): Promise<ApiResult<WorkflowInstance>>;
  listWorkflowInstances(filters?: Omit<Parameters<MoleculeApi["listWorkflowInstances"]>[0], "sessionId">): Promise<ApiResult<WorkflowInstance[]>>;
  advanceWorkflow(instanceId: string): Promise<ApiResult<WorkflowInstance>>;
  processWorkflowTimers(limit?: number): Promise<ApiResult<WorkflowProcessTimersResult>>;
  checkWorkflowStep(req: Omit<Parameters<MoleculeApi["checkWorkflowStep"]>[0], "sessionId">): Promise<ApiResult<WorkflowInstance>>;
  // ----- Automation Studio Phase 1 (issue #26): Rust-owned
  // workflow catalogue. The renderer consumes it and must never
  // duplicate these lists. -----
  getWorkflowCatalog(): Promise<ApiResult<WorkflowCatalog>>;
  // ----- ITSM Step 16: local Relay. The engine is the authority
  // (migration v18 grants); `relay:read`
  // (Admin/Operator/Read-Only) reads health, jobs, groups, nodes,
  // host keys and evidence, `relay:manage` (Admin only)
  // administers them, `relay:submit` (Admin only) submits and
  // cancels jobs. Preview
  // defaults are honest: health reports the runtime as not
  // installed (no engine runs in design preview) and every list
  // is empty — never a fake job, node or evidence row. -----
  getRelayHealth(): Promise<ApiResult<RelayHealth>>;
  startRelayWorker(): Promise<ApiResult<RelayHealth>>;
  submitRelayJob(req: Omit<Parameters<MoleculeApi["submitRelayJob"]>[0], "sessionId">): Promise<ApiResult<RelayJob>>;
  getRelayJob(jobId: string): Promise<ApiResult<RelayJobDetail>>;
  listRelayJobs(filters?: Omit<Parameters<MoleculeApi["listRelayJobs"]>[0], "sessionId">): Promise<ApiResult<RelayJobListResponse>>;
  cancelRelayJob(req: Omit<Parameters<MoleculeApi["cancelRelayJob"]>[0], "sessionId">): Promise<ApiResult<RelayJob>>;
  createRelayGroup(req: Omit<Parameters<MoleculeApi["createRelayGroup"]>[0], "sessionId">): Promise<ApiResult<RelayGroup>>;
  listRelayGroups(): Promise<ApiResult<RelayGroup[]>>;
  getRelayGroup(groupId: string): Promise<ApiResult<RelayGroup>>;
  addRelayGroupMember(req: Omit<Parameters<MoleculeApi["addRelayGroupMember"]>[0], "sessionId">): Promise<ApiResult<RelayGroup>>;
  removeRelayGroupMember(req: Omit<Parameters<MoleculeApi["removeRelayGroupMember"]>[0], "sessionId">): Promise<ApiResult<RelayGroup>>;
  suspendRelayGroup(req: Omit<Parameters<MoleculeApi["suspendRelayGroup"]>[0], "sessionId">): Promise<ApiResult<RelayGroup>>;
  revokeRelayGroup(req: Omit<Parameters<MoleculeApi["revokeRelayGroup"]>[0], "sessionId">): Promise<ApiResult<RelayGroup>>;
  registerRelayNode(req: Omit<Parameters<MoleculeApi["registerRelayNode"]>[0], "sessionId">): Promise<ApiResult<RelayNode>>;
  listRelayNodes(filters?: Omit<Parameters<MoleculeApi["listRelayNodes"]>[0], "sessionId">): Promise<ApiResult<RelayNode[]>>;
  getRelayNode(nodeId: string): Promise<ApiResult<RelayNode>>;
  suspendRelayNode(req: Omit<Parameters<MoleculeApi["suspendRelayNode"]>[0], "sessionId">): Promise<ApiResult<RelayNode>>;
  revokeRelayNode(req: Omit<Parameters<MoleculeApi["revokeRelayNode"]>[0], "sessionId">): Promise<ApiResult<RelayNode>>;
  trustRelayHostKey(req: Omit<Parameters<MoleculeApi["trustRelayHostKey"]>[0], "sessionId">): Promise<ApiResult<RelayHostKey>>;
  listRelayHostKeys(host?: string): Promise<ApiResult<RelayHostKey[]>>;
  rotateRelayHostKey(req: Omit<Parameters<MoleculeApi["rotateRelayHostKey"]>[0], "sessionId">): Promise<ApiResult<RelayHostKey>>;
  revokeRelayHostKey(req: Omit<Parameters<MoleculeApi["revokeRelayHostKey"]>[0], "sessionId">): Promise<ApiResult<RelayHostKey>>;
  listRelayEvidence(filters?: Omit<Parameters<MoleculeApi["listRelayEvidence"]>[0], "sessionId">): Promise<ApiResult<RelayEvidenceListResponse>>;
  getRelayEvidence(evidenceId: string): Promise<ApiResult<RelayEvidence>>;
  getRelayEvidenceChunk(req: Omit<Parameters<MoleculeApi["getRelayEvidenceChunk"]>[0], "sessionId">): Promise<ApiResult<RelayEvidenceChunk>>;
  deleteRelayEvidence(evidenceId: string): Promise<ApiResult<{ id: string; deleted: boolean }>>;
  createRelayEndpoint(req: Omit<Parameters<MoleculeApi["createRelayEndpoint"]>[0], "sessionId">): Promise<ApiResult<RelayEndpoint>>;
  listRelayEndpoints(filters?: Omit<Parameters<MoleculeApi["listRelayEndpoints"]>[0], "sessionId">): Promise<ApiResult<RelayEndpoint[]>>;
  getRelayEndpoint(endpointId: string): Promise<ApiResult<RelayEndpoint>>;
  updateRelayEndpoint(req: Omit<Parameters<MoleculeApi["updateRelayEndpoint"]>[0], "sessionId">): Promise<ApiResult<RelayEndpoint>>;
  retireRelayEndpoint(req: Omit<Parameters<MoleculeApi["retireRelayEndpoint"]>[0], "sessionId">): Promise<ApiResult<RelayEndpoint>>;
  setRelayPlatformFacts(req: Omit<Parameters<MoleculeApi["setRelayPlatformFacts"]>[0], "sessionId">): Promise<ApiResult<RelayPlatformFacts>>;
  getRelayPlatformFacts(ciId: string): Promise<ApiResult<RelayPlatformFacts>>;
  setRelayCredential(req: Omit<Parameters<MoleculeApi["setRelayCredential"]>[0], "sessionId">): Promise<ApiResult<RelayCredentialRef>>;
  listRelayCredentials(ciId: string): Promise<ApiResult<RelayCredentialRef[]>>;
  revokeRelayCredential(req: Omit<Parameters<MoleculeApi["revokeRelayCredential"]>[0], "sessionId">): Promise<ApiResult<RelayCredentialRef>>;
  compareRelayBaseline(req: Omit<Parameters<MoleculeApi["compareRelayBaseline"]>[0], "sessionId">): Promise<ApiResult<RelayBaselineComparison>>;
  listRelayCapabilities(platform?: string): Promise<ApiResult<RelayPlatformCapability[]>>;
  setRelayCapability(req: Omit<Parameters<MoleculeApi["setRelayCapability"]>[0], "sessionId">): Promise<ApiResult<RelayPlatformCapability>>;
  // ----- ITSM Step 17: pre/post checks + TextFSM templates.
  // The engine is the authority (design §§2–3, 7–8, 11);
  // `checks:read` (Admin/Operator/Read-Only) reads packs, runs,
  // results, coverage and templates, `checks:manage`
  // (Admin/Operator) authors drafts and runs a pack against a
  // lab CI, `checks:publish` (Admin only) publishes / retires
  // versions. Preview defaults are honest: every list is empty
  // and every single is absent — never a fake pack, run or
  // template. A pack test in preview reports `unevaluated` with
  // no results and says the engine is not running. -----
  createCheckPack(req: Omit<Parameters<MoleculeApi["createCheckPack"]>[0], "sessionId">): Promise<ApiResult<CheckPack>>;
  getCheckPack(packId: string, version?: number): Promise<ApiResult<CheckPack>>;
  listCheckPacks(filters?: Omit<Parameters<MoleculeApi["listCheckPacks"]>[0], "sessionId">): Promise<ApiResult<CheckPack[]>>;
  updateCheckPack(req: Omit<Parameters<MoleculeApi["updateCheckPack"]>[0], "sessionId">): Promise<ApiResult<CheckPack>>;
  publishCheckPack(req: Omit<Parameters<MoleculeApi["publishCheckPack"]>[0], "sessionId">): Promise<ApiResult<CheckPack>>;
  retireCheckPack(req: Omit<Parameters<MoleculeApi["retireCheckPack"]>[0], "sessionId">): Promise<ApiResult<CheckPack>>;
  testCheckPack(req: Omit<Parameters<MoleculeApi["testCheckPack"]>[0], "sessionId">): Promise<ApiResult<CheckPackTestResult>>;
  runPrecheck(req: Omit<Parameters<MoleculeApi["runPrecheck"]>[0], "sessionId">): Promise<ApiResult<CheckRun>>;
  runVerify(req: Omit<Parameters<MoleculeApi["runVerify"]>[0], "sessionId">): Promise<ApiResult<CheckRun>>;
  executeCheckRollback(req: Omit<Parameters<MoleculeApi["executeCheckRollback"]>[0], "sessionId">): Promise<ApiResult<CheckRollbackResult>>;
  getCheckRun(runId: string): Promise<ApiResult<CheckRun>>;
  listCheckRuns(filters?: Omit<Parameters<MoleculeApi["listCheckRuns"]>[0], "sessionId">): Promise<ApiResult<CheckRun[]>>;
  createTextFsmTemplate(req: Omit<Parameters<MoleculeApi["createTextFsmTemplate"]>[0], "sessionId">): Promise<ApiResult<TextFsmTemplate>>;
  getTextFsmTemplate(templateId: string, version?: number): Promise<ApiResult<TextFsmTemplate>>;
  listTextFsmTemplates(filters?: Omit<Parameters<MoleculeApi["listTextFsmTemplates"]>[0], "sessionId">): Promise<ApiResult<TextFsmTemplate[]>>;
  updateTextFsmTemplate(req: Omit<Parameters<MoleculeApi["updateTextFsmTemplate"]>[0], "sessionId">): Promise<ApiResult<TextFsmTemplate>>;
  publishTextFsmTemplate(req: Omit<Parameters<MoleculeApi["publishTextFsmTemplate"]>[0], "sessionId">): Promise<ApiResult<TextFsmTemplate>>;
  retireTextFsmTemplate(req: Omit<Parameters<MoleculeApi["retireTextFsmTemplate"]>[0], "sessionId">): Promise<ApiResult<TextFsmTemplate>>;
  validateTextFsmTemplate(req: Omit<Parameters<MoleculeApi["validateTextFsmTemplate"]>[0], "sessionId">): Promise<ApiResult<TextFsmValidateResult>>;
  testParseTextFsmTemplate(req: Omit<Parameters<MoleculeApi["testParseTextFsmTemplate"]>[0], "sessionId">): Promise<ApiResult<TextFsmParseResult>>;
  getTextFsmCoverage(platform: string): Promise<ApiResult<TextFsmCoverage>>;
  // ----- ITSM Step 3: native change management -----
  listChanges(filters?: Omit<ListChangesRequest, "sessionId">): Promise<ApiResult<ListChangesResponse>>;
  getChange(number: string): Promise<ApiResult<Change>>;
  createChange(req: Omit<CreateChangeRequest, "sessionId">): Promise<ApiResult<Change>>;
  createChangeFromIncident(req: Omit<CreateChangeFromIncidentRequest, "sessionId">): Promise<ApiResult<Change>>;
  updateChange(req: Omit<UpdateChangeRequest, "sessionId">): Promise<ApiResult<Change>>;
  transitionChange(req: Omit<TransitionChangeRequest, "sessionId">): Promise<ApiResult<Change>>;
  requestChangeApproval(req: Omit<RequestChangeApprovalRequest, "sessionId">): Promise<ApiResult<Change>>;
  decideChangeApproval(req: Omit<DecideChangeApprovalRequest, "sessionId">): Promise<ApiResult<Change>>;
  revokeChangeApproval(req: Omit<RevokeChangeApprovalRequest, "sessionId">): Promise<ApiResult<Change>>;
  scheduleChange(req: Omit<ScheduleChangeRequest, "sessionId">): Promise<ApiResult<Change>>;
  checkChangeConflicts(req: Omit<CheckChangeConflictsRequest, "sessionId">): Promise<ApiResult<CheckChangeConflictsResponse>>;
  startChangePrecheck(req: Omit<StartPrecheckRequest, "sessionId">): Promise<ApiResult<Change>>;
  completeChangePrecheck(req: Omit<CompleteChangePrecheckRequest, "sessionId">): Promise<ApiResult<Change>>;
  recordChangeBackup(req: Omit<RecordChangeBackupRequest, "sessionId">): Promise<ApiResult<Change>>;
  dryRunChange(req: Omit<DryRunChangeRequest, "sessionId">): Promise<ApiResult<Change>>;
  executeChange(req: Omit<ExecuteChangeRequest, "sessionId">): Promise<ApiResult<Change>>;
  recordChangeExecution(req: Omit<RecordChangeExecutionRequest, "sessionId">): Promise<ApiResult<Change>>;
  rollbackChange(req: Omit<RollbackChangeRequest, "sessionId">): Promise<ApiResult<Change>>;
  verifyChange(req: Omit<VerifyChangeRequest, "sessionId">): Promise<ApiResult<Change>>;
  closeChange(req: Omit<CloseChangeRequest, "sessionId">): Promise<ApiResult<Change>>;
  cancelChange(req: Omit<CancelChangeRequest, "sessionId">): Promise<ApiResult<Change>>;
  addChangeComment(req: Omit<AddChangeCommentRequest, "sessionId">): Promise<ApiResult<ChangeActivity>>;
  addChangeWorkNote(req: Omit<AddChangeWorkNoteRequest, "sessionId">): Promise<ApiResult<ChangeActivity>>;
  addChangeLink(req: Omit<AddChangeLinkRequest, "sessionId">): Promise<ApiResult<ChangeLink>>;
  removeChangeLink(req: Omit<RemoveChangeLinkRequest, "sessionId">): Promise<ApiResult<Change>>;
  addChangeAttachment(req: Omit<AddChangeAttachmentRequest, "sessionId">): Promise<ApiResult<ChangeAttachment>>;
  listChangeAttachments(number: string): Promise<ApiResult<ChangeAttachment[]>>;
  listChangeActivities(number: string): Promise<ApiResult<ChangeActivity[]>>;
  setChangeCustomFieldValue(req: Omit<SetChangeCustomFieldValueRequest, "sessionId">): Promise<ApiResult<Change>>;
  listChangeCalendar(from?: string, to?: string): Promise<ApiResult<ChangeCalendarResult>>;
  addChangeCalendarEntry(req: Omit<AddChangeCalendarEntryRequest, "sessionId">): Promise<ApiResult<ChangeCalendarEntry>>;
  createChangeTemplate(req: Omit<CreateChangeTemplateRequest, "sessionId">): Promise<ApiResult<ChangeTemplate>>;
  listChangeTemplates(includeInactive?: boolean): Promise<ApiResult<ListChangeTemplatesResponse>>;
  getChangeTemplate(id: string): Promise<ApiResult<ChangeTemplate>>;
  deactivateChangeTemplate(id: string): Promise<ApiResult<ChangeTemplate>>;
  deleteChange(req: Omit<DeleteChangeRequest, "sessionId">): Promise<ApiResult<{ id: string; number: string; deleted: boolean }>>;
  // ----- ITSM Step 4: problems, requests, catalog, CMDB, SLA,
  // knowledge, generic approvals. All 102 engine methods are
  // exposed; pages call them through lib/step4Api.ts, which
  // owns the design-preview branch. -----
  listGenericApprovals(req: Omit<Parameters<MoleculeApi["listGenericApprovals"]>[0], "sessionId">): Promise<ApiResult<GenericApproval[]>>;
  getGenericApproval(req: Omit<Parameters<MoleculeApi["getGenericApproval"]>[0], "sessionId">): Promise<ApiResult<GenericApproval>>;
  decideGenericApproval(req: Omit<Parameters<MoleculeApi["decideGenericApproval"]>[0], "sessionId">): Promise<ApiResult<GenericApproval>>;
  revokeGenericApproval(req: Omit<Parameters<MoleculeApi["revokeGenericApproval"]>[0], "sessionId">): Promise<ApiResult<GenericApproval>>;
  listProblems(req: Omit<Parameters<MoleculeApi["listProblems"]>[0], "sessionId">): Promise<ApiResult<Problem[]>>;
  getProblem(req: Omit<Parameters<MoleculeApi["getProblem"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  createProblem(req: Omit<Parameters<MoleculeApi["createProblem"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  createProblemFromIncidents(req: Omit<Parameters<MoleculeApi["createProblemFromIncidents"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  updateProblem(req: Omit<Parameters<MoleculeApi["updateProblem"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  transitionProblem(req: Omit<Parameters<MoleculeApi["transitionProblem"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  resolveProblem(req: Omit<Parameters<MoleculeApi["resolveProblem"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  closeProblem(req: Omit<Parameters<MoleculeApi["closeProblem"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  reopenProblem(req: Omit<Parameters<MoleculeApi["reopenProblem"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  cancelProblem(req: Omit<Parameters<MoleculeApi["cancelProblem"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  assignProblem(req: Omit<Parameters<MoleculeApi["assignProblem"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  recordProblemRootCause(req: Omit<Parameters<MoleculeApi["recordProblemRootCause"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  markProblemKnownError(req: Omit<Parameters<MoleculeApi["markProblemKnownError"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  addProblemWorkaround(req: Omit<Parameters<MoleculeApi["addProblemWorkaround"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  linkProblemIncident(req: Omit<Parameters<MoleculeApi["linkProblemIncident"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  unlinkProblemIncident(req: Omit<Parameters<MoleculeApi["unlinkProblemIncident"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  linkProblemChange(req: Omit<Parameters<MoleculeApi["linkProblemChange"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  getProblemRecurrence(req: Omit<Parameters<MoleculeApi["getProblemRecurrence"]>[0], "sessionId">): Promise<ApiResult<ProblemRecurrence>>;
  addProblemActionItem(req: Omit<Parameters<MoleculeApi["addProblemActionItem"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  updateProblemActionItem(req: Omit<Parameters<MoleculeApi["updateProblemActionItem"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  addProblemEvidence(req: Omit<Parameters<MoleculeApi["addProblemEvidence"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  addProblemComment(req: Omit<Parameters<MoleculeApi["addProblemComment"]>[0], "sessionId">): Promise<ApiResult<Problem>>;
  listProblemActivities(req: Omit<Parameters<MoleculeApi["listProblemActivities"]>[0], "sessionId">): Promise<ApiResult<ProblemActivity[]>>;
  deleteProblem(req: Omit<Parameters<MoleculeApi["deleteProblem"]>[0], "sessionId">): Promise<ApiResult<{ id: string; number: string; deleted: boolean }>>;
  createProblemKnowledgeDraft(req: Omit<Parameters<MoleculeApi["createProblemKnowledgeDraft"]>[0], "sessionId">): Promise<ApiResult<KnowledgeArticle>>;
  listRequests(req: Omit<Parameters<MoleculeApi["listRequests"]>[0], "sessionId">): Promise<ApiResult<ServiceRequest[]>>;
  getRequest(req: Omit<Parameters<MoleculeApi["getRequest"]>[0], "sessionId">): Promise<ApiResult<ServiceRequest>>;
  createRequest(req: Omit<Parameters<MoleculeApi["createRequest"]>[0], "sessionId">): Promise<ApiResult<ServiceRequest>>;
  transitionRequest(req: Omit<Parameters<MoleculeApi["transitionRequest"]>[0], "sessionId">): Promise<ApiResult<ServiceRequest>>;
  triageRequest(req: Omit<Parameters<MoleculeApi["triageRequest"]>[0], "sessionId">): Promise<ApiResult<ServiceRequest>>;
  requestRequestApproval(req: Omit<Parameters<MoleculeApi["requestRequestApproval"]>[0], "sessionId">): Promise<ApiResult<ServiceRequest>>;
  decideRequestApproval(req: Omit<Parameters<MoleculeApi["decideRequestApproval"]>[0], "sessionId">): Promise<ApiResult<GenericApproval>>;
  startRequestFulfilment(req: Omit<Parameters<MoleculeApi["startRequestFulfilment"]>[0], "sessionId">): Promise<ApiResult<ServiceRequest>>;
  updateRequestTask(req: Omit<Parameters<MoleculeApi["updateRequestTask"]>[0], "sessionId">): Promise<ApiResult<ServiceRequest>>;
  fulfilRequest(req: Omit<Parameters<MoleculeApi["fulfilRequest"]>[0], "sessionId">): Promise<ApiResult<ServiceRequest>>;
  closeRequest(req: Omit<Parameters<MoleculeApi["closeRequest"]>[0], "sessionId">): Promise<ApiResult<ServiceRequest>>;
  reopenRequest(req: Omit<Parameters<MoleculeApi["reopenRequest"]>[0], "sessionId">): Promise<ApiResult<ServiceRequest>>;
  cancelRequest(req: Omit<Parameters<MoleculeApi["cancelRequest"]>[0], "sessionId">): Promise<ApiResult<ServiceRequest>>;
  addRequestComment(req: Omit<Parameters<MoleculeApi["addRequestComment"]>[0], "sessionId">): Promise<ApiResult<ServiceRequest>>;
  addRequestAttachment(req: Omit<Parameters<MoleculeApi["addRequestAttachment"]>[0], "sessionId">): Promise<ApiResult<ServiceRequest>>;
  listRequestAttachments(req: Omit<Parameters<MoleculeApi["listRequestAttachments"]>[0], "sessionId">): Promise<ApiResult<RequestAttachment[]>>;
  listRequestActivities(req: Omit<Parameters<MoleculeApi["listRequestActivities"]>[0], "sessionId">): Promise<ApiResult<RequestActivity[]>>;
  deleteRequest(req: Omit<Parameters<MoleculeApi["deleteRequest"]>[0], "sessionId">): Promise<ApiResult<{ id: string; number: string; deleted: boolean }>>;
  createChangeFromRequest(req: Omit<Parameters<MoleculeApi["createChangeFromRequest"]>[0], "sessionId">): Promise<ApiResult<Change>>;
  listCatalogItems(req: Omit<Parameters<MoleculeApi["listCatalogItems"]>[0], "sessionId">): Promise<ApiResult<CatalogItem[]>>;
  getCatalogItem(req: Omit<Parameters<MoleculeApi["getCatalogItem"]>[0], "sessionId">): Promise<ApiResult<CatalogItem>>;
  listCatalogCategories(req: Omit<Parameters<MoleculeApi["listCatalogCategories"]>[0], "sessionId">): Promise<ApiResult<CatalogCategoryCount[]>>;
  createCatalogItem(req: Omit<Parameters<MoleculeApi["createCatalogItem"]>[0], "sessionId">): Promise<ApiResult<CatalogItem>>;
  updateCatalogItem(req: Omit<Parameters<MoleculeApi["updateCatalogItem"]>[0], "sessionId">): Promise<ApiResult<CatalogItem>>;
  deactivateCatalogItem(req: Omit<Parameters<MoleculeApi["deactivateCatalogItem"]>[0], "sessionId">): Promise<ApiResult<CatalogItem>>;
  activateCatalogItem(req: Omit<Parameters<MoleculeApi["activateCatalogItem"]>[0], "sessionId">): Promise<ApiResult<CatalogItem>>;
  orderCatalogItem(req: Omit<Parameters<MoleculeApi["orderCatalogItem"]>[0], "sessionId">): Promise<ApiResult<ServiceRequest>>;
  listCmdbClasses(req: Omit<Parameters<MoleculeApi["listCmdbClasses"]>[0], "sessionId">): Promise<ApiResult<CmdbClass[]>>;
  getCmdbClass(req: Omit<Parameters<MoleculeApi["getCmdbClass"]>[0], "sessionId">): Promise<ApiResult<CmdbClass>>;
  createCmdbClass(req: Omit<Parameters<MoleculeApi["createCmdbClass"]>[0], "sessionId">): Promise<ApiResult<CmdbClass>>;
  listCis(req: Omit<Parameters<MoleculeApi["listCis"]>[0], "sessionId">): Promise<ApiResult<ConfigurationItem[]>>;
  getCi(req: Omit<Parameters<MoleculeApi["getCi"]>[0], "sessionId">): Promise<ApiResult<ConfigurationItem>>;
  createCi(req: Omit<Parameters<MoleculeApi["createCi"]>[0], "sessionId">): Promise<ApiResult<ConfigurationItem>>;
  updateCi(req: Omit<Parameters<MoleculeApi["updateCi"]>[0], "sessionId">): Promise<ApiResult<ConfigurationItem>>;
  transitionCi(req: Omit<Parameters<MoleculeApi["transitionCi"]>[0], "sessionId">): Promise<ApiResult<ConfigurationItem>>;
  deleteCi(req: Omit<Parameters<MoleculeApi["deleteCi"]>[0], "sessionId">): Promise<ApiResult<{ id: string; number: string; deleted: boolean }>>;
  addCiRelationship(req: Omit<Parameters<MoleculeApi["addCiRelationship"]>[0], "sessionId">): Promise<ApiResult<CmdbRelationship>>;
  removeCiRelationship(req: Omit<Parameters<MoleculeApi["removeCiRelationship"]>[0], "sessionId">): Promise<ApiResult<{ id: string; deleted: boolean }>>;
  listCiRelationships(req: Omit<Parameters<MoleculeApi["listCiRelationships"]>[0], "sessionId">): Promise<ApiResult<CmdbRelationship[]>>;
  getCiTopology(req: Omit<Parameters<MoleculeApi["getCiTopology"]>[0], "sessionId">): Promise<ApiResult<CiTopologyResult>>;
  getCiBlastRadius(req: Omit<Parameters<MoleculeApi["getCiBlastRadius"]>[0], "sessionId">): Promise<ApiResult<CiBlastRadiusResult>>;
  findCiDuplicates(req: Omit<Parameters<MoleculeApi["findCiDuplicates"]>[0], "sessionId">): Promise<ApiResult<CiDuplicateResult>>;
  mergeCis(req: Omit<Parameters<MoleculeApi["mergeCis"]>[0], "sessionId">): Promise<ApiResult<ConfigurationItem>>;
  reconcileCiCandidate(req: Omit<Parameters<MoleculeApi["reconcileCiCandidate"]>[0], "sessionId">): Promise<ApiResult<CiReconcileResult>>;
  listReconConflicts(req: Omit<Parameters<MoleculeApi["listReconConflicts"]>[0], "sessionId">): Promise<ApiResult<CmdbReconConflict[]>>;
  resolveReconConflict(req: Omit<Parameters<MoleculeApi["resolveReconConflict"]>[0], "sessionId">): Promise<ApiResult<{ id: string; state: string; chosenSource: string }>>;
  setStep4CustomFieldValue(req: Omit<Parameters<MoleculeApi["setStep4CustomFieldValue"]>[0], "sessionId">): Promise<ApiResult<{ recordType: string; recordId: string; key: string; value: unknown }>>;
  listSlaPolicies(req: Omit<Parameters<MoleculeApi["listSlaPolicies"]>[0], "sessionId">): Promise<ApiResult<SlaPolicy[]>>;
  getSlaPolicy(req: Omit<Parameters<MoleculeApi["getSlaPolicy"]>[0], "sessionId">): Promise<ApiResult<SlaPolicy>>;
  createSlaPolicy(req: Omit<Parameters<MoleculeApi["createSlaPolicy"]>[0], "sessionId">): Promise<ApiResult<SlaPolicy>>;
  updateSlaPolicy(req: Omit<Parameters<MoleculeApi["updateSlaPolicy"]>[0], "sessionId">): Promise<ApiResult<SlaPolicy>>;
  deactivateSlaPolicy(req: Omit<Parameters<MoleculeApi["deactivateSlaPolicy"]>[0], "sessionId">): Promise<ApiResult<SlaPolicy>>;
  listSlaCalendars(req: Omit<Parameters<MoleculeApi["listSlaCalendars"]>[0], "sessionId">): Promise<ApiResult<SlaCalendar[]>>;
  getSlaCalendar(req: Omit<Parameters<MoleculeApi["getSlaCalendar"]>[0], "sessionId">): Promise<ApiResult<SlaCalendar>>;
  createSlaCalendar(req: Omit<Parameters<MoleculeApi["createSlaCalendar"]>[0], "sessionId">): Promise<ApiResult<SlaCalendar>>;
  updateSlaCalendar(req: Omit<Parameters<MoleculeApi["updateSlaCalendar"]>[0], "sessionId">): Promise<ApiResult<SlaCalendar>>;
  evaluateSla(req: Omit<Parameters<MoleculeApi["evaluateSla"]>[0], "sessionId">): Promise<ApiResult<SlaEvaluateResult>>;
  pauseSla(req: Omit<Parameters<MoleculeApi["pauseSla"]>[0], "sessionId">): Promise<ApiResult<{ entityId: string; entityType: string; slaPaused: boolean }>>;
  resumeSla(req: Omit<Parameters<MoleculeApi["resumeSla"]>[0], "sessionId">): Promise<ApiResult<{ entityId: string; entityType: string; pausedMinutes: number; slaPaused: boolean }>>;
  listSlaEvaluations(req: Omit<Parameters<MoleculeApi["listSlaEvaluations"]>[0], "sessionId">): Promise<ApiResult<SlaEvaluation[]>>;
  listKnowledgeArticles(req: Omit<Parameters<MoleculeApi["listKnowledgeArticles"]>[0], "sessionId">): Promise<ApiResult<KnowledgeArticle[]>>;
  getKnowledgeArticle(req: Omit<Parameters<MoleculeApi["getKnowledgeArticle"]>[0], "sessionId">): Promise<ApiResult<KnowledgeArticle>>;
  createKnowledgeArticle(req: Omit<Parameters<MoleculeApi["createKnowledgeArticle"]>[0], "sessionId">): Promise<ApiResult<KnowledgeArticle>>;
  updateKnowledgeArticle(req: Omit<Parameters<MoleculeApi["updateKnowledgeArticle"]>[0], "sessionId">): Promise<ApiResult<KnowledgeArticle>>;
  submitKnowledgeForReview(req: Omit<Parameters<MoleculeApi["submitKnowledgeForReview"]>[0], "sessionId">): Promise<ApiResult<KnowledgeArticle>>;
  publishKnowledgeArticle(req: Omit<Parameters<MoleculeApi["publishKnowledgeArticle"]>[0], "sessionId">): Promise<ApiResult<KnowledgeArticle>>;
  requestKnowledgeApproval(req: Omit<Parameters<MoleculeApi["requestKnowledgeApproval"]>[0], "sessionId">): Promise<ApiResult<GenericApproval>>;
  archiveKnowledgeArticle(req: Omit<Parameters<MoleculeApi["archiveKnowledgeArticle"]>[0], "sessionId">): Promise<ApiResult<KnowledgeArticle>>;
  expireKnowledgeArticle(req: Omit<Parameters<MoleculeApi["expireKnowledgeArticle"]>[0], "sessionId">): Promise<ApiResult<KnowledgeArticle>>;
  addKnowledgeFeedback(req: Omit<Parameters<MoleculeApi["addKnowledgeFeedback"]>[0], "sessionId">): Promise<ApiResult<KnowledgeArticle>>;
  linkKnowledgeRecord(req: Omit<Parameters<MoleculeApi["linkKnowledgeRecord"]>[0], "sessionId">): Promise<ApiResult<KnowledgeArticle>>;
  listKnowledgeRevisions(req: Omit<Parameters<MoleculeApi["listKnowledgeRevisions"]>[0], "sessionId">): Promise<ApiResult<KnowledgeRevision[]>>;
  deleteKnowledgeArticle(req: Omit<Parameters<MoleculeApi["deleteKnowledgeArticle"]>[0], "sessionId">): Promise<ApiResult<{ id: string; number: string; deleted: boolean }>>;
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

/** Labelled synthetic incident for design preview only — never real
 *  operational data. Pages show the "Design preview data" badge with it. */
export const PREVIEW_INCIDENT: Incident = {
  id: "preview-inc-1",
  number: "INC-000001",
  version: 3,
  title: "Core switch unreachable at Site B (preview)",
  description: "Preview incident: the core switch stopped responding to monitoring.",
  category: "network.device-down",
  subcategory: null,
  service: null,
  configurationItemId: null,
  impact: 2,
  urgency: 2,
  priority: "P2",
  effectivePriority: "P2",
  priorityOverride: null,
  priorityOverrideBy: null,
  priorityOverrideReason: null,
  reporterId: "preview-admin",
  reportedForId: null,
  assigneeId: "preview-neteng-1",
  assignmentGroup: "Network Operations",
  watchers: ["preview-admin"],
  lifecycleState: "in-progress",
  approvalState: "not-required",
  executionState: "not-applicable",
  verificationState: "not-applicable",
  syncState: {},
  resolutionCode: null,
  resolutionNotes: null,
  duplicateOfId: null,
  workStartedAt: "2026-11-30T09:20:00Z",
  firstResponseAt: "2026-11-30T09:15:00Z",
  resolvedAt: null,
  closedAt: null,
  cancelledReason: null,
  reopenCount: 0,
  majorIncident: false,
  majorIncidentManagerId: null,
  parentIncidentId: null,
  linkedProblemId: null,
  linkedIncidentIds: [],
  links: [],
  slaPolicyId: null,
  responseDueAt: null,
  resolutionDueAt: null,
  responseBreached: false,
  resolutionBreached: false,
  slaPaused: false,
  totalPausedMinutes: 0,
  pendingReason: null,
  tags: ["preview"],
  source: "ui",
  externalId: null,
  originSystem: "molecule",
  originInstance: "preview",
  ownership: "molecule",
  createdBy: "preview-admin",
  createdAt: "2026-11-30T09:14:00Z",
  updatedBy: "preview-neteng-1",
  updatedAt: "2026-11-30T09:20:00Z",
  deletedAt: null,
  deletedBy: null,
  customFields: {},
};

/* ---------- Design-preview rows (labelled synthetic data) ---------- */

export const PREVIEW_CHANGE: Change = {
  id: "preview-chg-1",
  number: "CHG-000001",
  version: 4,
  title: "Apply TACACS+ command authorization to preview-switch-01 (preview)",
  description:
    "Preview change: enable command authorization on the site core switch.",
  changeType: "normal",
  origin: "standalone",
  templateId: null,
  templateVersion: null,
  requesterId: "preview-neteng-1",
  lifecycleState: "approved",
  approvalState: "approved",
  executionState: "not-executed",
  verificationState: "not-verified",
  rollbackState: "not-required",
  riskLevel: "high",
  riskAssessment:
    "Preview risk assessment: a bad authorization set could lock operators out of the switch; mitigation is a second operator on standby and console access.",
  impactAssessment:
    "Preview impact assessment: all operators managing preview-switch-01 during the window.",
  implementationPlan:
    "1. Back up the running config.\n2. Apply the authorization set.\n3. Test a read-only command as a non-admin user.\n4. Test an admin command as an admin user.",
  verificationPlan:
    "1. Confirm a non-admin user is denied a write command.\n2. Confirm an admin user can still run a write command.\n3. Confirm the audit log records both attempts.",
  backoutPlan:
    "Restore the backed-up running config and re-test admin access.",
  backoutNotApplicable: false,
  backoutNotApplicableReason: null,
  configurationItemIds: ["preview-switch-01"],
  noCi: false,
  noCiReason: null,
  scheduledStart: "2026-12-02T02:00:00Z",
  scheduledEnd: "2026-12-02T03:00:00Z",
  windowTimezone: "UTC",
  unscheduled: false,
  executedAt: null,
  executedBy: null,
  verifiedAt: null,
  verifiedBy: null,
  approvalPolicy: {
    type: "sequential",
    steps: [["preview-approver-1"], ["preview-approver-2"]],
    expiryMinutes: 1440,
  },
  approvalInstanceId: "preview-appr-1",
  approval: {
    id: "preview-appr-1",
    changeId: "preview-chg-1",
    policyType: "sequential",
    policy: {
      type: "sequential",
      steps: [["preview-approver-1"], ["preview-approver-2"]],
      expiryMinutes: 1440,
    },
    state: "approved",
    currentStep: 1,
    deciders: ["preview-approver-2"],
    decisions: [
      {
        id: "preview-dec-1",
        stepIndex: 0,
        decider: "preview-approver-1",
        decision: "approve",
        reason: "Backout plan covers the lockout risk.",
        delegatedFrom: null,
        decidedAt: "2026-11-30T12:00:00Z",
      },
      {
        id: "preview-dec-2",
        stepIndex: 1,
        decider: "preview-approver-2",
        decision: "approve",
        reason: "Window is outside business hours.",
        delegatedFrom: null,
        decidedAt: "2026-11-30T13:30:00Z",
      },
    ],
    delegations: [],
    expiresAt: "2026-12-01T11:00:00Z",
    requestedBy: "preview-neteng-1",
    requestedAt: "2026-11-30T11:00:00Z",
    decidedAt: "2026-11-30T13:30:00Z",
    decidedBy: "preview-approver-2",
    revokedBy: null,
    revokedReason: null,
    preApprovedTemplate: false,
    templateId: null,
    templateVersion: null,
    revalidationReason: null, version: 1,
  },
  conflictCheckedAt: "2026-11-30T14:00:00Z",
  dryRunResult: null,
  backupRef: null,
  policyViolation: null,
  cancelledReason: null,
  closedReason: null,
  closureNotes: null,
  failureKind: null,
  failureNote: null,
  linkedIncidentIds: [],
  linkedProblemIds: [],
  linkedRequestIds: [],
  deviationFromTemplate: null,
  source: "api",
  externalId: null,
  originSystem: "molecule",
  originInstance: "molecule",
  ownership: "molecule",
  createdBy: "preview-neteng-1",
  createdAt: "2026-11-30T10:30:00Z",
  updatedBy: "preview-approver-2",
  updatedAt: "2026-11-30T13:30:00Z",
  deletedAt: null,
  deletedBy: null,
  steps: [
    {
      id: "preview-step-1",
      position: 1,
      title: "Back up the running config",
      ciId: "preview-switch-01",
      action: "copy running-config backup",
      expectedOutcome: "Backup file exists and is readable",
      state: "pending",
      dryRunSupported: true,
      backupSupported: true,
      lockoutRisk: false,
      detail: "",
    },
    {
      id: "preview-step-2",
      position: 2,
      title: "Apply the authorization set",
      ciId: "preview-switch-01",
      action: "apply aaa authorization commands",
      expectedOutcome: "Authorization set applied without error",
      state: "pending",
      dryRunSupported: true,
      backupSupported: true,
      lockoutRisk: true,
      detail: "",
    },
  ],
  checks: [],
  links: [],
  executionLog: [],
  customFields: {},
};

export const PREVIEW_CHANGES: Change[] = [
  PREVIEW_CHANGE,
  {
    ...PREVIEW_CHANGE,
    id: "preview-chg-2",
    number: "CHG-000002",
    version: 1,
    title: "Emergency: block attacking source at edge firewall (preview)",
    description: "Preview change: emergency block of an active attack source.",
    changeType: "emergency",
    origin: "incident",
    linkedIncidentIds: ["preview-inc-1"],
    links: [
      {
        id: "preview-link-2",
        targetType: "incident",
        targetId: "preview-inc-1",
        linkType: "fixed-by-change",
        createdBy: "preview-neteng-1",
        createdAt: "2026-11-30T15:00:00Z",
      },
    ],
    configurationItemIds: ["preview-edge-fw-01"],
    riskLevel: "critical",
    lifecycleState: "draft",
    approvalState: "not-required",
    executionState: "not-executed",
    verificationState: "not-verified",
    approval: null,
    approvalInstanceId: null,
    approvalPolicy: { type: "single", deciders: ["preview-approver-1"], expiryMinutes: 1440 },
    scheduledStart: null,
    scheduledEnd: null,
    windowTimezone: null,
    conflictCheckedAt: null,
    createdAt: "2026-11-30T15:00:00Z",
    updatedAt: "2026-11-30T15:00:00Z",
  },
  {
    ...PREVIEW_CHANGE,
    id: "preview-chg-3",
    number: "CHG-000003",
    version: 2,
    title: "Rotate device admin passwords from template (preview)",
    description: "Preview change: standard password rotation, template v3.",
    changeType: "standard",
    origin: "standard-template",
    templateId: "preview-tpl-1",
    templateVersion: 3,
    configurationItemIds: ["preview-switch-01", "preview-switch-02"],
    riskLevel: "low",
    lifecycleState: "scheduled",
    approvalState: "approved",
    executionState: "not-executed",
    verificationState: "not-verified",
    approvalPolicy: {
      type: "single",
      deciders: ["preview-approver-1"],
      expiryMinutes: 1440,
      templateId: "preview-tpl-1",
      templateVersion: 3,
      preApprovedBy: "preview-admin",
      approvalPolicyId: null,
    },
    approval: {
      ...PREVIEW_CHANGE.approval!,
      id: "preview-appr-3",
      changeId: "preview-chg-3",
      policyType: "single",
      policy: {
        type: "single",
        deciders: ["preview-approver-1"],
        expiryMinutes: 1440,
        templateId: "preview-tpl-1",
        templateVersion: 3,
        preApprovedBy: "preview-admin",
        approvalPolicyId: null,
      },
      state: "approved",
      currentStep: 0,
      deciders: [],
      decisions: [],
      expiresAt: null,
      decidedBy: "preview-admin",
      preApprovedTemplate: true,
      templateId: "preview-tpl-1",
      templateVersion: 3,
    },
    approvalInstanceId: "preview-appr-3",
    scheduledStart: "2026-12-03T02:00:00Z",
    scheduledEnd: "2026-12-03T02:30:00Z",
    createdAt: "2026-11-30T09:00:00Z",
    updatedAt: "2026-11-30T10:00:00Z",
  },
];

export const PREVIEW_TEMPLATES: ChangeTemplate[] = [
  {
    id: "preview-tpl-1",
    name: "Rotate device admin passwords",
    description:
      "Preview template: standard password rotation for managed network devices.",
    version: 3,
    active: true,
    steps: [
      {
        title: "Generate new passwords per device.",
        dryRunSupported: true,
        backupSupported: true,
      },
      {
        title: "Apply the new password to each device.",
        dryRunSupported: true,
        backupSupported: true,
      },
      {
        title: "Update the secret references.",
        dryRunSupported: true,
        backupSupported: true,
      },
      {
        title: "Verify login with the new password on one device.",
        dryRunSupported: false,
        backupSupported: false,
      },
    ],
    verificationPlan: "Log in to one rotated device with the new password.",
    backoutPlan: "Restore the previous passwords from the secret references.",
    riskLevel: "low",
    allowedWindows: [
      { start: "2026-12-01T02:00:00Z", end: "2026-12-31T04:00:00Z" },
    ],
    allowedCiScope: ["preview-switch-01", "preview-switch-02"],
    approvalPolicyId: null,
    createdBy: "preview-admin",
    createdAt: "2026-11-01T09:00:00Z",
  },
  {
    id: "preview-tpl-2",
    name: "Provision standard access VLAN",
    description:
      "Preview template: provision a standard access VLAN from the tested template.",
    version: 1,
    active: true,
    steps: [
      { title: "Create the VLAN on the distribution switch." },
      { title: "Assign the access ports." },
      {
        title: "Verify end-to-end connectivity from a test host.",
        dryRunSupported: false,
        backupSupported: false,
      },
    ],
    verificationPlan: "Ping the gateway from a host on the new VLAN.",
    backoutPlan: "Remove the VLAN and restore the previous port assignments.",
    riskLevel: "low",
    allowedWindows: [],
    allowedCiScope: [],
    approvalPolicyId: null,
    createdBy: "preview-admin",
    createdAt: "2026-11-10T09:00:00Z",
  },
];

export const PREVIEW_CALENDAR: ChangeCalendarResult = {
  from: "2026-12-01T00:00:00Z",
  to: "2026-12-31T00:00:00Z",
  changes: [PREVIEW_CHANGE, PREVIEW_CHANGES[2]],
  maintenanceWindows: [
    {
      id: "preview-cal-3",
      kind: "maintenance",
      name: "Weekly maintenance window (preview)",
      ciScope: [],
      start: "2026-12-05T02:00:00Z",
      end: "2026-12-05T05:00:00Z",
      timezone: "UTC",
      owner: "preview-admin",
      reason: "Recurring Saturday window",
      active: true,
      createdBy: "preview-admin",
      createdAt: "2026-11-20T09:00:00Z",
    },
  ],
  blackoutPeriods: [],
  freezePeriods: [
    {
      id: "preview-cal-4",
      kind: "freeze",
      name: "Year-end change freeze (preview)",
      ciScope: [],
      start: "2026-12-20T00:00:00Z",
      end: "2027-01-05T00:00:00Z",
      timezone: "UTC",
      owner: "preview-admin",
      reason: "No changes permitted for any CI in scope",
      active: true,
      createdBy: "preview-admin",
      createdAt: "2026-11-20T09:00:00Z",
    },
  ],
  conflicts: [],
};


export const PREVIEW_OUTBOX_STATUS: OutboxStatus = {
  pending: 0,
  dispatched: 0,
  failed: 0,
  deadLetter: 0,
  total: 0,
  oldestPending: null,
  oldestPendingAgeSeconds: null,
  perConsumerPending: {},
  deadLetterDeliveries: 0,
};

function noSession<T>(previewValue: T): ApiResult<T> {
  if (isDesignPreview) return ok(previewValue);
  return fail("SESSION_EXPIRED", SESSION_EXPIRED_MESSAGE);
}

const STEP4_FALLBACK: never = null as unknown as never;

/**
 * ITSM Step 5 bridge surface (Track A). These methods do NOT exist on
 * `MoleculeApi` yet — Track A adds them to `src/shared/ipc.ts` and
 * `src/preload/preload.ts` with the camelCase names below (the mapping
 * from the dotted engine names is documented in `lib/step5.ts`). The
 * cast keeps the renderer typechecking until then; every call first
 * checks the function exists and otherwise returns an honest
 * "not exposed yet" failure — never a faked success, never a crash.
 * Once Track A lands the typed entries, replace the cast with direct
 * `bridge!.<method>` calls and delete this interface.
 */
interface Step5Bridge {
  listEvents(req: {
    sessionId: string;
    module?: string;
    eventType?: string;
    aggregateId?: string;
    actorId?: string;
    from?: string;
    to?: string;
    limit?: number;
    offset?: number;
  }): Promise<ApiResult<unknown>>;
  getEvent(req: { sessionId: string; eventId: string }): Promise<ApiResult<unknown>>;
  listEventSchemas(req: { sessionId: string }): Promise<ApiResult<unknown>>;
  getEventSchema(req: {
    sessionId: string;
    eventType: string;
    version?: number;
  }): Promise<ApiResult<unknown>>;
  retryOutboxEvent(req: {
    sessionId: string;
    eventId: string;
    reason: string;
  }): Promise<ApiResult<unknown>>;
  discardOutboxEvent(req: {
    sessionId: string;
    eventId: string;
    reason: string;
  }): Promise<ApiResult<unknown>>;
  replayOutbox(req: {
    sessionId: string;
    aggregateId?: string;
    eventType?: string;
    from?: string;
    to?: string;
    reason: string;
    limit?: number;
  }): Promise<ApiResult<unknown>>;
  listDlqEntries(req: {
    sessionId: string;
    consumer?: string;
    eventType?: string;
    limit?: number;
    offset?: number;
  }): Promise<ApiResult<unknown>>;
  listEcaRules(req: { sessionId: string }): Promise<ApiResult<unknown>>;
  getEcaRule(req: { sessionId: string; ruleId: string }): Promise<ApiResult<unknown>>;
  createEcaRule(req: {
    sessionId: string;
    id?: string;
    name: string;
    triggerEventType: string;
    condition: unknown;
    actions: unknown[];
  }): Promise<ApiResult<unknown>>;
  updateEcaRule(req: {
    sessionId: string;
    ruleId: string;
    triggerEventType?: string;
    condition?: unknown;
    actions?: unknown[];
  }): Promise<ApiResult<unknown>>;
  enableEcaRule(req: { sessionId: string; ruleId: string }): Promise<ApiResult<unknown>>;
  disableEcaRule(req: { sessionId: string; ruleId: string }): Promise<ApiResult<unknown>>;
  testEcaRule(req: {
    sessionId: string;
    ruleId?: string;
    rule?: unknown;
    eventId: string;
  }): Promise<ApiResult<unknown>>;
  getKafkaStatus(req: { sessionId: string }): Promise<ApiResult<unknown>>;
}

/** Honest failure when the Step 5 bridge method is absent. */
function step5BridgeMissing<T>(method: string): ApiResult<T> {
  return fail(
    "UNKNOWN",
    `The Step 5 engine method "${method}" is not exposed by this build yet — the engine or preload bridge does not include Step 5 (Track A). No data was loaded.`,
  );
}

/** Look up one Step 5 bridge function; null when Track A has not
 *  exposed it (yet) on the preload bridge. */
function step5Fn<K extends keyof Step5Bridge>(
  bridge: MoleculeApi | null,
  name: K,
): Step5Bridge[K] | null {
  if (!bridge) return null;
  const fn = (bridge as unknown as Partial<Step5Bridge>)[name];
  return typeof fn === "function" ? (fn as Step5Bridge[K]) : null;
}

function buildApi(bridge: MoleculeApi | null, isWebBridge = false): RendererApi {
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
    // Self-update #35 (Admin-only; the engine enforces `update:admin`).
    updateCheck: () =>
      authed({ checked: false, available: false, reason: "No session." }, (s) =>
        bridge!.updateCheck({ sessionId: s }),
      ),
    updatePrepare: (req) =>
      authed(
        { available: false, operation: null as unknown as UpdateOperation, currentCommit: "", candidateCommit: "" },
        (s) => bridge!.updatePrepare({ sessionId: s, ...req }),
      ),
    updateStatus: (req) =>
      authed({ operation: null }, (s) => bridge!.updateStatus({ sessionId: s, ...req })),
    updateHealth: (req) =>
      authed(
        { passed: false, layers: [], schemaVersion: 0, appVersion: "" },
        (s) => bridge!.updateHealth({ sessionId: s, ...req }),
      ),
    updateRun: (req) =>
      authed(
        { outcome: "failed", operation: null as unknown as UpdateOperation, detail: "No session." },
        (s) => bridge!.updateRun({ sessionId: s, ...req }),
      ),
    updaterStatus: () =>
      authed<UpdaterStatus>(
        {
          available: false,
          unavailable: true,
          code: "UPDATER_UNAVAILABLE",
          reason: "No session.",
          currentCommit: null,
          publicKeyFingerprint: null,
          baselineUnverified: false,
          approval: null,
        },
        (s) =>
          isWebBridge
            ? invokeUpdaterStatus(s)
            : Promise.resolve(
                ok<UpdaterStatus>({
                  available: false,
                  unavailable: true,
                  code: "NOT_WEB_MODE",
                  reason: "Desktop mode: the built-in supervisor runs updates; no Docker updater sidecar is involved.",
                  currentCommit: null,
                  publicKeyFingerprint: null,
                  baselineUnverified: false,
                  approval: null,
                }),
              ),
      ),
    operatorRecover: (operationId?: string) =>
      authed<OperatorRecoverResult>(
        { recovered: false, unavailable: true, code: "UPDATER_UNAVAILABLE", reason: "No session." },
        (s) =>
          isWebBridge
            ? invokeOperatorRecover(s, operationId)
            : Promise.resolve(
                ok<OperatorRecoverResult>({
                  recovered: false,
                  unavailable: true,
                  code: "NOT_WEB_MODE",
                  reason: "Desktop mode: no Docker updater sidecar recovery is involved.",
                }),
              ),
      ),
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
    changePasswordWithPending: (req) => {
      if (!bridge) {
        return Promise.resolve(fail("AUTH_SERVICE_UNAVAILABLE", UNAVAILABLE));
      }
      if (!req.sessionId) {
        return Promise.resolve(
          fail<ChangePasswordResponse>(
            "SESSION_EXPIRED",
            "No pending password-change session. Please sign in again.",
          ),
        );
      }
      return bridge.changePassword(req).then(noteSessionExpired);
    },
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
        if (res.error.code === "PASSWORD_CHANGE_REQUIRED") passwordChangeRequiredHandler?.();
        // Step 13: auth.me is implemented in the engine, so a
        // failure here is a real session problem, not a missing method.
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
    deleteUser: (username) =>
      authed(null, (s) => bridge!.deleteUser({ sessionId: s, username })),
    adminResetPassword: (req) =>
      authed(null, (s) => bridge!.adminResetPassword({ sessionId: s, ...req })),
    adminResetMfa: (username) =>
      authed(null, (s) => bridge!.adminResetMfa({ sessionId: s, username })),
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
      authed({ id: "", name: req.name, address: req.address, service: "tacacs" as const, enabled: true, secretConfigured: true, createdAt: new Date().toISOString(), updatedAt: new Date().toISOString() }, (s) =>
        bridge!.addTacacsClient({ sessionId: s, ...req }),
      ),
    updateTacacsClient: (req) =>
      authed({ id: req.id, name: req.name ?? "", address: req.address ?? "", service: "tacacs" as const, enabled: req.enabled ?? true, secretConfigured: true, createdAt: "", updatedAt: new Date().toISOString() }, (s) =>
        bridge!.updateTacacsClient({ sessionId: s, ...req }),
      ),
    disableTacacsClient: (id) =>
      authed(null, (s) => bridge!.disableTacacsClient({ sessionId: s, id })),
    rotateTacacsClientSecret: (id, sharedSecret) =>
      authed({ id, secretConfigured: true }, (s) => bridge!.rotateTacacsClientSecret({ sessionId: s, id, sharedSecret })),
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
      authed({ id: "", name: req.name, address: req.address, service: "radius" as const, enabled: true, secretConfigured: true, createdAt: new Date().toISOString(), updatedAt: new Date().toISOString() }, (s) =>
        bridge!.addRadiusClient({ sessionId: s, ...req }),
      ),
    updateRadiusClient: (req) =>
      authed({ id: req.id, name: req.name ?? "", address: req.address ?? "", service: "radius" as const, enabled: req.enabled ?? true, secretConfigured: true, createdAt: "", updatedAt: new Date().toISOString() }, (s) =>
        bridge!.updateRadiusClient({ sessionId: s, ...req }),
      ),
    disableRadiusClient: (id) =>
      authed(null, (s) => bridge!.disableRadiusClient({ sessionId: s, id })),
    rotateRadiusClientSecret: (id, sharedSecret) =>
      authed({ id, secretConfigured: true }, (s) => bridge!.rotateRadiusClientSecret({ sessionId: s, id, sharedSecret })),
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
    acknowledgeSecurityEvent: (id) =>
      authed<import("../../shared/ipc").SecurityEvent>(
        { id, eventType: "", severity: "info", actor: "", detail: "", timestamp: "" },
        (s) => bridge!.acknowledgeSecurityEvent({ sessionId: s, id }),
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
    vaultStatus: (req) => authed<any>(null, (s) => bridge!.vaultStatus({ sessionId: s, ...req })),
    vaultListSecrets: (req) => authed<any>(null, (s) => bridge!.vaultListSecrets({ sessionId: s, ...req })),
    vaultCreateSecret: (req) => authed<any>(null, (s) => bridge!.vaultCreateSecret({ sessionId: s, ...req })),
    vaultRotateSecret: (req) => authed<any>(null, (s) => bridge!.vaultRotateSecret({ sessionId: s, ...req })),
    vaultRevokeSecret: (req) => authed<any>(null, (s) => bridge!.vaultRevokeSecret({ sessionId: s, ...req })),
    vaultDeleteSecret: (req) => authed<any>(null, (s) => bridge!.vaultDeleteSecret({ sessionId: s, ...req })),
    vaultListBindings: (req) => authed<any>(null, (s) => bridge!.vaultListBindings({ sessionId: s, ...req })),
    vaultBind: (req) => authed<any>(null, (s) => bridge!.vaultBind({ sessionId: s, ...req })),
    vaultUnbind: (req) => authed<any>(null, (s) => bridge!.vaultUnbind({ sessionId: s, ...req })),
    vaultTestSecret: (req) => authed<any>(null, (s) => bridge!.vaultTestSecret({ sessionId: s, ...req })),
    vaultKekRotate: (req) => authed<any>(null, (s) => bridge!.vaultKekRotate({ sessionId: s, ...req })),
    vaultDegradedAcknowledge: (req) => authed<any>(null, (s) => bridge!.vaultDegradedAcknowledge({ sessionId: s, ...req })),
    vaultAuditList: (req) => authed<any>(null, (s) => bridge!.vaultAuditList({ sessionId: s, ...req })),
    getSettings: () =>
      authed(PREVIEW_SETTINGS, (s) => bridge!.getSettings({ sessionId: s })),
    setSettings: (settings) =>
      authed(PREVIEW_SETTINGS, (s) =>
        bridge!.setSettings({ sessionId: s, ...settings }),
      ),
    // ----- ITSM Step 2 -----
    listIncidents: (filters) =>
      authed<ListIncidentsResponse>(
        { incidents: [], total: 0, limit: 100, offset: 0 },
        (s) => bridge!.listIncidents({ sessionId: s, ...filters }),
      ),
    getIncident: (number) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.getIncident({ sessionId: s, number }),
      ),
    createIncident: (req) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.createIncident({ sessionId: s, ...req }),
      ),
    updateIncident: (req) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.updateIncident({ sessionId: s, ...req }),
      ),
    transitionIncident: (req) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.transitionIncident({ sessionId: s, ...req }),
      ),
    assignIncident: (req) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.assignIncident({ sessionId: s, ...req }),
      ),
    escalateIncident: (req) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.escalateIncident({ sessionId: s, ...req }),
      ),
    resolveIncident: (req) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.resolveIncident({ sessionId: s, ...req }),
      ),
    closeIncident: (req) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.closeIncident({ sessionId: s, ...req }),
      ),
    reopenIncident: (req) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.reopenIncident({ sessionId: s, ...req }),
      ),
    cancelIncident: (req) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.cancelIncident({ sessionId: s, ...req }),
      ),
    declareMajorIncident: (req) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.declareMajorIncident({ sessionId: s, ...req }),
      ),
    clearMajorIncident: (req) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.clearMajorIncident({ sessionId: s, ...req }),
      ),
    addIncidentComment: (req) =>
      authed<IncidentActivity>(
        { id: "", incidentId: "", incidentNumber: "", kind: "comment", actor: currentSession?.username ?? "", body: req.body, visibility: req.visibility ?? "internal", createdAt: new Date().toISOString() },
        (s) => bridge!.addIncidentComment({ sessionId: s, ...req }),
      ),
    addIncidentWorkNote: (req) =>
      authed<IncidentActivity>(
        { id: "", incidentId: "", incidentNumber: "", kind: "work-note", actor: currentSession?.username ?? "", body: req.body, visibility: "internal", createdAt: new Date().toISOString() },
        (s) => bridge!.addIncidentWorkNote({ sessionId: s, ...req }),
      ),
    addIncidentWatcher: (req) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.addIncidentWatcher({ sessionId: s, ...req }),
      ),
    removeIncidentWatcher: (req) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.removeIncidentWatcher({ sessionId: s, ...req }),
      ),
    addIncidentAttachment: (req) =>
      authed<IncidentAttachment>(
        { id: "", incidentId: "", incidentNumber: "", fileName: req.fileName, sizeBytes: req.sizeBytes ?? 0, contentHash: req.contentHash ?? "", externalRef: req.externalRef, uploadedBy: currentSession?.username ?? "", uploadedAt: new Date().toISOString() },
        (s) => bridge!.addIncidentAttachment({ sessionId: s, ...req }),
      ),
    listIncidentActivities: (number) =>
      authed<IncidentActivity[]>([], (s) =>
        bridge!.listIncidentActivities({ sessionId: s, number }),
      ),
    listIncidentAttachments: (number) =>
      authed<IncidentAttachment[]>([], (s) =>
        bridge!.listIncidentAttachments({ sessionId: s, number }),
      ),
    addIncidentLink: (req) =>
      authed<IncidentLink>(
        { id: "", toIncidentId: req.toIncidentId ?? "", toIncidentNumber: req.toIncidentNumber ?? null, linkType: req.linkType, createdBy: currentSession?.username ?? "", createdAt: new Date().toISOString() },
        (s) => bridge!.addIncidentLink({ sessionId: s, ...req }),
      ),
    removeIncidentLink: (req) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.removeIncidentLink({ sessionId: s, ...req }),
      ),
    setIncidentCustomFieldValue: (req) =>
      authed(PREVIEW_INCIDENT, (s) =>
        bridge!.setIncidentCustomFieldValue({ sessionId: s, ...req }),
      ),
    deleteIncident: (req) =>
      authed({ id: "", number: req.number ?? "", deleted: true }, (s) =>
        bridge!.deleteIncident({ sessionId: s, ...req }),
      ),
    listCustomFieldDefinitions: (includeDeprecated, recordType) =>
      authed<CustomFieldDefinition[]>([], (s) =>
        bridge!.listCustomFieldDefinitions({ sessionId: s, includeDeprecated, recordType }),
      ),
    createCustomFieldDefinition: (req) =>
      authed<CustomFieldDefinition>(
        { id: "", recordType: req.recordType ?? "incident", key: req.key, label: req.label, fieldType: req.fieldType, required: req.required ?? false, options: req.options ?? [], minValue: req.minValue != null ? String(req.minValue) : null, maxValue: req.maxValue != null ? String(req.maxValue) : null, maxLength: req.maxLength ?? null, status: "active", version: 1, createdBy: currentSession?.username ?? "", createdAt: new Date().toISOString(), updatedAt: new Date().toISOString() },
        (s) => bridge!.createCustomFieldDefinition({ sessionId: s, ...req }),
      ),
    updateCustomFieldDefinition: (req) =>
      authed<CustomFieldDefinition>(
        { id: req.id, recordType: "incident", key: "", label: req.label ?? "", fieldType: "text", required: req.required ?? false, options: req.options ?? [], minValue: req.minValue != null ? String(req.minValue) : null, maxValue: req.maxValue != null ? String(req.maxValue) : null, maxLength: req.maxLength ?? null, status: "active", version: 1, createdBy: "", createdAt: "", updatedAt: new Date().toISOString() },
        (s) => bridge!.updateCustomFieldDefinition({ sessionId: s, ...req }),
      ),
    deprecateCustomFieldDefinition: (id) =>
      authed<CustomFieldDefinition>(
        { id, recordType: "incident", key: "", label: "", fieldType: "text", required: false, options: [], minValue: null, maxValue: null, maxLength: null, status: "deprecated", version: 1, createdBy: "", createdAt: "", updatedAt: new Date().toISOString() },
        (s) => bridge!.deprecateCustomFieldDefinition({ sessionId: s, id }),
      ),
    migrateCustomFieldValues: (id) =>
      authed<CustomFieldMigrationReport>(
        { definitionId: id, key: "", definitionVersion: 1, checked: 0, valid: 0, invalid: [], retiredOptions: [], note: "Design preview — no values checked." },
        (s) => bridge!.migrateCustomFieldValues({ sessionId: s, id }),
      ),
    getOutboxStatus: () =>
      authed(PREVIEW_OUTBOX_STATUS, (s) => bridge!.getOutboxStatus({ sessionId: s })),
    listOutboxEvents: (status) =>
      authed<OutboxEvent[]>([], (s) =>
        bridge!.listOutboxEvents({ sessionId: s, status }),
      ),
    dispatchOutbox: (limit) =>
      authed<OutboxDispatchResult>(
        { dispatched: [], dispatchedCount: 0, deadLettered: [], remainingPending: 0, consumers: [], perConsumer: {}, note: "Design preview — nothing dispatched." },
        (s) => bridge!.dispatchOutbox({ sessionId: s, limit }),
      ),
    // ----- ITSM Step 5 -----
    listEvents: (filters) =>
      authed<EventListResult>(
        { events: [], total: 0, totalKnown: true, limit: 25, offset: 0 },
        async (s) => {
          const fn = step5Fn(bridge, "listEvents");
          if (!fn) return step5BridgeMissing("events.list");
          const res = await fn({ sessionId: s, ...filters });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(normalizeEventList(res.data));
        },
      ),
    getEvent: (eventId) =>
      authed<Step5Event>(
        {
          eventId,
          eventType: "",
          eventVersion: null,
          schemaId: null,
          occurredAt: "",
          producer: "",
          source: "",
          workspace: "",
          entityType: "",
          entityId: "",
          aggregateId: "",
          actorType: "",
          actorId: "",
          actorRoles: [],
          correlationId: null,
          causationId: null,
          aggregateSequence: null,
          payload: {},
          status: null,
          attempts: null,
          raw: {},
        },
        async (s) => {
          const fn = step5Fn(bridge, "getEvent");
          if (!fn) return step5BridgeMissing("events.get");
          const res = await fn({ sessionId: s, eventId });
          if (!res.ok) return fail(res.error.code, res.error.message);
          const event = normalizeSingleEvent(res.data);
          if (!event) {
            return fail("UNKNOWN", "The engine returned an event the UI could not read (missing event id or type).");
          }
          return ok(event);
        },
      ),
    listEventSchemas: () =>
      authed<EventSchemaEntry[]>([], async (s) => {
        const fn = step5Fn(bridge, "listEventSchemas");
        if (!fn) return step5BridgeMissing("events.schema.list");
        const res = await fn({ sessionId: s });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(normalizeEventSchemaList(res.data));
      }),
    getEventSchema: (eventType, version) =>
      authed<EventSchemaEntry>(
        { eventType, version: version ?? null, schemaId: "", compatibility: null },
        async (s) => {
          const fn = step5Fn(bridge, "getEventSchema");
          if (!fn) return step5BridgeMissing("events.schema.get");
          const res = await fn({ sessionId: s, eventType, version });
          if (!res.ok) return fail(res.error.code, res.error.message);
          const schema = normalizeEventSchema(res.data);
          if (!schema) {
            return fail("UNKNOWN", "The engine returned a schema entry the UI could not read.");
          }
          return ok(schema);
        },
      ),
    listOutboxEventsExtended: (filters) =>
      authed<OutboxEvent[]>([], (s) =>
        // The preload wrapper spreads the request object, so the
        // extended Step 5 filters (eventType, offset) flow through
        // to `itsm.outbox.list` even though the Step 2 type lists
        // only status/limit.
        bridge!.listOutboxEvents({
          sessionId: s,
          status: filters?.status,
          limit: filters?.limit,
          ...(filters?.eventType ? { eventType: filters.eventType } : {}),
          ...(filters?.offset !== undefined ? { offset: filters.offset } : {}),
        } as Parameters<MoleculeApi["listOutboxEvents"]>[0]),
      ),
    retryOutboxEvent: (eventId, reason) =>
      authed<OutboxActionResult>(
        { eventId, status: "pending", note: "Design preview — nothing retried.", raw: {} },
        async (s) => {
          const fn = step5Fn(bridge, "retryOutboxEvent");
          if (!fn) return step5BridgeMissing("itsm.outbox.retry");
          const res = await fn({ sessionId: s, eventId, reason });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(normalizeOutboxActionResult(res.data));
        },
      ),
    discardOutboxEvent: (eventId, reason) =>
      authed<OutboxActionResult>(
        { eventId, status: "dead_letter", note: "Design preview — nothing discarded.", raw: {} },
        async (s) => {
          const fn = step5Fn(bridge, "discardOutboxEvent");
          if (!fn) return step5BridgeMissing("itsm.outbox.discard");
          const res = await fn({ sessionId: s, eventId, reason });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(normalizeOutboxActionResult(res.data));
        },
      ),
    replayOutbox: (req) =>
      authed<ReplayResult>(
        { replayedCount: 0, raw: {} },
        async (s) => {
          const fn = step5Fn(bridge, "replayOutbox");
          if (!fn) return step5BridgeMissing("itsm.outbox.replay");
          const res = await fn({ sessionId: s, ...req });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(normalizeReplayResult(res.data));
        },
      ),
    listDlqEntries: (filters) =>
      authed<DlqListResult>(
        { entries: [], total: 0 },
        async (s) => {
          const fn = step5Fn(bridge, "listDlqEntries");
          if (!fn) return step5BridgeMissing("events.dlq.list");
          const res = await fn({ sessionId: s, ...filters });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(normalizeDlqList(res.data));
        },
      ),
    listEcaRules: () =>
      authed<EcaRule[]>([], async (s) => {
        const fn = step5Fn(bridge, "listEcaRules");
        if (!fn) return step5BridgeMissing("events.rules.list");
        const res = await fn({ sessionId: s });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(normalizeEcaRuleList(res.data));
      }),
    getEcaRule: (id) =>
      authed<EcaRule>(
        { id, name: "", version: null, triggerEventType: "", condition: null, actions: [], enabled: false, createdBy: "", createdAt: "", updatedAt: null, recentRuns: [], raw: {} },
        async (s) => {
          const fn = step5Fn(bridge, "getEcaRule");
          if (!fn) return step5BridgeMissing("events.rules.get");
          // Engine takes `ruleId`, not `id` (Track A, events.rs).
          const res = await fn({ sessionId: s, ruleId: id });
          if (!res.ok) return fail(res.error.code, res.error.message);
          const rule = normalizeEcaRule(res.data);
          if (!rule) {
            return fail("UNKNOWN", "The engine returned a rule the UI could not read (missing id or name).");
          }
          return ok(rule);
        },
      ),
    createEcaRule: (req) =>
      authed<EcaRule>(
        { id: "preview-rule-1", name: req.name, version: 1, triggerEventType: req.triggerEventType, condition: req.condition, actions: [], enabled: true, createdBy: currentSession?.username ?? "", createdAt: new Date().toISOString(), updatedAt: null, recentRuns: [], raw: {} },
        async (s) => {
          const fn = step5Fn(bridge, "createEcaRule");
          if (!fn) return step5BridgeMissing("events.rules.create");
          const res = await fn({ sessionId: s, ...req });
          if (!res.ok) return fail(res.error.code, res.error.message);
          const rule = normalizeEcaRule(res.data);
          if (!rule) {
            return fail("UNKNOWN", "The engine returned a rule the UI could not read (missing id or name).");
          }
          return ok(rule);
        },
      ),
    updateEcaRule: (req) =>
      authed<EcaRule>(
        { id: req.id, name: "", version: null, triggerEventType: req.triggerEventType ?? "", condition: req.condition ?? null, actions: [], enabled: false, createdBy: "", createdAt: "", updatedAt: null, recentRuns: [], raw: {} },
        async (s) => {
          const fn = step5Fn(bridge, "updateEcaRule");
          if (!fn) return step5BridgeMissing("events.rules.update");
          // Engine takes `ruleId`, bumps the version itself (no
          // optimistic-concurrency version param), and does not
          // rename rules on update (Track A, events.rs).
          const res = await fn({
            sessionId: s,
            ruleId: req.id,
            triggerEventType: req.triggerEventType,
            condition: req.condition,
            actions: req.actions,
          });
          if (!res.ok) return fail(res.error.code, res.error.message);
          const rule = normalizeEcaRule(res.data);
          if (!rule) {
            return fail("UNKNOWN", "The engine returned a rule the UI could not read (missing id or name).");
          }
          return ok(rule);
        },
      ),
    enableEcaRule: (id) =>
      authed<EcaRule>(
        { id, name: "", version: null, triggerEventType: "", condition: null, actions: [], enabled: true, createdBy: "", createdAt: "", updatedAt: null, recentRuns: [], raw: {} },
        async (s) => {
          const fn = step5Fn(bridge, "enableEcaRule");
          if (!fn) return step5BridgeMissing("events.rules.enable");
          const res = await fn({ sessionId: s, ruleId: id });
          if (!res.ok) return fail(res.error.code, res.error.message);
          const rule = normalizeEcaRule(res.data);
          if (!rule) {
            return fail("UNKNOWN", "The engine returned a rule the UI could not read (missing id or name).");
          }
          return ok(rule);
        },
      ),
    disableEcaRule: (id) =>
      authed<EcaRule>(
        { id, name: "", version: null, triggerEventType: "", condition: null, actions: [], enabled: false, createdBy: "", createdAt: "", updatedAt: null, recentRuns: [], raw: {} },
        async (s) => {
          const fn = step5Fn(bridge, "disableEcaRule");
          if (!fn) return step5BridgeMissing("events.rules.disable");
          const res = await fn({ sessionId: s, ruleId: id });
          if (!res.ok) return fail(res.error.code, res.error.message);
          const rule = normalizeEcaRule(res.data);
          if (!rule) {
            return fail("UNKNOWN", "The engine returned a rule the UI could not read (missing id or name).");
          }
          return ok(rule);
        },
      ),
    testEcaRule: (req) =>
      authed<EcaTestResult>(
        { matched: null, actionsWouldFire: [], conditionResult: null, note: null, raw: {} },
        async (s) => {
          const fn = step5Fn(bridge, "testEcaRule");
          if (!fn) return step5BridgeMissing("events.rules.test");
          const res = await fn({ sessionId: s, ...req });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(normalizeEcaTestResult(res.data));
        },
      ),
    getKafkaStatus: () =>
      authed<KafkaStatus>(
        { state: "not-configured", broker: null, tls: null, saslMechanism: null, lastError: null, raw: {} },
        async (s) => {
          const fn = step5Fn(bridge, "getKafkaStatus");
          if (!fn) return step5BridgeMissing("events.kafka.status");
          const res = await fn({ sessionId: s });
          if (!res.ok) return fail(res.error.code, res.error.message);
          const status = normalizeKafkaStatus(res.data);
          if (!status) {
            return fail("UNKNOWN", "The engine returned a Kafka status the UI could not read.");
          }
          return ok(status);
        },
      ),
    // ----- ITSM Step 6: global search -----
    searchQuery: (req) =>
      authed<SearchQueryResponse>(
        { results: [], total: 0, lag: 0, provider: "fts5", degraded: false },
        async (s) => {
          const res = await bridge!.searchQuery({ sessionId: s, ...req });
          if (!res.ok) return fail(res.error.code, res.error.message);
          const normalized = normalizeSearchResponse(res.data);
          if (!normalized) {
            return fail("UNKNOWN", "The engine returned a search result the UI could not read.");
          }
          return ok(normalized);
        },
      ),
    getSearchStatus: () =>
      authed<SearchStatus>(
        {
          provider: "fts5",
          elasticsearch: {
            state: "not-configured",
            note: "Elasticsearch is not configured — search runs on SQLite FTS5 only.",
            model: null,
            baseUrl: null,
            indexName: "molecule_itsm_v1",
            apiKeyConfigured: false,
            lastIndexedEventId: null,
            pendingDocuments: 0,
            lastError: null,
            lastProbeAt: null,
            consecutiveFailures: 0,
            counts: null,
            schemaVersion: 1,
            pinnedVersion: "9.5.7",
            bundlingGate: "Model B cannot ship until licence sign-off + OpenSearch evaluation (OPEN-11-1).",
          },
          counts: {
            incident: 0,
            change: 0,
            problem: 0,
            request: 0,
            cmdb: 0,
            knowledge: 0,
            audit: 0,
            user: 0,
            device: 0,
            secret: 0,
            role: 0,
          },
          lastIndexedEventId: null,
          pendingEvents: 0,
          lag: 0,
          integrity: "unknown",
          schemaVersion: null,
          mappingVersions: {},
        },
        async (s) => {
          const res = await bridge!.getSearchStatus({ sessionId: s });
          if (!res.ok) return fail(res.error.code, res.error.message);
          const normalized = normalizeSearchStatus(res.data);
          if (!normalized) {
            return fail("UNKNOWN", "The engine returned a search status the UI could not read.");
          }
          return ok(normalized);
        },
      ),
    reindexSearch: (recordType) => {
      // No honest preview success exists: in design preview there is
      // no index to rebuild, so refuse instead of reporting 0 indexed.
      if (isDesignPreview) {
        return Promise.resolve(
          fail<SearchReindexResult>(
            "NOT_CONFIGURED",
            "Search administration is not available in design preview — there is no search index to rebuild.",
          ),
        );
      }
      if (!bridge || !currentSession) {
        return Promise.resolve(
          noSession<SearchReindexResult>({ recordType: recordType ?? null, indexed: null, durationMs: null }),
        );
      }
      return bridge
        .reindexSearch({ sessionId: currentSession.sessionId, recordType })
        .then((res) => {
          if (!res.ok) return fail<SearchReindexResult>(res.error.code, res.error.message);
          const normalized = normalizeSearchReindex(res.data);
          if (!normalized) {
            return fail<SearchReindexResult>("UNKNOWN", "The engine returned a reindex result the UI could not read.");
          }
          return ok(normalized);
        })
        .then(noteSessionExpired);
    },
    reconcileSearch: () => {
      if (isDesignPreview) {
        return Promise.resolve(
          fail<SearchReconcileResult>(
            "NOT_CONFIGURED",
            "Search administration is not available in design preview — there is no search index to reconcile.",
          ),
        );
      }
      if (!bridge || !currentSession) {
        return Promise.resolve(
          noSession<SearchReconcileResult>({ checked: 0, missing: 0, stale: 0, removed: 0, drift: 0 }),
        );
      }
      return bridge
        .reconcileSearch({ sessionId: currentSession.sessionId })
        .then((res) => {
          if (!res.ok) return fail<SearchReconcileResult>(res.error.code, res.error.message);
          const normalized = normalizeSearchReconcile(res.data);
          if (!normalized) {
            return fail<SearchReconcileResult>("UNKNOWN", "The engine returned a reconciliation result the UI could not read.");
          }
          return ok(normalized);
        })
        .then(noteSessionExpired);
    },
    listSearchMappings: () =>
      authed<SearchMapping[]>(
        [],
        async (s) => {
          const res = await bridge!.listSearchMappings({ sessionId: s });
          if (!res.ok) return fail(res.error.code, res.error.message);
          if (!Array.isArray(res.data)) {
            return fail("UNKNOWN", "The engine returned search mappings the UI could not read.");
          }
          return ok(
            res.data
              .map(normalizeSearchMapping)
              .filter((m): m is SearchMapping => m !== null),
          );
        },
      ),
    // ----- ITSM Step 11: Elasticsearch provider -----
    configureElasticsearch: (req) => {
      if (isDesignPreview) {
        return Promise.resolve(
          fail<EsConfig>(
            "NOT_CONFIGURED",
            "Elasticsearch configuration is not available in design preview — there is no cluster to configure.",
          ),
        );
      }
      if (!bridge || !currentSession) {
        return Promise.resolve(
          noSession<EsConfig>({ enabled: false, model: "b", baseUrl: "", apiKeySecretId: null, indexName: "molecule_itsm_v1" }),
        );
      }
      return bridge
        .configureElasticsearch({ sessionId: currentSession.sessionId, ...req })
        .then((res) => {
          if (!res.ok) return fail<EsConfig>(res.error.code, res.error.message);
          const normalized = normalizeEsConfig(res.data);
          if (!normalized) {
            return fail<EsConfig>("UNKNOWN", "The engine returned an Elasticsearch configuration the UI could not read.");
          }
          return ok(normalized);
        })
        .then(noteSessionExpired);
    },
    getElasticsearchConfig: () =>
      authed<EsConfig>(
        { enabled: false, model: "b", baseUrl: "", apiKeySecretId: null, indexName: "molecule_itsm_v1" },
        async (s) => {
          const res = await bridge!.getElasticsearchConfig({ sessionId: s });
          if (!res.ok) return fail(res.error.code, res.error.message);
          const normalized = normalizeEsConfig(res.data);
          if (!normalized) {
            return fail("UNKNOWN", "The engine returned an Elasticsearch configuration the UI could not read.");
          }
          return ok(normalized);
        },
      ),
    disableElasticsearch: () => {
      if (isDesignPreview) {
        return Promise.resolve(
          fail<EsConfig>(
            "NOT_CONFIGURED",
            "Elasticsearch is not available in design preview — there is nothing to disable.",
          ),
        );
      }
      if (!bridge || !currentSession) {
        return Promise.resolve(
          noSession<EsConfig>({ enabled: false, model: "b", baseUrl: "", apiKeySecretId: null, indexName: "molecule_itsm_v1" }),
        );
      }
      return bridge
        .disableElasticsearch({ sessionId: currentSession.sessionId })
        .then((res) => {
          if (!res.ok) return fail<EsConfig>(res.error.code, res.error.message);
          const normalized = normalizeEsConfig(res.data);
          if (!normalized) {
            return fail<EsConfig>("UNKNOWN", "The engine returned an Elasticsearch configuration the UI could not read.");
          }
          return ok(normalized);
        })
        .then(noteSessionExpired);
    },
    probeElasticsearch: () =>
      authed<SearchElasticsearchState>(
        {
          state: "not-configured",
          note: "Elasticsearch is not configured — search runs on SQLite FTS5 only.",
          model: null,
          baseUrl: null,
          indexName: "molecule_itsm_v1",
          apiKeyConfigured: false,
          lastIndexedEventId: null,
          pendingDocuments: 0,
          lastError: null,
          lastProbeAt: null,
          consecutiveFailures: 0,
          counts: null,
          schemaVersion: 1,
          pinnedVersion: "9.5.7",
          bundlingGate: "Model B cannot ship until licence sign-off + OpenSearch evaluation (OPEN-11-1).",
        },
        async (s) => {
          const res = await bridge!.probeElasticsearch({ sessionId: s });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(normalizeSearchElasticsearch(res.data));
        },
      ),
    rebuildElasticsearch: (recordType) => {
      if (isDesignPreview) {
        return Promise.resolve(
          fail<EsRebuildResult>(
            "NOT_CONFIGURED",
            "Elasticsearch rebuild is not available in design preview — there is no cluster to rebuild.",
          ),
        );
      }
      if (!bridge || !currentSession) {
        return Promise.resolve(
          noSession<EsRebuildResult>({ recordType: recordType ?? null, indexed: 0, skipped: 0, total: 0, durationMs: 0, status: "", drift: 0 }),
        );
      }
      return bridge
        .rebuildElasticsearch({ sessionId: currentSession.sessionId, recordType })
        .then((res) => {
          if (!res.ok) return fail<EsRebuildResult>(res.error.code, res.error.message);
          const normalized = normalizeEsRebuild(res.data);
          if (!normalized) {
            return fail<EsRebuildResult>("UNKNOWN", "The engine returned an Elasticsearch rebuild result the UI could not read.");
          }
          return ok(normalized);
        })
        .then(noteSessionExpired);
    },
    reconcileElasticsearch: () => {
      if (isDesignPreview) {
        return Promise.resolve(
          fail<EsReconcileResult>(
            "NOT_CONFIGURED",
            "Elasticsearch reconciliation is not available in design preview — there is no cluster to reconcile.",
          ),
        );
      }
      if (!bridge || !currentSession) {
        return Promise.resolve(
          noSession<EsReconcileResult>({ checked: 0, missing: 0, stale: 0, removed: 0, drift: 0 }),
        );
      }
      return bridge
        .reconcileElasticsearch({ sessionId: currentSession.sessionId })
        .then((res) => {
          if (!res.ok) return fail<EsReconcileResult>(res.error.code, res.error.message);
          const normalized = normalizeEsReconcile(res.data);
          if (!normalized) {
            return fail<EsReconcileResult>("UNKNOWN", "The engine returned an Elasticsearch reconciliation result the UI could not read.");
          }
          return ok(normalized);
        })
        .then(noteSessionExpired);
    },
    // ----- ITSM Step 7: adapter framework (pass-throughs; the engine
    // returns camelCase shapes verified by the Step 7 stdio tests). -----
    listAdapters: () =>
      authed<IntegrationAdapter[]>([], async (s) => {
        const res = await bridge!.listAdapters({ sessionId: s });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.adapters);
      }),
    getAdapterProfile: (adapterKey) =>
      authed<IntegrationAdapterProfile>(null as unknown as IntegrationAdapterProfile, async (s) => {
        const res = await bridge!.getAdapterProfile({ sessionId: s, adapterKey });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    getAdapterDefaultMapping: (adapterKey, aggregate) =>
      authed<IntegrationDefaultMapping>(null as unknown as IntegrationDefaultMapping, async (s) => {
        const res = await bridge!.getAdapterDefaultMapping({ sessionId: s, adapterKey, aggregate });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    createIntegrationInstance: (req) =>
      authed<IntegrationInstance>(null as unknown as IntegrationInstance, async (s) => {
        const res = await bridge!.createIntegrationInstance({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listIntegrationInstances: (includeDeleted) =>
      authed<IntegrationInstance[]>([], async (s) => {
        const res = await bridge!.listIntegrationInstances({ sessionId: s, includeDeleted });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.instances);
      }),
    getIntegrationInstance: (instanceId) =>
      authed<IntegrationInstance>(null as unknown as IntegrationInstance, async (s) => {
        const res = await bridge!.getIntegrationInstance({ sessionId: s, instanceId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    updateIntegrationInstance: (req) =>
      authed<IntegrationInstance>(null as unknown as IntegrationInstance, async (s) => {
        const res = await bridge!.updateIntegrationInstance({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    deleteIntegrationInstance: (instanceId) =>
      authed<{ deleted: boolean; instanceId: string }>({ deleted: false, instanceId }, async (s) => {
        const res = await bridge!.deleteIntegrationInstance({ sessionId: s, instanceId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    testIntegrationConnection: (instanceId, testPath) =>
      authed<IntegrationConnectionTest>(
        { outcome: "failed", reachable: false, authOk: false, versionOk: false, versionReported: null, latencyMs: 0 },
        async (s) => {
          const res = await bridge!.testIntegrationConnection({ sessionId: s, instanceId, testPath });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(res.data);
        },
      ),
    listCapabilities: (instanceId) =>
      authed<IntegrationCapability[]>([], async (s) => {
        const res = await bridge!.listCapabilities({ sessionId: s, instanceId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.capabilities);
      }),
    discoverCapabilities: (instanceId) =>
      authed<IntegrationCapability[]>([], async (s) => {
        const res = await bridge!.discoverCapabilities({ sessionId: s, instanceId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.capabilities);
      }),
    createMapping: (instanceId, definition) =>
      authed<IntegrationMapping>(null as unknown as IntegrationMapping, async (s) => {
        const res = await bridge!.createMapping({ sessionId: s, instanceId, definition });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listMappings: (instanceId, aggregate) =>
      authed<IntegrationMapping[]>([], async (s) => {
        const res = await bridge!.listMappings({ sessionId: s, instanceId, aggregate });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.mappings);
      }),
    getMapping: (mappingId) =>
      authed<IntegrationMapping>(null as unknown as IntegrationMapping, async (s) => {
        const res = await bridge!.getMapping({ sessionId: s, mappingId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    activateMapping: (mappingId, reason) =>
      authed<IntegrationMapping>(null as unknown as IntegrationMapping, async (s) => {
        const res = await bridge!.activateMapping({ sessionId: s, mappingId, reason });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    validateMapping: (instanceId, definition) =>
      authed<{ valid: boolean; errors: string[] }>({ valid: false, errors: ["Validation did not run."] }, async (s) => {
        const res = await bridge!.validateMapping({ sessionId: s, instanceId, definition });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    runSync: (instanceId, aggregate) =>
      authed<IntegrationSyncRunResult>(
        { runId: "", instanceId, status: "failed", counts: { imported: 0, updated: 0, skipped: 0, conflicts: 0, needsReview: 0, blocked: 0, rejected: 0, quarantinedFields: 0 } },
        async (s) => {
          const res = await bridge!.runSync({ sessionId: s, instanceId, aggregate });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(res.data);
        },
      ),
    listSyncRuns: (instanceId, limit, offset) =>
      authed<IntegrationSyncRun[]>([], async (s) => {
        const res = await bridge!.listSyncRuns({ sessionId: s, instanceId, limit, offset });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.runs);
      }),
    getSyncRun: (runId) =>
      authed<IntegrationSyncRun>(null as unknown as IntegrationSyncRun, async (s) => {
        const res = await bridge!.getSyncRun({ sessionId: s, runId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listReviews: (instanceId, status, limit, offset) =>
      authed<IntegrationReviewItem[]>([], async (s) => {
        const res = await bridge!.listReviews({ sessionId: s, instanceId, status, limit, offset });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.reviews);
      }),
    resolveReview: (reviewId, resolution, reason, value) =>
      authed<IntegrationReviewItem>(null as unknown as IntegrationReviewItem, async (s) => {
        const res = await bridge!.resolveReview({ sessionId: s, reviewId, resolution, reason, value });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listCorrelations: (instanceId, recordType, limit, offset) =>
      authed<IntegrationCorrelation[]>([], async (s) => {
        const res = await bridge!.listCorrelations({ sessionId: s, instanceId, recordType, limit, offset });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.correlations);
      }),
    linkCorrelation: (instanceId, recordType, moleculeId, externalId, externalUrl) =>
      authed<IntegrationCorrelation>(null as unknown as IntegrationCorrelation, async (s) => {
        const res = await bridge!.linkCorrelation({ sessionId: s, instanceId, recordType, moleculeId, externalId, externalUrl });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    getSnapshot: (snapshotId) =>
      authed<IntegrationSnapshot>(null as unknown as IntegrationSnapshot, async (s) => {
        const res = await bridge!.getSnapshot({ sessionId: s, snapshotId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    importOpenApi: (instanceId, document, selectedEndpoints, allowWrite, allowDelete, pagination, rateLimit) =>
      authed<IntegrationGenericDefinition>(null as unknown as IntegrationGenericDefinition, async (s) => {
        const res = await bridge!.importOpenApi({ sessionId: s, instanceId, document, selectedEndpoints, allowWrite, allowDelete, pagination, rateLimit });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listGenericDefinitions: (instanceId) =>
      authed<IntegrationGenericDefinition[]>([], async (s) => {
        const res = await bridge!.listGenericDefinitions({ sessionId: s, instanceId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.definitions);
      }),
    getGenericDefinition: (definitionId) =>
      authed<IntegrationGenericDefinition>(null as unknown as IntegrationGenericDefinition, async (s) => {
        const res = await bridge!.getGenericDefinition({ sessionId: s, definitionId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    testGenericConnection: (definitionId, operationId, activate) =>
      authed<IntegrationConnectionTest>(
        { outcome: "failed", reachable: false, authOk: false, versionOk: false, versionReported: null, latencyMs: 0 },
        async (s) => {
          const res = await bridge!.testGenericConnection({ sessionId: s, definitionId, operationId, activate });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(res.data);
        },
      ),
    dryRunGeneric: (definitionId, operationId, sampleResponse) =>
      authed<IntegrationDryRun>(
        { definitionId, operationId, request: { method: "", url: "", headers: [], body: null }, wouldProduce: {}, note: "Dry run did not run." },
        async (s) => {
          const res = await bridge!.dryRunGeneric({ sessionId: s, definitionId, operationId, sampleResponse });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(res.data);
        },
      ),
    listIntegrationHealth: () =>
      authed<IntegrationHealth[]>([], async (s) => {
        const res = await bridge!.listIntegrationHealth({ sessionId: s });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.health);
      }),
    // ----- ITSM Step 9: decision-intelligence foundation
    // (pass-throughs; the engine returns camelCase shapes verified
    // by the Step 9 stdio tests). -----
    getIntelStatus: () =>
      authed<IntelStatus>(
        {
          featureExtractorVersion: 0,
          harnessVersion: "unknown",
          providers: [],
          useCases: [],
          counts: { decisionsByState: {}, models: 0, datasets: 0, datasetRows: 0, evaluations: 0, feedback: 0, prototypeCheckpoints: 0, prototypeRuns: 0, comparisons: 0, calibrations: 0, gateVerdicts: 0 },
          cloudInference: { allowed: false, activeProviders: [], note: "Cloud inference is not configured." },
          autoAcceptance: { enabledUseCases: [], note: "Every decision requires human review." },
        },
        async (s) => {
          const res = await bridge!.getIntelStatus({ sessionId: s });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(res.data);
        },
      ),
    listIntelProviders: () =>
      authed<IntelProvider[]>([], async (s) => {
        const res = await bridge!.listIntelProviders({ sessionId: s });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.providers);
      }),
    getIntelProviderHealth: (providerId) =>
      authed<{ providerId: string; health: string; reason: string; status: string; version: string }>(
        { providerId, health: "unknown", reason: "Provider health could not be read.", status: "not-configured", version: "" },
        async (s) => {
          const res = await bridge!.getIntelProviderHealth({ sessionId: s, providerId });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(res.data);
        },
      ),
    extractIntelFeatures: (recordType, recordId) =>
      authed<IntelFeatures>(null as unknown as IntelFeatures, async (s) => {
        const res = await bridge!.extractIntelFeatures({ sessionId: s, recordType, recordId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    requestIntelDecision: (req) =>
      authed<IntelDecision>(null as unknown as IntelDecision, async (s) => {
        const res = await bridge!.requestIntelDecision({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listIntelDecisions: (filters) =>
      authed<IntelDecision[]>([], async (s) => {
        const res = await bridge!.listIntelDecisions({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.decisions);
      }),
    getIntelDecision: (decisionId) =>
      authed<IntelDecision>(null as unknown as IntelDecision, async (s) => {
        const res = await bridge!.getIntelDecision({ sessionId: s, decisionId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    recordIntelFeedback: (req) =>
      authed<IntelDecision>(null as unknown as IntelDecision, async (s) => {
        const res = await bridge!.recordIntelFeedback({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listIntelFeedback: (filters) =>
      authed<IntelFeedback[]>([], async (s) => {
        const res = await bridge!.listIntelFeedback({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.feedback);
      }),
    listIntelModels: (filters) =>
      authed<IntelModel[]>([], async (s) => {
        const res = await bridge!.listIntelModels({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.models);
      }),
    getIntelModel: (modelId, version) =>
      authed<IntelModel>(null as unknown as IntelModel, async (s) => {
        const res = await bridge!.getIntelModel({ sessionId: s, modelId, version });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    registerIntelModel: (req) =>
      authed<IntelModel>(null as unknown as IntelModel, async (s) => {
        const res = await bridge!.registerIntelModel({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    approveIntelModel: (modelId, version, evaluationId, conditions) =>
      authed<IntelModel>(null as unknown as IntelModel, async (s) => {
        const res = await bridge!.approveIntelModel({ sessionId: s, modelId, version, evaluationId, conditions });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    activateIntelModel: (modelId, version) =>
      authed<IntelModel>(null as unknown as IntelModel, async (s) => {
        const res = await bridge!.activateIntelModel({ sessionId: s, modelId, version });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    deprecateIntelModel: (modelId, version, reason) =>
      authed<IntelModel>(null as unknown as IntelModel, async (s) => {
        const res = await bridge!.deprecateIntelModel({ sessionId: s, modelId, version, reason });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    quarantineIntelModel: (modelId, version, reason) =>
      authed<IntelModel>(null as unknown as IntelModel, async (s) => {
        const res = await bridge!.quarantineIntelModel({ sessionId: s, modelId, version, reason });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    rollbackIntelModel: (modelId, version, reason) =>
      authed<IntelModel>(null as unknown as IntelModel, async (s) => {
        const res = await bridge!.rollbackIntelModel({ sessionId: s, modelId, version, reason });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    createIntelDataset: (req) =>
      authed<IntelDataset>(null as unknown as IntelDataset, async (s) => {
        const res = await bridge!.createIntelDataset({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listIntelDatasets: (filters) =>
      authed<IntelDataset[]>([], async (s) => {
        const res = await bridge!.listIntelDatasets({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.datasets);
      }),
    getIntelDataset: (datasetId) =>
      authed<IntelDataset>(null as unknown as IntelDataset, async (s) => {
        const res = await bridge!.getIntelDataset({ sessionId: s, datasetId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    addIntelDatasetRow: (datasetId, recordType, recordId, label, source) =>
      authed<{ datasetId: string; rowCount: number; rowId: string }>({ datasetId, rowCount: 0, rowId: "" }, async (s) => {
        const res = await bridge!.addIntelDatasetRow({ sessionId: s, datasetId, recordType, recordId, label, source });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    quarantineIntelDataset: (datasetId, reason) =>
      authed<IntelDataset>(null as unknown as IntelDataset, async (s) => {
        const res = await bridge!.quarantineIntelDataset({ sessionId: s, datasetId, reason });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    unquarantineIntelDataset: (datasetId, reason) =>
      authed<IntelDataset>(null as unknown as IntelDataset, async (s) => {
        const res = await bridge!.unquarantineIntelDataset({ sessionId: s, datasetId, reason });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    runIntelEvaluation: (req) =>
      authed<IntelEvaluation>(null as unknown as IntelEvaluation, async (s) => {
        const res = await bridge!.runIntelEvaluation({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    // ----- ITSM Step 10: Laya prototype (evaluation-only)
    getIntelPrototypeStatus: () =>
      authed<IntelPrototypeStatus>(null as unknown as IntelPrototypeStatus, async (s) => {
        const res = await bridge!.getIntelPrototypeStatus({ sessionId: s });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listIntelPrototypeCheckpoints: () =>
      authed<IntelPrototypeCheckpoint[]>([], async (s) => {
        const res = await bridge!.listIntelPrototypeCheckpoints({ sessionId: s });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.checkpoints);
      }),
    getIntelPrototypeCheckpoint: (checkpointId) =>
      authed<IntelPrototypeCheckpoint>(null as unknown as IntelPrototypeCheckpoint, async (s) => {
        const res = await bridge!.getIntelPrototypeCheckpoint({ sessionId: s, checkpointId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    registerIntelPrototypeCheckpoint: (req) =>
      authed<IntelPrototypeCheckpoint>(null as unknown as IntelPrototypeCheckpoint, async (s) => {
        const res = await bridge!.registerIntelPrototypeCheckpoint({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    runIntelPrototype: (req) =>
      authed<IntelPrototypeRun>(null as unknown as IntelPrototypeRun, async (s) => {
        const res = await bridge!.runIntelPrototype({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listIntelPrototypeRuns: (filters) =>
      authed<IntelPrototypeRun[]>([], async (s) => {
        const res = await bridge!.listIntelPrototypeRuns({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.runs);
      }),
    getIntelPrototypeRun: (runId) =>
      authed<IntelPrototypeRun>(null as unknown as IntelPrototypeRun, async (s) => {
        const res = await bridge!.getIntelPrototypeRun({ sessionId: s, runId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    // ----- ITSM Step 12: advanced intelligence
    getIntelUseCaseThresholds: (useCase) =>
      authed<IntelUseCaseThresholds>(null as unknown as IntelUseCaseThresholds, async (s) => {
        const res = await bridge!.getIntelUseCaseThresholds({ sessionId: s, useCase });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    setIntelUseCaseThresholds: (req) =>
      authed<IntelUseCaseThresholds>(null as unknown as IntelUseCaseThresholds, async (s) => {
        const res = await bridge!.setIntelUseCaseThresholds({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    getIntelFeedbackSummary: () =>
      authed<IntelFeedbackSummary>(null as unknown as IntelFeedbackSummary, async (s) => {
        const res = await bridge!.getIntelFeedbackSummary({ sessionId: s });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    runIntelComparison: (req) =>
      authed<IntelComparison>(null as unknown as IntelComparison, async (s) => {
        const res = await bridge!.runIntelComparison({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listIntelComparisons: (filters) =>
      authed<IntelComparison[]>([], async (s) => {
        const res = await bridge!.listIntelComparisons({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.comparisons);
      }),
    getIntelComparison: (comparisonId) =>
      authed<IntelComparison>(null as unknown as IntelComparison, async (s) => {
        const res = await bridge!.getIntelComparison({ sessionId: s, comparisonId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    fitIntelCalibration: (req) =>
      authed<IntelCalibration>(null as unknown as IntelCalibration, async (s) => {
        const res = await bridge!.fitIntelCalibration({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listIntelCalibrations: (filters) =>
      authed<IntelCalibration[]>([], async (s) => {
        const res = await bridge!.listIntelCalibrations({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.calibrations);
      }),
    getIntelCalibration: (calibrationId) =>
      authed<IntelCalibration>(null as unknown as IntelCalibration, async (s) => {
        const res = await bridge!.getIntelCalibration({ sessionId: s, calibrationId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    runIntelChangeRiskGate: () =>
      authed<IntelGateVerdict>(null as unknown as IntelGateVerdict, async (s) => {
        const res = await bridge!.runIntelChangeRiskGate({ sessionId: s });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listIntelChangeRiskGateVerdicts: () =>
      authed<IntelGateVerdict[]>([], async (s) => {
        const res = await bridge!.listIntelChangeRiskGateVerdicts({ sessionId: s });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.verdicts);
      }),
    getIntelChangeRiskGateVerdict: (verdictId) =>
      authed<IntelGateVerdict>(null as unknown as IntelGateVerdict, async (s) => {
        const res = await bridge!.getIntelChangeRiskGateVerdict({ sessionId: s, verdictId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listIntelEvaluations: (filters) =>
      authed<IntelEvaluation[]>([], async (s) => {
        const res = await bridge!.listIntelEvaluations({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data.evaluations);
      }),
    getIntelEvaluation: (evaluationId) =>
      authed<IntelEvaluation>(null as unknown as IntelEvaluation, async (s) => {
        const res = await bridge!.getIntelEvaluation({ sessionId: s, evaluationId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    // ----- ITSM Step 14: workflow engine foundation
    // (pass-throughs; the engine returns camelCase shapes verified
    // by the Step 14 stdio tests and scripts/step14-verify.mjs). -----
    listInventory: (limit, cursor) => authed<{ items: InventoryItem[]; nextCursor: string | null }>({ items: [], nextCursor: null }, async (s) => { const res = await bridge!.listInventory({ sessionId: s, limit, cursor }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    createInventory: (req) => authed<InventoryItem>(null as unknown as InventoryItem, async (s) => { const res = await bridge!.createInventory({ sessionId: s, ...req }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    updateInventory: (req) => authed<InventoryItem>(null as unknown as InventoryItem, async (s) => { const res = await bridge!.updateInventory({ sessionId: s, ...req }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    observeInventory: (req) => authed<InventoryItem>(null as unknown as InventoryItem, async (s) => { const res = await bridge!.observeInventory({ sessionId: s, ...req }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    deleteInventory: (id) => authed<{ deleted: boolean }>({ deleted: false }, async (s) => { const res = await bridge!.deleteInventory({ sessionId: s, id }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listQapps: () => authed<{ items: QappDefinition[]; total: number }>({ items: [], total: 0 }, async (s) => { const res = await bridge!.listQapps({ sessionId: s }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listAssurance: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).listAssurance({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    getAssurance: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).getAssurance({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    createAssurance: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).createAssurance({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    updateAssurance: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).updateAssurance({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    publishAssurance: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).publishAssurance({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    runAssurance: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).runAssurance({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listAssuranceRuns: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).listAssuranceRuns({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    createAssuranceSchedule: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).createAssuranceSchedule({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listAssuranceSchedules: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).listAssuranceSchedules({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sweepAssuranceSchedules: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sweepAssuranceSchedules({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    exportAssurance: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).exportAssurance({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    importAssurance: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).importAssurance({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listGitRepos: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).listGitRepos({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    getGitRepo: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).getGitRepo({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    createGitRepo: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).createGitRepo({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    updateGitRepo: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).updateGitRepo({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    archiveGitRepo: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).archiveGitRepo({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    unarchiveGitRepo: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).unarchiveGitRepo({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    deleteGitRepo: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).deleteGitRepo({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listGitTree: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).listGitTree({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    getGitFile: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).getGitFile({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listGitCommits: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).listGitCommits({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    getGitCommit: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).getGitCommit({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    getGitDiff: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).getGitDiff({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listGitRefs: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).listGitRefs({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listGitProtection: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).listGitProtection({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    setGitProtection: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).setGitProtection({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listGitPushOperations: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).listGitPushOperations({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    getGitCloneInfo: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).getGitCloneInfo({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    exportGitConsumer: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).exportGitConsumer({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    importGitConsumerDraft: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).importGitConsumerDraft({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listGitConsumerPins: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).listGitConsumerPins({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    createGitBackup: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).createGitBackup({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listGitBackups: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).listGitBackups({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    restoreGitBackup: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).restoreGitBackup({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    runGitGc: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).runGitGc({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listGitQuarantine: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).listGitQuarantine({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    purgeGitQuarantine: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).purgeGitQuarantine({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotSiteList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotSiteList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotSiteGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotSiteGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotSiteCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotSiteCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotSiteUpdate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotSiteUpdate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotSiteDelete: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotSiteDelete({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotDeviceList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotDeviceList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotDeviceGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotDeviceGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotDeviceCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotDeviceCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotDeviceUpdate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotDeviceUpdate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotDeviceDelete: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotDeviceDelete({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotInterfaceList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotInterfaceList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotInterfaceGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotInterfaceGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotInterfaceCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotInterfaceCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotInterfaceUpdate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotInterfaceUpdate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotInterfaceDelete: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotInterfaceDelete({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotPrefixList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotPrefixList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotPrefixGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotPrefixGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotPrefixCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotPrefixCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotPrefixUpdate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotPrefixUpdate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotPrefixDelete: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotPrefixDelete({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotIpList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotIpList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotIpGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotIpGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotIpCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotIpCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotIpUpdate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotIpUpdate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotIpDelete: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotIpDelete({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotVlanList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotVlanList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotVlanGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotVlanGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotVlanCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotVlanCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotVlanUpdate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotVlanUpdate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotVlanDelete: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotVlanDelete({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotVrfList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotVrfList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotVrfGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotVrfGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotVrfCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotVrfCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotVrfUpdate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotVrfUpdate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotVrfDelete: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotVrfDelete({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotCustomFieldList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotCustomFieldList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotCustomFieldCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotCustomFieldCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotCustomFieldDelete: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotCustomFieldDelete({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotCustomFieldSetValue: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotCustomFieldSetValue({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotTagList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotTagList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotTagCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotTagCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotTagAssign: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotTagAssign({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotTagUnassign: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotTagUnassign({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotProvenanceList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotProvenanceList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotObservedList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotObservedList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotSnapshotList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotSnapshotList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotSnapshotCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotSnapshotCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    sotExport: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).sotExport({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineChangesetCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineChangesetCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineChangesetList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineChangesetList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineChangesetGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineChangesetGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineChangesetPlan: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineChangesetPlan({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineChangesetSubmit: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineChangesetSubmit({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineChangesetApprove: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineChangesetApprove({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineChangesetReject: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineChangesetReject({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineChangesetCancel: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineChangesetCancel({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineTargetList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineTargetList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineRunStart: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineRunStart({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineRunList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineRunList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineRunGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineRunGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineRunReconcile: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineRunReconcile({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineLeaseList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineLeaseList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineLeaseRelease: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineLeaseRelease({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineJournalList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineJournalList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineReconcile: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineReconcile({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    spineDriverList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).spineDriverList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    gitopsPipelineCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).gitopsPipelineCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    gitopsPipelineList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).gitopsPipelineList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    gitopsPipelineGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).gitopsPipelineGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    gitopsReconcile: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).gitopsReconcile({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    gitopsExecute: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).gitopsExecute({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    gitopsFinalize: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).gitopsFinalize({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    gitopsStatus: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).gitopsStatus({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    gitopsPolicyGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).gitopsPolicyGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    gitopsPolicySet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).gitopsPolicySet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    gitopsIntentValidate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).gitopsIntentValidate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    gitopsIntentCommit: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).gitopsIntentCommit({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    gitopsPrList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).gitopsPrList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    gitopsPrGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).gitopsPrGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    gitopsPrComment: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).gitopsPrComment({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    gitopsPrClose: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).gitopsPrClose({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterTypeList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterTypeList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterUpdate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterUpdate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterDelete: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterDelete({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterHealthCheck: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterHealthCheck({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterSync: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterSync({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterBindingList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterBindingList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterConflictList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterConflictList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterCustomFieldRegistryList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterCustomFieldRegistryList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterConflictResolve: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterConflictResolve({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterSyncRunList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterSyncRunList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterItsmTicketList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterItsmTicketList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterItsmTicketGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterItsmTicketGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterItsmApprovalList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterItsmApprovalList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterItsmActivityList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterItsmActivityList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterItsmStageRequest: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterItsmStageRequest({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterItsmStageDecide: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterItsmStageDecide({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterItsmComment: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterItsmComment({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterItsmApprovalDecide: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterItsmApprovalDecide({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterItsmWiringCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterItsmWiringCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterItsmWiringList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterItsmWiringList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterItsmWiringDelete: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterItsmWiringDelete({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterItsmTriggerList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterItsmTriggerList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterItsmTriggerDecide: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterItsmTriggerDecide({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterItsmTriggerTick: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterItsmTriggerTick({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterCronList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterCronList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterCronCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterCronCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterCronUpdate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterCronUpdate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterCronDelete: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterCronDelete({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterCronRunNow: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterCronRunNow({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterWebhookGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterWebhookGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterWebhookCreateOrRotate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterWebhookCreateOrRotate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterWebhookDisable: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterWebhookDisable({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    adapterWebhookTest: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).adapterWebhookTest({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoverySubnetScan: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoverySubnetScan({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoverySubnetList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoverySubnetList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoverySubnetImport: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoverySubnetImport({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoveryCsvImport: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoveryCsvImport({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    vaultSecretsList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).vaultSecretsList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    configVarSetList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).configVarSetList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    configVarSetCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).configVarSetCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    configVarSetUpdate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).configVarSetUpdate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    configVarSetDelete: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).configVarSetDelete({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    configRenderCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).configRenderCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    configRenderList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).configRenderList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    configRenderGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).configRenderGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    configDriftCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).configDriftCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    configDriftList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).configDriftList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    configDriftGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).configDriftGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    configPropose: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).configPropose({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    pushStatus: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).pushStatus({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    pushKillSwitchSet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).pushKillSwitchSet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    pushLabDeviceUpsert: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).pushLabDeviceUpsert({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    pushLabDeviceList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).pushLabDeviceList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    pushRecordList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).pushRecordList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    automationStatus: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).automationStatus({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    automationPlanCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).automationPlanCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    automationPlanList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).automationPlanList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    automationPlanGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).automationPlanGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    automationRecordList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).automationRecordList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    writebackStatus: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).writebackStatus({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    writebackFieldRegister: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).writebackFieldRegister({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    writebackFieldList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).writebackFieldList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    writebackBindingConfirm: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).writebackBindingConfirm({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    writebackBindingList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).writebackBindingList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    writebackBindingRevoke: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).writebackBindingRevoke({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    writebackProbe: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).writebackProbe({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    writebackLabObjectUpsert: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).writebackLabObjectUpsert({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    writebackProposalCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).writebackProposalCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    writebackProposalList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).writebackProposalList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    writebackProposalGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).writebackProposalGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    writebackOutboxList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).writebackOutboxList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    writebackReconcile: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).writebackReconcile({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    writebackCompensate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).writebackCompensate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoveryStatus: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoveryStatus({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoveryScopeCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoveryScopeCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoveryScopeList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoveryScopeList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoveryScopeGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoveryScopeGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoveryScopeSign: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoveryScopeSign({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoveryLabTargetUpsert: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoveryLabTargetUpsert({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoveryRunCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoveryRunCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoveryRunList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoveryRunList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoveryRunGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoveryRunGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoveryDraftList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoveryDraftList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoveryDraftGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoveryDraftGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoveryDraftPromote: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoveryDraftPromote({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    discoveryDraftReject: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).discoveryDraftReject({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    queenStatus: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).queenStatus({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    queenKillSwitchSet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).queenKillSwitchSet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    queenSubscriptionCreate: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).queenSubscriptionCreate({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    queenSubscriptionList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).queenSubscriptionList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    queenSubscriptionSetEnabled: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).queenSubscriptionSetEnabled({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    queenEventPublish: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).queenEventPublish({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    queenEventList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).queenEventList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    queenEventGet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).queenEventGet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    queenDeliveryClaim: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).queenDeliveryClaim({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    queenDeliveryAck: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).queenDeliveryAck({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    queenDeliveryNack: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).queenDeliveryNack({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    queenDeliveryList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).queenDeliveryList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    queenDlqList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).queenDlqList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    queenDlqRequeue: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).queenDlqRequeue({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    queenReplay: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).queenReplay({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    transportStatus: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).transportStatus({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    transportSettingsSet: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).transportSettingsSet({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    transportChangesList: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).transportChangesList({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    createApiToken: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).createApiToken({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listApiTokens: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).listApiTokens({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    revokeApiToken: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).revokeApiToken({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    revokeAllApiTokens: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).revokeAllApiTokens({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    releaseApiTokenQuarantine: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).releaseApiTokenQuarantine({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    getApiTokenPolicy: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).getApiTokenPolicy({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    setApiTokenPolicy: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).setApiTokenPolicy({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    getApiPosture: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).getApiPosture({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    setApiPosture: (req?: any) => authed<any>(null, async (s) => { const res = await (bridge as any).setApiPosture({ sessionId: s, ...(req ?? {}) }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    getQapp: (id) => authed<QappDefinitionDetail>(null as unknown as QappDefinitionDetail, async (s) => { const res = await bridge!.getQapp({ sessionId: s, id }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    createQapp: (req) => authed<QappDefinitionDetail>(null as unknown as QappDefinitionDetail, async (s) => { const res = await bridge!.createQapp({ sessionId: s, ...req }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    updateQapp: (req) => authed<QappDefinitionDetail>(null as unknown as QappDefinitionDetail, async (s) => { const res = await bridge!.updateQapp({ sessionId: s, ...req }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    publishQapp: (id, version) => authed<QappDefinitionDetail>(null as unknown as QappDefinitionDetail, async (s) => { const res = await bridge!.publishQapp({ sessionId: s, id, version }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    deprecateQapp: (id) => authed<QappDefinitionDetail>(null as unknown as QappDefinitionDetail, async (s) => { const res = await bridge!.deprecateQapp({ sessionId: s, id }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    runQapp: (req) => authed<QappRun>(null as unknown as QappRun, async (s) => { const res = await bridge!.runQapp({ sessionId: s, ...req }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listQappRuns: (definitionId) => authed<{ items: QappRun[]; total: number }>({ items: [], total: 0 }, async (s) => { const res = await bridge!.listQappRuns({ sessionId: s, definitionId }); if (!res.ok) return fail(res.error.code, res.error.message); return ok(res.data); }),
    listWorkflowDefinitions: (enabled) =>
      authed<WorkflowDefinition[]>([], async (s) => {
        const res = await bridge!.listWorkflowDefinitions({ sessionId: s, enabled });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    getWorkflowDefinition: (id, version) =>
      authed<WorkflowDefinition>(null as unknown as WorkflowDefinition, async (s) => {
        const res = await bridge!.getWorkflowDefinition({ sessionId: s, id, version });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    createWorkflowDefinition: (req) =>
      authed<WorkflowDefinition>(null as unknown as WorkflowDefinition, async (s) => {
        const res = await bridge!.createWorkflowDefinition({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    updateWorkflowDefinition: (req) =>
      authed<WorkflowDefinition>(null as unknown as WorkflowDefinition, async (s) => {
        const res = await bridge!.updateWorkflowDefinition({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    enableWorkflowDefinition: (id, expectedVersion) =>
      authed<WorkflowDefinition>(null as unknown as WorkflowDefinition, async (s) => {
        const res = await bridge!.enableWorkflowDefinition({ sessionId: s, id, expectedVersion });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    disableWorkflowDefinition: (id, expectedVersion) =>
      authed<WorkflowDefinition>(null as unknown as WorkflowDefinition, async (s) => {
        const res = await bridge!.disableWorkflowDefinition({ sessionId: s, id, expectedVersion });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    startWorkflow: (req) =>
      authed<WorkflowInstance>(null as unknown as WorkflowInstance, async (s) => {
        const res = await bridge!.startWorkflow({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    signalWorkflow: (req) =>
      authed<WorkflowInstance>(null as unknown as WorkflowInstance, async (s) => {
        const res = await bridge!.signalWorkflow({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    cancelWorkflow: (req) =>
      authed<WorkflowInstance>(null as unknown as WorkflowInstance, async (s) => {
        const res = await bridge!.cancelWorkflow({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    describeWorkflow: (instanceId) =>
      authed<WorkflowInstanceDetail>(null as unknown as WorkflowInstanceDetail, async (s) => {
        const res = await bridge!.describeWorkflow({ sessionId: s, instanceId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    getWorkflowInstance: (instanceId) =>
      authed<WorkflowInstance>(null as unknown as WorkflowInstance, async (s) => {
        const res = await bridge!.getWorkflowInstance({ sessionId: s, instanceId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listWorkflowInstances: (filters) =>
      authed<WorkflowInstance[]>([], async (s) => {
        const res = await bridge!.listWorkflowInstances({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    advanceWorkflow: (instanceId) =>
      authed<WorkflowInstance>(null as unknown as WorkflowInstance, async (s) => {
        const res = await bridge!.advanceWorkflow({ sessionId: s, instanceId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    processWorkflowTimers: (limit) =>
      authed<WorkflowProcessTimersResult>({ fired: [], firedCount: 0 }, async (s) => {
        const res = await bridge!.processWorkflowTimers({ sessionId: s, limit });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    checkWorkflowStep: (req) =>
      authed<WorkflowInstance>(null as unknown as WorkflowInstance, async (s) => {
        const res = await bridge!.checkWorkflowStep({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    // ----- Automation Studio Phase 1 (issue #26): Rust-owned
    // workflow catalogue (migration v24). -----
    getWorkflowCatalog: () =>
      authed<WorkflowCatalog>(null as unknown as WorkflowCatalog, async (s) => {
        const res = await bridge!.getWorkflowCatalog({ sessionId: s });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    // ----- ITSM Step 16: local Relay (pass-throughs; the engine
    // returns the shapes in src/shared/ipc.ts). Preview defaults
    // are honest: health reports the runtime as not installed and
    // every list is empty. -----
    getRelayHealth: () =>
      authed<RelayHealth>(
        {
          worker: { state: "not-installed" },
          runtime: { state: "relay-runtime-not-installed" },
          jobs: { active: 0, total: 0 },
        },
        async (s) => {
          const res = await bridge!.getRelayHealth({ sessionId: s });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(res.data);
        },
      ),
    startRelayWorker: () =>
      authed<RelayHealth>(null as unknown as RelayHealth, async (s) => {
        const res = await bridge!.startRelayWorker({ sessionId: s });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    submitRelayJob: (req) =>
      authed<RelayJob>(null as unknown as RelayJob, async (s) => {
        const res = await bridge!.submitRelayJob({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    getRelayJob: (jobId) =>
      authed<RelayJobDetail>(null as unknown as RelayJobDetail, async (s) => {
        const res = await bridge!.getRelayJob({ sessionId: s, jobId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listRelayJobs: (filters) =>
      authed<RelayJobListResponse>({ jobs: [], total: 0 }, async (s) => {
        const res = await bridge!.listRelayJobs({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    cancelRelayJob: (req) =>
      authed<RelayJob>(null as unknown as RelayJob, async (s) => {
        const res = await bridge!.cancelRelayJob({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    createRelayGroup: (req) =>
      authed<RelayGroup>(null as unknown as RelayGroup, async (s) => {
        const res = await bridge!.createRelayGroup({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listRelayGroups: () =>
      authed<RelayGroup[]>([], async (s) => {
        const res = await bridge!.listRelayGroups({ sessionId: s });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    getRelayGroup: (groupId) =>
      authed<RelayGroup>(null as unknown as RelayGroup, async (s) => {
        const res = await bridge!.getRelayGroup({ sessionId: s, groupId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    addRelayGroupMember: (req) =>
      authed<RelayGroup>(null as unknown as RelayGroup, async (s) => {
        const res = await bridge!.addRelayGroupMember({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    removeRelayGroupMember: (req) =>
      authed<RelayGroup>(null as unknown as RelayGroup, async (s) => {
        const res = await bridge!.removeRelayGroupMember({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    suspendRelayGroup: (req) =>
      authed<RelayGroup>(null as unknown as RelayGroup, async (s) => {
        const res = await bridge!.suspendRelayGroup({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    revokeRelayGroup: (req) =>
      authed<RelayGroup>(null as unknown as RelayGroup, async (s) => {
        const res = await bridge!.revokeRelayGroup({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    registerRelayNode: (req) =>
      authed<RelayNode>(null as unknown as RelayNode, async (s) => {
        const res = await bridge!.registerRelayNode({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listRelayNodes: (filters) =>
      authed<RelayNode[]>([], async (s) => {
        const res = await bridge!.listRelayNodes({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    getRelayNode: (nodeId) =>
      authed<RelayNode>(null as unknown as RelayNode, async (s) => {
        const res = await bridge!.getRelayNode({ sessionId: s, nodeId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    suspendRelayNode: (req) =>
      authed<RelayNode>(null as unknown as RelayNode, async (s) => {
        const res = await bridge!.suspendRelayNode({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    revokeRelayNode: (req) =>
      authed<RelayNode>(null as unknown as RelayNode, async (s) => {
        const res = await bridge!.revokeRelayNode({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    trustRelayHostKey: (req) =>
      authed<RelayHostKey>(null as unknown as RelayHostKey, async (s) => {
        const res = await bridge!.trustRelayHostKey({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listRelayHostKeys: (host) =>
      authed<RelayHostKey[]>([], async (s) => {
        const res = await bridge!.listRelayHostKeys({ sessionId: s, host });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    rotateRelayHostKey: (req) =>
      authed<RelayHostKey>(null as unknown as RelayHostKey, async (s) => {
        const res = await bridge!.rotateRelayHostKey({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    revokeRelayHostKey: (req) =>
      authed<RelayHostKey>(null as unknown as RelayHostKey, async (s) => {
        const res = await bridge!.revokeRelayHostKey({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listRelayEvidence: (filters) =>
      authed<RelayEvidenceListResponse>({ evidence: [], total: 0 }, async (s) => {
        const res = await bridge!.listRelayEvidence({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    getRelayEvidence: (evidenceId) =>
      authed<RelayEvidence>(null as unknown as RelayEvidence, async (s) => {
        const res = await bridge!.getRelayEvidence({ sessionId: s, evidenceId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    getRelayEvidenceChunk: (req) =>
      authed<RelayEvidenceChunk>(
        { evidenceId: req.evidenceId, offset: req.offset, length: 0, base64: "" },
        async (s) => {
          const res = await bridge!.getRelayEvidenceChunk({ sessionId: s, ...req });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(res.data);
        },
      ),
    deleteRelayEvidence: (evidenceId) =>
      authed<{ id: string; deleted: boolean }>({ id: evidenceId, deleted: false }, async (s) => {
        const res = await bridge!.deleteRelayEvidence({ sessionId: s, evidenceId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    createRelayEndpoint: (req) =>
      authed<RelayEndpoint>(null as unknown as RelayEndpoint, async (s) => {
        const res = await bridge!.createRelayEndpoint({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listRelayEndpoints: (filters) =>
      authed<RelayEndpoint[]>([], async (s) => {
        const res = await bridge!.listRelayEndpoints({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    getRelayEndpoint: (endpointId) =>
      authed<RelayEndpoint>(null as unknown as RelayEndpoint, async (s) => {
        const res = await bridge!.getRelayEndpoint({ sessionId: s, endpointId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    updateRelayEndpoint: (req) =>
      authed<RelayEndpoint>(null as unknown as RelayEndpoint, async (s) => {
        const res = await bridge!.updateRelayEndpoint({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    retireRelayEndpoint: (req) =>
      authed<RelayEndpoint>(null as unknown as RelayEndpoint, async (s) => {
        const res = await bridge!.retireRelayEndpoint({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    setRelayPlatformFacts: (req) =>
      authed<RelayPlatformFacts>(null as unknown as RelayPlatformFacts, async (s) => {
        const res = await bridge!.setRelayPlatformFacts({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    getRelayPlatformFacts: (ciId) =>
      authed<RelayPlatformFacts>(null as unknown as RelayPlatformFacts, async (s) => {
        const res = await bridge!.getRelayPlatformFacts({ sessionId: s, ciId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    setRelayCredential: (req) =>
      authed<RelayCredentialRef>(null as unknown as RelayCredentialRef, async (s) => {
        const res = await bridge!.setRelayCredential({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listRelayCredentials: (ciId) =>
      authed<RelayCredentialRef[]>([], async (s) => {
        const res = await bridge!.listRelayCredentials({ sessionId: s, ciId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    revokeRelayCredential: (req) =>
      authed<RelayCredentialRef>(null as unknown as RelayCredentialRef, async (s) => {
        const res = await bridge!.revokeRelayCredential({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    compareRelayBaseline: (req) =>
      authed<RelayBaselineComparison>(null as unknown as RelayBaselineComparison, async (s) => {
        const res = await bridge!.compareRelayBaseline({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listRelayCapabilities: (platform) =>
      authed<RelayPlatformCapability[]>([], async (s) => {
        const res = await bridge!.listRelayCapabilities({ sessionId: s, platform });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    setRelayCapability: (req) =>
      authed<RelayPlatformCapability>(null as unknown as RelayPlatformCapability, async (s) => {
        const res = await bridge!.setRelayCapability({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    // ----- ITSM Step 17: pre/post checks + TextFSM templates
    // (pass-throughs; the engine returns the shapes in
    // src/shared/ipc.ts). Preview defaults are honest: lists
    // are empty, singles are absent, a pack test reports
    // `unevaluated` with no results. -----
    createCheckPack: (req) =>
      authed<CheckPack>(null as unknown as CheckPack, async (s) => {
        const res = await bridge!.createCheckPack({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    getCheckPack: (packId, version) =>
      authed<CheckPack>(null as unknown as CheckPack, async (s) => {
        const res = await bridge!.getCheckPack({ sessionId: s, packId, version });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listCheckPacks: (filters) =>
      authed<CheckPack[]>([], async (s) => {
        const res = await bridge!.listCheckPacks({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    updateCheckPack: (req) =>
      authed<CheckPack>(null as unknown as CheckPack, async (s) => {
        const res = await bridge!.updateCheckPack({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    publishCheckPack: (req) =>
      authed<CheckPack>(null as unknown as CheckPack, async (s) => {
        const res = await bridge!.publishCheckPack({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    retireCheckPack: (req) =>
      authed<CheckPack>(null as unknown as CheckPack, async (s) => {
        const res = await bridge!.retireCheckPack({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    testCheckPack: (req) =>
      authed<CheckPackTestResult>(
        {
          packId: req.packId,
          version: req.version,
          targetCiId: req.targetCiId,
          verdict: "unevaluated",
          results: [],
          message: "Pack tests cannot run in design preview — no engine is running.",
        },
        async (s) => {
          const res = await bridge!.testCheckPack({ sessionId: s, ...req });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(res.data);
        },
      ),
    runPrecheck: (req) =>
      authed<CheckRun>(
        {
          runId: "",
          packId: req.packId,
          packVersion: req.packVersion,
          phase: "pre",
          verdict: "unevaluated",
          results: [],
          message: "Pre-checks cannot run in design preview — no engine is running.",
        },
        async (s) => {
          const res = await bridge!.runPrecheck({ sessionId: s, ...req });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(res.data);
        },
      ),
    runVerify: (req) =>
      authed<CheckRun>(
        {
          runId: "",
          packId: req.packId,
          packVersion: req.packVersion ?? 0,
          phase: req.phase ?? "post",
          mode: req.mode,
          verdict: "unevaluated",
          results: [],
          message: "Verification cannot run in design preview — no engine is running. This is not a pass.",
        },
        async (s) => {
          // Graceful method-unavailable: older bridges may not expose it yet.
          const fn = (bridge as unknown as Partial<MoleculeApi>).runVerify;
          if (typeof fn !== "function") return fail("UNSUPPORTED_CAPABILITY", "checks.verify.run is not available in this build yet — the engine or bridge does not expose it. No verification was run and nothing was marked verified.");
          const res = await fn({ sessionId: s, ...req });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(res.data);
        },
      ),
    executeCheckRollback: (req) =>
      authed<CheckRollbackResult>(
        { changeId: req.changeId, state: "failed", message: "Restore cannot run in design preview — no engine is running. Nothing was restored." },
        async (s) => {
          const fn = (bridge as unknown as Partial<MoleculeApi>).executeCheckRollback;
          if (typeof fn !== "function") return fail("UNSUPPORTED_CAPABILITY", "checks.rollback.execute is not available in this build yet — the engine or bridge does not expose it. Nothing was restored.");
          const res = await fn({ sessionId: s, ...req });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(res.data);
        },
      ),
    getCheckRun: (runId) =>
      authed<CheckRun>(null as unknown as CheckRun, async (s) => {
        const res = await bridge!.getCheckRun({ sessionId: s, runId });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listCheckRuns: (filters) =>
      authed<CheckRun[]>([], async (s) => {
        const res = await bridge!.listCheckRuns({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    createTextFsmTemplate: (req) =>
      authed<TextFsmTemplate>(null as unknown as TextFsmTemplate, async (s) => {
        const res = await bridge!.createTextFsmTemplate({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    getTextFsmTemplate: (templateId, version) =>
      authed<TextFsmTemplate>(null as unknown as TextFsmTemplate, async (s) => {
        const res = await bridge!.getTextFsmTemplate({ sessionId: s, templateId, version });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    listTextFsmTemplates: (filters) =>
      authed<TextFsmTemplate[]>([], async (s) => {
        const res = await bridge!.listTextFsmTemplates({ sessionId: s, ...filters });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    updateTextFsmTemplate: (req) =>
      authed<TextFsmTemplate>(null as unknown as TextFsmTemplate, async (s) => {
        const res = await bridge!.updateTextFsmTemplate({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    publishTextFsmTemplate: (req) =>
      authed<TextFsmTemplate>(null as unknown as TextFsmTemplate, async (s) => {
        const res = await bridge!.publishTextFsmTemplate({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    retireTextFsmTemplate: (req) =>
      authed<TextFsmTemplate>(null as unknown as TextFsmTemplate, async (s) => {
        const res = await bridge!.retireTextFsmTemplate({ sessionId: s, ...req });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    validateTextFsmTemplate: (req) =>
      authed<TextFsmValidateResult>(
        {
          valid: false,
          errors: ["Template validation is not available in design preview — no engine is running."],
          values: [],
        },
        async (s) => {
          const res = await bridge!.validateTextFsmTemplate({ sessionId: s, ...req });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(res.data);
        },
      ),
    testParseTextFsmTemplate: (req) =>
      authed<TextFsmParseResult>(
        {
          ok: false,
          rows: [],
          headers: [],
          template: "",
          source: "",
          error: "Test-parse is not available in design preview — no engine is running.",
        },
        async (s) => {
          const res = await bridge!.testParseTextFsmTemplate({ sessionId: s, ...req });
          if (!res.ok) return fail(res.error.code, res.error.message);
          return ok(res.data);
        },
      ),
    getTextFsmCoverage: (platform) =>
      authed<TextFsmCoverage>({ platform, commands: [] }, async (s) => {
        const res = await bridge!.getTextFsmCoverage({ sessionId: s, platform });
        if (!res.ok) return fail(res.error.code, res.error.message);
        return ok(res.data);
      }),
    // ----- ITSM Step 3 -----
    listChanges: (filters) =>
      authed<ListChangesResponse>(
        { changes: PREVIEW_CHANGES, total: PREVIEW_CHANGES.length, limit: 100, offset: 0 },
        (s) => bridge!.listChanges({ sessionId: s, ...filters }),
      ),
    getChange: (number) =>
      authed(
        PREVIEW_CHANGES.find((c) => c.number === number) ?? PREVIEW_CHANGE,
        (s) => bridge!.getChange({ sessionId: s, number }),
      ),
    createChange: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.createChange({ sessionId: s, ...req }),
      ),
    createChangeFromIncident: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.createChangeFromIncident({ sessionId: s, ...req }),
      ),
    updateChange: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.updateChange({ sessionId: s, ...req }),
      ),
    transitionChange: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.transitionChange({ sessionId: s, ...req }),
      ),
    requestChangeApproval: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.requestChangeApproval({ sessionId: s, ...req }),
      ),
    decideChangeApproval: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.decideChangeApproval({ sessionId: s, ...req }),
      ),
    revokeChangeApproval: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.revokeChangeApproval({ sessionId: s, ...req }),
      ),
    scheduleChange: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.scheduleChange({ sessionId: s, ...req }),
      ),
    checkChangeConflicts: (req) =>
      authed<CheckChangeConflictsResponse>(
        { changeId: "", number: "", windowStart: "", windowEnd: "", conflicts: [], blocked: false, checkedAt: new Date().toISOString() },
        (s) => bridge!.checkChangeConflicts({ sessionId: s, ...req }),
      ),
    startChangePrecheck: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.startChangePrecheck({ sessionId: s, ...req }),
      ),
    completeChangePrecheck: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.completeChangePrecheck({ sessionId: s, ...req }),
      ),
    recordChangeBackup: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.recordChangeBackup({ sessionId: s, ...req }),
      ),
    dryRunChange: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.dryRunChange({ sessionId: s, ...req }),
      ),
    executeChange: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.executeChange({ sessionId: s, ...req }),
      ),
    recordChangeExecution: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.recordChangeExecution({ sessionId: s, ...req }),
      ),
    rollbackChange: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.rollbackChange({ sessionId: s, ...req }),
      ),
    verifyChange: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.verifyChange({ sessionId: s, ...req }),
      ),
    closeChange: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.closeChange({ sessionId: s, ...req }),
      ),
    cancelChange: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.cancelChange({ sessionId: s, ...req }),
      ),
    addChangeComment: (req) =>
      authed<ChangeActivity>(
        { id: "", changeId: "", changeNumber: "", kind: "comment", actor: currentSession?.username ?? "", body: req.body, visibility: req.visibility ?? "internal", createdAt: new Date().toISOString() },
        (s) => bridge!.addChangeComment({ sessionId: s, ...req }),
      ),
    addChangeWorkNote: (req) =>
      authed<ChangeActivity>(
        { id: "", changeId: "", changeNumber: "", kind: "work-note", actor: currentSession?.username ?? "", body: req.body, visibility: "internal", createdAt: new Date().toISOString() },
        (s) => bridge!.addChangeWorkNote({ sessionId: s, ...req }),
      ),
    addChangeLink: (req) =>
      authed<ChangeLink>(
        { id: "", targetType: req.targetType, targetId: req.targetId, linkType: req.linkType, createdBy: currentSession?.username ?? "", createdAt: new Date().toISOString() },
        (s) => bridge!.addChangeLink({ sessionId: s, ...req }),
      ),
    removeChangeLink: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.removeChangeLink({ sessionId: s, ...req }),
      ),
    addChangeAttachment: (req) =>
      authed<ChangeAttachment>(
        { id: "", changeId: "", changeNumber: "", fileName: req.fileName, sizeBytes: req.sizeBytes ?? 0, contentHash: req.contentHash ?? "", externalRef: req.externalRef, uploadedBy: currentSession?.username ?? "", uploadedAt: new Date().toISOString() },
        (s) => bridge!.addChangeAttachment({ sessionId: s, ...req }),
      ),
    listChangeAttachments: (number) =>
      authed<ChangeAttachment[]>([], (s) =>
        bridge!.listChangeAttachments({ sessionId: s, number }),
      ),
    listChangeActivities: (number) =>
      authed<ChangeActivity[]>([], (s) =>
        bridge!.listChangeActivities({ sessionId: s, number }),
      ),
    setChangeCustomFieldValue: (req) =>
      authed(PREVIEW_CHANGE, (s) =>
        bridge!.setChangeCustomFieldValue({ sessionId: s, ...req }),
      ),
    listChangeCalendar: (from, to) =>
      authed<ChangeCalendarResult>(PREVIEW_CALENDAR, (s) =>
        bridge!.listChangeCalendar({ sessionId: s, from, to }),
      ),
    addChangeCalendarEntry: (req) =>
      authed<ChangeCalendarEntry>(
        { id: "", kind: req.kind, name: req.name, ciScope: req.ciScope ?? [], start: req.start, end: req.end, timezone: req.timezone ?? "UTC", owner: req.owner ?? "", reason: req.reason ?? "", active: true, createdBy: currentSession?.username ?? "", createdAt: new Date().toISOString() },
        (s) => bridge!.addChangeCalendarEntry({ sessionId: s, ...req }),
      ),
    createChangeTemplate: (req) =>
      authed<ChangeTemplate>(
        { id: "", name: req.name, description: req.description ?? "", version: 1, active: true, steps: req.steps, verificationPlan: req.verificationPlan ?? "", backoutPlan: req.backoutPlan ?? "", riskLevel: req.riskLevel ?? "medium", allowedWindows: req.allowedWindows ?? [], allowedCiScope: req.allowedCiScope ?? [], approvalPolicyId: req.approvalPolicyId ?? null, createdBy: currentSession?.username ?? "", createdAt: new Date().toISOString() },
        (s) => bridge!.createChangeTemplate({ sessionId: s, ...req }),
      ),
    listChangeTemplates: (includeInactive) =>
      authed<ListChangeTemplatesResponse>({ templates: PREVIEW_TEMPLATES, total: PREVIEW_TEMPLATES.length }, (s) =>
        bridge!.listChangeTemplates({ sessionId: s, includeInactive }),
      ),
    getChangeTemplate: (id) =>
      authed(PREVIEW_TEMPLATES[0], (s) =>
        bridge!.getChangeTemplate({ sessionId: s, id }),
      ),
    deactivateChangeTemplate: (id) =>
      authed<ChangeTemplate>(
        { ...PREVIEW_TEMPLATES[0], id, active: false },
        (s) => bridge!.deactivateChangeTemplate({ sessionId: s, id }),
      ),
    deleteChange: (req) =>
      authed({ id: "", number: req.number ?? "", deleted: true }, (s) =>
        bridge!.deleteChange({ sessionId: s, ...req }),
      ),
  // ----- ITSM Step 4 (see the interface note above). Fallbacks:
  // design preview is intercepted by lib/step4Api.ts, which returns
  // the labelled PREVIEW_* rows without calling these wrappers, so a
  // single-record fallback is never surfaced; a missing session
  // otherwise fails with SESSION_EXPIRED via `authed`. Lists fall
  // back to [] and single records to the never-typed STEP4_FALLBACK. -----
    listGenericApprovals: (req) =>
      authed<GenericApproval[]>([], (s) =>
        bridge!.listGenericApprovals({ sessionId: s, ...req }),
      ),
    getGenericApproval: (req) =>
      authed<GenericApproval>(STEP4_FALLBACK, (s) =>
        bridge!.getGenericApproval({ sessionId: s, ...req }),
      ),
    decideGenericApproval: (req) =>
      authed<GenericApproval>(STEP4_FALLBACK, (s) =>
        bridge!.decideGenericApproval({ sessionId: s, ...req }),
      ),
    revokeGenericApproval: (req) =>
      authed<GenericApproval>(STEP4_FALLBACK, (s) =>
        bridge!.revokeGenericApproval({ sessionId: s, ...req }),
      ),
    listProblems: (req) =>
      authed<Problem[]>([], (s) =>
        bridge!.listProblems({ sessionId: s, ...req }),
      ),
    getProblem: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.getProblem({ sessionId: s, ...req }),
      ),
    createProblem: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.createProblem({ sessionId: s, ...req }),
      ),
    createProblemFromIncidents: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.createProblemFromIncidents({ sessionId: s, ...req }),
      ),
    updateProblem: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.updateProblem({ sessionId: s, ...req }),
      ),
    transitionProblem: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.transitionProblem({ sessionId: s, ...req }),
      ),
    resolveProblem: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.resolveProblem({ sessionId: s, ...req }),
      ),
    closeProblem: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.closeProblem({ sessionId: s, ...req }),
      ),
    reopenProblem: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.reopenProblem({ sessionId: s, ...req }),
      ),
    cancelProblem: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.cancelProblem({ sessionId: s, ...req }),
      ),
    assignProblem: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.assignProblem({ sessionId: s, ...req }),
      ),
    recordProblemRootCause: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.recordProblemRootCause({ sessionId: s, ...req }),
      ),
    markProblemKnownError: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.markProblemKnownError({ sessionId: s, ...req }),
      ),
    addProblemWorkaround: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.addProblemWorkaround({ sessionId: s, ...req }),
      ),
    linkProblemIncident: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.linkProblemIncident({ sessionId: s, ...req }),
      ),
    unlinkProblemIncident: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.unlinkProblemIncident({ sessionId: s, ...req }),
      ),
    linkProblemChange: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.linkProblemChange({ sessionId: s, ...req }),
      ),
    getProblemRecurrence: (req) =>
      authed<ProblemRecurrence>({ problemId: "", number: "", incidentCount: 0, incidents: [] }, (s) =>
        bridge!.getProblemRecurrence({ sessionId: s, ...req }),
      ),
    addProblemActionItem: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.addProblemActionItem({ sessionId: s, ...req }),
      ),
    updateProblemActionItem: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.updateProblemActionItem({ sessionId: s, ...req }),
      ),
    addProblemEvidence: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.addProblemEvidence({ sessionId: s, ...req }),
      ),
    addProblemComment: (req) =>
      authed<Problem>(STEP4_FALLBACK, (s) =>
        bridge!.addProblemComment({ sessionId: s, ...req }),
      ),
    listProblemActivities: (req) =>
      authed<ProblemActivity[]>([], (s) =>
        bridge!.listProblemActivities({ sessionId: s, ...req }),
      ),
    deleteProblem: (req) =>
      authed<{ id: string; number: string; deleted: boolean }>({ id: "", number: "", deleted: false }, (s) =>
        bridge!.deleteProblem({ sessionId: s, ...req }),
      ),
    createProblemKnowledgeDraft: (req) =>
      authed<KnowledgeArticle>(STEP4_FALLBACK, (s) =>
        bridge!.createProblemKnowledgeDraft({ sessionId: s, ...req }),
      ),
    listRequests: (req) =>
      authed<ServiceRequest[]>([], (s) =>
        bridge!.listRequests({ sessionId: s, ...req }),
      ),
    getRequest: (req) =>
      authed<ServiceRequest>(STEP4_FALLBACK, (s) =>
        bridge!.getRequest({ sessionId: s, ...req }),
      ),
    createRequest: (req) =>
      authed<ServiceRequest>(STEP4_FALLBACK, (s) =>
        bridge!.createRequest({ sessionId: s, ...req }),
      ),
    transitionRequest: (req) =>
      authed<ServiceRequest>(STEP4_FALLBACK, (s) =>
        bridge!.transitionRequest({ sessionId: s, ...req }),
      ),
    triageRequest: (req) =>
      authed<ServiceRequest>(STEP4_FALLBACK, (s) =>
        bridge!.triageRequest({ sessionId: s, ...req }),
      ),
    requestRequestApproval: (req) =>
      authed<ServiceRequest>(STEP4_FALLBACK, (s) =>
        bridge!.requestRequestApproval({ sessionId: s, ...req }),
      ),
    decideRequestApproval: (req) =>
      authed<GenericApproval>(STEP4_FALLBACK, (s) =>
        bridge!.decideRequestApproval({ sessionId: s, ...req }),
      ),
    startRequestFulfilment: (req) =>
      authed<ServiceRequest>(STEP4_FALLBACK, (s) =>
        bridge!.startRequestFulfilment({ sessionId: s, ...req }),
      ),
    updateRequestTask: (req) =>
      authed<ServiceRequest>(STEP4_FALLBACK, (s) =>
        bridge!.updateRequestTask({ sessionId: s, ...req }),
      ),
    fulfilRequest: (req) =>
      authed<ServiceRequest>(STEP4_FALLBACK, (s) =>
        bridge!.fulfilRequest({ sessionId: s, ...req }),
      ),
    closeRequest: (req) =>
      authed<ServiceRequest>(STEP4_FALLBACK, (s) =>
        bridge!.closeRequest({ sessionId: s, ...req }),
      ),
    reopenRequest: (req) =>
      authed<ServiceRequest>(STEP4_FALLBACK, (s) =>
        bridge!.reopenRequest({ sessionId: s, ...req }),
      ),
    cancelRequest: (req) =>
      authed<ServiceRequest>(STEP4_FALLBACK, (s) =>
        bridge!.cancelRequest({ sessionId: s, ...req }),
      ),
    addRequestComment: (req) =>
      authed<ServiceRequest>(STEP4_FALLBACK, (s) =>
        bridge!.addRequestComment({ sessionId: s, ...req }),
      ),
    addRequestAttachment: (req) =>
      authed<ServiceRequest>(STEP4_FALLBACK, (s) =>
        bridge!.addRequestAttachment({ sessionId: s, ...req }),
      ),
    listRequestAttachments: (req) =>
      authed<RequestAttachment[]>([], (s) =>
        bridge!.listRequestAttachments({ sessionId: s, ...req }),
      ),
    listRequestActivities: (req) =>
      authed<RequestActivity[]>([], (s) =>
        bridge!.listRequestActivities({ sessionId: s, ...req }),
      ),
    deleteRequest: (req) =>
      authed<{ id: string; number: string; deleted: boolean }>({ id: "", number: "", deleted: false }, (s) =>
        bridge!.deleteRequest({ sessionId: s, ...req }),
      ),
    createChangeFromRequest: (req) =>
      authed<Change>(STEP4_FALLBACK, (s) =>
        bridge!.createChangeFromRequest({ sessionId: s, ...req }),
      ),
    listCatalogItems: (req) =>
      authed<CatalogItem[]>([], (s) =>
        bridge!.listCatalogItems({ sessionId: s, ...req }),
      ),
    getCatalogItem: (req) =>
      authed<CatalogItem>(STEP4_FALLBACK, (s) =>
        bridge!.getCatalogItem({ sessionId: s, ...req }),
      ),
    listCatalogCategories: (req) =>
      authed<CatalogCategoryCount[]>([], (s) =>
        bridge!.listCatalogCategories({ sessionId: s, ...req }),
      ),
    createCatalogItem: (req) =>
      authed<CatalogItem>(STEP4_FALLBACK, (s) =>
        bridge!.createCatalogItem({ sessionId: s, ...req }),
      ),
    updateCatalogItem: (req) =>
      authed<CatalogItem>(STEP4_FALLBACK, (s) =>
        bridge!.updateCatalogItem({ sessionId: s, ...req }),
      ),
    deactivateCatalogItem: (req) =>
      authed<CatalogItem>(STEP4_FALLBACK, (s) =>
        bridge!.deactivateCatalogItem({ sessionId: s, ...req }),
      ),
    activateCatalogItem: (req) =>
      authed<CatalogItem>(STEP4_FALLBACK, (s) =>
        bridge!.activateCatalogItem({ sessionId: s, ...req }),
      ),
    orderCatalogItem: (req) =>
      authed<ServiceRequest>(STEP4_FALLBACK, (s) =>
        bridge!.orderCatalogItem({ sessionId: s, ...req }),
      ),
    listCmdbClasses: (req) =>
      authed<CmdbClass[]>([], (s) =>
        bridge!.listCmdbClasses({ sessionId: s, ...req }),
      ),
    getCmdbClass: (req) =>
      authed<CmdbClass>(STEP4_FALLBACK, (s) =>
        bridge!.getCmdbClass({ sessionId: s, ...req }),
      ),
    createCmdbClass: (req) =>
      authed<CmdbClass>(STEP4_FALLBACK, (s) =>
        bridge!.createCmdbClass({ sessionId: s, ...req }),
      ),
    listCis: (req) =>
      authed<ConfigurationItem[]>([], (s) =>
        bridge!.listCis({ sessionId: s, ...req }),
      ),
    getCi: (req) =>
      authed<ConfigurationItem>(STEP4_FALLBACK, (s) =>
        bridge!.getCi({ sessionId: s, ...req }),
      ),
    createCi: (req) =>
      authed<ConfigurationItem>(STEP4_FALLBACK, (s) =>
        bridge!.createCi({ sessionId: s, ...req }),
      ),
    updateCi: (req) =>
      authed<ConfigurationItem>(STEP4_FALLBACK, (s) =>
        bridge!.updateCi({ sessionId: s, ...req }),
      ),
    transitionCi: (req) =>
      authed<ConfigurationItem>(STEP4_FALLBACK, (s) =>
        bridge!.transitionCi({ sessionId: s, ...req }),
      ),
    deleteCi: (req) =>
      authed<{ id: string; number: string; deleted: boolean }>({ id: "", number: "", deleted: false }, (s) =>
        bridge!.deleteCi({ sessionId: s, ...req }),
      ),
    addCiRelationship: (req) =>
      authed<CmdbRelationship>(STEP4_FALLBACK, (s) =>
        bridge!.addCiRelationship({ sessionId: s, ...req }),
      ),
    removeCiRelationship: (req) =>
      authed<{ id: string; deleted: boolean }>({ id: "", deleted: false }, (s) =>
        bridge!.removeCiRelationship({ sessionId: s, ...req }),
      ),
    listCiRelationships: (req) =>
      authed<CmdbRelationship[]>([], (s) =>
        bridge!.listCiRelationships({ sessionId: s, ...req }),
      ),
    getCiTopology: (req) =>
      authed<CiTopologyResult>({ ciId: "", number: "", direction: "both" as const, depth: 3, nodes: [], edges: [], partial: false, traversedTypes: [] }, (s) =>
        bridge!.getCiTopology({ sessionId: s, ...req }),
      ),
    getCiBlastRadius: (req) =>
      authed<CiBlastRadiusResult>({ ciId: "", number: "", rule: "", depth: 10, partial: false, affectedCount: 0, affected: [] }, (s) =>
        bridge!.getCiBlastRadius({ sessionId: s, ...req }),
      ),
    findCiDuplicates: (req) =>
      authed<CiDuplicateResult>({ ciId: "", number: "", candidates: [] }, (s) =>
        bridge!.findCiDuplicates({ sessionId: s, ...req }),
      ),
    mergeCis: (req) =>
      authed<ConfigurationItem>(STEP4_FALLBACK, (s) =>
        bridge!.mergeCis({ sessionId: s, ...req }),
      ),
    reconcileCiCandidate: (req) =>
      authed<CiReconcileResult>({ outcome: "", ci: STEP4_FALLBACK, conflictsCreated: 0 }, (s) =>
        bridge!.reconcileCiCandidate({ sessionId: s, ...req }),
      ),
    listReconConflicts: (req) =>
      authed<CmdbReconConflict[]>([], (s) =>
        bridge!.listReconConflicts({ sessionId: s, ...req }),
      ),
    resolveReconConflict: (req) =>
      authed<{ id: string; state: string; chosenSource: string }>({ id: "", state: "", chosenSource: "" }, (s) =>
        bridge!.resolveReconConflict({ sessionId: s, ...req }),
      ),
    setStep4CustomFieldValue: (req) =>
      authed<{ recordType: string; recordId: string; key: string; value: unknown }>({ recordType: "", recordId: "", key: "", value: null }, (s) =>
        bridge!.setStep4CustomFieldValue({ sessionId: s, ...req }),
      ),
    listSlaPolicies: (req) =>
      authed<SlaPolicy[]>([], (s) =>
        bridge!.listSlaPolicies({ sessionId: s, ...req }),
      ),
    getSlaPolicy: (req) =>
      authed<SlaPolicy>(STEP4_FALLBACK, (s) =>
        bridge!.getSlaPolicy({ sessionId: s, ...req }),
      ),
    createSlaPolicy: (req) =>
      authed<SlaPolicy>(STEP4_FALLBACK, (s) =>
        bridge!.createSlaPolicy({ sessionId: s, ...req }),
      ),
    updateSlaPolicy: (req) =>
      authed<SlaPolicy>(STEP4_FALLBACK, (s) =>
        bridge!.updateSlaPolicy({ sessionId: s, ...req }),
      ),
    deactivateSlaPolicy: (req) =>
      authed<SlaPolicy>(STEP4_FALLBACK, (s) =>
        bridge!.deactivateSlaPolicy({ sessionId: s, ...req }),
      ),
    listSlaCalendars: (req) =>
      authed<SlaCalendar[]>([], (s) =>
        bridge!.listSlaCalendars({ sessionId: s, ...req }),
      ),
    getSlaCalendar: (req) =>
      authed<SlaCalendar>(STEP4_FALLBACK, (s) =>
        bridge!.getSlaCalendar({ sessionId: s, ...req }),
      ),
    createSlaCalendar: (req) =>
      authed<SlaCalendar>(STEP4_FALLBACK, (s) =>
        bridge!.createSlaCalendar({ sessionId: s, ...req }),
      ),
    updateSlaCalendar: (req) =>
      authed<SlaCalendar>(STEP4_FALLBACK, (s) =>
        bridge!.updateSlaCalendar({ sessionId: s, ...req }),
      ),
    evaluateSla: (req) =>
      authed<SlaEvaluateResult>({ entityType: "incident" as const, entityId: "", evaluatedAt: "", targets: [] }, (s) =>
        bridge!.evaluateSla({ sessionId: s, ...req }),
      ),
    pauseSla: (req) =>
      authed<{ entityId: string; entityType: string; slaPaused: boolean }>({ entityId: "", entityType: "", slaPaused: false }, (s) =>
        bridge!.pauseSla({ sessionId: s, ...req }),
      ),
    resumeSla: (req) =>
      authed<{ entityId: string; entityType: string; pausedMinutes: number; slaPaused: boolean }>({ entityId: "", entityType: "", pausedMinutes: 0, slaPaused: false }, (s) =>
        bridge!.resumeSla({ sessionId: s, ...req }),
      ),
    listSlaEvaluations: (req) =>
      authed<SlaEvaluation[]>([], (s) =>
        bridge!.listSlaEvaluations({ sessionId: s, ...req }),
      ),
    listKnowledgeArticles: (req) =>
      authed<KnowledgeArticle[]>([], (s) =>
        bridge!.listKnowledgeArticles({ sessionId: s, ...req }),
      ),
    getKnowledgeArticle: (req) =>
      authed<KnowledgeArticle>(STEP4_FALLBACK, (s) =>
        bridge!.getKnowledgeArticle({ sessionId: s, ...req }),
      ),
    createKnowledgeArticle: (req) =>
      authed<KnowledgeArticle>(STEP4_FALLBACK, (s) =>
        bridge!.createKnowledgeArticle({ sessionId: s, ...req }),
      ),
    updateKnowledgeArticle: (req) =>
      authed<KnowledgeArticle>(STEP4_FALLBACK, (s) =>
        bridge!.updateKnowledgeArticle({ sessionId: s, ...req }),
      ),
    submitKnowledgeForReview: (req) =>
      authed<KnowledgeArticle>(STEP4_FALLBACK, (s) =>
        bridge!.submitKnowledgeForReview({ sessionId: s, ...req }),
      ),
    publishKnowledgeArticle: (req) =>
      authed<KnowledgeArticle>(STEP4_FALLBACK, (s) =>
        bridge!.publishKnowledgeArticle({ sessionId: s, ...req }),
      ),
    requestKnowledgeApproval: (req) =>
      authed<GenericApproval>(STEP4_FALLBACK, (s) =>
        bridge!.requestKnowledgeApproval({ sessionId: s, ...req }),
      ),
    archiveKnowledgeArticle: (req) =>
      authed<KnowledgeArticle>(STEP4_FALLBACK, (s) =>
        bridge!.archiveKnowledgeArticle({ sessionId: s, ...req }),
      ),
    expireKnowledgeArticle: (req) =>
      authed<KnowledgeArticle>(STEP4_FALLBACK, (s) =>
        bridge!.expireKnowledgeArticle({ sessionId: s, ...req }),
      ),
    addKnowledgeFeedback: (req) =>
      authed<KnowledgeArticle>(STEP4_FALLBACK, (s) =>
        bridge!.addKnowledgeFeedback({ sessionId: s, ...req }),
      ),
    linkKnowledgeRecord: (req) =>
      authed<KnowledgeArticle>(STEP4_FALLBACK, (s) =>
        bridge!.linkKnowledgeRecord({ sessionId: s, ...req }),
      ),
    listKnowledgeRevisions: (req) =>
      authed<KnowledgeRevision[]>([], (s) =>
        bridge!.listKnowledgeRevisions({ sessionId: s, ...req }),
      ),
    deleteKnowledgeArticle: (req) =>
      authed<{ id: string; number: string; deleted: boolean }>({ id: "", number: "", deleted: false }, (s) =>
        bridge!.deleteKnowledgeArticle({ sessionId: s, ...req }),
      ),
    onEngineStatus: bridge?.onEngineStatus,
  };
}

/**
 * Which transport backs the renderer API. "electron" is the preload
 * bridge; "web" is the same-origin web bridge (Docker web serving);
 * "preview" is design preview, where there is no backend at all and
 * calls return the labelled preview defaults.
 */
export type ApiTransport = "electron" | "web" | "preview";

export function getApiTransport(): ApiTransport {
  if (typeof window !== "undefined" && window.molecule) return "electron";
  if (isDesignPreview) return "preview";
  return "web";
}

export function getApi(): RendererApi {
  // Electron: the preload bridge, unchanged. Plain browser: the
  // same-origin web bridge — except in design preview, where there is
  // no backend and the preview defaults apply.
  if (typeof window !== "undefined" && window.molecule) {
    return buildApi(window.molecule);
  }
  if (isDesignPreview) return buildApi(null);
  return buildApi(createWebBridge(), true);
}
