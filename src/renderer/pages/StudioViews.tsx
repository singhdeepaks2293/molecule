import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Badge, Button } from "../components/primitives";
import { ConfirmDialog, EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { navigate } from "../lib/router";
import { formatDateTime } from "../lib/itsm";
import { PERM_WORKFLOW_MANAGE, PERM_WORKFLOW_READ, instanceStatusLabel } from "../lib/step14";
import {
  STUDIO_TEMPLATES,
  countSteps,
  freshTemplateDraftId,
  templateCatalogueCheck,
  templateLoadBlockReason,
  walkSteps,
  type TemplateCatalogueStatus,
} from "../lib/studio";
import type { EventSchemaEntry } from "../lib/step5";
import type {
  WorkflowCatalog,
  WorkflowCatalogAction,
  WorkflowCatalogControlStep,
  WorkflowCatalogNeverEntry,
  WorkflowDefinition,
  WorkflowDefinitionVersion,
  WorkflowInstance,
} from "../../shared/ipc";
import "../styles/studio.css";

/**
 * Automation Studio companion views (Home / Library / Versions /
 * Triggers / Templates / Action Catalogue). Everything shown is
 * real engine data through existing RPCs — definitions, catalogue,
 * instances, event schemas — or, for Templates, the same starter
 * drafts the Builder loads (labelled as drafts until saved). No
 * counts, actions or triggers are invented: a failed catalogue load
 * renders as unavailable, never as an empty-but-healthy catalogue.
 */

export type StudioCompanionView =
  | "home"
  | "library"
  | "versions"
  | "triggers"
  | "templates"
  | "catalogue";

interface StudioData {
  definitions: WorkflowDefinition[];
  definitionsError: string | null;
  catalogue: WorkflowCatalog | null;
  catalogueError: string | null;
  /** True when catalogue is the last good snapshot and the latest
   *  refresh failed — viewing only, never presented as fresh. */
  catalogueStale: boolean;
  instances: WorkflowInstance[];
  instancesError: string | null;
  schemas: EventSchemaEntry[];
  schemasError: string | null;
}

const builderLink = (params: Record<string, string>) =>
  `/app/studio?${new URLSearchParams(params).toString()}`;

function useStudioData(canRead: boolean) {
  const [data, setData] = useState<StudioData | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const catalogueRef = useRef<WorkflowCatalog | null>(null);
  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    // Each source settles independently (#39): one failing RPC must
    // not blank the page or masquerade as an empty/zero result.
    const settle = async <T,>(fn: () => Promise<{ ok: true; data: T } | { ok: false; error: { message: string } }>) => {
      try { return await fn(); }
      catch (e) { return { ok: false as const, error: { message: e instanceof Error ? e.message : "unavailable" } }; }
    };
    const [defs, cat, inst, schemas] = await Promise.all([
      settle(() => getApi().listWorkflowDefinitions()),
      settle(() => getApi().getWorkflowCatalog()),
      settle(() => getApi().listWorkflowInstances({ limit: 100 })),
      settle(() => getApi().listEventSchemas()),
    ]);
    if (cat.ok) catalogueRef.current = cat.data;
    setLoading(false);
    setData({
      definitions: defs.ok ? defs.data : [],
      definitionsError: defs.ok ? null : defs.error.message,
      catalogue: cat.ok ? cat.data : catalogueRef.current,
      catalogueError: cat.ok ? null : cat.error.message,
      catalogueStale: !cat.ok && catalogueRef.current !== null,
      instances: inst.ok ? inst.data : [],
      instancesError: inst.ok ? null : inst.error.message,
      schemas: schemas.ok ? schemas.data : [],
      schemasError: schemas.ok ? null : schemas.error.message,
    });
    if (!defs.ok) setError(defs.error.message);
  }, []);
  useEffect(() => {
    if (canRead) void load();
  }, [canRead, load]);
  return { data, loading, error, load, setData };
}

export function StudioCompanionPage({ view }: { view: StudioCompanionView }) {
  const canRead = isDesignPreview || hasPermission(PERM_WORKFLOW_READ);
  const canManage = isDesignPreview || hasPermission(PERM_WORKFLOW_MANAGE);
  const { data, loading, error, load, setData } = useStudioData(canRead);

  if (!canRead) {
    return (
      <EmptyState
        title="No workflow permission"
        description="Automation Studio needs workflow:read. Your role holds no workflow permission — this is a permission state, not an empty studio."
      />
    );
  }
  if (loading) return <LoadingState label="Loading Automation Studio…" />;
  if (!data || (error && view !== "home" && view !== "triggers" && view !== "templates" && view !== "catalogue")) {
    return (
      <ErrorState
        title="Could not load Automation Studio"
        description={error ?? "No data returned."}
        onRetry={() => void load()}
      />
    );
  }
  switch (view) {
    case "home":
      return <StudioHome data={data} reload={load} />;
    case "library":
      return <StudioLibrary data={data} canManage={canManage} reload={load} setData={setData} />;
    case "versions":
      return <StudioVersions data={data} />;
    case "triggers":
      return <StudioTriggers data={data} reload={load} />;
    case "templates":
      return <StudioTemplates data={data} canManage={canManage} reload={load} />;
    case "catalogue":
      return <StudioCatalogue data={data} reload={load} />;
  }
}

/* ---------------- Home + onboarding checklist ---------------- */

function StudioHome({ data, reload }: { data: StudioData; reload: () => Promise<void> }) {
  const [focus, setFocus] = useState(() => {
    try { return localStorage.getItem("studio-home-focus") === "1"; } catch { return false; }
  });
  const [folds, setFolds] = useState({ steps: true, defs: true, runs: true });
  const toggleFocus = () => setFocus((f) => {
    try { localStorage.setItem("studio-home-focus", f ? "0" : "1"); } catch { /* session only */ }
    return !f;
  });
  // Focus collapses only the onboarding checklist; recent definitions
  // and runs stay exactly as the user left them. Explicitly expanding
  // the checklist exits focus instead of fighting the controlled fold.
  const foldOpen = (k: keyof typeof folds) => (k === "steps" ? !focus && folds[k] : folds[k]);
  const onFold = (k: keyof typeof folds) => (e: React.SyntheticEvent<HTMLDetailsElement>) => {
    const open = e.currentTarget.open;
    if (k === "steps" && focus && open) {
      try { localStorage.setItem("studio-home-focus", "0"); } catch { /* session only */ }
      setFocus(false);
    }
    setFolds((prev) => ({ ...prev, [k]: open }));
  };

  const defsOk = data.definitionsError === null;
  const runsOk = data.instancesError === null;
  const enabled = data.definitions.filter((d) => d.enabled);
  const waiting = data.instances.filter((i) => i.status === "waiting");
  const recentRuns = [...data.instances].sort((a, b) => b.createdAt.localeCompare(a.createdAt)).slice(0, 5);
  const recentDefs = [...data.definitions].sort((a, b) => b.createdAt.localeCompare(a.createdAt)).slice(0, 5);

  // 3 cards, 3 independent sources. A failed source reads
  // "Unavailable" with its error — never 0, never healthy.
  const cards = [
    {
      label: "Definitions", path: "/app/studio/library",
      value: defsOk ? String(data.definitions.length) : "—",
      sub: defsOk ? `${enabled.length} enabled` : `Unavailable: ${data.definitionsError}`,
      state: defsOk ? "ok" : "unavailable",
    },
    {
      label: "Runs (latest 100)", path: "/app/studio/runs",
      value: runsOk ? String(data.instances.length) : "—",
      sub: runsOk ? `${waiting.length} waiting` : `Unavailable: ${data.instancesError}`,
      state: runsOk ? (waiting.length ? "warning" : "ok") : "unavailable",
    },
    {
      label: "Catalogue actions", path: "/app/studio/catalogue",
      value: data.catalogue ? String(data.catalogue.actions.length) : "—",
      sub: data.catalogue
        ? `catalogue v${data.catalogue.catalogueVersion} · ${data.catalogue.triggerTypes.length} trigger types`
        : `Unavailable: ${data.catalogueError ?? "not loaded"}`,
      state: data.catalogue ? "ok" : "unavailable",
    },
  ];

  // 3-step checklist from live data only; unknown when its source failed.
  type StepState = "done" | "todo" | "unknown";
  const checklist: Array<{ label: string; state: StepState; hint: string; path: string }> = [
    {
      label: "Save your first workflow",
      state: !defsOk ? "unknown" : data.definitions.length ? "done" : "todo",
      hint: !defsOk ? "Definitions unavailable — cannot tell yet"
        : data.definitions.length ? `${data.definitions.length} definition(s) in the library`
        : "Start from a template or a blank Builder draft",
      path: data.definitions.length ? "/app/studio/library" : "/app/studio/templates",
    },
    {
      label: "Publish it (enable)",
      state: !defsOk ? "unknown" : enabled.length ? "done" : "todo",
      hint: !defsOk ? "Definitions unavailable — cannot tell yet"
        : enabled.length ? `${enabled.length} enabled — triggers can start them`
        : "Save a version, then enable it so triggers can start it",
      path: "/app/studio/library",
    },
    {
      label: "See your first run",
      state: !runsOk ? "unknown" : data.instances.length ? "done" : "todo",
      hint: !runsOk ? "Runs unavailable — cannot tell yet"
        : data.instances.length ? `${data.instances.length} run(s) recorded${waiting.length ? ` · ${waiting.length} waiting` : ""}`
        : "Runs start from triggers or manually in Runs",
      // A waiting run may be paused on a signal/timer, not an approval,
      // so it belongs in Runs — never route it to Approvals.
      path: "/app/studio/runs",
    },
  ];
  const doneCount = checklist.filter((c) => c.state === "done").length;

  return (
    <div className={`studio-view studio--home${focus ? " studio--home-focus" : ""}`}>
      <div className="studio-home-head">
        <div className="studio-home-title">
          <strong>Studio Home</strong>
          <span className="studio-home-crumb">Governed workflows · approvals · engine catalogue</span>
        </div>
        <div className="studio-home-actions">
          <Button variant="ghost" aria-pressed={focus} onClick={toggleFocus}>
            {focus ? "Exit focus" : "Focus"}
          </Button>
          <Button variant="ghost" onClick={() => void reload()}>Refresh</Button>
          <Button variant="ghost" onClick={() => navigate("/app/studio/templates")}>Templates</Button>
          <Button onClick={() => navigate("/app/studio")}>Open Builder</Button>
        </div>
      </div>

      <div className="studio-home-cards" role="list" aria-label="Studio summary">
        {cards.map((c) => (
          <button key={c.label} type="button" role="listitem" data-state={c.state}
            className="studio-home-card" onClick={() => navigate(c.path)}>
            <span className="studio-home-card-value">{c.value}</span>
            <span className="studio-home-card-label">{c.label}</span>
            <span className="studio-sub">{c.sub}</span>
          </button>
        ))}
      </div>

      <details className="studio-home-fold" open={foldOpen("steps")} onToggle={onFold("steps")}>
        <summary>Getting started — {doneCount} of 3</summary>
        <ol className="studio-checklist">
          {checklist.map((item) => (
            <li key={item.label} data-done={item.state === "done"} data-state={item.state}>
              <span className="studio-check-mark" aria-hidden="true" />
              <div>
                <button type="button" className="link-button" onClick={() => navigate(item.path)}>{item.label}</button>
                <p className="studio-sub">{item.hint}</p>
              </div>
              <Badge tone={item.state === "done" ? "ok" : item.state === "unknown" ? "warning" : "muted"}>
                {item.state === "done" ? "Done" : item.state === "unknown" ? "Unknown" : "To do"}
              </Badge>
            </li>
          ))}
        </ol>
        <p className="studio-sub">Derived from live engine data — it cannot be ticked by hand, and a failed source reads Unknown, never Done or To do.</p>
      </details>

      <div className="studio-home-recents">
        <details className="studio-home-fold" open={foldOpen("defs")} onToggle={onFold("defs")}>
          <summary>Recent definitions</summary>
          {!defsOk ? (
            <p className="studio-sub" role="alert">Unavailable: {data.definitionsError} — this is not an empty library.</p>
          ) : recentDefs.length === 0 ? (
            <EmptyState title="No definitions yet" description="Save a workflow in the Builder or load a starter template." />
          ) : (
            <ul className="studio-plain-list">
              {recentDefs.map((d) => (
                <li key={d.id}>
                  <button type="button" className="link-button" onClick={() => navigate(builderLink({ definition: d.id }))}>{d.name}</button>{" "}
                  <code>{d.id}</code> · v{d.version} ·{" "}
                  <Badge tone={d.enabled ? "ok" : "muted"}>{d.enabled ? "Enabled" : "Disabled"}</Badge>
                  <div className="studio-sub">trigger <code>{d.triggerEventType}</code> · {formatDateTime(d.createdAt)} · {d.createdBy}</div>
                </li>
              ))}
            </ul>
          )}
        </details>
        <details className="studio-home-fold" open={foldOpen("runs")} onToggle={onFold("runs")}>
          <summary>Recent runs</summary>
          {!runsOk ? (
            <p className="studio-sub" role="alert">Unavailable: {data.instancesError} — this is not “no runs”.</p>
          ) : recentRuns.length === 0 ? (
            <EmptyState title="No runs yet" description="Runs appear when a trigger matches an enabled workflow or a run is started manually." />
          ) : (
            <ul className="studio-plain-list">
              {recentRuns.map((i) => (
                <li key={i.id}>
                  <button type="button" className="link-button" onClick={() => navigate("/app/studio/runs")}>{i.definitionId} v{i.definitionVersion}</button>{" "}
                  <Badge tone={i.status === "waiting" ? "warning" : i.status === "failed" ? "danger" : "info"}>{instanceStatusLabel(i.status)}</Badge>
                  <div className="studio-sub">{formatDateTime(i.createdAt)} · started by {i.startedBy}{i.currentStep ? ` · at ${i.currentStep}` : ""}</div>
                </li>
              ))}
            </ul>
          )}
        </details>
      </div>
    </div>
  );
}

