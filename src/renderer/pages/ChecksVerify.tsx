import { useCallback, useEffect, useMemo, useState } from "react";
import { Badge, Button, Card, Select, Tabs, TextField } from "../components/primitives";
import { EmptyState } from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi } from "../lib/api";
import { useToast } from "../lib/toast";
import { formatDateTime } from "../lib/itsm";
import {
  blockingTestFailures,
  checkResultTone,
  checkStatusLabel,
  dimensionLabel,
  dimensionStateLabel,
  failureReasonLabel,
  isMethodUnavailable,
  packNeedsTestBeforePublish,
  packStatusLabel,
  renderValue,
  restoreOutcomeLabel,
  runSummary,
  unevaluatedReasonLabel,
  verdictLabel,
  verifyModeLabel,
} from "../lib/step17";
import type {
  CheckPack,
  CheckPackTestResult,
  CheckPackVersion,
  CheckResult,
  CheckRollbackResult,
  CheckRun,
  CheckVerifyMode,
  ConfigurationItem,
  WorkflowDefinition,
} from "../../shared/ipc";

/**
 * #22 verification-loop module panels (plan U1–U6, D-V8/D-V9/
 * D-V13/D-V14), mounted as tabs on the elevated /app/checks page.
 *
 * Honesty rules: the engine is the authority. Immediate, pending
 * soak and final verdicts are shown as three distinct things; a
 * dimension the engine did not report is "not reported", never a
 * pass; "not applicable" is its own state; a partial restore is
 * never presented as verified. When checks.verify.run /
 * checks.rollback.execute are not in the engine yet, the panels
 * say so plainly instead of inventing a run or a restore.
 */

type AnyObj = Record<string, unknown>;
const asObj = (v: unknown): AnyObj => (v && typeof v === "object" ? (v as AnyObj) : {});
function field(v: unknown, ...names: string[]): unknown {
  const o = asObj(v);
  for (const n of names) if (o[n] !== undefined && o[n] !== null) return o[n];
  return undefined;
}
const strField = (v: unknown, ...names: string[]): string | null => {
  const f = field(v, ...names);
  return f === undefined ? null : String(f);
};

export function verdictBadge(verdict: string | null | undefined) {
  if (!verdict) return <Badge tone="muted">Not reported</Badge>;
  const tone = verdict === "pass" ? "ok" : verdict === "fail" ? "danger" : "warning";
  return <Badge tone={tone}>{verdictLabel(verdict)}</Badge>;
}

function UnavailableNote({ method, message }: { method: string; message: string }) {
  return (
    <div role="note" style={{ marginTop: 12 }}>
      <Badge tone="warning">Method unavailable</Badge>
      <p className="form-note" style={{ marginTop: 6 }}>
        <code>{method}</code> is not available from the engine in this build yet, so
        nothing was run and no state was changed. Engine said: {message}
      </p>
    </div>
  );
}

/* ---------- pack version + parameter selection ---------- */

function usePackSelection(packs: CheckPack[], publishedOnly: boolean, initialPackId?: string) {
  const eligible = useMemo(
    () => (publishedOnly ? packs.filter((p) => !p.status || p.status === "published") : packs),
    [packs, publishedOnly],
  );
  const [packId, setPackId] = useState(initialPackId ?? "");
  const [versionNum, setVersionNum] = useState<number | null>(null);
  const [detail, setDetail] = useState<CheckPack | null>(null);
  const [detailError, setDetailError] = useState<string | null>(null);

  useEffect(() => {
    if (initialPackId) setPackId(initialPackId);
  }, [initialPackId]);
  useEffect(() => {
    if (!packId && eligible.length > 0) setPackId(eligible[0].id);
  }, [packId, eligible]);

  useEffect(() => {
    if (!packId) return;
    let live = true;
    setDetailError(null);
    void getApi()
      .getCheckPack(packId)
      .then((res) => {
        if (!live) return;
        if (!res.ok) {
          setDetail(null);
          setDetailError(res.error.message);
          return;
        }
        setDetail(res.data);
        const versions = res.data.versions ?? (res.data.current ? [res.data.current] : []);
        const candidates = publishedOnly
          ? versions.filter((v) => v.status === "published")
          : versions;
        const pick =
          candidates.find((v) => v.version === res.data.currentVersion) ??
          candidates[candidates.length - 1] ??
          null;
        setVersionNum((prev) =>
          prev !== null && candidates.some((v) => v.version === prev)
            ? prev
            : pick
              ? pick.version
              : res.data.currentVersion,
        );
      });
    return () => {
      live = false;
    };
  }, [packId, publishedOnly]);

  const versions: CheckPackVersion[] = useMemo(() => {
    const all = detail?.versions ?? (detail?.current ? [detail.current] : []);
    return publishedOnly ? all.filter((v) => v.status === "published") : all;
  }, [detail, publishedOnly]);
  const versionDetail =
    versions.find((v) => v.version === versionNum) ?? detail?.current ?? null;
  const pack = eligible.find((p) => p.id === packId) ?? detail;

  const picker = (idPrefix: string) => (
    <div style={{ display: "flex", gap: 12, flexWrap: "wrap" }}>
      <div style={{ minWidth: 260, flex: "1 1 260px" }}>
        <Select
          id={`${idPrefix}-pack`}
          label={publishedOnly ? "Published check pack" : "Check pack"}
          value={packId}
          placeholder={eligible.length === 0 ? "No packs available" : "Select a pack"}
          options={eligible.map((p) => ({
            value: p.id,
            label: `${p.name} — ${p.platform} · ${p.changeType} · ${packStatusLabel(p.status ?? "draft")} v${p.currentVersion}`,
          }))}
          onChange={(e) => {
            setPackId(e.target.value);
            setVersionNum(null);
            setDetail(null);
          }}
        />
      </div>
      <div style={{ minWidth: 200, flex: "0 1 220px" }}>
        <Select
          id={`${idPrefix}-version`}
          label="Pack version (pinned)"
          value={versionNum === null ? "" : String(versionNum)}
          placeholder="Select a version"
          options={
            versions.length > 0
              ? versions.map((v) => ({
                  value: String(v.version),
                  label: `v${v.version} — ${packStatusLabel(v.status)}`,
                }))
              : pack
                ? [{ value: String(pack.currentVersion), label: `v${pack.currentVersion}` }]
                : []
          }
          onChange={(e) => setVersionNum(Number(e.target.value))}
        />
      </div>
      {detailError ? (
        <p className="form-error" style={{ flexBasis: "100%" }}>
          Could not load pack versions: {detailError}
        </p>
      ) : null}
      {publishedOnly && packId && detail && versions.length === 0 ? (
        <p className="form-note" style={{ flexBasis: "100%" }}>
          This pack has no published version yet — publish a version (Test Lab first)
          before attaching or verifying with it. Drafts are never attached.
        </p>
      ) : null}
    </div>
  );

  return { eligible, packId, pack, versionNum, versionDetail, picker };
}

