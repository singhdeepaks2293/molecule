import { useCallback, useEffect, useMemo, useState } from "react";
import { Badge, Button, Card, PageHeader } from "../components/primitives";
import { EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { navigate } from "../lib/router";
import { formatDateTime } from "../lib/itsm";
import { PERM_WORKFLOW_MANAGE, PERM_WORKFLOW_READ, instanceStatusLabel } from "../lib/step14";
import { STUDIO_TEMPLATES, countSteps } from "../lib/studio";
import type { EventSchemaEntry } from "../lib/step5";
import type {
  WorkflowCatalog,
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
  catalogue: WorkflowCatalog | null;
  catalogueError: string | null;
  instances: WorkflowInstance[];
  schemas: EventSchemaEntry[];
}

const builderLink = (params: Record<string, string>) =>
  `/app/studio?${new URLSearchParams(params).toString()}`;

function useStudioData(canRead: boolean) {
  const [data, setData] = useState<StudioData | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const [defs, cat, inst, schemas] = await Promise.all([
      getApi().listWorkflowDefinitions(),
      getApi().getWorkflowCatalog(),
      getApi().listWorkflowInstances({ limit: 100 }),
      getApi().listEventSchemas().catch(() => null),
    ]);
    setLoading(false);
    if (!defs.ok) {
      setError(defs.error.message);
      return;
    }
    setData({
      definitions: defs.data,
      catalogue: cat.ok ? cat.data : null,
      catalogueError: cat.ok ? null : cat.error.message,
      instances: inst.ok ? inst.data : [],
      schemas: schemas && schemas.ok ? schemas.data : [],
    });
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
  if (error || !data) {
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
      return <StudioHome data={data} />;
    case "library":
      return <StudioLibrary data={data} canManage={canManage} reload={load} setData={setData} />;
    case "versions":
      return <StudioVersions data={data} />;
    case "triggers":
      return <StudioTriggers data={data} />;
    case "templates":
      return <StudioTemplates data={data} canManage={canManage} />;
    case "catalogue":
      return <StudioCatalogue data={data} />;
  }
}

/* ---------------- Home + onboarding checklist ---------------- */

function StudioHome({ data }: { data: StudioData }) {
  const enabled = data.definitions.filter((d) => d.enabled);
  const waiting = data.instances.filter((i) => i.status === "waiting");
  const recentRuns = [...data.instances]
    .sort((a, b) => b.createdAt.localeCompare(a.createdAt))
    .slice(0, 5);
  const recentDefs = [...data.definitions]
    .sort((a, b) => b.createdAt.localeCompare(a.createdAt))
    .slice(0, 5);

  // Onboarding state is derived from real engine data only — a step
  // is done when the data proves it, never from a local checkbox.
  const checklist: Array<{ label: string; done: boolean; hint: string; path: string }> = [
    {
      label: "Action catalogue loaded",
      done: data.catalogue !== null,
      hint: data.catalogue
        ? `Catalogue v${data.catalogue.catalogueVersion} · ${data.catalogue.actions.length} actions`
        : `Unavailable: ${data.catalogueError ?? "not loaded"}`,
      path: "/app/studio/catalogue",
    },
    {
      label: "First workflow definition saved",
      done: data.definitions.length > 0,
      hint: data.definitions.length
        ? `${data.definitions.length} definition(s) in the library`
        : "Start from a template or a blank Builder draft",
      path: data.definitions.length ? "/app/studio/library" : "/app/studio/templates",
    },
    {
      label: "A workflow published (enabled)",
      done: enabled.length > 0,
      hint: enabled.length
        ? `${enabled.length} enabled — triggers can start them`
        : "Publish = save a version and enable it in the Builder",
      path: "/app/studio/library",
    },
    {
      label: "First run started",
      done: data.instances.length > 0,
      hint: data.instances.length
        ? `${data.instances.length} run(s) recorded`
        : "Runs start from triggers or manually in Runs",
      path: "/app/studio/runs",
    },
    {
      label: "Approvals queue clear",
      done: waiting.length === 0,
      hint: waiting.length
        ? `${waiting.length} run(s) waiting for a human signal`
        : "No runs are waiting on a human decision",
      path: "/app/studio/approvals",
    },
  ];
  const doneCount = checklist.filter((c) => c.done).length;

  return (
    <div className="studio-view">
      <PageHeader
        title="Studio Home"
        description="Governed network automation: versioned workflows, human approvals, and a catalogue the engine owns. Simulation is local; execution is always the engine's."
        actions={
          <>
            <Button onClick={() => navigate("/app/studio")}>Open Builder</Button>
            <Button variant="ghost" onClick={() => navigate("/app/studio/templates")}>
              Start from a template
            </Button>
          </>
        }
      />
      <div className="studio-stat-grid" role="list" aria-label="Studio summary">
        {[
          ["Definitions", data.definitions.length, `${enabled.length} enabled`],
          ["Runs (latest 100)", data.instances.length, `${waiting.length} waiting`],
          [
            "Catalogue actions",
            data.catalogue ? data.catalogue.actions.length : "—",
            data.catalogue ? `catalogue v${data.catalogue.catalogueVersion}` : "unavailable",
          ],
          [
            "Trigger types",
            data.catalogue ? data.catalogue.triggerTypes.length : "—",
            `${data.schemas.length} event schema(s) registered`,
          ],
        ].map(([label, value, sub]) => (
          <div key={String(label)} className="studio-stat" role="listitem">
            <span className="studio-stat-value">{value}</span>
            <span className="studio-stat-label">{label}</span>
            <span className="studio-sub">{sub}</span>
          </div>
        ))}
      </div>
      <div className="studio-view-grid">
        <Card title={`Getting started — ${doneCount} of ${checklist.length}`}>
          <ol className="studio-checklist">
            {checklist.map((item) => (
              <li key={item.label} data-done={item.done}>
                <span className="studio-check-mark" aria-hidden="true" />
                <div>
                  <button type="button" className="link-button" onClick={() => navigate(item.path)}>
                    {item.label}
                  </button>
                  <p className="studio-sub">{item.hint}</p>
                </div>
                <Badge tone={item.done ? "ok" : "muted"}>{item.done ? "Done" : "To do"}</Badge>
              </li>
            ))}
          </ol>
          <p className="studio-sub">
            Checklist state comes from live engine data (definitions, catalogue, runs) — it
            cannot be ticked by hand.
          </p>
        </Card>
        <Card title="Recent definitions">
          {recentDefs.length === 0 ? (
            <EmptyState
              title="No definitions yet"
              description="Save a workflow in the Builder or load a starter template — it appears here once the engine has a version."
            />
          ) : (
            <ul className="studio-plain-list">
              {recentDefs.map((d) => (
                <li key={d.id}>
                  <button
                    type="button"
                    className="link-button"
                    onClick={() => navigate(builderLink({ definition: d.id }))}
                  >
                    {d.name}
                  </button>{" "}
                  <code>{d.id}</code> · v{d.version} ·{" "}
                  <Badge tone={d.enabled ? "ok" : "muted"}>{d.enabled ? "Enabled" : "Disabled"}</Badge>
                  <div className="studio-sub">
                    trigger <code>{d.triggerEventType}</code> · {formatDateTime(d.createdAt)} · {d.createdBy}
                  </div>
                </li>
              ))}
            </ul>
          )}
        </Card>
        <Card title="Recent runs">
          {recentRuns.length === 0 ? (
            <EmptyState
              title="No runs yet"
              description="Runs appear when a trigger matches an enabled workflow or a run is started manually."
            />
          ) : (
            <ul className="studio-plain-list">
              {recentRuns.map((i) => (
                <li key={i.id}>
                  <button type="button" className="link-button" onClick={() => navigate("/app/studio/runs")}>
                    {i.definitionId} v{i.definitionVersion}
                  </button>{" "}
                  <Badge tone={i.status === "waiting" ? "warning" : i.status === "failed" ? "danger" : "info"}>
                    {instanceStatusLabel(i.status)}
                  </Badge>
                  <div className="studio-sub">
                    {formatDateTime(i.createdAt)} · started by {i.startedBy}
                    {i.currentStep ? ` · at ${i.currentStep}` : ""}
                  </div>
                </li>
              ))}
            </ul>
          )}
        </Card>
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
  const [busyId, setBusyId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const rows = data.definitions.filter((d) => {
    if (filter === "enabled" && !d.enabled) return false;
    if (filter === "disabled" && d.enabled) return false;
    const q = query.trim().toLowerCase();
    return !q || `${d.id} ${d.name} ${d.triggerEventType} ${d.createdBy}`.toLowerCase().includes(q);
  });

  const toggle = async (d: WorkflowDefinition) => {
    setBusyId(d.id);
    setActionError(null);
    const res = d.enabled
      ? await getApi().disableWorkflowDefinition(d.id)
      : await getApi().enableWorkflowDefinition(d.id);
    setBusyId(null);
    if (!res.ok) {
      setActionError(res.error.message);
      return;
    }
    setData((prev) =>
      prev
        ? {
            ...prev,
            definitions: prev.definitions.map((x) =>
              x.id === d.id ? { ...x, enabled: !d.enabled } : x,
            ),
          }
        : prev,
    );
  };

  return (
    <div className="studio-view">
      <PageHeader
        title="Workflow Library"
        description="Every definition the engine holds, latest version per id. Opening one loads it into the Builder draft; saving mints a new version — history is never mutated."
        actions={<Button onClick={() => navigate("/app/studio")}>New workflow</Button>}
      />
      <div className="studio-toolbar">
        <input
          className="studio-search"
          placeholder="Search id, name, trigger, author…"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          aria-label="Search definitions"
        />
        <select
          className="studio-select"
          value={filter}
          onChange={(e) => setFilter(e.target.value as typeof filter)}
          aria-label="Filter by state"
        >
          <option value="all">All states</option>
          <option value="enabled">Enabled</option>
          <option value="disabled">Disabled</option>
        </select>
        <Button variant="ghost" onClick={() => void reload()}>Refresh</Button>
      </div>
      {actionError ? <p className="studio-banner" role="alert">{actionError}</p> : null}
      {!canManage ? (
        <p className="studio-sub">Read-only: enable/disable needs workflow:manage (Admin).</p>
      ) : null}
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
                <th>State</th><th>Updated</th><th>By</th><th />
              </tr>
            </thead>
            <tbody>
              {rows.map((d) => (
                <tr key={d.id}>
                  <td>
                    <strong>{d.name}</strong>
                    <div className="studio-sub"><code>{d.id}</code></div>
                  </td>
                  <td>v{d.version}{d.format ? <div className="studio-sub">{d.format}</div> : null}</td>
                  <td><code>{d.triggerEventType}</code></td>
                  <td>{countSteps(d.steps)}{d.compensation.length ? ` + ${countSteps(d.compensation)} comp.` : ""}</td>
                  <td><Badge tone={d.enabled ? "ok" : "muted"}>{d.enabled ? "Enabled" : "Disabled"}</Badge></td>
                  <td>{formatDateTime(d.createdAt)}</td>
                  <td>{d.authoredBy ?? d.createdBy}</td>
                  <td>
                    <div className="studio-row-actions">
                      <Button variant="ghost" onClick={() => navigate(builderLink({ definition: d.id }))}>Open</Button>
                      <Button
                        variant="ghost"
                        onClick={() => navigate(`/app/studio/versions?definition=${encodeURIComponent(d.id)}`)}
                      >
                        Versions
                      </Button>
                      <Button
                        variant="ghost"
                        disabled={!canManage || busyId === d.id}
                        onClick={() => void toggle(d)}
                      >
                        {d.enabled ? "Disable" : "Enable"}
                      </Button>
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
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

  useEffect(() => {
    if (!selected) return;
    let cancelled = false;
    setLoading(true);
    setError(null);
    void getApi()
      .getWorkflowDefinition(selected)
      .then((res) => {
        if (cancelled) return;
        setLoading(false);
        if (!res.ok) setError(res.error.message);
        else setVersions(res.data.versions ?? []);
      })
      .catch((e: unknown) => {
        if (!cancelled) {
          setLoading(false);
          setError(e instanceof Error ? e.message : "versions unavailable");
        }
      });
    return () => {
      cancelled = true;
    };
  }, [selected]);

  const current = data.definitions.find((d) => d.id === selected);
  return (
    <div className="studio-view">
      <PageHeader
        title="Workflow Versions"
        description="Immutable version history per definition. Loading an old version puts it in the Builder draft; saving mints a new version on top."
      />
      {data.definitions.length === 0 ? (
        <EmptyState title="No definitions yet" description="Versions appear after the first save in the Builder." />
      ) : (
        <>
          <div className="studio-toolbar">
            <select
              className="studio-select"
              value={selected}
              onChange={(e) => setSelected(e.target.value)}
              aria-label="Definition"
            >
              {data.definitions.map((d) => (
                <option key={d.id} value={d.id}>{d.name} ({d.id}) · latest v{d.version}</option>
              ))}
            </select>
            {current ? (
              <Badge tone={current.enabled ? "ok" : "muted"}>
                {current.enabled ? "Enabled" : "Disabled"} · trigger {current.triggerEventType}
              </Badge>
            ) : null}
          </div>
          {loading ? <LoadingState label="Loading versions…" /> : null}
          {error ? <ErrorState title="Could not load versions" description={error} /> : null}
          {!loading && !error && versions !== null && versions.length === 0 ? (
            <EmptyState title="No version history returned" description="The engine returned no versions for this definition." />
          ) : null}
          {!loading && versions && versions.length > 0 ? (
            <div className="table-scroll">
              <table className="data-table">
                <thead>
                  <tr><th>Version</th><th>Schema</th><th>State</th><th>Created</th><th>By</th><th /></tr>
                </thead>
                <tbody>
                  {[...versions].sort((a, b) => b.version - a.version).map((v) => (
                    <tr key={v.version}>
                      <td>v{v.version}{current && v.version === current.version ? " (latest)" : ""}</td>
                      <td>v{v.schemaVersion}</td>
                      <td><Badge tone={v.enabled ? "ok" : "muted"}>{v.enabled ? "Enabled" : "Disabled"}</Badge></td>
                      <td>{formatDateTime(v.createdAt)}</td>
                      <td>{v.createdBy}</td>
                      <td>
                        <Button
                          variant="ghost"
                          onClick={() => navigate(builderLink({ definition: selected, version: String(v.version) }))}
                        >
                          Load in Builder
                        </Button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : null}
        </>
      )}
    </div>
  );
}

/* ---------------- Triggers ---------------- */

function StudioTriggers({ data }: { data: StudioData }) {
  const [query, setQuery] = useState("");
  const byTrigger = useMemo(() => {
    const map = new Map<string, WorkflowDefinition[]>();
    for (const d of data.definitions) {
      const list = map.get(d.triggerEventType) ?? [];
      list.push(d);
      map.set(d.triggerEventType, list);
    }
    return map;
  }, [data.definitions]);
  const q = query.trim().toLowerCase();
  const triggerTypes = (data.catalogue?.triggerTypes ?? []).filter(
    (t) => !q || `${t.type} ${t.description ?? ""}`.toLowerCase().includes(q),
  );
  const schemas = data.schemas.filter((s) => !q || s.eventType.toLowerCase().includes(q));

  return (
    <div className="studio-view">
      <PageHeader
        title="Triggers"
        description="Event types that can start a workflow, from the engine catalogue, with the definitions currently bound to each. A trigger only starts enabled definitions whose condition matches."
      />
      <div className="studio-toolbar">
        <input
          className="studio-search"
          placeholder="Search trigger or event type…"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          aria-label="Search triggers"
        />
      </div>
      {!data.catalogue ? (
        <ErrorState
          title="Catalogue unavailable"
          description={`Trigger types come from the engine catalogue, which could not be loaded: ${data.catalogueError ?? "unknown error"}. Bound definitions below are still real.`}
        />
      ) : triggerTypes.length === 0 ? (
        <EmptyState title="No trigger types match" description="Try a different search." />
      ) : (
        <div className="table-scroll">
          <table className="data-table">
            <thead>
              <tr><th>Trigger event type</th><th>Support</th><th>Description</th><th>Bound definitions</th></tr>
            </thead>
            <tbody>
              {triggerTypes.map((t) => {
                const bound = byTrigger.get(t.type) ?? [];
                return (
                  <tr key={t.type}>
                    <td><code>{t.type}</code></td>
                    <td>
                      <Badge tone={t.supported ? "ok" : "warning"}>
                        {t.supported ? "Supported" : "Not supported"}
                      </Badge>
                      {t.note ? <div className="studio-sub">{t.note}</div> : null}
                    </td>
                    <td>{t.description ?? "—"}</td>
                    <td>
                      {bound.length === 0 ? (
                        <span className="studio-sub">none</span>
                      ) : (
                        bound.map((d) => (
                          <div key={d.id}>
                            <button
                              type="button"
                              className="link-button"
                              onClick={() => navigate(builderLink({ definition: d.id }))}
                            >
                              {d.name}
                            </button>{" "}
                            v{d.version} {d.enabled ? "(enabled)" : "(disabled)"}
                          </div>
                        ))
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
      <Card title="Registered event schemas">
        {schemas.length === 0 ? (
          <p className="studio-sub">No event schemas registered (or none match the search).</p>
        ) : (
          <ul className="studio-plain-list">
            {schemas.map((s) => (
              <li key={s.schemaId}>
                <code>{s.eventType}</code>
                {s.version !== null ? ` · v${s.version}` : ""}
                {s.compatibility ? ` · ${s.compatibility}` : ""}
                <span className="studio-sub"> · {s.schemaId}</span>
              </li>
            ))}
          </ul>
        )}
      </Card>
    </div>
  );
}

/* ---------------- Templates ---------------- */

function StudioTemplates({ data, canManage }: { data: StudioData; canManage: boolean }) {
  return (
    <div className="studio-view">
      <PageHeader
        title="Workflow Templates"
        description="Starter drafts built from real catalogue actions. Loading one puts an unsaved draft in the Builder — nothing exists in the engine until you save, and the engine re-validates at save."
      />
      {!canManage ? (
        <p className="studio-sub">Read-only: saving a template needs workflow:manage (Admin). You can still load, inspect and simulate.</p>
      ) : null}
      <div className="studio-card-grid">
        {STUDIO_TEMPLATES.map((t) => {
          const made = t.make();
          const types = [...new Set(made.steps.flatMap(function walk(s): string[] {
            return [s.type, ...(s.then ?? []).flatMap(walk), ...(s.else ?? []).flatMap(walk), ...(s.body ?? []).flatMap(walk)];
          }))];
          const existing = data.definitions.find((d) => d.id === made.id);
          return (
            <Card key={t.key} title={t.name}>
              <p>{t.desc}</p>
              <dl className="studio-kv">
                <dt>Draft id</dt><dd><code>{made.id}</code>{existing ? ` (exists · v${existing.version})` : ""}</dd>
                <dt>Trigger</dt><dd><code>{made.triggerEventType}</code></dd>
                <dt>Steps</dt><dd>{countSteps(made.steps)}{made.compensation.length ? ` + ${countSteps(made.compensation)} compensation` : ""}</dd>
              </dl>
              <div className="studio-chip-row">
                {types.map((type) => {
                  const action = data.catalogue?.actions.find((a) => a.type === type);
                  const isControl = type.startsWith("control.");
                  return (
                    <span key={type} className="studio-perm" title={
                      isControl ? "control step" : action ? (action.supported ? action.displayName : action.supportNote ?? "unsupported") : "not in loaded catalogue"
                    }>
                      {type}{!isControl && action && !action.supported ? " · unsupported" : ""}
                      {!isControl && data.catalogue && !action ? " · unknown" : ""}
                    </span>
                  );
                })}
              </div>
              <Button onClick={() => navigate(builderLink({ template: t.key }))}>
                Load in Builder
              </Button>
            </Card>
          );
        })}
      </div>
    </div>
  );
}

/* ---------------- Action Catalogue ---------------- */

function StudioCatalogue({ data }: { data: StudioData }) {
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState("all");
  const [support, setSupport] = useState<"all" | "supported" | "unsupported">("all");
  const catalogue = data.catalogue;

  if (!catalogue) {
    return (
      <div className="studio-view">
        <PageHeader title="Action Catalogue" description="The engine-owned catalogue that drives the Builder palette, property forms and validation." />
        <ErrorState
          title="Catalogue unavailable"
          description={`workflow.catalog.get failed: ${data.catalogueError ?? "unknown error"}. This is an unavailable state, not an empty catalogue — the engine remains authoritative at save and dispatch.`}
        />
      </div>
    );
  }

  const categories = [...new Set(catalogue.actions.map((a) => a.category))].sort();
  const q = query.trim().toLowerCase();
  const actions = catalogue.actions.filter((a) => {
    if (category !== "all" && a.category !== category) return false;
    if (support === "supported" && !a.supported) return false;
    if (support === "unsupported" && a.supported) return false;
    return !q || `${a.type} ${a.displayName} ${a.description} ${a.category}`.toLowerCase().includes(q);
  });

  return (
    <div className="studio-view">
      <PageHeader
        title="Action Catalogue"
        description={`Catalogue v${catalogue.catalogueVersion} · format ${catalogue.format}. One catalogue drives palette, property forms and validation; NEVER actions are locked with reasons, unsupported actions refuse at dispatch.`}
        actions={<Button onClick={() => navigate("/app/studio")}>Open Builder</Button>}
      />
      {catalogue.notes.length ? (
        <Card title="Catalogue notes">
          <ul className="studio-plain-list">
            {catalogue.notes.map((n) => <li key={n}>{n}</li>)}
          </ul>
        </Card>
      ) : null}
      <div className="studio-toolbar">
        <input
          className="studio-search"
          placeholder="Search actions…"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          aria-label="Search actions"
        />
        <select className="studio-select" value={category} onChange={(e) => setCategory(e.target.value)} aria-label="Category">
          <option value="all">All categories</option>
          {categories.map((c) => <option key={c} value={c}>{c}</option>)}
        </select>
        <select
          className="studio-select"
          value={support}
          onChange={(e) => setSupport(e.target.value as typeof support)}
          aria-label="Support"
        >
          <option value="all">Supported + unsupported</option>
          <option value="supported">Supported only</option>
          <option value="unsupported">Unsupported only</option>
        </select>
        <span className="studio-sub">{actions.length} of {catalogue.actions.length} actions</span>
      </div>
      {actions.length === 0 ? (
        <EmptyState title="No actions match" description="Try a different search, category or support filter." />
      ) : (
        <div className="table-scroll">
          <table className="data-table">
            <thead>
              <tr><th>Action</th><th>Category</th><th>Version</th><th>Permissions</th><th>Support</th><th>Schemas</th></tr>
            </thead>
            <tbody>
              {actions.map((a) => {
                const lacking = a.requiredPermissions.filter((p) => !isDesignPreview && !hasPermission(p));
                return (
                  <tr key={a.type}>
                    <td>
                      <strong>{a.displayName}</strong>
                      <div className="studio-sub"><code>{a.type}</code></div>
                      {a.description ? <div className="studio-sub">{a.description}</div> : null}
                    </td>
                    <td>{a.category}</td>
                    <td>{a.version}{a.versions.length > 1 ? <div className="studio-sub">also {a.versions.filter((v) => v !== a.version).join(", ")}</div> : null}</td>
                    <td>
                      {a.requiredPermissions.length ? a.requiredPermissions.join(", ") : "—"}
                      {lacking.length ? <div className="studio-sub">your role lacks {lacking.join(", ")}</div> : null}
                      {a.requiresDelegation ? <div className="studio-sub">requires delegation</div> : null}
                    </td>
                    <td>
                      <Badge tone={a.supported ? "ok" : "warning"}>{a.supported ? "Supported" : "Unsupported"}</Badge>
                      {a.supportNote ? <div className="studio-sub">{a.supportNote}</div> : null}
                      <div className="studio-sub">simulation: {a.simulation.supported ? "supported" : "not supported"}{a.simulation.note ? ` — ${a.simulation.note}` : ""}</div>
                    </td>
                    <td>
                      <details>
                        <summary>Input / output</summary>
                        <pre className="studio-json">{JSON.stringify({ inputSchema: a.inputSchema, outputSchema: a.outputSchema }, null, 2)}</pre>
                      </details>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
      <div className="studio-view-grid">
        <Card title="Control steps">
          <ul className="studio-plain-list">
            {catalogue.controlSteps.map((c) => (
              <li key={c.type}><strong>{c.displayName}</strong> <code>{c.type}</code><div className="studio-sub">{c.description}</div></li>
            ))}
          </ul>
        </Card>
        <Card title="NEVER list">
          <p className="studio-sub">Refused at save and dispatch — a workflow can never do these.</p>
          <ul className="studio-plain-list">
            {catalogue.neverList.map((n) => (
              <li key={n.type}><code>{n.type}</code><div className="studio-sub">{n.reason}</div></li>
            ))}
          </ul>
        </Card>
        <Card title="Relay capabilities">
          {catalogue.relayCapabilities.length ? (
            <div className="studio-chip-row">
              {catalogue.relayCapabilities.map((c) => <span key={c} className="studio-perm">{c}</span>)}
            </div>
          ) : (
            <p className="studio-sub">No relay capabilities reported by the catalogue.</p>
          )}
          <p className="studio-sub">Expression operators: {catalogue.expressionOperators.map((o) => o.symbol).join(" · ") || "—"}</p>
        </Card>
      </div>
    </div>
  );
}