/* ---------------- Library ---------------- */

function StudioLibrary({
  data,
  canManage,
  reload,
  setData,
}: {
  data: StudioData;
  canManage: boolean;
  reload: () => Promise<void>;
  setData: React.Dispatch<React.SetStateAction<StudioData | null>>;
}) {
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<"all" | "enabled" | "disabled">("all");
  const [sort, setSort] = useState<"name" | "created" | "version" | "trigger">("name");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState(true);
  const [focus, setFocus] = useState(() => {
    try { return localStorage.getItem("studio-library-focus") === "1"; } catch { return false; }
  });
  const [confirm, setConfirm] = useState<WorkflowDefinition | null>(null);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const toggleFocus = () => setFocus((f) => {
    try { localStorage.setItem("studio-library-focus", f ? "0" : "1"); } catch { /* session only */ }
    return !f;
  });
  // Focus collapses only the inspector; ledger search/filter/sort and
  // the selection stay exactly as the user left them.
  const inspectorShown = inspectorOpen && !focus;

  const rows = useMemo(() => {
    const q = query.trim().toLowerCase();
    const filtered = data.definitions.filter((d) => {
      if (filter === "enabled" && !d.enabled) return false;
      if (filter === "disabled" && d.enabled) return false;
      return !q || `${d.id} ${d.name} ${d.triggerEventType} ${d.createdBy} ${d.authoredBy ?? ""}`.toLowerCase().includes(q);
    });
    const by: Record<typeof sort, (a: WorkflowDefinition, b: WorkflowDefinition) => number> = {
      name: (a, b) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id),
      created: (a, b) => b.createdAt.localeCompare(a.createdAt),
      version: (a, b) => b.version - a.version || a.name.localeCompare(b.name),
      trigger: (a, b) => a.triggerEventType.localeCompare(b.triggerEventType) || a.name.localeCompare(b.name),
    };
    return [...filtered].sort(by[sort]);
  }, [data.definitions, query, filter, sort]);

  const selected = rows.find((d) => d.id === selectedId) ?? rows[0] ?? null;

  // Confirm first, never optimistic: state changes only from the
  // engine's returned definition, pinned to the reviewed version
  // (expectedVersion — the engine refuses if a newer version landed).
  // Escape closes the inspector (dialog Escape wins first — while
  // the confirm dialog is open this handler stands down).
  useEffect(() => {
    if (!inspectorShown || confirm) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setInspectorOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [inspectorShown, confirm]);

  const applyToggle = async () => {
    if (!confirm || busy) return;
    // Design preview is inert: never mutate, never fake success.
    if (isDesignPreview) {
      setConfirm(null);
      setActionError("Design preview — enable/disable is disabled; nothing was changed.");
      return;
    }
    const d = confirm;
    setBusy(true);
    setActionError(null);
    setNotice(null);
    try {
      const res = d.enabled
        ? await getApi().disableWorkflowDefinition(d.id, d.version)
        : await getApi().enableWorkflowDefinition(d.id, d.version);
      if (!res.ok) {
        setActionError(res.error.message);
        if (res.error.code === "CONFLICT") void reload();
        return;
      }
      setData((prev) =>
        prev
          ? { ...prev, definitions: prev.definitions.map((x) => (x.id === res.data.id ? res.data : x)) }
          : prev,
      );
      setNotice(`${res.data.name} v${res.data.version} is now ${res.data.enabled ? "enabled — its trigger can start it" : "disabled — it will not start"}.`);
    } catch (e) {
      // A thrown bridge error must not strand busy/confirm state.
      setActionError(e instanceof Error ? e.message : "Enable/disable failed — state unchanged.");
    } finally {
      setBusy(false);
      setConfirm(null);
    }
  };

  return (
    <div className={`studio-view studio--library${focus ? " studio--library-focus" : ""}`}>
      <div className="studio-library-head">
        <div className="studio-library-title">
          <strong>Workflow Library</strong>
          <span className="studio-library-crumb">Latest version per definition · history is never mutated</span>
        </div>
        <div className="studio-library-actions">
          <Button variant="ghost" aria-pressed={inspectorShown}
            onClick={() => { if (focus) toggleFocus(); setInspectorOpen((o) => !o); }}>
            Inspector
          </Button>
          <Button variant="ghost" aria-pressed={focus} onClick={toggleFocus}>
            {focus ? "Exit focus" : "Focus"}
          </Button>
          <Button variant="ghost" onClick={() => void reload()}>Refresh</Button>
          <Button onClick={() => navigate("/app/studio")}>New workflow</Button>
        </div>
      </div>

      <div className="studio-library-toolbar">
        <input
          className="studio-search"
          placeholder="Search id, name, trigger, author…"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          aria-label="Search definitions"
        />
        <select className="studio-select" value={filter}
          onChange={(e) => setFilter(e.target.value as typeof filter)} aria-label="Filter by state">
          <option value="all">All states</option>
          <option value="enabled">Enabled</option>
          <option value="disabled">Disabled</option>
        </select>
        <select className="studio-select" value={sort}
          onChange={(e) => setSort(e.target.value as typeof sort)} aria-label="Sort definitions">
          <option value="name">Sort: name</option>
          <option value="created">Sort: newest created</option>
          <option value="version">Sort: highest version</option>
          <option value="trigger">Sort: trigger</option>
        </select>
        <span className="studio-sub" aria-live="polite">
          {rows.length} of {data.definitions.length} definitions
        </span>
      </div>
      {actionError ? <p className="studio-banner" role="alert">{actionError}</p> : null}
      {notice ? <p className="studio-library-notice" role="status">{notice}</p> : null}
      {!canManage ? (
        <p className="studio-sub">Read-only: enable/disable needs workflow:manage (Admin).</p>
      ) : null}
      {isDesignPreview ? (
        <p className="studio-sub">Design preview: enable/disable is disabled — nothing here mutates the engine.</p>
      ) : null}

      <div className={`studio-library-layout${inspectorShown ? "" : " inspector-collapsed"}`}>
        <section className="studio-library-ledger" aria-label="Definitions ledger">
          {rows.length === 0 ? (
            <EmptyState
              title={data.definitions.length ? "No definitions match" : "No definitions yet"}
              description={
                data.definitions.length
                  ? "Try a different search or state filter."
                  : "Save a workflow in the Builder or start from a template."
              }
            />
          ) : (
            <div className="table-scroll">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>Workflow</th><th>Version</th><th>Trigger</th><th>Steps</th>
                    <th>State</th><th>Created</th><th>By</th>
                  </tr>
                </thead>
                <tbody>
                  {rows.map((d) => (
                    <tr key={d.id} data-selected={selected?.id === d.id}
                      aria-selected={selected?.id === d.id}
                      onClick={() => setSelectedId(d.id)}>
                      <td>
                        <button type="button" className="link-button"
                          onClick={() => setSelectedId(d.id)}>{d.name}</button>
                        <div className="studio-sub"><code>{d.id}</code></div>
                      </td>
                      <td>v{d.version}{d.format ? <div className="studio-sub">{d.format}</div> : null}</td>
                      <td><code>{d.triggerEventType}</code></td>
                      <td>{countSteps(d.steps)}{d.compensation.length ? ` + ${countSteps(d.compensation)} comp.` : ""}</td>
                      <td><Badge tone={d.enabled ? "ok" : "muted"}>{d.enabled ? "Enabled" : "Disabled"}</Badge></td>
                      <td>{formatDateTime(d.createdAt)}</td>
                      <td>{d.authoredBy ?? d.createdBy}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>

        {inspectorShown ? (
          <aside className="studio-library-inspector" aria-label="Definition inspector">
            {selected ? (
              <>
                <div className="studio-library-inspector-head">
                  <strong>{selected.name}</strong>
                  <Badge tone={selected.enabled ? "ok" : "muted"}>
                    {selected.enabled ? "Enabled" : "Disabled"}
                  </Badge>
                </div>
                <details className="studio-library-fold" open>
                  <summary>Details</summary>
                  <dl className="studio-kv">
                    <dt>Id</dt><dd><code>{selected.id}</code></dd>
                    <dt>Version</dt><dd>v{selected.version}{selected.format ? ` · ${selected.format}` : ""}</dd>
                    <dt>Created</dt><dd>{formatDateTime(selected.createdAt)}</dd>
                    <dt>By</dt><dd>{selected.authoredBy ?? selected.createdBy}</dd>
                  </dl>
                </details>
                <details className="studio-library-fold" open>
                  <summary>Trigger &amp; steps</summary>
                  <dl className="studio-kv">
                    <dt>Trigger</dt><dd><code>{selected.triggerEventType}</code></dd>
                    <dt>Steps</dt>
                    <dd>{countSteps(selected.steps)}{selected.compensation.length ? ` + ${countSteps(selected.compensation)} compensation` : ""}</dd>
                  </dl>
                  <p className="studio-sub">
                    {selected.enabled
                      ? "Enabled: a matching trigger event can start this version."
                      : "Disabled: this definition never starts until enabled."}
                  </p>
                </details>
                <details className="studio-library-fold" open>
                  <summary>Actions</summary>
                  <div className="studio-library-inspector-actions">
                    <Button variant="ghost" onClick={() => navigate(builderLink({ definition: selected.id }))}>
                      Open in Builder
                    </Button>
                    <Button variant="ghost"
                      onClick={() => navigate(`/app/studio/versions?definition=${encodeURIComponent(selected.id)}`)}>
                      Versions
                    </Button>
                    <Button variant="ghost" disabled={!canManage || busy || isDesignPreview}
                      title={isDesignPreview ? "Design preview — mutations are disabled" : undefined}
                      onClick={() => setConfirm(selected)}>
                      {selected.enabled ? "Disable…" : "Enable…"}
                    </Button>
                  </div>
                  <p className="studio-sub">Opening loads a Builder draft; saving mints a new version.</p>
                </details>
              </>
            ) : (
              <p className="studio-sub">Select a definition to inspect it.</p>
            )}
          </aside>
        ) : (
          <button type="button" className="studio-library-rail"
            aria-expanded={false} aria-label="Expand inspector"
            onClick={() => { if (focus) toggleFocus(); setInspectorOpen(true); }}>
            <span aria-hidden="true">‹</span>
            <span className="studio-library-rail-label">Inspector</span>
          </button>
        )}
      </div>

      <ConfirmDialog
        open={confirm !== null}
        title={confirm ? `${confirm.enabled ? "Disable" : "Enable"} ${confirm.name} v${confirm.version}?` : ""}
        description={confirm ? (
          confirm.enabled
            ? `Disabling stops ${confirm.id} v${confirm.version} from starting on its trigger (${confirm.triggerEventType}). Runs already in flight are not cancelled. If a newer version has been saved since you loaded this page, the engine will refuse and ask you to refresh.`
            : `Enabling lets a matching ${confirm.triggerEventType} event start ${confirm.id} v${confirm.version}. If a newer version has been saved since you loaded this page, the engine will refuse and ask you to refresh.`
        ) : ""}
        confirmLabel={confirm?.enabled ? "Disable workflow" : "Enable workflow"}
        danger={confirm?.enabled ?? false}
        loading={busy}
        onConfirm={() => void applyToggle()}
        onCancel={() => setConfirm(null)}
      />
    </div>
  );
}

/* ---------------- Versions ---------------- */

function StudioVersions({ data }: { data: StudioData }) {
  const initial = useMemo(() => {
    try {
      return new URLSearchParams(window.location.hash.split("?")[1] ?? "").get("definition") ?? "";
    } catch {
      return "";
    }
  }, []);
  const [selected, setSelected] = useState(initial || data.definitions[0]?.id || "");
  const [versions, setVersions] = useState<WorkflowDefinitionVersion[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [nonce, setNonce] = useState(0);
  const [stateFilter, setStateFilter] = useState<"all" | "enabled" | "disabled">("all");
  const [selectedVersion, setSelectedVersion] = useState<number | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState(true);
  const [focus, setFocus] = useState(() => {
    try { return localStorage.getItem("studio-versions-focus") === "1"; } catch { return false; }
  });
  const [confirmLoad, setConfirmLoad] = useState<WorkflowDefinitionVersion | null>(null);
  // Safe detail for the selected version: trigger + step keys/types
  // only. Params, condition, inputs/variables/outputs and secret
  // references are never rendered here.
  const [detail, setDetail] = useState<WorkflowDefinition | null>(null);
  const [detailError, setDetailError] = useState<string | null>(null);

  const toggleFocus = () => setFocus((f) => {
    try { localStorage.setItem("studio-versions-focus", f ? "0" : "1"); } catch { /* session only */ }
    return !f;
  });
  // Focus collapses only the inspector; the history ledger, filter
  // and selection stay exactly as the user left them.
  const inspectorShown = inspectorOpen && !focus;

  useEffect(() => {
    if (!selected) return;
    let cancelled = false;
    setLoading(true);
    setError(null);
    setVersions(null);
    void getApi()
      .getWorkflowDefinition(selected)
      .then((res) => {
        if (cancelled) return;
        setLoading(false);
        if (!res.ok) { setError(res.error.message); return; }
        const list = [...(res.data.versions ?? [])].sort((a, b) => b.version - a.version);
        setVersions(list);
        setSelectedVersion((prev) =>
          prev !== null && list.some((v) => v.version === prev) ? prev : (list[0]?.version ?? null));
      })
      .catch((e: unknown) => {
        if (!cancelled) {
          setLoading(false);
          setError(e instanceof Error ? e.message : "versions unavailable");
        }
      });
    return () => { cancelled = true; };
  }, [selected, nonce]);

  useEffect(() => {
    if (!selected || selectedVersion === null) { setDetail(null); return; }
    let cancelled = false;
    setDetail(null);
    setDetailError(null);
    void getApi()
      .getWorkflowDefinition(selected, selectedVersion)
      .then((res) => {
        if (cancelled) return;
        if (!res.ok) setDetailError(res.error.message);
        else setDetail(res.data);
      })
      .catch((e: unknown) => {
        if (!cancelled) setDetailError(e instanceof Error ? e.message : "version detail unavailable");
      });
    return () => { cancelled = true; };
  }, [selected, selectedVersion]);

  // Escape closes the inspector (confirm dialog Escape wins first).
  useEffect(() => {
    if (!inspectorShown || confirmLoad) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setInspectorOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [inspectorShown, confirmLoad]);

  const current = data.definitions.find((d) => d.id === selected);
  const latest = versions?.[0] ?? null;
  const rows = (versions ?? []).filter((v) =>
    stateFilter === "all" ? true : stateFilter === "enabled" ? v.enabled : !v.enabled);
  const inspected = (versions ?? []).find((v) => v.version === selectedVersion) ?? null;
  const isLatest = (v: WorkflowDefinitionVersion) => latest !== null && v.version === latest.version;

  return (
    <div className={`studio-view studio--versions${focus ? " studio--versions-focus" : ""}`}>
      <div className="studio-versions-head">
        <div className="studio-versions-title">
          <strong>Workflow Versions</strong>
          <span className="studio-versions-crumb">
            Immutable history · loading an old version opens a Builder draft, saving mints a new version
          </span>
        </div>
        <div className="studio-versions-actions">
          <Button variant="ghost" aria-pressed={inspectorShown}
            onClick={() => { if (focus) toggleFocus(); setInspectorOpen((o) => !o); }}>
            Inspector
          </Button>
          <Button variant="ghost" aria-pressed={focus} onClick={toggleFocus}>
            {focus ? "Exit focus" : "Focus"}
          </Button>
          <Button variant="ghost" onClick={() => setNonce((n) => n + 1)}>Refresh</Button>
          <Button variant="ghost" onClick={() => navigate("/app/studio/library")}>Library</Button>
        </div>
      </div>

      {data.definitions.length === 0 ? (
        <EmptyState title="No definitions yet" description="Versions appear after the first save in the Builder." />
      ) : (
        <>
          <div className="studio-versions-toolbar">
            <select
              className="studio-select"
              value={selected}
              onChange={(e) => { setSelected(e.target.value); setSelectedVersion(null); }}
              aria-label="Definition"
            >
              {data.definitions.map((d) => (
                <option key={d.id} value={d.id}>{d.name} ({d.id}) · latest v{d.version}</option>
              ))}
            </select>
            <select className="studio-select" value={stateFilter}
              onChange={(e) => setStateFilter(e.target.value as typeof stateFilter)}
              aria-label="Filter by stored state">
              <option value="all">All stored states</option>
              <option value="enabled">Stored enabled</option>
              <option value="disabled">Stored disabled</option>
            </select>
            <span className="studio-sub" aria-live="polite">
              {versions === null
                ? "History not loaded"
                : `${rows.length} of ${versions.length} versions${latest ? ` · latest v${latest.version}` : ""}`}
            </span>
            {current ? (
              <Badge tone={current.enabled ? "ok" : "muted"}>
                Latest {current.enabled ? "enabled" : "disabled"} · trigger {current.triggerEventType}
              </Badge>
            ) : null}
          </div>
          <p className="studio-sub">
            Stored state is the flag saved on each version row. Only the latest version can start
            on its trigger — an older version stored as enabled does not run.
          </p>

          <div className={`studio-versions-layout${inspectorShown ? "" : " inspector-collapsed"}`}>
            <section className="studio-versions-ledger" aria-label="Version history ledger">
              {loading ? <LoadingState label="Loading versions…" /> : null}
              {error ? (
                <ErrorState title="Could not load versions" description={error}
                  onRetry={() => setNonce((n) => n + 1)} />
              ) : null}
              {!loading && !error && versions !== null && versions.length === 0 ? (
                <EmptyState title="No version history returned"
                  description="The engine returned no versions for this definition — that is not the same as a load failure." />
              ) : null}
              {!loading && !error && versions !== null && versions.length > 0 && rows.length === 0 ? (
                <EmptyState title="No versions match"
                  description="Try a different stored-state filter." />
              ) : null}
              {!loading && rows.length > 0 ? (
                <div className="table-scroll">
                  <table className="data-table">
                    <thead>
                      <tr>
                        <th>Version</th><th>Schema</th><th>Stored state</th>
                        <th>Created</th><th>By</th><th />
                      </tr>
                    </thead>
                    <tbody>
                      {rows.map((v) => (
                        <tr key={v.version} data-selected={selectedVersion === v.version}
                          aria-selected={selectedVersion === v.version}
                          onClick={() => setSelectedVersion(v.version)}>
                          <td>
                            <button type="button" className="link-button"
                              onClick={() => setSelectedVersion(v.version)}>
                              v{v.version}
                            </button>
                            {isLatest(v) ? <div className="studio-sub">latest</div> : null}
                          </td>
                          <td>v{v.schemaVersion}</td>
                          <td>
                            <Badge tone={v.enabled ? "ok" : "muted"}>
                              {v.enabled ? "Stored enabled" : "Stored disabled"}
                            </Badge>
                          </td>
                          <td>{formatDateTime(v.createdAt)}</td>
                          <td>{v.createdBy}</td>
                          <td>
                            <Button variant="ghost" onClick={(e) => {
                              e.stopPropagation();
                              setSelectedVersion(v.version);
                              setConfirmLoad(v);
                            }}>
                              Load in Builder…
                            </Button>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              ) : null}
            </section>

            {inspectorShown ? (
              <aside className="studio-versions-inspector" aria-label="Version inspector">
                {inspected ? (
                  <>
                    <div className="studio-versions-inspector-head">
                      <strong>{current?.name ?? selected} v{inspected.version}</strong>
                      <Badge tone={inspected.enabled ? "ok" : "muted"}>
                        {inspected.enabled ? "Stored enabled" : "Stored disabled"}
                      </Badge>
                    </div>
                    <details className="studio-versions-fold" open>
                      <summary>Details</summary>
                      <dl className="studio-kv">
                        <dt>Definition</dt><dd><code>{selected}</code></dd>
                        <dt>Version</dt>
                        <dd>v{inspected.version}{isLatest(inspected) ? " · latest" : ` · superseded by v${latest?.version}`}</dd>
                        <dt>Schema</dt><dd>v{inspected.schemaVersion}</dd>
                        <dt>Created</dt><dd>{formatDateTime(inspected.createdAt)}</dd>
                        <dt>By</dt><dd>{inspected.createdBy}</dd>
                      </dl>
                      <p className="studio-sub">
                        {isLatest(inspected)
                          ? inspected.enabled
                            ? "This is the latest version and it is enabled: a matching trigger event can start it."
                            : "This is the latest version and it is disabled: it never starts until enabled."
                          : "Historical version: it cannot start, whatever its stored state. Loading it only opens a Builder draft."}
                      </p>
                    </details>
                    <details className="studio-versions-fold" open>
                      <summary>Structure (safe summary)</summary>
                      {detailError ? (
                        <p className="studio-sub" role="alert">
                          Version detail unavailable: {detailError}. Ledger metadata above is still real.
                        </p>
                      ) : detail === null ? (
                        <p className="studio-sub">Loading version detail…</p>
                      ) : (
                        <>
                          <dl className="studio-kv">
                            <dt>Trigger</dt><dd><code>{detail.triggerEventType}</code></dd>
                            <dt>Steps</dt>
                            <dd>
                              {countSteps(detail.steps)}
                              {detail.compensation.length
                                ? ` + ${countSteps(detail.compensation)} compensation` : ""}
                            </dd>
                            {detail.format ? (<><dt>Format</dt><dd>{detail.format}</dd></>) : null}
                            {detail.catalogueVersion !== undefined ? (
                              <><dt>Catalogue</dt><dd>v{detail.catalogueVersion}</dd></>
                            ) : null}
                          </dl>
                          {detail.steps.length > 0 ? (
                            <ul className="studio-versions-steps">
                              {detail.steps.map((s) => (
                                <li key={s.key}><code>{s.key}</code> · {s.type}</li>
                              ))}
                            </ul>
                          ) : (
                            <p className="studio-sub">No steps in this version.</p>
                          )}
                          <p className="studio-sub">
                            Step parameters, conditions and secret references are not shown here —
                            open it in the Builder to inspect them.
                          </p>
                        </>
                      )}
                    </details>
                    <details className="studio-versions-fold" open>
                      <summary>Actions</summary>
                      <div className="studio-versions-inspector-actions">
                        <Button onClick={() => setConfirmLoad(inspected)}>
                          Load v{inspected.version} in Builder…
                        </Button>
                        <Button variant="ghost" onClick={() => navigate("/app/studio/library")}>
                          Back to Library
                        </Button>
                      </div>
                      <p className="studio-sub">
                        Loading never changes history, the latest version, or its enabled state.
                      </p>
                    </details>
                  </>
                ) : (
                  <p className="studio-sub">Select a version to inspect it.</p>
                )}
              </aside>
            ) : (
              <button type="button" className="studio-versions-rail"
                aria-expanded={false} aria-label="Expand inspector"
                onClick={() => { if (focus) toggleFocus(); setInspectorOpen(true); }}>
                <span aria-hidden="true">‹</span>
                <span className="studio-versions-rail-label">Inspector</span>
              </button>
            )}
          </div>
        </>
      )}

      <ConfirmDialog
        open={confirmLoad !== null}
        title={confirmLoad ? `Load ${current?.name ?? selected} v${confirmLoad.version} in Builder?` : ""}
        description={confirmLoad ? (
          `v${confirmLoad.version} opens as an editable Builder draft, replacing any unsaved Builder draft. ` +
          `History is not changed and nothing is enabled or published. ` +
          (latest && confirmLoad.version !== latest.version
            ? `Saving mints a new version on top of the latest (v${latest.version}) — it does not restore v${confirmLoad.version} as latest.`
            : `Saving mints a new version on top of this one.`)
        ) : ""}
        confirmLabel="Load in Builder"
        danger={false}
        onConfirm={() => {
          if (!confirmLoad) return;
          const v = confirmLoad.version;
          setConfirmLoad(null);
          navigate(builderLink({ definition: selected, version: String(v) }));
        }}
        onCancel={() => setConfirmLoad(null)}
      />
    </div>
  );
}

/* ---------------- Triggers ---------------- */

function StudioTriggers({ data, reload }: { data: StudioData; reload: () => Promise<void> }) {
  const [query, setQuery] = useState("");
  const [supportFilter, setSupportFilter] = useState<"all" | "supported" | "unsupported" | "unknown">("all");
  const [boundFilter, setBoundFilter] = useState<"all" | "bound" | "unbound">("all");
  const [selected, setSelected] = useState<string | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState(true);
  const [focus, setFocus] = useState(() => {
    try { return localStorage.getItem("studio-triggers-focus") === "1"; } catch { return false; }
  });
  const toggleFocus = () => setFocus((f) => {
    try { localStorage.setItem("studio-triggers-focus", f ? "0" : "1"); } catch { /* session only */ }
    return !f;
  });
  // Focus collapses only the inspector; ledger, search, filters and
  // selection stay exactly as the user left them.
  const inspectorShown = inspectorOpen && !focus;

  useEffect(() => {
    if (!inspectorShown) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setInspectorOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [inspectorShown]);

  // Ledger rows are the union of three real sources, never invented:
  // definition trigger event types (bound), catalogue trigger kinds,
  // and registered event-schema types. Support is only known where
  // the catalogue declares it; anything else is honestly Unknown.
  const rows = useMemo(() => {
    const map = new Map<string, {
      type: string;
      bound: WorkflowDefinition[];
      catalogue: { supported: boolean; description?: string; note?: string } | null;
      schemas: EventSchemaEntry[];
    }>();
    const row = (type: string) => {
      let r = map.get(type);
      if (!r) { r = { type, bound: [], catalogue: null, schemas: [] }; map.set(type, r); }
      return r;
    };
    for (const d of data.definitions) if (d.triggerEventType) row(d.triggerEventType).bound.push(d);
    for (const t of data.catalogue?.triggerTypes ?? []) row(t.type).catalogue = t;
    for (const sc of data.schemas) row(sc.eventType).schemas.push(sc);
    return [...map.values()].sort((a, b) => a.type.localeCompare(b.type));
  }, [data.definitions, data.catalogue, data.schemas]);

  const supportOf = (r: (typeof rows)[number]) =>
    r.catalogue === null ? "unknown" : r.catalogue.supported ? "supported" : "unsupported";
  const q = query.trim().toLowerCase();
  const visible = rows.filter((r) =>
    (supportFilter === "all" || supportOf(r) === supportFilter) &&
    (boundFilter === "all" || (boundFilter === "bound") === (r.bound.length > 0)) &&
    (!q || `${r.type} ${r.catalogue?.description ?? ""} ${r.bound.map((d) => `${d.id} ${d.name}`).join(" ")}`.toLowerCase().includes(q)));
  const inspected = rows.find((r) => r.type === selected) ?? visible[0] ?? null;
  const defsUnknown = data.definitionsError !== null;
  const catalogueUnknown = data.catalogue === null || data.catalogueStale;
  const schemasUnknown = data.schemasError !== null;

  return (
    <div className={`studio-view studio--triggers${focus ? " studio--triggers-focus" : ""}`}>
      <div className="studio-triggers-head">
        <div className="studio-triggers-title">
          <strong>Triggers</strong>
          <span className="studio-triggers-crumb">
            Event types, bound definitions and registered schemas · read-only, no test fire here
          </span>
        </div>
        <div className="studio-triggers-actions">
          <Button variant="ghost" aria-pressed={inspectorShown}
            onClick={() => { if (focus) toggleFocus(); setInspectorOpen((o) => !o); }}>
            Inspector
          </Button>
          <Button variant="ghost" aria-pressed={focus} onClick={toggleFocus}>
            {focus ? "Exit focus" : "Focus"}
          </Button>
          <Button variant="ghost" onClick={() => void reload()}>Refresh</Button>
          <Button variant="ghost" onClick={() => navigate("/app/studio/library")}>Library</Button>
        </div>
      </div>

      {catalogueUnknown ? (
        <p className="studio-sub" role="alert">
          Catalogue unavailable: {data.catalogueError ?? "unknown error"}. Trigger-kind support is
          unknown below — bound definitions and schemas are still real.
        </p>
      ) : null}
      {defsUnknown ? (
        <p className="studio-sub" role="alert">
          Definitions unavailable: {data.definitionsError}. Bound definitions are unknown, not none.
        </p>
      ) : null}
      {schemasUnknown ? (
        <p className="studio-sub" role="alert">
          Event schemas unavailable: {data.schemasError}. Schema registration is unknown, not absent.
        </p>
      ) : null}

      <div className="studio-triggers-toolbar">
        <input className="studio-search" placeholder="Search trigger, definition…" value={query}
          onChange={(e) => setQuery(e.target.value)} aria-label="Search triggers" />
        <select className="studio-select" value={supportFilter}
          onChange={(e) => setSupportFilter(e.target.value as typeof supportFilter)}
          aria-label="Filter by support">
          <option value="all">All support states</option>
          <option value="supported">Supported</option>
          <option value="unsupported">Not supported</option>
          <option value="unknown">Support unknown</option>
        </select>
        <select className="studio-select" value={boundFilter}
          onChange={(e) => setBoundFilter(e.target.value as typeof boundFilter)}
          aria-label="Filter by bound definitions">
          <option value="all">Bound and unbound</option>
          <option value="bound">Has bound definitions</option>
          <option value="unbound">No bound definitions</option>
        </select>
        <span className="studio-sub" aria-live="polite">{visible.length} of {rows.length} trigger types</span>
      </div>
      <p className="studio-sub">
        A trigger starts only enabled definitions whose condition matches; conditions are evaluated
        by the engine and are not shown here. There is no test-fire on this page — firing a real
        event can start real runs.
      </p>

      <div className={`studio-triggers-layout${inspectorShown ? "" : " inspector-collapsed"}`}>
        <section className="studio-triggers-ledger" aria-label="Trigger ledger">
          {rows.length === 0 ? (
            <EmptyState title="No trigger types returned"
              description="No bound definitions, catalogue kinds or schemas were returned. If a source failed above, this is unknown — not proof nothing exists." />
          ) : visible.length === 0 ? (
            <EmptyState title="No triggers match" description="Try a different search or filter." />
          ) : (
            <div className="table-scroll">
              <table className="data-table">
                <thead>
                  <tr><th>Trigger event type</th><th>Support</th><th>Bound definitions</th><th>Schema</th></tr>
                </thead>
                <tbody>
                  {visible.map((r) => {
                    const support = supportOf(r);
                    const enabledBound = r.bound.filter((d) => d.enabled).length;
                    return (
                      <tr key={r.type} data-selected={inspected?.type === r.type}
                        aria-selected={inspected?.type === r.type}
                        onClick={() => setSelected(r.type)}>
                        <td>
                          <button type="button" className="link-button"
                            onClick={() => setSelected(r.type)}>
                            <code>{r.type}</code>
                          </button>
                          {r.catalogue?.description ? <div className="studio-sub">{r.catalogue.description}</div> : null}
                        </td>
                        <td>
                          <Badge tone={support === "supported" ? "ok" : support === "unsupported" ? "warning" : "muted"}>
                            {support === "supported" ? "Supported" : support === "unsupported" ? "Not supported" : "Unknown"}
                          </Badge>
                          {r.catalogue?.note ? <div className="studio-sub">{r.catalogue.note}</div> : null}
                        </td>
                        <td>
                          {defsUnknown ? "Unknown" : r.bound.length === 0 ? "none" :
                            `${r.bound.length} bound · ${enabledBound} enabled`}
                        </td>
                        <td>
                          {schemasUnknown ? "Unknown" : r.schemas.length === 0 ? "none registered" :
                            r.schemas.map((sc) => `v${sc.version ?? "?"}`).join(", ")}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </section>

        {inspectorShown ? (
          <aside className="studio-triggers-inspector" aria-label="Trigger inspector">
            {inspected ? (
              <>
                <div className="studio-triggers-inspector-head">
                  <strong><code>{inspected.type}</code></strong>
                  <Badge tone={supportOf(inspected) === "supported" ? "ok" : supportOf(inspected) === "unsupported" ? "warning" : "muted"}>
                    {supportOf(inspected) === "supported" ? "Supported" : supportOf(inspected) === "unsupported" ? "Not supported" : "Support unknown"}
                  </Badge>
                </div>
                <details className="studio-triggers-fold" open>
                  <summary>Bound definitions</summary>
                  {defsUnknown ? (
                    <p className="studio-sub" role="alert">Definitions unavailable — bindings unknown, not none.</p>
                  ) : inspected.bound.length === 0 ? (
                    <p className="studio-sub">No definition is bound to this trigger type.</p>
                  ) : (
                    <ul className="studio-triggers-bound">
                      {inspected.bound.map((d) => (
                        <li key={d.id}>
                          <button type="button" className="link-button"
                            onClick={() => navigate(builderLink({ definition: d.id }))}>
                            {d.name}
                          </button>{" "}
                          <span className="studio-sub">
                            <code>{d.id}</code> · v{d.version} · {d.enabled ? "enabled" : "disabled"}
                          </span>
                          <div className="studio-sub">
                            {d.enabled
                              ? "Enabled: a matching event whose condition passes can start it."
                              : "Disabled: it never starts until enabled in the Library."}
                          </div>
                        </li>
                      ))}
                    </ul>
                  )}
                </details>
                <details className="studio-triggers-fold" open>
                  <summary>Event schema</summary>
                  {schemasUnknown ? (
                    <p className="studio-sub" role="alert">Schemas unavailable — registration unknown, not absent.</p>
                  ) : inspected.schemas.length === 0 ? (
                    <p className="studio-sub">
                      No registered schema returned for this type — its payload shape is unknown here,
                      not guaranteed empty.
                    </p>
                  ) : (
                    <ul className="studio-triggers-bound">
                      {inspected.schemas.map((sc) => (
                        <li key={sc.schemaId}>
                          <code>{sc.schemaId}</code>
                          <span className="studio-sub">
                            {sc.version !== null ? ` · v${sc.version}` : " · version unknown"}
                            {sc.compatibility ? ` · ${sc.compatibility}` : " · compatibility unknown"}
                          </span>
                        </li>
                      ))}
                    </ul>
                  )}
                </details>
                <details className="studio-triggers-fold" open>
                  <summary>Catalogue</summary>
                  {inspected.catalogue ? (
                    <dl className="studio-kv">
                      <dt>Kind</dt><dd><code>{inspected.type}</code></dd>
                      <dt>Support</dt><dd>{inspected.catalogue.supported ? "Supported" : "Not supported"}</dd>
                      {inspected.catalogue.description ? (<><dt>About</dt><dd>{inspected.catalogue.description}</dd></>) : null}
                      {inspected.catalogue.note ? (<><dt>Note</dt><dd>{inspected.catalogue.note}</dd></>) : null}
                      {data.catalogue ? (<><dt>Catalogue</dt><dd>v{data.catalogue.catalogueVersion}</dd></>) : null}
                    </dl>
                  ) : (
                    <p className="studio-sub">
                      {catalogueUnknown
                        ? "Catalogue unavailable — whether the engine declares this kind is unknown."
                        : "Not a catalogue trigger kind. Definitions can still bind this event type; the engine matches registered events, and support for this exact type is not declared here."}
                    </p>
                  )}
                  <p className="studio-sub">No test fire: this page never emits an event or starts a run.</p>
                </details>
              </>
            ) : (
              <p className="studio-sub">Select a trigger to inspect it.</p>
            )}
          </aside>
        ) : (
          <button type="button" className="studio-triggers-rail"
            aria-expanded={false} aria-label="Expand inspector"
            onClick={() => { if (focus) toggleFocus(); setInspectorOpen(true); }}>
            <span aria-hidden="true">‹</span>
            <span className="studio-triggers-rail-label">Inspector</span>
          </button>
        )}
      </div>
    </div>
  );
}

/* ---------------- Templates ---------------- */

const TEMPLATE_STATUS_LABEL: Record<TemplateCatalogueStatus, string> = {
  supported: "Supported",
  unsupported: "Unsupported",
  unknown: "Unknown",
  control: "Control",
  never: "NEVER",
};

function StudioTemplates({ data, canManage, reload }: {
  data: StudioData;
  canManage: boolean;
  reload: () => Promise<void>;
}) {
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<string | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState(true);
  const [confirmLoad, setConfirmLoad] = useState(false);
  const [focus, setFocus] = useState(() => {
    try { return localStorage.getItem("studio-templates-focus") === "1"; } catch { return false; }
  });
  const toggleFocus = () => setFocus((f) => {
    try { localStorage.setItem("studio-templates-focus", f ? "0" : "1"); } catch { /* session only */ }
    return !f;
  });
  // Focus collapses only the preview inspector; list, search and
  // selection stay exactly as the user left them.
  const inspectorShown = inspectorOpen && !focus;

  useEffect(() => {
    if (!inspectorShown) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setInspectorOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [inspectorShown]);

  const catalogueUnknown = data.catalogue === null || data.catalogueStale;
  const defsUnknown = data.definitionsError !== null;

  // Each template is previewed exactly as the Builder would load
  // it: same starter draft, catalogue check per step type, and the
  // fresh draft id it would get against the loaded definitions.
  const rows = useMemo(() => STUDIO_TEMPLATES.map((t) => {
    const made = t.make();
    const types: string[] = [];
    const collect = (steps: typeof made.steps) =>
      walkSteps(steps, (loc) => { if (!types.includes(loc.step.type)) types.push(loc.step.type); });
    collect(made.steps);
    collect(made.compensation);
    const checks = templateCatalogueCheck(types, data.catalogue);
    const existing = defsUnknown ? null : data.definitions.find((d) => d.id === made.id) ?? null;
    const freshId = defsUnknown
      ? null
      : freshTemplateDraftId(made.id, data.definitions.map((d) => d.id));
    const triggerCheck = catalogueUnknown
      ? { label: "Unknown", note: "catalogue not loaded — trigger support unknown" }
      : (() => {
          const declared = data.catalogue?.triggerTypes.find((x) => x.type === made.triggerEventType);
          if (!declared) return { label: "Not declared", note: "not a catalogue trigger kind; definitions can still bind this event type" };
          return declared.supported
            ? { label: "Supported", note: declared.description ?? "declared trigger kind" }
            : { label: "Not supported", note: declared.note ?? "declared but not supported" };
        })();
    const loadBlock = templateLoadBlockReason(checks, !catalogueUnknown);
    return { t, made, checks, existing, freshId, triggerCheck, loadBlock };
  }), [data.catalogue, data.definitions, catalogueUnknown, defsUnknown]);

  const q = query.trim().toLowerCase();
  const visible = rows.filter((r) =>
    !q || `${r.t.name} ${r.t.desc} ${r.made.id} ${r.made.triggerEventType} ${r.checks.map((c) => c.type).join(" ")}`
      .toLowerCase().includes(q));
  const inspected = rows.find((r) => r.t.key === selected) ?? visible[0] ?? null;

  const checkSummary = (checks: typeof rows[number]["checks"]) => {
    if (catalogueUnknown) return "Unknown — catalogue unavailable";
    const bad = checks.filter((c) => c.status === "unsupported" || c.status === "never").length;
    const unknown = checks.filter((c) => c.status === "unknown").length;
    const ok = checks.length - bad - unknown;
    return [
      `${ok} checked`,
      bad ? `${bad} unsupported` : null,
      unknown ? `${unknown} unknown` : null,
    ].filter(Boolean).join(" · ");
  };

  const previewSteps = (steps: typeof rows[number]["made"]["steps"]) => {
    const out: { path: string; depth: number; key: string; type: string; branch: string | null }[] = [];
    walkSteps(steps, (loc) => out.push({
      path: loc.path, depth: loc.depth, key: loc.step.key,
      type: loc.step.type, branch: loc.branchLabel,
    }));
    return out;
  };

  return (
    <div className={`studio-view studio--templates${focus ? " studio--templates-focus" : ""}`}>
      <div className="studio-templates-head">
        <div className="studio-templates-title">
          <strong>Workflow Templates</strong>
          <span className="studio-templates-crumb">
            Starter drafts from real catalogue actions · load puts an unsaved draft in the Builder
          </span>
        </div>
        <div className="studio-templates-actions">
          <Button variant="ghost" aria-pressed={inspectorShown}
            onClick={() => { if (focus) toggleFocus(); setInspectorOpen((o) => !o); }}>
            Preview
          </Button>
          <Button variant="ghost" aria-pressed={focus} onClick={toggleFocus}>
            {focus ? "Exit focus" : "Focus"}
          </Button>
          <Button variant="ghost" onClick={() => void reload()}>Refresh</Button>
          <Button variant="ghost" onClick={() => navigate("/app/studio/library")}>Library</Button>
        </div>
      </div>

      {catalogueUnknown ? (
        <p className="studio-sub" role="alert">
          Catalogue unavailable: {data.catalogueError ?? "unknown error"}. Whether each template's
          actions are supported is unknown below — not assumed supported, and loading is
          refused until the catalogue loads (fail-closed).
        </p>
      ) : null}
      {defsUnknown ? (
        <p className="studio-sub" role="alert">
          Definitions unavailable: {data.definitionsError}. Which draft ids already exist is
          unknown here, so no fresh id is promised in the preview — the Builder chooses one
          against the definitions it loads, and saving never overwrites an existing definition.
        </p>
      ) : null}
      {!canManage ? (
        <p className="studio-sub">
          Read-only: saving a template needs workflow:manage. You can still load, inspect and simulate.
        </p>
      ) : null}

      <div className="studio-templates-toolbar">
        <input className="studio-search" placeholder="Search template, trigger, action…" value={query}
          onChange={(e) => setQuery(e.target.value)} aria-label="Search templates" />
        <span className="studio-sub" aria-live="polite">{visible.length} of {rows.length} templates</span>
      </div>
      <p className="studio-sub">
        Loading a template creates nothing in the engine. It opens in the Builder as a fresh,
        unsaved draft id that never overwrites an existing definition; the engine re-validates at save.
      </p>

      <div className={`studio-templates-layout${inspectorShown ? "" : " inspector-collapsed"}`}>
        <section className="studio-templates-ledger" aria-label="Template list">
          {visible.length === 0 ? (
            <EmptyState title="No templates match" description="Try a different search." />
          ) : (
            <div className="table-scroll">
              <table className="data-table">
                <thead>
                  <tr><th>Template</th><th>Catalogue check</th><th>Fresh draft id</th></tr>
                </thead>
                <tbody>
                  {visible.map((r) => (
                    <tr key={r.t.key} data-selected={inspected?.t.key === r.t.key}
                      aria-selected={inspected?.t.key === r.t.key}
                      onClick={() => setSelected(r.t.key)}>
                      <td>
                        <button type="button" className="link-button"
                          onClick={() => setSelected(r.t.key)}>
                          {r.t.name}
                        </button>
                        <div className="studio-sub">{r.t.desc}</div>
                        <div className="studio-sub">
                          <code>{r.made.triggerEventType}</code> · {countSteps(r.made.steps)} steps
                          {r.made.compensation.length
                            ? ` + ${countSteps(r.made.compensation)} compensation` : ""}
                        </div>
                      </td>
                      <td>
                        <Badge tone={catalogueUnknown || r.checks.some((c) => c.status === "unknown")
                          ? "muted"
                          : r.checks.some((c) => c.status === "unsupported" || c.status === "never")
                            ? "warning" : "ok"}>
                          {checkSummary(r.checks)}
                        </Badge>
                      </td>
                      <td>
                        {r.freshId
                          ? <code>{r.freshId}</code>
                          : <span className="studio-sub">chosen at load — existing ids unknown</span>}
                        {r.existing
                          ? <div className="studio-sub">base id exists (v{r.existing.version}) — untouched</div>
                          : null}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>

        {inspectorShown ? (
          <aside className="studio-templates-inspector" aria-label="Template preview">
            {inspected ? (
              <>
                <div className="studio-templates-inspector-head">
                  <strong>{inspected.t.name}</strong>
                  <Badge tone={catalogueUnknown ? "muted" : "info"}>
                    {catalogueUnknown ? "Catalogue unknown" : `Catalogue v${data.catalogue?.catalogueVersion}`}
                  </Badge>
                </div>
                <p className="studio-sub">{inspected.t.desc}</p>

                <details className="studio-templates-fold" open>
                  <summary>Preview</summary>
                  <dl className="studio-kv">
                    <dt>Trigger</dt>
                    <dd>
                      <code>{inspected.made.triggerEventType}</code>{" "}
                      <Badge tone={inspected.triggerCheck.label === "Supported" ? "ok"
                        : inspected.triggerCheck.label === "Not supported" ? "warning" : "muted"}>
                        {inspected.triggerCheck.label}
                      </Badge>
                      <div className="studio-sub">{inspected.triggerCheck.note}</div>
                    </dd>
                    <dt>Steps</dt>
                    <dd>
                      {countSteps(inspected.made.steps)}
                      {inspected.made.compensation.length
                        ? ` + ${countSteps(inspected.made.compensation)} compensation` : ""}
                    </dd>
                  </dl>
                  <ol className="studio-templates-steps">
                    {previewSteps(inspected.made.steps).map((s) => (
                      <li key={`main-${s.path}`} style={{ marginLeft: s.depth * 16 }}>
                        <code>{s.key}</code>{" "}
                        <span className="studio-sub">
                          {s.type}{s.branch ? ` · ${s.branch}` : ""}
                        </span>
                      </li>
                    ))}
                    {previewSteps(inspected.made.compensation).map((s) => (
                      <li key={`comp-${s.path}`} style={{ marginLeft: s.depth * 16 }}>
                        <code>{s.key}</code>{" "}
                        <span className="studio-sub">{s.type} · compensation</span>
                      </li>
                    ))}
                  </ol>
                  <p className="studio-sub">
                    Preview only — step parameters are edited in the Builder, and nothing runs here.
                  </p>
                </details>

                <details className="studio-templates-fold" open>
                  <summary>Catalogue check</summary>
                  {catalogueUnknown ? (
                    <p className="studio-sub" role="alert">
                      Catalogue unavailable — support for every action below is unknown, not supported.
                    </p>
                  ) : null}
                  <ul className="studio-templates-checks">
                    {inspected.checks.map((c) => (
                      <li key={c.type}>
                        <code>{c.type}</code>{" "}
                        <Badge tone={c.status === "supported" || c.status === "control" ? "ok"
                          : c.status === "unknown" ? "muted" : "warning"}>
                          {TEMPLATE_STATUS_LABEL[c.status]}
                        </Badge>
                        <div className="studio-sub">{c.note}</div>
                      </li>
                    ))}
                  </ul>
                </details>

                <details className="studio-templates-fold" open>
                  <summary>Draft id &amp; load</summary>
                  <dl className="studio-kv">
                    <dt>Template base id</dt><dd><code>{inspected.made.id}</code></dd>
                    <dt>Fresh draft id</dt>
                    <dd>
                      {inspected.freshId
                        ? <code>{inspected.freshId}</code>
                        : "chosen in the Builder at load — existing ids are unknown here"}
                    </dd>
                  </dl>
                  <p className="studio-sub">
                    {inspected.existing
                      ? `"${inspected.made.id}" already exists at v${inspected.existing.version}. ` +
                        `Loading never overwrites it: the draft gets the fresh id above, and saving ` +
                        `creates a new definition (create refuses an id taken in the meantime).`
                      : "Loading opens a new unsaved draft; saving creates a new definition and never " +
                        "overwrites an existing one. The fresh id is re-checked against loaded " +
                        "definitions at load time."}
                  </p>
                  {inspected.loadBlock ? (
                    <p className="studio-sub" role="alert">{inspected.loadBlock}</p>
                  ) : null}
                  <div className="studio-templates-inspector-actions">
                    <Button variant="primary" disabled={inspected.loadBlock !== null}
                      onClick={() => setConfirmLoad(true)}>
                      Load in Builder
                    </Button>
                  </div>
                </details>
              </>
            ) : (
              <p className="studio-sub">Select a template to preview it.</p>
            )}
          </aside>
        ) : (
          <button type="button" className="studio-templates-rail"
            aria-expanded={false} aria-label="Expand preview"
            onClick={() => { if (focus) toggleFocus(); setInspectorOpen(true); }}>
            <span aria-hidden="true">‹</span>
            <span className="studio-templates-rail-label">Preview</span>
          </button>
        )}
      </div>

      <ConfirmDialog
        open={confirmLoad && inspected !== null && inspected.loadBlock === null}
        title={inspected ? `Load "${inspected.t.name}" in Builder?` : ""}
        description={inspected ? (
          `It opens as a fresh unsaved draft` +
          (inspected.freshId ? ` ("${inspected.freshId}")` : "") +
          `, replacing any unsaved Builder draft. Nothing is created, enabled or run until you ` +
          `save, and saving never overwrites an existing definition` +
          (inspected.existing
            ? ` — "${inspected.made.id}" v${inspected.existing.version} stays untouched.`
            : ".")
        ) : ""}
        confirmLabel="Load in Builder"
        danger={false}
        onConfirm={() => {
          if (!inspected || inspected.loadBlock !== null) return;
          const key = inspected.t.key;
          setConfirmLoad(false);
          navigate(builderLink({ template: key }));
        }}
        onCancel={() => setConfirmLoad(false)}
      />
    </div>
  );
}

/* ---------------- Action Catalogue ---------------- */

type CatalogueRow =
  | { kind: "action"; key: string; action: WorkflowCatalogAction }
  | { kind: "control"; key: string; control: WorkflowCatalogControlStep }
  | { kind: "never"; key: string; never: WorkflowCatalogNeverEntry };

function StudioCatalogue({ data, reload }: {
  data: StudioData;
  reload: () => Promise<void>;
}) {
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState<"all" | CatalogueRow["kind"]>("all");
  const [category, setCategory] = useState("all");
  const [governance, setGovernance] = useState<
    "all" | "supported" | "unsupported" | "never" | "lacking" | "delegation"
  >("all");
  const [selected, setSelected] = useState<string | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState(true);
  const [focus, setFocus] = useState(() => {
    try { return localStorage.getItem("studio-catalogue-focus") === "1"; } catch { return false; }
  });
  const toggleFocus = () => setFocus((f) => {
    try { localStorage.setItem("studio-catalogue-focus", f ? "0" : "1"); } catch { /* session only */ }
    return !f;
  });
  // Focus collapses only the inspector; ledger, search, filters and
  // selection stay exactly as the user left them.
  const inspectorShown = inspectorOpen && !focus;
  const catalogue = data.catalogue;

  useEffect(() => {
    if (!inspectorShown) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setInspectorOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [inspectorShown]);

  const lackingOf = (a: WorkflowCatalogAction) =>
    isDesignPreview ? [] : a.requiredPermissions.filter((p) => !hasPermission(p));

  // One ledger over the three real catalogue lists — actions,
  // control steps and the NEVER list. Nothing is merged or
  // reclassified: a NEVER entry is never shown as an action, and
  // a control step carries no invented permissions or schemas.
  const rows = useMemo<CatalogueRow[]>(() => {
    if (!catalogue) return [];
    return [
      ...catalogue.actions.map((action): CatalogueRow =>
        ({ kind: "action", key: `action:${action.type}`, action })),
      ...catalogue.controlSteps.map((control): CatalogueRow =>
        ({ kind: "control", key: `control:${control.type}`, control })),
      ...catalogue.neverList.map((never): CatalogueRow =>
        ({ kind: "never", key: `never:${never.type}`, never })),
    ];
  }, [catalogue]);

  const categories = catalogue
    ? [...new Set(catalogue.actions.map((a) => a.category))].sort()
    : [];
  const q = query.trim().toLowerCase();
  const rowText = (r: CatalogueRow) =>
    r.kind === "action"
      ? `${r.action.type} ${r.action.displayName} ${r.action.description} ${r.action.category} ${r.action.requiredPermissions.join(" ")}`
      : r.kind === "control"
        ? `${r.control.type} ${r.control.displayName} ${r.control.description}`
        : `${r.never.type} ${r.never.reason}`;
  const visible = rows.filter((r) => {
    if (kind !== "all" && r.kind !== kind) return false;
    if (category !== "all" && (r.kind !== "action" || r.action.category !== category)) return false;
    if (governance === "supported" && !(r.kind === "action" && r.action.supported)) return false;
    if (governance === "unsupported" && !(r.kind === "action" && !r.action.supported)) return false;
    if (governance === "never" && r.kind !== "never") return false;
    if (governance === "lacking" && !(r.kind === "action" && lackingOf(r.action).length > 0)) return false;
    if (governance === "delegation" && !(r.kind === "action" && r.action.requiresDelegation)) return false;
    return !q || rowText(r).toLowerCase().includes(q);
  });
  const inspected = rows.find((r) => r.key === selected) ?? visible[0] ?? null;

  const head = (
    <div className="studio-catalogue-head">
      <div className="studio-catalogue-title">
        <strong>Action Catalogue</strong>
        <span className="studio-catalogue-crumb">
          {catalogue
            ? `Catalogue v${catalogue.catalogueVersion} · format ${catalogue.format} · engine-owned, read-only here`
            : "Engine-owned catalogue · read-only here"}
        </span>
      </div>
      <div className="studio-catalogue-actions">
        <Button variant="ghost" aria-pressed={inspectorShown}
          onClick={() => { if (focus) toggleFocus(); setInspectorOpen((o) => !o); }}>
          Inspector
        </Button>
        <Button variant="ghost" aria-pressed={focus} onClick={toggleFocus}>
          {focus ? "Exit focus" : "Focus"}
        </Button>
        <Button variant="ghost" onClick={() => void reload()}>Refresh</Button>
        <Button variant="ghost" onClick={() => navigate("/app/studio")}>Open Builder</Button>
      </div>
    </div>
  );

  if (!catalogue) {
    return (
      <div className={`studio-view studio--catalogue${focus ? " studio--catalogue-focus" : ""}`}>
        {head}
        <p className="studio-sub" role="alert">
          Catalogue unavailable: {data.catalogueError ?? "unknown error"}. Which actions exist,
          which are supported and what is on the NEVER list is unknown here — not an empty
          catalogue, and nothing below is assumed supported. The engine remains authoritative
          at save and dispatch; refresh to retry.
        </p>
        <EmptyState title="Catalogue unavailable"
          description="workflow.catalog.get did not return. This is an unavailable state, not proof the catalogue is empty." />
      </div>
    );
  }

  const kindBadge = (r: CatalogueRow) =>
    r.kind === "action" ? (
      <Badge tone={r.action.supported ? "ok" : "warning"}>
        {r.action.supported ? "Supported" : "Unsupported"}
      </Badge>
    ) : r.kind === "control" ? (
      <Badge tone="info">Control step</Badge>
    ) : (
      <Badge tone="danger">NEVER</Badge>
    );

  return (
    <div className={`studio-view studio--catalogue${focus ? " studio--catalogue-focus" : ""}`}>
      {head}
      {data.catalogueStale ? (
        <p className="studio-sub" role="alert">
          Stale snapshot: refresh failed{data.catalogueError ? `: ${data.catalogueError}` : ""}.
          Showing the last catalogue that loaded (v{catalogue.catalogueVersion}) for viewing
          only — it may no longer match the engine. Refresh to retry.
        </p>
      ) : null}
      <p className="studio-sub">
        One catalogue drives the Builder palette, property forms and validation. Unsupported
        actions refuse at dispatch; NEVER entries are locked with reasons and refused at save
        and dispatch. This page changes nothing — governance is engine-owned.
        {isDesignPreview
          ? " Design preview: your role's permissions are not evaluated here, so no action is shown as held or lacking."
          : ""}
      </p>

      <div className="studio-catalogue-toolbar">
        <input className="studio-search" placeholder="Search action, type, permission, reason…"
          value={query} onChange={(e) => setQuery(e.target.value)}
          aria-label="Search catalogue" />
        <select className="studio-select" value={kind}
          onChange={(e) => setKind(e.target.value as typeof kind)} aria-label="Filter by kind">
          <option value="all">Actions + control + NEVER</option>
          <option value="action">Actions only</option>
          <option value="control">Control steps only</option>
          <option value="never">NEVER list only</option>
        </select>
        <select className="studio-select" value={category}
          onChange={(e) => setCategory(e.target.value)} aria-label="Filter by category">
          <option value="all">All categories</option>
          {categories.map((c) => <option key={c} value={c}>{c}</option>)}
        </select>
        <select className="studio-select" value={governance}
          onChange={(e) => setGovernance(e.target.value as typeof governance)}
          aria-label="Filter by governance">
          <option value="all">All governance states</option>
          <option value="supported">Supported actions</option>
          <option value="unsupported">Unsupported actions</option>
          <option value="never">NEVER entries</option>
          <option value="lacking">Your role lacks permission</option>
          <option value="delegation">Requires delegation</option>
        </select>
        <span className="studio-sub" aria-live="polite">
          {visible.length} of {rows.length} entries · {catalogue.actions.length} actions ·{" "}
          {catalogue.controlSteps.length} control · {catalogue.neverList.length} NEVER
        </span>
      </div>

      <div className={`studio-catalogue-layout${inspectorShown ? "" : " inspector-collapsed"}`}>
        <section className="studio-catalogue-ledger" aria-label="Catalogue ledger">
          {rows.length === 0 ? (
            <EmptyState title="Catalogue returned no entries"
              description="The catalogue loaded but reported no actions, control steps or NEVER entries. That is what the engine returned — support for any action is unknown here, not assumed." />
          ) : visible.length === 0 ? (
            <EmptyState title="No entries match"
              description="Try a different search or filter. Hidden entries still exist in the loaded catalogue." />
          ) : (
            <div className="table-scroll">
              <table className="data-table">
                <thead>
                  <tr><th>Entry</th><th>Kind</th><th>Governance</th></tr>
                </thead>
                <tbody>
                  {visible.map((r) => {
                    const name = r.kind === "action" ? r.action.displayName
                      : r.kind === "control" ? r.control.displayName : r.never.type;
                    const type = r.kind === "action" ? r.action.type
                      : r.kind === "control" ? r.control.type : r.never.type;
                    const lacking = r.kind === "action" ? lackingOf(r.action) : [];
                    return (
                      <tr key={r.key} data-selected={inspected?.key === r.key}
                        aria-selected={inspected?.key === r.key}
                        onClick={() => setSelected(r.key)}>
                        <td>
                          <button type="button" className="link-button"
                            onClick={() => setSelected(r.key)}>
                            {name}
                          </button>
                          <div className="studio-sub"><code>{type}</code>
                            {r.kind === "action" ? ` · ${r.action.category} · v${r.action.version}` : ""}
                          </div>
                          <div className="studio-sub">
                            {r.kind === "action" ? r.action.description
                              : r.kind === "control" ? r.control.description : r.never.reason}
                          </div>
                        </td>
                        <td>{kindBadge(r)}</td>
                        <td>
                          {r.kind === "action" ? (
                            <>
                              <div className="studio-sub">
                                {r.action.requiredPermissions.length
                                  ? r.action.requiredPermissions.join(", ")
                                  : "no permission declared"}
                              </div>
                              {lacking.length
                                ? <div className="studio-sub">your role lacks {lacking.join(", ")}</div>
                                : null}
                              {r.action.requiresDelegation
                                ? <div className="studio-sub">requires delegation</div> : null}
                              {r.action.supportNote
                                ? <div className="studio-sub">{r.action.supportNote}</div> : null}
                            </>
                          ) : r.kind === "control" ? (
                            <span className="studio-sub">engine control flow, not a catalogue action</span>
                          ) : (
                            <span className="studio-sub">refused at save and dispatch</span>
                          )}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </section>

        {inspectorShown ? (
          <aside className="studio-catalogue-inspector" aria-label="Catalogue inspector">
            {inspected ? (
              <>
                <div className="studio-catalogue-inspector-head">
                  <strong>
                    {inspected.kind === "action" ? inspected.action.displayName
                      : inspected.kind === "control" ? inspected.control.displayName
                        : inspected.never.type}
                  </strong>
                  {kindBadge(inspected)}
                </div>

                <details className="studio-catalogue-fold" open>
                  <summary>Governance</summary>
                  {inspected.kind === "action" ? (
                    <dl className="studio-kv">
                      <dt>Type</dt><dd><code>{inspected.action.type}</code></dd>
                      <dt>Category</dt><dd>{inspected.action.category}</dd>
                      <dt>Version</dt>
                      <dd>
                        {inspected.action.version}
                        {inspected.action.versions.length > 1
                          ? ` · also ${inspected.action.versions.filter((v) => v !== inspected.action.version).join(", ")}`
                          : ""}
                      </dd>
                      <dt>Support</dt>
                      <dd>
                        {inspected.action.supported
                          ? "Supported"
                          : "Unsupported — refuses at dispatch"}
                        {inspected.action.supportNote ? ` · ${inspected.action.supportNote}` : ""}
                      </dd>
                      <dt>Permissions</dt>
                      <dd>
                        {inspected.action.requiredPermissions.length
                          ? inspected.action.requiredPermissions.join(", ")
                          : "none declared in the catalogue"}
                        {isDesignPreview
                          ? <div className="studio-sub">Design preview — whether your role holds these is not evaluated here.</div>
                          : lackingOf(inspected.action).length
                            ? <div className="studio-sub">Your role lacks {lackingOf(inspected.action).join(", ")} — shown greyed in the Builder palette.</div>
                            : inspected.action.requiredPermissions.length
                              ? <div className="studio-sub">Your role holds the declared permissions; the engine still re-checks at save and dispatch.</div>
                              : null}
                      </dd>
                      <dt>Delegation</dt>
                      <dd>
                        {inspected.action.requiresDelegation
                          ? "Requires a recorded delegation, re-validated at dispatch and failing closed without one."
                          : "No delegation required by the catalogue."}
                      </dd>
                      <dt>Simulation</dt>
                      <dd>
                        {inspected.action.simulation.supported ? "Supported" : "Not supported"}
                        {inspected.action.simulation.note ? ` — ${inspected.action.simulation.note}` : ""}
                      </dd>
                      {inspected.action.description
                        ? (<><dt>About</dt><dd>{inspected.action.description}</dd></>) : null}
                    </dl>
                  ) : inspected.kind === "control" ? (
                    <>
                      <dl className="studio-kv">
                        <dt>Type</dt><dd><code>{inspected.control.type}</code></dd>
                        <dt>Kind</dt><dd>Control step</dd>
                        <dt>About</dt><dd>{inspected.control.description}</dd>
                      </dl>
                      <p className="studio-sub">
                        Control steps are engine flow, not catalogue actions: the catalogue
                        declares no permissions, version or schemas for them here, so none
                        are shown or assumed.
                      </p>
                    </>
                  ) : (
                    <>
                      <dl className="studio-kv">
                        <dt>Type</dt><dd><code>{inspected.never.type}</code></dd>
                        <dt>Kind</dt><dd>NEVER — locked</dd>
                        <dt>Reason</dt><dd>{inspected.never.reason}</dd>
                      </dl>
                      <p className="studio-sub">
                        A workflow can never do this: it is refused at save and at dispatch,
                        and shown locked with this reason in the Builder. There is no
                        permission or delegation that unlocks it here.
                      </p>
                    </>
                  )}
                </details>

                <details className="studio-catalogue-fold">
                  <summary>Schemas</summary>
                  {inspected.kind === "action" ? (
                    <>
                      <p className="studio-sub">
                        Declared input/output schemas drive the Builder property forms and
                        typed step-I/O validation; the engine re-validates at save and dispatch.
                      </p>
                      {(["inputSchema", "outputSchema"] as const).map((which) => {
                        const schema = inspected.action[which] as Record<string, unknown> | null;
                        const props = (schema?.properties ?? {}) as Record<string, Record<string, unknown>>;
                        const required = new Set((schema?.required as string[] | undefined) ?? []);
                        const names = Object.keys(props);
                        return (
                          <div key={which}>
                            <strong>{which === "inputSchema" ? "Inputs" : "Outputs"}</strong>
                            {names.length === 0 ? (
                              <p className="studio-sub">No properties declared in the {which === "inputSchema" ? "input" : "output"} schema.</p>
                            ) : (
                              <table className="data-table"><thead><tr><th>Field</th><th>Type</th><th>Required</th><th>Description</th></tr></thead>
                              <tbody>{names.map((name) => (
                                <tr key={name}><td><code>{name}</code></td>
                                <td>{Array.isArray(props[name].enum) ? `enum: ${(props[name].enum as unknown[]).map(String).join(" | ")}` : String(props[name].type ?? "—")}</td>
                                <td>{required.has(name) ? "required" : "optional"}</td>
                                <td>{typeof props[name].description === "string" ? props[name].description : "—"}</td></tr>
                              ))}</tbody></table>
                            )}
                          </div>
                        );
                      })}
                      <details className="studio-catalogue-fold">
                        <summary>Raw schema JSON</summary>
                        <pre className="studio-json">{JSON.stringify(
                          { inputSchema: inspected.action.inputSchema, outputSchema: inspected.action.outputSchema },
                          null, 2)}</pre>
                      </details>
                    </>
                  ) : (
                    <p className="studio-sub">
                      No input/output schema is declared for{" "}
                      {inspected.kind === "never" ? "a NEVER entry" : "a control step"} in the
                      catalogue — its shape is not assumed here.
                    </p>
                  )}
                </details>

                <details className="studio-catalogue-fold">
                  <summary>Catalogue &amp; relay</summary>
                  <dl className="studio-kv">
                    <dt>Catalogue</dt>
                    <dd>v{catalogue.catalogueVersion} · format {catalogue.format}</dd>
                    <dt>Trigger types</dt>
                    <dd>
                      {catalogue.triggerTypes.length} declared ·{" "}
                      {catalogue.triggerTypes.filter((t) => t.supported).length} supported
                    </dd>
                    <dt>Expression operators</dt>
                    <dd>
                      {catalogue.expressionOperators.length
                        ? catalogue.expressionOperators.map((o) => `${o.symbol} (${o.name})`).join(" · ")
                        : "none reported by the catalogue"}
                    </dd>
                  </dl>
                  <p className="studio-sub">Relay capabilities reported by the catalogue:</p>
                  {catalogue.relayCapabilities.length ? (
                    <div className="studio-chip-row">
                      {catalogue.relayCapabilities.map((c) => (
                        <span key={c} className="studio-perm">{c}</span>
                      ))}
                    </div>
                  ) : (
                    <p className="studio-sub">
                      No relay capabilities reported — that is what the catalogue returned,
                      not proof no relay exists.
                    </p>
                  )}
                  <p className="studio-sub">
                    Relay capabilities are catalogue-level: this page does not map a
                    capability to the selected entry, and presence here is not proof a
                    relay is connected or will accept a job — dispatch decides.
                  </p>
                  {catalogue.notes.length ? (
                    <ul className="studio-catalogue-notes">
                      {catalogue.notes.map((n) => <li key={n}>{n}</li>)}
                    </ul>
                  ) : (
                    <p className="studio-sub">No catalogue notes returned.</p>
                  )}
                </details>
              </>
            ) : (
              <p className="studio-sub">Select an entry to inspect its governance.</p>
            )}
          </aside>
        ) : (
          <button type="button" className="studio-catalogue-rail"
            aria-expanded={false} aria-label="Expand inspector"
            onClick={() => { if (focus) toggleFocus(); setInspectorOpen(true); }}>
            <span aria-hidden="true">‹</span>
            <span className="studio-catalogue-rail-label">Inspector</span>
          </button>
        )}
      </div>
    </div>
  );
}
