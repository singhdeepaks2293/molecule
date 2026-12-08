/**
 * ITSM Step 4 — renderer API adapter (Track B).
 *
 * This is the SINGLE wiring point between the Step 4 pages and the
 * engine. Pages call these functions; they never touch
 * `window.molecule` directly.
 *
 * CONTRACT STATUS — READ BEFORE EDITING: the contract is now the
 * LIVE ENGINE (Track A: migration v4 commit 7e9e326, engine
 * commit 135d93a, fixes commit f90387e), probed 2026-12-01 via six
 * stdio JSON-RPC runs against the real binary. Method names are
 * the dotted engine names (`itsm.problem.list`, …) exposed through
 * `src/preload/preload.ts` and typed in `src/renderer/lib/api.ts`
 * (wrappers) and `src/shared/ipc.ts` (`MoleculeApi`); the record
 * shapes in `itsmStep4.ts` match the engine serializers exactly.
 * Every call here goes through `getApi()`:
 *
 *  1. lists return bare arrays from the engine (no envelope);
 *     this adapter wraps them as `{ rows, total }` for the pages;
 *  2. sub-object mutations (`addActionItem`, `addEvidence`,
 *     `addComment`, `updateActionItem`, `updateTask`,
 *     `addAttachment`) return the FULL parent record, not the
 *     sub-object — pages re-render from the returned record;
 *  3. deletes require a `reason` and return `{ id, number,
 *     deleted: true }`;
 *  4. user references (`ownerId`, `verifiedBy`, `reviewerId`, …)
 *     are usernames, not UUIDs;
 *  5. every successful mutation bumps `version` — pages must use
 *     the version from the latest response;
 *  6. design preview (VITE_DESIGN_PREVIEW=1) returns the labelled
 *     PREVIEW_* rows from `itsmStep4.ts` without calling the
 *     engine; preview MUTATIONS are handled locally by the pages
 *     (as Incidents.tsx does), exactly as before.
 *
 * SLA updates, probed live (2026-12-01, Track A v6): the UNKNOWN
 * "Internal engine error" Track B first reported is FIXED — the
 * v6 migration adds the `updated_by` column the UPDATEs write, and
 * updatePolicy (warningPercent 75->80) and updateCalendar both
 * succeed. But the updates are PARTIAL writes: updatePolicy writes
 * only name + the three minute maps + warningPercent; updateCalendar
 * writes only dstTransitions + workingHours + holidays. Fields the
 * engine does not write are disabled in the edit forms (Sla.tsx)
 * and are not sent on update, so nothing is silently dropped.
 */
import {
  fail,
  ok,
  type ApiResult,
  type GenericApproval,
  type MoleculeApi,
} from "../../shared/ipc";
import { getApi, isDesignPreview } from "./api";
import {
  PREVIEW_CATALOG_ITEMS,
  PREVIEW_CIS,
  PREVIEW_CI_RELATIONSHIPS,
  PREVIEW_KNOWLEDGE,
  PREVIEW_KNOWLEDGE_ARTICLE,
  PREVIEW_KNOWLEDGE_REVISIONS,
  PREVIEW_PROBLEM,
  PREVIEW_PROBLEMS,
  PREVIEW_REQUEST,
  PREVIEW_REQUESTS,
  PREVIEW_SLA_CALENDARS,
  PREVIEW_SLA_EVALUATIONS,
  PREVIEW_SLA_POLICIES,
  type CatalogCategoryCount,
  type CatalogItem,
  type CiBlastRadiusResult,
  type CiClassDefinition,
  type CiDuplicateResult,
  type CiTopologyResult,
  type CmdbReconConflict,
  type ConfigurationItem,
  type KnowledgeArticle,
  type KnowledgeRevision,
  type Problem,
  type ProblemActivity,
  type ProblemRecurrence,
  type RequestActivity,
  type RequestAttachment,
  type ServiceRequest,
  type SlaCalendar,
  type SlaEvaluation,
  type SlaPolicy,
} from "./itsmStep4";

/** Request shape for one engine method, without the session id
 *  (injected by `lib/api.ts`). */
