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
  advanceWorkflow: "workflow.advance",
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
  cancelWorkflow: "workflow.cancel",
  changePassword: "auth.changePassword",
  checkChangeConflicts: "itsm.change.checkConflicts",
  checkWorkflowStep: "workflow.checkStep",
  // ----- ITSM Step 16: local Relay
  getRelayHealth: "relay.health",
  startRelayWorker: "relay.worker.start",
  submitRelayJob: "relay.job.submit",
  getRelayJob: "relay.job.get",
  listRelayJobs: "relay.job.list",
  cancelRelayJob: "relay.job.cancel",
  createRelayGroup: "relay.group.create",
  listRelayGroups: "relay.group.list",
  getRelayGroup: "relay.group.get",
  addRelayGroupMember: "relay.group.addMember",
  removeRelayGroupMember: "relay.group.removeMember",
  suspendRelayGroup: "relay.group.suspend",
  revokeRelayGroup: "relay.group.revoke",
  registerRelayNode: "relay.node.register",
  listRelayNodes: "relay.node.list",
  getRelayNode: "relay.node.get",
  suspendRelayNode: "relay.node.suspend",
  revokeRelayNode: "relay.node.revoke",
  trustRelayHostKey: "relay.hostkey.trust",
  listRelayHostKeys: "relay.hostkey.list",
  rotateRelayHostKey: "relay.hostkey.rotate",
  revokeRelayHostKey: "relay.hostkey.revoke",
  listRelayEvidence: "relay.evidence.list",
  getRelayEvidence: "relay.evidence.get",
  getRelayEvidenceChunk: "relay.evidence.getChunk",
  deleteRelayEvidence: "relay.evidence.delete",
  createRelayEndpoint: "relay.endpoint.create",
  listRelayEndpoints: "relay.endpoint.list",
  getRelayEndpoint: "relay.endpoint.get",
  updateRelayEndpoint: "relay.endpoint.update",
  retireRelayEndpoint: "relay.endpoint.retire",
  setRelayPlatformFacts: "relay.device.setPlatformFacts",
  getRelayPlatformFacts: "relay.device.getPlatformFacts",
  setRelayCredential: "relay.device.setCredential",
  listRelayCredentials: "relay.device.listCredentials",
  revokeRelayCredential: "relay.device.revokeCredential",
  compareRelayBaseline: "relay.device.compareBaseline",
  listRelayCapabilities: "relay.platform.listCapabilities",
  setRelayCapability: "relay.platform.setCapability",
  // ----- ITSM Step 17: pre/post checks + TextFSM templates
  createCheckPack: "checks.pack.create",
  getCheckPack: "checks.pack.get",
  listCheckPacks: "checks.pack.list",
  updateCheckPack: "checks.pack.update",
  publishCheckPack: "checks.pack.publish",
  retireCheckPack: "checks.pack.retire",
  testCheckPack: "checks.pack.test",
  runPrecheck: "checks.precheck.run",
  runVerify: "checks.verify.run",
  executeCheckRollback: "checks.rollback.execute",
  getCheckRun: "checks.run.get",
  listCheckRuns: "checks.run.list",
  createTextFsmTemplate: "textfsm.template.create",
  getTextFsmTemplate: "textfsm.template.get",
  listTextFsmTemplates: "textfsm.template.list",
  updateTextFsmTemplate: "textfsm.template.update",
  publishTextFsmTemplate: "textfsm.template.publish",
  retireTextFsmTemplate: "textfsm.template.retire",
  validateTextFsmTemplate: "textfsm.template.validate",
  testParseTextFsmTemplate: "textfsm.template.testParse",
  getTextFsmCoverage: "textfsm.coverage",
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
  createWorkflowDefinition: "workflow.definition.create",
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
  vaultStatus: "vault.status",
  vaultListSecrets: "vault.secrets.list",
  vaultCreateSecret: "vault.secrets.create",
  vaultRotateSecret: "vault.secrets.rotate",
  vaultRevokeSecret: "vault.secrets.revoke",
  vaultDeleteSecret: "vault.secrets.delete",
  vaultListBindings: "vault.bindings.list",
  vaultBind: "vault.bindings.bind",
  vaultUnbind: "vault.bindings.unbind",
  vaultTestSecret: "vault.testSecret",
  vaultKekRotate: "vault.kek.rotate",
  vaultDegradedAcknowledge: "vault.degraded.acknowledge",
  vaultAuditList: "vault.audit.list",
  deleteUser: "users.delete",
  deprecateCustomFieldDefinition: "itsm.customField.deprecateDefinition",
  deprecateIntelModel: "intel.model.deprecate",
  describeWorkflow: "workflow.describe",
  disableEcaRule: "events.rules.disable",
  disableElasticsearch: "search.elasticsearch.disable",
  disableRadiusClient: "aaa.radius.disableClient",
  disableTacacsClient: "aaa.tacacs.disableClient",
  disableWorkflowDefinition: "workflow.definition.disable",
  discardOutboxEvent: "itsm.outbox.discard",
  discoverCapabilities: "integration.capabilities.discover",
  dispatchOutbox: "itsm.outbox.dispatch",
  dryRunChange: "itsm.change.dryRun",
  dryRunGeneric: "integration.generic.dryRun",
  enableEcaRule: "events.rules.enable",
  enableWorkflowDefinition: "workflow.definition.enable",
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
  getWorkflowCatalog: "workflow.catalog.get",
  getWorkflowDefinition: "workflow.definition.get",
  getWorkflowInstance: "workflow.getInstance",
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
  listInventory: "inventory.list",
  createInventory: "inventory.create",
  updateInventory: "inventory.update",
  observeInventory: "inventory.observe",
  deleteInventory: "inventory.delete",
  listQapps: "qapp.definition.list",
  getQapp: "qapp.definition.get",
  createQapp: "qapp.definition.create",
  updateQapp: "qapp.definition.update",
  publishQapp: "qapp.definition.publish",
  deprecateQapp: "qapp.definition.deprecate",
  runQapp: "qapp.run",
  listQappRuns: "qapp.run.list",
  describeQappSchema: "qapp.schema.describe",
  listAssurance: "assurance.definition.list",
  getAssurance: "assurance.definition.get",
  createAssurance: "assurance.definition.create",
  updateAssurance: "assurance.definition.update",
  publishAssurance: "assurance.definition.publish",
  runAssurance: "assurance.run",
  listAssuranceRuns: "assurance.run.list",
  createAssuranceSchedule: "assurance.schedule.create",
  listAssuranceSchedules: "assurance.schedule.list",
  sweepAssuranceSchedules: "assurance.schedule.sweep",
  exportAssurance: "assurance.definition.export",
  importAssurance: "assurance.definition.import",
  listGitRepos: "git.repo.list",
  getGitRepo: "git.repo.get",
  createGitRepo: "git.repo.create",
  updateGitRepo: "git.repo.update",
  archiveGitRepo: "git.repo.archive",
  unarchiveGitRepo: "git.repo.unarchive",
  deleteGitRepo: "git.repo.delete",
  listGitTree: "git.tree.list",
  getGitFile: "git.file.get",
  listGitCommits: "git.commit.list",
  getGitCommit: "git.commit.get",
  getGitDiff: "git.diff.get",
  listGitRefs: "git.ref.list",
  listGitProtection: "git.protection.list",
  setGitProtection: "git.protection.set",
  listGitPushOperations: "git.push_operations.list",
  getGitCloneInfo: "git.clone_info",
  exportGitConsumer: "git.consumer.export",
  importGitConsumerDraft: "git.consumer.import_draft",
  listGitConsumerPins: "git.consumer.pins",
  createGitBackup: "git.backup.create",
  listGitBackups: "git.backup.list",
  restoreGitBackup: "git.backup.restore",
  runGitGc: "git.gc",
  listGitQuarantine: "git.quarantine.list",
  purgeGitQuarantine: "git.quarantine.purge",
  sotSiteList: "sot.site.list",
  sotSiteGet: "sot.site.get",
  sotSiteCreate: "sot.site.create",
  sotSiteUpdate: "sot.site.update",
  sotSiteDelete: "sot.site.delete",
  sotDeviceList: "sot.device.list",
  sotDeviceGet: "sot.device.get",
  sotDeviceCreate: "sot.device.create",
  sotDeviceUpdate: "sot.device.update",
  sotDeviceDelete: "sot.device.delete",
  sotInterfaceList: "sot.interface.list",
  sotInterfaceGet: "sot.interface.get",
  sotInterfaceCreate: "sot.interface.create",
  sotInterfaceUpdate: "sot.interface.update",
  sotInterfaceDelete: "sot.interface.delete",
  sotPrefixList: "sot.prefix.list",
  sotPrefixGet: "sot.prefix.get",
  sotPrefixCreate: "sot.prefix.create",
  sotPrefixUpdate: "sot.prefix.update",
  sotPrefixDelete: "sot.prefix.delete",
  sotIpList: "sot.ip.list",
  sotIpGet: "sot.ip.get",
  sotIpCreate: "sot.ip.create",
  sotIpUpdate: "sot.ip.update",
  sotIpDelete: "sot.ip.delete",
  sotVlanList: "sot.vlan.list",
  sotVlanGet: "sot.vlan.get",
  sotVlanCreate: "sot.vlan.create",
  sotVlanUpdate: "sot.vlan.update",
  sotVlanDelete: "sot.vlan.delete",
  sotVrfList: "sot.vrf.list",
  sotVrfGet: "sot.vrf.get",
  sotVrfCreate: "sot.vrf.create",
  sotVrfUpdate: "sot.vrf.update",
  sotVrfDelete: "sot.vrf.delete",
  sotCustomFieldList: "sot.customField.list",
  sotCustomFieldCreate: "sot.customField.create",
  sotCustomFieldDelete: "sot.customField.delete",
  sotCustomFieldSetValue: "sot.customField.setValue",
  sotTagList: "sot.tag.list",
  sotTagCreate: "sot.tag.create",
  sotTagAssign: "sot.tag.assign",
  sotTagUnassign: "sot.tag.unassign",
  sotProvenanceList: "sot.provenance.list",
  sotObservedList: "sot.observed.list",
  sotSnapshotList: "sot.snapshot.list",
  sotSnapshotCreate: "sot.snapshot.create",
  sotExport: "sot.export",
  spineChangesetCreate: "spine.changeset.create",
  spineChangesetList: "spine.changeset.list",
  spineChangesetGet: "spine.changeset.get",
  spineChangesetPlan: "spine.changeset.plan",
  spineChangesetSubmit: "spine.changeset.submit",
  spineChangesetApprove: "spine.changeset.approve",
  spineChangesetReject: "spine.changeset.reject",
  spineChangesetCancel: "spine.changeset.cancel",
  spineTargetList: "spine.target.list",
  spineRunStart: "spine.run.start",
  spineRunList: "spine.run.list",
  spineRunGet: "spine.run.get",
  spineRunReconcile: "spine.run.reconcile",
  spineLeaseList: "spine.lease.list",
  spineLeaseRelease: "spine.lease.release",
  spineJournalList: "spine.journal.list",
  spineReconcile: "spine.reconcile",
  spineDriverList: "spine.driver.list",
  gitopsPipelineCreate: "gitops.pipeline.create",
  gitopsPipelineList: "gitops.pipeline.list",
  gitopsPipelineGet: "gitops.pipeline.get",
  gitopsReconcile: "gitops.reconcile",
  gitopsExecute: "gitops.execute",
  gitopsFinalize: "gitops.finalize",
  gitopsStatus: "gitops.status",
  gitopsPolicyGet: "gitops.policy.get",
  gitopsPolicySet: "gitops.policy.set",
  gitopsIntentValidate: "gitops.intent.validate",
  gitopsIntentCommit: "gitops.intent.commit",
  gitopsPrList: "gitops.pr.list",
  gitopsPrGet: "gitops.pr.get",
  gitopsPrComment: "gitops.pr.comment",
  gitopsPrClose: "gitops.pr.close",
  adapterTypeList: "adapter.type.list",
  adapterList: "adapter.list",
  adapterGet: "adapter.get",
  adapterCreate: "adapter.create",
  adapterUpdate: "adapter.update",
  adapterDelete: "adapter.delete",
  adapterHealthCheck: "adapter.health.check",
  adapterSync: "adapter.sync",
  adapterBindingList: "adapter.binding.list",
  adapterConflictList: "adapter.conflict.list",
  adapterCustomFieldRegistryList: "adapter.customFieldRegistry.list",
  adapterConflictResolve: "adapter.conflict.resolve",
  adapterSyncRunList: "adapter.syncRun.list",
  adapterItsmTicketList: "adapter.itsm.ticket.list",
  adapterItsmTicketGet: "adapter.itsm.ticket.get",
  adapterItsmApprovalList: "adapter.itsm.approval.list",
  adapterItsmActivityList: "adapter.itsm.activity.list",
  adapterItsmStageRequest: "adapter.itsm.stage.request",
  adapterItsmStageDecide: "adapter.itsm.stage.decide",
  adapterItsmComment: "adapter.itsm.comment",
  adapterItsmApprovalDecide: "adapter.itsm.approval.decide",
  adapterItsmWiringCreate: "adapter.itsm.wiring.create",
  adapterItsmWiringList: "adapter.itsm.wiring.list",
  adapterItsmWiringDelete: "adapter.itsm.wiring.delete",
  adapterItsmTriggerList: "adapter.itsm.trigger.list",
  adapterItsmTriggerDecide: "adapter.itsm.trigger.decide",
  adapterItsmTriggerTick: "adapter.itsm.trigger.tick",
  adapterCronList: "adapter.cron.list",
  adapterCronCreate: "adapter.cron.create",
  adapterCronUpdate: "adapter.cron.update",
  adapterCronDelete: "adapter.cron.delete",
  adapterCronRunNow: "adapter.cron.runNow",
  adapterWebhookGet: "adapter.webhook.get",
  adapterWebhookCreateOrRotate: "adapter.webhook.createOrRotate",
  adapterWebhookDisable: "adapter.webhook.disable",
  adapterWebhookTest: "adapter.webhook.test",
  discoverySubnetScan: "discovery.subnet.scan",
  discoverySubnetList: "discovery.subnet.list",
  discoverySubnetImport: "discovery.subnet.import",
  discoveryCsvImport: "discovery.csv.import",
  vaultSecretsList: "vault.secrets.list",
  configVarSetList: "config.varSet.list",
  configVarSetCreate: "config.varSet.create",
  configVarSetUpdate: "config.varSet.update",
  configVarSetDelete: "config.varSet.delete",
  configRenderCreate: "config.render.create",
  configRenderList: "config.render.list",
  configRenderGet: "config.render.get",
  configDriftCreate: "config.drift.create",
  configDriftList: "config.drift.list",
  configDriftGet: "config.drift.get",
  configPropose: "config.propose",
  pushStatus: "push.status",
  pushKillSwitchSet: "push.killSwitch.set",
  pushLabDeviceUpsert: "push.labDevice.upsert",
  pushLabDeviceList: "push.labDevice.list",
  pushRecordList: "push.record.list",
  automationStatus: "automation.status",
  automationPlanCreate: "automation.plan.create",
  automationPlanList: "automation.plan.list",
  automationPlanGet: "automation.plan.get",
  automationRecordList: "automation.record.list",
  writebackStatus: "writeback.status",
  writebackFieldRegister: "writeback.field.register",
  writebackFieldList: "writeback.field.list",
  writebackBindingConfirm: "writeback.binding.confirm",
  writebackBindingList: "writeback.binding.list",
  writebackBindingRevoke: "writeback.binding.revoke",
  writebackProbe: "writeback.probe",
  writebackLabObjectUpsert: "writeback.labObject.upsert",
  writebackProposalCreate: "writeback.proposal.create",
  writebackProposalList: "writeback.proposal.list",
  writebackProposalGet: "writeback.proposal.get",
  writebackOutboxList: "writeback.outbox.list",
  writebackReconcile: "writeback.reconcile",
  writebackCompensate: "writeback.compensate",
  discoveryStatus: "discovery.status",
  discoveryScopeCreate: "discovery.scope.create",
  discoveryScopeList: "discovery.scope.list",
  discoveryScopeGet: "discovery.scope.get",
  discoveryScopeSign: "discovery.scope.sign",
  discoveryLabTargetUpsert: "discovery.labTarget.upsert",
  discoveryRunCreate: "discovery.run.create",
  discoveryRunList: "discovery.run.list",
  discoveryRunGet: "discovery.run.get",
  discoveryDraftList: "discovery.draft.list",
  discoveryDraftGet: "discovery.draft.get",
  discoveryDraftPromote: "discovery.draft.promote",
  discoveryDraftReject: "discovery.draft.reject",
  queenStatus: "queen.status",
  queenKillSwitchSet: "queen.killSwitch.set",
  queenSubscriptionCreate: "queen.subscription.create",
  queenSubscriptionList: "queen.subscription.list",
  queenSubscriptionSetEnabled: "queen.subscription.setEnabled",
  queenEventPublish: "queen.event.publish",
  queenEventList: "queen.event.list",
  queenEventGet: "queen.event.get",
  queenDeliveryClaim: "queen.delivery.claim",
  queenDeliveryAck: "queen.delivery.ack",
  queenDeliveryNack: "queen.delivery.nack",
  queenDeliveryList: "queen.delivery.list",
  queenDlqList: "queen.dlq.list",
  queenDlqRequeue: "queen.dlq.requeue",
  queenReplay: "queen.replay",
  transportStatus: "transport.status",
  transportSettingsSet: "transport.settings.set",
  transportChangesList: "transport.changes.list",
  createApiToken: "api.token.create",
  listApiTokens: "api.token.list",
  revokeApiToken: "api.token.revoke",
  revokeAllApiTokens: "api.token.revokeAll",
  releaseApiTokenQuarantine: "api.token.releaseQuarantine",
  getApiTokenPolicy: "api.token.policy.get",
  setApiTokenPolicy: "api.token.policy.set",
  getApiPosture: "api.posture.get",
  setApiPosture: "api.posture.set",
  listWorkflowDefinitions: "workflow.definition.list",
  listWorkflowInstances: "workflow.listInstances",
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
  processWorkflowTimers: "workflow.processTimers",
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
  signalWorkflow: "workflow.signal",
  setupFirstAdmin: "auth.setupFirstAdmin",
  setupMfa: "auth.setupMfa",
  startChangePrecheck: "itsm.change.startPrecheck",
  startWorkflow: "workflow.start",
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
  updateBeginMaintenance: "update.begin_maintenance",
  updateCatalogItem: "itsm.catalog.update",
  updateChange: "itsm.change.update",
  updateCheck: "update.check",
  updateCi: "itsm.cmdb.updateCi",
  updateCustomFieldDefinition: "itsm.customField.updateDefinition",
  updateEcaRule: "events.rules.update",
  updateGroup: "aaa.groups.update",
  updateHandover: "update.handover",
  updateHealth: "update.health",
  updateIncident: "itsm.incident.update",
  updateIntegrationInstance: "integration.instance.update",
  updateKnowledgeArticle: "itsm.knowledge.update",
  updatePrepare: "update.prepare",
  updateProblem: "itsm.problem.update",
  updateProblemActionItem: "itsm.problem.updateActionItem",
  updateRadiusClient: "aaa.radius.updateClient",
  updateRecordOutcome: "update.record_outcome",
  updateRequestTask: "itsm.request.updateTask",
  updateRole: "roles.update",
  updateRollbackDecision: "update.rollback_decision",
  updateRun: "app.updateRun",
  updateSearchMapping: "search.mappings.update",
  updateSetStage: "update.set_stage",
  updateSlaCalendar: "itsm.sla.updateCalendar",
  updateSlaPolicy: "itsm.sla.updatePolicy",
  updateStatus: "update.status",
  updateTacacsClient: "aaa.tacacs.updateClient",
  updateUser: "users.update",
  updateWorkflowDefinition: "workflow.definition.update",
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

