/**
 * Web bridge (browser access via Docker).
 *
 * When the renderer runs in a plain browser there is no Electron
 * preload bridge, so calls go to the same-origin web server's
 * POST /api/rpc, which forwards them to the real Rust engine
 * over stdio JSON-RPC and returns the engine's response verbatim.
 * The engine remains the sole authority: session ids pass through
 * untouched, and the engine's ApiResult envelope is returned
 * as-is — this bridge adds no auth, strips nothing, and forges
 * nothing.
 *
 * METHOD_MAP is the same renderer-method -> engine-method mapping
 * as src/preload/preload.ts (the Electron path), extracted
 * mechanically from it. It is typed
 * Record<Exclude<keyof MoleculeApi, "onEngineStatus">,
 * MoleculeMethod>, so adding a method to MoleculeApi without adding
 * it here (or vice versa) fails typecheck, and a wrong engine method
 * name fails typecheck too. When preload.ts gains a method, add the
 * same line here. `onEngineStatus` is excluded: engine lifecycle
 * push events do not exist in a browser (buildApi handles its
 * absence — App.tsx skips the subscription when it is undefined).
 */
import { fail, type ApiResult, type MoleculeApi, type MoleculeMethod } from "../../shared/ipc";

const UNAVAILABLE =
  "Authentication service unavailable — the web server is not reachable.";

const METHOD_MAP: Record<
  Exclude<keyof MoleculeApi, "onEngineStatus">,
  MoleculeMethod