type ApiReq<K extends keyof MoleculeApi> = Omit<
  Parameters<NonNullable<MoleculeApi[K]>>[0],
  "sessionId"
>;

export interface Step4List<T> {
  rows: T[];
  total: number;
}

/** Identify a record reference: `PRB-000001` / `REQ-…` / `CI-…` /
 *  `KB-…` numbers go as `number`; anything else (a UUID) goes as
 *  `id`, mirroring how `getIncident`/`getChange` accept both. */
function refFor(numberOrId: string): Record<string, string> {
  return /^[A-Z]{3}-\d+$/.test(numberOrId)
    ? { number: numberOrId }
    : { id: numberOrId };
}

async function listStep4<T>(
  previewRows: T[],
  call: () => Promise<ApiResult<T[]>>,
): Promise<ApiResult<Step4List<T>>> {
  if (isDesignPreview) {
    return ok({ rows: previewRows, total: previewRows.length });
  }
  const res = await call();
  if (!res.ok) return fail(res.error.code, res.error.message);
  return ok({ rows: res.data, total: res.data.length });
}

function previewGet<T extends { number: string }>(
  rows: T[],
  number: string,
  label: string,
): Promise<ApiResult<T>> {
  const found = rows.find((r) => r.number === number);
  return Promise.resolve(
    found
      ? ok(found)
      : fail<T>("UNKNOWN", `No ${label} ${number} exists in the preview data.`),
  );
}

/* ---------- Generic approvals ---------- */

export const step4Approvals = {
  list: (filters?: ApiReq<"listGenericApprovals">) =>
    listStep4<GenericApproval>([], () =>
      getApi().listGenericApprovals(filters ?? {}),
    ),
  get: (id: string) => getApi().getGenericApproval({ id }),
  decide: (req: ApiReq<"decideGenericApproval">) =>
    getApi().decideGenericApproval(req),
  revoke: (req: ApiReq<"revokeGenericApproval">) =>
    getApi().revokeGenericApproval(req),
};

/* ---------- Problems ---------- */

export const step4Problems = {
  list: (filters?: ApiReq<"listProblems">) =>
    listStep4<Problem>(PREVIEW_PROBLEMS, () =>
      getApi().listProblems(filters ?? {}),
    ),
  get: (number: string) =>
    isDesignPreview
      ? previewGet(PREVIEW_PROBLEMS, number, "problem")
      : getApi().getProblem(refFor(number)),
  create: (req: ApiReq<"createProblem">) => getApi().createProblem(req),
  createFromIncidents: (req: ApiReq<"createProblemFromIncidents">) =>
    getApi().createProblemFromIncidents(req),
  update: (req: ApiReq<"updateProblem">) => getApi().updateProblem(req),
  transition: (req: ApiReq<"transitionProblem">) =>
    getApi().transitionProblem(req),
  resolve: (req: ApiReq<"resolveProblem">) => getApi().resolveProblem(req),
  close: (req: ApiReq<"closeProblem">) => getApi().closeProblem(req),
  reopen: (req: ApiReq<"reopenProblem">) => getApi().reopenProblem(req),
  cancel: (req: ApiReq<"cancelProblem">) => getApi().cancelProblem(req),
  assign: (req: ApiReq<"assignProblem">) => getApi().assignProblem(req),
  recordRootCause: (req: ApiReq<"recordProblemRootCause">) =>
    getApi().recordProblemRootCause(req),
  markKnownError: (req: ApiReq<"markProblemKnownError">) =>
    getApi().markProblemKnownError(req),
  addWorkaround: (req: ApiReq<"addProblemWorkaround">) =>
    getApi().addProblemWorkaround(req),
  linkIncident: (req: ApiReq<"linkProblemIncident">) =>
    getApi().linkProblemIncident(req),
  unlinkIncident: (req: ApiReq<"unlinkProblemIncident">) =>
    getApi().unlinkProblemIncident(req),
  linkChange: (req: ApiReq<"linkProblemChange">) =>
    getApi().linkProblemChange(req),
  recurrence: (req: ApiReq<"getProblemRecurrence">) => {
    if (isDesignPreview) {
      return Promise.resolve(
        ok<ProblemRecurrence>({
          problemId: PREVIEW_PROBLEM.id,
          number: PREVIEW_PROBLEM.number,
          incidentCount: PREVIEW_PROBLEM.linkedIncidents.length,
          incidents: PREVIEW_PROBLEM.linkedIncidents,
        }),
      );
    }
    return getApi().getProblemRecurrence(req);
  },
  /** Action items and evidence are EMBEDDED in the problem record
   *  — there are no list endpoints; read them off `get`. */
  addActionItem: (req: ApiReq<"addProblemActionItem">) =>
    getApi().addProblemActionItem(req),
  updateActionItem: (req: ApiReq<"updateProblemActionItem">) =>
    getApi().updateProblemActionItem(req),
  addEvidence: (req: ApiReq<"addProblemEvidence">) =>
    getApi().addProblemEvidence(req),
  /** Comments return the FULL problem (no separate work-note
   *  method exists for problems; visibility is `internal` or
   *  `requester-visible` only). */
  addComment: (req: ApiReq<"addProblemComment">) =>
    getApi().addProblemComment(req),
  listActivities: (req: ApiReq<"listProblemActivities">) => {
    if (isDesignPreview) return Promise.resolve(ok<ProblemActivity[]>([]));
    return getApi().listProblemActivities(req);
  },
  delete: (req: ApiReq<"deleteProblem">) => getApi().deleteProblem(req),
  createKnowledgeDraft: (req: ApiReq<"createProblemKnowledgeDraft">) =>
    getApi().createProblemKnowledgeDraft(req),
};

