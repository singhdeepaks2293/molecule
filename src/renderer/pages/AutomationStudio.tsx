import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { Badge, Button } from "../components/primitives";
import { ConfirmDialog, Dialog, EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { getApi, getCurrentSession, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import { navigate } from "../lib/router";
import { formatDateTime } from "../lib/itsm";
import {
  PERM_WORKFLOW_MANAGE,
  PERM_WORKFLOW_READ,
  PERM_WORKFLOW_SIGNAL,
  actionCapabilityNote,
  actionTypeLabel,
  instanceStatusLabel,
  isNeverActionType,
  neverListReason,
  stepStatusLabel,
  WORKFLOW_INSTANCE_STATUSES,
} from "../lib/step14";
import { newIdempotencyKey } from "../lib/step16";
import {
  STUDIO_TEMPLATES,
  childLists,
  clampPaneWidth,
  emptyHistory,
  historyRecord,
  historyRedo,
  historyUndo,
  minimapScale,
  cloneSteps,
  countSteps,
  findStep,
  freshTemplateDraftId,
  templateCatalogueCheck,
  templateLoadBlockReason,
  isAuthorableControlType,
  isControlType,
  layoutGraph,
  newStep,
  schemaFields,
  simulate,
  uniqueKey,
  validateDraft,
  walkSteps,
  type EditHistory,
  type SimTraceEntry,
  type StudioStep,
} from "../lib/studio";
import type {
  GenericApproval,
  WorkflowCatalog,
  WorkflowDefinition,
  WorkflowInstance,
  WorkflowInstanceDetail,
} from "../../shared/ipc";
import type { EventSchemaEntry } from "../lib/step5";
import "../styles/studio.css";

/**
 * Automation Studio — top-level workspace (Builder / Approvals /
 * Runs), rebuilt to the unified POC. One canonical draft drives the
 * visual canvas, step builder and definition JSON. The Rust engine
 * owns catalogue, validation, execution, approvals and audit; this
 * page only authors and observes through existing RPCs. Simulation
 * is local and honest: no RPC, device, ticket or audit record.
 */

export type StudioView = "builder" | "approvals" | "runs";
type EditorTab = "visual" | "steps" | "definition";

interface Draft {
  id: string;
  name: string;
  triggerEventType: string;
  conditionText: string;
  steps: StudioStep[];
  compensation: StudioStep[];
  isNew: boolean;
  version: number | null;
  // Latest version known when this draft was loaded. Saving an
  // existing definition must name it (expectedVersion) so the
  // engine refuses to mint on top of a version never reviewed —
  // distinct from `version`, which may be an older loaded version.
  currentVersion: number | null;
  enabled: boolean;
}

const emptyDraft = (): Draft => ({
  id: "",
  name: "Untitled workflow",
  triggerEventType: "",
  conditionText: "",
  steps: [],
  compensation: [],
  isNew: true,
  version: null,
  currentVersion: null,
  enabled: false,
});

/* Resizable palette/inspector columns. Widths + collapsed state
 * persist locally (authoring chrome only, never sent to engine). */
const PALETTE_DEFAULT = 240, PALETTE_MIN = 200, PALETTE_MAX = 440;
const INSPECTOR_DEFAULT = 300, INSPECTOR_MIN = 240, INSPECTOR_MAX = 520;
const PANES_KEY = "molecule.studio.panes.v1";
interface PanePrefs { paletteWidth: number; inspectorWidth: number; paletteCollapsed: boolean; inspectorCollapsed: boolean; }
function readPanePrefs(): PanePrefs {
  const dflt: PanePrefs = { paletteWidth: PALETTE_DEFAULT, inspectorWidth: INSPECTOR_DEFAULT, paletteCollapsed: false, inspectorCollapsed: false };
  try {
    const raw = window.localStorage.getItem(PANES_KEY);
    if (!raw) return dflt;
    const v = JSON.parse(raw) as Partial<PanePrefs>;
    return {
      paletteWidth: clampPaneWidth(Number(v.paletteWidth), PALETTE_MIN, PALETTE_MAX, PALETTE_DEFAULT),
      inspectorWidth: clampPaneWidth(Number(v.inspectorWidth), INSPECTOR_MIN, INSPECTOR_MAX, INSPECTOR_DEFAULT),
      paletteCollapsed: v.paletteCollapsed === true,
      inspectorCollapsed: v.inspectorCollapsed === true,
    };
  } catch { return dflt; }
}

/** True while the user is typing — global shortcuts must not steal
 *  keys (native text undo, Delete, "?"…) from form fields. */
function isTypingTarget(t: EventTarget | null): boolean {
  if (!(t instanceof HTMLElement)) return false;
  return t.isContentEditable || !!t.closest('input, textarea, select, [contenteditable="true"]');
}

function draftFromDefinition(def: WorkflowDefinition, currentVersion: number = def.version): Draft {
  return {
    id: def.id,
    name: def.name,
    triggerEventType: def.triggerEventType,
    conditionText: def.condition ? JSON.stringify(def.condition, null, 2) : "",
    steps: cloneSteps(def.steps),
    compensation: cloneSteps(def.compensation),
    isNew: false,
    version: def.version,
    currentVersion,
    enabled: def.enabled,
  };
}

function parseObject(text: string): { ok: true; value: Record<string, unknown> } | { ok: false; error: string } {
  const t = text.trim();
  if (!t) return { ok: true, value: {} };
  try {
    const v: unknown = JSON.parse(t);
    if (!v || typeof v !== "object" || Array.isArray(v)) return { ok: false, error: "must be a JSON object" };
    return { ok: true, value: v as Record<string, unknown> };
  } catch (e) {
    return { ok: false, error: e instanceof Error ? e.message : "invalid JSON" };
  }
}

export function AutomationStudioPage({ view }: { view: StudioView }) {
  const { notify } = useToast();
  const canRead = isDesignPreview || hasPermission(PERM_WORKFLOW_READ);
  const canManage = isDesignPreview || hasPermission(PERM_WORKFLOW_MANAGE);
  const canSignal = isDesignPreview || hasPermission(PERM_WORKFLOW_SIGNAL);

  const [definitions, setDefinitions] = useState<WorkflowDefinition[]>([]);
  const [catalogue, setCatalogue] = useState<WorkflowCatalog | null>(null);
  const [catalogueError, setCatalogueError] = useState<string | null>(null);
  // Template key awaiting dirty-draft confirmation (never load over
  // unsaved work silently).
  const [pendingTemplate, setPendingTemplate] = useState<string | null>(null);
  // Generic dirty-draft guard: EVERY path that replaces the draft
  // (open definition, new workflow, version load, deep link,
  // disable) funnels through requestReplace.
  const [pendingReplace, setPendingReplace] = useState<string | null>(null);
  const pendingReplaceRef = useRef<(() => void) | null>(null);
  const [catalogueStale, setCatalogueStale] = useState(false);
  const catalogueRef = useRef<WorkflowCatalog | null>(null);
  const [schemas, setSchemas] = useState<EventSchemaEntry[]>([]);
  const [instances, setInstances] = useState<WorkflowInstance[]>([]);
  const [approvals, setApprovals] = useState<GenericApproval[]>([]);
  const [approvalsError, setApprovalsError] = useState<string | null>(null);
  const [instancesError, setInstancesError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [draft, setDraft] = useState<Draft>(emptyDraft);
  // Dirty is derived against the last loaded/saved snapshot, so
  // undoing back to it reads clean again. null = never saved
  // (template draft), always dirty until first save.
  const [baseline, setBaseline] = useState<string | null>(() => JSON.stringify(emptyDraft()));
  const [history, setHistory] = useState<EditHistory<Draft>>(emptyHistory);
  const [showShortcuts, setShowShortcuts] = useState(false);
  const [initialPanes] = useState(readPanePrefs);
  const [paletteWidth, setPaletteWidth] = useState(initialPanes.paletteWidth);
  const [inspectorWidth, setInspectorWidth] = useState(initialPanes.inspectorWidth);
  const [paletteCollapsed, setPaletteCollapsed] = useState(initialPanes.paletteCollapsed);
  const [inspectorCollapsed, setInspectorCollapsed] = useState(initialPanes.inspectorCollapsed);
  const [focusMode, setFocusMode] = useState(() => { try { return window.localStorage.getItem("molecule-studio-focus") === "1"; } catch { return false; } });
  // Focus is a reversible overlay on the saved pane preferences, never
  // a rewrite of them: entering collapses both panes (including on
  // first load when focus was persisted), exiting restores exactly
  // the palette/inspector state the user had before.
  // <=1100px: panes are 48px rails; at most one opens, as an overlay
  // drawer, so two expanded panes never cover the canvas. Narrow
  // open state is session-only and never rewrites saved pane prefs.
  const [narrow, setNarrow] = useState(() => typeof window !== "undefined" && window.matchMedia("(max-width: 1100px)").matches);
  const [narrowOpen, setNarrowOpen] = useState<"palette" | "inspector" | null>(null);
  // Escape closes the narrow drawer and returns focus to whatever
  // opened it; a rail opener unmounts while its drawer is open, so
  // fall back to the remounted rail button.
  const drawerOpenerRef = useRef<HTMLElement | null>(null);
  const paletteRailRef = useRef<HTMLButtonElement | null>(null);
  const inspectorRailRef = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    const mq = window.matchMedia("(max-width: 1100px)");
    const onChange = () => { setNarrow(mq.matches); if (!mq.matches) setNarrowOpen(null); };
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, []);
  const paletteShown = !focusMode && (narrow ? narrowOpen === "palette" : !paletteCollapsed);
  const inspectorShown = !focusMode && (narrow ? narrowOpen === "inspector" : !inspectorCollapsed);
  const setFocus = (next: boolean) => { setFocusMode(next); if (next) setNarrowOpen(null); try { window.localStorage.setItem("molecule-studio-focus", next ? "1" : "0"); } catch { /* storage unavailable */ } };
  const toggleFocus = () => setFocus(!focusMode);
  const togglePalette = () => { if (narrow) { setFocus(false); if (narrowOpen !== "palette") drawerOpenerRef.current = document.activeElement instanceof HTMLElement ? document.activeElement : null; setNarrowOpen((o) => (o === "palette" ? null : "palette")); } else if (focusMode) { setFocus(false); setPaletteCollapsed(false); } else setPaletteCollapsed((c) => !c); };
  const toggleInspector = () => { if (narrow) { setFocus(false); if (narrowOpen !== "inspector") drawerOpenerRef.current = document.activeElement instanceof HTMLElement ? document.activeElement : null; setNarrowOpen((o) => (o === "inspector" ? null : "inspector")); } else if (focusMode) { setFocus(false); setInspectorCollapsed(false); } else setInspectorCollapsed((c) => !c); };
  const closeNarrowDrawer = () => {
    const was = narrowOpen;
    setNarrowOpen(null);
    requestAnimationFrame(() => {
      const opener = drawerOpenerRef.current;
      if (opener && document.contains(opener)) opener.focus();
      else (was === "palette" ? paletteRailRef : inspectorRailRef).current?.focus();
    });
  };
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [tab, setTab] = useState<EditorTab>("visual");
  const [zoom, setZoom] = useState(1);
  const [offsets, setOffsets] = useState<Record<string, { x: number; y: number }>>({});
  const [busy, setBusy] = useState(false);
  const [showJson, setShowJson] = useState(false);
  const [showVersions, setShowVersions] = useState(false);
  const [versions, setVersions] = useState<WorkflowDefinition["versions"]>(undefined);
  const [defJsonText, setDefJsonText] = useState("");
  const [simInput, setSimInput] = useState("{}");
  const [simTrace, setSimTrace] = useState<SimTraceEntry[] | null>(null);
  const [showSim, setShowSim] = useState(false);
  const [paletteSearch, setPaletteSearch] = useState("");
  const dragRef = useRef<{ key: string; dx: number; dy: number } | null>(null);
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const lastEditRef = useRef(0);

  // silent reload (post-mutation reconcile / Refresh) must not
  // unmount the page behind LoadingState and lose queue state;
  // it still awaits EVERY source, approvals included, so when it
  // resolves the queue really is reconciled — never fire-and-forget.
  const load = useCallback(async (silent = false) => {
    if (!silent) setLoading(true);
    setError(null);
    const settle = async <T,>(fn: () => Promise<{ ok: true; data: T } | { ok: false; error: { message: string } }>) => {
      try { return await fn(); }
      catch (e) { return { ok: false as const, error: { message: e instanceof Error ? e.message : "unavailable" } }; }
    };
    const [defs, cat, inst, appr, sch] = await Promise.all([
      settle(() => getApi().listWorkflowDefinitions()),
      settle(() => getApi().getWorkflowCatalog()),
      settle(() => getApi().listWorkflowInstances({ limit: 100 })),
      settle(() => getApi().listGenericApprovals({})),
      settle(() => getApi().listEventSchemas()),
    ]);
    setLoading(false);
    // Apply queue sources even if definitions fail: an Approvals
    // reconcile must not be held hostage by an unrelated source.
    if (inst.ok) { setInstances(inst.data); setInstancesError(null); } else setInstancesError(safeRunError(inst.error));
    if (sch.ok) setSchemas(sch.data);
    if (appr.ok) { setApprovals(appr.data); setApprovalsError(null); }
    else setApprovalsError(appr.error.message);
    if (!defs.ok) { if (!silent) setError(defs.error.message); return; }
    setDefinitions(defs.data);
    // Stale snapshot: a failed refresh keeps the last catalogue for
    // viewing, clearly marked stale; template loads stay refused
    // (fail-closed) until a fresh catalogue loads. First-load
    // failure has no snapshot: catalogue stays null/unknown.
    if (cat.ok) { catalogueRef.current = cat.data; setCatalogue(cat.data); setCatalogueError(null); setCatalogueStale(false); }
    else if (catalogueRef.current) { setCatalogue(catalogueRef.current); setCatalogueError(cat.error.message); setCatalogueStale(true); }
    else { setCatalogue(null); setCatalogueError(cat.error.message); setCatalogueStale(false); }
  }, []);

  useEffect(() => { if (canRead) void load(); }, [canRead, load]);

  const issues = useMemo(
    () => validateDraft(draft, catalogue, draft.isNew),
    [draft, catalogue],
  );
  const errors = issues.filter((i) => i.level === "error");
  const selectedLoc = selectedKey ? findStep(draft.steps, selectedKey) ?? findStep(draft.compensation, selectedKey) : null;
  const dirty = baseline === null || JSON.stringify(draft) !== baseline;
  const waiting = instances.filter((i) => i.status === "waiting");
  const pendingApprovals = approvals.filter((a) => a.state === "pending");

  // Every draft edit funnels through mutate, so history hooks in
  // here. Edits within 800ms coalesce into one undo step (typing
  // in the inspector); the pre-burst snapshot is what undo restores.
  const mutate = (fn: (d: Draft) => Draft) => {
    const prev = draftRef.current;
    const next = fn(JSON.parse(JSON.stringify(prev)) as Draft);
    if (JSON.stringify(next) === JSON.stringify(prev)) return;
    const now = Date.now();
    if (now - lastEditRef.current > 800) {
      setHistory((h) => historyRecord(h, prev));
    }
    lastEditRef.current = now;
    draftRef.current = next;
    setDraft(next);
    setSimTrace(null);
  };

  const resetHistory = () => { setHistory(emptyHistory()); lastEditRef.current = 0; };

  const applyRestored = (next: Draft) => {
    draftRef.current = next;
    setDraft(next);
    setSimTrace(null);
    lastEditRef.current = 0; // next edit snapshots afresh
    if (selectedKey && !findStep(next.steps, selectedKey) && !findStep(next.compensation, selectedKey)) {
      setSelectedKey(null);
    }
    if (tab === "definition") {
      setDefJsonText(JSON.stringify({ id: next.id, name: next.name, triggerEventType: next.triggerEventType, steps: next.steps, compensation: next.compensation }, null, 2));
    }
  };
  const undo = () => {
    const r = historyUndo(history, draftRef.current);
    if (!r.restored) return;
    setHistory(r.history);
    applyRestored(r.restored);
  };
  const redo = () => {
    const r = historyRedo(history, draftRef.current);
    if (!r.restored) return;
    setHistory(r.history);
    applyRestored(r.restored);
  };
  const deleteSelected = () => {
    if (!selectedKey) return;
    const key = selectedKey;
    mutate((d) => {
      const loc = findStep(d.steps, key) ?? findStep(d.compensation, key);
      if (loc) loc.list.splice(loc.index, 1);
      return d;
    });
    setSelectedKey(null);
  };

  const requestReplace = (label: string, action: () => void) => {
    if (dirty) { pendingReplaceRef.current = action; setPendingReplace(label); return; }
    action();
  };
  const openDefinition = async (id: string, version?: number) => {
    const res = await getApi().getWorkflowDefinition(id, version);
    if (!res.ok) { notify("error", res.error.message); return; }
    const latest = (res.data.versions ?? []).reduce(
      (max, v) => Math.max(max, v.version), res.data.version);
    const loaded = draftFromDefinition(res.data, latest);
    draftRef.current = loaded;
    setDraft(loaded);
    setBaseline(JSON.stringify(loaded));
    resetHistory();
    setVersions(res.data.versions);
    setOffsets({});
    setSelectedKey(res.data.steps[0]?.key ?? null);
    setSimTrace(null);
  };

  const templateBlock = (key: string): string | null => {
    const t = STUDIO_TEMPLATES.find((x) => x.key === key);
    if (!t) return "Unknown template — load refused.";
    const made = t.make();
    const types: string[] = [];
    const collect = (steps: StudioStep[]) =>
      walkSteps(steps, (l) => { if (!types.includes(l.step.type)) types.push(l.step.type); });
    collect(made.steps); collect(made.compensation);
    if (catalogueStale)
      return "Catalogue shown is a stale snapshot (refresh failed), so template support cannot be verified — load refused (fail-closed). Refresh once the catalogue is available.";
    return templateLoadBlockReason(templateCatalogueCheck(types, catalogue), catalogue !== null);
  };

  const loadTemplate = (key: string) => {
    const t = STUDIO_TEMPLATES.find((x) => x.key === key);
    if (!t) return;
    // Fail-closed catalogue gate (#43 P0): deep links and palette
    // loads alike refuse when support cannot be verified.
    const block = templateBlock(key);
    if (block) { notify("error", block); return; }
    const made = t.make();
    // Pin catalogue action versions where the catalogue is loaded.
    const pin = (steps: StudioStep[]) => walkSteps(steps, (l) => {
      const a = catalogue?.actions.find((x) => x.type === l.step.type);
      if (a) l.step.actionVersion = a.version;
    });
    pin(made.steps); pin(made.compensation);
    // #43: a template always loads as a FRESH draft id. Landing on
    // an existing definition id would make Save mint a version over
    // that workflow; instead the id is uniquified against the
    // loaded definitions and the draft is always new, so Save goes
    // through create — which refuses an id taken in the meantime
    // rather than overwriting it.
    const freshId = freshTemplateDraftId(made.id, definitions.map((d) => d.id));
    const templateDraft: Draft = {
      id: freshId, name: made.name, triggerEventType: made.triggerEventType,
      conditionText: "", steps: made.steps, compensation: made.compensation,
      isNew: true, version: null,
      currentVersion: null,
      enabled: false,
    };
    draftRef.current = templateDraft;
    setDraft(templateDraft);
    setSimInput(JSON.stringify(made.sampleInput, null, 2));
    setBaseline(null); // unsaved until first save mints a version
    resetHistory();
    setOffsets({});
    setSelectedKey(made.steps[0]?.key ?? null);
    notify("success", freshId === made.id
      ? `Template "${t.name}" loaded as new draft "${freshId}" — save to create it.`
      : `Template "${t.name}" loaded as new draft "${freshId}" ("${made.id}" already exists and is untouched) — save to create it.`);
  };

  // Dirty-draft guard (#43 P0): palette template loads never
  // silently replace unsaved work. Fail-closed catalogue gate runs
  // first; only a loadable template asks for confirmation.
  const requestLoadTemplate = (key: string) => {
    const block = templateBlock(key);
    if (block) { notify("error", block); return; }
    if (dirty) { setPendingTemplate(key); return; }
    loadTemplate(key);
  };

  // Deep links from Library / Versions / Templates:
  // /app/studio?definition=<id>&version=<n> or ?template=<key>.
  // Consumed once after the initial load so catalogue pinning and
  // the existing-definition check see real data.
  const deepLinkConsumed = useRef(false);
  useEffect(() => {
    if (loading || error || deepLinkConsumed.current || view !== "builder") return;
    let params: URLSearchParams;
    try {
      params = new URLSearchParams(window.location.hash.split("?")[1] ?? "");
    } catch {
      return;
    }
    const definition = params.get("definition");
    const template = params.get("template");
    if (!definition && !template) return;
    deepLinkConsumed.current = true;
    if (definition) {
      const rawVersion = params.get("version");
      if (rawVersion === null) {
        requestReplace(`opening definition "${definition}"`, () => void openDefinition(definition));
      } else if (/^[1-9]\d*$/.test(rawVersion)) {
        requestReplace(`opening definition "${definition}" v${rawVersion}`, () => void openDefinition(definition, Number(rawVersion)));
      } else {
        notify("error", `Invalid workflow version "${rawVersion}" — not opening the latest version instead.`);
      }
    } else if (template) {
      requestLoadTemplate(template);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loading, error, view]);

  const addStep = (type: string) => {
    if (isNeverActionType(type, catalogue)) return;
    mutate((d) => {
      const step = newStep(type, [...d.steps, ...d.compensation], catalogue);
      const loc = selectedKey ? findStep(d.steps, selectedKey) : null;
      const children = loc ? childLists(loc.step) : [];
      if (loc && children.length > 0) {
        // Add into the selected container's first branch.
        const target = children[0].list;
        if (loc.step.type === "control.condition") loc.step.then = [...(loc.step.then ?? []), step];
        else if (loc.step.type === "control.loop") loc.step.body = [...(loc.step.body ?? []), step];
        else if (loc.step.type === "control.parallel" && loc.step.branches?.[0]) loc.step.branches[0].steps = [...target, step];
      } else if (loc) {
        loc.list.splice(loc.index + 1, 0, step);
      } else {
        d.steps.push(step);
      }
      setSelectedKey(step.key);
      return d;
    });
  };

  const save = async (publish: boolean) => {
    if (errors.length > 0) { notify("error", `Fix ${errors.length} validation error(s) first.`); return; }
    const cond = parseObject(draft.conditionText);
    if (!cond.ok) { notify("error", `Trigger condition: ${cond.error}`); return; }
    const payload = {
      name: draft.name.trim(),
      trigger: {
        eventType: draft.triggerEventType.trim(),
        condition: draft.conditionText.trim() ? cond.value : null,
      },
      steps: draft.steps,
      compensation: draft.compensation,
    };
    if (!draft.isNew && draft.currentVersion === null) {
      notify("error", "Reload this definition before saving — the current version is unknown, so the save cannot be guarded.");
      return;
    }
    setBusy(true);
    const res = draft.isNew
      ? await getApi().createWorkflowDefinition({ id: draft.id.trim(), ...payload })
      : await getApi().updateWorkflowDefinition({
          id: draft.id, expectedVersion: draft.currentVersion as number, ...payload,
        });
    if (!res.ok) { setBusy(false); notify("error", res.error.message); return; }
    let saved = res.data;
    if (publish && !saved.enabled) {
      const en = await getApi().enableWorkflowDefinition(saved.id, saved.version);
      if (en.ok) saved = en.data;
      else notify("error", en.error.message);
    }
    setBusy(false);
    const savedDraft = draftFromDefinition(saved);
    draftRef.current = savedDraft;
    setDraft(savedDraft);
    setBaseline(JSON.stringify(savedDraft));
    // Undo across a first create would resurrect isNew and re-create;
    // across later saves it is a feature (revert + save new version).
    if (draft.isNew) resetHistory();
    setDefinitions((prev) => {
      const rest = prev.filter((d) => d.id !== saved.id);
      return [...rest, saved].sort((a, b) => a.id.localeCompare(b.id));
    });
    notify("success", publish
      ? `"${saved.id}" published (v${saved.version}, enabled).`
      : `"${saved.id}" saved as version ${saved.version}.`);
    void load();
  };

  const runSimulation = () => {
    const input = parseObject(simInput);
    if (!input.ok) { notify("error", `Sample input: ${input.error}`); return; }
    setSimTrace(simulate(draft.steps, input.value, catalogue));
    setShowSim(true);
  };

  /* Keyboard shortcuts. One listener delegating to the latest
   * render's handler via ref, so it never sees stale state. */
  const onShortcut = (e: KeyboardEvent) => {
    const mod = e.metaKey || e.ctrlKey;
    const key = e.key.toLowerCase();
    const typing = isTypingTarget(e.target);
    if (mod && key === "s") {
      e.preventDefault();
      if (view === "builder" && canManage && !busy) void save(false);
      return;
    }
    if (mod && key === "z" && !typing) {
      e.preventDefault();
      if (e.shiftKey) redo(); else undo();
      return;
    }
    if (mod && key === "y" && !typing) { e.preventDefault(); redo(); return; }
    if (e.key === "Escape" && (showShortcuts || showJson || showVersions || showSim)) {
      setShowShortcuts(false); setShowJson(false); setShowVersions(false); setShowSim(false);
      return;
    }
    if (e.key === "Escape" && view === "builder" && narrowOpen) {
      e.preventDefault();
      closeNarrowDrawer();
      return;
    }
    if (typing || mod || e.altKey) return;
    if (e.key === "Escape") { setSelectedKey(null); return; }
    if (e.key === "?") { e.preventDefault(); setShowShortcuts(true); return; }
    if (e.key === "Delete" && view === "builder" && canManage && selectedKey) {
      e.preventDefault();
      deleteSelected();
    }
  };
  const shortcutRef = useRef(onShortcut);
  shortcutRef.current = onShortcut;
  useEffect(() => {
    const handler = (e: KeyboardEvent) => shortcutRef.current(e);
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, []);
  useEffect(() => {
    try {
      window.localStorage.setItem(PANES_KEY, JSON.stringify({ paletteWidth, inspectorWidth, paletteCollapsed, inspectorCollapsed }));
    } catch { /* storage unavailable: widths just don't persist */ }
  }, [paletteWidth, inspectorWidth, paletteCollapsed, inspectorCollapsed]);

  if (!canRead) {
    return (
      <EmptyState
        title="No workflow permission"
        description="Automation Studio needs workflow:read. Your role holds no workflow permission — this is a permission state, not an empty studio."
      />
    );
  }
  if (loading) return <LoadingState label="Loading Automation Studio…" />;
  if (error) return <ErrorState title="Could not load Automation Studio" description={error} onRetry={() => void load()} />;
  if (view === "approvals") {
    return (
      <ApprovalsQueue
        waiting={waiting}
        instancesError={instancesError}
        approvals={approvals}
        approvalsError={approvalsError}
        canSignal={canSignal}
        canManage={canManage}
        reload={() => load(true)}
        notify={notify}
      />
    );
  }

  if (view === "runs") {
    return (
      <RunsLedger
        definitions={definitions}
        instances={instances}
        instancesError={instancesError}
        canManage={canManage}
        canSignal={canSignal}
        reload={() => load(true)}
        notify={notify}
      />
    );
  }

  const simStatus = new Map((simTrace ?? []).map((t) => [t.key, t.status]));
  const graphNodes = layoutGraph(draft.steps);
  const graphHeight = Math.max(360, graphNodes.length * 118 + 60);
  const graphWidth = Math.max(640, ...graphNodes.map((n) => n.x + (offsets[n.loc.step.key]?.x ?? 0) + 280));
  // One edge list drives both the canvas SVG and the minimap, so
  // the overview can never disagree with the canvas.
  const nodePos = (n: (typeof graphNodes)[number]) => ({
    x: n.x + (offsets[n.loc.step.key]?.x ?? 0),
    y: n.y + (offsets[n.loc.step.key]?.y ?? 0),
  });
  const graphEdges = graphNodes.flatMap((n, i) => {
    const parent = n.loc.parentKey ? graphNodes.find((g) => g.loc.step.key === n.loc.parentKey) : null;
    const from = parent ?? (i > 0 ? graphNodes[i - 1] : null);
    if (!from) return [];
    const f = nodePos(from);
    const p = nodePos(n);
    return [{ key: n.loc.step.key, label: n.loc.branchLabel, x1: f.x + 110, y1: f.y + 84, x2: p.x + 110, y2: p.y }];
  });
  const miniScale = minimapScale(graphWidth, graphHeight, 184, 124);

  const paletteGroups = new Map<string, NonNullable<WorkflowCatalog["actions"]>>();
  for (const a of catalogue?.actions ?? []) {
    if (paletteSearch && !`${a.type} ${a.displayName}`.toLowerCase().includes(paletteSearch.toLowerCase())) continue;
    const list = paletteGroups.get(a.category) ?? [];
    list.push(a);
    paletteGroups.set(a.category, list);
  }

  return (
    <div className={`studio${view === "builder" ? " studio--builder" : ""}${view === "builder" && focusMode ? " studio-focus" : ""}`}>
      <header className="studio-topbar">
        <div className="studio-topbar-title">
          <strong>Builder</strong>
          <span className="studio-crumb"> {draft.name}{draft.version ? ` · v${draft.version}` : " · draft"}{dirty ? " · unsaved" : ""}</span>
        </div>
        <div className="studio-top-actions">
          <Button variant="ghost" disabled={history.past.length === 0} onClick={undo} title="Undo draft edit (Ctrl/Cmd+Z)" aria-label="Undo draft edit">Undo</Button>
          <Button variant="ghost" disabled={history.future.length === 0} onClick={redo} title="Redo draft edit (Shift+Ctrl/Cmd+Z)" aria-label="Redo draft edit">Redo</Button>
          <Button variant="ghost" aria-pressed={paletteShown} aria-controls="studio-palette" onClick={togglePalette} title="Show or hide the palette column">Palette</Button>
          <Button variant="ghost" aria-pressed={inspectorShown} aria-controls="studio-inspector" onClick={toggleInspector} title="Show or hide the inspector column">Inspector</Button>
          <Button variant="ghost" aria-pressed={focusMode} onClick={toggleFocus} title="Focus canvas: collapse palette and inspector (exit restores them)" aria-controls="studio-palette studio-inspector">{focusMode ? "Exit focus" : "Focus"}</Button><Button variant="ghost" onClick={() => setShowShortcuts(true)} title="Keyboard shortcuts (?)" aria-label="Keyboard shortcuts">? Shortcuts</Button>
          <Button variant="ghost" onClick={() => notify(errors.length ? "error" : "success", errors.length ? `${errors.length} error(s), ${issues.length - errors.length} warning(s)` : "Draft is valid (engine re-validates at save).")}>Validate</Button>
          <Button variant="ghost" onClick={() => setShowJson(true)}>JSON</Button>
          <Button variant="ghost" onClick={() => { if (!draft.isNew) void getApi().getWorkflowDefinition(draft.id).then((r) => { if (r.ok) { setVersions(r.data.versions); setShowVersions(true); } else notify("error", r.error.message); }); }} disabled={draft.isNew}>Versions</Button>
          <Button onClick={runSimulation} title="Local trace only — nothing is executed">Local simulation</Button>
        </div>
      </header>

      <div
        className="studio-workspace"
        style={{
          "--studio-palette-w": `${paletteShown ? paletteWidth : 48}px`,
          "--studio-inspector-w": `${inspectorShown ? inspectorWidth : 48}px`,
        } as CSSProperties}
      >
        <aside id="studio-palette" aria-label="Builder palette" className={`studio-sidebar${paletteShown ? "" : " collapsed"}`}>
          {!paletteShown ? <button type="button" ref={paletteRailRef} className="studio-rail-btn" onClick={togglePalette} aria-expanded={false} aria-controls="studio-palette" aria-label="Expand palette" title="Expand palette"><span aria-hidden="true">›</span><span className="studio-rail-label">Palette</span></button> : null}
          <div hidden={!paletteShown}>
          <details className="studio-fold"><summary>Definitions</summary>
          <select
            aria-label="Open definition"
            className="studio-select"
            value={draft.isNew ? "" : draft.id}
            onChange={(e) => { const id = e.target.value; if (id) requestReplace(`opening definition "${id}"`, () => void openDefinition(id)); }}
          >
            <option value="">— open definition —</option>
            {definitions.map((d) => (
              <option key={d.id} value={d.id}>{d.id} · v{d.version}{d.enabled ? "" : " (disabled)"}</option>
            ))}
          </select>
          <button type="button" className="studio-navitem" onClick={() => requestReplace("starting a new workflow", () => { const fresh = emptyDraft(); draftRef.current = fresh; setDraft(fresh); setBaseline(JSON.stringify(fresh)); resetHistory(); setSelectedKey(null); setOffsets({}); setSimTrace(null); })}>+ New workflow</button>

          </details>
          <details className="studio-fold"><summary>Starter templates</summary>
          {STUDIO_TEMPLATES.map((t) => (
            <button key={t.key} type="button" className="studio-template" disabled={!catalogue}
              title={catalogue ? undefined : "Catalogue unavailable — template load refused (fail-closed)"}
              onClick={() => requestLoadTemplate(t.key)}>
              <strong>{t.name}</strong>
              <span>{t.desc}</span>
            </button>
          ))}

          </details>
          <details className="studio-fold" open><summary>Actions</summary>
          <input
            className="studio-search"
            placeholder="Search actions…"
            value={paletteSearch}
            onChange={(e) => setPaletteSearch(e.target.value)}
            aria-label="Search actions"
          />
          <div className="studio-palette-group">Control</div>
          {(catalogue?.controlSteps ?? []).map((c) => (
            <button key={c.type} type="button" className="studio-palette-item" disabled={!canManage || !isAuthorableControlType(c.type)} onClick={() => addStep(c.type)} title={isAuthorableControlType(c.type) ? c.description : `${c.description} — declared by the catalogue; this Builder cannot author it yet`}>
              <span>{c.displayName}</span><code>{c.type}</code>
            </button>
          ))}
          {[...paletteGroups.entries()].sort().map(([cat, actions]) => (
            <div key={cat}>
              <div className="studio-palette-group">{cat}</div>
              {actions.map((a) => {
                const lacking = a.requiredPermissions.filter((p) => !isDesignPreview && !hasPermission(p));
                const greyed = lacking.length > 0 || !a.supported;
                return (
                  <button
                    key={a.type}
                    type="button"
                    className={`studio-palette-item${greyed ? " greyed" : ""}`}
                    disabled={!canManage}
                    onClick={() => addStep(a.type)}
                    title={`${a.description}${a.supportNote ? ` — ${a.supportNote}` : ""}${lacking.length ? ` — needs ${lacking.join(", ")}` : ""}`}
                  >
                    <span>{a.displayName}</span>
                    <code>{a.type}</code>
                    {a.requiredPermissions.map((p) => <span key={p} className="studio-perm">{p}</span>)}
                    {!a.supported ? <span className="studio-perm">unsupported</span> : null}
                  </button>
                );
              })}
            </div>
          ))}
          <div className="studio-palette-group">NEVER list</div>
          {(catalogue?.neverList ?? []).map((n) => (
            <button key={n.type} type="button" className="studio-palette-item locked" disabled title={n.reason}>
              <span>Locked</span><code>{n.type}</code>
            </button>
          ))}
          {catalogueStale ? <p className="studio-sub" role="alert">Catalogue is a stale snapshot — refresh failed{catalogueError ? `: ${catalogueError}` : ""}. Viewing only; template loads are refused until it refreshes.</p> : null}
          {!catalogue ? <p className="studio-sub" role="alert">Catalogue could not be loaded{catalogueError ? `: ${catalogueError}` : ""} — template loads are refused until it loads (fail-closed); engine remains authoritative at save.</p> : null}</details>
          </div>
        </aside>
        <PaneSeparator
          label="Resize palette column"
          value={paletteShown ? paletteWidth : 0}
          min={PALETTE_MIN} max={PALETTE_MAX} collapsed={!paletteShown}
          onResize={(w) => { setPaletteWidth(clampPaneWidth(w, PALETTE_MIN, PALETTE_MAX, PALETTE_DEFAULT)); setPaletteCollapsed(false); if (focusMode) setFocus(false); }}
          onReset={() => { setPaletteWidth(PALETTE_DEFAULT); setPaletteCollapsed(false); if (focusMode) setFocus(false); }}
        />
        <main className="studio-main">
          {view === "builder" ? (
            <>
              <div className="studio-heading"><div className="studio-heading-meta"><code>{draft.id || "new-definition"}</code><span>trigger <code>{draft.triggerEventType || "—"}</code></span></div>              <div className="studio-tabs" role="tablist">
                {(["visual", "steps", "definition"] as EditorTab[]).map((t) => (
                  <button key={t} type="button" role="tab" aria-selected={tab === t}
                    className={`studio-tab${tab === t ? " active" : ""}`}
                    onClick={() => {
                      setTab(t);
                      if (t === "definition") setDefJsonText(JSON.stringify({ id: draft.id, name: draft.name, triggerEventType: draft.triggerEventType, steps: draft.steps, compensation: draft.compensation }, null, 2));
                    }}>
                    {t === "visual" ? "Visual" : t === "steps" ? "Steps" : "Definition"}
                  </button>
                ))}
              </div>
                  <div className="studio-heading-right">
                  <Badge tone={draft.enabled ? "ok" : "muted"}>{draft.enabled ? "Published" : "Draft"}</Badge>
                  <Button variant="ghost" disabled={!canManage || busy} onClick={() => void save(false)}>Save version</Button>
                  <Button variant="primary" disabled={!canManage || busy} onClick={() => void save(true)}>Publish</Button>
                </div>
              </div>
              {!canManage ? <p className="studio-banner">Read-only: authoring needs workflow:manage (Admin). You can inspect, validate and simulate.</p> : null}
              {waiting.filter((i) => i.definitionId === draft.id).map((i) => (
                <div key={i.id} className="studio-waitbar">
                  <span>Run <code>{i.id.slice(0, 8)}…</code> is waiting at step <code>{i.currentStep ?? "—"}</code>.</span>
                  <Button variant="ghost" onClick={() => navigate("/app/studio/runs")}>Open runs</Button>
                </div>
              ))}
              {issues.length > 0 ? (
                <details className="studio-issues">
                  <summary>{errors.length} error{errors.length === 1 ? "" : "s"} · {issues.length - errors.length} warning{issues.length - errors.length === 1 ? "" : "s"} — validation issues</summary>
                  <ul>
                    {issues.map((i, k) => (
                      <li key={k} className={i.level}>
                        {i.stepKey ? <button type="button" className="link-button" onClick={() => setSelectedKey(i.stepKey!)}>{i.message}</button> : i.message}
                      </li>
                    ))}
                  </ul>
                </details>
              ) : null}

              {tab === "visual" ? (
                <div className="studio-canvas-wrap">
                  <div className="studio-canvas-toolbar">
                    <span>VISUAL CANVAS</span>
                    <Button variant="ghost" onClick={() => setOffsets({})}>Auto arrange</Button>
                    <span style={{ flex: 1 }} />
                    <Button variant="ghost" onClick={() => setZoom((z) => Math.max(0.5, z - 0.1))} aria-label="Zoom out">−</Button>
                    <span>{Math.round(zoom * 100)}%</span>
                    <Button variant="ghost" onClick={() => setZoom((z) => Math.min(1.6, z + 0.1))} aria-label="Zoom in">+</Button>
                  </div>
                  <div className="studio-graph" style={{ minHeight: graphHeight }}>
                    <div style={{ transform: `scale(${zoom})`, transformOrigin: "0 0", width: graphWidth, height: graphHeight, position: "relative" }}>
                      <svg className="studio-edges" width={graphWidth} height={graphHeight}>
                        {graphEdges.map((e) => (
                          <g key={e.key}>
                            <path d={`M ${e.x1} ${e.y1} C ${e.x1} ${e.y1 + 24}, ${e.x2} ${e.y2 - 24}, ${e.x2} ${e.y2}`} className="studio-edge" />
                            {e.label ? (
                              <text x={(e.x1 + e.x2) / 2 + 6} y={(e.y1 + e.y2) / 2 + 2} className="studio-edge-label">{e.label}</text>
                            ) : null}
                          </g>
                        ))}
                      </svg>
                      {graphNodes.map((n) => {
                        const s = n.loc.step;
                        const off = offsets[s.key] ?? { x: 0, y: 0 };
                        const status = simStatus.get(s.key);
                        return (
                          <div
                            key={s.key}
                            className={`studio-node${selectedKey === s.key ? " selected" : ""}${status ? ` sim-${status}` : ""}${isControlType(s.type) ? " control" : ""}`}
                            style={{ left: n.x + off.x, top: n.y + off.y }}
                            onClick={() => setSelectedKey(s.key)}
                            onPointerDown={(e) => {
                              dragRef.current = { key: s.key, dx: e.clientX / zoom - off.x, dy: e.clientY / zoom - off.y };
                              (e.target as HTMLElement).setPointerCapture?.(e.pointerId);
                            }}
                            onPointerMove={(e) => {
                              const d = dragRef.current;
                              if (!d || d.key !== s.key) return;
                              setOffsets((prev) => ({ ...prev, [s.key]: { x: e.clientX / zoom - d.dx, y: e.clientY / zoom - d.dy } }));
                            }}
                            onPointerUp={() => { dragRef.current = null; }}
                          >
                            <span className="studio-port in" />
                            <div className="studio-node-head">
                              <strong>{actionTypeLabel(s.type, catalogue)}</strong>
                              <span className={`studio-dot${status ? ` ${status}` : ""}`} />
                            </div>
                            <code>{s.key}</code>
                            <div className="studio-node-type">{s.type}</div>
                            <div className="studio-sub">{n.loc.path}{n.loc.branchLabel ? ` · ${n.loc.branchLabel}` : ""}</div>
                            <span className="studio-port out" />
                          </div>
                        );
                      })}
                      {graphNodes.length === 0 ? (
                        <div className="studio-canvas-empty">Add steps from the action catalogue, or load a starter template.</div>
                      ) : null}
                    </div>
                  </div>
                  {graphNodes.length > 0 ? (
                    <div className="studio-minimap" role="group" aria-label="Canvas minimap — click a step to select it">
                      <svg width={Math.ceil(graphWidth * miniScale)} height={Math.ceil(graphHeight * miniScale)}>
                        {graphEdges.map((e) => (
                          <g key={e.key}>
                            <line x1={e.x1 * miniScale} y1={e.y1 * miniScale} x2={e.x2 * miniScale} y2={e.y2 * miniScale} className="studio-minimap-edge" />
                            <circle cx={e.x2 * miniScale} cy={e.y2 * miniScale} r={1.6} className="studio-minimap-dot" />
                          </g>
                        ))}
                        {graphNodes.map((n) => {
                          const pos = nodePos(n);
                          const status = simStatus.get(n.loc.step.key);
                          return (
                            <rect
                              key={n.loc.step.key}
                              x={pos.x * miniScale} y={pos.y * miniScale}
                              width={Math.max(4, 220 * miniScale)} height={Math.max(3, 84 * miniScale)}
                              rx={2}
                              className={`studio-minimap-node${selectedKey === n.loc.step.key ? " selected" : ""}${status ? ` sim-${status}` : ""}${isControlType(n.loc.step.type) ? " control" : ""}`}
                              onClick={() => setSelectedKey(n.loc.step.key)}
                            >
                              <title>{`${n.loc.step.key} (${n.loc.step.type})`}</title>
                            </rect>
                          );
                        })}
                      </svg>
                    </div>
                  ) : null}
                </div>
              ) : null}

              {tab === "steps" ? (
                <div className="studio-step-view">
                  <StepList steps={draft.steps} catalogue={catalogue} selectedKey={selectedKey}
                    onSelect={setSelectedKey} canManage={canManage}
                    onMutate={(fn) => mutate((d) => { fn(d.steps); return d; })} />
                  <h3>Compensation</h3>
                  <StepList steps={draft.compensation} catalogue={catalogue} selectedKey={selectedKey}
                    onSelect={setSelectedKey} canManage={canManage}
                    onMutate={(fn) => mutate((d) => { fn(d.compensation); return d; })} />
                </div>
              ) : null}

              {tab === "definition" ? (
                <div className="studio-definition">
                  <textarea rows={24} value={defJsonText} onChange={(e) => setDefJsonText(e.target.value)} aria-label="Definition JSON" />
                  <div className="studio-row">
                    <Button disabled={!canManage} onClick={() => {
                      const parsed = parseObject(defJsonText);
                      if (!parsed.ok) { notify("error", parsed.error); return; }
                      const v = parsed.value as Partial<Draft>;
                      if (!Array.isArray(v.steps)) { notify("error", "steps must be an array"); return; }
                      mutate((d) => ({
                        ...d,
                        id: typeof v.id === "string" && d.isNew ? v.id : d.id,
                        name: typeof v.name === "string" ? v.name : d.name,
                        triggerEventType: typeof v.triggerEventType === "string" ? v.triggerEventType : d.triggerEventType,
                        steps: v.steps as StudioStep[],
                        compensation: Array.isArray(v.compensation) ? (v.compensation as StudioStep[]) : d.compensation,
                      }));
                      notify("success", "Definition JSON applied to draft.");
                    }}>Apply JSON to draft</Button>
                    <span className="studio-sub">Engine validates the canonical molecule-flow/1 definition at save.</span>
                  </div>
                </div>
              ) : null}
            </>
          ) : null}

        </main>
        <PaneSeparator
          label="Resize inspector column"
          value={inspectorShown ? inspectorWidth : 0}
          min={INSPECTOR_MIN} max={INSPECTOR_MAX} collapsed={!inspectorShown} invert
          onResize={(w) => { setInspectorWidth(clampPaneWidth(w, INSPECTOR_MIN, INSPECTOR_MAX, INSPECTOR_DEFAULT)); setInspectorCollapsed(false); if (focusMode) setFocus(false); }}
          onReset={() => { setInspectorWidth(INSPECTOR_DEFAULT); setInspectorCollapsed(false); if (focusMode) setFocus(false); }}
        />
        <aside id="studio-inspector" aria-label="Builder inspector" className={`studio-inspector${inspectorShown ? "" : " collapsed"}`}>
          {!inspectorShown ? <button type="button" ref={inspectorRailRef} className="studio-rail-btn" onClick={toggleInspector} aria-expanded={false} aria-controls="studio-inspector" aria-label="Expand inspector" title="Expand inspector"><span aria-hidden="true">‹</span><span className="studio-rail-label">Inspector</span></button> : null}
          <div hidden={!inspectorShown}><details className="studio-fold" open><summary>Properties</summary>
          {selectedLoc ? (
            <Inspector
              step={selectedLoc.step}
              catalogue={catalogue}
              canManage={canManage}
              onChange={(patch) => mutate((d) => {
                const loc = findStep(d.steps, selectedLoc.step.key) ?? findStep(d.compensation, selectedLoc.step.key);
                if (loc) Object.assign(loc.step, patch);
                return d;
              })}
              onRename={(key) => { setSelectedKey(key); }}
              onDelete={deleteSelected}
              onMove={(dir) => mutate((d) => {
                const loc = findStep(d.steps, selectedLoc.step.key) ?? findStep(d.compensation, selectedLoc.step.key);
                if (loc) {
                  const j = loc.index + dir;
                  if (j >= 0 && j < loc.list.length) {
                    const [item] = loc.list.splice(loc.index, 1);
                    loc.list.splice(j, 0, item);
                  }
                }
                return d;
              })}
            />
          ) : <p className="studio-sub">Select a step on the canvas or in the step builder.</p>}
          </details><details className="studio-fold"><summary>Workflow</summary>
          <label className="studio-field"><span>Definition id</span>
            <input value={draft.id} disabled={!draft.isNew || !canManage}
              onChange={(e) => mutate((d) => ({ ...d, id: e.target.value }))} />
          </label>
          <label className="studio-field"><span>Name (rename)</span>
            <input value={draft.name} disabled={!canManage}
              onChange={(e) => mutate((d) => ({ ...d, name: e.target.value }))} />
          </label>
          <label className="studio-field"><span>Trigger event type</span>
            {schemas.length > 0 ? (
              <select value={draft.triggerEventType} disabled={!canManage}
                onChange={(e) => mutate((d) => ({ ...d, triggerEventType: e.target.value }))}>
                <option value="">— select trigger —</option>
                {schemas.map((s) => <option key={s.eventType} value={s.eventType}>{s.eventType}</option>)}
              </select>
            ) : (
              <input value={draft.triggerEventType} disabled={!canManage}
                onChange={(e) => mutate((d) => ({ ...d, triggerEventType: e.target.value }))} />
            )}
          </label>
          <label className="studio-field"><span>Trigger condition (JSON, optional)</span>
            <textarea rows={3} value={draft.conditionText} disabled={!canManage}
              onChange={(e) => mutate((d) => ({ ...d, conditionText: e.target.value }))} />
          </label>
          <dl className="studio-kv">
            <dt>Status</dt><dd>{draft.enabled ? "Published (enabled)" : "Draft / disabled"}</dd>
            <dt>Version</dt><dd>{draft.version ? `v${draft.version}` : "unsaved"}</dd>
            <dt>Steps</dt><dd>{countSteps(draft.steps)}</dd>
          </dl>
          {draft.enabled && canManage ? (
            <Button variant="ghost" onClick={() => requestReplace("disabling this definition", async () => {
              if (draft.version == null) { notify("error", "Save the definition first — disabling needs the reviewed version."); return; }
              const res = await getApi().disableWorkflowDefinition(draft.id, draft.version);
              if (!res.ok) notify("error", res.error.message);
              else { const loaded = draftFromDefinition(res.data); draftRef.current = loaded; setDraft(loaded); setBaseline(JSON.stringify(loaded)); notify("success", "Definition disabled."); void load(); }
            })}>Disable (unpublish)</Button>
          ) : null}</details></div>
        </aside>

      </div>
      <footer className="studio-statusbar">
        <span className="studio-statusbar-item">
          <span className="studio-statusbar-dot" data-state={dirty ? "waiting" : "ok"} />
          {dirty ? "Unsaved changes" : "Saved"}
        </span>
        <span>{errors.length ? `${errors.length} validation error(s)` : "Valid draft"}</span>
        <span>Zoom {Math.round(zoom * 100)}%</span>
        <span>{selectedKey ? <>Selected <code>{selectedKey}</code></> : "No step selected"}</span>
        <span>{countSteps(draft.steps)} step(s) · {countSteps(draft.compensation)} compensation</span>
        <span>{waiting.length} waiting run(s) · {pendingApprovals.length} pending approval(s)</span>
        <span className="studio-status-right">Molecule Automation Studio · molecule-flow/1{catalogue ? ` · catalogue v${catalogue.catalogueVersion}` : ""}</span>
      </footer>
      {showJson ? (
        <Dialog title="Definition JSON" onClose={() => setShowJson(false)} size="large">
          <pre className="studio-json">{JSON.stringify({ format: "molecule-flow/1", id: draft.id, name: draft.name, trigger: { eventType: draft.triggerEventType }, steps: draft.steps, compensation: draft.compensation }, null, 2)}</pre>
        </Dialog>
      ) : null}
      {showVersions ? (
        <Dialog title={`Versions — ${draft.id}`} onClose={() => setShowVersions(false)}>
          {(versions ?? []).length === 0 ? <p>No version history returned.</p> : (
            <ul className="studio-version-list">
              {(versions ?? []).map((v) => (
                <li key={v.version}>
                  v{v.version} · schema v{v.schemaVersion} · {v.createdBy} · {formatDateTime(v.createdAt)}{v.enabled ? "" : " · disabled"}{" "}
                  <Button variant="ghost" onClick={() => { setShowVersions(false); requestReplace(`loading version ${v.version}`, () => void openDefinition(draft.id, v.version)); }}>Load</Button>
                </li>
              ))}
            </ul>
          )}
          <p className="studio-sub">Loading an old version puts it in the draft; saving mints a new version — history is never mutated.</p>
        </Dialog>
      ) : null}
      {showSim ? (
        <Dialog title="Local simulation — trace only, nothing executed" onClose={() => setShowSim(false)} size="large">
          <p className="studio-sub">Local trace only: no device is contacted, no ticket created, no evidence or audit record written, and no step outcome is proven. Catalogue actions are listed, not executed; steps the catalogue cannot simulate are marked unsupported, never simulated.</p>
          <label className="studio-field"><span>Sample input (JSON)</span>
            <textarea rows={5} value={simInput} onChange={(e) => setSimInput(e.target.value)} />
          </label>
          <Button onClick={runSimulation}>Re-run local simulation</Button>
          {(simTrace ?? []).length === 0 ? <p className="studio-sub">No steps to trace — this draft is empty, so there is nothing to simulate.</p> : null}
          <ol className="studio-trace">
            {(simTrace ?? []).map((t, i) => (
              <li key={i} className={`studio-trace-${t.status}`}>
                <code>{t.path}</code> <strong>{t.key}</strong> <code>{t.type}</code> — {t.status}: {t.detail}
              </li>
            ))}
          </ol>
        </Dialog>
      ) : null}
      <ConfirmDialog
        open={pendingTemplate !== null}
        title="Replace unsaved draft?"
        description={`Loading "${STUDIO_TEMPLATES.find((t) => t.key === pendingTemplate)?.name ?? "template"}" replaces your current unsaved draft ("${draft.name}"). Unsaved changes will be lost — save first if you need them.`}
        confirmLabel="Discard and load template"
        onConfirm={() => {
          const key = pendingTemplate;
          setPendingTemplate(null);
          if (key) loadTemplate(key);
        }}
        onCancel={() => setPendingTemplate(null)}
      />
      <ConfirmDialog
        open={pendingReplace !== null}
        title="Replace unsaved draft?"
        description={`${pendingReplace ?? "This"} replaces your current unsaved draft ("${draft.name}"). Unsaved changes will be lost — save first if you need them.`}
        confirmLabel="Discard and continue"
        onConfirm={() => { const run = pendingReplaceRef.current; pendingReplaceRef.current = null; setPendingReplace(null); run?.(); }}
        onCancel={() => { pendingReplaceRef.current = null; setPendingReplace(null); }}
      />
      {showShortcuts ? (
        <Dialog title="Keyboard shortcuts" onClose={() => setShowShortcuts(false)}>
          <table className="studio-shortcuts">
            <tbody>
              <tr><td><kbd>Ctrl/Cmd+K</kbd></td><td>Command palette (shell)</td></tr>
              <tr><td><kbd>Ctrl/Cmd+S</kbd></td><td>Save version (Builder)</td></tr>
              <tr><td><kbd>Ctrl/Cmd+Z</kbd></td><td>Undo draft edit</td></tr>
              <tr><td><kbd>Shift+Ctrl/Cmd+Z</kbd> / <kbd>Ctrl+Y</kbd></td><td>Redo draft edit</td></tr>
              <tr><td><kbd>Delete</kbd></td><td>Delete selected step (not while typing)</td></tr>
              <tr><td><kbd>?</kbd></td><td>This shortcuts list</td></tr>
              <tr><td><kbd>Esc</kbd></td><td>Close dialog, or clear step selection</td></tr>
              <tr><td><kbd>←</kbd> <kbd>→</kbd></td><td>Resize a focused column separator (Home/End = min/max, double-click resets)</td></tr>
            </tbody>
          </table>
          <p className="studio-sub">Undo/redo cover draft edits in this session only; saving still mints a new engine version.</p>
        </Dialog>
      ) : null}
    </div>
  );
}

/** Draggable/keyboard column separator (WAI-ARIA window splitter).
 *  Dragging or arrowing a collapsed column reopens it at min width. */
function PaneSeparator({
  label, value, min, max, collapsed, invert = false, onResize, onReset,
}: {
  label: string;
  value: number;
  min: number;
  max: number;
  collapsed: boolean;
  invert?: boolean;
  onResize: (width: number) => void;
  onReset: () => void;
}) {
  const drag = useRef<{ startX: number; startWidth: number } | null>(null);
  return (
    <div
      className="studio-separator"
      role="separator"
      aria-orientation="vertical"
      aria-label={label}
      aria-valuemin={collapsed ? 0 : min}
      aria-valuemax={max}
      aria-valuenow={value}
      tabIndex={0}
      title={`${label} — drag, arrow keys, double-click to reset`}
      onDoubleClick={onReset}
      onPointerDown={(e) => {
        drag.current = { startX: e.clientX, startWidth: collapsed ? min : value };
        if (collapsed) onResize(min);
        e.currentTarget.setPointerCapture?.(e.pointerId);
      }}
      onPointerMove={(e) => {
        const d = drag.current;
        if (!d) return;
        const dx = (e.clientX - d.startX) * (invert ? -1 : 1);
        onResize(d.startWidth + dx);
      }}
      onPointerUp={() => { drag.current = null; }}
      onPointerCancel={() => { drag.current = null; }}
      onKeyDown={(e) => {
        const step = e.shiftKey ? 64 : 16;
        if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
          e.preventDefault();
          const dir = (e.key === "ArrowRight" ? 1 : -1) * (invert ? -1 : 1);
          onResize((collapsed ? min : value) + dir * step);
        } else if (e.key === "Home") { e.preventDefault(); onResize(min); }
        else if (e.key === "End") { e.preventDefault(); onResize(max); }
      }}
    />
  );
}

function StepList({
  steps, catalogue, selectedKey, onSelect, canManage, onMutate,
}: {
  steps: StudioStep[];
  catalogue: WorkflowCatalog | null;
  selectedKey: string | null;
  onSelect: (key: string) => void;
  canManage: boolean;
  onMutate: (fn: (steps: StudioStep[]) => void) => void;
}) {
  const rows: Array<{ step: StudioStep; path: string; depth: number; branch: string | null }> = [];
  walkSteps(steps, (l) => rows.push({ step: l.step, path: l.path, depth: l.depth, branch: l.branchLabel }));
  if (rows.length === 0) return <p className="studio-sub">No steps yet — add from the catalogue.</p>;
  return (
    <ol className="studio-step-list">
      {rows.map(({ step, path, depth, branch }) => (
        <li key={step.key} style={{ marginLeft: depth * 28 }}
          className={`studio-step-row${selectedKey === step.key ? " selected" : ""}`}>
          <button type="button" className="studio-step-main" onClick={() => onSelect(step.key)}>
            <code>{path}</code>
            <strong>{actionTypeLabel(step.type, catalogue)}</strong>
            <code>{step.key}</code>
            <span className="studio-sub">{step.type}{branch ? ` · ${branch}` : ""}</span>
          </button>
          {canManage ? (
            <span className="studio-step-actions">
              <button type="button" aria-label="Move up" onClick={() => onMutate((root) => {
                const loc = findStep(root, step.key);
                if (loc && loc.index > 0) { const [x] = loc.list.splice(loc.index, 1); loc.list.splice(loc.index - 1, 0, x); }
              })}>↑</button>
              <button type="button" aria-label="Move down" onClick={() => onMutate((root) => {
                const loc = findStep(root, step.key);
                if (loc && loc.index < loc.list.length - 1) { const [x] = loc.list.splice(loc.index, 1); loc.list.splice(loc.index + 1, 0, x); }
              })}>↓</button>
              <button type="button" aria-label="Delete step" onClick={() => onMutate((root) => {
                const loc = findStep(root, step.key);
                if (loc) loc.list.splice(loc.index, 1);
              })}>✕</button>
            </span>
          ) : null}
        </li>
      ))}
    </ol>
  );
}

function Inspector({
  step, catalogue, canManage, onChange, onRename, onDelete, onMove,
}: {
  step: StudioStep;
  catalogue: WorkflowCatalog | null;
  canManage: boolean;
  onChange: (patch: Partial<StudioStep>) => void;
  onRename: (key: string) => void;
  onDelete: () => void;
  onMove: (dir: -1 | 1) => void;
}) {
  const action = catalogue?.actions.find((a) => a.type === step.type) ?? null;
  const fields = schemaFields(action);
  const note = actionCapabilityNote(step.type, catalogue);
  const never = neverListReason(step.type, catalogue);
  const setParam = (name: string, value: unknown) =>
    onChange({ params: { ...(step.params ?? {}), [name]: value } });

  return (
    <div className="studio-inspector-body">
      <strong>{actionTypeLabel(step.type, catalogue)}</strong>
      <div className="studio-sub"><code>{step.type}</code>{step.actionVersion ? ` · action v${step.actionVersion}` : ""}</div>
      {action?.description ? <p className="studio-sub">{action.description}</p> : null}
      {note ? <p className="studio-banner">{note}</p> : null}
      {never ? <p className="studio-banner">NEVER list: {never}</p> : null}
      {action && action.requiredPermissions.length > 0 ? (
        <p className="studio-sub">Requires: {action.requiredPermissions.join(", ")}{action.requiresDelegation ? " · delegation" : ""}</p>
      ) : null}

      <label className="studio-field"><span>Step key</span>
        <input value={step.key} disabled={!canManage}
          onChange={(e) => { onChange({ key: e.target.value }); onRename(e.target.value); }} />
      </label>
      <label className="studio-field"><span>Max attempts (1–10)</span>
        <input type="number" min={1} max={10} value={step.maxAttempts} disabled={!canManage}
          onChange={(e) => onChange({ maxAttempts: Number(e.target.value) })} />
      </label>

      {step.type === "control.condition" ? (
        <>
          <label className="studio-field"><span>Condition field</span>
            <input value={String((step.condition as Record<string, unknown> | null)?.field ?? "")} disabled={!canManage}
              onChange={(e) => onChange({ condition: { ...(step.condition ?? {}), field: e.target.value } })} />
          </label>
          <label className="studio-field"><span>Operator</span>
            <select value={String((step.condition as Record<string, unknown> | null)?.op ?? "is_true")} disabled={!canManage}
              onChange={(e) => onChange({ condition: { ...(step.condition ?? {}), op: e.target.value } })}>
              {(catalogue?.expressionOperators.map((o) => o.symbol) ?? ["==", "!=", "is_true", "is_false", "exists", "missing"]).map((op) => (
                <option key={op} value={op}>{op}</option>
              ))}
            </select>
          </label>
          <label className="studio-field"><span>Condition value (JSON or text)</span>
            <input value={JSON.stringify((step.condition as Record<string, unknown> | null)?.value ?? "")} disabled={!canManage}
              onChange={(e) => {
                let v: unknown = e.target.value;
                try { v = JSON.parse(e.target.value); } catch { /* keep text */ }
                onChange({ condition: { ...(step.condition ?? {}), value: v } });
              }} />
          </label>
          <p className="studio-sub">Then: {(step.then ?? []).length} step(s) · Else: {(step.else ?? []).length} step(s). Select this node, then click a catalogue action to add into “then”.</p>
        </>
      ) : null}
      {step.type === "control.loop" ? (
        <>
          <label className="studio-field"><span>Items expression</span>
            <input value={typeof step.items === "string" ? step.items : JSON.stringify(step.items ?? "")} disabled={!canManage}
              onChange={(e) => onChange({ items: e.target.value, count: undefined })} />
          </label>
          <label className="studio-field"><span>Or repeat count</span>
            <input type="number" min={0} value={step.count ?? ""} disabled={!canManage}
              onChange={(e) => onChange({ count: e.target.value === "" ? undefined : Number(e.target.value), items: e.target.value === "" ? step.items : undefined })} />
          </label>
          <p className="studio-sub">Body: {(step.body ?? []).length} step(s). Select this node, then click a catalogue action to add into the body.</p>
        </>
      ) : null}
      {step.type === "control.parallel" ? (
        <>
          <label className="studio-field studio-check"><span>Fail fast</span>
            <input type="checkbox" checked={step.failFast !== false} disabled={!canManage}
              onChange={(e) => onChange({ failFast: e.target.checked })} />
          </label>
          <p className="studio-sub">Branches: {(step.branches ?? []).map((b) => `${b.key} (${b.steps.length})`).join(" · ")}</p>
          <Button variant="ghost" disabled={!canManage} onClick={() => {
            const branches = [...(step.branches ?? [])];
            branches.push({ key: `branch-${branches.length + 1}`, steps: [] });
            onChange({ branches });
          }}>Add branch</Button>
        </>
      ) : null}
      {step.type === "control.set_variable" ? (
        <>
          <label className="studio-field"><span>Variable name</span>
            <input value={String(step.params?.name ?? "")} disabled={!canManage}
              onChange={(e) => setParam("name", e.target.value)} />
          </label>
          <label className="studio-field"><span>Value</span>
            <input value={typeof step.params?.value === "string" ? step.params.value : JSON.stringify(step.params?.value ?? "")} disabled={!canManage}
              onChange={(e) => setParam("value", e.target.value)} />
          </label>
        </>
      ) : null}

      {!isControlType(step.type) ? (
        <>
          {fields.map((f) => (
            <label key={f.name} className="studio-field">
              <span>{f.name}{f.required ? " *" : ""}</span>
              {f.kind === "select" ? (
                <select value={String(step.params?.[f.name] ?? "")} disabled={!canManage}
                  onChange={(e) => setParam(f.name, e.target.value)}>
                  <option value="">—</option>
                  {(f.options ?? []).map((o) => <option key={o} value={o}>{o}</option>)}
                </select>
              ) : f.kind === "boolean" ? (
                <input type="checkbox" checked={step.params?.[f.name] === true} disabled={!canManage}
                  onChange={(e) => setParam(f.name, e.target.checked)} />
              ) : f.kind === "json" ? (
                <textarea rows={3} disabled={!canManage}
                  value={JSON.stringify(step.params?.[f.name] ?? null, null, 2)}
                  onChange={(e) => {
                    try { setParam(f.name, JSON.parse(e.target.value)); } catch { /* keep editing */ }
                  }} />
              ) : (
                <input type={f.kind === "number" ? "number" : "text"} disabled={!canManage}
                  value={String(step.params?.[f.name] ?? "")}
                  onChange={(e) => setParam(f.name, f.kind === "number" ? Number(e.target.value) : e.target.value)} />
              )}
              {f.description ? <span className="studio-sub">{f.description}</span> : null}
            </label>
          ))}
          <label className="studio-field"><span>Params (JSON, advanced)</span>
            <textarea rows={4} disabled={!canManage}
              value={JSON.stringify(step.params ?? {}, null, 2)}
              onChange={(e) => {
                const parsed = parseObject(e.target.value);
                if (parsed.ok) onChange({ params: parsed.value });
              }} />
          </label>
          <p className="studio-sub">Params resolve $input.&lt;path&gt; and {"{{…}}"} expressions at run time. Secret references use $secretRef — values never enter the definition.</p>
        </>
      ) : null}

      {canManage ? (
        <div className="studio-row">
          <Button variant="ghost" onClick={() => onMove(-1)}>Move up</Button>
          <Button variant="ghost" onClick={() => onMove(1)}>Move down</Button>
          <Button variant="ghost" onClick={onDelete}>Delete step</Button>
        </div>
      ) : null}
      <span hidden>{uniqueKey([], step.key)}</span>
    </div>
  );
}

/* ---------------- Approvals #45 ----------------
 * Scoped queue + inspector. Two different things share this page
 * and are never merged or reclassified:
 *  - generic approvals: real pending ITSM approvals, decided here
 *    through the engine (itsm.approval:decide, reason required);
 *  - waiting runs: workflow instances in status "waiting". Waiting
 *    does NOT prove an approval is pending — a run may wait on a
 *    signal or timer — so they are labelled "Waiting run", never
 *    "waiting for approval", and the only actions are delivering a
 *    named signal or cancelling. A workflow can never approve
 *    itself (NEVER list); deciding is a human engine action. */

type ApprovalRow =
  | { kind: "approval"; key: string; approval: GenericApproval }
  | { kind: "waiting"; key: string; instance: WorkflowInstance };

function ApprovalsQueue({ waiting, instancesError, approvals, approvalsError, canSignal, canManage, reload, notify }: {
  waiting: WorkflowInstance[];
  instancesError: string | null;
  approvals: GenericApproval[];
  approvalsError: string | null;
  canSignal: boolean;
  canManage: boolean;
  reload: () => Promise<void>;
  notify: (kind: "success" | "error", message: string) => void;
}) {
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState<"all" | ApprovalRow["kind"]>("all");
  const [selected, setSelected] = useState<string | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState(true);
  const [focus, setFocus] = useState(() => {
    try { return localStorage.getItem("studio-approvals-focus") === "1"; } catch { return false; }
  });
  const toggleFocus = () => setFocus((f) => {
    try { localStorage.setItem("studio-approvals-focus", f ? "0" : "1"); } catch { /* session only */ }
    return !f;
  });
  // Focus collapses only the inspector; queue, search, filter and
  // selection stay exactly as the user left them.
  const inspectorShown = inspectorOpen && !focus;
  const [reason, setReason] = useState("");
  const [signalName, setSignalName] = useState("");
  const [confirm, setConfirm] = useState<
    | { action: "approve" | "reject"; approval: GenericApproval; stepIndex: number }
    | { action: "cancel"; instance: WorkflowInstance }
    | { action: "signal"; instance: WorkflowInstance; name: string }
    | null
  >(null);
  const [stepIndex, setStepIndex] = useState(0);
  // Linked-record context, fetched per inspected approval. The
  // queue row alone (type + number) is not enough to decide on:
  // title/state/requester come from the record itself, and until
  // they are known the SoD principal is unknown => deciding is
  // disabled (fail-closed, mirroring the engine).
  type RecordContext = {
    title: string; state: string; principalLabel: string;
    principal: string | null; route: string;
  };
  const [recordCtx, setRecordCtx] = useState<
    | { forId: string; status: "loading" }
    | { forId: string; status: "error"; message: string }
    | { forId: string; status: "ok"; ctx: RecordContext }
    | null
  >(null);
  const [busy, setBusy] = useState(false);
  // Generic approvals list/decide need itsm.approval:decide in the
  // engine. Design preview evaluates no permissions and performs
  // no mutation, so deciding is inert there, never faked.
  const canDecide = !isDesignPreview && hasPermission("itsm.approval:decide");

  useEffect(() => {
    if (!inspectorShown) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setInspectorOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [inspectorShown]);

  const pending = approvals.filter((a) => a.state === "pending");
  const rows = useMemo<ApprovalRow[]>(() => [
    ...pending.map((approval): ApprovalRow => ({ kind: "approval", key: `approval:${approval.id}`, approval })),
    ...waiting.map((instance): ApprovalRow => ({ kind: "waiting", key: `waiting:${instance.id}`, instance })),
  ], [pending, waiting]);
  const q = query.trim().toLowerCase();
  const rowText = (r: ApprovalRow) => r.kind === "approval"
    ? `${r.approval.recordType} ${r.approval.recordNumber ?? ""} ${r.approval.recordId} ${r.approval.policyType} ${r.approval.requestedBy}`
    : `${r.instance.id} ${r.instance.definitionId} ${r.instance.currentStep ?? ""} ${r.instance.startedBy}`;
  const visible = rows.filter((r) =>
    (kind === "all" || r.kind === kind) && (!q || rowText(r).toLowerCase().includes(q)));
  const inspected = rows.find((r) => r.key === selected) ?? visible[0] ?? null;
  const inspectedApproval = inspected?.kind === "approval" ? inspected.approval : null;

  useEffect(() => {
    if (!inspectedApproval) { setRecordCtx(null); return; }
    const a = inspectedApproval;
    // Sequential/single decide the engine's current step;
    // parallel/quorum the caller names the step (stepIndex IPC).
    setStepIndex(a.policyType === "parallel" || a.policyType === "quorum" ? 0 : a.currentStep);
    setRecordCtx({ forId: a.id, status: "loading" });
    let live = true;
    const route = a.recordType === "problem" ? `/app/problems/${a.recordNumber ?? a.recordId}`
      : a.recordType === "request" ? `/app/requests/${a.recordNumber ?? a.recordId}`
      : `/app/knowledge/${a.recordNumber ?? a.recordId}`;
    const fetchCtx = async (): Promise<RecordContext> => {
      if (a.recordType === "problem") {
        const r = await getApi().getProblem({ id: a.recordId });
        if (!r.ok) throw new Error(r.error.message);
        return { title: r.data.title, state: `${r.data.lifecycleState} · approval ${r.data.approvalState}`,
          principalLabel: "Created by (SoD principal)", principal: r.data.createdBy || null, route };
      }
      if (a.recordType === "request") {
        const r = await getApi().getRequest({ id: a.recordId });
        if (!r.ok) throw new Error(r.error.message);
        return { title: r.data.title, state: `${r.data.lifecycleState} · approval ${r.data.approvalState}`,
          principalLabel: "Requester (SoD principal)", principal: r.data.requesterId || null, route };
      }
      const r = await getApi().getKnowledgeArticle({ id: a.recordId });
      if (!r.ok) throw new Error(r.error.message);
      return { title: r.data.revision.title, state: `${r.data.state} · v${r.data.currentVersion}`,
        principalLabel: "Author (SoD principal)", principal: r.data.revision.authorId || null, route };
    };
    fetchCtx()
      .then((ctx) => { if (live) setRecordCtx({ forId: a.id, status: "ok", ctx }); })
      .catch((e: unknown) => {
        if (live) setRecordCtx({ forId: a.id, status: "error",
          message: e instanceof Error ? e.message : "record unavailable" });
      });
    return () => { live = false; };
    // Refetch only when the inspected approval changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [inspectedApproval?.id]);

  const policySteps = (a: GenericApproval): Array<Record<string, unknown>> => {
    const steps = (a.policy as { steps?: unknown }).steps;
    return Array.isArray(steps) ? steps.filter((x): x is Record<string, unknown> =>
      typeof x === "object" && x !== null) : [];
  };
  const stepDeciders = (a: GenericApproval, i: number): string => {
    const d = (policySteps(a)[i]?.deciders ?? {}) as { roles?: unknown; users?: unknown };
    const roles = Array.isArray(d.roles) ? d.roles.filter((x) => typeof x === "string") : [];
    const users = Array.isArray(d.users) ? d.users.filter((x) => typeof x === "string") : [];
    const parts = [...users, ...roles.map((r) => `role:${r}`)];
    return parts.length ? parts.join(", ") : "unknown";
  };
  // SoD gate: unknown principal (context loading/failed/missing,
  // problem included) or principal == me => cannot decide here.
  const me = getCurrentSession()?.username ?? null;
  const ctxFor = inspectedApproval && recordCtx?.forId === inspectedApproval.id ? recordCtx : null;
  const sodBlock: string | null = !inspectedApproval ? null
    : !ctxFor || ctxFor.status === "loading"
      ? "Record context is still loading, so the SoD principal is unknown — deciding is disabled until it is known (fail-closed)."
      : ctxFor.status === "error"
        ? `Record context unavailable (${ctxFor.message}), so the SoD principal is unknown — deciding is disabled (fail-closed). Open the record or refresh.`
        : !ctxFor.ctx.principal
          ? "The record names no requester/creator/author, so the SoD principal is unknown — deciding is disabled (fail-closed)."
          : me !== null && ctxFor.ctx.principal === me
            ? "SoD: you are this record's requester/creator/author, so you cannot decide its approval."
            : null;
  const stepsKnown = inspectedApproval ? policySteps(inspectedApproval).length > 0 : false;

  // Reconcile: await the silent reload (which awaits approvals +
  // instances) BEFORE reporting success, so the queue the user
  // sees next is engine truth, not the pre-decision snapshot.
  const reconcile = async (done: string) => {
    try {
      await reload();
      notify("success", `${done} Queue refreshed from the engine.`);
    } catch {
      notify("error", `${done} But refreshing the queue failed — its state is unknown here; use Refresh.`);
    }
  };
  const decide = async () => {
    if (!confirm || (confirm.action !== "approve" && confirm.action !== "reject")) return;
    const { approval, action, stepIndex: step } = confirm;
    setBusy(true);
    const res = await getApi().decideGenericApproval({
      approvalId: approval.id, decision: action, reason: reason.trim(), stepIndex: step, expectedVersion: approval.version,
    });
    setConfirm(null);
    if (!res.ok) { setBusy(false); notify("error", res.error.message); return; }
    setReason("");
    const outcome = res.data.outcome
      ? ` Final outcome: ${res.data.outcome}.`
      : res.data.state === "pending"
        ? ` Approval still pending (now step ${res.data.currentStep + 1}).`
        : ` Approval is now ${res.data.state}.`;
    await reconcile(`Decision recorded by the engine: ${action} on step ${step + 1}.${outcome}`);
    setBusy(false);
  };
  const cancelRun = async () => {
    if (!confirm || confirm.action !== "cancel") return;
    setBusy(true);
    const res = await getApi().cancelWorkflow({
      instanceId: confirm.instance.id, reason: "cancelled from Automation Studio approvals",
    });
    setConfirm(null);
    if (!res.ok) { setBusy(false); notify("error", res.error.message); return; }
    await reconcile("Run cancelled.");
    setBusy(false);
  };
  const deliverSignal = async () => {
    if (!confirm || confirm.action !== "signal") return;
    const { instance, name } = confirm;
    setBusy(true);
    const res = await getApi().signalWorkflow({ instanceId: instance.id, name });
    setConfirm(null);
    if (!res.ok) { setBusy(false); notify("error", res.error.message); return; }
    setSignalName("");
    await reconcile(`Signal "${name}" delivered; run is ${res.data.status}.`);
    setBusy(false);
  };

  return (
    <div className={`studio-view studio--approvals${focus ? " studio--approvals-focus" : ""}`}>
      <div className="studio-approvals-head">
        <div className="studio-approvals-title">
          <strong>Approvals</strong>
          <span className="studio-approvals-crumb">
            {approvalsError ? "Generic approvals unknown" : `${pending.length} pending generic approval${pending.length === 1 ? "" : "s"}`}
            {" · "}
            {instancesError ? "waiting runs unknown" : `${waiting.length} waiting run${waiting.length === 1 ? "" : "s"}`}
          </span>
        </div>
        <div className="studio-approvals-actions">
          <Button variant="ghost" aria-pressed={inspectorShown}
            onClick={() => { if (focus) toggleFocus(); setInspectorOpen((o) => !o); }}>
            Inspector
          </Button>
          <Button variant="ghost" aria-pressed={focus} onClick={toggleFocus}>
            {focus ? "Exit focus" : "Focus"}
          </Button>
          <Button variant="ghost" onClick={() => void reload()}>Refresh</Button>
          <Button variant="ghost" onClick={() => navigate("/app/studio/runs")}>Open Runs</Button>
        </div>
      </div>

      <p className="studio-sub">
        Generic approvals are decided here through the engine — a workflow can never approve
        itself. Waiting runs are listed separately: a waiting run may be paused on a signal or
        timer, so waiting is not proof an approval is pending, and delivering a signal is not
        an approval decision.
        {isDesignPreview
          ? " Design preview: permissions are not evaluated and no decision, signal or cancel is performed here."
          : ""}
      </p>
      {approvalsError ? (
        <p className="studio-sub" role="alert">
          Generic approvals unavailable: {approvalsError}. How many approvals are pending is
          unknown here — not zero. Listing and deciding need itsm.approval:decide; the engine
          remains authoritative. Refresh to retry.
        </p>
      ) : null}
      {instancesError ? (
        <p className="studio-sub" role="alert">
          Waiting runs unavailable: {instancesError}. Which runs are waiting is unknown here —
          not “no runs waiting”. Refresh to retry.
        </p>
      ) : null}

      <div className="studio-approvals-toolbar">
        <input className="studio-search" placeholder="Search record, policy, workflow, step, person…"
          value={query} onChange={(e) => setQuery(e.target.value)}
          aria-label="Search approvals queue" />
        <select className="studio-select" value={kind}
          onChange={(e) => setKind(e.target.value as typeof kind)}
          aria-label="Filter by queue kind">
          <option value="all">All queue items</option>
          <option value="approval">Generic approvals</option>
          <option value="waiting">Waiting runs</option>
        </select>
        <span className="studio-sub">{visible.length} of {rows.length} shown</span>
      </div>

      <div className={`studio-approvals-layout${inspectorShown ? "" : " inspector-collapsed"}`}>
        <div className="studio-approvals-ledger">
          <table className="data-table">
            <thead><tr><th>Item</th><th>Kind</th><th>Requested / started</th><th>By</th></tr></thead>
            <tbody>
              {visible.map((r, idx) => (
                <tr key={r.key} data-selected={inspected?.key === r.key}
                  tabIndex={0} aria-selected={inspected?.key === r.key}
                  aria-label={r.kind === "approval"
                    ? `Generic approval ${r.approval.recordType} ${r.approval.recordNumber ?? r.approval.recordId}`
                    : `Waiting run ${r.instance.definitionId}`}
                  onClick={() => setSelected(r.key)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault(); setSelected(r.key); setInspectorOpen(true);
                    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                      e.preventDefault();
                      const next = visible[idx + (e.key === "ArrowDown" ? 1 : -1)];
                      if (next) {
                        setSelected(next.key);
                        const el = e.currentTarget.parentElement?.children[
                          idx + (e.key === "ArrowDown" ? 1 : -1)];
                        if (el instanceof HTMLElement) el.focus();
                      }
                    }
                  }}>
                  <td>
                    {r.kind === "approval" ? (
                      <><strong>{r.approval.recordType} {r.approval.recordNumber ?? r.approval.recordId}</strong>
                        <div className="studio-sub">{r.approval.policyType} · step {r.approval.currentStep}</div></>
                    ) : (
                      <><strong>{r.instance.definitionId} v{r.instance.definitionVersion}</strong>
                        <div className="studio-sub">run <code>{r.instance.id.slice(0, 8)}…</code> · step <code>{r.instance.currentStep ?? "—"}</code></div></>
                    )}
                  </td>
                  <td>
                    {r.kind === "approval"
                      ? <Badge tone="warning">Generic approval</Badge>
                      : <Badge tone="info">Waiting run</Badge>}
                  </td>
                  <td>{formatDateTime(r.kind === "approval" ? r.approval.requestedAt : r.instance.createdAt)}</td>
                  <td>{r.kind === "approval" ? r.approval.requestedBy : r.instance.startedBy}</td>
                </tr>
              ))}
            </tbody>
          </table>
          {visible.length === 0 ? (
            <p className="studio-sub">
              {rows.length === 0
                ? approvalsError || instancesError
                  ? "Nothing can be shown — at least one source is unavailable above, so an empty queue is not proven."
                  : "Queue is empty: no pending generic approvals and no waiting runs."
                : "No queue items match the current search/filter."}
            </p>
          ) : null}
        </div>

        {inspectorShown ? (
          <aside className="studio-approvals-inspector" aria-label="Queue item inspector">
            {inspected?.kind === "approval" ? (
              <>
                <div className="studio-approvals-inspector-head">
                  <strong>{inspected.approval.recordType} {inspected.approval.recordNumber ?? inspected.approval.recordId}</strong>
                  <Badge tone="warning">Pending</Badge>
                </div>
                <details className="studio-approvals-fold" open>
                  <summary>Details</summary>
                  <dl className="studio-kv">
                    <dt>Approval id</dt><dd><code>{inspected.approval.id}</code></dd>
                    <dt>Record</dt><dd>{inspected.approval.recordType} <code>{inspected.approval.recordId}</code></dd>
                    <dt>Policy</dt><dd>{inspected.approval.policyType} · step {inspected.approval.currentStep}</dd>
                    <dt>Requested by</dt><dd>{inspected.approval.requestedBy}</dd>
                    <dt>Requested</dt><dd>{formatDateTime(inspected.approval.requestedAt)}</dd>
                    <dt>Expires</dt><dd>{inspected.approval.expiresAt ? formatDateTime(inspected.approval.expiresAt) : "—"}</dd>
                    <dt>Decisions so far</dt><dd>{inspected.approval.decisions.length}</dd>
                  </dl>
                </details>
                <details className="studio-approvals-fold" open>
                  <summary>Record context</summary>
                  {!ctxFor || ctxFor.status === "loading" ? (
                    <p className="studio-sub">Loading the linked {inspected.approval.recordType} record…</p>
                  ) : ctxFor.status === "error" ? (
                    <p className="studio-sub" role="alert">
                      Linked record unavailable: {ctxFor.message}. Its context and SoD
                      principal are unknown here — not assumed safe.
                    </p>
                  ) : (
                    <dl className="studio-kv">
                      <dt>Title</dt><dd>{ctxFor.ctx.title}</dd>
                      <dt>Record state</dt><dd>{ctxFor.ctx.state}</dd>
                      <dt>{ctxFor.ctx.principalLabel}</dt>
                      <dd>{ctxFor.ctx.principal ?? "unknown"}</dd>
                    </dl>
                  )}
                  {ctxFor?.status === "ok" ? (
                    <div className="studio-approvals-inspector-actions">
                      <Button variant="ghost" onClick={() => navigate(ctxFor.ctx.route)}>
                        Open record
                      </Button>
                    </div>
                  ) : null}
                </details>
                <details className="studio-approvals-fold" open>
                  <summary>Decision</summary>
                  <p className="studio-sub">
                    Deciding is a human engine action (itsm.approval:decide); the workflow that
                    requested it can never approve itself. A reason is required and recorded.
                    {!canDecide && !isDesignPreview
                      ? " Your role lacks itsm.approval:decide, so deciding is disabled here; the engine would refuse it."
                      : ""}
                  </p>
                  <p className="studio-sub">
                    Consequence: your decision is immutable for this step.{" "}
                    {inspected.approval.policyType === "single"
                      ? "This single-step policy finishes on your decision."
                      : inspected.approval.policyType === "sequential"
                        ? "Approve advances to the next step (or finishes on the last); reject finishes the approval as rejected."
                        : inspected.approval.policyType === "parallel"
                          ? "Every step must approve; any reject finishes the approval as rejected."
                          : "The approval finishes approved once the quorum threshold is met, or rejected once it can no longer be met."}{" "}
                    {inspected.approval.recordType === "request"
                      ? "A final outcome is mirrored onto the request (approved/rejected)."
                      : inspected.approval.recordType === "knowledge"
                        ? "A final outcome is recorded on the approval only; publishing the article stays a separate explicit step."
                        : "A final outcome is recorded on the approval; the problem record itself is not transitioned by deciding."}
                  </p>
                  {sodBlock ? <p className="studio-sub" role="alert">{sodBlock}</p> : null}
                  {!stepsKnown ? (
                    <p className="studio-sub" role="alert">
                      Policy steps are unknown here, so no step can be named — deciding is
                      disabled (fail-closed).
                    </p>
                  ) : inspected.approval.policyType === "parallel" ||
                      inspected.approval.policyType === "quorum" ? (
                    <label className="studio-field"><span>Step you are deciding (stepIndex)</span>
                      <select className="studio-select" value={stepIndex}
                        onChange={(e) => setStepIndex(Number(e.target.value))}
                        aria-label="Approval step index">
                        {policySteps(inspected.approval).map((_, i) => (
                          <option key={i} value={i}>
                            Step {i + 1} — deciders: {stepDeciders(inspected.approval, i)}
                            {inspected.approval.decisions.some((d) => d.stepIndex === i)
                              ? ` · ${inspected.approval.decisions.filter((d) => d.stepIndex === i).length} decision(s) recorded`
                              : ""}
                          </option>
                        ))}
                      </select>
                    </label>
                  ) : (
                    <p className="studio-sub">
                      Deciding step {inspected.approval.currentStep + 1} of{" "}
                      {policySteps(inspected.approval).length} — deciders:{" "}
                      {stepDeciders(inspected.approval, inspected.approval.currentStep)}.
                    </p>
                  )}
                  <label className="studio-field"><span>Decision reason (required)</span>
                    <input value={reason} onChange={(e) => setReason(e.target.value)}
                      placeholder="why this decision" aria-label="Decision reason" />
                  </label>
                  <div className="studio-approvals-inspector-actions">
                    <Button variant="primary" disabled={!canDecide || !reason.trim() || busy || !!sodBlock || !stepsKnown}
                      onClick={() => setConfirm({ action: "approve", approval: inspected.approval, stepIndex })}>
                      Approve…
                    </Button>
                    <Button variant="ghost" disabled={!canDecide || !reason.trim() || busy || !!sodBlock || !stepsKnown}
                      onClick={() => setConfirm({ action: "reject", approval: inspected.approval, stepIndex })}>
                      Reject…
                    </Button>
                  </div>
                </details>
              </>
            ) : inspected?.kind === "waiting" ? (
              <>
                <div className="studio-approvals-inspector-head">
                  <strong>{inspected.instance.definitionId} v{inspected.instance.definitionVersion}</strong>
                  <Badge tone="info">Waiting</Badge>
                </div>
                <details className="studio-approvals-fold" open>
                  <summary>Details</summary>
                  <dl className="studio-kv">
                    <dt>Run id</dt><dd><code>{inspected.instance.id}</code></dd>
                    <dt>Current step</dt><dd><code>{inspected.instance.currentStep ?? "—"}</code></dd>
                    <dt>Started by</dt><dd>{inspected.instance.startedBy}</dd>
                    <dt>Started</dt><dd>{formatDateTime(inspected.instance.createdAt)}</dd>
                    <dt>Trigger event</dt><dd><code>{inspected.instance.triggerEventId}</code></dd>
                  </dl>
                  <p className="studio-sub">
                    This run is waiting — that alone does not prove an approval is pending; it
                    may be paused on a signal or timer. Inspect it in Runs for steps, timers
                    and signals.
                  </p>
                </details>
                <details className="studio-approvals-fold" open>
                  <summary>Signal / cancel</summary>
                  <p className="studio-sub">
                    Delivering a named signal resumes a run waiting on that signal; it is not
                    an approval decision and records no approval. Consequence: the run may
                    immediately execute its next steps, including device or ticket actions the
                    workflow defines — only deliver a signal you intend to release. Signal
                    needs workflow:signal; cancel needs workflow:manage.
                  </p>
                  <label className="studio-field"><span>Signal name</span>
                    <input value={signalName} onChange={(e) => setSignalName(e.target.value)}
                      placeholder="e.g. change-decision" aria-label="Signal name" />
                  </label>
                  <div className="studio-approvals-inspector-actions">
                    <Button variant="primary"
                      disabled={isDesignPreview || !canSignal || !signalName.trim() || busy}
                      onClick={() => setConfirm({
                        action: "signal", instance: inspected.instance, name: signalName.trim(),
                      })}>
                      Deliver signal…
                    </Button>
                    <Button variant="ghost" disabled={isDesignPreview || !canManage || busy}
                      onClick={() => setConfirm({ action: "cancel", instance: inspected.instance })}>
                      Cancel run…
                    </Button>
                    <Button variant="ghost" onClick={() => navigate("/app/studio/runs")}>
                      Inspect in Runs
                    </Button>
                  </div>
                </details>
              </>
            ) : (
              <p className="studio-sub">Select a queue item to inspect it.</p>
            )}
          </aside>
        ) : (
          <button type="button" className="studio-approvals-rail"
            aria-expanded={false} aria-label="Expand inspector"
            onClick={() => { if (focus) toggleFocus(); setInspectorOpen(true); }}>
            <span aria-hidden="true">‹</span>
            <span className="studio-approvals-rail-label">Inspector</span>
          </button>
        )}
      </div>

      <ConfirmDialog
        open={confirm !== null}
        title={confirm?.action === "cancel"
          ? "Cancel this waiting run?"
          : confirm?.action === "signal"
            ? `Deliver signal "${confirm.name}"?`
            : confirm ? `${confirm.action === "approve" ? "Approve" : "Reject"} step ${confirm.stepIndex + 1} of this generic approval?` : ""}
        description={confirm?.action === "cancel"
          ? `Run ${confirm.instance.id.slice(0, 8)}… (${confirm.instance.definitionId} v${confirm.instance.definitionVersion}) will be cancelled by the engine and will not resume. Compensation, if the workflow defines it, is the engine's to run. This is not an approval decision.`
          : confirm?.action === "signal"
            ? `Signal "${confirm.name}" will be delivered to run ${confirm.instance.id.slice(0, 8)}… (${confirm.instance.definitionId} v${confirm.instance.definitionVersion}, waiting at ${confirm.instance.currentStep ?? "—"}). If the run is waiting on this signal it resumes immediately and may execute its next steps, including device or ticket actions. This records no approval decision.`
            : confirm
              ? `${confirm.approval.recordType} ${confirm.approval.recordNumber ?? confirm.approval.recordId} (${confirm.approval.policyType} policy) — your ${confirm.action} on step ${confirm.stepIndex + 1} is recorded immutably with your reason. ${confirm.approval.policyType === "single" ? "This finishes the approval." : confirm.action === "reject" && confirm.approval.policyType !== "quorum" ? "A reject finishes the approval as rejected." : "The approval may stay pending until the remaining steps/quorum resolve."} The engine applies the policy outcome; this page does not decide anything itself.`
              : ""}
        confirmLabel={confirm?.action === "cancel" ? "Cancel run"
          : confirm?.action === "signal" ? "Deliver signal"
          : confirm?.action === "approve" ? "Approve" : "Reject"}
        danger={confirm?.action === "reject" || confirm?.action === "cancel"}
        onConfirm={() => {
          if (confirm?.action === "cancel") void cancelRun();
          else if (confirm?.action === "signal") void deliverSignal();
          else void decide();
        }}
        onCancel={() => setConfirm(null)}
      />
    </div>
  );
}

/** Raw engine error text can embed inputs/outputs/paths — never
 *  shown in Runs. Only a safe category + stable code. */
function safeRunError(error: { code?: string; message?: string }): string {
  const code = error.code && /^[A-Z][A-Z0-9_]*$/.test(error.code) ? error.code : null;
  const base = code === "PERMISSION_DENIED"
    ? "Permission denied — your role cannot do this; the engine refused it."
    : code === "CONFLICT" || code === "VERSION_CONFLICT"
      ? "Conflict — the run changed since it was read. Refresh and retry."
      : code === "NOT_FOUND"
        ? "Not found — the engine has no such run. Refresh."
        : "The engine refused or could not complete this. Refresh; if it persists, check engine logs.";
  return code ? `${base} (${code})` : base;
}

/* ---------------- Runs #46 ----------------
 * Scoped ledger + inspector. Real engine instances only: a run's
 * status is whatever the engine recorded — unknown statuses fail
 * closed (labelled unknown, no actions), never green, and waiting
 * is not proof an approval is
 * pending. Start/advance/cancel/signal/check-step are real
 * executions (device/ticket actions may run), so every one is
 * confirmed with its consequence, never optimistic, and success
 * is reported only after an awaited reload + detail refetch. */

type RunConfirm =
  | { action: "start"; definition: WorkflowDefinition; idempotencyKey: string }
  | { action: "advance"; instance: WorkflowInstance }
  | { action: "cancel"; instance: WorkflowInstance }
  | { action: "signal"; instance: WorkflowInstance; name: string }
  | { action: "check"; instance: WorkflowInstance; stepKey: string; outcome: "completed" | "failed" | "retry" };

const RUN_TERMINAL = ["completed", "failed", "cancelled"];

function RunsLedger({ definitions, instances, instancesError, canManage, canSignal, reload, notify }: {
  definitions: WorkflowDefinition[];
  instances: WorkflowInstance[];
  instancesError: string | null;
  canManage: boolean;
  canSignal: boolean;
  reload: () => Promise<void>;
  notify: (kind: "success" | "error", message: string) => void;
}) {
  const [query, setQuery] = useState("");
  const [status, setStatus] = useState("all");
  const [selected, setSelected] = useState<string | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState(true);
  const [focus, setFocus] = useState(() => {
    try { return localStorage.getItem("studio-runs-focus") === "1"; } catch { return false; }
  });
  const toggleFocus = () => setFocus((f) => {
    try { localStorage.setItem("studio-runs-focus", f ? "0" : "1"); } catch { /* session only */ }
    return !f;
  });
  const inspectorShown = inspectorOpen && !focus;
  const [detail, setDetail] = useState<
    | { forId: string; status: "loading" }
    | { forId: string; status: "error"; message: string }
    | { forId: string; status: "ok"; data: WorkflowInstanceDetail }
    | null
  >(null);
  const [startId, setStartId] = useState("");
  const [startInput, setStartInput] = useState("{}");
  const [delegation, setDelegation] = useState({ executor: "", changeId: "", expiresAt: "" });
  const [signalName, setSignalName] = useState("");
  const [cancelReason, setCancelReason] = useState("");
  const [confirm, setConfirm] = useState<RunConfirm | null>(null);
  const [busy, setBusy] = useState(false);
  // One idempotency token per start intent: minted when the user
  // asks to start, reused across confirm retries / ambiguous
  // failures for the identical definition+input+delegation, and
  // cleared only after the engine acknowledges the start. A retry
  // therefore returns the existing run (duplicate), never a second.
  const pendingStart = useRef<{ fingerprint: string; idempotencyKey: string } | null>(null);
  // Design preview evaluates no permissions and performs no
  // execution, so every mutation is inert there, never faked.
  const mayManage = !isDesignPreview && canManage;
  const maySignal = !isDesignPreview && canSignal;

  useEffect(() => {
    if (!inspectorShown) return;
    const onKey = (e: KeyboardEvent) => { if (e.key === "Escape") setInspectorOpen(false); };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [inspectorShown]);

  const sorted = useMemo(
    () => [...instances].sort((a, b) => b.createdAt.localeCompare(a.createdAt) || b.id.localeCompare(a.id)),
    [instances],
  );
  const statuses = useMemo(() => [...new Set(sorted.map((i) => i.status))].sort(), [sorted]);
  const q = query.trim().toLowerCase();
  const visible = sorted.filter((i) =>
    (status === "all" || i.status === status) &&
    (!q || `${i.id} ${i.definitionId} ${i.currentStep ?? ""} ${i.startedBy}`.toLowerCase().includes(q)));
  const inspected = sorted.find((i) => i.id === selected) ?? visible[0] ?? null;
  const detailFor = inspected && detail?.forId === inspected.id ? detail : null;
  const knownStatus = inspected
    ? (WORKFLOW_INSTANCE_STATUSES as readonly string[]).includes(inspected.status)
    : false;
  const unknownStatus = inspected !== null && !knownStatus;
  const terminal = inspected ? RUN_TERMINAL.includes(inspected.status) : true;
  // Fail closed: only running/waiting are actionable; unknown and
  // terminal statuses disable advance/signal/cancel/check alike.
  const actionable = inspected !== null && (inspected.status === "running" || inspected.status === "waiting");
  const startDef = definitions.find((d) => d.id === startId) ?? null;

  const fetchDetail = useCallback(async (id: string) => {
    setDetail({ forId: id, status: "loading" });
    const res = await getApi().describeWorkflow(id);
    if (!res.ok) setDetail({ forId: id, status: "error", message: safeRunError(res.error) });
    else setDetail({ forId: id, status: "ok", data: res.data });
    return res.ok;
  }, []);
  useEffect(() => {
    if (inspected) void fetchDetail(inspected.id);
    else setDetail(null);
    // Refetch only when the inspected run changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [inspected?.id]);

  // Awaited reconcile: reload ledger AND refetch detail before
  // reporting success, so what the user sees is engine truth.
  const reconcile = async (done: string, id?: string) => {
    try {
      await reload();
      if (id) await fetchDetail(id);
      notify("success", `${done} Ledger refreshed from the engine.`);
    } catch {
      notify("error", `${done} But refreshing failed — run state is unknown here; use Refresh.`);
    }
  };
  const run = async (fn: () => Promise<{ ok: true; data: WorkflowInstance } | { ok: false; error: { code?: string; message: string } }>, done: (i: WorkflowInstance) => string) => {
    setBusy(true);
    const res = await fn();
    setConfirm(null);
    if (!res.ok) { setBusy(false); notify("error", safeRunError(res.error)); return false; }
    setSelected(res.data.id);
    await reconcile(done(res.data), res.data.id);
    setBusy(false);
    return true;
  };
  const doConfirm = () => {
    if (!confirm || busy) return;
    if (confirm.action === "start") {
      const input = parseObject(startInput);
      if (!input.ok) { setConfirm(null); notify("error", `Input: ${input.error}`); return; }
      const filled = delegation.executor || delegation.changeId || delegation.expiresAt;
      void (async () => {
        const ok = await run(() => getApi().startWorkflow({
          definitionId: confirm.definition.id,
          idempotencyKey: confirm.idempotencyKey,
          ...(startInput.trim() !== "{}" ? { input: input.value } : {}),
          ...(filled ? { delegation } : {}),
        }), (i) => i.duplicate
          ? `That start was already recorded — existing run ${i.id.slice(0, 8)}… (${instanceStatusLabel(i.status)}); no second run was created.`
          : `Run ${i.id.slice(0, 8)}… started (${instanceStatusLabel(i.status)}).`);
        // Clear only on acknowledgement; on failure the same token
        // is reused if the user retries this exact start.
        if (ok && pendingStart.current?.idempotencyKey === confirm.idempotencyKey)
          pendingStart.current = null;
      })();
    } else if (confirm.action === "advance") {
      void run(() => getApi().advanceWorkflow(confirm.instance.id),
        (i) => `Advanced; run is ${instanceStatusLabel(i.status)}.`);
    } else if (confirm.action === "cancel") {
      void run(() => getApi().cancelWorkflow({ instanceId: confirm.instance.id, reason: cancelReason.trim() }),
        () => "Run cancelled.");
    } else if (confirm.action === "signal") {
      // Name only — no signal payload is accepted or sent from Runs,
      // so no arbitrary/secret-shaped data rides the signal.
      void run(() => getApi().signalWorkflow({
        instanceId: confirm.instance.id, name: confirm.name,
      }), (i) => `Signal "${confirm.name}" delivered; run is ${instanceStatusLabel(i.status)}.`);
    } else if (confirm.action === "check") {
      void run(() => getApi().checkWorkflowStep({
        instanceId: confirm.instance.id, stepKey: confirm.stepKey, outcome: confirm.outcome,
      }), (i) => `Step ${confirm.stepKey} checked: ${confirm.outcome}; run is ${instanceStatusLabel(i.status)}.`);
    }
  };
  const requestStart = () => {
    if (!startDef) { notify("error", "Choose an enabled definition first."); return; }
    if (!startDef.enabled) { notify("error", `"${startDef.id}" is disabled — the engine refuses to start a disabled definition. Enable it in Library first.`); return; }
    const input = parseObject(startInput);
    if (!input.ok) { notify("error", `Input: ${input.error}`); return; }
    const filled = delegation.executor || delegation.changeId || delegation.expiresAt;
    if (filled && !(delegation.executor && delegation.changeId && delegation.expiresAt)) {
      notify("error", "Delegation needs executor, changeId and expiresAt — partial delegation fails closed.");
      return;
    }
    const fingerprint = JSON.stringify({
      definitionId: startDef.id, version: startDef.version,
      input: input.value, delegation: filled ? delegation : null,
    });
    if (pendingStart.current?.fingerprint !== fingerprint)
      pendingStart.current = { fingerprint, idempotencyKey: `manual-${newIdempotencyKey()}` };
    setConfirm({ action: "start", definition: startDef, idempotencyKey: pendingStart.current.idempotencyKey });
  };

  const badge = (s: string) => (
    <Badge tone={s === "completed" ? "ok" : s === "failed" || s === "cancelled" ? "danger"
      : s === "waiting" ? "warning" : s === "running" ? "info" : "muted"}>
      {instanceStatusLabel(s)}
    </Badge>
  );

  return (
    <div className={`studio-view studio--runs${focus ? " studio--runs-focus" : ""}`}>
      <div className="studio-runs-head">
        <div className="studio-runs-title">
          <strong>Runs</strong>
          <span className="studio-runs-crumb">
            {instancesError ? "Runs unknown" : `${instances.length} run${instances.length === 1 ? "" : "s"} (latest 100)`}
          </span>
        </div>
        <div className="studio-runs-actions">
          <Button variant="ghost" aria-pressed={inspectorShown}
            onClick={() => { if (focus) toggleFocus(); setInspectorOpen((o) => !o); }}>Inspector</Button>
          <Button variant="ghost" aria-pressed={focus} onClick={toggleFocus}>
            {focus ? "Exit focus" : "Focus"}
          </Button>
          <Button variant="ghost" onClick={() => void reload()}>Refresh</Button>
          <Button variant="ghost" onClick={() => navigate("/app/studio")}>Open Builder</Button>
        </div>
      </div>

      <p className="studio-sub">
        Real engine instances, latest 100 — not an all-time count. A waiting run may be paused
        on a signal or timer; waiting is not proof an approval is pending, and delivering a
        signal records no approval. Start, advance, signal and step-check can execute real
        device or ticket actions, so each asks first.
        {isDesignPreview ? " Design preview: permissions are not evaluated and no run is started, advanced, signalled or cancelled here." : ""}
      </p>
      {instancesError ? (
        <p className="studio-sub" role="alert">
          Runs unavailable: {instancesError}. Which runs exist is unknown here — not “no runs”.
          Refresh to retry.
        </p>
      ) : null}

      <details className="studio-runs-start" open>
        <summary>Start a run</summary>
        <div className="studio-runs-start-grid">
          <label className="studio-field"><span>Definition (enabled only can start)</span>
            <select className="studio-select" value={startId} onChange={(e) => setStartId(e.target.value)}
              aria-label="Definition to start">
              <option value="">— choose definition —</option>
              {definitions.map((d) => (
                <option key={d.id} value={d.id} disabled={!d.enabled}>
                  {d.id} v{d.version}{d.enabled ? "" : " (disabled)"}
                </option>
              ))}
            </select>
          </label>
          <label className="studio-field"><span>Input (JSON object)</span>
            <textarea rows={3} value={startInput} onChange={(e) => setStartInput(e.target.value)} />
          </label>
          <label className="studio-field"><span>Delegation executor (optional, all three or none)</span>
            <input value={delegation.executor} onChange={(e) => setDelegation({ ...delegation, executor: e.target.value })} />
          </label>
          <label className="studio-field"><span>Delegation change id</span>
            <input value={delegation.changeId} onChange={(e) => setDelegation({ ...delegation, changeId: e.target.value })} />
          </label>
          <label className="studio-field"><span>Delegation expiresAt (RFC3339)</span>
            <input value={delegation.expiresAt} onChange={(e) => setDelegation({ ...delegation, expiresAt: e.target.value })} />
          </label>
        </div>
        <p className="studio-sub">
          Relay steps run only under a human delegation for one change until expiry;
          absent/mismatched/expired delegation fails closed. Starting needs workflow:manage
          {!mayManage && !isDesignPreview ? " — your role lacks it, so starting is disabled here; the engine would refuse it" : ""}.
        </p>
        <Button variant="primary" disabled={!mayManage || busy || !startDef} onClick={requestStart}>
          Start run…
        </Button>
      </details>

      <div className="studio-runs-toolbar">
        <input className="studio-search" placeholder="Search run, workflow, step, person…"
          value={query} onChange={(e) => setQuery(e.target.value)} aria-label="Search runs" />
        <select className="studio-select" value={status} onChange={(e) => setStatus(e.target.value)}
          aria-label="Filter by run status">
          <option value="all">All statuses</option>
          {statuses.map((s) => <option key={s} value={s}>{instanceStatusLabel(s)}</option>)}
        </select>
        <span className="studio-sub">{visible.length} of {sorted.length} shown</span>
      </div>

      <div className={`studio-runs-layout${inspectorShown ? "" : " inspector-collapsed"}`}>
        <div className="studio-runs-ledger">
          <table className="data-table">
            <thead><tr><th>Run</th><th>Workflow</th><th>Status</th><th>Current step</th><th>Started</th><th>By</th></tr></thead>
            <tbody>
              {visible.map((i, idx) => (
                <tr key={i.id} data-selected={inspected?.id === i.id}
                  tabIndex={0} aria-selected={inspected?.id === i.id}
                  aria-label={`Run ${i.definitionId} ${instanceStatusLabel(i.status)}`}
                  onClick={() => setSelected(i.id)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault(); setSelected(i.id); setInspectorOpen(true);
                    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                      e.preventDefault();
                      const next = visible[idx + (e.key === "ArrowDown" ? 1 : -1)];
                      if (next) {
                        setSelected(next.id);
                        const el = e.currentTarget.parentElement?.children[idx + (e.key === "ArrowDown" ? 1 : -1)];
                        if (el instanceof HTMLElement) el.focus();
                      }
                    }
                  }}>
                  <td><code>{i.id.slice(0, 8)}…</code></td>
                  <td><strong>{i.definitionId}</strong> v{i.definitionVersion}</td>
                  <td>{badge(i.status)}</td>
                  <td><code>{i.currentStep ?? "—"}</code></td>
                  <td>{formatDateTime(i.createdAt)}</td>
                  <td>{i.startedBy}</td>
                </tr>
              ))}
            </tbody>
          </table>
          {visible.length === 0 ? (
            <p className="studio-sub">
              {sorted.length === 0
                ? instancesError
                  ? "Nothing can be shown — runs are unavailable above, so an empty ledger is not proven."
                  : "No runs yet. Runs appear when a trigger matches an enabled workflow or a run is started above."
                : "No runs match the current search/filter."}
            </p>
          ) : null}
        </div>

        {inspectorShown ? (
          <aside className="studio-runs-inspector" aria-label="Run inspector">
            {inspected ? (
              <>
                <div className="studio-runs-inspector-head">
                  <strong>{inspected.definitionId} v{inspected.definitionVersion}</strong>
                  {badge(inspected.status)}
                </div>
                <details className="studio-runs-fold" open>
                  <summary>Details</summary>
                  <dl className="studio-kv">
                    <dt>Run id</dt><dd><code>{inspected.id}</code></dd>
                    <dt>Current step</dt><dd><code>{inspected.currentStep ?? "—"}</code></dd>
                    <dt>Started by</dt><dd>{inspected.startedBy}</dd>
                    <dt>Authorized by</dt><dd>{inspected.authorizedBy ?? "—"}</dd>
                    <dt>Started</dt><dd>{formatDateTime(inspected.createdAt)}</dd>
                    <dt>Updated</dt><dd>{formatDateTime(inspected.updatedAt)}</dd>
                    <dt>Completed</dt><dd>{inspected.completedAt ? formatDateTime(inspected.completedAt) : "—"}</dd>
                    <dt>Trigger event</dt><dd><code>{inspected.triggerEventId}</code></dd>
                  </dl>
                  {unknownStatus ? (
                    <p className="studio-sub" role="alert">Unknown state — the engine reported a status this build does not recognise, so advance, signal, cancel and step-check are disabled (fail-closed). Refresh; if it persists, treat the run as needing operator investigation, not as healthy or finished.</p>
                  ) : terminal ? (
                    <p className="studio-sub">This run is {instanceStatusLabel(inspected.status).toLowerCase()} — advance, signal and cancel no longer apply.</p>
                  ) : null}
                </details>
                <details className="studio-runs-fold" open>
                  <summary>Steps, timers, signals</summary>
                  {!detailFor || detailFor.status === "loading" ? (
                    <p className="studio-sub">Loading run detail from the engine…</p>
                  ) : detailFor.status === "error" ? (
                    <p className="studio-sub" role="alert">
                      Run detail unavailable: {detailFor.message}. Steps, timers and signals are
                      unknown here — not empty. Refresh to retry.
                    </p>
                  ) : (
                    <>
                      <ol className="studio-runs-trace">
                        {detailFor.data.steps.map((s) => (
                          <li key={s.id}>
                            <code>{s.stepKey}</code> — {stepStatusLabel(s.status)} · attempt {s.attempt}/{s.maxAttempts}
                            {s.errorCode && /^[A-Za-z0-9_.-]+$/.test(s.errorCode) ? <> · <code>{s.errorCode}</code></> : s.errorCode ? <> · error recorded</> : null}
                            {s.outputRef ? <> · output recorded (not shown)</> : null}
                            {s.status === "state-check" ? (
                              <div className="studio-runs-inspector-actions">
                                <span className="studio-sub">Uncertain after restart — verify reality before recording an outcome; never blindly re-execute.</span>
                                {(["completed", "failed", "retry"] as const).map((outcome) => (
                                  <Button key={outcome} variant="ghost" disabled={!mayManage || busy || !actionable}
                                    onClick={() => setConfirm({ action: "check", instance: inspected, stepKey: s.stepKey, outcome })}>
                                    Check: {outcome}…
                                  </Button>
                                ))}
                              </div>
                            ) : null}
                          </li>
                        ))}
                      </ol>
                      {detailFor.data.steps.length === 0 ? <p className="studio-sub">Engine reports no step rows for this run.</p> : null}
                      <p className="studio-sub">
                        Timers: {detailFor.data.timers.length
                          ? detailFor.data.timers.map((t) => `${t.purpose} @ ${formatDateTime(t.fireAt)}${t.fired ? " (fired)" : ""}`).join(" · ")
                          : "none reported."}
                      </p>
                      <p className="studio-sub">
                        Signals: {detailFor.data.signals.length
                          ? detailFor.data.signals.map((s) => `${s.name}${s.consumed ? " (consumed)" : " (pending)"}`).join(" · ")
                          : "none reported."}
                      </p>
                      <p className="studio-sub">Raw run state is not shown here — it can contain workflow inputs and step outputs. Steps, timers and signals above are the operator view.</p>
                    </>
                  )}
                </details>
                <details className="studio-runs-fold" open>
                  <summary>Advance / signal / cancel</summary>
                  <p className="studio-sub">
                    Advance asks the engine to progress this run now; signal delivers a named
                    signal to a waiting run; cancel ends it. Any of these may execute next
                    steps, including device or ticket actions. Advance/cancel/check need
                    workflow:manage; signal needs workflow:signal.
                  </p>
                  <label className="studio-field"><span>Signal name</span>
                    <input value={signalName} disabled={!actionable || inspected.status !== "waiting"} onChange={(e) => setSignalName(e.target.value)}
                      placeholder="e.g. change-decision" aria-label="Signal name" />
                  </label>
                  <label className="studio-field"><span>Cancel reason (required to cancel)</span>
                    <input value={cancelReason} disabled={!actionable} onChange={(e) => setCancelReason(e.target.value)}
                      placeholder="why this run is being cancelled" aria-label="Cancel reason" />
                  </label>
                  <div className="studio-runs-inspector-actions">
                    <Button variant="primary" disabled={!mayManage || busy || !actionable}
                      onClick={() => setConfirm({ action: "advance", instance: inspected })}>
                      Advance…
                    </Button>
                    <Button variant="ghost" disabled={!maySignal || busy || !actionable || inspected.status !== "waiting" || !signalName.trim()}
                      onClick={() => setConfirm({ action: "signal", instance: inspected, name: signalName.trim() })}>
                      Deliver signal…
                    </Button>
                    <Button variant="ghost" disabled={!mayManage || busy || !actionable || !cancelReason.trim()}
                      onClick={() => setConfirm({ action: "cancel", instance: inspected })}>
                      Cancel run…
                    </Button>
                  </div>
                </details>
              </>
            ) : (
              <p className="studio-sub">Select a run to inspect it.</p>
            )}
          </aside>
        ) : (
          <button type="button" className="studio-runs-rail"
            aria-expanded={false} aria-label="Expand inspector"
            onClick={() => { if (focus) toggleFocus(); setInspectorOpen(true); }}>
            <span aria-hidden="true">‹</span>
            <span className="studio-runs-rail-label">Inspector</span>
          </button>
        )}
      </div>

      <ConfirmDialog
        open={confirm !== null}
        title={confirm?.action === "start" ? `Start run of "${confirm.definition.id}" v${confirm.definition.version}?`
          : confirm?.action === "advance" ? "Advance this run?"
          : confirm?.action === "cancel" ? "Cancel this run?"
          : confirm?.action === "signal" ? `Deliver signal "${confirm.name}"?`
          : confirm?.action === "check" ? `Record step "${confirm.stepKey}" as ${confirm.outcome}?` : ""}
        description={confirm?.action === "start"
          ? `A real run of ${confirm.definition.id} v${confirm.definition.version} starts now with the input shown. Its steps may execute device or ticket actions; relay steps still fail closed without a matching delegation. This is not a simulation.`
          : confirm?.action === "advance"
            ? `Run ${confirm.instance.id.slice(0, 8)}… (${confirm.instance.definitionId} v${confirm.instance.definitionVersion}, ${instanceStatusLabel(confirm.instance.status)} at ${confirm.instance.currentStep ?? "—"}) will be progressed by the engine now and may execute its next steps, including device or ticket actions.`
            : confirm?.action === "cancel"
              ? `Run ${confirm.instance.id.slice(0, 8)}… (${confirm.instance.definitionId} v${confirm.instance.definitionVersion}) will be cancelled with your reason recorded and will not resume. Compensation, if the workflow defines it, is the engine's to run.`
              : confirm?.action === "signal"
                ? `Signal "${confirm.name}" will be delivered to run ${confirm.instance.id.slice(0, 8)}… (${confirm.instance.definitionId} v${confirm.instance.definitionVersion}, waiting at ${confirm.instance.currentStep ?? "—"}). If it is waiting on this signal it resumes immediately and may execute next steps. This records no approval decision.`
                : confirm?.action === "check"
                  ? `Step "${confirm.stepKey}" is state-check: its real outcome is uncertain. Recording "${confirm.outcome}" asserts you verified reality${confirm.outcome === "retry" ? " and authorises re-execution, which may repeat a device or ticket action" : ""}. The engine records your verdict; a wrong verdict can corrupt the run.`
                  : ""}
        confirmLabel={confirm?.action === "start" ? "Start run"
          : confirm?.action === "advance" ? "Advance run"
          : confirm?.action === "cancel" ? "Cancel run"
          : confirm?.action === "signal" ? "Deliver signal"
          : confirm?.action === "check" ? `Record ${confirm.outcome}` : ""}
        danger={confirm?.action === "cancel" || (confirm?.action === "check" && confirm.outcome !== "completed")}
        loading={busy}
        onConfirm={doConfirm}
        onCancel={() => setConfirm(null)}
      />
    </div>
  );
}
