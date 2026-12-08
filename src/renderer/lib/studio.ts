/**
 * Automation Studio model helpers (presentation/authoring only).
 *
 * The Rust engine owns the catalogue, validation at save/dispatch,
 * execution, approvals and audit. This module only manipulates the
 * draft tree the Studio edits, mirrors the engine's structural
 * rules for instant feedback, and runs an honest local simulation
 * (no RPC, no device, no ticket, no audit record) so an author can
 * see the path a definition would take. Simulation never invents
 * execution evidence: catalogue actions report "simulated" with
 * their declared output shape, unsupported actions report their
 * support note, and NEVER actions are refused.
 */
import type {
  WorkflowCatalog,
  WorkflowCatalogAction,
  WorkflowDefinitionStep,
} from "../../shared/ipc";
import { isNeverActionType } from "./step14";

export type StudioStep = WorkflowDefinitionStep;

export const CONTROL_TYPES = [
  "control.condition",
  "control.loop",
  "control.parallel",
  "control.set_variable",
] as const;

/** Structural control types this renderer knows how to author.
 *  Whether a control step EXISTS is catalogue-authoritative:
 *  catalogue.controlSteps decides, never this list. */
export function isControlType(type: string, catalogue?: WorkflowCatalog | null): boolean {
  if (catalogue !== undefined)
    return catalogue !== null && catalogue.controlSteps.some((c) => c.type === type);
  return (CONTROL_TYPES as readonly string[]).includes(type);
}
export function isAuthorableControlType(type: string): boolean {
  return (CONTROL_TYPES as readonly string[]).includes(type);
}

export interface StepLocation {
  step: StudioStep;
  /** Sibling list containing the step (live reference into draft). */
  list: StudioStep[];
  index: number;
  /** Human path, e.g. "2.then.1". */
  path: string;
  depth: number;
  parentKey: string | null;
  branchLabel: string | null;
}

export function childLists(
  step: StudioStep,
): Array<{ label: string; list: StudioStep[] }> {
  const out: Array<{ label: string; list: StudioStep[] }> = [];
  if (step.type === "control.condition") {
    out.push({ label: "then", list: step.then ?? [] });
    out.push({ label: "else", list: step.else ?? [] });
  } else if (step.type === "control.loop") {
    out.push({ label: "body", list: step.body ?? [] });
  } else if (step.type === "control.parallel") {
    for (const b of step.branches ?? []) out.push({ label: b.key, list: b.steps });
  }
  return out;
}

export function walkSteps(
  steps: StudioStep[],
  fn: (loc: StepLocation) => void,
  depth = 0,
  prefix = "",
  parentKey: string | null = null,
  branchLabel: string | null = null,
): void {
  steps.forEach((step, index) => {
    const path = prefix ? `${prefix}.${index + 1}` : String(index + 1);
    fn({ step, list: steps, index, path, depth, parentKey, branchLabel });
    for (const { label, list } of childLists(step)) {
      walkSteps(list, fn, depth + 1, `${path}.${label}`, step.key, label);
    }
  });
}

export function findStep(
  steps: StudioStep[],
  key: string,
): StepLocation | null {
  let found: StepLocation | null = null;
  walkSteps(steps, (loc) => {
    if (!found && loc.step.key === key) found = loc;
  });
  return found;
}

export function countSteps(steps: StudioStep[]): number {
  let n = 0;
  walkSteps(steps, () => n++);
  return n;
}

export function uniqueKey(steps: StudioStep[], base: string): string {
  const used = new Set<string>();
  walkSteps(steps, (l) => used.add(l.step.key));
  const clean = base.replace(/[^a-zA-Z0-9_-]/g, "-").replace(/^-+|-+$/g, "") || "step";
  if (!used.has(clean)) return clean;
  let i = 2;
  while (used.has(`${clean}-${i}`)) i++;
  return `${clean}-${i}`;
}

export function cloneSteps(steps: StudioStep[]): StudioStep[] {
  return JSON.parse(JSON.stringify(steps)) as StudioStep[];
}

/* ---------------- catalogue schema fields ---------------- */

export interface SchemaField {
  name: string;
  kind: "text" | "number" | "boolean" | "select" | "json";
  required: boolean;
  options?: string[];
  defaultValue?: unknown;
  description?: string;
}

/** Typed inspector fields from a catalogue action's inputSchema
 *  (JSON Schema object). Unknown shapes fall back to JSON editing
 *  in the inspector — never guessed. */