/* ---------- Service requests ---------- */

export const step4Requests = {
  list: (filters?: ApiReq<"listRequests">) =>
    listStep4<ServiceRequest>(PREVIEW_REQUESTS, () =>
      getApi().listRequests(filters ?? {}),
    ),
  get: (number: string) =>
    isDesignPreview
      ? previewGet(PREVIEW_REQUESTS, number, "request")
      : getApi().getRequest(refFor(number)),
  create: (req: ApiReq<"createRequest">) => getApi().createRequest(req),
  transition: (req: ApiReq<"transitionRequest">) =>
    getApi().transitionRequest(req),
  triage: (req: ApiReq<"triageRequest">) => getApi().triageRequest(req),
  requestApproval: (req: ApiReq<"requestRequestApproval">) =>
    getApi().requestRequestApproval(req),
  decideApproval: (req: ApiReq<"decideRequestApproval">) =>
    getApi().decideRequestApproval(req),
  startFulfilment: (req: ApiReq<"startRequestFulfilment">) =>
    getApi().startRequestFulfilment(req),
  updateTask: (req: ApiReq<"updateRequestTask">) =>
    getApi().updateRequestTask(req),
  fulfil: (req: ApiReq<"fulfilRequest">) => getApi().fulfilRequest(req),
  close: (req: ApiReq<"closeRequest">) => getApi().closeRequest(req),
  reopen: (req: ApiReq<"reopenRequest">) => getApi().reopenRequest(req),
  cancel: (req: ApiReq<"cancelRequest">) => getApi().cancelRequest(req),
  /** Comments return the FULL request (no separate work-note
   *  method exists for requests). */
  addComment: (req: ApiReq<"addRequestComment">) =>
    getApi().addRequestComment(req),
  /** Attachments return the FULL request; the attachment list
   *  comes from `listAttachments`. */
  addAttachment: (req: ApiReq<"addRequestAttachment">) =>
    getApi().addRequestAttachment(req),
  listAttachments: (req: ApiReq<"listRequestAttachments">) => {
    if (isDesignPreview) return Promise.resolve(ok<RequestAttachment[]>([]));
    return getApi().listRequestAttachments(req);
  },
  listActivities: (req: ApiReq<"listRequestActivities">) => {
    if (isDesignPreview) return Promise.resolve(ok<RequestActivity[]>([]));
    return getApi().listRequestActivities(req);
  },
  delete: (req: ApiReq<"deleteRequest">) => getApi().deleteRequest(req),
  /** The engine method IS the normal change flow: it creates a
   *  draft change with `origin: "request"` and sets the request's
   *  `linkedChangeId`. */
  createChange: (req: ApiReq<"createChangeFromRequest">) =>
    getApi().createChangeFromRequest(req),
};