// ---------------------------------------------------------------------------
// Docker adapter #35 — updater sidecar probe (plan D2/D8).
//
// `app.updaterStatus` is intercepted by scripts/web-server.mjs (auth.me
// verified, then sidecar GET /status forwarded); it is deliberately NOT
// a MoleculeApi method — the Electron bridge has no sidecar, and adding
// it there would fake a capability. The renderer API layer
// (lib/api.ts) exposes it only on the web path and returns a structured
// NOT_WEB_MODE unavailable on Electron.
// ---------------------------------------------------------------------------

/** Sidecar-witnessed Admin approval (single-use, 30-minute expiry). */
export interface UpdaterApproval {
  approvedBy?: string;
  approver?: string;
  expiresAt?: string;
  operationId?: string;
  candidateCommit?: string;
  consumed?: boolean;
  [key: string]: unknown;
}

/**
 * Updater self-swap (#80): one GUI update pulls, rebuilds the
 * updater itself, hands over to it, health-checks it, prunes and
 * promotes. Reported inside `app.updaterStatus`; it can be active
 * while no engine operation is running (`runningOperationId`
 * null), so the panel must poll on `active` alone. Its `logTail`
 * is already merged into the top-level `logTail` server-side.
 */
export interface UpdaterSelfswap {
  active?: boolean;
  /** pull | build-updater | handover | health | prune | promote |
   *  rolled-back | operator-recovery */
  phase?: string | null;
  operationId?: string | null;
  candidateCommit?: string | null;
  logTail?: string[];
  error?: string | null;
  needsOperator?: boolean;
  [key: string]: unknown;
}