export function schemaFields(action: WorkflowCatalogAction | null): SchemaField[] {
  if (!action) return [];
  const schema = action.inputSchema as Record<string, unknown>;
  const props = (schema?.properties ?? {}) as Record<string, Record<string, unknown>>;
  const required = new Set((schema?.required as string[] | undefined) ?? []);
  return Object.entries(props).map(([name, p]) => {
    const enumVals = Array.isArray(p.enum) ? (p.enum as unknown[]).map(String) : undefined;
    const t = String(p.type ?? "string");
    return {
      name,
      kind: enumVals ? "select" : t === "number" || t === "integer" ? "number" : t === "boolean" ? "boolean" : t === "object" || t === "array" ? "json" : "text",
      required: required.has(name),
      options: enumVals,
      defaultValue: p.default,
      description: typeof p.description === "string" ? p.description : undefined,
    };
  });
}

export function defaultParams(action: WorkflowCatalogAction | null): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const f of schemaFields(action)) {
    if (f.defaultValue !== undefined) out[f.name] = f.defaultValue;
  }
  return out;
}

export function newStep(
  type: string,
  steps: StudioStep[],
  catalogue: WorkflowCatalog | null,
): StudioStep {
  const action = catalogue?.actions.find((a) => a.type === type) ?? null;
  const base = type.split(".").pop() ?? "step";
  const step: StudioStep = {
    key: uniqueKey(steps, base),
    type,
    params: defaultParams(action),
    maxAttempts: 3,
    ...(action ? { actionVersion: action.version } : {}),
  };
  if (type === "control.condition") {
    step.condition = { field: "vars.ok", op: "is_true" };
    step.then = [];
    step.else = [];
  } else if (type === "control.loop") {
    step.items = "{{inputs.items}}";
    step.body = [];
  } else if (type === "control.parallel") {
    step.branches = [
      { key: "branch-a", steps: [] },
      { key: "branch-b", steps: [] },
    ];
    step.failFast = true;
  } else if (type === "control.set_variable") {
    step.params = { name: "result", value: "" };
  }
  return step;
}

/* ---------------- validation (mirror, engine authoritative) ---------------- */

export interface DraftIssue {
  level: "error" | "warning";
  message: string;
  stepKey?: string;
}

export function validateDraft(
  draft: { id: string; name: string; triggerEventType: string; steps: StudioStep[]; compensation: StudioStep[] },
  catalogue: WorkflowCatalog | null,
  isNew: boolean,
): DraftIssue[] {
  const issues: DraftIssue[] = [];
  if (isNew && !draft.id.trim()) issues.push({ level: "error", message: "Definition id is required." });
  if (!draft.name.trim()) issues.push({ level: "error", message: "Name is required." });
  if (!draft.triggerEventType.trim())
    issues.push({ level: "error", message: "Trigger event type is required." });
  const seen = new Set<string>();
  const check = (steps: StudioStep[], where: string) =>
    walkSteps(steps, (loc) => {
      const s = loc.step;
      const at = `${where} step ${loc.path} (${s.key || "?"})`;
      if (!s.key.trim()) issues.push({ level: "error", message: `${at}: key is required.` });
      else if (seen.has(s.key))
        issues.push({ level: "error", message: `${at}: duplicate key "${s.key}".`, stepKey: s.key });
      seen.add(s.key);
      if (!Number.isInteger(s.maxAttempts) || s.maxAttempts < 1 || s.maxAttempts > 10)
        issues.push({ level: "error", message: `${at}: max attempts must be 1–10.`, stepKey: s.key });
      if (isNeverActionType(s.type, catalogue)) {
        issues.push({
          level: "error",
          message: `${at}: "${s.type}" is on the workflow NEVER list (workflow.never-list).`,
          stepKey: s.key,
        });
        return;
      }
      if (s.type === "control.wait_approval") {
        issues.push({
          level: "error",
          message: `${at}: control.wait_approval is refused by the engine — use itsm.change.requestApproval + wait.signal.`,
          stepKey: s.key,
        });
        return;
      }
      if (catalogue && isControlType(s.type) && !isControlType(s.type, catalogue)) {
        issues.push({ level: "error", message: `${at}: control step "${s.type}" is not declared in catalogue.controlSteps — the catalogue is authoritative.`, stepKey: s.key });
        return;
      }
      if (isControlType(s.type)) {
        if (s.type === "control.condition" && !s.condition)
          issues.push({ level: "error", message: `${at}: condition object is required.`, stepKey: s.key });
        if (s.type === "control.loop" && s.items === undefined && s.count === undefined)
          issues.push({ level: "error", message: `${at}: loop needs items or count.`, stepKey: s.key });
        if (s.type === "control.parallel" && !(s.branches && s.branches.length > 0))
          issues.push({ level: "error", message: `${at}: parallel needs at least one branch.`, stepKey: s.key });
        if (s.type === "control.set_variable" && !(s.params && typeof s.params.name === "string" && "value" in s.params))
          issues.push({ level: "error", message: `${at}: set_variable needs params.name and params.value.`, stepKey: s.key });
        return;
      }
      const action = catalogue?.actions.find((a) => a.type === s.type);
      if (catalogue && !action) {
        issues.push({ level: "error", message: `${at}: unknown action type "${s.type}".`, stepKey: s.key });
        return;
      }
      if (action && !action.supported)
        issues.push({
          level: "warning",
          message: `${at}: ${action.supportNote ?? "action is not supported yet; it will refuse at dispatch."}`,
          stepKey: s.key,
        });
      for (const f of schemaFields(action ?? null)) {
        if (f.required && (s.params?.[f.name] === undefined || s.params?.[f.name] === ""))
          issues.push({ level: "error", message: `${at}: param "${f.name}" is required.`, stepKey: s.key });
      }
    });
  check(draft.steps, "Step");
  check(draft.compensation, "Compensation");
  if (draft.steps.length === 0)
    issues.push({ level: "warning", message: "No steps — an instance completes immediately when started." });
  return issues;
}