function useParameters(versionDetail: CheckPackVersion | null, idPrefix: string) {
  const [values, setValues] = useState<Record<string, string>>({});
  const fields = (versionDetail?.parameters ?? []).map((p) => (
    <div key={p.name} style={{ minWidth: 200, flex: "1 1 200px" }}>
      <TextField
        id={`${idPrefix}-param-${p.name}`}
        label={`${p.name} (${p.type})${p.required ? " *" : ""}`}
        hint={p.description}
        value={values[p.name] ?? ""}
        onChange={(e) => setValues((prev) => ({ ...prev, [p.name]: e.target.value }))}
        autoComplete="off"
      />
    </div>
  ));
  const collect = (): Record<string, unknown> => {
    const out: Record<string, unknown> = {};
    for (const p of versionDetail?.parameters ?? []) {
      const raw = values[p.name];
      if (raw === undefined || raw === "") continue;
      out[p.name] = p.type === "number" ? Number(raw) : p.type === "boolean" ? raw === "true" : raw;
    }
    return out;
  };
  return { fields, collect };
}

/** CI picker: CMDB list when the engine answers, manual id always
 *  available (lab CIs may not be CMDB records yet). */
function useCiPicker(idPrefix: string, label: string, initialCiId = "") {
  const [cis, setCis] = useState<ConfigurationItem[]>([]);
  const [ciId, setCiId] = useState(initialCiId);
  useEffect(() => {
    let live = true;
    void getApi()
      .listCis({})
      .then((res) => {
        if (live && res.ok) setCis(res.data);
      })
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, []);
  const picker = (
    <div style={{ display: "flex", gap: 12, flexWrap: "wrap" }}>
      {cis.length > 0 ? (
        <div style={{ minWidth: 260, flex: "1 1 260px" }}>
          <Select
            id={`${idPrefix}-ci-select`}
            label={`${label} (from CMDB)`}
            value={cis.some((c) => c.id === ciId) ? ciId : ""}
            placeholder="Select a device / CI"
            options={cis.map((c) => ({
              value: c.id,
              label: `${c.displayName || c.name} — ${c.ciClass} · ${c.status}`,
            }))}
            onChange={(e) => setCiId(e.target.value)}
          />
        </div>
      ) : null}
      <div style={{ minWidth: 240, flex: "1 1 240px" }}>
        <TextField
          id={`${idPrefix}-ci`}
          label={`${label} id`}
          hint={cis.length > 0 ? "Or type a CI id directly (e.g. a lab CI)." : "CI id — lab CIs may not be CMDB records yet."}
          value={ciId}
          onChange={(e) => setCiId(e.target.value)}
          autoComplete="off"
          required
        />
      </div>
    </div>
  );
  return { ciId: ciId.trim(), picker };
}

const RESULT_COLUMNS: Column<CheckResult>[] = [
  { key: "checkName", header: "Check", render: (r) => <code>{r.checkName}</code>, sortable: true, sortValue: (r) => r.checkName },
  {
    key: "status",
    header: "Status",
    render: (r) => <Badge tone={checkResultTone(r.status)}>{checkStatusLabel(r.status)}</Badge>,
    sortable: true,
    sortValue: (r) => r.status,
  },
  { key: "dimension", header: "Dimension", render: (r) => (r.dimension ? dimensionLabel(String(r.dimension)) : "—") },
  { key: "expected", header: "Expected", render: (r) => <code>{renderValue(r.expected)}</code> },
  { key: "observed", header: "Observed", render: (r) => <code>{renderValue(r.observed)}</code> },
  {
    key: "reason",
    header: "Reason",
    render: (r) => (r.status === "unevaluated" ? unevaluatedReasonLabel(r.reason) : r.reason ?? "—"),
  },
  {
    key: "evidence",
    header: "Evidence",
    render: (r) =>
      r.evidenceIds && r.evidenceIds.length > 0
        ? r.evidenceIds.map((id) => (
            <span key={id} style={{ marginRight: 8 }}>
              <code>{id}</code>
            </span>
          ))
        : "—",
  },
];

export function ResultsTable({ results }: { results: CheckResult[] }) {
  return (
    <DataTable
      columns={RESULT_COLUMNS}
      rows={results}
      rowKey={(r) => `${r.checkName}-${r.targetCiId ?? ""}`}
      searchPlaceholder="Search results"
      searchText={(r) => `${r.checkName} ${r.status} ${r.reason ?? ""} ${r.dimension ?? ""}`}
      emptyTitle="No per-check results"
      emptyDescription="The engine returned no per-check results for this run."
    />
  );
}

function ParseDebug({ value }: { value: unknown }) {
  if (value === undefined || value === null) return null;
  return (
    <div style={{ marginTop: 12 }}>
      <h4>Redacted parse debug</h4>
      <p className="form-note">
        Which fields/lines failed to match, with secrets removed by the engine. Raw
        secret-bearing output is never shown here.
      </p>
      <pre style={{ whiteSpace: "pre-wrap", overflowX: "auto" }}>
        {typeof value === "string" ? value : JSON.stringify(value, null, 2)}
      </pre>
    </div>
  );
}

/* ---------- U3: Test Lab ---------- */

export function TestLabPanel({
  packs,
  canManage,
  initialPackId,
  onRan,
}: {
  packs: CheckPack[];
  canManage: boolean;
  initialPackId?: string;
  onRan: () => void;
}) {
  const { notify } = useToast();
  const sel = usePackSelection(packs, false, initialPackId);
  const params = useParameters(sel.versionDetail, "testlab");
  const ci = useCiPicker("testlab", "Lab device / CI");
  const [scope, setScope] = useState<"lab" | "production">("lab");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<CheckPackTestResult | null>(null);

  const run = async () => {
    if (!sel.packId || sel.versionNum === null) {
      setError("Pick a pack and a version first.");
      return;
    }
    if (!ci.ciId) {
      setError("A target CI id is required.");
      return;
    }
    setBusy(true);
    setError(null);
    setResult(null);
    const res = await getApi().testCheckPack({
      packId: sel.packId,
      version: sel.versionNum,
      targetCiId: ci.ciId,
      parameters: params.collect(),
    });
    setBusy(false);
    if (!res.ok) {
      setError(res.error.message);
      notify("error", res.error.message);
      return;
    }
    setResult(res.data);
    onRan();
  };

  const blocking =
    result && sel.versionDetail ? blockingTestFailures(sel.versionDetail, result.results) : [];
  const needsTest = sel.versionDetail ? packNeedsTestBeforePublish(sel.versionDetail) : false;
  const gateSatisfied =
    result?.publishGate?.satisfied ??
    (result ? result.verdict === "pass" && blocking.length === 0 && scope === "lab" : null);

  return (
    <Card title="Test Lab — test on a device before publish">
      <p className="form-note">
        Pick a pack version, a device and sample parameters, then run{" "}
        <code>checks.pack.test</code> read-only. Lab CIs are the default (D-V9): a
        named production CI may only be tested under a change delegation you can
        execute, is recorded as a <code>phase: test</code> run, and never counts as
        the publish gate. The engine enforces this — the UI does not grant it.
      </p>
      {sel.picker("testlab")}
      <div style={{ marginTop: 12 }}>{ci.picker}</div>
      <div style={{ display: "flex", gap: 12, flexWrap: "wrap", marginTop: 12 }}>
        <div style={{ minWidth: 280, flex: "0 1 340px" }}>
          <Select
            id="testlab-scope"
            label="Target scope"
            value={scope}
            options={[
              { value: "lab", label: "Lab CI (default — counts toward publish gate)" },
              { value: "production", label: "Named production CI (delegation required, never a publish gate)" },
            ]}
            onChange={(e) => setScope(e.target.value as "lab" | "production")}
          />
        </div>
        {params.fields}
      </div>
      {scope === "production" ? (
        <p className="form-note" role="note">
          Production test: read-only, but it touches a real device. It requires{" "}
          <code>checks:manage</code> and a W2 delegation for a change containing this
          CI; without one the engine will refuse.
        </p>
      ) : null}
      {error ? (
        isMethodUnavailable(error) ? (
          <UnavailableNote method="checks.pack.test" message={error} />
        ) : (
          <p className="form-error" role="alert">{error}</p>
        )
      ) : null}
      <p style={{ marginTop: 12 }}>
        <Button onClick={() => void run()} disabled={busy || !canManage || !sel.packId || !ci.ciId}
          title={canManage ? "Run the pack test read-only" : "Testing a pack needs checks:manage."}>
          {busy ? "Running test on device…" : "Test on device"}
        </Button>
      </p>
      {result ? (
        <div style={{ marginTop: 16 }}>
          <p>
            Test verdict: {verdictBadge(result.verdict)}{" "}
            {result.runId ? <code>{result.runId}</code> : null}{" "}
            <span className="form-note">
              {sel.pack?.name} v{result.version} on <code>{result.targetCiId}</code> ({scope})
            </span>
          </p>
          {result.message ? <p className="form-note">{result.message}</p> : null}
          <p className="form-note" role="note">
            Publish gate:{" "}
            {scope === "production"
              ? "not satisfied by a production test — publish still needs a passing lab-CI test."
              : gateSatisfied
                ? "satisfied by this passing lab test (engine records it; publish re-checks)."
                : needsTest
                  ? `not satisfied — ${blocking.length > 0 ? `blocking check(s) failed: ${blocking.join(", ")}` : "the test did not pass"}. Fix the pack and re-test.`
                  : "this pack has no block/halt checks, so no test is required before publish."}
            {result.publishGate?.message ? ` ${result.publishGate.message}` : ""}
          </p>
          <ResultsTable results={result.results} />
          <ParseDebug value={result.parseDebug ?? result.results.find((r) => r.parseDebug ?? r.debug)?.parseDebug ?? result.results.find((r) => r.debug)?.debug} />
        </div>
      ) : null}
    </Card>
  );
}

/* ---------- U4: Attach to workflow ---------- */

interface Attachment {
  workflow: WorkflowDefinition;
  stepKey: string;
  phase: "pre" | "post";
  packId: string;
  packVersion: string;
}

function attachmentsOf(workflows: WorkflowDefinition[]): Attachment[] {
  const out: Attachment[] = [];
  for (const wf of workflows) {
    for (const step of wf.steps ?? []) {
      if (step.type !== "checks.precheck.run" && step.type !== "checks.verify.run") continue;
      out.push({
        workflow: wf,
        stepKey: step.key,
        phase: step.type === "checks.precheck.run" ? "pre" : "post",
        packId: String(step.params?.packId ?? step.params?.pack_id ?? "—"),
        packVersion: String(step.params?.packVersion ?? step.params?.pack_version ?? step.params?.version ?? "—"),
      });
    }
  }
  return out;
}

export function AttachPanel({
  packs,
  canManage,
  initialPackId,
}: {
  packs: CheckPack[];
  canManage: boolean;
  initialPackId?: string;
}) {
  const { notify } = useToast();
  const sel = usePackSelection(packs, true, initialPackId);
  const params = useParameters(sel.versionDetail, "attach");
  const [workflows, setWorkflows] = useState<WorkflowDefinition[]>([]);
  const [wfError, setWfError] = useState<string | null>(null);
  const [workflowId, setWorkflowId] = useState("");
  const [attachPre, setAttachPre] = useState(true);
  const [attachPost, setAttachPost] = useState(true);
  const [targets, setTargets] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [confirmDetach, setConfirmDetach] = useState<string | null>(null);

  const loadWorkflows = useCallback(async () => {
    const res = await getApi().listWorkflowDefinitions();
    if (!res.ok) {
      setWfError(res.error.message);
      setWorkflows([]);
      return;
    }
    setWfError(null);
    setWorkflows(res.data);
    setWorkflowId((prev) => prev || res.data[0]?.id || "");
  }, []);
  useEffect(() => {
    void loadWorkflows();
  }, [loadWorkflows]);

  const workflow = workflows.find((w) => w.id === workflowId) ?? null;
  const attachments = useMemo(() => attachmentsOf(workflows), [workflows]);

  /** Attach/detach = a new workflow definition version. The
   *  definition version is authoritative for execution (D-07);
   *  any link table is only an index. Steps dispatch a check run
   *  and gate on its verdict — the workflow never records a
   *  verification verdict itself (D-V3, NEVER list unchanged). */
  const saveSteps = async (wf: WorkflowDefinition, steps: WorkflowDefinition["steps"]) => {
    const full = await getApi().getWorkflowDefinition(wf.id);
    const base = full.ok ? full.data : wf;
    return getApi().updateWorkflowDefinition({
      id: base.id,
      expectedVersion: base.version,
      name: base.name,
      trigger: { eventType: base.triggerEventType, condition: base.condition },
      steps: steps.map((s) => ({
        key: s.key,
        type: s.type,
        params: s.params ?? {},
        maxAttempts: s.maxAttempts ?? 1,
        ...(s.actionVersion ? { actionVersion: s.actionVersion } : {}),
      })),
      compensation: (base.compensation ?? []).map((s) => ({
        key: s.key, type: s.type, params: s.params ?? {}, maxAttempts: s.maxAttempts ?? 1,
        ...(s.actionVersion ? { actionVersion: s.actionVersion } : {}),
      })),
      enabled: base.enabled,
      ...(base.format ? { format: "molecule-flow/1" as const } : {}),
      ...(base.schemaVersion ? { schemaVersion: base.schemaVersion } : {}),
      ...(base.catalogueVersion ? { catalogueVersion: base.catalogueVersion } : {}),
      ...(base.description ? { description: base.description } : {}),
      ...(base.inputs ? { inputs: base.inputs } : {}),
      ...(base.variables ? { variables: base.variables } : {}),
      ...(base.outputs ? { outputs: base.outputs } : {}),
    });
  };

  const attach = async () => {
    if (!workflow || !sel.packId || sel.versionNum === null) {
      setError("Pick a published pack version and a workflow first.");
      return;
    }
    if (!attachPre && !attachPost) {
      setError("Choose at least one phase: pre, post, or both.");
      return;
    }
    setBusy(true);
    setError(null);
    setNotice(null);
    const targetCiIds = targets.split(",").map((t) => t.trim()).filter(Boolean);
    const stepParams: Record<string, unknown> = {
      packId: sel.packId,
      packVersion: sel.versionNum,
      ...(Object.keys(params.collect()).length ? { parameters: params.collect() } : {}),
      ...(targetCiIds.length ? { targetCiIds } : {}),
    };
    const suffix = `${sel.packId}-v${sel.versionNum}`.replace(/[^A-Za-z0-9_-]/g, "-");
    const existing = workflow.steps ?? [];
    const withoutSame = existing.filter(
      (s) =>
        !(
          (s.type === "checks.precheck.run" || s.type === "checks.verify.run") &&
          String(s.params?.packId ?? "") === sel.packId
        ),
    );
    const applyIdx = withoutSame.findIndex((s) => s.type === "relay.job.submit");
    const preStep = { key: `checks-pre-${suffix}`, type: "checks.precheck.run", params: stepParams, maxAttempts: 1 };
    const postStep = {
      key: `checks-post-${suffix}`,
      type: "checks.verify.run",
      params: { ...stepParams, mode: "change-linked" },
      maxAttempts: 1,
    };
    let steps = [...withoutSame];
    if (attachPost) {
      const at = applyIdx >= 0 ? applyIdx + 1 : steps.length;
      steps = [...steps.slice(0, at), postStep, ...steps.slice(at)];
    }
    if (attachPre) {
      const at = applyIdx >= 0 ? applyIdx : 0;
      steps = [...steps.slice(0, at), preStep, ...steps.slice(at)];
    }
    const res = await saveSteps(workflow, steps as WorkflowDefinition["steps"]);
    setBusy(false);
    if (!res.ok) {
      setError(res.error.message);
      notify("error", res.error.message);
      return;
    }
    const msg = `Attached ${sel.pack?.name ?? sel.packId} v${sel.versionNum} (${[attachPre && "pre", attachPost && "post"].filter(Boolean).join(" + ")}) to ${workflow.name} — saved as workflow definition version ${res.data.version}. The pinned pack version will not silently move.`;
    setNotice(msg);
    notify("success", msg);
    await loadWorkflows();
  };

  const detach = async (att: Attachment) => {
    setBusy(true);
    setError(null);
    setNotice(null);
    const steps = (att.workflow.steps ?? []).filter((s) => s.key !== att.stepKey);
    const res = await saveSteps(att.workflow, steps);
    setBusy(false);
    setConfirmDetach(null);
    if (!res.ok) {
      setError(res.error.message);
      notify("error", res.error.message);
      return;
    }
    const msg = `Detached ${att.phase} check step ${att.stepKey} from ${att.workflow.name} — saved as workflow definition version ${res.data.version}, which is what executes from now on.`;
    setNotice(msg);
    notify("success", msg);
    await loadWorkflows();
  };

  return (
    <Card title="Attach — pack version to workflow pre/post steps">
      <p className="form-note">
        Attaching adds <code>checks.precheck.run</code> (before the apply step) and/or{" "}
        <code>checks.verify.run</code> (after it) steps pinning the exact published
        pack version, as a new workflow definition version. The post step gates on
        the authoritative <strong>final</strong> verdict (immediate + required
        soaks), never an intermediate result. The workflow only dispatches the run
        and observes the verdict — it never records verification itself.
      </p>
      {sel.picker("attach")}
      <div style={{ display: "flex", gap: 12, flexWrap: "wrap", marginTop: 12 }}>
        <div style={{ minWidth: 280, flex: "1 1 280px" }}>
          <Select
            id="attach-workflow"
            label="Workflow"
            value={workflowId}
            placeholder={workflows.length === 0 ? "No workflows available" : "Select a workflow"}
            options={workflows.map((w) => ({
              value: w.id,
              label: `${w.name} — v${w.version}${w.enabled ? "" : " (disabled)"} · ${(w.steps ?? []).length} steps`,
            }))}
            onChange={(e) => setWorkflowId(e.target.value)}
          />
        </div>
        <div style={{ minWidth: 240, flex: "1 1 240px" }}>
          <TextField
            id="attach-targets"
            label="Target CI ids (optional, comma-separated)"
            hint="Leave blank to use the change's targets at run time."
            value={targets}
            onChange={(e) => setTargets(e.target.value)}
            autoComplete="off"
          />
        </div>
        {params.fields}
      </div>
      {wfError ? <p className="form-error" role="alert">Could not load workflows: {wfError}</p> : null}
      <div style={{ display: "flex", gap: 20, flexWrap: "wrap", marginTop: 12 }}>
        <label style={{ display: "flex", gap: 6, alignItems: "center" }}>
          <input type="checkbox" checked={attachPre} onChange={(e) => setAttachPre(e.target.checked)} />
          Pre-check step (before apply)
        </label>
        <label style={{ display: "flex", gap: 6, alignItems: "center" }}>
          <input type="checkbox" checked={attachPost} onChange={(e) => setAttachPost(e.target.checked)} />
          Post-check / verify step (after apply, gates on final verdict)
        </label>
      </div>
      {workflow ? (
        <p className="form-note" style={{ marginTop: 8 }}>
          Current steps: {(workflow.steps ?? []).map((s) => s.key).join(" → ") || "none"}.
          {(workflow.steps ?? []).some((s) => s.type === "relay.job.submit")
            ? " Pre goes immediately before relay.job.submit; post immediately after it."
            : " No relay.job.submit step found — pre goes first, post goes last; the engine validates placement on save."}
        </p>
      ) : null}
      {error ? (
        isMethodUnavailable(error) ? (
          <UnavailableNote method="workflow.definition.update (check steps)" message={error} />
        ) : (
          <p className="form-error" role="alert">{error} No new definition version was confirmed.</p>
        )
      ) : null}
      {notice ? <p className="form-note" role="status">{notice}</p> : null}
      <p style={{ marginTop: 12 }}>
        <Button variant="primary" onClick={() => void attach()}
          disabled={busy || !canManage || !workflow || !sel.packId || sel.versionNum === null}
          title={canManage ? "Attach as a new workflow definition version" : "Attaching needs checks:manage."}>
          {busy ? "Attaching…" : "Attach to workflow"}
        </Button>
      </p>

      <h3 style={{ marginTop: 20 }}>Current attachments</h3>
      {attachments.length === 0 ? (
        <EmptyState title="No check attachments" description="No workflow definition currently carries a checks.precheck.run or checks.verify.run step." />
      ) : (
        <DataTable
          columns={[
            { key: "workflow", header: "Workflow", render: (a: Attachment) => <>{a.workflow.name} <span className="form-note">v{a.workflow.version}</span></> },
            { key: "phase", header: "Phase", render: (a: Attachment) => (a.phase === "pre" ? "Pre-check" : "Post-check / verify") },
            { key: "pack", header: "Pack (pinned)", render: (a: Attachment) => <><code>{a.packId}</code> v{a.packVersion}</> },
            { key: "step", header: "Step", render: (a: Attachment) => <code>{a.stepKey}</code> },
            {
              key: "detach",
              header: "Detach",
              render: (a: Attachment) =>
                confirmDetach === `${a.workflow.id}:${a.stepKey}` ? (
                  <>
                    <Button variant="danger" disabled={busy} onClick={() => void detach(a)}>Confirm detach</Button>{" "}
                    <Button variant="ghost" disabled={busy} onClick={() => setConfirmDetach(null)}>Cancel</Button>
                  </>
                ) : (
                  <Button disabled={busy || !canManage} onClick={() => setConfirmDetach(`${a.workflow.id}:${a.stepKey}`)}>
                    Detach
                  </Button>
                ),
            },
          ] as Column<Attachment>[]}
          rows={attachments}
          rowKey={(a) => `${a.workflow.id}:${a.stepKey}`}
          searchPlaceholder="Search attachments"
          searchText={(a) => `${a.workflow.name} ${a.phase} ${a.packId} ${a.stepKey}`}
          emptyTitle="No attachments"
          emptyDescription="No workflow carries a check step."
        />
      )}
      <p className="form-note">Detach creates a new definition version without that step; instances already running keep the version they started with.</p>
    </Card>
  );
}

/* ---------- U5/U6: Verify view ---------- */

function dimensionStates(run: CheckRun): Record<"configuration" | "operational", string> {
  const out: Record<string, string> = {};
  const dims = field(run, "dimensions");
  if (Array.isArray(dims)) {
    for (const d of dims) {
      const name = strField(d, "dimension", "name");
      if (name) out[name] = strField(d, "state", "verdict", "status") ?? (field(d, "applicable") === false ? "not-applicable" : "");
    }
  } else if (dims && typeof dims === "object") {
    for (const [k, v] of Object.entries(dims as AnyObj)) {
      out[k] = typeof v === "string" ? v : strField(v, "state", "verdict", "status") ?? "";
    }
  }
  const cfg = strField(run, "configurationVerdict", "configuration_verdict", "configVerdict");
  const ops = strField(run, "operationalVerdict", "operational_verdict");
  if (cfg && !out.configuration) out.configuration = cfg;
  if (ops && !out.operational) out.operational = ops;
  // Derive from per-check dimensions only when the engine tagged them.
  const tagged = (run.results ?? []).filter((r) => r.dimension);
  if (tagged.length > 0) {
    for (const dim of ["configuration", "operational"] as const) {
      if (out[dim]) continue;
      const rows = tagged.filter((r) => String(r.dimension) === dim);
      if (rows.length === 0) out[dim] = "not-applicable";
      else if (rows.some((r) => r.status === "fail")) out[dim] = "fail";
      else if (rows.some((r) => r.status === "unevaluated")) out[dim] = "unevaluated";
      else out[dim] = "pass";
    }
  }
  return { configuration: out.configuration ?? "", operational: out.operational ?? "" };
}

interface SoakItem { checkName: string; dueAt: string | null; state: string; mandatory: boolean }
function pendingSoaks(run: CheckRun, related: CheckRun[]): SoakItem[] {
  const items: SoakItem[] = [];
  const raw = field(run, "pendingSoaks", "pending_soaks", "soaks");
  if (Array.isArray(raw)) {
    for (const s of raw) {
      const state = strField(s, "state", "status") ?? "pending";
      if (/complete|done|pass|fail/i.test(state)) continue;
      items.push({
        checkName: strField(s, "checkName", "check_name", "name") ?? "soak check",
        dueAt: strField(s, "dueAt", "soakDueAt", "soak_due_at"),
        state,
        mandatory: field(s, "mandatory") !== false,
      });
    }
  }
  for (const r of run.results ?? []) {
    const due = r.soakDueAt ?? strField(r, "soak_due_at");
    const state = r.soakState ?? strField(r, "soak_state") ?? "";
    if ((due || /pending|scheduled|due|waiting/i.test(state)) && !r.soakRunId && !/complete|done/i.test(state)) {
      if (!items.some((i) => i.checkName === r.checkName)) {
        items.push({ checkName: r.checkName, dueAt: due ?? null, state: state || "scheduled", mandatory: r.mandatory !== false });
      }
    }
  }
  void related;
  return items;
}

function rollbackInfo(run: CheckRun) {
  const rb = asObj(field(run, "rollback") ?? {});
  const state =
    strField(rb, "state", "status", "lifecycle") ??
    strField(run, "rollbackState", "rollback_state");
  const devicesRaw = field(rb, "devices", "targets") ?? field(run, "devices");
  const devices: Array<{ id: string; name: string; outcome: string | null }> = [];
  if (Array.isArray(devicesRaw)) {
    for (const d of devicesRaw) {
      if (typeof d === "string") devices.push({ id: d, name: d, outcome: null });
      else {
        const id = strField(d, "ciId", "targetCiId", "id", "deviceId") ?? "—";
        devices.push({ id, name: strField(d, "name", "displayName") ?? id, outcome: strField(d, "outcome", "state", "status") });
      }
    }
  }
  const targetIds =
    (field(rb, "targetCiIds", "target_ci_ids") as string[] | undefined) ??
    run.targetCiIds ??
    (run.targetCiId ? [run.targetCiId] : []);
  for (const id of targetIds ?? []) {
    if (!devices.some((d) => d.id === id)) devices.push({ id, name: id, outcome: null });
  }
  let outcome =
    strField(rb, "restoreOutcome", "restore_outcome", "outcome") ??
    strField(run, "restoreOutcome", "restore_outcome");
  if (!outcome && devices.some((d) => d.outcome)) {
    const restored = devices.filter((d) => /restored|verified|pass|success/i.test(d.outcome ?? "") && !/not|partial|fail/i.test(d.outcome ?? "")).length;
    outcome = restored === devices.length ? "fully-restored" : restored > 0 ? "partially-restored" : "not-restored";
  }
  return { state, devices, outcome };
}

interface DiffEntry { checkName: string; parsed: unknown; raw: string | null; rawUnavailable: boolean }
function diffEntries(run: CheckRun): DiffEntry[] {
  const entries: DiffEntry[] = [];
  const push = (checkName: string, diff: unknown, result?: CheckResult) => {
    const d = asObj(diff);
    const raw = (field(d, "raw", "rawDiff", "raw_diff") as string | undefined) ?? result?.rawDiff ?? null;
    const reason =
      strField(d, "rawUnavailableReason", "raw_unavailable_reason", "reason") ??
      result?.rawUnavailableReason ??
      result?.reason ??
      null;
    const sensitive =
      field(d, "rawComparisonUnavailable", "sensitive") === true ||
      /sensitive|no_raw_text|secret/i.test(reason ?? "");
    entries.push({
      checkName,
      parsed: field(d, "parsed", "parsedRows", "rows") ?? result?.parsedDiff ?? diff,
      raw: typeof raw === "string" ? raw : null,
      rawUnavailable: sensitive && !raw,
    });
  };
  for (const r of run.results ?? []) {
    if (r.diff || r.parsedDiff || r.rawDiff || r.rawUnavailableReason || r.reason === "no_raw_text") {
      push(r.checkName, r.diff ?? {}, r);
    }
  }
  const runDiff = field(run, "diff", "compareDiff", "compare_diff");
  if (runDiff && entries.length === 0) push("Run comparison", runDiff);
  return entries;
}

function ParsedDiff({ parsed }: { parsed: unknown }) {
  const rows: Array<{ kind: string; text: string }> = [];
  const addRow = (kind: string, row: unknown) => {
    const o = asObj(row);
    const fields = field(o, "fields");
    if (Array.isArray(fields) && fields.length > 0) {
      for (const f of fields) {
        rows.push({
          kind: String(field(o, "change", "kind") ?? kind),
          text: `${strField(o, "key", "rowKey") ?? ""} ${strField(f, "field", "name") ?? ""}: ${renderValue(field(f, "pre", "before"))} → ${renderValue(field(f, "post", "after"))}`.trim(),
        });
      }
      return;
    }
    if (field(o, "field")) {
      rows.push({ kind: String(field(o, "change", "kind") ?? kind), text: `${strField(o, "key") ?? ""} ${strField(o, "field")}: ${renderValue(field(o, "pre", "before"))} → ${renderValue(field(o, "post", "after"))}`.trim() });
      return;
    }
    rows.push({ kind: String(field(o, "change", "kind") ?? kind), text: renderValue(field(o, "row") ?? row) });
  };
  if (Array.isArray(parsed)) parsed.forEach((r) => addRow("changed", r));
  else if (parsed && typeof parsed === "object") {
    const o = asObj(parsed);
    const added = field(o, "added", "rowsAdded", "rows_added");
    const removed = field(o, "removed", "rowsRemoved", "rows_removed");
    const changed = field(o, "changed", "rowsChanged", "rows_changed", "rows");
    if (Array.isArray(added)) added.forEach((r) => addRow("added", r));
    if (Array.isArray(removed)) removed.forEach((r) => addRow("removed", r));
    if (Array.isArray(changed)) changed.forEach((r) => addRow("changed", r));
    if (!added && !removed && !changed && Object.keys(o).length > 0 && !field(o, "raw", "rawDiff")) {
      rows.push({ kind: "changed", text: renderValue(parsed) });
    }
  }
  if (rows.length === 0) {
    return <p className="form-note">No parsed row differences were returned for this check. That alone is not a pass — the check status above is the verdict.</p>;
  }
  return (
    <ul>
      {rows.map((r, i) => (
        <li key={i}>
          <Badge tone={r.kind === "added" ? "ok" : r.kind === "removed" ? "danger" : "warning"}>{r.kind}</Badge>{" "}
          <code>{r.text}</code>
        </li>
      ))}
    </ul>
  );
}

export function VerifyRunDetail({
  run,
  related = [],
  canManage,
  onChanged,
}: {
  run: CheckRun;
  related?: CheckRun[];
  canManage: boolean;
  onChanged?: () => void;
}) {
  const { notify } = useToast();
  const [diffMode, setDiffMode] = useState<"parsed" | "raw">("parsed");
  const [confirmRestore, setConfirmRestore] = useState(false);
  const [restoreBusy, setRestoreBusy] = useState(false);
  const [restoreError, setRestoreError] = useState<string | null>(null);
  const [restoreResult, setRestoreResult] = useState<CheckRollbackResult | null>(null);

  const soaks = pendingSoaks(run, related);
  const dims = dimensionStates(run);
  const rb = rollbackInfo(run);
  const diffs = diffEntries(run);
  const summary = runSummary(run);
  const immediate =
    strField(run, "immediateVerdict", "immediate_verdict", "checkPostVerdict", "check_post_verdict") ??
    (run.phase === "post" || run.phase === "soak" ? run.verdict : null);
  const finalVerdict = strField(run, "finalVerdict", "final_verdict", "checkFinalVerdict", "check_final_verdict");
  const failure = failureReasonLabel(
    field(run, "verificationFailureReason", "verification_failure_reason", "failureReason", "failure_reason"),
  );
  const mode = strField(run, "mode") ?? (run.changeId ? "change-linked" : "device-health");
  const restoreState = strField(restoreResult, "state", "status") ?? rb.state;
  const restoreOutcome = restoreOutcomeLabel(
    strField(restoreResult, "restoreOutcome", "restore_outcome", "outcome") ?? rb.outcome,
  );
  const lifecycle = ["offered", "authorized", "executing", "executed", "verified"];
  const canRestore = Boolean(
    run.changeId &&
      (restoreState === "offered" || restoreState === "authorized" ||
        finalVerdict === "fail" || immediate === "fail"),
  );

  const restore = async () => {
    if (!run.changeId) return;
    setRestoreBusy(true);
    setRestoreError(null);
    const res = await getApi().executeCheckRollback({
      changeId: run.changeId,
      runId: run.runId || run.id,
      targetCiIds: rb.devices.map((d) => d.id).filter((id) => id !== "—"),
    });
    setRestoreBusy(false);
    setConfirmRestore(false);
    if (!res.ok) {
      setRestoreError(res.error.message);
      notify("error", res.error.message);
      return;
    }
    setRestoreResult(res.data);
    notify("success", "Restore pre-change configuration submitted — see the rollback lifecycle for its verified outcome.");
    onChanged?.();
  };

  return (
    <div>
      <dl className="kv-list">
        <dt>Run</dt><dd><code>{run.runId || run.id || "—"}</code> ({run.phase})</dd>
        <dt>Mode</dt><dd><Badge tone="info">{verifyModeLabel(mode)}</Badge>{" "}
          <span className="form-note">{mode === "change-linked" ? "May update the linked change's verification state." : "Device-health only — never writes to any change's verification state."}</span></dd>
        <dt>Pack</dt><dd><code>{run.packId}</code> v{run.packVersion}</dd>
        <dt>Change</dt><dd>{run.changeId ? <code>{run.changeId}</code> : "—"}</dd>
        <dt>Started / finished</dt><dd>{formatDateTime(run.startedAt)} / {formatDateTime(run.finishedAt)}</dd>
      </dl>
      {run.message ? <p className="form-note">{run.message}</p> : null}

      <div style={{ display: "flex", gap: 12, flexWrap: "wrap", marginTop: 16 }}>
        <div style={{ flex: "1 1 200px" }}>
          <Card title="Immediate verdict">{verdictBadge(immediate)}
            <p className="form-note">Post-checks right after apply. Not final while a required soak is pending.</p></Card>
        </div>
        <div style={{ flex: "1 1 200px" }}>
          <Card title="Pending soak">
            {soaks.length === 0 ? <Badge tone="muted">No pending soak reported</Badge> : (
              <ul>{soaks.map((s) => (
                <li key={s.checkName}><code>{s.checkName}</code> — {s.state}
                  {s.dueAt ? ` · due ${formatDateTime(s.dueAt)}` : ""}
                  {s.mandatory ? " · mandatory" : " · optional/advisory"}</li>
              ))}</ul>
            )}
            <p className="form-note">Per-check soak re-runs at each check's wait_up_to.</p>
          </Card>
        </div>
        <div style={{ flex: "1 1 200px" }}>
          <Card title="Final verdict">
            {finalVerdict ? verdictBadge(finalVerdict) : soaks.some((s) => s.mandatory)
              ? <Badge tone="warning">Pending — soak outstanding</Badge>
              : <Badge tone="muted">Not reported</Badge>}
            <p className="form-note">Authoritative: immediate + all required soaks, both applicable dimensions. An immediate pass is never final verified while a required soak is pending.</p>
          </Card>
        </div>
      </div>

      <h3 style={{ marginTop: 16 }}>Verification dimensions</h3>
      <div style={{ display: "flex", gap: 12, flexWrap: "wrap" }}>
        {(["configuration", "operational"] as const).map((dim) => (
          <div key={dim} style={{ flex: "1 1 220px" }}>
            <Card title={`${dimensionLabel(dim)} verification`}>
              <Badge tone={dims[dim] === "pass" ? "ok" : dims[dim] === "fail" ? "danger" : dims[dim] ? "warning" : "muted"}>
                {dimensionStateLabel(dims[dim] || null)}
              </Badge>
              <p className="form-note">
                {dim === "configuration"
                  ? "The intended configuration landed."
                  : "The network state is what the change promised."}{" "}
                {dims[dim] === "not-applicable"
                  ? "Not applicable for this pack — recorded as such, not a pass, and does not block the final verdict."
                  : "A passing dimension never compensates for a failing mandatory dimension."}
              </p>
            </Card>
          </div>
        ))}
      </div>

      {failure ? (
        <p role="alert" style={{ marginTop: 12 }}>
          <strong>Verification failure reason:</strong> {failure}
        </p>
      ) : null}

      <p className="form-note" style={{ marginTop: 12 }}>
        {summary.pass} pass · {summary.fail} fail · {summary.skip} skip · {summary.unevaluated} unevaluated.
        Unevaluated is never a pass.
      </p>
      <ResultsTable results={run.results ?? []} />

      <h3 style={{ marginTop: 16 }}>Compare diff</h3>
      <Tabs
        tabs={[{ id: "parsed", label: "Parsed diff (authoritative)" }, { id: "raw", label: "Raw diff (safe outputs only)" }]}
        active={diffMode}
        onChange={(id) => setDiffMode(id as "parsed" | "raw")}
        ariaLabel="Diff view"
      />
      {diffs.length === 0 ? (
        <p className="form-note" style={{ marginTop: 8 }}>
          No compare diff was returned for this run. A missing diff is never treated as a pass.
        </p>
      ) : diffs.map((d) => (
        <div key={d.checkName} style={{ marginTop: 12 }}>
          <h4><code>{d.checkName}</code></h4>
          {diffMode === "parsed" ? <ParsedDiff parsed={d.parsed} /> : d.raw ? (
            <pre style={{ whiteSpace: "pre-wrap", overflowX: "auto" }}>{d.raw}</pre>
          ) : d.rawUnavailable ? (
            <p role="note">Raw comparison unavailable — sensitive output protection</p>
          ) : (
            <p className="form-note">No raw comparison was returned for this check.</p>
          )}
        </div>
      ))}

      <h3 style={{ marginTop: 20 }}>Restore pre-change configuration</h3>
      <p className="form-note">
        Configuration restore only — it restores the pre-change configuration backup
        and does not undo operational actions. It applies to <strong>all devices</strong>{" "}
        targeted by the change, not only the ones that failed verification. A partial
        restore is a failed rollback, never verified.
      </p>
      <p>
        Rollback lifecycle:{" "}
        {lifecycle.map((step, i) => (
          <span key={step}>
            {i > 0 ? " → " : ""}
            <Badge tone={restoreState === step ? "info" : restoreState === "failed" && step === "verified" ? "danger" : "muted"}>
              {restoreState === "failed" && step === "verified" ? "failed" : step}
            </Badge>
          </span>
        ))}
        {restoreState && !lifecycle.includes(restoreState) && restoreState !== "failed"
          ? <> · current: <Badge tone="muted">{restoreState}</Badge></> : null}
        {!restoreState ? <span className="form-note"> — no rollback state reported by the engine yet.</span> : null}
      </p>
      {restoreOutcome ? (
        <p role="status">
          Restore outcome:{" "}
          <Badge tone={restoreOutcome === "Fully restored" ? "ok" : restoreOutcome === "Partially restored" ? "danger" : "warning"}>
            {restoreOutcome}
          </Badge>
          {restoreOutcome === "Partially restored" ? " — this is FAILED, not verified. Per-device outcomes below." : ""}
        </p>
      ) : null}
      <h4>All devices in scope ({rb.devices.length})</h4>
      {rb.devices.length === 0 ? (
        <p className="form-note">The engine did not list target devices on this run — do not restore blind; the offer must list every device.</p>
      ) : (
        <ul>
          {rb.devices.map((d) => (
            <li key={d.id}><code>{d.id}</code>{d.name !== d.id ? ` — ${d.name}` : ""}
              {d.outcome ? <> · {restoreOutcomeLabel(d.outcome) ?? d.outcome}</> : null}</li>
          ))}
        </ul>
      )}
      {restoreError ? (
        isMethodUnavailable(restoreError) ? (
          <UnavailableNote method="checks.rollback.execute" message={restoreError} />
        ) : <p className="form-error" role="alert">{restoreError}</p>
      ) : null}
      {restoreResult?.message ? <p className="form-note">{restoreResult.message}</p> : null}
      {confirmRestore ? (
        <div role="alert" style={{ marginTop: 12 }}>
          <p>
            Restore the pre-change configuration on <strong>all {rb.devices.length} device(s)</strong>{" "}
            listed above? The rollback itself will be verified; a partial restore will be reported as failed.
          </p>
          <Button variant="danger" disabled={restoreBusy} onClick={() => void restore()}>
            {restoreBusy ? "Restoring…" : "Confirm — Restore pre-change configuration"}
          </Button>{" "}
          <Button variant="ghost" disabled={restoreBusy} onClick={() => setConfirmRestore(false)}>Cancel</Button>
        </div>
      ) : (
        <p style={{ marginTop: 12 }}>
          <Button variant="danger" disabled={!canRestore || !canManage}
            title={!run.changeId ? "Restore needs a change-linked run." : !canRestore ? "Restore is offered when verification fails or the engine offers rollback." : !canManage ? "Restore needs checks:manage and change authorization." : "Restore pre-change configuration on all devices"}
            onClick={() => setConfirmRestore(true)}>
            Restore pre-change configuration
          </Button>
        </p>
      )}
    </div>
  );
}

export function VerifyPanel({
  packs,
  runs,
  canManage,
  initialPackId,
  initialMode,
  initialChangeId,
  initialCiId,
  onRan,
}: {
  packs: CheckPack[];
  runs: CheckRun[];
  initialMode?: CheckVerifyMode;
  initialChangeId?: string;
  initialCiId?: string;
  canManage: boolean;
  initialPackId?: string;
  onRan: () => void;
}) {
  const { notify } = useToast();
  const sel = usePackSelection(packs, true, initialPackId);
  const params = useParameters(sel.versionDetail, "verify");
  const ci = useCiPicker("verify", "Device / CI", initialCiId ?? "");
  const [mode, setMode] = useState<CheckVerifyMode>(initialMode ?? "device-health");
  const [changeId, setChangeId] = useState(initialChangeId ?? "");
  const [extraTargets, setExtraTargets] = useState("");
  const [preRunId, setPreRunId] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<CheckRun | null>(null);
  const [selectedRunId, setSelectedRunId] = useState<string>("");

  const verifyRuns = useMemo(
    () => runs.filter((r) => r.phase === "post" || r.phase === "soak"),
    [runs],
  );
  const selected =
    result ??
    verifyRuns.find((r) => (r.runId || r.id) === selectedRunId) ??
    verifyRuns[0] ??
    null;

  const run = async () => {
    if (!sel.packId || sel.versionNum === null) {
      setError("Pick a published pack version first.");
      return;
    }
    if (mode === "change-linked" && !changeId.trim()) {
      setError("Change-linked mode requires a change id — it uses that change's pinned pack version and pre-run baseline.");
      return;
    }
    if (!ci.ciId && !extraTargets.trim() && mode === "device-health") {
      setError("A target device / CI id is required for a device-health run.");
      return;
    }
    const targetCiIds = [ci.ciId, ...extraTargets.split(",").map((t) => t.trim())].filter(Boolean);
    if (targetCiIds.length > 20) {
      setError("At most 20 target devices per verify run.");
      return;
    }
    setBusy(true);
    setError(null);
    setResult(null);
    const res = await getApi().runVerify({
      packId: sel.packId,
      packVersion: sel.versionNum,
      mode,
      ...(mode === "change-linked" ? { changeId: changeId.trim() } : {}),
      ...(targetCiIds.length ? { targetCiIds, targetCiId: targetCiIds[0] } : {}),
      ...(preRunId.trim() ? { preRunId: preRunId.trim() } : {}),
      ...(Object.keys(params.collect()).length ? { parameters: params.collect() } : {}),
      phase: "post",
    });
    setBusy(false);
    if (!res.ok) {
      setError(res.error.message);
      notify("error", res.error.message);
      return;
    }
    setResult(res.data);
    setSelectedRunId(res.data.runId || res.data.id || "");
    onRan();
  };

  return (
    <div style={{ display: "grid", gap: 16 }}>
      <Card title="Verify device — standalone post-change verification">
        <p className="form-note">
          Run the same published template against a device now, outside a workflow.
          The mode is labelled on every run and defaults to device-health, so a
          standalone run never touches a change unless you explicitly choose
          change-linked.
        </p>
        <div style={{ display: "flex", gap: 20, flexWrap: "wrap" }} role="radiogroup" aria-label="Verify mode">
          <label style={{ display: "flex", gap: 6, alignItems: "flex-start", maxWidth: 420 }}>
            <input type="radio" name="verify-mode" checked={mode === "device-health"}
              onChange={() => setMode("device-health")} />
            <span><strong>Device-health</strong> (default) — bound to the device only;
              never writes to any change's verification state. Baseline-requiring
              compare tests without a baseline are unevaluated (<code>no_baseline</code>).</span>
          </label>
          <label style={{ display: "flex", gap: 6, alignItems: "flex-start", maxWidth: 420 }}>
            <input type="radio" name="verify-mode" checked={mode === "change-linked"}
              onChange={() => setMode("change-linked")} />
            <span><strong>Change-linked</strong> — bound to a change, uses its pinned
              pack version and pre-run snapshots, and may update that change's
              verification state. Requires change execution authorization.</span>
          </label>
        </div>
        <div style={{ marginTop: 12 }}>{sel.picker("verify")}</div>
        <div style={{ marginTop: 12 }}>{ci.picker}</div>
        <div style={{ display: "flex", gap: 12, flexWrap: "wrap", marginTop: 12 }}>
          {mode === "change-linked" ? (
            <div style={{ minWidth: 240, flex: "1 1 240px" }}>
              <TextField id="verify-change" label="Change id" required value={changeId}
                onChange={(e) => setChangeId(e.target.value)} autoComplete="off" />
            </div>
          ) : null}
          <div style={{ minWidth: 240, flex: "1 1 240px" }}>
            <TextField id="verify-extra-targets" label="Additional target CI ids (optional)"
              hint="Comma-separated; at most 20 targets in total."
              value={extraTargets} onChange={(e) => setExtraTargets(e.target.value)} autoComplete="off" />
          </div>
          <div style={{ minWidth: 240, flex: "1 1 240px" }}>
            <TextField id="verify-prerun" label="Pre-run id / baseline (optional)"
              hint="Pinned pre-run snapshots for compare tests; change-linked runs default to the change's baseline."
              value={preRunId} onChange={(e) => setPreRunId(e.target.value)} autoComplete="off" />
          </div>
          {params.fields}
        </div>
        {error ? (
          isMethodUnavailable(error) ? (
            <UnavailableNote method="checks.verify.run" message={error} />
          ) : <p className="form-error" role="alert">{error}</p>
        ) : null}
        <p style={{ marginTop: 12 }}>
          <Button variant="primary" onClick={() => void run()}
            disabled={busy || !canManage || !sel.packId}
            title={canManage ? `Run ${verifyModeLabel(mode)} verification` : "Running verification needs checks:manage / change authorization."}>
            {busy ? "Verifying…" : `Verify device (${verifyModeLabel(mode)})`}
          </Button>
        </p>
      </Card>

      <Card title="Verify runs — post-checks and soaks">
        {verifyRuns.length === 0 && !result ? (
          <EmptyState
            title="No verify runs yet"
            description="No post/soak check runs were returned. Run Verify device above, or execute a change with an attached pack — immediate, pending soak and final verdicts will appear here distinctly."
          />
        ) : (
          <>
            <DataTable
              columns={[
                { key: "run", header: "Run", render: (r: CheckRun) => (
                  <button type="button" className="link-button" onClick={() => { setResult(null); setSelectedRunId(r.runId || r.id || ""); }}>
                    <code>{r.runId || r.id || "—"}</code>
                  </button>) },
                { key: "mode", header: "Mode", render: (r: CheckRun) => verifyModeLabel(strField(r, "mode") ?? (r.changeId ? "change-linked" : "device-health")) },
                { key: "phase", header: "Phase", render: (r: CheckRun) => r.phase },
                { key: "pack", header: "Pack", render: (r: CheckRun) => <><code>{r.packId}</code> v{r.packVersion}</> },
                { key: "immediate", header: "Immediate", render: (r: CheckRun) => verdictBadge(strField(r, "immediateVerdict", "immediate_verdict") ?? r.verdict) },
                { key: "soak", header: "Pending soak", render: (r: CheckRun) => {
                    const s = pendingSoaks(r, runs);
                    return s.length ? `${s.length} pending` : "—";
                  } },
                { key: "final", header: "Final", render: (r: CheckRun) => {
                    const f = strField(r, "finalVerdict", "final_verdict");
                    return f ? verdictBadge(f) : pendingSoaks(r, runs).some((s) => s.mandatory)
                      ? <Badge tone="warning">Pending</Badge> : <Badge tone="muted">Not reported</Badge>;
                  } },
                { key: "started", header: "Started", render: (r: CheckRun) => formatDateTime(r.startedAt) },
              ] as Column<CheckRun>[]}
              rows={result && !verifyRuns.some((r) => (r.runId || r.id) === (result.runId || result.id)) ? [result, ...verifyRuns] : verifyRuns}
              rowKey={(r) => r.runId || r.id || `${r.packId}-${r.startedAt}`}
              searchPlaceholder="Search verify runs"
              searchText={(r) => `${r.runId} ${r.packId} ${r.phase} ${r.verdict} ${r.changeId ?? ""}`}
              emptyTitle="No verify runs"
              emptyDescription="No post/soak runs returned."
            />
            {selected ? (
              <div style={{ marginTop: 16 }}>
                <VerifyRunDetail run={selected} related={runs} canManage={canManage} onChanged={onRan} />
              </div>
            ) : null}
          </>
        )}
      </Card>
    </div>
  );
}