/** `app.updaterStatus` result (web-server interception of sidecar /status). */
export interface UpdaterStatus {
  available: boolean;
  unavailable?: boolean;
  code?: string;
  reason?: string;
  /** Deployed commit: sidecar journal truth when reported, else
   *  the image-baked MOLECULE_COMMIT fallback. */
  currentCommit?: string | null;
  deployedCommit?: string | null;
  /** Trusted Ed25519 public-key fingerprint, when adopted. */
  publicKeyFingerprint?: string | null;
  /** D10 Tier 3: permanent flag when provenance is unproven. */
  baselineUnverified?: boolean;
  approval?: UpdaterApproval | null;
  /** Live stage/state while a run is executing, when reported. */
  stage?: string;
  state?: string;
  operationId?: string | null;
  /** Operation the sidecar is executing right now, if any. This
   *  (not the engine row alone) is what makes the panel "running"
   *  from acceptance, while the row is still `verifying`. */
  runningOperationId?: string | null;
  provisional?: boolean;
  lastResult?: { operationId?: string; outcome?: string; error?: string } | null;
  lastExecuteFailure?: { operationId?: string | null; phase?: string | null; error?: string | null } | null;
  gated?: boolean;
  gatePresent?: boolean | null;
  /** Operator recovery required (gated/crash/tail) + recorded cause. */
  needsOperator?: boolean;
  needsOperatorCause?: string | null;
  /** Updater self-swap state (#80), when reported. */
  selfswap?: UpdaterSelfswap | null;
  /** Bounded scrubbed live log tail while a run executes (#35);
   *  self-swap phase logs are merged in here server-side (#80). */
  logTail?: string[];
  logOperationId?: string | null;
  [key: string]: unknown;
}