/* ---------------- templates (real catalogue actions) ---------------- */

export interface StudioTemplate {
  key: string;
  name: string;
  desc: string;
  make: () => {
    id: string;
    name: string;
    triggerEventType: string;
    steps: StudioStep[];
    compensation: StudioStep[];
    sampleInput: Record<string, unknown>;
  };
}

const step = (
  key: string,
  type: string,
  params: Record<string, unknown>,
  extra: Partial<StudioStep> = {},
): StudioStep => ({ key, type, params, maxAttempts: 3, ...extra });

export const STUDIO_TEMPLATES: StudioTemplate[] = [
  {
    key: "health",
    name: "Device health on incident",
    desc: "Incident → set vars → condition → notify / escalate",
    make: () => ({
      id: "wf-device-health",
      name: "Device health on incident",
      triggerEventType: "itsm.incident.created",
      sampleInput: { device: { name: "leaf-01", vendor: "cisco" }, healthy: false },
      steps: [
        step("record-device", "control.set_variable", { name: "device", value: "{{inputs.device.name}}" }),
        step("check-health", "control.condition", {}, {
          condition: { field: "inputs.healthy", op: "is_false" },
          then: [
            step("notify-oncall", "notification.send", { to: ["payload.assignmentGroup"] }),
            step("escalate", "notification.send", { to: ["payload.managerId"] }),
          ],
          else: [step("notify-ok", "notification.send", { to: ["payload.assignmentGroup"] })],
        }),
      ],
      compensation: [],
    }),
  },
  {
    key: "backup",
    name: "Backup devices on schedule",
    desc: "Schedule event → loop over devices → notify complete",
    make: () => ({
      id: "wf-scheduled-backup",
      name: "Backup devices on schedule",
      triggerEventType: "itsm.change.scheduled",
      sampleInput: { devices: [{ name: "leaf-01" }, { name: "leaf-02" }] },
      steps: [
        step("each-device", "control.loop", {}, {
          items: "{{inputs.devices}}",
          body: [step("mark-device", "control.set_variable", { name: "current", value: "{{item.name}}" })],
        }),
        step("notify-complete", "notification.send", { to: ["payload.requesterId"] }),
      ],
      compensation: [],
    }),
  },
  {
    key: "change",
    name: "Governed network change",
    desc: "Precheck → request approval → wait signal → relay job → verify",
    make: () => ({
      id: "wf-governed-change",
      name: "Governed network change",
      triggerEventType: "itsm.change.created",
      sampleInput: { changeId: "CHG-2041", device: { name: "leaf-01" } },
      steps: [
        step("request-approval", "itsm.change.requestApproval", { policyFrom: "input.approvalPolicy" }, { maxAttempts: 1 }),
        step("wait-decision", "wait.signal", { signalName: "change-decision" }, { maxAttempts: 1 }),
        step("apply", "relay.job.submit", { capability: "config.push" }, { maxAttempts: 1 }),
      ],
      compensation: [step("notify-rollback", "notification.send", { to: ["payload.requesterId"] })],
    }),
  },
];