/* ---------- CMDB ---------- */

export const step4Cmdb = {
  listClasses: () => {
    if (isDesignPreview) return Promise.resolve(ok<CiClassDefinition[]>([]));
    return getApi().listCmdbClasses({});
  },
  getClass: (className: string) => getApi().getCmdbClass({ className }),
  createClass: (req: ApiReq<"createCmdbClass">) =>
    getApi().createCmdbClass(req),
  list: (filters?: ApiReq<"listCis">) =>
    listStep4<ConfigurationItem>(PREVIEW_CIS, () =>
      getApi().listCis(filters ?? {}),
    ),
  get: (number: string) =>
    isDesignPreview
      ? previewGet(PREVIEW_CIS, number, "CI")
      : getApi().getCi(refFor(number)),
  create: (req: ApiReq<"createCi">) => getApi().createCi(req),
  update: (req: ApiReq<"updateCi">) => getApi().updateCi(req),
  transition: (req: ApiReq<"transitionCi">) => getApi().transitionCi(req),
  delete: (req: ApiReq<"deleteCi">) => getApi().deleteCi(req),
  listRelationships: (req: ApiReq<"listCiRelationships">) => {
    if (isDesignPreview) {
      return Promise.resolve(
        ok(
          PREVIEW_CI_RELATIONSHIPS.filter(
            (r) => r.fromCiId === req.ciId || r.toCiId === req.ciId,
          ),
        ),
      );
    }
    return getApi().listCiRelationships(req);
  },
  addRelationship: (req: ApiReq<"addCiRelationship">) =>
    getApi().addCiRelationship(req),
  removeRelationship: (req: ApiReq<"removeCiRelationship">) =>
    getApi().removeCiRelationship(req),
  topology: (req: ApiReq<"getCiTopology">) => {
    if (isDesignPreview) {
      const ci = PREVIEW_CIS.find((c) => c.id === req.ciId) ?? PREVIEW_CIS[0];
      return Promise.resolve(
        ok<CiTopologyResult>({
          ciId: ci.id,
          number: ci.number,
          direction: req.direction ?? "both",
          depth: req.depth ?? 3,
          nodes: PREVIEW_CIS.map((c) => ({
            id: c.id,
            number: c.number,
            ciClass: c.ciClass,
            name: c.name,
            status: c.status,
            criticality: c.criticality,
            lifecycleState: c.lifecycleState,
          })),
          edges: PREVIEW_CI_RELATIONSHIPS.map((r) => ({
            fromCiId: r.fromCiId,
            toCiId: r.toCiId,
            type: r.type,
          })),
          partial: false,
          traversedTypes: ["depends-on", "hosted-on"],
        }),
      );
    }
    return getApi().getCiTopology(req);
  },
  blastRadius: (req: ApiReq<"getCiBlastRadius">) => {
    if (isDesignPreview) {
      const ci = PREVIEW_CIS.find((c) => c.id === req.ciId) ?? PREVIEW_CIS[0];
      return Promise.resolve(
        ok<CiBlastRadiusResult>({
          ciId: ci.id,
          number: ci.number,
          rule: "transitive depends-on/hosted-on downstream only",
          depth: req.depth ?? 10,
          partial: false,
          affectedCount: 0,
          affected: [],
        }),
      );
    }
    return getApi().getCiBlastRadius(req);
  },
  findDuplicates: (req: ApiReq<"findCiDuplicates">) => {
    if (isDesignPreview) {
      const ci = PREVIEW_CIS.find((c) => c.id === req.ciId) ?? PREVIEW_CIS[0];
      return Promise.resolve(
        ok<CiDuplicateResult>({ ciId: ci.id, number: ci.number, candidates: [] }),
      );
    }
    return getApi().findCiDuplicates(req);
  },
  merge: (req: ApiReq<"mergeCis">) => getApi().mergeCis(req),
  reconcileCandidate: (req: ApiReq<"reconcileCiCandidate">) =>
    getApi().reconcileCiCandidate(req),
  listReconConflicts: (req: ApiReq<"listReconConflicts">) => {
    if (isDesignPreview) return Promise.resolve(ok<CmdbReconConflict[]>([]));
    return getApi().listReconConflicts(req);
  },
  resolveReconConflict: (req: ApiReq<"resolveReconConflict">) =>
    getApi().resolveReconConflict(req),
  setCustomFieldValue: (req: ApiReq<"setStep4CustomFieldValue">) =>
    getApi().setStep4CustomFieldValue(req),
};