/**
 * `app.updateRun` result in Docker/web mode: acceptance is immediate
 * and asynchronous (the UI polls update.status), unlike the Electron
 * supervisor's blocking terminal outcome.
 */
export interface DockerUpdateRunResult {
  accepted: boolean;
  /** True when a run was already executing before witnessing:
   *  accepted=true only when it is this same operation; a
   *  different running operation is a structured 409 conflict
   *  (code ALREADY_RUNNING, status 409) and nothing was witnessed. */
  alreadyRunning?: boolean;
  unavailable?: boolean;
  code?: string;
  status?: number;
  reason?: string;
  operationId?: string;
  runningOperationId?: string | null;
  candidateCommit?: string;
  approval?: UpdaterApproval | null;
  stage?: string;
  state?: string;
}

/** Probe updater availability. Web path only; session injected by api.ts. */
export function invokeUpdaterStatus(
  sessionId: string,
): Promise<ApiResult<UpdaterStatus>> {
  return invokeWeb<UpdaterStatus>(
    "app.updaterStatus" as MoleculeMethod,
    { sessionId },
  );
}

/** `app.operatorRecover` result: evidence-bound operator recovery
 *  (terminalize crash-interrupted / finalize healthy candidate /
 *  terminal-gate reconcile / bootstrap re-attest), proxied by the
 *  web-server with update:admin verification. */
export interface OperatorRecoverResult {
  recovered: boolean;
  unavailable?: boolean;
  code?: string;
  reason?: string;
  operationId?: string;
  operationState?: string;
  finalizedHealthyCandidate?: boolean;
  terminalizedCrashInterrupted?: boolean;
  [key: string]: unknown;
}

export function invokeOperatorRecover(
  sessionId: string,
  operationId?: string,
): Promise<ApiResult<OperatorRecoverResult>> {
  return invokeWeb<OperatorRecoverResult>(
    "app.operatorRecover" as MoleculeMethod,
    { sessionId, acknowledge: true, ...(operationId ? { operationId } : {}) },
  );
}