/**
 * Fresh draft id for a template load (#43): the template's base id
 * if free, else base-2, base-3, … against the definitions the
 * engine actually returned. A template load is ALWAYS a new draft —
 * it must never land on an existing definition id, where saving
 * would mint a version over someone's workflow. If the id is taken
 * between load and save, create refuses ("already exists") rather
 * than overwriting. Ids stay within the engine's 128-char limit.
 */
export function freshTemplateDraftId(baseId: string, existingIds: Iterable<string>): string {
  const taken = new Set(existingIds);
  const base = baseId.trim().slice(0, 128) || "wf-template";
  if (!taken.has(base)) return base;
  for (let n = 2; ; n++) {
    const suffix = `-${n}`;
    const candidate = `${base.slice(0, 128 - suffix.length)}${suffix}`;
    if (!taken.has(candidate)) return candidate;
  }
}

export type TemplateCatalogueStatus = "supported" | "unsupported" | "unknown" | "control" | "never";

export interface TemplateCatalogueCheck {
  type: string;
  status: TemplateCatalogueStatus;
  note: string;
}

/**
 * Catalogue check for a template's step types (#43). Honest about
 * what is not known: with no catalogue loaded every non-control
 * type is "unknown" — never assumed supported — and a type missing
 * from a loaded catalogue is "unknown" too, not supported and not
 * silently dropped. The engine re-validates at save/dispatch.
 */
export function templateCatalogueCheck(
  types: string[],
  catalogue: WorkflowCatalog | null,
): TemplateCatalogueCheck[] {
  return types.map((type) => {
    if (isControlType(type)) {
      // Catalogue is authoritative for control steps too: undeclared
      // or unverifiable control types are unknown, never assumed.
      if (!catalogue)
        return { type, status: "unknown" as const, note: "catalogue not loaded — control step support unknown" };
      const declared = catalogue.controlSteps.find((c) => c.type === type);
      if (!declared)
        return { type, status: "unknown" as const, note: "not declared in catalogue.controlSteps — support unknown" };
      return { type, status: "control" as const, note: declared.displayName };
    }
    if (!catalogue) {
      return { type, status: "unknown" as const, note: "catalogue not loaded — support unknown" };
    }
    if (isNeverActionType(type, catalogue)) {
      return { type, status: "never" as const, note: "NEVER list — engine refuses at save and dispatch" };
    }
    const action = catalogue.actions.find((a) => a.type === type);
    if (!action) {
      return { type, status: "unknown" as const, note: "not in the loaded catalogue — support unknown" };
    }
    return action.supported
      ? { type, status: "supported" as const, note: action.displayName }
      : { type, status: "unsupported" as const, note: action.supportNote ?? "not supported; refuses at dispatch" };
  });
}

/**
 * Fail-closed template load gate (#43 P0). A template may only load
 * when the catalogue actually loaded AND every step type checked
 * out against it: catalogue unavailable, a type missing from the
 * catalogue (unknown), or a NEVER type all block the load — support
 * is never assumed from a failed load. Known-but-unsupported types
 * do not block: they are declared, warned about, and refuse at
 * dispatch. Returns the block reason, or null when load may proceed
 * (the dirty-draft guard is separate and runs after this gate).
 */
export function templateLoadBlockReason(
  checks: TemplateCatalogueCheck[],
  catalogueLoaded: boolean,
): string | null {
  if (!catalogueLoaded) {
    return "Catalogue could not be loaded, so template support cannot be verified — load refused (fail-closed). Refresh once the catalogue is available.";
  }
  const blocked = checks.filter((c) => c.status === "unknown" || c.status === "never");
  if (blocked.length > 0) {
    return `Template load refused: ${blocked.map((c) => `"${c.type}" is ${c.status === "never" ? "on the NEVER list" : "not in the loaded catalogue"}`).join(", ")}.`;
  }
  return null;
}

/* ---------------- simulation (local, honest) ---------------- */

export interface SimTraceEntry {
  path: string;
  key: string;
  type: string;
  status: "simulated" | "skipped" | "waiting" | "refused" | "unsupported";
  detail: string;
}

function lookup(path: string, ctx: Record<string, unknown>): unknown {
  let cur: unknown = ctx;
  for (const part of path.split(".")) {
    if (cur && typeof cur === "object" && part in (cur as Record<string, unknown>)) {
      cur = (cur as Record<string, unknown>)[part];
    } else return undefined;
  }
  return cur;
}

