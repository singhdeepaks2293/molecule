import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  TextField,
} from "../components/primitives";
import {
  Dialog,
  EmptyState,
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import {
  DecisionSecondary,
  DecisionStaleBanner,
  DecisionWorkspace,
  safeDecisionError,
  useDecisionLoad,
} from "./DecisionWorkspace";
import {
  FEEDBACK_REASONS,
  PERM_INTEL_ADMIN,
  datasetSplitLabel,
  datasetStatusLabel,
  decisionNeedsReview,
  decisionStateLabel,
  evaluationPassedLabel,
  feedbackOutcomeLabel,
  feedbackReasonLabel,
  metricLabel,
  modelStatusLabel,
  providerHealthLabel,
  providerStatusLabel,
  ruleScoreLabel,
  similarityLabel,
  useCaseStatusLabel,
} from "../lib/step9";
import {
  PROTOTYPE_CHECKPOINT_RECOMMENDED,
  prototypeCalibrationLabel,
  prototypeCheckpointStatusLabel,
  prototypeRunStatusLabel,
  prototypeRunSummary,
} from "../lib/step10";
import {
  calibrationStatusLabel,
  comparisonSummary,
  gateConditionLabel,
  gateVerdictLabel,
} from "../lib/step12";
import type {
  ApiError,
  IntelCalibration,
  IntelComparison,
  IntelDataset,
  IntelDecision,
  IntelEvaluation,
  IntelFeatures,
  IntelFeedbackSummary,
  IntelGateVerdict,
  IntelModel,
  IntelPrototypeCheckpoint,
  IntelPrototypeRun,
  IntelPrototypeStatus,
  IntelStatus,
  IntelUseCaseThresholds,
} from "../../shared/ipc";

/**
 * Decision Intelligence (ITSM Step 9, UI/UX spec D-07: a subsection
 * of Intelligence & Search, not its own section yet).
 *
 * What this page shows, honestly:
 * - Providers: `rules` is the only implemented provider (in-process
 *   deterministic rules — no model, no network). `laya-onnx` and
 *   `onnx-local` render as not-configured stubs (Step 10 prototype
 *   concern; no `ort` crate in Step 9 — OPEN-9-1). The rules
 *   provider carries no confidence; decisions show rule evidence,
 *   never a model score.
 * - Use cases: duplicate detection + classification are active;
 *   change-risk is gated (S-14) and never produces a score.
 * - D-08: cloud inference is local-only; the allow-list starts
 *   empty and no cloud path is built in Step 9.
 * - Review queue: proposed decisions awaiting a human. Feedback
 *   (accept / accept with edits / reject + coded reason) is
 *   recorded for later evaluation only — it never changes the
 *   source record, and a second feedback record is refused by the
 *   engine. The low-risk auto-acceptance list starts empty
 *   (contracts §5.2): every decision requires human review.
 * - Model registry, datasets and evaluations are Admin-only
 *   (`intel:admin`); non-admins see a note naming the permission
 *   instead of the admin sections.
 * - Laya prototype (ITSM Step 10, evaluation-only): the runtime is
 *   not configured (OPEN-9-1 — no `ort` / `laya-onnx` crate), so a
 *   run against `laya-onnx` is recorded as blocked with the reason
 *   and no metrics. Checkpoint identities (Apache 2.0, opset 18)
 *   are registered, never the artifact. A `rules` run reports real
 *   metrics plus calibration / abstention analysis against the
 *   Step 9 baseline. Nothing here is production inference.
 * - Advanced intelligence (ITSM Step 12, Admin-only): feedback
 *   summary (accepted / edited / rejected per use case and model,
 *   with re-evaluation recommendations that change nothing),
 *   per-use-case thresholds (stored on the use-case row, changed
 *   only here, audited), model comparison (rules baseline vs every
 *   configured provider on the same held-out dataset; blocked
 *   providers show no metrics), calibration fitting (temperature
 *   scaling on calibration-split data; classification is
 *   not-applicable, fitted values are never applied to live
 *   decisions), and the change-risk gate verdict (S-14 — refused
 *   until all three conditions are met; recording a verdict never
 *   un-gates the use case).
 *
 * No number on this page is invented: every value comes from
 * `intel.status` / `intel.decision.list` / `intel.model.list` /
 * `intel.dataset.list` / `intel.evaluation.list`. A failed call
 * shows the engine error — never cached or placeholder values.
 */

function asRecord(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function asArray(value: unknown): unknown[] {
  return Array.isArray(value) ? value : [];
}

function asString(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function asNumber(value: unknown): number | null {
  return typeof value === "number" && !Number.isNaN(value) ? value : null;
}

/** Human-readable one-line summary of a decision's result. */
function decisionSummary(d: IntelDecision): string {
  if (d.state === "abstained") {
    const ab = asRecord(d.result.abstention);
    return `Abstained: ${asString(ab.reason) || d.validationReason || "no reason recorded"}`;
  }
  if (d.state === "failed") {
    return `Failed: ${d.validationReason || "extraction failed"}`;
  }
  if (d.state === "rejected_by_validation") {
    return `Rejected by validation: ${d.validationReason || "provider output failed validation"}`;
  }
  if (d.useCase === "incident.duplicate_detection") {
    const cands = asArray(d.result.candidates);
    if (cands.length === 0) return "No similar incidents found";
    const first = asRecord(cands[0]);
    return `${cands.length} similar incident${cands.length === 1 ? "" : "s"} — top match ${asString(first.recordNumber) || asString(first.recordId)} (${similarityLabel(asNumber(first.score))})`;
  }
  if (d.useCase === "incident.classification") {
    const choice = asString(d.result.choice);
    return choice ? `Suggested category: ${choice}` : "No category suggested";
  }
  return "Proposed";
}

export function DecisionIntelligencePage() {
  const { notify } = useToast();
  const [status, setStatus] = useState<IntelStatus | null>(null);
  const [queue, setQueue] = useState<IntelDecision[]>([]);
  const [models, setModels] = useState<IntelModel[]>([]);
  const [datasets, setDatasets] = useState<IntelDataset[]>([]);
  const [evaluations, setEvaluations] = useState<IntelEvaluation[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [adminError, setAdminError] = useState<string | null>(null);

  const [selected, setSelected] = useState<IntelDecision | null>(null);
  const [fbOutcome, setFbOutcome] = useState<"accepted" | "edited" | "rejected">("accepted");
  const [fbReason, setFbReason] = useState("");
  const [fbNote, setFbNote] = useState("");
  const [fbBusy, setFbBusy] = useState(false);
  const [fbError, setFbError] = useState<string | null>(null);

  const [reqRecordId, setReqRecordId] = useState("");
  const [reqUseCase, setReqUseCase] = useState("incident.duplicate_detection");
  const [reqBusy, setReqBusy] = useState(false);
  const [reqError, setReqError] = useState<string | null>(null);
  const [reqFeatures, setReqFeatures] = useState<IntelFeatures | null>(null);
  const [reqDecision, setReqDecision] = useState<IntelDecision | null>(null);

  const [regModelId, setRegModelId] = useState("");
  const [regVersion, setRegVersion] = useState("");
  const [regUseCase, setRegUseCase] = useState("incident.classification");
  const [regKind, setRegKind] = useState<"rule_based" | "statistical" | "ml">("rule_based");
  const [regRuntime, setRegRuntime] = useState<"rules" | "statistical" | "onnx" | "laya-adapter">("rules");
  const [regOwner, setRegOwner] = useState("");
  const [regLimitations, setRegLimitations] = useState("");
  const [regBusy, setRegBusy] = useState(false);

  const [modelAction, setModelAction] = useState<{
    model: IntelModel;
    action: "approve" | "activate" | "deprecate" | "quarantine" | "rollback";
  } | null>(null);
  const [modelReason, setModelReason] = useState("");
  const [modelConditions, setModelConditions] = useState("");
  const [modelEvalId, setModelEvalId] = useState("");
  const [modelBusy, setModelBusy] = useState(false);

  const [newDsUseCase, setNewDsUseCase] = useState("incident.classification");
  const [newDsSplit, setNewDsSplit] = useState<"train" | "calibration" | "held-out">("held-out");
  const [newDsSource, setNewDsSource] = useState("");
  const [dsBusy, setDsBusy] = useState(false);
  const [dsAction, setDsAction] = useState<{
    ds: IntelDataset;
    quarantine: boolean;
  } | null>(null);
  const [dsReason, setDsReason] = useState("");

  const [protoStatus, setProtoStatus] = useState<IntelPrototypeStatus | null>(null);
  const [protoCheckpoints, setProtoCheckpoints] = useState<IntelPrototypeCheckpoint[]>([]);
  const [protoRuns, setProtoRuns] = useState<IntelPrototypeRun[]>([]);
  const [selectedRun, setSelectedRun] = useState<IntelPrototypeRun | null>(null);

  const [regCkId, setRegCkId] = useState(PROTOTYPE_CHECKPOINT_RECOMMENDED);
  const [regRevision, setRegRevision] = useState("");
  const [regSourceUrl, setRegSourceUrl] = useState("https://huggingface.co/convaiinnovations/laya");
  const [regSha256, setRegSha256] = useState("");
  const [regNotes, setRegNotes] = useState("");
  const [regCkBusy, setRegCkBusy] = useState(false);

  const [runUseCase, setRunUseCase] = useState("incident.duplicate_detection");
  const [runProvider, setRunProvider] = useState("rules");
  const [runDatasetId, setRunDatasetId] = useState("");
  const [runCheckpointId, setRunCheckpointId] = useState("");
  const [runBusy, setRunBusy] = useState(false);

  const [evalUseCase, setEvalUseCase] = useState("incident.classification");
  const [evalModelId, setEvalModelId] = useState("rules-classification");
  const [evalVersion, setEvalVersion] = useState("1.0.0");
  const [evalDatasetId, setEvalDatasetId] = useState("");
  const [evalBusy, setEvalBusy] = useState(false);

  // ----- ITSM Step 12: advanced intelligence (Admin-only) -----
  const [feedbackSummary, setFeedbackSummary] = useState<IntelFeedbackSummary | null>(null);
  const [comparisons, setComparisons] = useState<IntelComparison[]>([]);
  const [calibrations, setCalibrations] = useState<IntelCalibration[]>([]);
  const [gateVerdicts, setGateVerdicts] = useState<IntelGateVerdict[]>([]);
  const [thresholdsByUseCase, setThresholdsByUseCase] = useState<Record<string, IntelUseCaseThresholds>>({});
  const [selectedComparison, setSelectedComparison] = useState<IntelComparison | null>(null);
  const [selectedCalibration, setSelectedCalibration] = useState<IntelCalibration | null>(null);
  const [cmpUseCase, setCmpUseCase] = useState("incident.classification");
  const [cmpDatasetId, setCmpDatasetId] = useState("");
  const [cmpBusy, setCmpBusy] = useState(false);
  const [calUseCase, setCalUseCase] = useState("incident.duplicate_detection");
  const [calDatasetId, setCalDatasetId] = useState("");
  const [calProvider, setCalProvider] = useState("rules");
  const [calBusy, setCalBusy] = useState(false);
  const [gateBusy, setGateBusy] = useState(false);
  const [thrUseCase, setThrUseCase] = useState("incident.duplicate_detection");
  const [thrKey, setThrKey] = useState("minSimilarity");
  const [thrValue, setThrValue] = useState("0.35");
  const [thrBusy, setThrBusy] = useState(false);

  const canAdmin = isDesignPreview || hasPermission(PERM_INTEL_ADMIN);
  const statusLoad = useDecisionLoad();
  const queueLoad = useDecisionLoad();
  const protoLoad = useDecisionLoad();
  const adminLoad = useDecisionLoad();
  const hasLoaded = statusLoad.hasLoaded;
  const [unavailableSources, setUnavailableSources] = useState<string[]>([]);

  const load = useCallback(async () => {
    const statusTicket = statusLoad.begin();
    const queueTicket = queueLoad.begin();
    const protoTicket = protoLoad.begin();
    const adminTicket = adminLoad.begin();
    setLoading(true);
    const api = getApi();
    const [statusRes, queueRes, protoRes, protoCkRes] = await Promise.all([
      api.getIntelStatus(),
      api.listIntelDecisions({ state: "proposed", limit: 100 }),
      api.getIntelPrototypeStatus(),
      api.listIntelPrototypeCheckpoints(),
    ]);
    if (!statusLoad.isCurrent(statusTicket)) return;
    // Per-source honesty: a failed refresh keeps that source's
    // last-good data labelled stale; a failed first load is
    // unavailable for that source only, never empty/zero/healthy,
    // and never blanks the other sources.
    const unavailable: string[] = [];
    if (!statusRes.ok) {
      if (!statusLoad.fail(statusTicket)) setError(statusRes.error);
      else unavailable.push("providers and use cases (stale)");
    } else if (statusLoad.succeed(statusTicket)) {
      setError(null);
      setStatus(statusRes.data);
    }
    if (!queueRes.ok) {
      if (!queueLoad.fail(queueTicket)) {
        unavailable.push("review queue");
        setAdminError(
          `Review queue unavailable: ${safeDecisionError(queueRes.error)}`,
        );
      } else unavailable.push("review queue (stale)");
    } else if (queueLoad.succeed(queueTicket)) {
      setQueue(queueRes.data);
    }
    if (protoRes.ok && protoCkRes.ok) {
      if (protoLoad.succeed(protoTicket)) {
        setProtoStatus(protoRes.data);
        setProtoCheckpoints(protoCkRes.data);
      }
    } else if (!protoLoad.fail(protoTicket)) {
      unavailable.push("Laya prototype");
      if (protoRes.ok) setProtoStatus(protoRes.data);
      if (protoCkRes.ok) setProtoCheckpoints(protoCkRes.data);
    } else unavailable.push("Laya prototype (stale)");
    if (canAdmin) {
      const [modelsRes, datasetsRes, evalsRes, protoRunsRes, fbRes, cmpRes, calRes, gateRes] = await Promise.all([
        api.listIntelModels(),
        api.listIntelDatasets(),
        api.listIntelEvaluations(),
        api.listIntelPrototypeRuns(),
        api.getIntelFeedbackSummary(),
        api.listIntelComparisons(),
        api.listIntelCalibrations(),
        api.listIntelChangeRiskGateVerdicts(),
      ]);
      if (!adminLoad.isCurrent(adminTicket)) return;
      const named: Array<[string, boolean, () => void]> = [
        ["model registry", modelsRes.ok, () => { if (modelsRes.ok) setModels(modelsRes.data); }],
        ["datasets", datasetsRes.ok, () => { if (datasetsRes.ok) setDatasets(datasetsRes.data); }],
        ["evaluations", evalsRes.ok, () => { if (evalsRes.ok) setEvaluations(evalsRes.data); }],
        ["prototype runs", protoRunsRes.ok, () => { if (protoRunsRes.ok) setProtoRuns(protoRunsRes.data); }],
        ["feedback summary", fbRes.ok, () => { if (fbRes.ok) setFeedbackSummary(fbRes.data); }],
        ["comparisons", cmpRes.ok, () => { if (cmpRes.ok) setComparisons(cmpRes.data); }],
        ["calibrations", calRes.ok, () => { if (calRes.ok) setCalibrations(calRes.data); }],
        ["change-risk gate", gateRes.ok, () => { if (gateRes.ok) setGateVerdicts(gateRes.data); }],
      ];
      const failedNames = named.filter(([, ok]) => !ok).map(([name]) => name);
      for (const [, ok, apply] of named) if (ok) apply();
      const thrRes = await Promise.all(
        ["incident.duplicate_detection", "incident.classification", "change.risk"].map((u) =>
          api.getIntelUseCaseThresholds(u),
        ),
      );
      if (!adminLoad.isCurrent(adminTicket)) return;
      // Merge only successful threshold reads; a failed read keeps
      // the last-good thresholds instead of blanking them.
      setThresholdsByUseCase((prev) => {
        const next = { ...prev };
        for (const r of thrRes) if (r.ok) next[r.data.useCase] = r.data;
        return next;
      });
      if (thrRes.some((r) => !r.ok)) failedNames.push("use-case thresholds");
      if (failedNames.length === 0) {
        if (adminLoad.succeed(adminTicket) && queueRes.ok) setAdminError(null);
      } else if (!adminLoad.fail(adminTicket)) {
        unavailable.push(...failedNames);
        setAdminError(
          `Admin sections unavailable: ${failedNames.join(", ")}. Empty sections below are unavailable, not proof that nothing is registered.`,
        );
      } else {
        unavailable.push(...failedNames.map((n) => `${n} (stale)`));
      }
    }
    setUnavailableSources(unavailable);
    setLoading(false);
    // Load guards are stable per render via refs/state identity in
    // the workspace hook pattern used by #68/#69.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [canAdmin]);

  useEffect(() => {
    void load();
  }, [load]);

  const requestSuggestion = async () => {
    const recordId = reqRecordId.trim();
    if (!recordId) {
      setReqError("Enter an incident id or number first.");
      return;
    }
    setReqBusy(true);
    setReqError(null);
    setReqFeatures(null);
    setReqDecision(null);
    const api = getApi();
    // Features first: the extract call returns the record's current
    // version, which the decision request must match (else CONFLICT).
    // It also shows the caller exactly what the provider will see.
    const featRes = await api.extractIntelFeatures("incident", recordId);
    if (!featRes.ok) {
      setReqBusy(false);
      setReqError(safeDecisionError(featRes.error));
      return;
    }
    setReqFeatures(featRes.data);
    const decRes = await api.requestIntelDecision({
      recordType: "incident",
      recordId: featRes.data.recordId,
      recordVersion: featRes.data.recordVersion,
      useCase: reqUseCase,
    });
    setReqBusy(false);
    if (!decRes.ok) {
      setReqError(safeDecisionError(decRes.error));
      return;
    }
    setReqDecision(decRes.data);
    notify("success", `Suggestion ${decRes.data.state === "proposed" ? "proposed" : decRes.data.state} for ${featRes.data.recordId}.`);
    void load();
  };

  const submitFeedback = async () => {
    if (!selected) return;
    if ((fbOutcome === "edited" || fbOutcome === "rejected") && !fbReason) {
      setFbError("A coded reason is required when accepting with edits or rejecting.");
      return;
    }
    setFbBusy(true);
    setFbError(null);
    const res = await getApi().recordIntelFeedback({
      decisionId: selected.decisionId,
      finalDecision: fbOutcome,
      correctionReason: fbReason || undefined,
      note: fbNote.trim() || undefined,
    });
    setFbBusy(false);
    if (!res.ok) {
      setFbError(safeDecisionError(res.error));
      return;
    }
    notify(
      "success",
      "Feedback recorded for later evaluation. The source record was not changed.",
    );
    setSelected(null);
    setFbOutcome("accepted");
    setFbReason("");
    setFbNote("");
    void load();
  };

  const registerModel = async () => {
    if (!regModelId.trim() || !regVersion.trim() || !regOwner.trim()) {
      notify("error", "Model id, version and owner are required.");
      return;
    }
    setRegBusy(true);
    const res = await getApi().registerIntelModel({
      modelId: regModelId.trim(),
      version: regVersion.trim(),
      useCase: regUseCase,
      kind: regKind,
      runtime: regRuntime,
      owner: regOwner.trim(),
      limitations: regLimitations.trim() || undefined,
    });
    setRegBusy(false);
    if (!res.ok) {
      notify("error", safeDecisionError(res.error));
      return;
    }
    notify("success", `Model ${res.data.modelId} v${res.data.version} registered as proposed. Approval needs a passed evaluation for this version and a different approver.`);
    setRegModelId("");
    setRegVersion("");
    setRegOwner("");
    setRegLimitations("");
    void load();
  };

  const runModelAction = async () => {
    if (!modelAction) return;
    if (modelAction.action === "approve" && !modelEvalId.trim()) {
      notify("error", "Approval needs the evaluation id of a passed evaluation for this exact version.");
      return;
    }
    if (
      (modelAction.action === "deprecate" ||
        modelAction.action === "quarantine" ||
        modelAction.action === "rollback") &&
      !modelReason.trim()
    ) {
      notify("error", "A reason is required for this action.");
      return;
    }
    setModelBusy(true);
    const api = getApi();
    const { model, action } = modelAction;
    let res;
    if (action === "approve") {
      res = await api.approveIntelModel(model.modelId, model.version, modelEvalId.trim(), modelConditions.trim() || undefined);
    } else if (action === "activate") {
      res = await api.activateIntelModel(model.modelId, model.version);
    } else if (action === "deprecate") {
      res = await api.deprecateIntelModel(model.modelId, model.version, modelReason.trim());
    } else if (action === "quarantine") {
      res = await api.quarantineIntelModel(model.modelId, model.version, modelReason.trim());
    } else {
      res = await api.rollbackIntelModel(model.modelId, model.version, modelReason.trim());
    }
    setModelBusy(false);
    if (!res.ok) {
      notify("error", safeDecisionError(res.error));
      return;
    }
    notify("success", `Model ${model.modelId} v${model.version} is now ${res.data.status}.`);
    setModelAction(null);
    setModelReason("");
    setModelConditions("");
    setModelEvalId("");
    void load();
  };

  const createDataset = async () => {
    setDsBusy(true);
    const res = await getApi().createIntelDataset({
      useCase: newDsUseCase,
      split: newDsSplit,
      provenance: newDsSource.trim() ? { source: newDsSource.trim() } : undefined,
    });
    setDsBusy(false);
    if (!res.ok) {
      notify("error", safeDecisionError(res.error));
      return;
    }
    notify("success", `Dataset ${res.data.datasetId} created (${res.data.split}). Rows are added by label through the API; splits stay disjoint per use case.`);
    void load();
  };

  const runDatasetQuarantine = async () => {
    if (!dsAction) return;
    if (!dsReason.trim()) {
      notify("error", "A reason is required for this action.");
      return;
    }
    setDsBusy(true);
    const res = dsAction.quarantine
      ? await getApi().quarantineIntelDataset(dsAction.ds.datasetId, dsReason.trim())
      : await getApi().unquarantineIntelDataset(dsAction.ds.datasetId, dsReason.trim());
    setDsBusy(false);
    if (!res.ok) {
      notify("error", safeDecisionError(res.error));
      return;
    }
    notify("success", `Dataset ${dsAction.ds.datasetId} is now ${res.data.status}.`);
    setDsAction(null);
    setDsReason("");
    void load();
  };

  const registerCheckpoint = async () => {
    if (!regCkId.trim() || !regSourceUrl.trim()) {
      notify("error", "Checkpoint id and source URL are required.");
      return;
    }
    setRegCkBusy(true);
    const res = await getApi().registerIntelPrototypeCheckpoint({
      checkpointId: regCkId.trim(),
      revision: regRevision.trim() || undefined,
      licence: "apache-2.0",
      opset: 18,
      sourceUrl: regSourceUrl.trim(),
      sha256: regSha256.trim() || undefined,
      notes: regNotes.trim() || undefined,
    });
    setRegCkBusy(false);
    if (!res.ok) {
      notify("error", safeDecisionError(res.error));
      return;
    }
    notify("success", `Checkpoint ${res.data.checkpointId} registered as proposed (identity only — no artifact downloaded).`);
    void load();
  };

  const runPrototype = async () => {
    if (!runDatasetId.trim()) {
      notify("error", "Pick a held-out dataset to run the prototype against.");
      return;
    }
    setRunBusy(true);
    const res = await getApi().runIntelPrototype({
      useCase: runUseCase,
      providerId: runProvider,
      datasetId: runDatasetId.trim(),
      checkpointId: runCheckpointId.trim() || undefined,
    });
    setRunBusy(false);
    if (!res.ok) {
      notify("error", safeDecisionError(res.error));
      return;
    }
    if (res.data.status === "blocked") {
      notify("error", `Prototype run ${res.data.runId} blocked: ${res.data.blockedReason ?? "no runtime"}`);
    } else {
      notify("success", `Prototype run ${res.data.runId} completed: ${prototypeRunSummary(res.data)}.`);
    }
    void load();
  };

  const runEvaluation = async () => {
    if (!evalDatasetId.trim()) {
      notify("error", "Pick a held-out dataset to evaluate against.");
      return;
    }
    setEvalBusy(true);
    const res = await getApi().runIntelEvaluation({
      useCase: evalUseCase,
      modelId: evalModelId.trim(),
      version: evalVersion.trim(),
      datasetId: evalDatasetId.trim(),
    });
    setEvalBusy(false);
    if (!res.ok) {
      notify("error", safeDecisionError(res.error));
      return;
    }
    notify(
      "success",
      `Evaluation ${res.data.evaluationId} ${evaluationPassedLabel(res.data.passed).toLowerCase()}: precision ${metricLabel(asNumber(asRecord(res.data.metrics).precision))}, recall ${metricLabel(asNumber(asRecord(res.data.metrics).recall))}, F1 ${metricLabel(asNumber(asRecord(res.data.metrics).f1))}.`,
    );
    void load();
  };

  // ----- ITSM Step 12 handlers -----
  const runComparison = async () => {
    if (!cmpDatasetId.trim()) {
      notify("error", "Pick a held-out dataset to compare against.");
      return;
    }
    setCmpBusy(true);
    const res = await getApi().runIntelComparison({
      useCase: cmpUseCase,
      datasetId: cmpDatasetId.trim(),
    });
    setCmpBusy(false);
    if (!res.ok) {
      notify("error", safeDecisionError(res.error));
      return;
    }
    notify("success", `Comparison ${res.data.comparisonId} completed: ${comparisonSummary(res.data)}.`);
    void load();
  };

  const fitCalibration = async () => {
    if (!calDatasetId.trim()) {
      notify("error", "Pick a calibration-split dataset to fit against.");
      return;
    }
    setCalBusy(true);
    const res = await getApi().fitIntelCalibration({
      useCase: calUseCase,
      datasetId: calDatasetId.trim(),
      providerId: calProvider,
    });
    setCalBusy(false);
    if (!res.ok) {
      notify("error", safeDecisionError(res.error));
      return;
    }
    const c = res.data;
    notify(
      "success",
      c.status === "fitted"
        ? `Calibration ${c.calibrationId} fitted: temperature ${c.temperature}, ECE ${c.eceBefore} → ${c.eceAfter}. Fitted values are recorded only — never applied to live decisions.`
        : `Calibration ${c.calibrationId} recorded as ${calibrationStatusLabel(c.status)}.`,
    );
    void load();
  };

  const runGate = async () => {
    setGateBusy(true);
    const res = await getApi().runIntelChangeRiskGate();
    setGateBusy(false);
    if (!res.ok) {
      notify("error", safeDecisionError(res.error));
      return;
    }
    notify(
      "success",
      `Change-risk gate ${res.data.verdictId}: ${gateVerdictLabel(res.data.verdict)}. Recording the verdict does not un-gate the use case.`,
    );
    void load();
  };

  const setThreshold = async () => {
    const value = Number(thrValue);
    if (thrValue.trim() === "" || Number.isNaN(value)) {
      notify("error", "Enter a numeric threshold value.");
      return;
    }
    setThrBusy(true);
    const res = await getApi().setIntelUseCaseThresholds({
      useCase: thrUseCase,
      thresholds: { [thrKey]: value },
    });
    setThrBusy(false);
    if (!res.ok) {
      notify("error", safeDecisionError(res.error));
      return;
    }
    notify("success", `Threshold ${thrKey} for ${thrUseCase} set to ${value} (audited).`);
    void load();
  };

  const activeUseCases = (status?.useCases ?? []).filter((u) => u.status === "active");
  const proposedCount = status?.counts.decisionsByState.proposed ?? "—";

  const providerColumns: Column<IntelStatus["providers"][number]>[] = [
    {
      key: "providerId",
      header: "Provider",
      sortable: true,
      sortValue: (r) => r.providerId,
      render: (r) => (
        <>
          <strong>{r.displayName}</strong>
          <div className="form-note" style={{ margin: 0 }}>{r.providerId}</div>
        </>
      ),
    },
    {
      key: "kind",
      header: "Kind",
      render: (r) => r.kind,
    },
    {
      key: "status",
      header: "Status",
      render: (r) => (
        <Badge tone={r.status === "implemented" ? "ok" : "muted"}>
          {providerStatusLabel(r.status)}
        </Badge>
      ),
    },
    {
      key: "health",
      header: "Health",
      render: (r) => (
        <>
          <Badge tone={r.health === "available" ? "ok" : "warning"}>
            {providerHealthLabel(r.health)}
          </Badge>
          <div className="form-note" style={{ margin: 0 }}>{r.healthReason}</div>
        </>
      ),
    },
    {
      key: "version",
      header: "Version",
      render: (r) => r.version,
    },
  ];

  const useCaseColumns: Column<IntelStatus["useCases"][number]>[] = [
    {
      key: "useCase",
      header: "Use case",
      sortable: true,
      sortValue: (r) => r.useCase,
      render: (r) => (
        <>
          <strong>{r.useCase}</strong>
          <div className="form-note" style={{ margin: 0 }}>{r.decisionType}</div>
        </>
      ),
    },
    {
      key: "providerId",
      header: "Provider",
      render: (r) => r.providerId ?? "—",
    },
    {
      key: "status",
      header: "Status",
      render: (r) => (
        <Badge tone={r.status === "active" ? "ok" : "warning"}>
          {useCaseStatusLabel(r.status)}
        </Badge>
      ),
    },
    {
      key: "gateReason",
      header: "Gate / note",
      render: (r) => r.gateReason || "—",
    },
  ];

  const checkpointColumns: Column<IntelPrototypeCheckpoint>[] = [
    {
      key: "checkpointId",
      header: "Checkpoint",
      sortable: true,
      sortValue: (r) => r.checkpointId,
      render: (r) => (
        <>
          <strong>{r.checkpointId}</strong>
          <div className="form-note mono" style={{ margin: 0 }}>{r.sourceUrl}</div>
        </>
      ),
    },
    {
      key: "revision",
      header: "Revision",
      render: (r) => (r.revision ? <span className="mono">{r.revision.slice(0, 12)}</span> : "Unpinned"),
    },
    {
      key: "licence",
      header: "Licence",
      render: (r) => r.licence,
    },
    {
      key: "opset",
      header: "Opset",
      render: (r) => r.opset,
    },
    {
      key: "sha256",
      header: "Artifact hash",
      render: (r) => (r.sha256 ? "Recorded" : "Not verified"),
    },
    {
      key: "status",
      header: "Status",
      render: (r) => (
        <Badge tone={r.status === "proposed" ? "info" : "muted"}>
          {prototypeCheckpointStatusLabel(r.status)}
        </Badge>
      ),
    },
  ];

  const protoRunColumns: Column<IntelPrototypeRun>[] = [
    {
      key: "runId",
      header: "Run",
      sortable: true,
      sortValue: (r) => r.runId,
      render: (r) => (
        <>
          <strong>{r.runId}</strong>
          <div className="form-note" style={{ margin: 0 }}>{r.useCase}</div>
        </>
      ),
    },
    {
      key: "providerId",
      header: "Provider",
      render: (r) => (
        <>
          {r.providerId}
          {r.checkpointId ? <div className="form-note mono" style={{ margin: 0 }}>{r.checkpointId}</div> : null}
        </>
      ),
    },
    {
      key: "status",
      header: "Status",
      render: (r) => (
        <Badge tone={r.status === "completed" ? (r.passed ? "ok" : "warning") : "warning"}>
          {prototypeRunStatusLabel(r.status)}
          {r.status === "completed" ? ` — ${r.passed ? "passed" : "failed"}` : ""}
        </Badge>
      ),
    },
    {
      key: "summary",
      header: "Result",
      render: (r) => prototypeRunSummary(r),
    },
    {
      key: "baselineMargin",
      header: "Margin vs Step 9 baseline",
      render: (r) => (r.baselineMargin === null || r.baselineMargin === undefined ? "No baseline yet" : r.baselineMargin.toFixed(3)),
    },
    {
      key: "evaluatedAt",
      header: "Evaluated",
      sortable: true,
      sortValue: (r) => r.evaluatedAt,
      render: (r) => (
        <>
          {r.evaluatedBy}
          <div className="form-note" style={{ margin: 0 }}>{r.evaluatedAt}</div>
        </>
      ),
    },
    {
      key: "actions",
      header: "",
      render: (r) => (
        <Button variant="ghost" onClick={() => setSelectedRun(r)}>
          Details
        </Button>
      ),
    },
  ];

  const queueColumns: Column<IntelDecision>[] = [
    {
      key: "useCase",
      header: "Use case",
      sortable: true,
      sortValue: (r) => r.useCase,
      render: (r) => r.useCase,
    },
    {
      key: "sourceRecord",
      header: "Record",
      render: (r) => (
        <>
          {r.sourceRecord.type} · v{r.sourceRecord.version}
          <div className="form-note mono" style={{ margin: 0 }}>{r.sourceRecord.id}</div>
        </>
      ),
    },
    {
      key: "summary",
      header: "Suggestion",
      render: (r) => decisionSummary(r),
    },
    {
      key: "requestedAt",
      header: "Requested",
      sortable: true,
      sortValue: (r) => r.requestedAt,
      render: (r) => (
        <>
          {r.requestedBy}
          <div className="form-note" style={{ margin: 0 }}>{r.requestedAt}</div>
        </>
      ),
    },
    {
      key: "actions",
      header: "",
      render: (r) => (
        <Button variant="ghost" onClick={() => setSelected(r)}>
          Review
        </Button>
      ),
    },
  ];

  const modelColumns: Column<IntelModel>[] = [
    {
      key: "modelId",
      header: "Model",
      sortable: true,
      sortValue: (r) => r.modelId,
      render: (r) => (
        <>
          <strong>{r.modelId}</strong>
          <div className="form-note" style={{ margin: 0 }}>v{r.version} · {r.useCase}</div>
        </>
      ),
    },
    {
      key: "kind",
      header: "Kind / runtime",
      render: (r) => `${r.kind} / ${r.runtime}`,
    },
    {
      key: "status",
      header: "Status",
      render: (r) => (
        <Badge
          tone={
            r.status === "active"
              ? "ok"
              : r.status === "quarantined"
                ? "danger"
                : r.status === "deprecated"
                  ? "muted"
                  : "info"
          }
        >
          {modelStatusLabel(r.status)}
        </Badge>
      ),
    },
    {
      key: "owner",
      header: "Owner",
      render: (r) => r.owner,
    },
    {
      key: "reviewDueAt",
      header: "Review due",
      render: (r) => r.reviewDueAt ?? "—",
    },
    {
      key: "actions",
      header: "",
      render: (r) => (
        <span style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
          {r.status === "proposed" ? (
            <Button
              variant="ghost"
              onClick={() => {
                setModelEvalId(r.evaluationId ?? "");
                setModelAction({ model: r, action: "approve" });
              }}
            >
              Approve
            </Button>
          ) : null}
          {r.status === "approved" ? (
            <Button
              variant="ghost"
              onClick={() => setModelAction({ model: r, action: "activate" })}
            >
              Activate
            </Button>
          ) : null}
          {r.status === "active" ? (
            <>
              <Button
                variant="ghost"
                onClick={() => setModelAction({ model: r, action: "deprecate" })}
              >
                Deprecate
              </Button>
              <Button
                variant="ghost"
                onClick={() => setModelAction({ model: r, action: "quarantine" })}
              >
                Quarantine
              </Button>
            </>
          ) : null}
          {r.status === "deprecated" ? (
            <Button
              variant="ghost"
              onClick={() => setModelAction({ model: r, action: "rollback" })}
            >
              Roll back
            </Button>
          ) : null}
        </span>
      ),
    },
  ];

  const datasetColumns: Column<IntelDataset>[] = [
    {
      key: "datasetId",
      header: "Dataset",
      sortable: true,
      sortValue: (r) => r.datasetId,
      render: (r) => (
        <>
          <strong>{r.datasetId}</strong>
          <div className="form-note" style={{ margin: 0 }}>v{r.version} · {r.useCase}</div>
        </>
      ),
    },
    {
      key: "split",
      header: "Split",
      render: (r) => datasetSplitLabel(r.split),
    },
    {
      key: "status",
      header: "Status",
      render: (r) => (
        <Badge tone={r.status === "active" ? "ok" : "danger"}>
          {datasetStatusLabel(r.status)}
        </Badge>
      ),
    },
    {
      key: "rowCount",
      header: "Rows",
      sortable: true,
      sortValue: (r) => r.rowCount,
      render: (r) => String(r.rowCount),
    },
    {
      key: "createdBy",
      header: "Created by",
      render: (r) => (
        <>
          {r.createdBy}
          <div className="form-note" style={{ margin: 0 }}>{r.createdAt}</div>
        </>
      ),
    },
    {
      key: "actions",
      header: "",
      render: (r) => (
        <Button
          variant="ghost"
          disabled={dsBusy}
          onClick={() => setDsAction({ ds: r, quarantine: r.status === "active" })}
        >
          {r.status === "active" ? "Quarantine" : "Unquarantine"}
        </Button>
      ),
    },
  ];

  const evaluationColumns: Column<IntelEvaluation>[] = [
    {
      key: "evaluationId",
      header: "Evaluation",
      sortable: true,
      sortValue: (r) => r.evaluationId,
      render: (r) => (
        <>
          <strong>{r.evaluationId}</strong>
          <div className="form-note" style={{ margin: 0 }}>
            {r.useCase} · {r.modelId} v{r.modelVersion}
          </div>
        </>
      ),
    },
    {
      key: "passed",
      header: "Result",
      render: (r) => (
        <Badge tone={r.passed ? "ok" : "warning"}>
          {evaluationPassedLabel(r.passed)}
        </Badge>
      ),
    },
    {
      key: "metrics",
      header: "Precision / recall / F1",
      render: (r) => {
        const m = asRecord(r.metrics);
        return `${metricLabel(asNumber(m.precision))} / ${metricLabel(asNumber(m.recall))} / ${metricLabel(asNumber(m.f1))}`;
      },
    },
    {
      key: "abstention",
      header: "Abstention",
      render: (r) => metricLabel(asNumber(asRecord(r.metrics).abstentionRate)),
    },
    {
      key: "evaluatedAt",
      header: "Evaluated",
      sortable: true,
      sortValue: (r) => r.evaluatedAt,
      render: (r) => (
        <>
          {r.evaluatedBy}
          <div className="form-note" style={{ margin: 0 }}>{r.evaluatedAt}</div>
        </>
      ),
    },
  ];

  // ----- ITSM Step 12 columns -----
  const feedbackColumns: Column<IntelFeedbackSummary["perUseCase"][number]>[] = [
    {
      key: "useCase",
      header: "Use case",
      render: (r) => <strong>{r.useCase}</strong>,
    },
    {
      key: "decisions",
      header: "Decisions",
      render: (r) => String(r.decisions),
    },
    {
      key: "feedback",
      header: "Feedback",
      render: (r) => `${r.feedback} (${r.accepted} accepted · ${r.edited} edited · ${r.rejected} rejected)`,
    },
    {
      key: "acceptanceRate",
      header: "Acceptance",
      render: (r) => (r.acceptanceRate === null ? "—" : `${(r.acceptanceRate * 100).toFixed(1)}%`),
    },
    {
      key: "awaitingReview",
      header: "Awaiting review",
      render: (r) => String(r.awaitingReview),
    },
    {
      key: "newFeedbackSinceLastEvaluation",
      header: "New since last evaluation",
      render: (r) => String(r.newFeedbackSinceLastEvaluation),
    },
  ];

  const comparisonColumns: Column<IntelComparison>[] = [
    {
      key: "comparisonId",
      header: "Comparison",
      sortable: true,
      sortValue: (r) => r.comparisonId,
      render: (r) => (
        <>
          <strong>{r.comparisonId}</strong>
          <div className="form-note" style={{ margin: 0 }}>
            {r.useCase} · {r.datasetId}
          </div>
        </>
      ),
    },
    {
      key: "summary",
      header: "Baseline vs providers",
      render: (r) => comparisonSummary(r),
    },
    {
      key: "evaluatedAt",
      header: "Evaluated",
      render: (r) => (
        <>
          {r.evaluatedBy}
          <div className="form-note" style={{ margin: 0 }}>{r.evaluatedAt}</div>
        </>
      ),
    },
    {
      key: "details",
      header: "",
      render: (r) => (
        <Button variant="ghost" onClick={() => setSelectedComparison(selectedComparison?.comparisonId === r.comparisonId ? null : r)}>
          {selectedComparison?.comparisonId === r.comparisonId ? "Hide details" : "Details"}
        </Button>
      ),
    },
  ];

  const calibrationColumns: Column<IntelCalibration>[] = [
    {
      key: "calibrationId",
      header: "Calibration",
      sortable: true,
      sortValue: (r) => r.calibrationId,
      render: (r) => (
        <>
          <strong>{r.calibrationId}</strong>
          <div className="form-note" style={{ margin: 0 }}>
            {r.useCase} · {r.providerId} · {r.datasetId}
          </div>
        </>
      ),
    },
    {
      key: "status",
      header: "Status",
      render: (r) => (
        <Badge tone={r.status === "fitted" ? "ok" : "muted"}>{calibrationStatusLabel(r.status)}</Badge>
      ),
    },
    {
      key: "temperature",
      header: "Temperature",
      render: (r) => (r.temperature === null ? "—" : String(r.temperature)),
    },
    {
      key: "ece",
      header: "ECE before → after",
      render: (r) => (r.eceBefore === null || r.eceAfter === null ? "—" : `${r.eceBefore} → ${r.eceAfter}`),
    },
    {
      key: "rows",
      header: "Rows",
      render: (r) => `${r.rowsEvaluated} evaluated · ${r.rowsSkipped} skipped`,
    },
    {
      key: "details",
      header: "",
      render: (r) => (
        <Button variant="ghost" onClick={() => setSelectedCalibration(selectedCalibration?.calibrationId === r.calibrationId ? null : r)}>
          {selectedCalibration?.calibrationId === r.calibrationId ? "Hide bins" : "Bins"}
        </Button>
      ),
    },
  ];

  const THRESHOLD_KEYS: Record<string, string[]> = {
    "incident.duplicate_detection": ["minSimilarity", "maxCandidates", "minPrecision", "minRecall", "minF1", "maxFalsePositiveRate", "maxAbstentionRate"],
    "incident.classification": ["minKeywordHits", "minPrecision", "minRecall", "minF1", "maxFalsePositiveRate", "maxAbstentionRate"],
    "change.risk": ["minHistoryPerClass", "minPrecision", "minRecall", "minF1", "maxFalsePositiveRate", "maxAbstentionRate"],
  };
  const latestGateVerdict = gateVerdicts.length > 0 ? gateVerdicts[0] : null;

  const selectedCandidates = selected ? asArray(selected.result.candidates) : [];
  const selectedAlternatives = selected ? asArray(selected.result.alternatives) : [];
  const selectedAbstention = selected ? asRecord(selected.result.abstention) : {};
  const alreadyReviewed = selected !== null && selected.humanDecision !== null;

  return (
    <DecisionWorkspace>
      <PageHeader drawingNo="MOL-DI-001"
        title="Decision Intelligence"
        description="Suggestions and classifications from the rules provider — read-only, never auto-applied. The Laya prototype (Step 10, evaluation-only) is reported below; Step 12 adds feedback-driven improvement, model comparison, calibration fitting and the change-risk gate verdict (Admin-only). Nothing here is production-ready inference."
        actions={
          <Button disabled={loading} onClick={() => void load()}>
            Refresh
          </Button>
        }
      />
      <DecisionStaleBanner staleSince={statusLoad.staleSince} />
      <DecisionStaleBanner staleSince={queueLoad.staleSince} />
      <DecisionStaleBanner staleSince={protoLoad.staleSince} />
      <DecisionStaleBanner staleSince={adminLoad.staleSince} />
      {unavailableSources.length > 0 ? (
        <p className="form-note" role="alert">
          Source unavailable or stale: {unavailableSources.join(", ")}.
          Affected sections keep their last-good values labelled stale,
          or are unavailable — never empty, zero or healthy by default.
        </p>
      ) : null}
      {loading && !hasLoaded ? (
        <>
          <LoadingState label="Loading decision intelligence…" />
          <Skeleton lines={4} label="Loading decision intelligence" />
        </>
      ) : error && !hasLoaded ? (
        <ErrorState
          title="Could not load decision intelligence"
          description="The intelligence status could not be loaded. No cached or placeholder values are shown."
          details={safeDecisionError(error)}
          onRetry={() => void load()}
        />
      ) : status ? (
        <>
          <Card title="Providers">
            <p className="form-note" style={{ marginTop: 0 }}>
              The rules provider is in-process and deterministic — no
              model, no network, no confidence score.{" "}
              <strong>laya-onnx</strong> and <strong>onnx-local</strong>{" "}
              are not configured in Step 9: no ONNX Runtime is bundled
              and no model checkpoint is loaded. They are shown as
              unavailable, never as available.
            </p>
            {status.providers.length === 0 ? (
              <EmptyState
                title="No providers registered"
                description="The engine reported no intelligence providers."
              />
            ) : (
              <DataTable
                columns={providerColumns}
                rows={status.providers}
                rowKey={(r) => r.providerId}
                searchPlaceholder="Search providers"
                searchText={(r) => `${r.providerId} ${r.displayName} ${r.kind} ${r.status} ${r.health}`}
                pageSize={25}
                emptyTitle="No providers match"
                emptyDescription="No providers match the table search."
              />
            )}
            <dl className="kv-list" style={{ marginTop: 16 }}>
              <dt>Cloud inference (D-08)</dt>
              <dd>
                {status.cloudInference.allowed ? (
                  <Badge tone="warning">Cloud allowed</Badge>
                ) : (
                  <Badge tone="ok">Local-only — no cloud provider approved</Badge>
                )}{" "}
                {status.cloudInference.note}
              </dd>
              <dt>Auto-acceptance</dt>
              <dd>
                {status.autoAcceptance.enabledUseCases.length === 0 ? (
                  <>
                    <Badge tone="info">Empty — every decision needs human review</Badge>{" "}
                  </>
                ) : null}
                {status.autoAcceptance.note}
              </dd>
              <dt>Feature extractor</dt>
              <dd>
                v{status.featureExtractorVersion} (allow-list-only, redacted
                fail-closed) · evaluation harness v{status.harnessVersion}
              </dd>
              <dt>Decisions awaiting review</dt>
              <dd>{proposedCount}</dd>
            </dl>
          </Card>


          <DecisionSecondary title="Laya prototype (evaluation-only)">
          <div style={{ marginTop: 20 }}>
            <Card title="Laya prototype (evaluation-only)">
              <p className="form-note" style={{ marginTop: 0 }}>
                <Badge tone="warning">Prototype</Badge>{" "}
                <Badge tone="muted">Evaluation-only</Badge>{" "}
                The Laya runtime is not configured: no <strong>ort</strong> /{" "}
                <strong>laya-onnx</strong> crate is approved (OPEN-9-1), so
                no live inference runs. A run against{" "}
                <strong>laya-onnx</strong> is recorded as blocked with the
                reason — never as evaluated. The rules provider stays
                active; production wiring needs a second explicit approval
                after prototype evaluation.
              </p>
              {!protoStatus ? (
                <EmptyState
                  title="Prototype status unavailable"
                  description="The engine did not return prototype status."
                />
              ) : (
                <>
                  <dl className="kv-list">
                    <dt>Runtime</dt>
                    <dd>
                      <Badge tone="warning">
                        {protoStatus.runtime.provider} — {protoStatus.runtime.state}
                      </Badge>{" "}
                      {protoStatus.runtime.blockedReason}
                    </dd>
                    <dt>Missing crates</dt>
                    <dd>
                      {protoStatus.runtime.missingCrates.map((c) => (
                        <div key={c} className="mono" style={{ margin: 0 }}>{c}</div>
                      ))}
                    </dd>
                    <dt>Load checklist</dt>
                    <dd>
                      {asArray(asRecord(protoStatus.runtime.loadChecklist).checks).map((c) => {
                        const row = asRecord(c);
                        return (
                          <div key={asString(row.check)}>
                            <strong>{asString(row.check)}</strong>: {asString(row.status)} — {asString(row.detail)}
                          </div>
                        );
                      })}
                    </dd>
                    <dt>Production wiring</dt>
                    <dd>
                      {protoStatus.productionWiring.allowed ? (
                        <Badge tone="warning">Allowed</Badge>
                      ) : (
                        <Badge tone="ok">Not wired — second approval required</Badge>
                      )}{" "}
                      {protoStatus.productionWiring.note}
                    </dd>
                    <dt>Runs</dt>
                    <dd>
                      {protoStatus.counts.completedRuns} completed ·{" "}
                      {protoStatus.counts.blockedRuns} blocked ·{" "}
                      {protoStatus.counts.checkpoints} checkpoint
                      {protoStatus.counts.checkpoints === 1 ? "" : "s"} registered
                    </dd>
                  </dl>

                  <h3 style={{ margin: "16px 0 8px" }}>Checkpoint identities</h3>
                  <p className="form-note" style={{ marginTop: 0 }}>
                    Identity only — checkpoint id, revision, licence, opset
                    18 and provenance. No artifact is bundled, downloaded
                    or loaded. Only Apache 2.0 + opset 18 are accepted.
                  </p>
                  {protoCheckpoints.length === 0 ? (
                    <EmptyState
                      title="No checkpoint registered"
                      description="No checkpoint identity is registered yet. The recommended classic multilingual checkpoint is convaiinnovations/laya-multilingual."
                    />
                  ) : (
                    <DataTable
                      columns={checkpointColumns}
                      rows={protoCheckpoints}
                      rowKey={(r) => r.id}
                      searchPlaceholder="Search checkpoints"
                      searchText={(r) => `${r.checkpointId} ${r.revision ?? ""} ${r.licence}`}
                      pageSize={25}
                      emptyTitle="No checkpoints match"
                      emptyDescription="No checkpoints match the table search."
                    />
                  )}
                  {canAdmin ? (
                    <div style={{ marginTop: 16 }}>
                      <h3 style={{ margin: "0 0 8px" }}>Register a checkpoint identity</h3>
                      <div style={{ display: "flex", flexWrap: "wrap", gap: 12, alignItems: "flex-end" }}>
                        <TextField
                          id="intel-ck-id"
                          label="Checkpoint id"
                          value={regCkId}
                          onChange={(e) => setRegCkId(e.target.value)}
                          disabled={regCkBusy}
                        />
                        <TextField
                          id="intel-ck-revision"
                          label="Revision (optional)"
                          value={regRevision}
                          onChange={(e) => setRegRevision(e.target.value)}
                          disabled={regCkBusy}
                        />
                        <TextField
                          id="intel-ck-source"
                          label="Source URL"
                          value={regSourceUrl}
                          onChange={(e) => setRegSourceUrl(e.target.value)}
                          disabled={regCkBusy}
                        />
                        <TextField
                          id="intel-ck-sha"
                          label="Artifact SHA-256 (optional — omit until verified)"
                          value={regSha256}
                          onChange={(e) => setRegSha256(e.target.value)}
                          disabled={regCkBusy}
                        />
                        <TextField
                          id="intel-ck-notes"
                          label="Notes"
                          value={regNotes}
                          onChange={(e) => setRegNotes(e.target.value)}
                          disabled={regCkBusy}
                        />
                        <Button disabled={regCkBusy} onClick={() => void registerCheckpoint()}>
                          Register checkpoint
                        </Button>
                      </div>
                      <p className="form-note">
                        Licence is fixed to Apache 2.0 and opset to 18 for
                        the prototype. A SHA-256 left blank means the
                        artifact has not been hash-verified — it is never
                        shown as verified.
                      </p>
                    </div>
                  ) : null}

                  {canAdmin ? (
                    <>
                      <h3 style={{ margin: "16px 0 8px" }}>Prototype runs</h3>
                      <p className="form-note" style={{ marginTop: 0 }}>
                        Runs report on held-out datasets only. A{" "}
                        <strong>rules</strong> run computes real metrics plus
                        calibration / abstention analysis against the Step 9
                        baseline. A <strong>laya-onnx</strong> run is recorded
                        as blocked. Change-risk runs are refused (gated,
                        S-14).
                      </p>
                      {protoRuns.length === 0 ? (
                        <EmptyState
                          title="No prototype runs yet"
                          description="No prototype runs have been recorded. Run one against a held-out dataset below."
                        />
                      ) : (
                        <DataTable
                          columns={protoRunColumns}
                          rows={protoRuns}
                          rowKey={(r) => r.runId}
                          searchPlaceholder="Search runs"
                          searchText={(r) => `${r.runId} ${r.useCase} ${r.providerId} ${r.status}`}
                          pageSize={25}
                          emptyTitle="No runs match"
                          emptyDescription="No runs match the table search."
                        />
                      )}
                      <div style={{ marginTop: 16 }}>
                        <h3 style={{ margin: "0 0 8px" }}>Run the prototype</h3>
                        <div style={{ display: "flex", flexWrap: "wrap", gap: 12, alignItems: "flex-end" }}>
                          <label className="filter-select" htmlFor="intel-proto-usecase">
                            <span className="filter-select-label">Use case</span>
                            <select
                              id="intel-proto-usecase"
                              className="field-input"
                              value={runUseCase}
                              onChange={(e) => setRunUseCase(e.target.value)}
                              disabled={runBusy}
                            >
                              <option value="incident.duplicate_detection">incident.duplicate_detection</option>
                              <option value="incident.classification">incident.classification</option>
                            </select>
                          </label>
                          <label className="filter-select" htmlFor="intel-proto-provider">
                            <span className="filter-select-label">Provider</span>
                            <select
                              id="intel-proto-provider"
                              className="field-input"
                              value={runProvider}
                              onChange={(e) => setRunProvider(e.target.value)}
                              disabled={runBusy}
                            >
                              <option value="rules">rules</option>
                              <option value="laya-onnx">laya-onnx</option>
                              <option value="onnx-local">onnx-local</option>
                            </select>
                          </label>
                          <label className="filter-select" htmlFor="intel-proto-dataset">
                            <span className="filter-select-label">Held-out dataset</span>
                            <select
                              id="intel-proto-dataset"
                              className="field-input"
                              value={runDatasetId}
                              onChange={(e) => setRunDatasetId(e.target.value)}
                              disabled={runBusy}
                            >
                              <option value="">Select a dataset…</option>
                              {datasets
                                .filter((d) => d.split === "held-out" && d.status === "active" && d.useCase === runUseCase)
                                .map((d) => (
                                  <option key={d.datasetId} value={d.datasetId}>
                                    {d.datasetId} ({d.useCase}, {d.rowCount} rows)
                                  </option>
                                ))}
                            </select>
                          </label>
                          <label className="filter-select" htmlFor="intel-proto-checkpoint">
                            <span className="filter-select-label">Checkpoint (for laya-onnx)</span>
                            <select
                              id="intel-proto-checkpoint"
                              className="field-input"
                              value={runCheckpointId}
                              onChange={(e) => setRunCheckpointId(e.target.value)}
                              disabled={runBusy}
                            >
                              <option value="">None</option>
                              {protoCheckpoints.map((c) => (
                                <option key={c.id} value={c.checkpointId}>
                                  {c.checkpointId}
                                </option>
                              ))}
                            </select>
                          </label>
                          <Button disabled={runBusy} onClick={() => void runPrototype()}>
                            Run prototype
                          </Button>
                        </div>
                      </div>
                    </>
                  ) : (
                    <p className="form-note" style={{ marginTop: 16 }}>
                      Prototype runs are Admin-only (`intel:admin`).
                    </p>
                  )}
                </>
              )}
            </Card>
          </div>
          </DecisionSecondary>

          <div style={{ marginTop: 20 }}>
            <Card title="Use cases">
              {status.useCases.length === 0 ? (
                <EmptyState
                  title="No use cases registered"
                  description="The engine reported no intelligence use cases."
                />
              ) : (
                <DataTable
                  columns={useCaseColumns}
                  rows={status.useCases}
                  rowKey={(r) => r.useCase}
                  searchPlaceholder="Search use cases"
                  searchText={(r) => `${r.useCase} ${r.decisionType} ${r.providerId ?? ""} ${r.status}`}
                  pageSize={25}
                  emptyTitle="No use cases match"
                  emptyDescription="No use cases match the table search."
                />
              )}
            </Card>
          </div>

          <div style={{ marginTop: 20 }}>
            <Card title={queueLoad.hasLoaded ? `Review queue — ${queue.length} proposed` : "Review queue — count unknown"}>
              <p className="form-note" style={{ marginTop: 0 }}>
                Suggestions only. Reviewing one records feedback for
                later evaluation — it never changes the source record,
                never merges duplicates, and never applies a
                classification on its own.
              </p>
              {adminError ? (
                <ErrorState
                  title="A section could not be loaded"
                  description={adminError}
                  onRetry={() => void load()}
                />
              ) : null}
              {queue.length === 0 ? (
                <EmptyState
                  title={queueLoad.hasLoaded ? "Nothing awaiting review" : "Review queue unavailable"}
                  description={queueLoad.hasLoaded ? "No proposed decisions are waiting. New incidents get a duplicate suggestion automatically when a similar incident exists, and a triage classification when the rules match; anything else can be requested below." : "The review queue could not be loaded, so whether decisions are awaiting review is unknown — not zero."}
                />
              ) : (
                <DataTable
                  columns={queueColumns}
                  rows={queue}
                  rowKey={(r) => r.decisionId}
                  searchPlaceholder="Search decisions"
                  searchText={(r) => `${r.useCase} ${r.sourceRecord.type} ${r.sourceRecord.id} ${decisionSummary(r)}`}
                  pageSize={25}
                  emptyTitle="No decisions match"
                  emptyDescription="No decisions match the table search."
                />
              )}
            </Card>
          </div>

          <div style={{ marginTop: 20 }}>
            <Card title="Request a suggestion">
              <p className="form-note" style={{ marginTop: 0 }}>
                Pick an incident and a use case. The engine first reads
                the record&apos;s allow-listed, redacted features (shown
                below, so you see exactly what the provider sees), then
                asks the provider. The record&apos;s current version is
                used, so a record changed since you loaded it is refused
                rather than decided on stale data.
              </p>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 12, alignItems: "flex-end" }}>
                <TextField
                  id="intel-req-record"
                  label="Incident id or number"
                  value={reqRecordId}
                  onChange={(e) => setReqRecordId(e.target.value)}
                  placeholder="INC-000001"
                  disabled={reqBusy}
                />
                <label className="filter-select" htmlFor="intel-req-usecase">
                  <span className="filter-select-label">Use case</span>
                  <select
                    id="intel-req-usecase"
                    className="field-input"
                    value={reqUseCase}
                    onChange={(e) => setReqUseCase(e.target.value)}
                    disabled={reqBusy || activeUseCases.length === 0}
                  >
                    {activeUseCases.map((u) => (
                      <option key={u.useCase} value={u.useCase}>
                        {u.useCase}
                      </option>
                    ))}
                  </select>
                </label>
                <Button disabled={reqBusy || activeUseCases.length === 0} onClick={() => void requestSuggestion()}>
                  Request suggestion
                </Button>
              </div>
              {reqError ? (
                <ErrorState
                  title="Could not request a suggestion"
                  description={reqError}
                />
              ) : null}
              {reqFeatures ? (
                <div style={{ marginTop: 12 }}>
                  <p className="form-note" role="status">
                    Features extracted for {reqFeatures.recordType}{" "}
                    {reqFeatures.recordId} (v{reqFeatures.recordVersion},
                    extractor v{reqFeatures.extractorVersion}):{" "}
                    {reqFeatures.tokens.length} tokens. Fields are the
                    allow-listed columns only — no secrets, no
                    resolution notes, no sync state.
                  </p>
                  <dl className="kv-list">
                    {Object.entries(reqFeatures.fields).map(([k, v]) => (
                      <div key={k}>
                        <dt>{k}</dt>
                        <dd className="mono">
                          {typeof v === "string" || typeof v === "number"
                            ? String(v)
                            : JSON.stringify(v)}
                        </dd>
                      </div>
                    ))}
                  </dl>
                </div>
              ) : null}
              {reqDecision ? (
                <p className="form-note" role="status" style={{ marginTop: 12 }}>
                  Decision {reqDecision.decisionId} is{" "}
                  {decisionStateLabel(reqDecision.state)}:{" "}
                  {decisionSummary(reqDecision)}
                </p>
              ) : null}
            </Card>
          </div>

          {canAdmin ? (
            <>
              <DecisionSecondary title="Model registry">
              <div style={{ marginTop: 20 }}>
                <Card title="Model registry">
                  <p className="form-note" style={{ marginTop: 0 }}>
                    Rule-pack cards are the only active models in Step 9.
                    Approval needs a passed evaluation for this exact
                    version and a different approver than the owner or
                    registrant (separation of duties). Activating a
                    version supersedes the current active one.
                  </p>
                  {models.length === 0 ? (
                    <EmptyState
                      title="No models registered"
                      description="The engine reported no model cards."
                    />
                  ) : (
                    <DataTable
                      columns={modelColumns}
                      rows={models}
                      rowKey={(r) => `${r.modelId}@${r.version}`}
                      searchPlaceholder="Search models"
                      searchText={(r) => `${r.modelId} ${r.version} ${r.useCase} ${r.kind} ${r.runtime} ${r.status} ${r.owner}`}
                      pageSize={25}
                      emptyTitle="No models match"
                      emptyDescription="No models match the table search."
                    />
                  )}
                  <div style={{ marginTop: 16 }}>
                    <h3 style={{ margin: "0 0 8px" }}>Register a model card</h3>
                    <div style={{ display: "flex", flexWrap: "wrap", gap: 12, alignItems: "flex-end" }}>
                      <TextField
                        id="intel-reg-id"
                        label="Model id"
                        value={regModelId}
                        onChange={(e) => setRegModelId(e.target.value)}
                        placeholder="rules-classification"
                        disabled={regBusy}
                      />
                      <TextField
                        id="intel-reg-version"
                        label="Version"
                        value={regVersion}
                        onChange={(e) => setRegVersion(e.target.value)}
                        placeholder="1.0.0"
                        disabled={regBusy}
                      />
                      <label className="filter-select" htmlFor="intel-reg-usecase">
                        <span className="filter-select-label">Use case</span>
                        <select
                          id="intel-reg-usecase"
                          className="field-input"
                          value={regUseCase}
                          onChange={(e) => setRegUseCase(e.target.value)}
                          disabled={regBusy}
                        >
                          {(status?.useCases ?? []).map((u) => (
                            <option key={u.useCase} value={u.useCase}>
                              {u.useCase}
                            </option>
                          ))}
                        </select>
                      </label>
                      <label className="filter-select" htmlFor="intel-reg-kind">
                        <span className="filter-select-label">Kind</span>
                        <select
                          id="intel-reg-kind"
                          className="field-input"
                          value={regKind}
                          onChange={(e) => setRegKind(e.target.value as typeof regKind)}
                          disabled={regBusy}
                        >
                          <option value="rule_based">rule_based</option>
                          <option value="statistical">statistical</option>
                          <option value="ml">ml</option>
                        </select>
                      </label>
                      <label className="filter-select" htmlFor="intel-reg-runtime">
                        <span className="filter-select-label">Runtime</span>
                        <select
                          id="intel-reg-runtime"
                          className="field-input"
                          value={regRuntime}
                          onChange={(e) => setRegRuntime(e.target.value as typeof regRuntime)}
                          disabled={regBusy}
                        >
                          <option value="rules">rules</option>
                          <option value="statistical">statistical</option>
                          <option value="onnx">onnx</option>
                          <option value="laya-adapter">laya-adapter</option>
                        </select>
                      </label>
                      <TextField
                        id="intel-reg-owner"
                        label="Owner"
                        value={regOwner}
                        onChange={(e) => setRegOwner(e.target.value)}
                        placeholder="admin"
                        disabled={regBusy}
                      />
                      <TextField
                        id="intel-reg-limitations"
                        label="Limitations"
                        value={regLimitations}
                        onChange={(e) => setRegLimitations(e.target.value)}
                        placeholder="Known limitations"
                        disabled={regBusy}
                      />
                      <Button disabled={regBusy} onClick={() => void registerModel()}>
                        Register model
                      </Button>
                    </div>
                  </div>
                </Card>
              </div>
              </DecisionSecondary>

              <DecisionSecondary title="Datasets">
              <div style={{ marginTop: 20 }}>
                <Card title="Datasets">
                  <p className="form-note" style={{ marginTop: 0 }}>
                    Versioned datasets per use case (S-20). Splits are
                    disjoint — a record lives in at most one split of a
                    use case. Only redacted, explicitly approved,
                    labelled Molecule data belongs here; a secret-shaped
                    label quarantines the dataset as a data incident.
                  </p>
                  {datasets.length === 0 ? (
                    <EmptyState
                      title="No datasets yet"
                      description="No datasets have been created. Create a held-out dataset first, then add labelled rows through the API."
                    />
                  ) : (
                    <DataTable
                      columns={datasetColumns}
                      rows={datasets}
                      rowKey={(r) => r.datasetId}
                      searchPlaceholder="Search datasets"
                      searchText={(r) => `${r.datasetId} ${r.useCase} ${r.split} ${r.status}`}
                      pageSize={25}
                      emptyTitle="No datasets match"
                      emptyDescription="No datasets match the table search."
                    />
                  )}
                  <div style={{ marginTop: 16 }}>
                    <h3 style={{ margin: "0 0 8px" }}>Create a dataset</h3>
                    <div style={{ display: "flex", flexWrap: "wrap", gap: 12, alignItems: "flex-end" }}>
                      <label className="filter-select" htmlFor="intel-ds-usecase">
                        <span className="filter-select-label">Use case</span>
                        <select
                          id="intel-ds-usecase"
                          className="field-input"
                          value={newDsUseCase}
                          onChange={(e) => setNewDsUseCase(e.target.value)}
                          disabled={dsBusy}
                        >
                          {(status?.useCases ?? []).map((u) => (
                            <option key={u.useCase} value={u.useCase}>
                              {u.useCase}
                            </option>
                          ))}
                        </select>
                      </label>
                      <label className="filter-select" htmlFor="intel-ds-split">
                        <span className="filter-select-label">Split</span>
                        <select
                          id="intel-ds-split"
                          className="field-input"
                          value={newDsSplit}
                          onChange={(e) => setNewDsSplit(e.target.value as typeof newDsSplit)}
                          disabled={dsBusy}
                        >
                          <option value="train">train</option>
                          <option value="calibration">calibration</option>
                          <option value="held-out">held-out</option>
                        </select>
                      </label>
                      <TextField
                        id="intel-ds-source"
                        label="Provenance source"
                        value={newDsSource}
                        onChange={(e) => setNewDsSource(e.target.value)}
                        placeholder="step9 evaluation fixture"
                        disabled={dsBusy}
                      />
                      <Button disabled={dsBusy} onClick={() => void createDataset()}>
                        Create dataset
                      </Button>
                    </div>
                  </div>
                </Card>
              </div>
              </DecisionSecondary>

              <DecisionSecondary title="Evaluations">
              <div style={{ marginTop: 20 }}>
                <Card title="Evaluations">
                  <p className="form-note" style={{ marginTop: 0 }}>
                    Evaluations run against held-out datasets only, with
                    thresholds fixed before the run (defaults: precision
                    0.70, recall 0.60, F1 0.65, max false-positive rate
                    0.25, max abstention 0.50). The baseline is the rules
                    provider itself — there is no ML model to beat yet,
                    so the baseline margin is 0 by construction.
                  </p>
                  {evaluations.length === 0 ? (
                    <EmptyState
                      title="No evaluations yet"
                      description="No evaluations have been run. Run one against a held-out dataset below."
                    />
                  ) : (
                    <DataTable
                      columns={evaluationColumns}
                      rows={evaluations}
                      rowKey={(r) => r.evaluationId}
                      searchPlaceholder="Search evaluations"
                      searchText={(r) => `${r.evaluationId} ${r.useCase} ${r.modelId} ${r.modelVersion} ${r.datasetId}`}
                      pageSize={25}
                      emptyTitle="No evaluations match"
                      emptyDescription="No evaluations match the table search."
                    />
                  )}
                  <div style={{ marginTop: 16 }}>
                    <h3 style={{ margin: "0 0 8px" }}>Run an evaluation</h3>
                    <div style={{ display: "flex", flexWrap: "wrap", gap: 12, alignItems: "flex-end" }}>
                      <label className="filter-select" htmlFor="intel-ev-usecase">
                        <span className="filter-select-label">Use case</span>
                        <select
                          id="intel-ev-usecase"
                          className="field-input"
                          value={evalUseCase}
                          onChange={(e) => setEvalUseCase(e.target.value)}
                          disabled={evalBusy}
                        >
                          {(status?.useCases ?? []).map((u) => (
                            <option key={u.useCase} value={u.useCase}>
                              {u.useCase}
                            </option>
                          ))}
                        </select>
                      </label>
                      <TextField
                        id="intel-ev-model"
                        label="Model id"
                        value={evalModelId}
                        onChange={(e) => setEvalModelId(e.target.value)}
                        disabled={evalBusy}
                      />
                      <TextField
                        id="intel-ev-version"
                        label="Model version"
                        value={evalVersion}
                        onChange={(e) => setEvalVersion(e.target.value)}
                        disabled={evalBusy}
                      />
                      <label className="filter-select" htmlFor="intel-ev-dataset">
                        <span className="filter-select-label">Held-out dataset</span>
                        <select
                          id="intel-ev-dataset"
                          className="field-input"
                          value={evalDatasetId}
                          onChange={(e) => setEvalDatasetId(e.target.value)}
                          disabled={evalBusy}
                        >
                          <option value="">Select a dataset…</option>
                          {datasets
                            .filter((d) => d.split === "held-out" && d.status === "active")
                            .map((d) => (
                              <option key={d.datasetId} value={d.datasetId}>
                                {d.datasetId} ({d.useCase}, {d.rowCount} rows)
                              </option>
                            ))}
                        </select>
                      </label>
                      <Button disabled={evalBusy} onClick={() => void runEvaluation()}>
                        Run evaluation
                      </Button>
                    </div>
                  </div>
                </Card>
              </div>
              </DecisionSecondary>

              <DecisionSecondary title="Advanced intelligence (Step 12)">
              <div style={{ marginTop: 20 }}>
                <Card title="Advanced intelligence (Step 12)">
                  <p className="form-note" style={{ marginTop: 0 }}>
                    Feedback-driven improvement, per-use-case thresholds,
                    model comparison, calibration fitting, and the
                    change-risk gate verdict. Nothing here auto-applies:
                    feedback never changes a live provider, a fitted
                    calibration is never applied to live decisions, and a
                    gate verdict never un-gates change risk.
                  </p>

                  <h3 style={{ margin: "16px 0 8px" }}>Feedback-driven improvement</h3>
                  {feedbackSummary === null ? (
                    <EmptyState
                      title="No feedback summary"
                      description="The feedback summary could not be loaded."
                    />
                  ) : (
                    <>
                      <DataTable
                        columns={feedbackColumns}
                        rows={feedbackSummary.perUseCase}
                        rowKey={(r) => r.useCase}
                        searchPlaceholder="Search use cases"
                        searchText={(r) => r.useCase}
                        pageSize={25}
                        emptyTitle="No feedback yet"
                        emptyDescription="No feedback has been recorded for any use case."
                      />
                      {feedbackSummary.perUseCase.map((u) => (
                        <p key={u.useCase} className="form-note">
                          <strong>{u.useCase}:</strong> {u.recommendation}
                        </p>
                      ))}
                      <p className="form-note">
                        {feedbackSummary.note}
                      </p>
                    </>
                  )}

                  <h3 style={{ margin: "16px 0 8px" }}>Per-use-case thresholds</h3>
                  <p className="form-note" style={{ marginTop: 0 }}>
                    Stored on the use-case row — the source of truth that
                    evaluations, comparisons, and the rules provider read.
                    Changing a threshold is audited; it affects the next
                    run, never stored history.
                  </p>
                  {Object.values(thresholdsByUseCase).map((t) => (
                    <p key={t.useCase} className="form-note">
                      <strong>{t.useCase}</strong> ({t.status}):{" "}
                      {Object.entries(t.thresholds).map(([k, v]) => `${k} ${v}`).join(" · ") || "no thresholds stored"}
                    </p>
                  ))}
                  <div style={{ display: "flex", flexWrap: "wrap", gap: 12, alignItems: "flex-end" }}>
                    <label className="filter-select" htmlFor="intel-thr-usecase">
                      <span className="filter-select-label">Use case</span>
                      <select
                        id="intel-thr-usecase"
                        className="field-input"
                        value={thrUseCase}
                        onChange={(e) => {
                          const v = e.target.value;
                          setThrUseCase(v);
                          setThrKey(THRESHOLD_KEYS[v]?.[0] ?? "minPrecision");
                        }}
                        disabled={thrBusy}
                      >
                        {Object.keys(THRESHOLD_KEYS).map((u) => (
                          <option key={u} value={u}>{u}</option>
                        ))}
                      </select>
                    </label>
                    <label className="filter-select" htmlFor="intel-thr-key">
                      <span className="filter-select-label">Threshold</span>
                      <select
                        id="intel-thr-key"
                        className="field-input"
                        value={thrKey}
                        onChange={(e) => setThrKey(e.target.value)}
                        disabled={thrBusy}
                      >
                        {(THRESHOLD_KEYS[thrUseCase] ?? []).map((k) => (
                          <option key={k} value={k}>{k}</option>
                        ))}
                      </select>
                    </label>
                    <TextField
                      id="intel-thr-value"
                      label="New value"
                      value={thrValue}
                      onChange={(e) => setThrValue(e.target.value)}
                      disabled={thrBusy}
                    />
                    <Button disabled={thrBusy} onClick={() => void setThreshold()}>
                      Set threshold
                    </Button>
                  </div>

                  <h3 style={{ margin: "16px 0 8px" }}>Model comparison</h3>
                  <p className="form-note" style={{ marginTop: 0 }}>
                    The rules baseline and every configured provider over
                    the same held-out dataset, with identical harness
                    metrics and margins against the rules baseline. A
                    not-configured provider (laya-onnx, onnx-local) is
                    recorded blocked with its reason — no metrics are
                    shown for it, because none were measured.
                  </p>
                  {comparisons.length === 0 ? (
                    <EmptyState
                      title="No comparisons yet"
                      description="No model comparisons have been run. Run one against a held-out dataset below."
                    />
                  ) : (
                    <DataTable
                      columns={comparisonColumns}
                      rows={comparisons}
                      rowKey={(r) => r.comparisonId}
                      searchPlaceholder="Search comparisons"
                      searchText={(r) => `${r.comparisonId} ${r.useCase} ${r.datasetId}`}
                      pageSize={25}
                      emptyTitle="No comparisons match"
                      emptyDescription="No comparisons match the table search."
                    />
                  )}
                  {selectedComparison ? (
                    <div style={{ marginTop: 12 }}>
                      <h4 style={{ margin: "0 0 8px" }}>Providers — {selectedComparison.comparisonId}</h4>
                      <dl className="kv-list">
                        {selectedComparison.results.providers.map((pr) => (
                          <div key={pr.providerId}>
                            <dt>{pr.providerId}</dt>
                            <dd>
                              {pr.status === "blocked"
                                ? `Blocked — ${pr.blockedReason ?? "no runtime"} (not evaluated, no metrics)`
                                : `F1 ${pr.headlineF1 === null ? "—" : pr.headlineF1.toFixed(3)} · margin ${pr.marginVsBaseline === null ? "—" : pr.marginVsBaseline.toFixed(3)} · ${pr.passed === null ? "—" : pr.passed ? "passed" : "failed"} · ${pr.rowsEvaluated} rows evaluated`}
                            </dd>
                          </div>
                        ))}
                      </dl>
                      <p className="form-note">{selectedComparison.notes}</p>
                    </div>
                  ) : null}
                  <div style={{ marginTop: 16 }}>
                    <div style={{ display: "flex", flexWrap: "wrap", gap: 12, alignItems: "flex-end" }}>
                      <label className="filter-select" htmlFor="intel-cmp-usecase">
                        <span className="filter-select-label">Use case</span>
                        <select
                          id="intel-cmp-usecase"
                          className="field-input"
                          value={cmpUseCase}
                          onChange={(e) => setCmpUseCase(e.target.value)}
                          disabled={cmpBusy}
                        >
                          {activeUseCases.map((u) => (
                            <option key={u.useCase} value={u.useCase}>{u.useCase}</option>
                          ))}
                        </select>
                      </label>
                      <label className="filter-select" htmlFor="intel-cmp-dataset">
                        <span className="filter-select-label">Held-out dataset</span>
                        <select
                          id="intel-cmp-dataset"
                          className="field-input"
                          value={cmpDatasetId}
                          onChange={(e) => setCmpDatasetId(e.target.value)}
                          disabled={cmpBusy}
                        >
                          <option value="">Select a dataset…</option>
                          {datasets
                            .filter((d) => d.useCase === cmpUseCase && d.split === "held-out" && d.status === "active")
                            .map((d) => (
                              <option key={d.datasetId} value={d.datasetId}>
                                {d.datasetId} ({d.rowCount} rows)
                              </option>
                            ))}
                        </select>
                      </label>
                      <Button disabled={cmpBusy} onClick={() => void runComparison()}>
                        Run comparison
                      </Button>
                    </div>
                  </div>

                  <h3 style={{ margin: "16px 0 8px" }}>Calibration fitting</h3>
                  <p className="form-note" style={{ marginTop: 0 }}>
                    Temperature scaling fitted on a calibration-split
                    dataset (never on held-out data). Classification is
                    not-applicable — the rules provider carries no
                    confidence, so there is nothing to calibrate. A fitted
                    temperature is a recorded analysis artifact; it is
                    never applied to live decisions.
                  </p>
                  {calibrations.length === 0 ? (
                    <EmptyState
                      title="No calibrations yet"
                      description="No calibration has been fitted. Fit one against a calibration-split dataset below."
                    />
                  ) : (
                    <DataTable
                      columns={calibrationColumns}
                      rows={calibrations}
                      rowKey={(r) => r.calibrationId}
                      searchPlaceholder="Search calibrations"
                      searchText={(r) => `${r.calibrationId} ${r.useCase} ${r.providerId} ${r.datasetId}`}
                      pageSize={25}
                      emptyTitle="No calibrations match"
                      emptyDescription="No calibrations match the table search."
                    />
                  )}
                  {selectedCalibration ? (
                    <div style={{ marginTop: 12 }}>
                      <h4 style={{ margin: "0 0 8px" }}>Calibration bins — {selectedCalibration.calibrationId}</h4>
                      {selectedCalibration.status === "fitted" ? (
                        <dl className="kv-list">
                          {selectedCalibration.bins.map((b) => (
                            <div key={b.bin}>
                              <dt>{b.bin}</dt>
                              <dd>
                                n {b.n} · mean score {b.meanScore === null ? "—" : b.meanScore} · observed precision {b.observedPrecision === null ? "—" : b.observedPrecision}
                              </dd>
                            </div>
                          ))}
                        </dl>
                      ) : (
                        <p className="form-note">
                          {selectedCalibration.status === "blocked"
                            ? `Blocked — ${selectedCalibration.blockedReason ?? "no runtime"}`
                            : selectedCalibration.notes}
                        </p>
                      )}
                    </div>
                  ) : null}
                  <div style={{ marginTop: 16 }}>
                    <div style={{ display: "flex", flexWrap: "wrap", gap: 12, alignItems: "flex-end" }}>
                      <label className="filter-select" htmlFor="intel-cal-usecase">
                        <span className="filter-select-label">Use case</span>
                        <select
                          id="intel-cal-usecase"
                          className="field-input"
                          value={calUseCase}
                          onChange={(e) => setCalUseCase(e.target.value)}
                          disabled={calBusy}
                        >
                          {activeUseCases.map((u) => (
                            <option key={u.useCase} value={u.useCase}>{u.useCase}</option>
                          ))}
                        </select>
                      </label>
                      <label className="filter-select" htmlFor="intel-cal-dataset">
                        <span className="filter-select-label">Calibration dataset</span>
                        <select
                          id="intel-cal-dataset"
                          className="field-input"
                          value={calDatasetId}
                          onChange={(e) => setCalDatasetId(e.target.value)}
                          disabled={calBusy}
                        >
                          <option value="">Select a dataset…</option>
                          {datasets
                            .filter((d) => d.useCase === calUseCase && d.split === "calibration" && d.status === "active")
                            .map((d) => (
                              <option key={d.datasetId} value={d.datasetId}>
                                {d.datasetId} ({d.rowCount} rows)
                              </option>
                            ))}
                        </select>
                      </label>
                      <label className="filter-select" htmlFor="intel-cal-provider">
                        <span className="filter-select-label">Provider</span>
                        <select
                          id="intel-cal-provider"
                          className="field-input"
                          value={calProvider}
                          onChange={(e) => setCalProvider(e.target.value)}
                          disabled={calBusy}
                        >
                          <option value="rules">rules</option>
                          <option value="laya-onnx">laya-onnx</option>
                          <option value="onnx-local">onnx-local</option>
                        </select>
                      </label>
                      <Button disabled={calBusy} onClick={() => void fitCalibration()}>
                        Fit calibration
                      </Button>
                    </div>
                  </div>

                  <h3 style={{ margin: "16px 0 8px" }}>Change-risk gate (S-14)</h3>
                  <p className="form-note" style={{ marginTop: 0 }}>
                    Change risk ships only with sufficient historical data,
                    a passed held-out evaluation, and demonstrated
                    calibration/abstention. This section evaluates the gate
                    against real data and records the verdict. A verdict of
                    refused is the honest outcome until all three
                    conditions are met — and recording a verdict never
                    un-gates the use case.
                  </p>
                  {latestGateVerdict === null ? (
                    <EmptyState
                      title="Gate not evaluated yet"
                      description="No gate verdict has been recorded. Evaluate the gate below."
                    />
                  ) : (
                    <>
                      <p>
                        <Badge tone={latestGateVerdict.verdict === "met" ? "ok" : "warning"}>
                          {gateVerdictLabel(latestGateVerdict.verdict)}
                        </Badge>{" "}
                        <span className="form-note">
                          {latestGateVerdict.verdictId} · by {latestGateVerdict.evaluatedBy} · {latestGateVerdict.evaluatedAt}
                        </span>
                      </p>
                      <dl className="kv-list">
                        {latestGateVerdict.conditions.map((c) => (
                          <div key={c.id}>
                            <dt>{gateConditionLabel(c.id)}</dt>
                            <dd>
                              <Badge tone={c.met ? "ok" : "warning"}>{c.met ? "Met" : "Not met"}</Badge>{" "}
                              {c.detail}
                            </dd>
                          </div>
                        ))}
                      </dl>
                      <p className="form-note">{latestGateVerdict.notes}</p>
                      {gateVerdicts.length > 1 ? (
                        <p className="form-note">{gateVerdicts.length - 1} earlier verdict(s) recorded.</p>
                      ) : null}
                    </>
                  )}
                  <div style={{ marginTop: 12 }}>
                    <Button disabled={gateBusy} onClick={() => void runGate()}>
                      Evaluate change-risk gate
                    </Button>
                  </div>
                </Card>
              </div>
              </DecisionSecondary>
            </>
          ) : (
            <div style={{ marginTop: 20 }}>
              <Card title="Model registry, datasets and evaluations">
                <EmptyState
                  title="Admin-only sections"
                  description="Model governance, datasets, evaluations and the Step 12 advanced-intelligence sections need the intel:admin permission (Admin only). Your account does not hold it, so those sections are not shown."
                />
              </Card>
            </div>
          )}
        </>
      ) : null}

      {selected ? (
        <Dialog
          title={`Review suggestion — ${selected.useCase}`}
          onClose={() => setSelected(null)}
          size="large"
          actions={
            <>
              <Button variant="ghost" onClick={() => setSelected(null)}>
                Close
              </Button>
              {!alreadyReviewed && decisionNeedsReview(selected.state) ? (
                <Button disabled={fbBusy} onClick={() => void submitFeedback()}>
                  Record feedback
                </Button>
              ) : null}
            </>
          }
        >
          <dl className="kv-list">
            <dt>Decision</dt>
            <dd className="mono">{selected.decisionId}</dd>
            <dt>State</dt>
            <dd>
              <Badge tone={selected.state === "proposed" ? "info" : "muted"}>
                {decisionStateLabel(selected.state)}
              </Badge>
            </dd>
            <dt>Record</dt>
            <dd>
              {selected.sourceRecord.type} {selected.sourceRecord.id} (v
              {selected.sourceRecord.version})
            </dd>
            <dt>Provider</dt>
            <dd>
              {selected.providerId ?? "—"}
              {selected.modelId ? ` · model ${selected.modelId} v${selected.modelVersion ?? ""}` : ""}
            </dd>
            <dt>Suggestion</dt>
            <dd>{decisionSummary(selected)}</dd>
          </dl>

          {selected.state === "proposed" &&
          selected.useCase === "incident.duplicate_detection" ? (
            <div style={{ marginTop: 16 }}>
              <h3 style={{ margin: "0 0 8px" }}>Similar incidents</h3>
              {selectedCandidates.length === 0 ? (
                <p className="form-note">No similar incidents found.</p>
              ) : (
                <DataTable
                  columns={[
                    {
                      key: "recordNumber",
                      header: "Incident",
                      render: (r) => {
                        const rec = asRecord(r);
                        return asString(rec.recordNumber) || asString(rec.recordId);
                      },
                    },
                    {
                      key: "score",
                      header: "Similarity",
                      render: (r) => similarityLabel(asNumber(asRecord(r).score)),
                    },
                    {
                      key: "evidence",
                      header: "Evidence",
                      render: (r) => {
                        const ev = asRecord(asRecord(r).evidence);
                        const shared = asArray(ev.sharedTokens).map(String).join(", ");
                        return (
                          <>
                            {shared ? `shared: ${shared}` : "no shared tokens"}
                            {ev.categoryMatch ? " · same category" : ""}
                            {ev.serviceMatch ? " · same service" : ""}
                          </>
                        );
                      },
                    },
                  ]}
                  rows={selectedCandidates}
                  rowKey={(r) => asString(asRecord(r).recordId)}
                  pageSize={5}
                  emptyTitle="No candidates"
                  emptyDescription="No similar incidents were found."
                />
              )}
              <p className="form-note">
                Similarity is token overlap plus category/service match —
                not a confidence score. Nothing here merges records; a
                duplicate is only ever marked by a person, in the
                incident itself.
              </p>
            </div>
          ) : null}

          {selected.state === "proposed" &&
          selected.useCase === "incident.classification" ? (
            <div style={{ marginTop: 16 }}>
              <h3 style={{ margin: "0 0 8px" }}>Suggested category</h3>
              <dl className="kv-list">
                <dt>Choice</dt>
                <dd>{asString(selected.result.choice) || "—"}</dd>
                <dt>Alternatives</dt>
                <dd>
                  {selectedAlternatives.length === 0
                    ? "—"
                    : selectedAlternatives
                        .map((a) => {
                          const alt = asRecord(a);
                          return `${asString(alt.option)} (${ruleScoreLabel(asNumber(alt.score))})`;
                        })
                        .join(", ")}
                </dd>
                <dt>Matched stems</dt>
                <dd>
                  {asArray(asRecord(selected.evidence).matchedStems).map(String).join(", ") || "—"}
                </dd>
              </dl>
              <p className="form-note">
                The choice comes from keyword rules, not a model — the
                score is a rule score, not a probability.
              </p>
            </div>
          ) : null}

          {selected.state === "abstained" ? (
            <div style={{ marginTop: 16 }}>
              <h3 style={{ margin: "0 0 8px" }}>Why the provider abstained</h3>
              <p className="form-note">
                {asString(selectedAbstention.reason) || "—"} —{" "}
                {asString(selectedAbstention.detail) ||
                  asString(asRecord(selected.evidence).detail) ||
                  "no detail recorded"}
              </p>
            </div>
          ) : null}

          {selected.state === "failed" || selected.state === "rejected_by_validation" ? (
            <div style={{ marginTop: 16 }}>
              <h3 style={{ margin: "0 0 8px" }}>What went wrong</h3>
              <p className="form-note">{selected.validationReason || "No reason recorded."}</p>
            </div>
          ) : null}

          <div style={{ marginTop: 16 }}>
            <h3 style={{ margin: "0 0 8px" }}>Your review</h3>
            {alreadyReviewed ? (
              <p className="form-note" role="status">
                Already reviewed by {selected.humanDecisionBy ?? "unknown"}:{" "}
                {feedbackOutcomeLabel(selected.humanDecision ?? "")}
                {selected.feedback
                  ? ` — ${feedbackReasonLabel(selected.feedback.correctionReason)}${selected.feedback.note ? `: ${selected.feedback.note}` : ""}`
                  : ""}
                . Feedback is recorded once per decision; the engine
                refuses a second record.
              </p>
            ) : decisionNeedsReview(selected.state) ? (
              <>
                <p className="form-note" style={{ marginTop: 0 }}>
                  Recording feedback does not change the source record.
                  It is stored for later evaluation of the provider.
                </p>
                <div style={{ display: "flex", flexWrap: "wrap", gap: 12, alignItems: "flex-end" }}>
                  <label className="filter-select" htmlFor="intel-fb-outcome">
                    <span className="filter-select-label">Outcome</span>
                    <select
                      id="intel-fb-outcome"
                      className="field-input"
                      value={fbOutcome}
                      onChange={(e) => setFbOutcome(e.target.value as typeof fbOutcome)}
                      disabled={fbBusy}
                    >
                      <option value="accepted">Accepted</option>
                      <option value="edited">Accepted with edits</option>
                      <option value="rejected">Rejected</option>
                    </select>
                  </label>
                  <label className="filter-select" htmlFor="intel-fb-reason">
                    <span className="filter-select-label">
                      Reason{(fbOutcome === "edited" || fbOutcome === "rejected") ? " (required)" : ""}
                    </span>
                    <select
                      id="intel-fb-reason"
                      className="field-input"
                      value={fbReason}
                      onChange={(e) => setFbReason(e.target.value)}
                      disabled={fbBusy}
                    >
                      <option value="">Select a reason…</option>
                      {FEEDBACK_REASONS.map((r) => (
                        <option key={r} value={r}>
                          {feedbackReasonLabel(r)}
                        </option>
                      ))}
                    </select>
                  </label>
                  <TextField
                    id="intel-fb-note"
                    label="Note (optional)"
                    value={fbNote}
                    onChange={(e) => setFbNote(e.target.value)}
                    placeholder="What was wrong or right?"
                    disabled={fbBusy}
                  />
                </div>
                {fbError ? (
                  <ErrorState title="Could not record feedback" description={fbError} />
                ) : null}
              </>
            ) : (
              <p className="form-note">
                This decision is {decisionStateLabel(selected.state).toLowerCase()}; only proposed
                decisions take feedback.
              </p>
            )}
          </div>
        </Dialog>
      ) : null}

      {modelAction ? (
        <Dialog
          title={`${modelAction.action === "approve" ? "Approve" : modelAction.action === "activate" ? "Activate" : modelAction.action === "deprecate" ? "Deprecate" : modelAction.action === "quarantine" ? "Quarantine" : "Roll back"} model ${modelAction.model.modelId} v${modelAction.model.version}`}
          onClose={() => setModelAction(null)}
          actions={
            <>
              <Button variant="ghost" onClick={() => setModelAction(null)}>
                Cancel
              </Button>
              <Button disabled={modelBusy} onClick={() => void runModelAction()}>
                Confirm
              </Button>
            </>
          }
        >
          {modelAction.action === "approve" ? (
            <p className="form-note">
              Approval needs a passed evaluation for this exact version
              and a different approver than the owner or registrant.
              Activating a version supersedes the current active one.
              Enter the evaluation id (from the Evaluations section).
            </p>
          ) : modelAction.action === "activate" ? (
            <p className="form-note">
              Activating supersedes the currently active version of this
              use case (it becomes deprecated).
            </p>
          ) : modelAction.action === "rollback" ? (
            <p className="form-note">
              Rollback re-activates this approved/deprecated version.
            </p>
          ) : (
            <p className="form-note">
              This action is audited. Give a reason.
            </p>
          )}
          {modelAction.action !== "activate" && modelAction.action !== "approve" ? (
            <TextField
              id="intel-model-reason"
              label="Reason (required)"
              value={modelReason}
              onChange={(e) => setModelReason(e.target.value)}
              disabled={modelBusy}
            />
          ) : null}
          {modelAction.action === "approve" ? (
            <>
              <TextField
                id="intel-model-evalid"
                label="Evaluation id (required)"
                value={modelEvalId}
                onChange={(e) => setModelEvalId(e.target.value)}
                placeholder="EV-000001"
                disabled={modelBusy}
              />
              <TextField
                id="intel-model-conditions"
                label="Approval conditions (optional)"
                value={modelConditions}
                onChange={(e) => setModelConditions(e.target.value)}
                disabled={modelBusy}
              />
            </>
          ) : null}
        </Dialog>
      ) : null}

      {dsAction ? (
        <Dialog
          title={`${dsAction.quarantine ? "Quarantine" : "Unquarantine"} dataset ${dsAction.ds.datasetId}`}
          onClose={() => setDsAction(null)}
          actions={
            <>
              <Button variant="ghost" onClick={() => setDsAction(null)}>
                Cancel
              </Button>
              <Button disabled={dsBusy} onClick={() => void runDatasetQuarantine()}>
                Confirm
              </Button>
            </>
          }
        >
          <p className="form-note">
            {dsAction.quarantine
              ? "Quarantining stops the dataset being used for training or evaluation until an admin reviews and unquarantines it. The quarantine is audited."
              : "Unquarantining returns the dataset to active use. The action is audited."}
          </p>
          <TextField
            id="intel-ds-reason"
            label="Reason (required)"
            value={dsReason}
            onChange={(e) => setDsReason(e.target.value)}
            disabled={dsBusy}
          />
        </Dialog>
      ) : null}

      {selectedRun ? (
        <Dialog
          title={`Prototype run — ${selectedRun.runId}`}
          onClose={() => setSelectedRun(null)}
          size="large"
          actions={
            <Button variant="ghost" onClick={() => setSelectedRun(null)}>
              Close
            </Button>
          }
        >
          <dl className="kv-list">
            <dt>Run</dt>
            <dd className="mono">{selectedRun.runId}</dd>
            <dt>Use case</dt>
            <dd>{selectedRun.useCase}</dd>
            <dt>Provider</dt>
            <dd>
              {selectedRun.providerId}
              {selectedRun.checkpointId ? ` · checkpoint ${selectedRun.checkpointId}` : ""}
            </dd>
            <dt>Status</dt>
            <dd>
              <Badge tone={selectedRun.status === "completed" ? (selectedRun.passed ? "ok" : "warning") : "warning"}>
                {prototypeRunStatusLabel(selectedRun.status)}
                {selectedRun.status === "completed" ? ` — ${selectedRun.passed ? "passed" : "failed"}` : ""}
              </Badge>
            </dd>
            <dt>Dataset</dt>
            <dd>
              {selectedRun.datasetId} (v{selectedRun.datasetVersion}) ·{" "}
              {selectedRun.rowsEvaluated} rows evaluated, {selectedRun.rowsSkipped} skipped
            </dd>
            <dt>Baseline margin</dt>
            <dd>
              {selectedRun.baselineMargin === null || selectedRun.baselineMargin === undefined
                ? "No Step 9 baseline for this dataset yet — run intel.evaluation.run first, then re-run the prototype to compare."
                : `${selectedRun.baselineMargin.toFixed(3)} vs the Step 9 rules baseline`}
            </dd>
            {selectedRun.notes ? (
              <>
                <dt>Notes</dt>
                <dd>{selectedRun.notes}</dd>
              </>
            ) : null}
          </dl>

          {selectedRun.status === "blocked" ? (
            <div style={{ marginTop: 16 }}>
              <h3 style={{ margin: "0 0 8px" }}>Why this run is blocked</h3>
              <p className="form-note">{selectedRun.blockedReason}</p>
              <p className="form-note">
                No metrics were computed and none are shown: a blocked run
                is not an evaluation.
              </p>
            </div>
          ) : null}

          {selectedRun.status === "completed" && selectedRun.metrics ? (
            <div style={{ marginTop: 16 }}>
              <h3 style={{ margin: "0 0 8px" }}>Metrics</h3>
              <p className="form-note">{prototypeRunSummary(selectedRun)}</p>
              <dl className="kv-list">
                {Object.entries(selectedRun.metrics)
                  .filter(([k]) => !["perClass", "confusionMatrix"].includes(k))
                  .map(([k, v]) => (
                    <div key={k}>
                      <dt>{k}</dt>
                      <dd>
                        {typeof v === "number"
                          ? v.toFixed(3)
                          : k === "latencyMs" && v !== null && typeof v === "object"
                            ? `p50 ${(asRecord(v).p50 as number | undefined)?.toFixed(3) ?? "—"} ms · p95 ${(asRecord(v).p95 as number | undefined)?.toFixed(3) ?? "—"} ms`
                            : typeof v === "object"
                              ? JSON.stringify(v)
                              : String(v)}
                      </dd>
                    </div>
                  ))}
              </dl>
              {selectedRun.calibration ? (
                <>
                  <h3 style={{ margin: "16px 0 8px" }}>
                    Calibration — {prototypeCalibrationLabel(asString(asRecord(selectedRun.calibration).status))}
                  </h3>
                  <p className="form-note">{asString(asRecord(selectedRun.calibration).note)}</p>
                  {asRecord(selectedRun.calibration).status === "computed" ? (
                    <>
                      <p className="form-note">
                        Expected calibration error:{" "}
                        {asNumber(asRecord(selectedRun.calibration).expectedCalibrationError)?.toFixed(3) ?? "—"}
                        {" · "}scored rows: {asNumber(asRecord(selectedRun.calibration).scoredRows) ?? "—"}
                        {" · "}no-candidate rows: {asNumber(asRecord(selectedRun.calibration).noCandidateRows) ?? "—"}
                      </p>
                      <DataTable
                        columns={[
                          { key: "bin", header: "Score bin", render: (r) => asString(asRecord(r).bin) },
                          { key: "n", header: "Rows", render: (r) => String(asNumber(asRecord(r).n) ?? "") },
                          { key: "meanScore", header: "Mean score", render: (r) => metricLabel(asNumber(asRecord(r).meanScore)) },
                          { key: "observedPrecision", header: "Observed precision", render: (r) => metricLabel(asNumber(asRecord(r).observedPrecision)) },
                        ]}
                        rows={asArray(asRecord(selectedRun.calibration).bins)}
                        rowKey={(r) => asString(asRecord(r).bin)}
                        pageSize={25}
                        emptyTitle="No bins"
                        emptyDescription="No calibration bins were computed."
                      />
                    </>
                  ) : null}
                </>
              ) : null}
              {selectedRun.abstention ? (
                <>
                  <h3 style={{ margin: "16px 0 8px" }}>Abstention analysis</h3>
                  <p className="form-note">{asString(asRecord(selectedRun.abstention).note)}</p>
                  <dl className="kv-list">
                    <dt>Abstentions</dt>
                    <dd>
                      {asNumber(asRecord(selectedRun.abstention).abstentions) ?? 0} (
                      {((asNumber(asRecord(selectedRun.abstention).abstentionRate) ?? 0) * 100).toFixed(1)}%)
                    </dd>
                    <dt>By reason</dt>
                    <dd>{JSON.stringify(asRecord(selectedRun.abstention).byReason)}</dd>
                    {asRecord(selectedRun.abstention).byActualClass ? (
                      <>
                        <dt>By actual class</dt>
                        <dd>{JSON.stringify(asRecord(selectedRun.abstention).byActualClass)}</dd>
                      </>
                    ) : null}
                  </dl>
                </>
              ) : null}
            </div>
          ) : null}
        </Dialog>
      ) : null}
    </DecisionWorkspace>
  );
}