> = {
  acknowledgeSecurityEvent: "aaa.securityEvents.acknowledge",
  activateCatalogItem: "itsm.catalog.activate",
  activateIntelModel: "intel.model.activate",
  activateMapping: "integration.mapping.activate",
  addChangeAttachment: "itsm.change.addAttachment",
  addChangeCalendarEntry: "itsm.change.addCalendarEntry",
  addChangeComment: "itsm.change.addComment",
  addChangeLink: "itsm.change.addLink",
  addChangeWorkNote: "itsm.change.addWorkNote",
  addCiRelationship: "itsm.cmdb.addRelationship",
  addIncidentAttachment: "itsm.incident.addAttachment",
  addIncidentComment: "itsm.incident.addComment",
  addIncidentLink: "itsm.incident.addLink",
  addIncidentWatcher: "itsm.incident.addWatcher",
  addIncidentWorkNote: "itsm.incident.addWorkNote",
  addIntelDatasetRow: "intel.dataset.addRow",
  addKnowledgeFeedback: "itsm.knowledge.addFeedback",
  addProblemActionItem: "itsm.problem.addActionItem",
  addProblemComment: "itsm.problem.addComment",
  addProblemEvidence: "itsm.problem.addEvidence",
  addProblemWorkaround: "itsm.problem.addWorkaround",
  addRadiusClient: "aaa.radius.addClient",
  addRequestAttachment: "itsm.request.addAttachment",
  addRequestComment: "itsm.request.addComment",
  addTacacsClient: "aaa.tacacs.addClient",
  adminResetMfa: "auth.adminResetMfa",
  adminResetPassword: "auth.adminResetPassword",
  approveApproval: "aaa.approvals.approve",
  approveIntelModel: "intel.model.approve",
  archiveKnowledgeArticle: "itsm.knowledge.archive",
  assignIncident: "itsm.incident.assign",
  assignProblem: "itsm.problem.assign",
  cancelChange: "itsm.change.cancel",
  cancelIncident: "itsm.incident.cancel",
  cancelProblem: "itsm.problem.cancel",
  cancelRequest: "itsm.request.cancel",
  changePassword: "auth.changePassword",
  checkChangeConflicts: "itsm.change.checkConflicts",
  clearMajorIncident: "itsm.incident.clearMajor",
  closeChange: "itsm.change.close",
  closeIncident: "itsm.incident.close",
  closeProblem: "itsm.problem.close",
  closeRequest: "itsm.request.close",
  completeChangePrecheck: "itsm.change.completePrecheck",
  configureElasticsearch: "search.elasticsearch.configure",
  configureKafka: "events.kafka.configure",
  createAaaPolicy: "aaa.policies.create",
  createCatalogItem: "itsm.catalog.create",
  createChange: "itsm.change.create",
  createChangeFromIncident: "itsm.change.createFromIncident",
  createChangeFromRequest: "itsm.request.createChange",
  createChangeTemplate: "itsm.change.createTemplate",
  createCi: "itsm.cmdb.createCi",
  createCmdbClass: "itsm.cmdb.createClass",
  createCustomFieldDefinition: "itsm.customField.createDefinition",
  createEcaRule: "events.rules.create",
  createGroup: "aaa.groups.create",
  createIncident: "itsm.incident.create",
  createIntegrationInstance: "integration.instance.create",
  createIntelDataset: "intel.dataset.create",
  createKnowledgeArticle: "itsm.knowledge.create",
  createMapping: "integration.mapping.create",
  createProblem: "itsm.problem.create",
  createProblemFromIncidents: "itsm.problem.createFromIncidents",
  createProblemKnowledgeDraft: "itsm.problem.createKnowledgeDraft",
  createRequest: "itsm.request.create",
  createRole: "roles.create",
  createSecret: "aaa.secrets.create",
  createSlaCalendar: "itsm.sla.createCalendar",
  createSlaPolicy: "itsm.sla.createPolicy",
  createUser: "users.create",
  deactivateCatalogItem: "itsm.catalog.deactivate",
  deactivateChangeTemplate: "itsm.change.deactivateTemplate",
  deactivateSlaPolicy: "itsm.sla.deactivatePolicy",
  decideChangeApproval: "itsm.change.decideApproval",
  decideGenericApproval: "itsm.approval.decide",
  decideRequestApproval: "itsm.request.decideApproval",
  declareMajorIncident: "itsm.incident.declareMajor",
  deleteChange: "itsm.change.delete",
  deleteCi: "itsm.cmdb.deleteCi",
  deleteGroup: "aaa.groups.delete",
  deleteIncident: "itsm.incident.delete",
  deleteIntegrationInstance: "integration.instance.delete",
  deleteKnowledgeArticle: "itsm.knowledge.delete",
  deleteProblem: "itsm.problem.delete",
  deleteRequest: "itsm.request.delete",
  deleteRole: "roles.delete",
  deleteSecret: "aaa.secrets.delete",
  deleteUser: "users.delete",
  deprecateCustomFieldDefinition: "itsm.customField.deprecateDefinition",
  deprecateIntelModel: "intel.model.deprecate",
  disableEcaRule: "events.rules.disable",
  disableElasticsearch: "search.elasticsearch.disable",
  disableRadiusClient: "aaa.radius.disableClient",
  disableTacacsClient: "aaa.tacacs.disableClient",
  discardOutboxEvent: "itsm.outbox.discard",
  discoverCapabilities: "integration.capabilities.discover",
  dispatchOutbox: "itsm.outbox.dispatch",
  dryRunChange: "itsm.change.dryRun",
  dryRunGeneric: "integration.generic.dryRun",
  enableEcaRule: "events.rules.enable",
  escalateIncident: "itsm.incident.escalate",
  evaluateSla: "itsm.sla.evaluate",
  executeChange: "itsm.change.execute",
  expireKnowledgeArticle: "itsm.knowledge.expire",
  extractIntelFeatures: "intel.features.extract",
  findCiDuplicates: "itsm.cmdb.findDuplicates",
  fitIntelCalibration: "intel.calibration.fit",
  fulfilRequest: "itsm.request.fulfil",
  getAdapterDefaultMapping: "integration.adapter.defaultMapping",
  getAdapterProfile: "integration.adapter.profile",
  getAuthPolicy: "policies.getAuth",
  getCatalogItem: "itsm.catalog.get",
  getChange: "itsm.change.get",
  getChangeTemplate: "itsm.change.getTemplate",
  getCi: "itsm.cmdb.getCi",
  getCiBlastRadius: "itsm.cmdb.blastRadius",
  getCiTopology: "itsm.cmdb.topology",
  getCmdbClass: "itsm.cmdb.getClass",
  getEcaRule: "events.rules.get",
  getElasticsearchConfig: "search.elasticsearch.getConfig",
  getEvent: "events.get",
  getEventSchema: "events.schema.get",
  getGenericApproval: "itsm.approval.get",
  getGenericDefinition: "integration.generic.getDefinition",
  getIncident: "itsm.incident.get",
  getIntegrationInstance: "integration.instance.get",
  getIntelCalibration: "intel.calibration.get",
  getIntelChangeRiskGateVerdict: "intel.changerisk.gate.get",
  getIntelComparison: "intel.compare.get",
  getIntelDataset: "intel.dataset.get",
  getIntelDecision: "intel.decision.get",
  getIntelEvaluation: "intel.evaluation.get",
  getIntelFeedbackSummary: "intel.feedback.summary",
  getIntelModel: "intel.model.get",
  getIntelPrototypeCheckpoint: "intel.prototype.checkpoint.get",
  getIntelPrototypeRun: "intel.prototype.run.get",
  getIntelPrototypeStatus: "intel.prototype.status",
  getIntelProviderHealth: "intel.provider.health",
  getIntelStatus: "intel.status",
  getIntelUseCaseThresholds: "intel.usecase.thresholds.get",
  getKafkaStatus: "events.kafka.status",
  getKnowledgeArticle: "itsm.knowledge.get",
  getMapping: "integration.mapping.get",
  getOutboxStatus: "itsm.outbox.status",
  getProblem: "itsm.problem.get",
  getProblemRecurrence: "itsm.problem.recurrence",
  getRadiusConfig: "aaa.radius.getConfig",
  getRequest: "itsm.request.get",
  getSearchStatus: "search.status",
  getSettings: "settings.get",
  getSlaCalendar: "itsm.sla.getCalendar",
  getSlaPolicy: "itsm.sla.getPolicy",
  getSnapshot: "integration.snapshot.get",
  getStatus: "app.getStatus",
  getSyncRun: "integration.sync.getRun",
  getTacacsConfig: "aaa.tacacs.getConfig",
  importOpenApi: "integration.generic.importOpenApi",
  linkCorrelation: "integration.correlation.link",
  linkKnowledgeRecord: "itsm.knowledge.linkRecord",
  linkProblemChange: "itsm.problem.linkChange",
  linkProblemIncident: "itsm.problem.linkIncident",
  listAaaPolicies: "aaa.policies.list",
  listAccessDecisions: "aaa.accessDecisions.list",
  listAccounting: "aaa.accounting.list",
  listAdapters: "integration.adapters.list",
  listApprovals: "aaa.approvals.list",
  listAudit: "audit.list",
  listCapabilities: "integration.capabilities.list",
  listCatalogCategories: "itsm.catalog.listCategories",
  listCatalogItems: "itsm.catalog.list",
  listChangeActivities: "itsm.change.listActivities",
  listChangeAttachments: "itsm.change.listAttachments",
  listChangeCalendar: "itsm.change.listCalendar",
  listChangeTemplates: "itsm.change.listTemplates",
  listChanges: "itsm.change.list",
  listCiRelationships: "itsm.cmdb.listRelationships",
  listCis: "itsm.cmdb.listCis",
  listCmdbClasses: "itsm.cmdb.listClasses",
  listCorrelations: "integration.correlation.list",
  listCustomFieldDefinitions: "itsm.customField.listDefinitions",
  listDlqEntries: "events.dlq.list",
  listEcaRules: "events.rules.list",
  listEventSchemas: "events.schema.list",
  listEvents: "events.list",
  listGenericApprovals: "itsm.approval.list",
  listGenericDefinitions: "integration.generic.listDefinitions",
  listGroups: "aaa.groups.list",
  listHealth: "health.list",
  listIncidentActivities: "itsm.incident.listActivities",
  listIncidentAttachments: "itsm.incident.listAttachments",
  listIncidents: "itsm.incident.list",
  listIntegrationHealth: "integration.health.list",
  listIntegrationInstances: "integration.instance.list",
  listIntelCalibrations: "intel.calibration.list",
  listIntelChangeRiskGateVerdicts: "intel.changerisk.gate.list",
  listIntelComparisons: "intel.compare.list",
  listIntelDatasets: "intel.dataset.list",
  listIntelDecisions: "intel.decision.list",
  listIntelEvaluations: "intel.evaluation.list",
  listIntelFeedback: "intel.feedback.list",
  listIntelModels: "intel.model.list",
  listIntelPrototypeCheckpoints: "intel.prototype.checkpoint.list",
  listIntelPrototypeRuns: "intel.prototype.run.list",
  listIntelProviders: "intel.provider.list",
  listKnowledgeArticles: "itsm.knowledge.list",
  listKnowledgeRevisions: "itsm.knowledge.listRevisions",
  listMappings: "integration.mapping.list",
  listOutboxEvents: "itsm.outbox.list",
  listProblemActivities: "itsm.problem.listActivities",
  listProblems: "itsm.problem.list",
  listRadiusAccounting: "aaa.radius.listAccounting",
  listRadiusClients: "aaa.radius.listClients",
  listReconConflicts: "itsm.cmdb.listReconConflicts",
  listRequestActivities: "itsm.request.listActivities",
  listRequestAttachments: "itsm.request.listAttachments",
  listRequests: "itsm.request.list",
  listReviews: "integration.review.list",
  listRoles: "roles.list",
  listSearchMappings: "search.mappings.list",
  listSecrets: "aaa.secrets.list",
  listSecurityEvents: "aaa.securityEvents.list",
  listSessions: "sessions.list",
  listSlaCalendars: "itsm.sla.listCalendars",
  listSlaEvaluations: "itsm.sla.listEvaluations",
  listSlaPolicies: "itsm.sla.listPolicies",
  listSyncRuns: "integration.sync.listRuns",
  listTacacsAccounting: "aaa.tacacs.listAccounting",
  listTacacsClients: "aaa.tacacs.listClients",
  listUsers: "users.list",
  login: "auth.login",
  logout: "auth.logout",
  markProblemKnownError: "itsm.problem.markKnownError",
  me: "auth.me",
  mergeCis: "itsm.cmdb.mergeCis",
  mfaChallenge: "auth.mfaChallenge",
  migrateCustomFieldValues: "itsm.customField.migrateValues",
  orderCatalogItem: "itsm.catalog.order",
  pauseSla: "itsm.sla.pause",
  probeElasticsearch: "search.elasticsearch.probe",
  publishKnowledgeArticle: "itsm.knowledge.publish",
  quarantineIntelDataset: "intel.dataset.quarantine",
  quarantineIntelModel: "intel.model.quarantine",
  reactivateUser: "users.reactivate",
  rebuildElasticsearch: "search.elasticsearch.rebuild",
  reconcileCiCandidate: "itsm.cmdb.reconcileCandidate",
  reconcileElasticsearch: "search.elasticsearch.reconcile",
  reconcileSearch: "search.reconcile",
  recordChangeBackup: "itsm.change.recordBackup",
  recordChangeExecution: "itsm.change.recordExecution",
  recordIntelFeedback: "intel.feedback.record",
  recordProblemRootCause: "itsm.problem.recordRootCause",
  regenerateRecoveryCodes: "auth.regenerateRecoveryCodes",
  registerIntelModel: "intel.model.register",
  registerIntelPrototypeCheckpoint: "intel.prototype.checkpoint.register",
  reindexSearch: "search.reindex",
  rejectApproval: "aaa.approvals.reject",
  removeChangeLink: "itsm.change.removeLink",
  removeCiRelationship: "itsm.cmdb.removeRelationship",
  removeIncidentLink: "itsm.incident.removeLink",
  removeIncidentWatcher: "itsm.incident.removeWatcher",
  reopenIncident: "itsm.incident.reopen",
  reopenProblem: "itsm.problem.reopen",
  reopenRequest: "itsm.request.reopen",
  replayOutbox: "itsm.outbox.replay",
  requestApproval: "aaa.approvals.request",
  requestChangeApproval: "itsm.change.requestApproval",
  requestIntelDecision: "intel.decision.request",
  requestKnowledgeApproval: "itsm.knowledge.requestApproval",
  requestRequestApproval: "itsm.request.requestApproval",
  resolveIncident: "itsm.incident.resolve",
  resolveProblem: "itsm.problem.resolve",
  resolveReconConflict: "itsm.cmdb.resolveReconConflict",
  resolveReview: "integration.review.resolve",
  restartEngine: "app.restartEngine",
  resumeSla: "itsm.sla.resume",
  retryOutboxEvent: "itsm.outbox.retry",
  revokeAllSessions: "sessions.revokeAll",
  revokeChangeApproval: "itsm.change.revokeApproval",
  revokeGenericApproval: "itsm.approval.revoke",
  revokeSession: "sessions.revoke",
  revokeUserSessions: "users.revokeSessions",
  rollbackChange: "itsm.change.rollback",
  rollbackIntelModel: "intel.model.rollback",
  rotateRadiusClientSecret: "aaa.radius.rotateClientSecret",
  rotateSecret: "aaa.secrets.rotate",
  rotateTacacsClientSecret: "aaa.tacacs.rotateClientSecret",
  runIntelChangeRiskGate: "intel.changerisk.gate",
  runIntelComparison: "intel.compare.run",
  runIntelEvaluation: "intel.evaluation.run",
  runIntelPrototype: "intel.prototype.run",
  runSync: "integration.sync.run",
  scheduleChange: "itsm.change.schedule",
  searchQuery: "search.query",
  setAuthPolicy: "policies.setAuth",
  setChangeCustomFieldValue: "itsm.change.setCustomFieldValue",
  setIncidentCustomFieldValue: "itsm.incident.setCustomFieldValue",
  setIntelUseCaseThresholds: "intel.usecase.thresholds.set",
  setRadiusConfig: "aaa.radius.setConfig",
  setSettings: "settings.set",
  setStep4CustomFieldValue: "itsm.cmdb.setCustomFieldValue",
  setTacacsConfig: "aaa.tacacs.setConfig",
  setupFirstAdmin: "auth.setupFirstAdmin",
  setupMfa: "auth.setupMfa",
  startChangePrecheck: "itsm.change.startPrecheck",
  startRequestFulfilment: "itsm.request.startFulfilment",
  submitKnowledgeForReview: "itsm.knowledge.submitForReview",
  suspendUser: "users.suspend",
  testEcaRule: "events.rules.test",
  testGenericConnection: "integration.generic.testConnection",
  testIntegrationConnection: "integration.instance.testConnection",
  transitionChange: "itsm.change.transition",
  transitionCi: "itsm.cmdb.transitionCi",
  transitionIncident: "itsm.incident.transition",
  transitionProblem: "itsm.problem.transition",
  transitionRequest: "itsm.request.transition",
  triageRequest: "itsm.request.triage",
  unlinkProblemIncident: "itsm.problem.unlinkIncident",
  unquarantineIntelDataset: "intel.dataset.unquarantine",
  updateAaaPolicy: "aaa.policies.update",
  updateCatalogItem: "itsm.catalog.update",
  updateChange: "itsm.change.update",
  updateCi: "itsm.cmdb.updateCi",
  updateCustomFieldDefinition: "itsm.customField.updateDefinition",
  updateEcaRule: "events.rules.update",
  updateGroup: "aaa.groups.update",
  updateIncident: "itsm.incident.update",
  updateIntegrationInstance: "integration.instance.update",
  updateKnowledgeArticle: "itsm.knowledge.update",
  updateProblem: "itsm.problem.update",
  updateProblemActionItem: "itsm.problem.updateActionItem",
  updateRadiusClient: "aaa.radius.updateClient",
  updateRequestTask: "itsm.request.updateTask",
  updateRole: "roles.update",
  updateSearchMapping: "search.mappings.update",
  updateSlaCalendar: "itsm.sla.updateCalendar",
  updateSlaPolicy: "itsm.sla.updatePolicy",
  updateTacacsClient: "aaa.tacacs.updateClient",
  updateUser: "users.update",
  validateMapping: "integration.mapping.validate",
  verifyAuditChain: "audit.verifyChain",
  verifyChange: "itsm.change.verify",
  verifyMfaSetup: "auth.verifyMfaSetup",
};