/* ---------- Catalog ---------- */

/** The create/update INPUT key for the approval policy is
 *  `policy`; the output key is `approvalPolicy`. Pages build the
 *  item-shaped object (with `approvalPolicy`); the adapter
 *  translates it on the way in. */
type CatalogSaveReq = Omit<ApiReq<"createCatalogItem">, "policy"> & {
  approvalPolicy?: CatalogItem["approvalPolicy"];
};
type CatalogUpdateReq = Omit<ApiReq<"updateCatalogItem">, "policy"> & {
  approvalPolicy?: CatalogItem["approvalPolicy"];
};

function toCatalogSaveReq<T extends CatalogSaveReq | CatalogUpdateReq>(
  req: T,
): Omit<T, "approvalPolicy"> & { policy?: Record<string, unknown> } {
  const { approvalPolicy, ...rest } = req;
  return {
    ...rest,
    policy: (approvalPolicy ?? undefined) as
      | Record<string, unknown>
      | undefined,
  };
}

export const step4Catalog = {
  list: (filters?: ApiReq<"listCatalogItems">) =>
    listStep4<CatalogItem>(PREVIEW_CATALOG_ITEMS, () =>
      getApi().listCatalogItems(filters ?? {}),
    ),
  get: (id: string, version?: number) => {
    if (isDesignPreview) {
      const found = PREVIEW_CATALOG_ITEMS.find(
        (c) => c.id === id && (version === undefined || c.version === version),
      );
      return Promise.resolve(
        found
          ? ok(found)
          : fail<CatalogItem>(
              "UNKNOWN",
              `No catalog item ${id} exists in the preview data.`,
            ),
      );
    }
    return getApi().getCatalogItem({ id, version });
  },
  listCategories: () => {
    if (isDesignPreview) {
      const counts = new Map<string, number>();
      for (const item of PREVIEW_CATALOG_ITEMS) {
        counts.set(item.category, (counts.get(item.category) ?? 0) + 1);
      }
      return Promise.resolve(
        ok<CatalogCategoryCount[]>(
          [...counts.entries()].map(([category, itemCount]) => ({
            category,
            itemCount,
          })),
        ),
      );
    }
    return getApi().listCatalogCategories({});
  },
  create: (req: CatalogSaveReq) =>
    getApi().createCatalogItem(toCatalogSaveReq(req)),
  update: (req: CatalogUpdateReq) =>
    getApi().updateCatalogItem(toCatalogSaveReq(req)),
  deactivate: (req: ApiReq<"deactivateCatalogItem">) =>
    getApi().deactivateCatalogItem(req),
  activate: (req: ApiReq<"activateCatalogItem">) =>
    getApi().activateCatalogItem(req),
  /** The order flow calls `itsm.catalog.order` (NOT
   *  `itsm.request.create`) and returns the created request. */
  order: (req: ApiReq<"orderCatalogItem">) => getApi().orderCatalogItem(req),
};

/* ---------- SLA ---------- */