export function evalCondition(
  cond: Record<string, unknown> | null | undefined,
  ctx: Record<string, unknown>,
): boolean {
  if (!cond) return false;
  if (Array.isArray(cond.all)) return cond.all.every((c) => evalCondition(c as Record<string, unknown>, ctx));
  if (Array.isArray(cond.any)) return cond.any.some((c) => evalCondition(c as Record<string, unknown>, ctx));
  if (cond.not) return !evalCondition(cond.not as Record<string, unknown>, ctx);
  const field = String(cond.field ?? "");
  const op = String(cond.op ?? "==");
  const actual = lookup(field, ctx);
  const expected = cond.value;
  switch (op) {
    case "==": return actual === expected;
    case "!=": return actual !== expected;
    case "<": return Number(actual) < Number(expected);
    case "<=": return Number(actual) <= Number(expected);
    case ">": return Number(actual) > Number(expected);
    case ">=": return Number(actual) >= Number(expected);
    case "exists": return actual !== undefined;
    case "missing": return actual === undefined;
    case "is_true": return actual === true;
    case "is_false": return actual === false;
    case "is_empty": return actual === undefined || actual === null || actual === "" || (Array.isArray(actual) && actual.length === 0);
    case "in": return Array.isArray(expected) && expected.includes(actual);
    case "not_in": return Array.isArray(expected) && !expected.includes(actual);
    case "contains": return Array.isArray(actual) ? actual.includes(expected) : String(actual ?? "").includes(String(expected ?? ""));
    case "starts_with": return String(actual ?? "").startsWith(String(expected ?? ""));
    case "ends_with": return String(actual ?? "").endsWith(String(expected ?? ""));
    default: return false;
  }
}

/** Local dry-run trace. No RPC is made; nothing is executed,
 *  contacted, created or audited. */
export function simulate(
  steps: StudioStep[],
  input: Record<string, unknown>,
  catalogue: WorkflowCatalog | null,
): SimTraceEntry[] {
  const trace: SimTraceEntry[] = [];
  const ctx: Record<string, unknown> = {
    inputs: input,
    trigger: input,
    vars: {},
    steps: {},
    run: {},
  };
  const runList = (list: StudioStep[], prefix: string) => {
    list.forEach((s, i) => {
      const path = prefix ? `${prefix}.${i + 1}` : String(i + 1);
      if (isNeverActionType(s.type, catalogue)) {
        trace.push({ path, key: s.key, type: s.type, status: "refused", detail: "NEVER list — engine refuses at save and dispatch." });
        return;
      }
      if (s.type === "control.condition") {
        const result = evalCondition(s.condition, ctx);
        trace.push({ path, key: s.key, type: s.type, status: "simulated", detail: `condition ${JSON.stringify(s.condition)} → ${result}` });
        runList(result ? s.then ?? [] : s.else ?? [], `${path}.${result ? "then" : "else"}`);
        const other = result ? s.else ?? [] : s.then ?? [];
        other.forEach((o, j) =>
          trace.push({ path: `${path}.${result ? "else" : "then"}.${j + 1}`, key: o.key, type: o.type, status: "skipped", detail: "branch not taken" }),
        );
        return;
      }
      if (s.type === "control.loop") {
        let items: unknown[] = [];
        if (Array.isArray(s.items)) items = s.items;
        else if (typeof s.items === "string") {
          const m = s.items.match(/\{\{\s*([^}]+?)\s*\}\}/);
          const v = m ? lookup(m[1], ctx) : undefined;
          items = Array.isArray(v) ? v : [];
        } else if (typeof s.count === "number") items = Array.from({ length: s.count }, (_, k) => k);
        trace.push({ path, key: s.key, type: s.type, status: "simulated", detail: items.length > 20 ? `${items.length} iteration(s) — trace truncated to first 20, remaining iterations not traced` : `${items.length} iteration(s)` });
        items.slice(0, 20).forEach((item, k) => {
          ctx.item = item;
          runList(s.body ?? [], `${path}.body[${k}]`);
        });
        return;
      }
      if (s.type === "control.parallel") {
        trace.push({ path, key: s.key, type: s.type, status: "simulated", detail: `${(s.branches ?? []).length} branch(es), failFast=${s.failFast !== false}` });
        for (const b of s.branches ?? []) runList(b.steps, `${path}.${b.key}`);
        return;
      }
      if (s.type === "control.set_variable") {
        const name = String(s.params?.name ?? "").replace(/^vars\./, "");
        (ctx.vars as Record<string, unknown>)[name] = s.params?.value;
        trace.push({ path, key: s.key, type: s.type, status: "simulated", detail: `vars.${name} = ${JSON.stringify(s.params?.value)}` });
        return;
      }
      if (s.type.startsWith("wait.")) {
        trace.push({ path, key: s.key, type: s.type, status: "waiting", detail: "instance would pause here until signal/timer." });
        return;
      }
      const action = catalogue?.actions.find((a) => a.type === s.type);
      if (!action) {
        // Unknown is never "simulated": without a catalogue entry we
        // cannot claim even a local trace of this step.
        trace.push({ path, key: s.key, type: s.type, status: "unsupported", detail: catalogue ? "not in the loaded catalogue — cannot trace; engine is authoritative at save/dispatch." : "catalogue not loaded — cannot trace this step." });
        return;
      }
      if (!action.supported) {
        trace.push({ path, key: s.key, type: s.type, status: "unsupported", detail: action.supportNote ?? "not supported; refuses at dispatch." });
        return;
      }
      if (!action.simulation?.supported) {
        trace.push({ path, key: s.key, type: s.type, status: "unsupported", detail: `simulation not supported for this action${action.simulation?.note ? ` — ${action.simulation.note}` : ""}; not traced, nothing executed.` });
        return;
      }
      trace.push({
        path,
        key: s.key,
        type: s.type,
        status: "simulated",
        detail: `${action.displayName} — local trace only, no execution and no proven outcome. ${action.simulation?.note ?? ""}`.trim(),
      });
    });
  };
  runList(steps, "");
  return trace;
}

