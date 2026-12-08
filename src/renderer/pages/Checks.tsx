import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  Tabs,
  TextField,
} from "../components/primitives";
import {
  Dialog,
  EmptyState,
  ErrorState,
  LoadingState,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import { formatDateTime } from "../lib/itsm";
import { ObservabilitySecondary, ObservabilityStaleBanner, ObservabilityWorkspace, useObservabilitySources } from "./ObservabilityWorkspace";
import { navigate } from "../lib/router";
import {
  CHECK_PLATFORMS,
  PERM_CHECKS_MANAGE,
  PERM_CHECKS_PUBLISH,
  PERM_CHECKS_READ,
  TEMPLATE_SCOPE_ORDER,
  checkResultTone,
  checkStatusLabel,
  packStatusLabel,
  parseLabel,
  renderValue,
  runSummary,
  severityLabel,
  takePendingVerifyContext,
  type PendingVerifyContext,
  templateScopeLabel,
  unevaluatedReasonLabel,
  verdictLabel,
} from "../lib/step17";
import type {
  CheckPack,
  CheckRun,
  CheckSpec,
  TextFsmCoverage,
} from "../../shared/ipc";
import { CheckPackEditor } from "./CheckPackEditor";
import { AttachPanel, TestLabPanel, VerifyPanel, VerifyRunDetail } from "./ChecksVerify";

/**
 * Checks — the #22 pre/post check module (plan U1–U6, D-V8):
 * packs, Test Lab, Attach, Verify, runs, and TextFSM coverage,
 * elevated from the Step 17 page instead of a second checks page.
 *
 * What this page shows, honestly:
 * - Everything comes from the engine (`checks.pack.*`,
 *   `checks.precheck.run`, `checks.run.*`,
 *   `textfsm.coverage`). Until the engine implements those
 *   methods, every call returns the engine's honest refusal and
 *   the page shows that error — never invented packs, runs or
 *   coverage rows.
 * - A check result of `unevaluated` is rendered as its own
 *   state — amber, neither green pass nor red fail — with the
 *   machine-readable reason shown (design §3.4).
 * - Pre-checks run twice (at change creation and immediately
 *   before apply); this page offers the read-only run against
 *   a lab CI. A failed `block` pre-check stops the apply —
 *   there is no override here except a fresh approval.
 * - The coverage view lists commands used by check packs with
 *   template coverage at each scope (device / group / global /
 *   built-in) and the gaps. A gap is listed, never hidden.
 * - Verify (post/soak) runs through `checks.verify.run`;
 *   immediate, pending soak and final verdicts are distinct,
 *   configuration/operational dimensions are separate, and a
 *   partial restore is never shown as verified. If the engine
 *   method is unavailable, the Verify tab says so plainly.
 */

function verdictBadge(verdict: string) {
  const tone =
    verdict === "pass" ? "ok" : verdict === "fail" ? "danger" : "warning";
  return <Badge tone={tone}>{verdictLabel(verdict)}</Badge>;
}

function packStatusBadge(status: string | undefined) {
  const tone =
    status === "published" ? "ok" : status === "retired" ? "muted" : "info";
  return <Badge tone={tone}>{packStatusLabel(status ?? "draft")}</Badge>;
}

function CheckSpecTable({ title, checks }: { title: string; checks: CheckSpec[] }) {
  const columns: Column<CheckSpec>[] = [
    {
      key: "name",
      header: "Check",
      render: (c) => (
        <>
          <code>{c.name}</code>
          {c.description ? <div className="form-note">{c.description}</div> : null}
        </>
      ),
      sortable: true,
      sortValue: (c) => c.name,
    },
    {
      key: "collect",
      header: "Collect",
      render: (c) => <code>{c.collect}</code>,
      sortable: true,
      sortValue: (c) => c.collect,
    },
    {
      key: "parse",
      header: "Parse",
      render: (c) => <code>{parseLabel(c.parse)}</code>,
      sortable: true,
      sortValue: (c) => c.parse ?? "raw",
    },
    {
      key: "test",
      header: "Test",
      render: (c) => c.test ?? (c.assert ? "assertion" : "—"),
      sortable: true,
      sortValue: (c) => c.test ?? "",
    },
    {
      key: "expect",
      header: "Expect",
      render: (c) =>
        c.assert ? (
          <code>{c.assert}</code>
        ) : c.expect !== undefined ? (
          <code>{renderValue(c.expect)}</code>
        ) : c.row ? (
          <code>{renderValue(c.row)}</code>
        ) : (
          "—"
        ),
    },
    {
      key: "on_fail",
      header: "On fail",
      render: (c) => severityLabel(c.on_fail),
      sortable: true,
      sortValue: (c) => c.on_fail,
    },
  ];
  return (
    <DataTable
      columns={columns}
      rows={checks}
      rowKey={(c) => c.name}
      searchPlaceholder={`Search ${title.toLowerCase()}`}
      searchText={(c) => `${c.name} ${c.collect} ${c.parse ?? ""} ${c.test ?? ""} ${c.assert ?? ""}`}
      emptyTitle={`No ${title.toLowerCase()}`}
      emptyDescription={`This pack version declares no ${title.toLowerCase()}.`}
    />
  );
}

function RunResults({ run }: { run: CheckRun }) {
  const summary = runSummary(run);
  const columns: Column<CheckRun["results"][number]>[] = [
    {
      key: "checkName",
      header: "Check",
      render: (r) => <code>{r.checkName}</code>,
      sortable: true,
      sortValue: (r) => r.checkName,
    },
    {
      key: "status",
      header: "Status",
      render: (r) => <Badge tone={checkResultTone(r.status)}>{checkStatusLabel(r.status)}</Badge>,
      sortable: true,
      sortValue: (r) => r.status,
    },
    {
      key: "expected",
      header: "Expected",
      render: (r) => <code>{renderValue(r.expected)}</code>,
    },
    {
      key: "observed",
      header: "Observed",
      render: (r) => <code>{renderValue(r.observed)}</code>,
    },
    {
      key: "reason",
      header: "Reason",
      render: (r) =>
        r.status === "unevaluated" ? unevaluatedReasonLabel(r.reason) : r.reason ?? "—",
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
  return (
    <>
      <dl className="kv-list">
        <dt>Verdict</dt>
        <dd>{verdictBadge(run.verdict)}</dd>
        <dt>Run</dt>
        <dd>
          <code>{run.runId || "—"}</code>
        </dd>
        <dt>Pack</dt>
        <dd>
          <code>{run.packId}</code> v{run.packVersion} ({run.phase})
        </dd>
        <dt>Change</dt>
        <dd>{run.changeId ? <code>{run.changeId}</code> : "—"}</dd>
        <dt>Target</dt>
        <dd>
          {run.targetCiId ? <code>{run.targetCiId}</code> : run.targetCiIds ? run.targetCiIds.join(", ") : "—"}
        </dd>
        <dt>Started</dt>
        <dd>{formatDateTime(run.startedAt)}</dd>
        <dt>Finished</dt>
        <dd>{formatDateTime(run.finishedAt)}</dd>
      </dl>
      <p className="form-note" style={{ marginTop: 8 }}>
        {summary.pass} pass · {summary.fail} fail · {summary.skip} skip ·{" "}
        {summary.unevaluated} unevaluated. Unevaluated is never a pass:
        it follows the check’s severity, and `all_pass` treats it as
        not-ok.
      </p>
      {run.message ? <p className="form-note">{run.message}</p> : null}
      <DataTable
        columns={columns}
        rows={run.results ?? []}
        rowKey={(r) => r.checkName}
        searchPlaceholder="Search results"
        searchText={(r) => `${r.checkName} ${r.status} ${r.reason ?? ""}`}
        emptyTitle="No per-check results"
        emptyDescription="The engine returned no per-check results for this run."
      />
    </>
  );
}

const PACK_COLUMNS: Column<CheckPack>[] = [
  {
    key: "name",
    header: "Pack",
    render: (p) => <code>{p.name}</code>,
    sortable: true,
    sortValue: (p) => p.name,
  },
  {
    key: "changeType",
    header: "Change type",
    render: (p) => p.changeType,
    sortable: true,
    sortValue: (p) => p.changeType,
  },
  {
    key: "platform",
    header: "Platform",
    render: (p) => p.platform,
    sortable: true,
    sortValue: (p) => p.platform,
  },
  {
    key: "currentVersion",
    header: "Version",
    render: (p) => `v${p.currentVersion}`,
    sortable: true,
    sortValue: (p) => p.currentVersion,
  },
  {
    key: "status",
    header: "Status",
    render: (p) => packStatusBadge(p.status),
    sortable: true,
    sortValue: (p) => p.status ?? "",
  },
  {
    key: "createdAt",
    header: "Created",
    render: (p) => formatDateTime(p.createdAt),
    sortable: true,
    sortValue: (p) => p.createdAt ?? "",
  },
];

const RUN_COLUMNS: Column<CheckRun>[] = [
  {
    key: "runId",
    header: "Run",
    render: (r) => <code>{r.runId || r.id || "—"}</code>,
    sortable: true,
    sortValue: (r) => r.runId || r.id || "",
  },
  {
    key: "packId",
    header: "Pack",
    render: (r) => (
      <>
        <code>{r.packId}</code> v{r.packVersion}
      </>
    ),
    sortable: true,
    sortValue: (r) => r.packId,
  },
  {
    key: "phase",
    header: "Phase",
    render: (r) => r.phase,
    sortable: true,
    sortValue: (r) => r.phase,
  },
  {
    key: "verdict",
    header: "Verdict",
    render: (r) => verdictBadge(r.verdict),
    sortable: true,
    sortValue: (r) => r.verdict,
  },
  {
    key: "counts",
    header: "Results",
    render: (r) => {
      const s = runSummary(r);
      return `${s.pass} pass · ${s.fail} fail · ${s.skip} skip · ${s.unevaluated} unevaluated`;
    },
  },
  {
    key: "startedAt",
    header: "Started",
    render: (r) => formatDateTime(r.startedAt),
    sortable: true,
    sortValue: (r) => r.startedAt ?? "",
  },
];

export function ChecksPage() {
  const { notify } = useToast();
  const canRead = isDesignPreview || hasPermission(PERM_CHECKS_READ);
  const canManage = isDesignPreview || hasPermission(PERM_CHECKS_MANAGE);
  const canPublish = isDesignPreview || hasPermission(PERM_CHECKS_PUBLISH);

  const [tab, setTab] = useState("packs");
  const [focusPackId, setFocusPackId] = useState<string | undefined>(undefined);
  const [verifyContext, setVerifyContext] = useState<PendingVerifyContext | null>(null);
  useEffect(() => {
    const ctx = takePendingVerifyContext();
    if (ctx) { setVerifyContext(ctx); setTab("verify"); }
  }, []);
  const [packs, setPacks] = useState<CheckPack[]>([]);
  const [packsError, setPacksError] = useState<string | null>(null);
  const [runs, setRuns] = useState<CheckRun[]>([]);
  const [runsError, setRunsError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const sources = useObservabilitySources();
  const [selectedPack, setSelectedPack] = useState<CheckPack | null>(null);
  const [packDetail, setPackDetail] = useState<CheckPack | null>(null);
  const [packDetailError, setPackDetailError] = useState<string | null>(null);
  const [packRuns, setPackRuns] = useState<CheckRun[]>([]);
  const [editing, setEditing] = useState<{ packId?: string; version?: number } | null>(null);
  const [runTargetCiId, setRunTargetCiId] = useState("");
  const [runChangeId, setRunChangeId] = useState("");
  const [runParamValues, setRunParamValues] = useState<Record<string, string>>({});
  const [runResult, setRunResult] = useState<CheckRun | null>(null);
  const [runError, setRunError] = useState<string | null>(null);
  const [runBusy, setRunBusy] = useState(false);
  const [selectedRun, setSelectedRun] = useState<CheckRun | null>(null);
  const [runDetail, setRunDetail] = useState<CheckRun | null>(null);
  const [runDetailError, setRunDetailError] = useState<string | null>(null);
  const [runDetailLoading, setRunDetailLoading] = useState(false);
  const [retireBusy, setRetireBusy] = useState(false);
  const [coveragePlatform, setCoveragePlatform] = useState<string>("ios-xe");
  const [coverage, setCoverage] = useState<TextFsmCoverage | null>(null);
  const [coverageError, setCoverageError] = useState<string | null>(null);
  const [coverageLoading, setCoverageLoading] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    const api = getApi();
    const [packsRes, runsRes] = await Promise.all([
      api.listCheckPacks(),
      api.listCheckRuns({ limit: 100 }),
    ]);
    setLoading(false);
    if (packsRes.ok) {
      sources.succeed("packs");
      setPacks(packsRes.data);
      setPacksError(null);
    } else if (!sources.fail("packs")) {
      setPacksError(packsRes.error.message);
    } else {
      setPacksError(null); // keep last-good packs, labelled stale
    }
    if (runsRes.ok) {
      sources.succeed("runs");
      setRuns(runsRes.data);
      setRunsError(null);
    } else if (!sources.fail("runs")) {
      setRunsError(runsRes.error.message);
    } else {
      setRunsError(null); // keep last-good runs, labelled stale
    }
  }, []);

  useEffect(() => {
    if (!canRead) return;
    void load();
  }, [canRead, load]);

  const loadPackDetail = useCallback(async (pack: CheckPack) => {
    setSelectedPack(pack);
    setPackDetail(null);
    setPackDetailError(null);
    setPackRuns([]);
    setRunResult(null);
    setRunError(null);
    const [detail, history] = await Promise.all([
      getApi().getCheckPack(pack.id),
      getApi().listCheckRuns({ packId: pack.id, limit: 50 }),
    ]);
    if (detail.ok) {
      setPackDetail(detail.data);
    } else {
      setPackDetailError(detail.error.message);
    }
    if (history.ok) setPackRuns(history.data);
  }, []);

  const loadCoverage = useCallback(async (platform: string) => {
    setCoverageLoading(true);
    const res = await getApi().getTextFsmCoverage(platform);
    setCoverageLoading(false);
    if (res.ok) {
      sources.succeed("coverage");
      setCoverage(res.data);
      setCoverageError(null);
    } else if (!sources.fail("coverage")) {
      setCoverageError(res.error.message);
    } else {
      setCoverageError(null); // keep last-good coverage, labelled stale
    }
  }, []);

  useEffect(() => {
    if (!canRead || tab !== "coverage") return;
    void loadCoverage(coveragePlatform);
  }, [canRead, tab, coveragePlatform, loadCoverage]);

  const loadRunDetail = useCallback(async (run: CheckRun) => {
    setSelectedRun(run);
    setRunDetail(null);
    setRunDetailError(null);
    setRunDetailLoading(true);
    const res = await getApi().getCheckRun(run.runId || run.id || "");
    setRunDetailLoading(false);
    if (!res.ok) {
      setRunDetailError(res.error.message);
      return;
    }
    setRunDetail(res.data);
  }, []);

  const runPrecheck = async () => {
    if (!packDetail) return;
    const version =
      packDetail.current ??
      (packDetail.versions ?? []).find((v) => v.version === packDetail.currentVersion);
    if (!version) {
      setRunError("The engine returned this pack without its current version — the pre-check cannot run against a version it cannot name.");
      return;
    }
    if (!runTargetCiId.trim()) {
      setRunError("A target CI id is required.");
      return;
    }
    setRunError(null);
    setRunResult(null);
    setRunBusy(true);
    const parameters: Record<string, unknown> = {};
    for (const p of version.parameters) {
      const raw = runParamValues[p.name];
      if (raw === undefined || raw === "") continue;
      parameters[p.name] = p.type === "number" ? Number(raw) : p.type === "boolean" ? raw === "true" : raw;
    }
    const res = await getApi().runPrecheck({
      packId: packDetail.id,
      packVersion: version.version,
      targetCiId: runTargetCiId.trim(),
      ...(runChangeId.trim() ? { changeId: runChangeId.trim() } : {}),
      ...(Object.keys(parameters).length > 0 ? { parameters } : {}),
    });
    setRunBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      setRunError(res.error.message);
      return;
    }
    setRunResult(res.data);
    if (res.data.verdict === "fail") {
      notify("error", `Pre-check failed — a block check stopped this phase. See the run result.`);
    } else if (res.data.verdict === "unevaluated") {
      notify("error", `Pre-check unevaluated — at least one check could not be judged. See the run result.`);
    } else {
      notify("success", `Pre-check passed (${res.data.runId}).`);
    }
    await load();
  };

  const retirePack = async () => {
    if (!packDetail) return;
    setRetireBusy(true);
    const res = await getApi().retireCheckPack({ packId: packDetail.id, version: packDetail.currentVersion });
    setRetireBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify("success", `Check pack ${res.data.name} v${res.data.currentVersion} retired — it can no longer be attached to new changes.`);
    setSelectedPack(null);
    setPackDetail(null);
    await load();
  };

  if (editing) {
    return (
      <CheckPackEditor
        packId={editing.packId}
        version={editing.version}
        onClose={() => setEditing(null)}
        onSaved={() => {
          setEditing(null);
          void load();
        }}
      />
    );
  }

  if (!canRead) {
    return (
      <>
        <PageHeader
          drawingNo="MOL-CK-001"
          title="Checks"
          description="Pre/post check module: write, test on a device, attach to a workflow, and verify after a change."
        />
        <EmptyState
          title="No checks permission"
          description="Your role holds no checks permission. Reading packs, runs and coverage needs checks:read (Admin, Operator, Read-Only). The Approver role has no checks permissions, so there is nothing to show here — this is a permission state, not an empty list."
        />
      </>
    );
  }

  if (loading) return <LoadingState label="Loading checks…" />;

  const detailVersion = packDetail
    ? packDetail.current ??
      (packDetail.versions ?? []).find((v) => v.version === packDetail.currentVersion)
    : null;

  const coverageColumns: Column<TextFsmCoverage["commands"][number]>[] = [
    {
      key: "command",
      header: "Command",
      className: "col-id",
      render: (c) => <code>{c.command}</code>,
      sortable: true,
      sortValue: (c) => c.command,
    },
    ...TEMPLATE_SCOPE_ORDER.map((scope) => ({
      key: scope,
      header: templateScopeLabel(scope),
      render: (c: TextFsmCoverage["commands"][number]) => {
        const entry = c[scope];
        if (!entry) return "—";
        return (
          <>
            <code>{entry.name ?? entry.templateId ?? "—"}</code>
            {entry.version !== undefined ? ` v${entry.version}` : ""}
          </>
        );
      },
    })),
    {
      key: "checks",
      header: "Checks using it",
      render: (c) =>
        c.checks.length === 0
          ? "—"
          : c.checks.map((ch) => (
              <div key={`${ch.packId}:${ch.checkName}`}>
                <code>{ch.checkName}</code>
                {ch.packName ? ` (${ch.packName})` : ""}
              </div>
            )),
    },
    {
      key: "gap",
      header: "Coverage",
      render: (c) =>
        c.hasTemplate ? (
          <Badge tone="ok">Covered</Badge>
        ) : (
          <Badge tone="warning">Gap — no template</Badge>
        ),
    },
  ];

  const runColumns: Column<CheckRun>[] = RUN_COLUMNS.map((col) =>
    col.key === "runId"
      ? {
          ...col,
          className: "col-id",
          render: (r: CheckRun) => (
            <button type="button" className="link-button" onClick={() => void loadRunDetail(r)}>
              <code>{r.runId || r.id || "—"}</code>
            </button>
          ),
        }
      : col,
  );

  const packColumns: Column<CheckPack>[] = PACK_COLUMNS.map((col) =>
    col.key === "name"
      ? {
          ...col,
          className: "col-id",
          render: (p: CheckPack) => (
            <button type="button" className="link-button" onClick={() => void loadPackDetail(p)}>
              <code>{p.name}</code>
            </button>
          ),
        }
      : col,
  );

  return (
    <ObservabilityWorkspace active="checks">
    <>
      <PageHeader
        drawingNo="MOL-CK-001"
        title="Checks"
        description="Pre/post check module — write a pack, test it on a device, attach the pinned version to a workflow, then verify the change landed and the device is healthy."
        meta={
          <span>
            {packsError
              ? "Packs unknown (failed to load)"
              : `${packs.length} pack${packs.length === 1 ? "" : "s"}${sources.stale.packs ? " (stale)" : ""}`}{" "}
            ·{" "}
            {runsError
              ? "runs unknown (failed to load)"
              : `${runs.length} run${runs.length === 1 ? "" : "s"}${sources.stale.runs ? " (stale)" : ""}`}
          </span>
        }
        actions={
          <>
            <Button variant="ghost" onClick={() => navigate("/app/textfsm-templates")}>
              TextFSM templates
            </Button>
            <Button onClick={() => void load()}>Refresh</Button>
            <Button variant="primary" disabled={!canManage} title={canManage ? "Author a new check pack" : "Authoring check packs needs checks:manage."} onClick={() => setEditing({})}>
              New check pack
            </Button>
          </>
        }
      />

      <Tabs
        tabs={[
          { id: "packs", label: "Check packs" },
          { id: "test-lab", label: "Test Lab" },
          { id: "attach", label: "Attach" },
          { id: "verify", label: "Verify" },
          { id: "runs", label: "Runs" },
          { id: "coverage", label: "Coverage" },
        ]}
        active={tab}
        onChange={setTab}
        ariaLabel="Checks sections"
      />

      {tab === "packs" ? (
        <div style={{ marginTop: 16 }}>
          <Card title="Check packs">
            <ObservabilityStaleBanner staleSince={sources.stale.packs ?? null} />
            {packsError ? (
              <ErrorState title="Could not load check packs" description={packsError} onRetry={() => void load()} />
            ) : (
              <DataTable
                columns={packColumns}
                rows={packs}
                rowKey={(p) => p.id}
                searchPlaceholder="Search packs"
                searchText={(p) => `${p.id} ${p.name} ${p.changeType} ${p.platform} ${p.status ?? ""}`}
                emptyTitle="No check packs"
                emptyDescription="The engine returned no check packs. Author one with “New check pack” — packs are versioned records in the engine, never files."
              />
            )}
          </Card>
          <ObservabilitySecondary title="Pinned pack versions">
          <p className="form-note" style={{ marginTop: 12 }}>
            A change references a pack version, never “the latest”: already-approved changes keep running the version they were approved with, even after a newer version publishes.
          </p>
          </ObservabilitySecondary>
        </div>
      ) : null}

      {tab === "test-lab" ? (
        <div style={{ marginTop: 16 }}>
          <TestLabPanel packs={packs} canManage={canManage} initialPackId={focusPackId} onRan={() => void load()} />
        </div>
      ) : null}

      {tab === "attach" ? (
        <div style={{ marginTop: 16 }}>
          <AttachPanel packs={packs} canManage={canManage} initialPackId={focusPackId} />
        </div>
      ) : null}

      {tab === "verify" ? (
        <div style={{ marginTop: 16 }}>
          <VerifyPanel packs={packs} runs={runs} canManage={canManage} initialPackId={focusPackId} initialMode={verifyContext?.mode} initialChangeId={verifyContext?.changeId} initialCiId={verifyContext?.ciId} onRan={() => void load()} />
        </div>
      ) : null}

      {tab === "runs" ? (
        <div style={{ marginTop: 16 }}>
          <Card title="Check runs">
            <ObservabilityStaleBanner staleSince={sources.stale.runs ?? null} />
            <p className="form-note">
              All phases: pre (`checks.precheck.run`), test (`checks.pack.test`), and post/soak (`checks.verify.run`, labelled change-linked or device-health). Open a post/soak run for immediate vs pending-soak vs final verdicts, dimensions, diffs and rollback state.
            </p>
            {runsError ? (
              <ErrorState title="Could not load check runs" description={runsError} onRetry={() => void load()} />
            ) : (
              <DataTable
                columns={runColumns}
                rows={runs}
                rowKey={(r) => r.runId || r.id || `${r.packId}-${r.startedAt}`}
                searchPlaceholder="Search runs"
                searchText={(r) => `${r.runId} ${r.packId} ${r.phase} ${r.verdict} ${r.changeId ?? ""}`}
                emptyTitle="No check runs"
                emptyDescription="The engine returned no check runs. Use Test Lab, a pack detail pre-check, or Verify device to create one."
              />
            )}
          </Card>
        </div>
      ) : null}

      {tab === "coverage" ? (
        <div style={{ marginTop: 16 }}>
          <Card title="TextFSM coverage">
            <ObservabilityStaleBanner staleSince={sources.stale.coverage ?? null} />
            <p className="form-note">
              Per platform, which commands used by check packs have a template at each scope (device &gt; group &gt; global &gt; built-in), and which do not. Gaps are visible before anyone is mid-change, instead of discovered there. A command with no template at any scope makes its checks `unevaluated` (`no_template`) — never a silent pass.
            </p>
            <div style={{ display: "flex", gap: 12, marginBottom: 12, alignItems: "flex-end" }}>
              <div style={{ minWidth: 200 }}>
                <Select
                  id="coverage-platform"
                  label="Platform"
                  value={coveragePlatform}
                  options={[...CHECK_PLATFORMS]}
                  onChange={(e) => setCoveragePlatform(e.target.value)}
                />
              </div>
              <Button onClick={() => void loadCoverage(coveragePlatform)} disabled={coverageLoading}>
                {coverageLoading ? "Loading…" : "Reload coverage"}
              </Button>
              <Button variant="ghost" onClick={() => navigate("/app/textfsm-templates")}>
                Open TextFSM templates
              </Button>
            </div>
            {coverageError ? (
              <ErrorState title="Could not load coverage" description={coverageError} onRetry={() => void loadCoverage(coveragePlatform)} />
            ) : coverageLoading && !coverage ? (
              <LoadingState label="Loading coverage…" />
            ) : coverage ? (
              <DataTable
                columns={coverageColumns}
                rows={coverage.commands}
                rowKey={(c) => c.command}
                searchPlaceholder="Search commands"
                searchText={(c) => `${c.command} ${c.checks.map((ch) => ch.checkName).join(" ")}`}
                emptyTitle="No commands in coverage"
                emptyDescription={`No check pack uses a parsed command on ${coverage.platform} yet — add a check with parse: textfsm to see its command here.`}
              />
            ) : (
              <EmptyState title="No coverage loaded" description="Coverage has not loaded yet." />
            )}
          </Card>
        </div>
      ) : null}

      {selectedPack ? (
        <Dialog
          title={`Check pack — ${selectedPack.name}`}
          size="large"
          onClose={() => {
            setSelectedPack(null);
            setPackDetail(null);
            setPackDetailError(null);
            setRunResult(null);
            setRunError(null);
          }}
          actions={
            <>
              <Button
                variant="ghost"
                onClick={() => {
                  setSelectedPack(null);
                  setPackDetail(null);
                  setPackDetailError(null);
                  setRunResult(null);
                  setRunError(null);
                }}
              >
                Close
              </Button>
              <Button
                disabled={!canManage}
                title={canManage ? "Edit this pack's draft version" : "Editing pack drafts needs checks:manage."}
                onClick={() => {
                  const pack = selectedPack;
                  setSelectedPack(null);
                  setPackDetail(null);
                  setEditing({ packId: pack.id, version: pack.currentVersion });
                }}
              >
                Edit draft
              </Button>
              <Button
                variant="danger"
                disabled={!canPublish || retireBusy || packDetail?.status === "retired"}
                title={
                  !canPublish
                    ? "Retiring a pack version needs checks:publish (Admin only)."
                    : packDetail?.status === "retired"
                      ? "This version is already retired."
                      : "Retire this version — it can no longer be attached to new changes."
                }
                onClick={() => void retirePack()}
              >
                {retireBusy ? "Retiring…" : "Retire version"}
              </Button>
            </>
          }
        >
          {packDetailError ? (
            <ErrorState title="Could not load pack detail" description={packDetailError} onRetry={() => void loadPackDetail(selectedPack)} />
          ) : !packDetail || !detailVersion ? (
            <LoadingState label="Loading pack…" />
          ) : (
            <>
              <dl className="kv-list">
                <dt>Pack</dt>
                <dd>
                  <code>{packDetail.id}</code>
                </dd>
                <dt>Change type</dt>
                <dd>{packDetail.changeType}</dd>
                <dt>Platform</dt>
                <dd>{packDetail.platform}</dd>
                <dt>Version</dt>
                <dd>
                  v{detailVersion.version} {packStatusBadge(detailVersion.status)}
                </dd>
                <dt>Created</dt>
                <dd>{formatDateTime(packDetail.createdAt)}</dd>
                <dt>Parameters</dt>
                <dd>
                  {detailVersion.parameters.length === 0
                    ? "—"
                    : detailVersion.parameters.map((p) => (
                        <span key={p.name} style={{ marginRight: 12 }}>
                          <code>{p.name}</code> ({p.type}
                          {p.required ? ", required" : ""})
                        </span>
                      ))}
                </dd>
              </dl>

              <h3 style={{ marginTop: 16 }}>Pre-checks</h3>
              <CheckSpecTable title="Pre-checks" checks={detailVersion.pre} />
              <h3 style={{ marginTop: 16 }}>Post-checks</h3>
              <CheckSpecTable title="Post-checks" checks={detailVersion.post} />
              <p className="form-note">
                Post-checks run under <code>checks.verify.run</code> — compare tests judge
                them against the pinned pre-run baseline; immediate, pending soak and
                final verdicts stay distinct.
              </p>
              <p style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                <Button onClick={() => { setFocusPackId(packDetail.id); setSelectedPack(null); setPackDetail(null); setTab("test-lab"); }}>Test Lab</Button>
                <Button onClick={() => { setFocusPackId(packDetail.id); setSelectedPack(null); setPackDetail(null); setTab("attach"); }}>Attach to workflow</Button>
                <Button onClick={() => { setFocusPackId(packDetail.id); setSelectedPack(null); setPackDetail(null); setTab("verify"); }}>Verify device</Button>
              </p>

              <h3 style={{ marginTop: 16 }}>Run a pre-check (read-only, lab CI)</h3>
              <p className="form-note">
                Runs the pack’s <code>pre</code> phase against one CI. A failed <code>block</code> pre-check stops the apply; there is no override except a fresh approval.
              </p>
              <div style={{ display: "flex", gap: 12, flexWrap: "wrap" }}>
                <div style={{ minWidth: 220, flex: "1 1 220px" }}>
                  <TextField
                    id="run-target-ci"
                    label="Target CI id"
                    value={runTargetCiId}
                    onChange={(e) => setRunTargetCiId(e.target.value)}
                    autoComplete="off"
                    required
                  />
                </div>
                <div style={{ minWidth: 220, flex: "1 1 220px" }}>
                  <TextField
                    id="run-change-id"
                    label="Change id (optional)"
                    value={runChangeId}
                    onChange={(e) => setRunChangeId(e.target.value)}
                    autoComplete="off"
                  />
                </div>
                {detailVersion.parameters.map((p) => (
                  <div key={p.name} style={{ minWidth: 200, flex: "1 1 200px" }}>
                    <TextField
                      id={`run-param-${p.name}`}
                      label={`${p.name} (${p.type})`}
                      value={runParamValues[p.name] ?? ""}
                      onChange={(e) =>
                        setRunParamValues((prev) => ({ ...prev, [p.name]: e.target.value }))
                      }
                      autoComplete="off"
                    />
                  </div>
                ))}
              </div>
              {runError ? <p className="form-error">{runError}</p> : null}
              <p style={{ marginTop: 12 }}>
                <Button
                  onClick={() => void runPrecheck()}
                  disabled={runBusy || !canManage || !runTargetCiId.trim()}
                  title={!canManage ? "Running a pack against a lab CI needs checks:manage." : "Run the pre-checks read-only"}
                >
                  {runBusy ? "Running pre-check…" : "Run pre-check"}
                </Button>
              </p>
              {runResult ? (
                <div style={{ marginTop: 16 }}>
                  <RunResults run={runResult} />
                </div>
              ) : null}

              <h3 style={{ marginTop: 16 }}>Run history</h3>
              {packRuns.length === 0 ? (
                <p className="form-note">No runs recorded for this pack yet.</p>
              ) : (
                <DataTable
                  columns={runColumns}
                  rows={packRuns}
                  rowKey={(r) => r.runId || r.id || `${r.packId}-${r.startedAt}`}
                  searchPlaceholder="Search pack runs"
                  searchText={(r) => `${r.runId} ${r.phase} ${r.verdict}`}
                  emptyTitle="No runs"
                  emptyDescription="No runs recorded for this pack yet."
                />
              )}
            </>
          )}
        </Dialog>
      ) : null}

      {selectedRun ? (
        <Dialog
          title={`Check run — ${selectedRun.runId || selectedRun.id || "—"}`}
          size="large"
          onClose={() => {
            setSelectedRun(null);
            setRunDetail(null);
            setRunDetailError(null);
          }}
          actions={
            <Button
              variant="ghost"
              onClick={() => {
                setSelectedRun(null);
                setRunDetail(null);
                setRunDetailError(null);
              }}
            >
              Close
            </Button>
          }
        >
          {runDetailLoading ? (
            <LoadingState label="Loading run…" />
          ) : runDetailError ? (
            <ErrorState title="Could not load run" description={runDetailError} onRetry={() => void loadRunDetail(selectedRun)} />
          ) : runDetail ? (
            runDetail.phase === "post" || runDetail.phase === "soak" ? (
              <VerifyRunDetail run={runDetail} related={runs} canManage={canManage} onChanged={() => void load()} />
            ) : (
              <RunResults run={runDetail} />
            )
          ) : null}
        </Dialog>
      ) : null}
    </>
    </ObservabilityWorkspace>
  );
}