export const step4Sla = {
  listPolicies: (filters?: ApiReq<"listSlaPolicies">) =>
    listStep4<SlaPolicy>(PREVIEW_SLA_POLICIES, () =>
      getApi().listSlaPolicies(filters ?? {}),
    ),
  getPolicy: (id: string) => {
    if (isDesignPreview) {
      const found = PREVIEW_SLA_POLICIES.find((p) => p.id === id);
      return Promise.resolve(
        found
          ? ok(found)
          : fail<SlaPolicy>(
              "UNKNOWN",
              `No SLA policy ${id} exists in the preview data.`,
            ),
      );
    }
    return getApi().getSlaPolicy({ id });
  },
  createPolicy: (req: ApiReq<"createSlaPolicy">) =>
    getApi().createSlaPolicy(req),
  updatePolicy: (req: ApiReq<"updateSlaPolicy">) =>
    getApi().updateSlaPolicy(req),
  deactivatePolicy: (req: ApiReq<"deactivateSlaPolicy">) =>
    getApi().deactivateSlaPolicy(req),
  listCalendars: () =>
    listStep4<SlaCalendar>(PREVIEW_SLA_CALENDARS, () =>
      getApi().listSlaCalendars({}),
    ),
  getCalendar: (id: string) => {
    if (isDesignPreview) {
      const found = PREVIEW_SLA_CALENDARS.find((c) => c.id === id);
      return Promise.resolve(
        found
          ? ok(found)
          : fail<SlaCalendar>(
              "UNKNOWN",
              `No SLA calendar ${id} exists in the preview data.`,
            ),
      );
    }
    return getApi().getSlaCalendar({ id });
  },
  createCalendar: (req: ApiReq<"createSlaCalendar">) =>
    getApi().createSlaCalendar(req),
  updateCalendar: (req: ApiReq<"updateSlaCalendar">) =>
    getApi().updateSlaCalendar(req),
  evaluate: (req: ApiReq<"evaluateSla">) => getApi().evaluateSla(req),
  pause: (req: ApiReq<"pauseSla">) => getApi().pauseSla(req),
  resume: (req: ApiReq<"resumeSla">) => getApi().resumeSla(req),
  listEvaluations: (filters?: ApiReq<"listSlaEvaluations">) =>
    listStep4<SlaEvaluation>(PREVIEW_SLA_EVALUATIONS, () =>
      getApi().listSlaEvaluations(filters ?? {}),
    ),
};

/* ---------- Knowledge ---------- */

export const step4Knowledge = {
  list: (filters?: ApiReq<"listKnowledgeArticles">) =>
    listStep4<KnowledgeArticle>(PREVIEW_KNOWLEDGE, () =>
      getApi().listKnowledgeArticles(filters ?? {}),
    ),
  get: (number: string) =>
    isDesignPreview
      ? previewGet(PREVIEW_KNOWLEDGE, number, "article")
      : getApi().getKnowledgeArticle(refFor(number)),
  create: (req: ApiReq<"createKnowledgeArticle">) =>
    getApi().createKnowledgeArticle(req),
  update: (req: ApiReq<"updateKnowledgeArticle">) =>
    getApi().updateKnowledgeArticle(req),
  submitForReview: (req: ApiReq<"submitKnowledgeForReview">) =>
    getApi().submitKnowledgeForReview(req),
  publish: (req: ApiReq<"publishKnowledgeArticle">) =>
    getApi().publishKnowledgeArticle(req),
  requestApproval: (req: ApiReq<"requestKnowledgeApproval">) =>
    getApi().requestKnowledgeApproval(req),
  archive: (req: ApiReq<"archiveKnowledgeArticle">) =>
    getApi().archiveKnowledgeArticle(req),
  expire: (req: ApiReq<"expireKnowledgeArticle">) =>
    getApi().expireKnowledgeArticle(req),
  addFeedback: (req: ApiReq<"addKnowledgeFeedback">) =>
    getApi().addKnowledgeFeedback(req),
  linkRecord: (req: ApiReq<"linkKnowledgeRecord">) =>
    getApi().linkKnowledgeRecord(req),
  listRevisions: (req: ApiReq<"listKnowledgeRevisions">) => {
    if (isDesignPreview) {
      return Promise.resolve(ok<KnowledgeRevision[]>(PREVIEW_KNOWLEDGE_REVISIONS));
    }
    return getApi().listKnowledgeRevisions(req);
  },
  delete: (req: ApiReq<"deleteKnowledgeArticle">) =>
    getApi().deleteKnowledgeArticle(req),
};

/** Preview-only stand-ins used by the catalog order flow and the
 *  problem create-from-incident flow in design preview. They are
 *  never shown as real records. */
export { PREVIEW_PROBLEM, PREVIEW_REQUEST, PREVIEW_KNOWLEDGE_ARTICLE };