let nextId = 1;

/** One engine call over the same-origin web bridge. */
async function invokeWeb<T>(
  method: MoleculeMethod,
  params?: Record<string, unknown>,
): Promise<ApiResult<T>> {
  const id = nextId++;
  let res: Response;
  try {
    res = await fetch("/api/rpc", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ jsonrpc: "2.0", id, method, params: params ?? {} }),
    });
  } catch {
    return fail("AUTH_SERVICE_UNAVAILABLE", UNAVAILABLE);
  }
  if (!res.ok) {
    return fail(
      "AUTH_SERVICE_UNAVAILABLE",
      `Web server returned HTTP ${res.status}.`,
    );
  }
  let body: unknown;
  try {
    body = await res.json();
  } catch {
    return fail("UNKNOWN", "Web server returned an unreadable response.");
  }
  const rpc = body as {
    result?: ApiResult<T>;
    error?: { code: number; message: string };
  } | null;
  if (!rpc || typeof rpc !== "object") {
    return fail("UNKNOWN", "Web server returned an unexpected response.");
  }
  if (rpc.error) {
    // JSON-RPC error (unknown method, malformed request): the
    // engine refused the call. Honest failure, same shape as
    // the Electron path returns for a refused call.
    return fail("UNKNOWN", rpc.error.message || "Engine method failed.");
  }
  if (rpc.result && typeof rpc.result === "object" && "ok" in rpc.result) {
    // The engine's ApiResult envelope, verbatim.
    return rpc.result;
  }
  return fail("UNKNOWN", "Web server returned an unexpected response.");
}

/**
 * Build a MoleculeApi backed by POST /api/rpc (same origin).
 * Every method on the interface forwards with its mapped engine
 * method name; the Electron preload bridge is untouched.
 */
export function createWebBridge(): MoleculeApi {
  const api = {} as Record<string, unknown>;
  for (const [name, method] of Object.entries(METHOD_MAP)) {
    api[name] = (params?: Record<string, unknown>) =>
      invokeWeb(method as MoleculeMethod, params);
  }
  return api as unknown as MoleculeApi;
}