/** Graph layout: depth-first rows, x by nesting depth. Positions
 *  are authoring-only (drag offsets stored separately in the page). */
export interface GraphNode {
  loc: StepLocation;
  x: number;
  y: number;
}
export function layoutGraph(steps: StudioStep[]): GraphNode[] {
  const nodes: GraphNode[] = [];
  let row = 0;
  walkSteps(steps, (loc) => {
    nodes.push({ loc, x: 24 + loc.depth * 260, y: 24 + row * 118 });
    row++;
  });
  return nodes;
}

/* ---------------- editor chrome: history, pane widths, minimap ---------------- */

/** Undo/redo stacks for draft snapshots. `present` lives in the
 *  page (the live draft); these helpers only move snapshots
 *  between stacks. Pure so the grouping/cap rules are testable. */
export interface EditHistory<T> {
  past: T[];
  future: T[];
}

export const HISTORY_LIMIT = 50;

export function emptyHistory<T>(): EditHistory<T> {
  return { past: [], future: [] };
}

/** Record the pre-edit snapshot. A new edit invalidates redo. */
export function historyRecord<T>(
  h: EditHistory<T>,
  previous: T,
  limit: number = HISTORY_LIMIT,
): EditHistory<T> {
  const past = [...h.past, previous];
  return { past: past.slice(Math.max(0, past.length - limit)), future: [] };
}

/** Pop the last snapshot; current draft becomes redoable. */
export function historyUndo<T>(
  h: EditHistory<T>,
  current: T,
): { history: EditHistory<T>; restored: T | null } {
  if (h.past.length === 0) return { history: h, restored: null };
  return {
    history: { past: h.past.slice(0, -1), future: [current, ...h.future] },
    restored: h.past[h.past.length - 1],
  };
}

export function historyRedo<T>(
  h: EditHistory<T>,
  current: T,
): { history: EditHistory<T>; restored: T | null } {
  if (h.future.length === 0) return { history: h, restored: null };
  return {
    history: { past: [...h.past, current], future: h.future.slice(1) },
    restored: h.future[0],
  };
}

/** Clamp a persisted/dragged pane width; non-finite → fallback. */
export function clampPaneWidth(
  width: number,
  min: number,
  max: number,
  fallback: number,
): number {
  if (!Number.isFinite(width)) return fallback;
  return Math.min(max, Math.max(min, Math.round(width)));
}

/** Uniform scale fitting the whole graph into the minimap box. */
export function minimapScale(
  graphWidth: number,
  graphHeight: number,
  boxWidth: number,
  boxHeight: number,
): number {
  if (graphWidth <= 0 || graphHeight <= 0) return 1;
  return Math.min(boxWidth / graphWidth, boxHeight / graphHeight);
}
