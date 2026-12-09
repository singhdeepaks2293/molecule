import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const read = (p) => readFileSync(new URL(`../${p}`, import.meta.url), "utf8");
const shell = read("src/renderer/pages/Shell.tsx");
const login = read("src/renderer/pages/Login.tsx");
const feedback = read("src/renderer/components/feedback.tsx");
const css = read("src/renderer/styles/components.css");
const doc = read("docs/ui-design-contract.md");

test("nav IA regrouped with Studio separate", () => {
  const titles = [...shell.matchAll(/title: "([^"]+)"/g)].map((m) => m[1]);
  assert.deepEqual(titles, [
    "Operations",
    "Automation Studio",
    "Inventory",
    "ITSM",
    "Intelligence",
    "Administration",
  ]);
  assert.match(shell, /nav-section-studio/);
});

test("page patterns applied by shell across routes", () => {
  for (const p of ["dashboard", "table-drawer", "split", "config", "studio"]) {
    assert.match(shell, new RegExp(`"${p}"`));
    assert.match(css, new RegExp(`\\.page-pattern-${p}\\b`));
    assert.match(doc, new RegExp(p));
  }
  assert.match(shell, /page-pattern-\$\{patternForRoute\(route\)\}/);
});

test("login two-panel and states taxonomy", () => {
  assert.match(login, /login-two-panel/);
  assert.match(login, /login-panel-brand/);
  assert.match(login, /login-panel-form/);
  for (const s of ["loading", "empty", "error"]) {
    assert.match(feedback, new RegExp(`data-state="${s}"`));
  }
  for (const s of ["unknown", "stale", "disabled", "unavailable", "warning"]) {
    assert.match(css, new RegExp(`data-state="${s}"`));
    assert.match(doc, new RegExp(s));
  }
});

test("visual audit: select chevron, table scroll, log pane, bare inputs", () => {
  const app = read("src/renderer/styles/app.css");
  const studio = read("src/renderer/styles/studio.css");
  const settings = read("src/renderer/pages/Settings.tsx");
  assert.match(css, /select\.field-input \{[^}]*background-repeat: no-repeat/);
  assert.match(css, /\.data-table \{\s*width: max-content;\s*min-width: 100%;/);
  assert.match(css, /\.update-log-pane \{[^}]*background: var\(--code-bg\)/);
  assert.match(settings, /update-log-pane/);
  assert.doesNotMatch(settings, /#f3f0e8/);
  assert.match(app, /input:not\(\[type="checkbox"\]\)[^{]*\{[^}]*background: var\(--input-bg\)/);
  assert.match(studio, /@media \(max-width: 640px\) \{[^}]*\.studio-minimap \{ display: none; \}/);
});

test("studio companion views, subgroups, help/profile nav", () => {
  for (const path of [
    "/app/studio/home", "/app/studio/library", "/app/studio/versions",
    "/app/studio/triggers", "/app/studio/templates", "/app/studio/catalogue",
    "/app/profile", "/app/help",
  ]) {
    assert.match(shell, new RegExp(path.replaceAll("/", "\\/")));
  }
  for (const group of ["Home", "Identity & Access", "AAA Services", "Observability"]) {
    assert.match(shell, new RegExp(`group: "${group}"`));
  }
  assert.match(shell, /nav-subgroup-title/);
  const views = read("src/renderer/pages/StudioViews.tsx");
  for (const label of ["Studio Home", "Workflow Library", "Workflow Versions", "Triggers", "Workflow Templates", "Action Catalogue", "Getting started"]) {
    assert.match(views, new RegExp(label));
  }
  // Real data only: companion views read engine RPCs, never hardcode counts.
  assert.match(views, /listWorkflowDefinitions/);
  assert.match(views, /getWorkflowCatalog/);
  assert.match(views, /listWorkflowInstances/);
  const help = read("src/renderer/pages/HelpProfile.tsx");
  assert.match(help, /Help & Shortcuts/);
  assert.match(help, /Not available yet/);
  assert.match(help, /issue #34/);
  const app = read("src/renderer/App.tsx");
  assert.match(app, /StudioCompanionPage/);
  assert.match(app, /ProfilePage/);
});

test("builder #38 P0/P1: rails, reversible focus, targets, chevron, sim label", () => {
  const page = read("src/renderer/pages/AutomationStudio.tsx");
  const studio = read("src/renderer/styles/studio.css");
  // No aria-hidden ancestor around focusable rail buttons.
  assert.doesNotMatch(page, /aria-hidden=\{(palette|inspector)Collapsed/);
  assert.match(page, /aria-expanded=\{false\} aria-controls="studio-palette"/);
  assert.match(page, /aria-expanded=\{false\} aria-controls="studio-inspector"/);
  assert.match(page, /hidden=\{!paletteShown\}/);
  assert.match(page, /hidden=\{!inspectorShown\}/);
  // Focus overlays saved pane prefs (initial + reversible).
  assert.match(page, /const paletteShown = !focusMode && \(narrow \? narrowOpen === "palette" : !paletteCollapsed\)/);
  assert.match(page, /const inspectorShown = !focusMode && \(narrow \? narrowOpen === "inspector" : !inspectorCollapsed\)/);
  assert.match(page, /matchMedia\("\(max-width: 1100px\)"\)/);
  assert.doesNotMatch(page, /if \(next\) \{ setPaletteCollapsed\(true\)/);
  assert.match(page, /\? Shortcuts<\/Button>/);
  assert.match(page, /Local simulation<\/Button>/);
  assert.match(studio, /\.studio--builder \.studio-top-actions button\{min-height:40px;min-width:40px/);
  assert.match(studio, /\.studio--builder \.studio-top-actions\{flex-wrap:nowrap;overflow-x:auto/);
  assert.match(studio, /\.studio--builder \.studio-fold>summary\{min-height:44px/);
  assert.match(studio, /\[data-theme="dark"\] \.studio--builder \.studio-select\{background-image:/);
  assert.doesNotMatch(studio, /42576e/);
  assert.match(studio, /\.studio--builder \.studio-dot\.simulated\{background:var\(--highlight\)\}/);
  // Builder CSS is scoped: class only on builder view, no unscoped
  // Builder tail rules leaking into Approvals/Runs.
  assert.match(page, /view === "builder" \? " studio--builder"/);
  // studio-focus is Builder-only too, and its selector matches the
  // same root element (not a descendant).
  assert.match(page, /view === "builder" && focusMode \? " studio-focus"/);
  assert.match(studio, /\.studio--builder\.studio-focus \.studio-main\{/);
  assert.doesNotMatch(studio, /\.studio--builder \.studio-focus/);
  const tail = studio.slice(studio.indexOf("#38 Builder 360"), studio.indexOf("#39 Studio Home"));
  // Every selector in the Builder tail must open with
  // .studio--builder (or :root theme + .studio--builder). Catches
  // unscoped selectors mid-line and after commas, not just at line
  // start: ".a{} .studio-x{}", ".studio-x,.studio--builder .y{}".
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.studio(?!--builder)/m);
  assert.doesNotMatch(tail, /:root\[data-theme="(?:light|dark)"\] (?!\.studio--builder)/);
  // Escape closes the narrow drawer and restores focus to its
  // opener, falling back to the remounted rail button.
  assert.match(page, /e\.key === "Escape" && view === "builder" && narrowOpen/);
  assert.match(page, /closeNarrowDrawer\(\)/);
  assert.match(page, /drawerOpenerRef\.current = document\.activeElement/);
  assert.match(page, /document\.contains\(opener\)\) opener\.focus\(\)/);
  assert.match(page, /was === "palette" \? paletteRailRef : inspectorRailRef/);
  assert.match(page, /ref=\{paletteRailRef\}/);
  assert.match(page, /ref=\{inspectorRailRef\}/);
  // <=1100px: rails + overlay drawers, never stacked rows.
  assert.match(tail, /@media \(max-width:1100px\)\{\s*\.studio--builder\{height:/);
  assert.match(tail, /\.studio--builder \.studio-workspace\{position:relative;grid-template-columns:48px minmax\(0,1fr\) 48px/);
  assert.match(tail, /\.studio-sidebar:not\(\.collapsed\)[^{]*\{position:absolute/);
});

test("builder canvas-max + collapsible shell nav", () => {
  const page = read("src/renderer/pages/AutomationStudio.tsx");
  const shell = read("src/renderer/pages/Shell.tsx");
  const studio = read("src/renderer/styles/studio.css");
  const components = read("src/renderer/styles/components.css");
  // Canvas fills the immersive workspace; no fixed-height frame/graph.
  assert.match(studio, /\.studio--builder\{height:100%;min-height:0\}/);
  assert.match(studio, /\.studio--builder \.studio-canvas-wrap\{flex:1 1 0;min-height:0\}/);
  assert.match(studio, /\.studio--builder \.studio-graph\{flex:1 1 0;min-height:0/);
  assert.match(page, /className="studio-graph" style=\{\{ minHeight: graphHeight \}\}/);
  assert.doesNotMatch(page, /className="studio-graph" style=\{\{ height: graphHeight \}\}/);
  // Heading + tabs one row; issues one-line collapsible summary.
  assert.ok(page.indexOf('className="studio-tabs"') < page.indexOf('className="studio-heading-right"'));
  assert.match(page, /<details className="studio-issues">/);
  assert.match(page, /validation issues<\/summary>/);
  // Palette: Definitions fold starts collapsed, Actions open.
  assert.match(page, /<details className="studio-fold"><summary>Definitions<\/summary>/);
  assert.match(page, /<details className="studio-fold" open><summary>Actions<\/summary>/);
  // Shell nav: visible persisted collapse toggle in the rail itself.
  assert.match(shell, /className="sidebar-collapse-toggle"/);
  assert.match(shell, /sidebar-collapse-toggle--footer/);
  assert.match(shell, /aria-expanded=\{!collapsed\}/);
  assert.match(shell, /localStorage\.setItem\(COLLAPSED_KEY/);
  assert.match(components, /grid-template-columns: 224px 1fr/);
  assert.match(components, /\.shell\[data-collapsed="true"\] \{\n  grid-template-columns: 64px 1fr;/);
  assert.match(components, /\.shell\[data-mode="immersive"\] \.workspace-inner \{[^}]*flex: 1 1 0;/);
});

test("studio home #39: scoped, 3 honest cards, 3 steps, folds/focus", () => {
  const views = read("src/renderer/pages/StudioViews.tsx");
  const studio = read("src/renderer/styles/studio.css");
  assert.match(views, /studio--home\$\{focus/);
  // Independent sources: failures recorded per source, never zero.
  for (const f of ["definitionsError", "instancesError", "catalogueError"]) assert.match(views, new RegExp(f));
  assert.match(views, /defsOk \? String\(data\.definitions\.length\) : "—"/);
  assert.match(views, /runsOk \? String\(data\.instances\.length\) : "—"/);
  assert.doesNotMatch(views, /instances: inst\.ok \? inst\.data : \[\],\n      schemas/);
  // Home renders despite a failed source; other views still block.
  assert.match(views, /error && view !== "home"/);
  // Exactly 3 checklist steps, unknown on source failure.
  assert.match(views, /Getting started — \{doneCount\} of 3/);
  assert.match(views, /"unknown"/);
  // Waiting is generic (signal/timer/approval): label it plainly and
  // route to Runs, never Approvals.
  assert.doesNotMatch(views, /waiting (?:for|on) approval/);
  assert.doesNotMatch(views, /waiting\.length \? "\/app\/studio\/approvals"/);
  // Recents 5+5; focus collapses onboarding only, recents keep prefs.
  assert.equal((views.match(/\.slice\(0, 5\)/g) || []).length >= 2, true);
  assert.match(views, /const foldOpen = \(k: keyof typeof folds\) => \(k === "steps" \? !focus && folds\[k\] : folds\[k\]\)/);
  assert.match(views, /aria-pressed=\{focus\}/);
  // Home CSS scoped: no unscoped .studio selectors in its tail.
  const tail = studio.slice(studio.indexOf("#39 Studio Home"), studio.indexOf("#40 Library"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.studio(?!--home)/m);
  assert.match(tail, /\.studio--home \.studio-home-card\[data-state="unavailable"\]/);
  assert.match(tail, /\.studio--home \.studio-home-fold>summary\{min-height:44px/);
});

test("library #40: scoped ledger+inspector, confirm, expectedVersion, Created", () => {
  const views = read("src/renderer/pages/StudioViews.tsx");
  const studio = read("src/renderer/styles/studio.css");
  const lib = views.slice(views.indexOf("function StudioLibrary"), views.indexOf("function StudioVersions"));
  assert.match(lib, /studio--library\$\{focus/);
  assert.match(lib, /studio-library-ledger/);
  assert.match(lib, /studio-library-inspector/);
  assert.match(lib, /studio-library-rail/);
  assert.match(lib, /aria-pressed=\{focus\}/);
  // Search/filter/sort all present.
  for (const s of ["Search definitions", "Filter by state", "Sort definitions"]) assert.match(lib, new RegExp(s));
  // createdAt is creation time — never labelled Updated.
  assert.match(lib, /<th>Created<\/th>/);
  assert.doesNotMatch(lib, />Updated</);
  // Confirm before toggle, pinned to reviewed version, no optimistic flip.
  assert.match(lib, /<ConfirmDialog/);
  assert.match(lib, /disableWorkflowDefinition\(d\.id, d\.version\)/);
  assert.match(lib, /enableWorkflowDefinition\(d\.id, d\.version\)/);
  assert.doesNotMatch(lib, /enabled: !d\.enabled/);
  assert.match(lib, /x\.id === res\.data\.id \? res\.data : x/);
  assert.match(lib, /res\.error\.code === "CONFLICT"/);
  // P0: preview inert, finally clears busy/confirm, Escape inspector.
  assert.match(lib, /if \(isDesignPreview\) \{/);
  assert.match(lib, /disabled=\{!canManage \|\| busy \|\| isDesignPreview\}/);
  assert.match(lib, /\} finally \{\s+setBusy\(false\);\s+setConfirm\(null\);/);
  assert.match(lib, /e\.key === "Escape"\) setInspectorOpen\(false\)/);
  // Rust guard + plumbing: expectedVersion checked inside
  // set_definition_enabled's transaction, not before it.
  const rust = read("rust/src/workflow.rs");
  const setter = rust.slice(rust.indexOf("fn set_definition_enabled"), rust.indexOf("pub fn enable_definition"));
  // expectedVersion is mandatory: missing/invalid is refused, no
  // legacy latest-version fallback anywhere in the setter.
  assert.match(setter, /p_opt_i64\(params, "expectedVersion"\)\.ok_or_else/);
  assert.match(setter, /Missing or invalid parameter: expectedVersion \(required/);
  assert.doesNotMatch(setter, /if let Some\(expected\)/);
  assert.ok(setter.indexOf("in_tx") < setter.indexOf("expected != current.version"), "guard inside tx");
  assert.match(setter, /version = \(SELECT MAX\(version\)/);
  assert.match(rust, /ApiError::conflict/);
  for (const f of ["src/shared/ipc.ts", "src/preload/preload.ts", "src/renderer/lib/api.ts"]) {
    assert.doesNotMatch(read(f), /expectedVersion\?: number/, `${f}: expectedVersion must be mandatory`);
  }
  assert.match(read("src/shared/ipc.ts"), /enableWorkflowDefinition\(req: \{ sessionId: string; id: string; expectedVersion: number \}\)/);
  assert.match(read("src/shared/ipc.ts"), /disableWorkflowDefinition\(req: \{ sessionId: string; id: string; expectedVersion: number \}\)/);
  assert.match(read("src/renderer/lib/api.ts"), /enableWorkflowDefinition\(id: string, expectedVersion: number\)/);
  assert.match(read("src/renderer/lib/api.ts"), /disableWorkflowDefinition\(id: string, expectedVersion: number\)/);
  // Every renderer caller passes the reviewed version.
  const workflows = read("src/renderer/pages/Workflows.tsx");
  assert.match(workflows, /disableWorkflowDefinition\(def\.id, def\.version\)/);
  assert.match(workflows, /enableWorkflowDefinition\(def\.id, def\.version\)/);
  const builder = read("src/renderer/pages/AutomationStudio.tsx");
  assert.match(builder, /enableWorkflowDefinition\(saved\.id, saved\.version\)/);
  assert.match(builder, /disableWorkflowDefinition\(draft\.id, draft\.version\)/);
  for (const f of ["src/renderer/pages/Workflows.tsx", "src/renderer/pages/AutomationStudio.tsx", "src/renderer/pages/StudioViews.tsx"]) {
    assert.doesNotMatch(read(f), /(?:enable|disable)WorkflowDefinition\([^,)]+\)/, `${f}: caller without expectedVersion`);
  }
  // Library CSS scoped: no unscoped .studio selectors in its tail.
  const tail = studio.slice(studio.indexOf("#40 Library"), studio.indexOf("#41 Versions"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.studio(?!--library)/m);
  assert.match(tail, /\.studio--library \.studio-library-fold>summary\{min-height:44px/);
});

test("versions #41: scoped ledger, stored state, safe detail, load confirm", () => {
  const views = read("src/renderer/pages/StudioViews.tsx");
  const studio = read("src/renderer/styles/studio.css");
  const ver = views.slice(views.indexOf("function StudioVersions"), views.indexOf("function StudioTriggers"));
  assert.match(ver, /studio--versions\$\{focus/);
  assert.match(ver, /studio-versions-ledger/);
  assert.match(ver, /studio-versions-inspector/);
  assert.match(ver, /studio-versions-rail/);
  assert.match(ver, /aria-pressed=\{focus\}/);
  assert.match(ver, /studio-versions-focus/);
  // Stored state semantics: per-row flag, only latest can start.
  assert.match(ver, /<th>Stored state<\/th>/);
  assert.match(ver, /Stored enabled/);
  assert.match(ver, /Only the latest version can start/);
  assert.match(ver, /Historical version: it cannot start/);
  // Safe detail: step keys/types only, never params/condition/secrets.
  assert.match(ver, /getWorkflowDefinition\(selected, selectedVersion\)/);
  assert.match(ver, /\{s\.key\}<\/code> · \{s\.type\}/);
  assert.doesNotMatch(ver, /detail\.(condition|inputs|variables|outputs)/);
  assert.doesNotMatch(ver, /s\.params/);
  assert.match(ver, /secret references are not shown here/);
  // Load in Builder only via confirm, honest mint-new-version copy.
  assert.match(ver, /<ConfirmDialog/);
  assert.match(ver, /danger=\{false\}/);
  assert.match(ver, /replacing any unsaved Builder draft/);
  assert.match(ver, /does not restore v\$\{confirmLoad\.version\} as latest/);
  assert.equal((ver.match(/builderLink\(\{ definition: selected, version:/g) || []).length, 1);
  // Escape closes inspector; error distinct from empty history.
  assert.match(ver, /e\.key === "Escape"\) setInspectorOpen\(false\)/);
  assert.match(ver, /No version history returned/);
  assert.match(ver, /Could not load versions/);
  // Versions CSS scoped: no unscoped .studio selectors in its tail.
  const tail = studio.slice(studio.indexOf("#41 Versions"), studio.indexOf("#42 Triggers"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.studio(?!--versions)/m);
  assert.match(tail, /\.studio--versions \.studio-versions-fold>summary\{min-height:44px/);
  // #41 P0: update requires the expected CURRENT version, checked
  // inside the mint transaction; invalid get version never = latest.
  const wf = read("rust/src/workflow.rs");
  const upd = wf.slice(wf.indexOf("pub fn update_definition"), wf.indexOf("pub fn list_definitions"));
  assert.match(upd, /expectedVersion is MANDATORY/);
  assert.doesNotMatch(upd, /optional optimistic-concurrency|legacy behaviour/);
  assert.ok(upd.indexOf("in_tx") < upd.indexOf("expected != current.version"),
    "expectedVersion comparison must live inside the transaction");
  assert.ok(upd.indexOf("expected != current.version") < upd.indexOf("INSERT INTO workflow_definitions"),
    "conflict must refuse before minting");
  const get = wf.slice(wf.indexOf("pub fn get_definition"), wf.indexOf("fn set_definition_enabled"));
  assert.match(get, /present-but-invalid version is refused, never/);
  assert.match(get, /Invalid parameter: version \(must be a positive integer; omit it for the latest version\)/);
  assert.doesNotMatch(get, /p_opt_i64\(params, "version"\)/);
  // Mandatory in the typed plumbing and every renderer caller.
  assert.match(read("src/shared/ipc.ts"), /updateWorkflowDefinition\(req: \{ sessionId: string; id: string; expectedVersion: number;/);
  assert.match(read("src/preload/preload.ts"), /updateWorkflowDefinition: \(req: \{ sessionId: string; id: string; expectedVersion: number;/);
  const builder = read("src/renderer/pages/AutomationStudio.tsx");
  assert.match(builder, /currentVersion: number \| null/);
  assert.match(builder, /expectedVersion: draft\.currentVersion as number/);
  assert.match(builder, /not opening the latest version instead/);
  assert.doesNotMatch(builder, /Number\.isInteger\(v\) && v > 0 \? v : undefined/);
  assert.match(read("src/renderer/pages/Workflows.tsx"), /expectedVersion: initial!\.version/);
  assert.match(read("src/renderer/pages/ChecksVerify.tsx"), /expectedVersion: base\.version/);
});

test("triggers #42: scoped ledger, bound defs, schema inspector, honest unknown, no test fire", () => {
  const views = read("src/renderer/pages/StudioViews.tsx");
  const studio = read("src/renderer/styles/studio.css");
  const trg = views.slice(views.indexOf("function StudioTriggers"), views.indexOf("function StudioTemplates"));
  assert.match(trg, /studio--triggers\$\{focus/);
  assert.match(trg, /studio-triggers-ledger/);
  assert.match(trg, /studio-triggers-inspector/);
  assert.match(trg, /studio-triggers-rail/);
  assert.match(trg, /aria-pressed=\{focus\}/);
  assert.match(trg, /studio-triggers-focus/);
  // Union of three real sources; support unknown unless catalogue declares it.
  assert.match(trg, /for \(const d of data\.definitions\)/);
  assert.match(trg, /data\.catalogue\?\.triggerTypes/);
  assert.match(trg, /for \(const sc of data\.schemas\)/);
  assert.match(trg, /r\.catalogue === null \? "unknown"/);
  assert.match(trg, /Support unknown/);
  // Failed sources are unknown, never none/absent/zero.
  assert.match(trg, /Bound definitions are unknown, not none/);
  assert.match(trg, /registration is unknown, not absent/);
  assert.match(trg, /payload shape is unknown/);
  assert.match(trg, /defsUnknown \? "Unknown"/);
  assert.match(trg, /schemasUnknown \? "Unknown"/);
  // Bound definitions + schema inspector folds.
  assert.match(trg, /<summary>Bound definitions<\/summary>/);
  assert.match(trg, /<summary>Event schema<\/summary>/);
  assert.match(trg, /builderLink\(\{ definition: d\.id \}\)/);
  // No test fire, no mutation RPCs from this page.
  assert.match(trg, /no test fire/i);
  assert.match(trg, /never emits an event or starts a run/);
  assert.doesNotMatch(trg, /getApi\(\)\./);
  assert.doesNotMatch(trg, /startWorkflow|emitEvent|testFire/);
  // Escape closes inspector; search/filters present.
  assert.match(trg, /e\.key === "Escape"\) setInspectorOpen\(false\)/);
  for (const s of ["Search triggers", "Filter by support", "Filter by bound definitions"]) assert.match(trg, new RegExp(s));
  // Triggers CSS scoped: no unscoped .studio selectors in its tail.
  const tail = studio.slice(studio.indexOf("#42 Triggers"), studio.indexOf("#43 Templates"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.studio(?!--triggers)/m);
  assert.match(tail, /\.studio--triggers \.studio-triggers-fold>summary\{min-height:44px/);
});

test("templates #43: scoped list, preview inspector, focus, catalogue unknown, fresh draft id", () => {
  const views = read("src/renderer/pages/StudioViews.tsx");
  const studio = read("src/renderer/styles/studio.css");
  const tpl = views.slice(views.indexOf("function StudioTemplates"), views.indexOf("function StudioCatalogue"));
  assert.match(tpl, /studio--templates\$\{focus/);
  assert.match(tpl, /studio-templates-ledger/);
  assert.match(tpl, /studio-templates-inspector/);
  assert.match(tpl, /studio-templates-rail/);
  assert.match(tpl, /aria-pressed=\{focus\}/);
  assert.match(tpl, /studio-templates-focus/);
  // Preview inspector folds: step preview, catalogue check, draft id.
  for (const s of ["<summary>Preview</summary>", "<summary>Catalogue check</summary>", "Draft id &amp; load"])
    assert.match(tpl, new RegExp(s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  // Catalogue check honest unknown: unavailable catalogue never
  // reads as supported; missing actions unknown via the helper.
  assert.match(tpl, /templateCatalogueCheck\(types, data\.catalogue\)/);
  assert.match(tpl, /Unknown — catalogue unavailable/);
  assert.match(tpl, /support for every action below is unknown, not supported/);
  assert.match(tpl, /trigger support unknown/);
  const model = read("src/renderer/lib/studio.ts");
  assert.match(model, /catalogue not loaded — support unknown/);
  assert.match(model, /not in the loaded catalogue — support unknown/);
  // Fresh draft id never overwrite: preview computes it, Builder
  // load always mints a new draft through create, never update.
  assert.match(tpl, /freshTemplateDraftId\(made\.id, data\.definitions\.map/);
  assert.match(tpl, /never overwrites an existing definition/);
  assert.match(tpl, /existing ids unknown/);
  const builder = read("src/renderer/pages/AutomationStudio.tsx");
  const load = builder.slice(builder.indexOf("const loadTemplate"), builder.indexOf("// Deep links"));
  assert.match(load, /freshTemplateDraftId\(made\.id, definitions\.map/);
  assert.match(load, /isNew: true/);
  assert.match(load, /currentVersion: null/);
  assert.doesNotMatch(load, /isNew: !definitions\.some/);
  // Load only via confirm, honest unsaved-draft copy; no mutation
  // RPCs from the Templates page itself.
  assert.match(tpl, /<ConfirmDialog/);
  assert.match(tpl, /replacing any unsaved Builder draft/);
  assert.equal((tpl.match(/builderLink\(\{ template: key \}\)/g) || []).length, 1);
  assert.doesNotMatch(tpl, /getApi\(\)\./);
  // Escape closes preview; search present; definitions failure does
  // not blank the page (fresh id unknown instead).
  assert.match(tpl, /e\.key === "Escape"\) setInspectorOpen\(false\)/);
  assert.match(tpl, /Search templates/);
  assert.match(views, /view !== "templates"/);
  // Templates CSS scoped: no unscoped .studio selectors in its tail.
  const tail = studio.slice(studio.indexOf("#43 Templates"), studio.indexOf("#44 Action Catalogue"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.studio(?!--templates)/m);
  assert.match(tail, /\.studio--templates \.studio-templates-fold>summary\{min-height:44px/);
});

test("templates #43 P0: fail-closed catalogue load + dirty draft guard", () => {
  const views = read("src/renderer/pages/StudioViews.tsx");
  const tpl = views.slice(views.indexOf("function StudioTemplates"), views.indexOf("function StudioCatalogue"));
  // Templates page: load disabled + confirm never navigates when blocked.
  assert.match(tpl, /templateLoadBlockReason\(checks, !catalogueUnknown\)/);
  assert.match(tpl, /disabled=\{inspected\.loadBlock !== null\}/);
  assert.match(tpl, /inspected\.loadBlock === null/);
  assert.match(tpl, /refused until the catalogue loads \(fail-closed\)/);
  const builder = read("src/renderer/pages/AutomationStudio.tsx");
  // Builder: catalogue failure keeps a marked stale snapshot
  // (viewing only); first-load failure stays null/unknown.
  assert.match(builder, /setCatalogueStale\(true\)/);
  assert.match(builder, /stale snapshot/);
  assert.match(builder, /template loads are refused until it loads \(fail-closed\)/);
  // loadTemplate itself gates (deep-link defense), palette disabled
  // without catalogue, and dirty drafts confirm before replacing.
  const load = builder.slice(builder.indexOf("const loadTemplate"), builder.indexOf("// Dirty-draft guard"));
  assert.match(load, /templateBlock\(key\)/);
  assert.match(load, /notify\("error", block\); return;/);
  assert.match(builder, /const requestLoadTemplate/);
  assert.match(builder, /if \(dirty\) \{ setPendingTemplate\(key\); return; \}/);
  assert.match(builder, /requestLoadTemplate\(template\)/);
  assert.match(builder, /onClick=\{\(\) => requestLoadTemplate\(t\.key\)\}/);
  assert.match(builder, /disabled=\{!catalogue\}/);
  assert.match(builder, /Replace unsaved draft\?/);
  assert.match(builder, /Discard and load template/);
  assert.doesNotMatch(builder, /onClick=\{\(\) => loadTemplate\(t\.key\)\}/);
});

test("catalogue #44: scoped ledger, governance/NEVER/relay inspector, focus, honest unknown", () => {
  const views = read("src/renderer/pages/StudioViews.tsx");
  const studio = read("src/renderer/styles/studio.css");
  const cat = views.slice(views.indexOf("function StudioCatalogue"));
  assert.match(cat, /studio--catalogue\$\{focus/);
  assert.match(cat, /studio-catalogue-ledger/);
  assert.match(cat, /studio-catalogue-inspector/);
  assert.match(cat, /studio-catalogue-rail/);
  assert.match(cat, /aria-pressed=\{focus\}/);
  assert.match(cat, /studio-catalogue-focus/);
  assert.match(cat, /e\.key === "Escape"\) setInspectorOpen\(false\)/);
  // One ledger over the three real lists; NEVER never an action,
  // control steps carry no invented permissions/schemas.
  assert.match(cat, /catalogue\.actions\.map/);
  assert.match(cat, /catalogue\.controlSteps\.map/);
  assert.match(cat, /catalogue\.neverList\.map/);
  assert.match(cat, /kind: "never"/);
  assert.match(cat, /no invented permissions or schemas/);
  assert.match(cat, /refused at save and dispatch/);
  assert.match(cat, /no\s+permission or delegation that unlocks it/);
  // Governance inspector folds.
  for (const s of ["<summary>Governance</summary>", "<summary>Schemas</summary>", "Catalogue &amp; relay"])
    assert.match(cat, new RegExp(s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  assert.match(cat, /requires a recorded delegation, re-validated at dispatch and failing closed/i);
  assert.match(cat, /Unsupported — refuses at dispatch/);
  assert.match(cat, /your role lacks/);
  // Relay honest: catalogue-level, no per-entry mapping, presence
  // is not proof of a connected relay; empty is reported, not proof.
  assert.match(cat, /catalogue\.relayCapabilities\.map/);
  assert.match(cat, /does not map a\s+capability to the selected entry/);
  assert.match(cat, /not proof a\s+relay is connected/);
  assert.match(cat, /not proof no relay exists/);
  // Unavailable catalogue is unknown, never empty/supported; a
  // definitions failure must not blank this page.
  assert.match(cat, /unknown here — not an empty\s+catalogue/);
  assert.match(cat, /nothing below is assumed supported/);
  assert.match(cat, /Catalogue returned no entries/);
  assert.match(views, /view !== "catalogue"/);
  // Design preview never claims permissions held/lacking.
  assert.match(cat, /permissions are not evaluated here/);
  // Read-only page: no mutation RPCs.
  assert.doesNotMatch(cat, /getApi\(\)\./);
  for (const s of ["Search catalogue", "Filter by kind", "Filter by category", "Filter by governance"])
    assert.match(cat, new RegExp(s));
  // Catalogue CSS scoped: no unscoped .studio selectors in its tail.
  const tail = studio.slice(studio.indexOf("#44 Action Catalogue"), studio.indexOf("#45 Approvals"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.studio(?!--catalogue)/m);
  assert.match(tail, /\.studio--catalogue \.studio-catalogue-fold>summary\{min-height:44px/);
});

test("catalogue P0: controlSteps authoritative, dirty guard all replacing, structured schema + stale", () => {
  const builder = read("src/renderer/pages/AutomationStudio.tsx");
  const views = read("src/renderer/pages/StudioViews.tsx");
  const model = read("src/renderer/lib/studio.ts");
  assert.match(model, /catalogue\.controlSteps\.some/);
  assert.match(builder, /catalogue\?\.controlSteps \?\? \[\]\)\.map/);
  assert.doesNotMatch(builder, /controlSteps \?\? \[\]\)\.filter/);
  // Every draft-replacing path guarded.
  for (const label of ["opening definition", "starting a new workflow", "loading version", "disabling this definition"])
    assert.match(builder, new RegExp(`requestReplace\\([^)]*${label}`));
  assert.match(builder, /Discard and continue/);
  assert.doesNotMatch(builder, /openDefinition\(draft\.id\)\.then/); // Versions fetch must not replace draft
  // Stale snapshot + structured schema.
  assert.match(views, /catalogueStale: !cat\.ok && catalogueRef\.current !== null/);
  assert.match(views, /Stale snapshot: refresh failed/);
  assert.match(views, /<summary>Raw schema JSON<\/summary>/);
  assert.match(views, /<th>Field<\/th><th>Type<\/th><th>Required<\/th>/);
});

test("approvals #45: scoped queue, inspector, focus, waiting is not approval", () => {
  const builder = read("src/renderer/pages/AutomationStudio.tsx");
  const studio = read("src/renderer/styles/studio.css");
  const app = builder.slice(builder.indexOf("function ApprovalsQueue"));
  assert.match(app, /studio--approvals\$\{focus/);
  assert.match(app, /studio-approvals-ledger/);
  assert.match(app, /studio-approvals-inspector/);
  assert.match(app, /studio-approvals-rail/);
  assert.match(app, /aria-pressed=\{focus\}/);
  assert.match(app, /studio-approvals-focus/);
  assert.match(app, /e\.key === "Escape"\) setInspectorOpen\(false\)/);
  // Approvals renders standalone, not inside Builder chrome.
  assert.match(builder, /if \(view === "approvals"\) \{\s+return \(\s+<ApprovalsQueue/);
  // Two kinds, never merged/reclassified.
  assert.match(app, /kind: "approval"/);
  assert.match(app, /kind: "waiting"/);
  assert.match(app, /waiting is not proof an approval is pending/);
  assert.match(app, /delivering a signal is not\s+an approval decision/);
  assert.doesNotMatch(app, /waiting for approval/i);
  // Generic approvals honest: decide via engine, permission, reason,
  // confirm; unavailable is unknown, never zero.
  assert.match(app, /itsm\.approval:decide/);
  assert.match(app, /decideGenericApproval/);
  assert.match(app, /reason: reason\.trim\(\)/);
  assert.match(app, /unknown here — not zero/);
  assert.match(app, /not “no runs waiting”/);
  assert.match(app, /an empty queue is not proven/);
  // Waiting runs: signal/cancel only, confirm cancel.
  assert.match(app, /signalWorkflow/);
  assert.match(app, /cancelWorkflow/);
  assert.match(app, /Cancel this waiting run\?/);
  // Design preview performs no mutation.
  assert.match(app, /no decision, signal or cancel is performed here/);
  assert.match(app, /disabled=\{isDesignPreview \|\| !canSignal/);
  // Instances failure is surfaced, not silently empty.
  assert.match(builder, /setInstancesError\(safeRunError\(inst\.error\)\)/);
  for (const s of ["Search approvals queue", "Filter by queue kind"])
    assert.match(app, new RegExp(s));
  // P0: stepIndex IPC (parallel/quorum caller names the step).
  const ipc = read("src/shared/ipc.ts");
  assert.match(ipc, /decideGenericApproval\(req: \{[^}]*stepIndex\?: number/);
  assert.match(app, /stepIndex: step/);
  assert.match(app, /Approval step index/);
  // P0: linked-record context fetched, SoD fail-closed if unknown
  // (problem included), self-decision disabled.
  for (const fn of ["getProblem", "getRequest", "getKnowledgeArticle"])
    assert.ok(app.includes(`getApi().${fn}(`), fn);
  assert.match(app, /Record context/);
  assert.match(app, /SoD principal is unknown — deciding is disabled \(fail-closed\)/);
  assert.match(app, /disabled=\{!canDecide \|\| !reason\.trim\(\) \|\| busy \|\| !!sodBlock \|\| !stepsKnown\}/);
  const step4 = read("rust/src/itsm_step4.rs");
  assert.match(step4, /"problem" => \("itsm_problems", "created_by"\)/);
  assert.match(step4, /record requester is unknown, so deciding is refused \(fail-closed\)/);
  // P0: reconcile awaits reload; load awaits approvals source.
  assert.match(app, /await reload\(\);\s+notify\("success"/);
  assert.match(builder, /settle\(\(\) => getApi\(\)\.listGenericApprovals\(\{\}\)\)/);
  assert.doesNotMatch(builder, /void getApi\(\)\.listGenericApprovals/);
  // P0: signal needs confirmation, with consequence copy.
  assert.match(app, /action: "signal", instance: inspected\.instance, name: signalName\.trim\(\)/);
  assert.match(app, /Deliver signal…/);
  assert.match(app, /may execute its next steps, including device or ticket actions/);
  assert.match(app, /Consequence: your decision is immutable for this step/);
  // P0: keyboard rows (Enter/Space select, arrows move).
  assert.match(app, /tabIndex=\{0\} aria-selected=/);
  assert.match(app, /e\.key === "ArrowDown" \|\| e\.key === "ArrowUp"/);
  assert.match(app, /e\.key === "Enter" \|\| e\.key === " "/);
  // Approvals CSS scoped: no unscoped .studio selectors in its tail.
  const tail = studio.slice(studio.indexOf("#45 Approvals"), studio.indexOf("#46 Runs"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.studio(?!--approvals)/m);
  assert.match(tail, /\.studio--approvals \.studio-approvals-fold>summary\{min-height:44px/);
});

test("runs #46: scoped ledger, inspector, focus, honest confirm", () => {
  const builder = read("src/renderer/pages/AutomationStudio.tsx");
  const studio = read("src/renderer/styles/studio.css");
  const app = builder.slice(builder.indexOf("function RunsLedger"));
  assert.match(app, /studio--runs\$\{focus/);
  assert.match(app, /studio-runs-ledger/);
  assert.match(app, /studio-runs-inspector/);
  assert.match(app, /studio-runs-rail/);
  assert.match(app, /aria-pressed=\{focus\}/);
  assert.match(app, /studio-runs-focus/);
  assert.match(app, /e\.key === "Escape"\) setInspectorOpen\(false\)/);
  // Runs renders standalone, not inside Builder chrome.
  assert.match(builder, /if \(view === "runs"\) \{\s+return \(\s+<RunsLedger/);
  assert.doesNotMatch(builder, /\{view === "runs" \? \(/);
  // Honest: bounded count, waiting != approval, unknown not empty/zero.
  assert.match(app, /latest 100 — not an all-time count/);
  assert.match(app, /waiting is not proof an approval is pending/);
  assert.match(app, /unknown here — not “no runs”/);
  assert.match(app, /an empty ledger is not proven/);
  assert.match(app, /unknown here — not empty/);
  assert.doesNotMatch(app, /waiting for approval/i);
  // Every execution confirmed with consequence, never optimistic.
  for (const label of ["Start run…", "Advance…", "Deliver signal…", "Cancel run…"])
    assert.ok(app.includes(label), label);
  assert.match(app, /This is not a simulation/);
  assert.match(app, /may execute its next steps, including device or ticket actions/);
  assert.match(app, /never blindly re-execute/);
  assert.match(app, /disabled=\{!d\.enabled\}/);
  assert.match(app, /engine refuses to start a disabled definition/);
  assert.match(app, /partial delegation fails closed/);
  assert.match(app, /reason: cancelReason\.trim\(\)/);
  assert.match(app, /disabled=\{!mayManage \|\| busy \|\| !actionable \|\| !cancelReason\.trim\(\)\}/);
  // Permissions + preview inert.
  assert.match(app, /const mayManage = !isDesignPreview && canManage/);
  assert.match(app, /const maySignal = !isDesignPreview && canSignal/);
  assert.match(app, /no run is started, advanced, signalled or cancelled here/);
  // Awaited reconcile: reload + detail refetch before success.
  assert.match(app, /await reload\(\);\s+if \(id\) await fetchDetail\(id\);/);
  assert.match(app, /describeWorkflow\(id\)/);
  // Keyboard rows.
  assert.match(app, /tabIndex=\{0\} aria-selected=/);
  assert.match(app, /e\.key === "ArrowDown" \|\| e\.key === "ArrowUp"/);

  // P0 unknown fail-closed: unrecognised status labelled unknown,
  // never raw, and every action disabled.
  const step14 = read("src/renderer/lib/step14.ts");
  assert.match(step14, /return "Unknown state";/);
  assert.doesNotMatch(step14, /default:\s+return status;/);
  assert.match(app, /WORKFLOW_INSTANCE_STATUSES/);
  assert.match(app, /const actionable = inspected !== null && \(inspected\.status === "running" \|\| inspected\.status === "waiting"\)/);
  assert.match(app, /Unknown state — the engine reported a status this build does not recognise/);
  assert.match(app, /disabled=\{!maySignal \|\| busy \|\| !actionable \|\| inspected\.status !== "waiting"/);
  // P0 no raw state, no signal payload.
  assert.doesNotMatch(app, /JSON\.stringify\(detailFor\.data\.state/);
  assert.doesNotMatch(app, /Run state \(engine-reported\)/);
  assert.match(app, /Raw run state is not shown here/);
  // No raw outputRef / raw engine errors in Runs.
  assert.doesNotMatch(app, /<code>\{s\.outputRef\}<\/code>/);
  assert.match(app, /output recorded \(not shown\)/);
  assert.match(read("src/renderer/pages/AutomationStudio.tsx"), /function safeRunError/);
  assert.match(read("src/renderer/pages/AutomationStudio.tsx"), /setInstancesError\(safeRunError\(inst\.error\)\)/);
  assert.match(app, /message: safeRunError\(res\.error\)/);
  assert.match(app, /notify\("error", safeRunError\(res\.error\)\)/);
  assert.doesNotMatch(read("src/renderer/pages/WorkflowInstances.tsx"), /\{row\.outputRef\}/);
  assert.doesNotMatch(app, /signalPayload|Signal payload/);
  assert.match(app, /signalWorkflow\(\{\s+instanceId: confirm\.instance\.id, name: confirm\.name,\s+\}\)/);
  // P0 idempotency token: one per start intent, reused on retry,
  // cleared only on acknowledgement; plumbed to Rust.
  assert.match(app, /pendingStart/);
  assert.match(app, /idempotencyKey: confirm\.idempotencyKey/);
  assert.match(app, /no second run was created/);
  assert.match(app, /if \(ok && pendingStart\.current\?\.idempotencyKey === confirm\.idempotencyKey\)/);
  assert.match(read("src/shared/ipc.ts"), /idempotencyKey\?: string; input\?:/);
  assert.match(read("src/preload/preload.ts"), /idempotencyKey\?: string; input\?:/);
  const workflowRs = read("rust/src/workflow.rs");
  assert.match(workflowRs, /p_opt_str\(params, "idempotencyKey"\)/);
  assert.match(workflowRs, /'triggerEventId' and 'idempotencyKey' disagree/);
  // CSS scoped.
  const tail = studio.slice(studio.indexOf("#46 Runs"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.studio(?!--runs)/m);
  assert.match(tail, /\.studio--runs \.studio-runs-fold>summary\{min-height:44px/);
});

test("overview #47: exceptions first, grouped readings, folds, focus, honest unavailable", () => {
  const app = read("src/renderer/pages/Overview.tsx");
  const css = read("src/renderer/styles/components.css");
  // Scoped root + focus class only on Overview.
  assert.match(app, /overview-dashboard overview--scoped\$\{focus \? " overview--focus" : ""\}/);
  assert.match(app, /aria-pressed=\{focus\}/);
  assert.match(app, /molecule\.overview\.focus\.v1/);
  assert.match(app, /molecule\.overview\.folds\.v1/);
  // Exceptions render before readings, readings before panels.
  assert.ok(app.indexOf('className="overview-exceptions') < app.indexOf("readings readings-grid"));
  assert.ok(app.indexOf("readings readings-grid") < app.indexOf('<div className="overview-grid">'));
  for (const g of ["Identity", "Sessions", "Authentication &amp; approvals", "Security events", "AAA services"])
    assert.ok(app.includes(g), g);
  // Focus collapses only secondary panels, never exceptions/readings.
  assert.match(app, /const FOCUS_COLLAPSED: OverviewFold\[\] = \["activity", "health", "alerts", "audit"\]/);
  assert.match(app, /FOCUS_COLLAPSED\.includes\(k\) \? !focus && folds\[k\] : folds\[k\]/);
  // Honest unavailable: failed section is an exception, never zero/clear;
  // bounded counts labelled as returned-by-this-read.
  assert.match(app, /shown as unavailable, not as zero/);
  assert.match(app, /not an all-time count/);
  assert.match(app, /sectionUnavailable\("users"\) \? unavailable : users\.length/);
  assert.match(app, /permissionDeniedSections/);
  // Stale per source: refresh failure retains prior values labelled
  // stale with per-source read time, never zeroed/current.
  assert.match(app, /staleSections/);
  assert.match(app, /sourceReadAt/);
  assert.match(app, /Stale — refresh failed; showing the read from/);
  assert.match(app, /is stale/);
  assert.doesNotMatch(app, /details=\{error\.message\}/);
  // More groups: sessions split out, security group, all health rows.
  assert.match(app, /Unacknowledged events/);
  assert.match(app, /HEALTH_ROWS\.map\(\(row\) => \{ const entry = findHealth/);
  // Refresh keeps current data (no blanking on reload).
  assert.match(app, /if \(loading && data === null\)/);
  assert.match(app, /<Button loading=\{loading\}/);
  // CSS scoped: no unscoped .overview selectors in the #47 tail.
  const tail = css.slice(css.indexOf("#47 Overview"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.overview(?!-)/m);
  assert.match(tail, /\.overview--scoped \.overview-fold>summary\{[^}]*min-height:44px/);
});

test("identity #48: workspace subtabs, folds, focus, honest unavailable", () => {
  const shell = read("src/renderer/pages/IdentityWorkspace.tsx");
  const css = read("src/renderer/styles/components.css");
  // Five subtabs, current marked, navigation via guarded router.
  for (const [label, path] of [
    ["Users", "/app/users"],
    ["Roles & Permissions", "/app/roles"],
    ["Authentication Policies", "/app/auth-policies"],
    ["Sessions", "/app/sessions"],
    ["MFA Management", "/app/mfa"],
  ]) {
    assert.ok(shell.includes(label), label);
    assert.ok(shell.includes(path), path);
  }
  assert.match(shell, /aria-current=\{tab\.id === active \? "page" : undefined\}/);
  assert.match(shell, /navigate\(tab\.path\)/);
  assert.match(shell, /aria-label="Identity and Access"/);
  // Scoped root + persisted focus/guide; focus collapses guide only,
  // expanding it exits focus, main content always rendered.
  assert.match(shell, /identity-workspace identity--scoped identity--\$\{active\}/);
  assert.match(shell, /molecule\.identity\.focus\.v1/);
  assert.match(shell, /molecule\.identity\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && guideOpen\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.ok(shell.lastIndexOf("{children}") > shell.indexOf("identity-guide"));
  // Honest: engine-enforced, unavailable never empty/zero, preview
  // labelled, no invented other-user MFA enrolment.
  assert.match(shell, /engine-enforced, not UI-enforced/);
  assert.match(shell, /shown as unavailable/);
  assert.match(shell, /never as an empty list or a zero/);
  assert.match(shell, /last active administrator cannot be suspended/);
  assert.match(shell, /unenforced proposals are not shown/);
  assert.match(shell, /shown once and never again/);
  assert.match(shell, /engine has no method for it/);
  // Every subtab page mounts the workspace with its own tab and no
  // raw engine error detail is rendered.
  const pages = {
    "Users.tsx": "users",
    "Roles.tsx": "roles",
    "AuthPolicies.tsx": "policies",
    "Sessions.tsx": "sessions",
    "MfaManagement.tsx": "mfa",
  };
  for (const [file, tab] of Object.entries(pages)) {
    const src = read(`src/renderer/pages/${file}`);
    assert.ok(src.includes(`<IdentityWorkspace active="${tab}">`), file);
    assert.doesNotMatch(src, /details=\{error/);
  }
  // Secondary folds: Roles matrix, MFA policy cards.
  assert.match(read("src/renderer/pages/Roles.tsx"), /<IdentitySecondary title="Permission matrix and identifiers">/);
  assert.match(read("src/renderer/pages/MfaManagement.tsx"), /<IdentitySecondary title="MFA policy, methods and requirement by role">/);
  // CSS scoped: no unscoped .identity selectors in the #48 tail.
  const tail = css.slice(css.indexOf("#48 Identity"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.identity(?!-)/m);
  assert.match(tail, /\.identity--scoped \.identity-fold>summary\{[^}]*min-height:44px/);
  assert.match(tail, /\.identity--scoped \.identity-subtab\{min-height:40px/);
});

test("identity P0: permissions preserved, multi-role, auth fields, revoke-all, self-demotion", () => {
  const roles = read("src/renderer/pages/Roles.tsx");
  // Exact grants seed the form; unlisted grants preserved on save.
  assert.match(roles, /role\?\.permissions\.includes\(p\)/);
  assert.match(roles, /preserved\.filter\(\(p\) => !offered\.has\(p\)\)/);
  assert.match(roles, /permissionsFromForm\(values, dialog\.role\?\.permissions/);
  assert.doesNotMatch(roles, /access === "Allow" \? "allow"/);
  const users = read("src/renderer/pages/Users.tsx");
  // Multi-role checkboxes incl. custom roles from engine; no [role].
  assert.match(users, /initialRoles/);
  assert.match(users, /api\.listRoles\(\)/);
  assert.match(users, /roles: values\.roles/);
  assert.doesNotMatch(users, /roles: \[values\.role\]/);
  assert.match(users, /cannot remove your own Admin role/);
  const auth = read("src/renderer/pages/AuthPolicies.tsx");
  // Enforced fields only; extra MFA roles preserved; hours not rounded.
  assert.doesNotMatch(auth, /key: "complexity"|key: "historyCount"|key: "gracePeriodDays"|key: "concurrentLimit"/);
  assert.match(auth, /existing\?\.mfaRequiredRoles/);
  assert.match(auth, /lifetimeHours/);
  const sessions = read("src/renderer/pages/Sessions.tsx");
  // Revoke-all excludes caller: copy says so, no self logout path.
  assert.match(sessions, /Revoke all others/);
  assert.match(sessions, /Your current session is kept/);
  assert.doesNotMatch(sessions, /revokedOwn = true/);
  const handlers = read("rust/src/handlers.rs");
  assert.match(handlers, /You cannot remove your own Admin role/);
  assert.match(handlers, /You cannot suspend or disable your own account/);
});

test("aaa #49: workspace subtabs, folds, focus, configured not running, secret write-only", () => {
  const shell = read("src/renderer/pages/AaaWorkspace.tsx");
  const css = read("src/renderer/styles/components.css");
  for (const [label, path] of [
    ["TACACS+", "/app/tacacs"],
    ["RADIUS", "/app/radius"],
    ["Server Groups", "/app/server-groups"],
    ["AAA Policies", "/app/aaa-policies"],
    ["Network Device Clients", "/app/clients"],
    ["TACACS+ configuration", "/app/tacacs-config"],
    ["RADIUS configuration", "/app/radius-config"],
  ]) {
    assert.ok(shell.includes(label), label);
    assert.ok(shell.includes(path), path);
  }
  assert.match(shell, /aria-current=\{tab\.id === current\?\.id \? "page" : undefined\}/);
  // Seven flat subtabs, no nested view switch.
  assert.equal((shell.match(/label: "/g) || []).length >= 7, true);
  for (const id of ["tacacs-overview", "tacacs-config", "radius-overview", "radius-config", "groups", "policies", "clients"]) {
    assert.ok(shell.includes(`id: "${id}"`), id);
  }
  assert.doesNotMatch(shell, /aaa-views/);
  assert.match(shell, /navigate\(tab\.path\)/);
  assert.match(shell, /aria-label="AAA Services"/);
  assert.match(shell, /aaa-workspace aaa--scoped aaa--\$\{active\}/);
  assert.match(shell, /molecule\.aaa\.focus\.v1/);
  assert.match(shell, /molecule\.aaa\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && guideOpen\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.ok(shell.lastIndexOf("{children}") > shell.indexOf("aaa-guide"));
  // Configured is not running; secrets write-only; unavailable honest.
  assert.match(shell, /configured is not running/);
  assert.match(shell, /secrets are write-only/);
  assert.match(shell, /never as an empty list, a zero/);
  assert.match(shell, /shown exactly once at creation or rotation/);
  const pages = {
    "TacacsDashboard.tsx": '<AaaWorkspace active="tacacs" view="overview">',
    "TacacsConfig.tsx": '<AaaWorkspace active="tacacs" view="config">',
    "RadiusDashboard.tsx": '<AaaWorkspace active="radius" view="overview">',
    "RadiusConfig.tsx": '<AaaWorkspace active="radius" view="config">',
    "ServerGroups.tsx": '<AaaWorkspace active="groups">',
    "AaaPolicies.tsx": '<AaaWorkspace active="policies">',
    "DeviceClients.tsx": '<AaaWorkspace active="clients">',
  };
  for (const [file, tag] of Object.entries(pages)) {
    const src = read(`src/renderer/pages/${file}`);
    assert.ok(src.includes(tag), file);
    assert.doesNotMatch(src, /details=\{error/);
  }
  for (const [file, title] of [
    ["RadiusDashboard.tsx", "Transport security"],
    ["RadiusConfig.tsx", "UDP RADIUS vs RadSec"],
    ["TacacsConfig.tsx", "Applying TACACS+ configuration"],
    ["ServerGroups.tsx", "Validation rules"],
  ]) {
    assert.ok(read(`src/renderer/pages/${file}`).includes(`<AaaSecondary title="${title}">`), file);
  }
  // Dashboards: per-source unavailable, configured-enabled wording.
  for (const file of ["TacacsDashboard.tsx", "RadiusDashboard.tsx"]) {
    const src = read(`src/renderer/pages/${file}`);
    assert.match(src, /sourceError/);
    assert.match(src, /Configured enabled/);
    assert.match(src, /configured only, not running/);
    assert.match(src, /Configuration status — not running/);
    assert.match(src, /not a count of zero/);
    assert.match(src, /not an empty history/);
    assert.doesNotMatch(src, /\?\? "not-configured"/);
  }
  for (const file of ["TacacsConfig.tsx", "RadiusConfig.tsx"]) {
    const src = read(`src/renderer/pages/${file}`);
    assert.match(src, /Configured enabled/);
    assert.match(src, /configured, not running/);
    assert.doesNotMatch(src, /label="Service enabled"/);
  }
  // Device clients: secret write-only — no show/hide, never in
  // search text or table value, never returned/displayed.
  const clients = read("src/renderer/pages/DeviceClients.tsx");
  assert.doesNotMatch(clients, /allowShowHide/);
  assert.match(clients, /Configured \(write-only\)/);
  assert.match(clients, /r\.secretConfigured \? "Configured \(write-only\)" : "Not configured"/);
  assert.match(read("src/shared/ipc.ts"), /secretConfigured: boolean/);
  assert.doesNotMatch(clients, /r\.secret[^C]/);
  // Server group delete: in-use refusal surfaced, engine-checked.
  assert.match(read("src/renderer/pages/ServerGroups.tsx"), /Deletion is refused while/);
  assert.match(read("rust/src/handlers.rs"), /is in use by the \{service\} configuration/);
  assert.match(clients, /Write-only and required/);
  assert.doesNotMatch(clients, /shownSecret|data\.secret/);
  assert.match(clients, /searchText=\{\(r\) => `\$\{r\.name\} \$\{r\.address\} \$\{r\.protocol\}`\}/);
  assert.doesNotMatch(clients, /allowed to authenticate through Molecule again/);
  // CSS scoped: no unscoped .aaa selectors in the #49 tail.
  const tail = css.slice(css.indexOf("#49 AAA"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.aaa(?!-)/m);
  assert.match(tail, /\.aaa--scoped \.aaa-fold>summary\{[^}]*min-height:44px/);
  assert.match(tail, /\.aaa--scoped \.aaa-subtab\{min-height:40px/);
});

test("observability #50: workspace subtabs, folds, focus, honest unknown", () => {
  const shell = read("src/renderer/pages/ObservabilityWorkspace.tsx");
  const css = read("src/renderer/styles/components.css");
  for (const [label, path] of [
    ["Accounting", "/app/accounting"],
    ["Audit Logs", "/app/audit"],
    ["Security Events", "/app/security-events"],
    ["Access Decisions", "/app/access-decisions"],
    ["Relay", "/app/relay"],
    ["Checks", "/app/checks"],
  ]) {
    assert.ok(shell.includes(label), label);
    assert.ok(shell.includes(path), path);
  }
  assert.equal((shell.match(/label: "/g) || []).length, 6);
  assert.match(shell, /aria-current=\{tab\.id === active \? "page" : undefined\}/);
  assert.match(shell, /navigate\(tab\.path\)/);
  assert.match(shell, /aria-label="Observability"/);
  assert.match(shell, /observability-workspace observability--scoped observability--\$\{active\}/);
  assert.match(shell, /molecule\.observability\.focus\.v1/);
  assert.match(shell, /molecule\.observability\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && guideOpen\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.ok(shell.lastIndexOf("{children}") > shell.indexOf("observability-guide"));
  // Honest unknown/unavailable, never zero/empty/healthy/guessed.
  assert.match(shell, /unknown stays unknown, unavailable is not empty/);
  assert.match(shell, /never as an empty list, a zero/);
  assert.match(shell, /never downgraded to informational/);
  assert.match(shell, /never guessed as deny/);
  assert.match(shell, /unevaluated, never a silent pass/);
  const pages = {
    "Accounting.tsx": '<ObservabilityWorkspace active="accounting">',
    "AuditLogs.tsx": '<ObservabilityWorkspace active="audit">',
    "SecurityEvents.tsx": '<ObservabilityWorkspace active="security">',
    "AccessDecisions.tsx": '<ObservabilityWorkspace active="access">',
    "Relay.tsx": '<ObservabilityWorkspace active="relay">',
    "Checks.tsx": '<ObservabilityWorkspace active="checks">',
  };
  for (const [file, tag] of Object.entries(pages)) {
    const src = read(`src/renderer/pages/${file}`);
    assert.ok(src.includes(tag), file);
    assert.ok(src.includes("<ObservabilitySecondary"), file);
    assert.doesNotMatch(src, /details=\{error/);
  }
  // Unknown verdict/severity stay unknown, not deny/informational.
  const access = read("src/renderer/pages/AccessDecisions.tsx");
  assert.match(access, /"allow" \| "deny" \| "unknown"/);
  assert.match(access, /: "Unknown"\}/);
  assert.doesNotMatch(access, /\? "allow" : "deny"/);
  const security = read("src/renderer/pages/SecurityEvents.tsx");
  assert.match(security, /\| "unknown"/);
  assert.match(security, /unknown: "warning"/);
  assert.match(security, /: "unknown",\n    title/);
  // Checks counts unknown on source failure, not zero.
  const checks = read("src/renderer/pages/Checks.tsx");
  assert.match(checks, /Packs unknown \(failed to load\)/);
  assert.match(checks, /runs unknown \(failed to load\)/);
  // CSS scoped: no unscoped .observability selectors in the #50 tail.
  const tail = css.slice(css.indexOf("#50 Observability"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.observability(?!-)/m);
  assert.match(tail, /\.observability--scoped \.observability-fold>summary\{[^}]*min-height:44px/);
  assert.match(tail, /\.observability--scoped \.observability-subtab\{min-height:40px/);
});

test("observability P0: stale, severity vocab, audit chain fields", () => {
  const shell = read("src/renderer/pages/ObservabilityWorkspace.tsx");
  assert.match(shell, /useObservabilityLoad/);
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(shell, /ticket !== seq\.current/);
  for (const f of ["Accounting.tsx","AuditLogs.tsx","SecurityEvents.tsx","AccessDecisions.tsx"]) {
    const src = read(`src/renderer/pages/${f}`);
    assert.match(src, /ObservabilityStaleBanner/, f);
    assert.match(src, /loadState\.fail\(ticket\)/, f);
  }
  const security = read("src/renderer/pages/SecurityEvents.tsx");
  assert.match(security, /e\.severity === "high"/);
  assert.doesNotMatch(security, /e\.severity === "low"|e\.severity === "medium"|"informational"|"Resolved"/);
  assert.match(security, /\["info", "warning", "high", "critical", "unknown"\]/);
  const audit = read("src/renderer/pages/AuditLogs.tsx");
  assert.match(audit, /chain\.brokenAt/);
  assert.match(audit, /setChain\(null\)/);
  const handlers = read("rust/src/handlers.rs");
  assert.match(handlers, /"brokenAt": first_bad/);
  assert.match(handlers, /sanitize_service_config/);
  assert.match(handlers, /check \+ delete \+ event in ONE transaction/);
});

test("inventory #51 records workspace: collapsible focus scoped declared/observed cursor", () => {
  const shell = read("src/renderer/pages/InventoryWorkspace.tsx");
  const page = read("src/renderer/pages/Inventory.tsx");
  assert.match(shell, /aria-label="Inventory"/);
  assert.match(shell, />Records<\/button>/);
  assert.match(shell, /inventory-workspace inventory--scoped inventory--records/);
  assert.match(shell, /molecule\.inventory\.focus\.v1/);
  assert.match(shell, /molecule\.inventory\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && guideOpen\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  // Honest generic model: no fake typed inventory/history/site entity.
  assert.match(shell, /no fake typed inventory/);
  assert.match(page, /Typed devices, interfaces, sites and racks are not modelled yet/);
  assert.match(page, /not a last-observed time/);
  assert.match(shell, /no observation history yet/);
  // Declared editable; observed allowlisted read-only, no editor.
  assert.match(page, /Declared \(editable\)/);
  assert.match(page, /Observed \(read-only, allowlisted fields\)/);
  assert.match(page, /OBSERVED_FIELDS/);
  assert.doesNotMatch(page, /observeInventory|Record observation|JSON\.stringify\(selected\.observed/);
  assert.match(page, /updateInventory/);
  // Cursor pagination: loaded count, never claimed total, end state.
  assert.match(page, /listInventory\(PAGE_SIZE, cursor\)/);
  assert.match(page, /loaded record/);
  assert.match(page, /search covers loaded records only/);
  assert.match(page, /no further cursor/);
  assert.doesNotMatch(page, /total records/i);
  // Stale/unavailable, safe errors, confirm delete, no raw messages.
  assert.match(page, /Stale data — the last successful load/);
  assert.match(page, /safeInventoryError/);
  assert.doesNotMatch(page, /res\.error\.message|details=\{error/);
  assert.match(page, /<ConfirmDialog/);
  assert.match(page, /<InventorySecondary title="New record"/);
  // CSS scoped: no unscoped .inventory selectors in the #51 tail.
  const tail = css.slice(css.indexOf("#51 Inventory"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.inventory(?!-)/m);
  assert.match(tail, /\.inventory--scoped \.inventory-fold>summary\{[^}]*min-height:44px/);
  assert.match(tail, /\.inventory--scoped \.inventory-subtab\{min-height:40px/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("inventory/relay/checks/severity/secret P0 fixes", () => {
  const inv = read("rust/src/inventory.rs");
  assert.match(inv, /OBSERVED_ALLOWLIST/);
  assert.match(inv, /observed_allowlisted/);
  assert.match(inv, /inventory_external_mappings WHERE item_id/);
  assert.match(inv, /inventory_projection_targets WHERE item_id/);
  assert.match(inv, /in_tx\(e,\|e\|\{/);
  assert.match(inv, /ApiError::conflict\("inventory item is in use/);
  const shell = read("src/renderer/pages/ObservabilityWorkspace.tsx");
  assert.match(shell, /useObservabilitySources/);
  for (const [f, keys] of [["Relay.tsx", ["health","groups","nodes","jobs","hostKeys","evidence"]],
                           ["Checks.tsx", ["packs","runs","coverage"]]]) {
    const src = read(`src/renderer/pages/${f}`);
    assert.match(src, /useObservabilitySources\(\)/, f);
    assert.match(src, /ObservabilityStaleBanner/, f);
    for (const k of keys) assert.ok(src.includes(`sources.fail("${k}")`), `${f} ${k}`);
    assert.doesNotMatch(src, /setJobsTotal\(0\)|setEvidenceTotal\(0\)/, f);
  }
  const security = read("src/renderer/pages/SecurityEvents.tsx");
  assert.match(security, /type Severity = "info" \| "warning" \| "high" \| "critical" \| "unknown"/);
  assert.doesNotMatch(security, /status: "Resolved"|options: \["Open", "Acknowledged", "Resolved"\]/);
  const handlers = read("rust/src/handlers.rs");
  assert.doesNotMatch(handlers, /out\["secret"\]|"secret": secret/);
  assert.match(handlers, /sharedSecret required: client secrets are write-only/);
  assert.match(handlers, /"secretConfigured": true, "rotatedAt"/);
  const ipc = read("src/shared/ipc.ts");
  assert.match(ipc, /export type AddClientResponse = AaaClient/);
  assert.doesNotMatch(ipc, /interface RotateClientSecretResponse \{[^}]*secret: string/);
});

test("itsm incidents #52 workspace contract", () => {
  const shell = read("src/renderer/pages/IncidentsWorkspace.tsx");
  const list = read("src/renderer/pages/Incidents.tsx");
  const detail = read("src/renderer/pages/IncidentDetail.tsx");
  const css = read("src/renderer/styles/components.css");
  // Scoped shell, persisted focus/guide, reversible overlay.
  assert.match(shell, /itsm--scoped itsm--incidents/);
  assert.match(shell, /molecule\.itsm\.incidents\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.incidents\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(list, /<IncidentsWorkspace view="ledger">/);
  assert.match(detail, /<IncidentsWorkspace view="detail">/);
  // Ledger honesty: engine total, loaded-rows scope, unknown stays unknown.
  assert.match(list, /setTotal\(res\.data\.total\)/);
  assert.match(list, /latest 100 loaded; search, filters and sorting cover loaded rows only/);
  assert.match(list, /Incident total unknown until the ledger loads/);
  assert.match(list, /"Unknown state"/);
  assert.match(list, /"Unknown priority"/);
  assert.match(list, /<IncidentsSecondary title="Ledger scope/);
  // Stale retention + unavailable secondary sources, safe errors only.
  for (const src of [list, detail]) {
    assert.match(src, /useIncidentsLoad\(\)/);
    assert.match(src, /IncidentsStaleBanner/);
    assert.match(src, /safeIncidentError/);
    assert.doesNotMatch(src, /\.error\?*\.message|details=\{error/);
  }
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(detail, /Unavailable from the engine:/);
  assert.match(detail, /those\s+sections are not empty|Those\s+sections are not empty/);
  for (const t of ["Provenance", "Attachments (references only)", "Custom fields"]) {
    assert.ok(detail.includes(`<IncidentsSecondary title="${t}">`), t);
  }
  // CSS scoped: no unscoped .itsm selectors in the #52 tail.
  const tail = css.slice(css.indexOf("#52 ITSM Incidents"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped \.itsm-fold>summary\{[^}]*min-height:44px/);
  assert.match(tail, /\.itsm--scoped \.itsm-subtab\{min-height:40px/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("itsm problems #53 workspace contract", () => {
  const shell = read("src/renderer/pages/ProblemsWorkspace.tsx");
  const list = read("src/renderer/pages/Problems.tsx");
  const detail = read("src/renderer/pages/ProblemDetail.tsx");
  const lib = read("src/renderer/lib/itsmStep4.ts");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /itsm--scoped itsm--problems/);
  assert.match(shell, /molecule\.itsm\.problems\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.problems\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /no priority and no SLA/);
  assert.match(list, /<ProblemsWorkspace view="ledger">/);
  assert.match(detail, /<ProblemsWorkspace view="detail">/);
  // Ledger honesty: cap disclosed, total unknown, loaded-rows scope.
  assert.match(list, /at most 200 and reports no global total, so the total is unknown/);
  assert.match(list, /search, filters and sorting cover loaded rows only/);
  assert.match(list, /Problem total unknown until the ledger loads/);
  assert.match(list, /<ProblemsSecondary title="Ledger scope/);
  assert.match(lib, /return "Unknown state"/);
  assert.match(lib, /return c \? "Unknown cause" : "Not recorded"/);
  // Stale retention + unavailable secondary sources, safe errors only.
  for (const src of [list, detail]) {
    assert.match(src, /useProblemsLoad\(\)/);
    assert.match(src, /ProblemsStaleBanner/);
    assert.match(src, /safeProblemError/);
    assert.doesNotMatch(src, /\.error\?*\.message|details=\{error/);
  }
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(detail, /Unavailable from the engine:/);
  assert.match(detail, /sections are not empty/);
  assert.ok(detail.includes('<ProblemsSecondary title="Configuration items">'));
  const tail = css.slice(css.indexOf("#53 ITSM Problems"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped\.itsm--problems/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("itsm requests #54 workspace contract", () => {
  const shell = read("src/renderer/pages/RequestsWorkspace.tsx");
  const list = read("src/renderer/pages/Requests.tsx");
  const detail = read("src/renderer/pages/RequestDetail.tsx");
  const lib = read("src/renderer/lib/itsmStep4.ts");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /itsm--scoped itsm--requests/);
  assert.match(shell, /molecule\.itsm\.requests\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.requests\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /requested-by date is the/);
  assert.match(list, /<RequestsWorkspace view="ledger">/);
  assert.match(detail, /<RequestsWorkspace view="detail">/);
  // Ledger honesty: cap disclosed, total unknown, loaded-rows scope.
  assert.match(list, /at most 200 and reports no global total, so the total is unknown/);
  assert.match(list, /search, filters and sorting cover loaded rows only/);
  assert.match(list, /Request total unknown until the ledger loads/);
  assert.match(list, /<RequestsSecondary title="Ledger scope/);
  assert.match(lib, /return "Unknown state"/);
  // Stale retention + unavailable secondary sources, safe errors only.
  for (const src of [list, detail]) {
    assert.match(src, /useRequestsLoad\(\)/);
    assert.match(src, /RequestsStaleBanner/);
    assert.match(src, /safeRequestError/);
    assert.doesNotMatch(src, /\.error\?*\.message|details=\{error/);
  }
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(detail, /Unavailable from the engine:/);
  assert.match(detail, /sections are not empty/);
  assert.ok(detail.includes('<RequestsSecondary title="Requested fields">'));
  // Requests P0s: typed/secret fields, activity unavailable, change
  // gate, triage string contract, SLA unevaluated.
  assert.match(detail, /Secret reference recorded \(name not shown\)/);
  assert.match(detail, /field type unavailable — not shown/);
  assert.doesNotMatch(detail, /<dd>\{String\(value\)\}<\/dd>/);
  assert.match(detail, /Timeline \(unavailable\)/);
  assert.match(detail, /Activity timeline unavailable/);
  assert.match(detail, /hasPermission\(PERM_REQUEST_WRITE\) && hasPermission\(PERM_CHANGE_WRITE\)/);
  assert.match(detail, /already has a linked change/);
  assert.match(detail, /Uncatalogued request triaged explicitly/);
  assert.doesNotMatch(detail, /uncatalogued:.*true/);
  const sla = read("src/renderer/components/SlaStatus.tsx");
  assert.match(sla, /Unevaluated — no deadline recorded/);
  assert.match(sla, /Unknown — unevaluated/);
  assert.match(sla, /not running or on track/);
  const tail = css.slice(css.indexOf("#54 ITSM Requests"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped\.itsm--requests/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("itsm catalog #55 workspace contract", () => {
  const shell = read("src/renderer/pages/CatalogWorkspace.tsx");
  const list = read("src/renderer/pages/Catalog.tsx");
  const detail = read("src/renderer/pages/CatalogItemDetail.tsx");
  const lib = read("src/renderer/lib/itsmStep4.ts");
  const ipc = read("src/shared/ipc.ts");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /itsm--scoped itsm--catalog/);
  assert.match(shell, /molecule\.itsm\.catalog\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.catalog\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /inactive item cannot be ordered/);
  assert.match(shell, /not an SLA and not billing/);
  assert.match(list, /<CatalogWorkspace view="ledger">/);
  assert.match(detail, /<CatalogWorkspace view="detail">/);
  assert.match(detail, /<CatalogWorkspace view="new">/);
  // Ledger honesty: inactive included (engine default is
  // active-only), visibility scope, not a global total.
  assert.match(list, /list\(\{ includeInactive: true \}\)/);
  assert.match(ipc, /includeInactive\?: boolean/);
  assert.match(list, /latest version of each item visible to your roles, inactive items included/);
  assert.match(list, /not a global total; search, filters and sorting cover loaded rows only/);
  assert.match(list, /Catalog total unknown until the ledger loads/);
  assert.match(list, /<CatalogSecondary title="Ledger scope/);
  assert.match(lib, /return "Unknown fulfilment"/);
  assert.match(lib, /return "Unknown field type"/);
  // Stale retention, safe errors, no raw rule JSON.
  for (const src of [list, detail]) {
    assert.match(src, /useCatalogLoad\(\)/);
    assert.match(src, /CatalogStaleBanner/);
    assert.match(src, /safeCatalogError/);
    assert.doesNotMatch(src, /\.error\?*\.message|details=\{error/);
  }
  assert.match(shell, /Stale data — the last successful load/);
  assert.doesNotMatch(detail, /JSON\.stringify\(item\.autoApproveWhen\)/);
  assert.match(detail, /auto-approve rule is recorded \(rule not shown\)/);
  assert.ok(detail.includes('<CatalogSecondary title="Ownership & visibility">'));
  // Catalog P0s: version/active, edit fields apply, secret picker,
  // pinned schema.
  assert.match(detail, /expectedVersion: item\.version/);
  assert.match(detail, /step4Catalog\.activate/);
  assert.match(detail, /Editing an inactive item stays inactive/);
  assert.match(detail, /subcategory: values\.subcategory\.trim\(\) \|\| null/);
  assert.match(detail, /slaPolicyId: values\.slaPolicyId\.trim\(\) \|\| null/);
  const order = read("src/renderer/components/CatalogOrderForm.tsx");
  assert.match(order, /listSecrets\(\)/);
  assert.match(order, /Picker only — never free text/);
  assert.match(order, /secretPicker\.names\.includes\(selected\)/);
  assert.match(order, /Secret references unavailable/);
  assert.doesNotMatch(order, /res\.error\.message/);
  const requestDetail = read("src/renderer/pages/RequestDetail.tsx");
  assert.match(requestDetail, /step4Catalog\.get\(res\.data\.catalogItemId, pinned\)/);
  assert.match(requestDetail, /c\.data\.version === pinned/);
  assert.match(requestDetail, /pinned catalog version/);
  const tail = css.slice(css.indexOf("#55 ITSM Service Catalog"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped\.itsm--catalog/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("itsm cmdb #56 workspace contract", () => {
  const shell = read("src/renderer/pages/CmdbWorkspace.tsx");
  const list = read("src/renderer/pages/Cmdb.tsx");
  const detail = read("src/renderer/pages/CiDetail.tsx");
  const lib = read("src/renderer/lib/itsmStep4.ts");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /itsm--scoped itsm--cmdb/);
  assert.match(shell, /molecule\.itsm\.cmdb\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.cmdb\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /unknown, never operational/);
  assert.match(shell, /recorded state only/);
  assert.match(list, /<CmdbWorkspace view="ledger">/);
  assert.match(detail, /<CmdbWorkspace view="detail">/);
  // Ledger honesty: 200 cap disclosed, total unknown, loaded-rows scope.
  assert.match(list, /at most 200 and reports no global total, so the total is unknown/);
  assert.match(list, /search, filters and sorting cover loaded rows only/);
  assert.match(list, /CMDB total unknown until the ledger loads/);
  assert.match(list, /<CmdbSecondary title="Ledger scope/);
  assert.match(lib, /return "Unknown status"/);
  assert.match(lib, /return "Unknown lifecycle"/);
  assert.match(lib, /return "Unknown relationship"/);
  // Stale retention + unavailable secondary sources, safe errors only.
  for (const src of [list, detail]) {
    assert.match(src, /useCmdbLoad\(\)/);
    assert.match(src, /CmdbStaleBanner/);
    assert.match(src, /safeCmdbError/);
    assert.doesNotMatch(src, /\.error\?*\.message|details=\{error/);
  }
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(detail, /Unavailable from the engine:/);
  assert.match(detail, /sections are not empty/);
  assert.ok(detail.includes('<CmdbSecondary title="Ownership & provenance">'));
  assert.ok(detail.includes('<CmdbSecondary title="Typed attributes">'));
  const tail = css.slice(css.indexOf("#56 ITSM CMDB"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped\.itsm--cmdb/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("itsm knowledge #57 workspace contract", () => {
  const shell = read("src/renderer/pages/KnowledgeWorkspace.tsx");
  const list = read("src/renderer/pages/Knowledge.tsx");
  const detail = read("src/renderer/pages/KnowledgeDetail.tsx");
  const lib = read("src/renderer/lib/itsmStep4.ts");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /itsm--scoped itsm--knowledge/);
  assert.match(shell, /molecule\.itsm\.knowledge\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.knowledge\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /reviewer distinct from the author/);
  assert.match(shell, /nothing auto-publishes/);
  assert.match(shell, /never silently/);
  assert.match(list, /<KnowledgeWorkspace view="ledger">/);
  assert.match(detail, /<KnowledgeWorkspace view="detail">/);
  // Ledger honesty: 200 cap disclosed, total unknown, loaded-rows scope.
  assert.match(list, /at most 200 and reports no global total, so the total is unknown/);
  assert.match(list, /search, filters and sorting cover loaded rows only/);
  assert.match(list, /Knowledge total unknown until the ledger loads/);
  assert.match(list, /<KnowledgeSecondary title="Ledger scope/);
  assert.match(lib, /return "Unknown state"/);
  assert.match(lib, /return "Unknown visibility"/);
  // Stale retention + unavailable secondary sources, safe errors only.
  for (const src of [list, detail]) {
    assert.match(src, /useKnowledgeLoad\(\)/);
    assert.match(src, /KnowledgeStaleBanner/);
    assert.match(src, /safeKnowledgeError/);
    assert.doesNotMatch(src, /\.error\?*\.message|details=\{error/);
  }
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(detail, /Unavailable from the engine:/);
  assert.match(detail, /sections are not empty/);
  assert.ok(detail.includes('<KnowledgeSecondary title="Details" defaultOpen>'));
  const tail = css.slice(css.indexOf("#57 ITSM Knowledge"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped\.itsm--knowledge/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("itsm sla #58 workspace contract", () => {
  const shell = read("src/renderer/pages/SlaWorkspace.tsx");
  const page = read("src/renderer/pages/Sla.tsx");
  const css = read("src/renderer/styles/components.css");
  const rust = read("rust/src/itsm_step4.rs");
  assert.match(shell, /itsm--scoped itsm--sla/);
  assert.match(shell, /molecule\.itsm\.sla\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.sla\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /"Policies"/);
  assert.match(shell, /"Calendars & holidays"/);
  assert.match(shell, /Breach history \(\$\{breachCount\} loaded\)/);
  assert.match(shell, /read access alone/);
  assert.match(shell, /never presented as/);
  assert.match(page, /<SlaWorkspace/);
  assert.match(page, /breachCount=\{loaded \? evaluations\.length : null\}/);
  // Ledger honesty: 200 cap, total unknown, loaded-rows scope, inactive included.
  assert.match(page, /at most the latest 200 breached evaluations/);
  assert.match(page, /engine reports no global total, so the total is unknown/);
  assert.match(page, /search, filters and sorting cover loaded rows only/);
  assert.match(page, /SLA totals unknown until the ledger loads/);
  assert.match(page, /includeInactive: true/);
  assert.match(page, /<SlaSecondary title="Ledger scope/);
  assert.match(page, /"Unknown state"/);
  assert.match(page, /"Unknown target"/);
  assert.match(page, /scope recorded, not shown/);
  assert.doesNotMatch(page, /JSON\.stringify\(p\.scope\)/);
  // Stale retention + unavailable sources, safe errors only.
  assert.match(page, /useSlaLoad\(\)/);
  assert.match(page, /SlaStaleBanner/);
  assert.match(page, /safeSlaError/);
  assert.match(page, /Unavailable from the engine:/);
  assert.match(page, /they are not empty/);
  assert.doesNotMatch(page, /\.error\?*\.message|details=\{error/);
  assert.match(shell, /Stale data — the last successful load/);
  // Evaluate permission fix: human evaluate requires manage, not read.
  assert.match(rust, /"itsm\.sla\.evaluate", Some\(PERM_SLA_MANAGE\)/);
  assert.doesNotMatch(rust, /"itsm\.sla\.evaluate", Some\(PERM_SLA_READ\)/);
  const tail = css.slice(css.indexOf("#58 ITSM SLA"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped\.itsm--sla/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("itsm sla #58 P0 pause/matching/pin/no-policy contract", () => {
  const page = read("src/renderer/pages/Sla.tsx");
  const card = read("src/renderer/components/SlaStatus.tsx");
  const rust = read("rust/src/itsm_step4.rs");
  const itsm = read("rust/src/itsm.rs");
  const migrations = read("rust/src/migrations.rs");
  // No-policy is an engine verdict, unknown stays unknown.
  assert.match(card, /slaStatus === "no-policy"/);
  assert.match(card, /Unknown — unevaluated/);
  assert.match(card, /not &ldquo;no SLA&rdquo; and not on track/);
  assert.match(card, /last engine evaluation/);
  assert.doesNotMatch(card, /No SLA policy applies to this \{recordKind\}\. The engine assigns/);
  // pauseOnPending honest: incident-only, requests not applicable.
  assert.match(page, /requests\s+have no pending-requester state/);
  assert.match(page, /values\.recordType === "incident" &&/);
  assert.match(rust, /pauseOnPendingRequester applies to incidents only/);
  assert.match(itsm, /pause_on_pending_requester/);
  // Matching: specificity, malformed scope fail-closed, explicit
  // inactive does not fall through.
  assert.match(rust, /sla_scope_specificity/);
  assert.match(rust, /never silently falls through/);
  assert.match(rust, /validate_sla_scope/);
  // Version pin / explicit rebaseline, persisted in v32.
  assert.match(migrations, /MIGRATION_V32_SQL/);
  assert.match(migrations, /calendar_snapshot_json/);
  assert.match(rust, /pinned baseline/);
  assert.match(rust, /"rebaselined": rebaseline/);
  assert.match(page, /pinned v\$\{r\.policyVersion\}/);
  assert.match(page, /until explicitly rebaselined/);
  // Pause clock freezes elapsed; resume counts working minutes once.
  assert.match(rust, /Elapsed working time freezes at the pause start/);
  assert.match(rust, /added ONCE to the record total/);
  assert.match(rust, /start_sla_pause/);
  assert.match(rust, /stop_sla_pause/);
});

test("itsm changes #59 workspace contract", () => {
  const shell = read("src/renderer/pages/ChangesWorkspace.tsx");
  const list = read("src/renderer/pages/Changes.tsx");
  const detail = read("src/renderer/pages/ChangeDetail.tsx");
  const lib = read("src/renderer/lib/itsm.ts");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /itsm--scoped itsm--changes/);
  assert.match(shell, /molecule\.itsm\.changes\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.changes\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /approved is not executed/);
  assert.match(shell, /executed\s+change has not been verified/);
  assert.match(shell, /never presented as approved/);
  assert.match(list, /<ChangesWorkspace view="ledger">/);
  assert.match(detail, /<ChangesWorkspace view="detail">/);
  // Ledger honesty: engine total, latest 100, loaded-rows scope.
  assert.match(list, /Showing \$\{rows\.length\} of \$\{total/);
  assert.match(list, /latest 100 loaded; search, filters and sorting cover loaded rows only/);
  assert.match(list, /Change total unknown until the ledger loads/);
  assert.match(list, /<ChangesSecondary title="Ledger scope/);
  assert.match(lib, /return "Unknown state"/);
  assert.match(lib, /return "Unknown approval"/);
  assert.match(lib, /return "Unknown execution"/);
  assert.match(lib, /return "Unknown verification"/);
  assert.match(lib, /return "Unknown risk"/);
  // Stale retention + unavailable secondary sources, safe errors only.
  for (const src of [list, detail]) {
    assert.match(src, /useChangesLoad\(\)/);
    assert.match(src, /ChangesStaleBanner/);
    assert.match(src, /safeChangeError/);
    assert.doesNotMatch(src, /\.error\?*\.message|details=\{error/);
  }
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(detail, /Unavailable from the engine:/);
  assert.match(detail, /sections are not empty/);
  assert.ok(detail.includes('<ChangesSecondary title="Attachments (references only)">'));
  assert.ok(detail.includes('<ChangesSecondary title="Custom fields">'));
  const tail = css.slice(css.indexOf("#59 ITSM Changes"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped\.itsm--changes/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("itsm pending approvals #60 workspace contract", () => {
  const shell = read("src/renderer/pages/PendingApprovalsWorkspace.tsx");
  const page = read("src/renderer/pages/PendingApprovals.tsx");
  const lib = read("src/renderer/lib/itsm.ts");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /itsm--scoped itsm--pending-approvals/);
  assert.match(shell, /molecule\.itsm\.pendingApprovals\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.pendingApprovals\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /separate from\s+the AAA Approvals screen/);
  assert.match(shell, /waiting workflow run is not an approval/);
  assert.match(shell, /requester cannot\s+approve their own record \(R1\)/);
  assert.match(shell, /delegation decides nothing/);
  assert.match(page, /<PendingApprovalsWorkspace>/);
  // Queue honesty: engine total, latest 100, loaded-rows scope.
  assert.match(page, /Showing \$\{rows\.length\} loaded pending approvals/);
  assert.match(page, /latest 100 loaded; \$\{generic\.length\} generic, latest 200 loaded/);
  // Aggregate queue: generic + change, Rust eligibility, CAS, read perm.
  assert.match(page, /listGenericApprovals\(\{ state: "pending" \}\)/);
  assert.match(page, /itsm\.approval:read/);
  assert.match(page, /expectedVersion: row\.approval\.version/);
  assert.match(page, /expectedVersion: row\.change\.approval\?\.version/);
  assert.match(page, /approval\.eligible/);
  assert.match(page, /Generic approvals unavailable/);
  assert.match(page, /Change approvals unavailable/);
  assert.match(page, /Pending-approval total unknown until the queue loads/);
  assert.match(page, /of loaded awaiting your decision/);
  assert.match(page, /<PendingApprovalsSecondary title="Queue scope/);
  assert.match(lib, /return "Unknown policy"/);
  assert.match(page, /unknown risk never looks low\/benign/);
  assert.match(page, /Eligibility unknown — reload before deciding/);
  // Stale retention, approver-list honesty, safe errors only.
  assert.match(page, /usePendingApprovalsLoad\(\)/);
  assert.match(page, /PendingApprovalsStaleBanner/);
  assert.match(page, /safePendingApprovalError/);
  assert.doesNotMatch(page, /\.error\?*\.message|details=\{error/);
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(page, /Approver list unavailable/);
  assert.match(page, /does not mean no approvers exist/);
  const tail = css.slice(css.indexOf("#60 ITSM Pending Approvals"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped\.itsm--pending-approvals/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("itsm change calendar #61 workspace contract", () => {
  const shell = read("src/renderer/pages/ChangeCalendarWorkspace.tsx");
  const page = read("src/renderer/pages/ChangeCalendar.tsx");
  const lib = read("src/renderer/lib/itsm.ts");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /itsm--scoped itsm--change-calendar/);
  assert.match(shell, /molecule\.itsm\.changeCalendar\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.changeCalendar\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /no CAB schedule, so none is shown/);
  assert.match(shell, /unscheduled\s+changes do not appear/);
  assert.match(page, /<ChangeCalendarWorkspace>/);
  assert.match(page, /<ChangeCalendarSecondary title="Calendar scope/);
  assert.match(page, /kind filter covers loaded entries only/);
  assert.match(page, /no overlay is inferred/);
  assert.doesNotMatch(page, /no CMDB yet/);
  // Unknown stays unknown; labels not raw engine values.
  assert.match(page, /changeTypeLabel\(change\.changeType\)/);
  assert.match(page, /changeLifecycleLabel\(change\.lifecycleState\)/);
  assert.match(lib, /return "Unknown conflict"/);
  assert.match(lib, /return "Unknown entry kind"/);
  assert.match(page, /"Unknown state"/);
  // Stale retention, safe errors only, empty never claimed when stale.
  assert.match(page, /useChangeCalendarLoad\(\)/);
  assert.match(page, /ChangeCalendarStaleBanner/);
  assert.match(page, /safeChangeCalendarError/);
  assert.doesNotMatch(page, /\.error\.message|details=\{error\.message\}/);
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(page, /Entries for this range are unknown/);
  assert.match(page, /loading && !result/);
  assert.match(page, /error && !result/);
  const tail = css.slice(css.indexOf("#61 ITSM Change Calendar"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped\.itsm--change-calendar/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("itsm change templates #62 workspace contract", () => {
  const shell = read("src/renderer/pages/ChangeTemplatesWorkspace.tsx");
  const page = read("src/renderer/pages/ChangeTemplates.tsx");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /itsm--scoped itsm--change-templates/);
  assert.match(shell, /molecule\.itsm\.changeTemplates\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.changeTemplates\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\("\/app\/changes\/calendar"\)/);
  assert.match(shell, /only the latest version of each/);
  assert.match(shell, /no per-template pre-approved-by/);
  assert.match(shell, /deviation voids pre-approval|voids\s+pre-approval/);
  assert.match(page, /<ChangeTemplatesWorkspace>/);
  assert.match(page, /<ChangeTemplatesSecondary title="Template scope/);
  assert.match(page, /latest version of each template id, inactive included/);
  assert.match(page, /search and sorting cover loaded rows only/);
  assert.match(page, /Template total unknown until/);
  // Stale retention, safe errors only, empty never claimed when stale.
  assert.match(page, /useChangeTemplatesLoad\(\)/);
  assert.match(page, /ChangeTemplatesStaleBanner/);
  assert.match(page, /safeChangeTemplateError/);
  assert.doesNotMatch(page, /\.error\.message|details=\{error\.message\}/);
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(page, /Templates unknown/);
  assert.match(page, /loading && !hasLoaded/);
  assert.match(page, /error && !hasLoaded/);
  const tail = css.slice(css.indexOf("#62 ITSM Change Templates"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped\.itsm--change-templates/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("itsm custom fields #63 workspace contract", () => {
  const shell = read("src/renderer/pages/CustomFieldsWorkspace.tsx");
  const page = read("src/renderer/pages/CustomFields.tsx");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /itsm--scoped itsm--custom-fields/);
  assert.match(shell, /molecule\.itsm\.customFields\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.customFields\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\("\/app\/incidents"\)/);
  assert.match(shell, /incident-record definitions/);
  assert.match(shell, /other record/);
  assert.match(shell, /never rewrites, deletes, or/);
  assert.match(page, /<CustomFieldsWorkspace>/);
  assert.match(page, /<CustomFieldsSecondary title="Definition scope/);
  assert.match(page, /search, filters and sorting cover loaded rows only/);
  assert.match(page, /Definition total unknown until/);
  assert.match(page, /Unknown status/);
  // Stale retention, safe errors only, empty never claimed when stale.
  assert.match(page, /useCustomFieldsLoad\(\)/);
  assert.match(page, /CustomFieldsStaleBanner/);
  assert.match(page, /safeCustomFieldError/);
  assert.doesNotMatch(page, /\.error\.message|details=\{error\.message\}/);
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(page, /loading && !hasLoaded/);
  assert.match(page, /error && !hasLoaded/);
  const tail = css.slice(css.indexOf("#63 ITSM Custom Fields"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped\.itsm--custom-fields/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("itsm event outbox #64 workspace contract", () => {
  const shell = read("src/renderer/pages/OutboxWorkspace.tsx");
  const page = read("src/renderer/pages/Outbox.tsx");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /itsm--scoped itsm--outbox/);
  assert.match(shell, /molecule\.itsm\.outbox\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.outbox\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\("\/app\/incidents"\)/);
  assert.match(shell, /latest 50/);
  assert.match(shell, /not proof every consumer processed/);
  assert.match(shell, /Kafka\n?\s*not-configured means local outbox only/);
  assert.match(page, /<OutboxWorkspace>/);
  assert.match(page, /<OutboxSecondary title="Per-consumer delivery/);
  assert.match(page, /<OutboxSecondary title="Kafka/);
  assert.match(page, /<OutboxSecondary title="Replay/);
  assert.match(page, /search and sorting cover loaded rows only/);
  assert.match(page, /Event total unknown until/);
  assert.match(page, /Unknown status/);
  assert.match(page, /Error recorded \(not shown\)/);
  assert.match(page, /useOutboxLoad\(\)/);
  assert.match(page, /OutboxStaleBanner/);
  assert.match(page, /safeOutboxError/);
  assert.doesNotMatch(page, /\.error\.message|details=\{error\.message\}/);
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(page, /loading && !hasLoaded/);
  assert.match(page, /error && !hasLoaded/);
  const tail = css.slice(css.indexOf("#64 ITSM Event Outbox"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped\.itsm--outbox/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("itsm event stream #65 workspace contract", () => {
  const shell = read("src/renderer/pages/EventsWorkspace.tsx");
  const page = read("src/renderer/pages/Events.tsx");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /itsm--scoped itsm--events/);
  assert.match(shell, /molecule\.itsm\.events\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.events\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\("\/app\/incidents"\)/);
  assert.match(shell, /25 per page/);
  assert.match(shell, /not a live/);
  assert.match(shell, /total is unknown/);
  assert.match(page, /<EventsWorkspace>/);
  assert.match(page, /<EventsSecondary title="Filters/);
  assert.match(page, /Search and sorting cover this loaded page only/);
  assert.match(page, /Event total unknown until/);
  assert.match(page, /Unknown module/);
  assert.match(page, /Field names only/);
  assert.doesNotMatch(page, /detail\.raw|jsonBlock/);
  assert.match(page, /useEventsLoad\(\)/);
  assert.match(page, /EventsStaleBanner/);
  assert.match(page, /safeEventsError/);
  assert.doesNotMatch(page, /\.error\.message|details=\{error\.message\}/);
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(page, /loading && !hasLoaded/);
  assert.match(page, /error && !hasLoaded/);
  const tail = css.slice(css.indexOf("#65 ITSM Event Stream"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped\.itsm--events/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("itsm automation rules #66 workspace contract", () => {
  const shell = read("src/renderer/pages/AutomationRulesWorkspace.tsx");
  const page = read("src/renderer/pages/EcaRules.tsx");
  const step5 = read("src/renderer/lib/step5.ts");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /itsm--scoped itsm--automation-rules/);
  assert.match(shell, /molecule\.itsm\.automationRules\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.automationRules\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\("\/app\/incidents"\)/);
  assert.match(shell, /Enabled means eligible/);
  assert.match(shell, /latest 10 runs only/);
  assert.match(shell, /dry run/);
  assert.match(page, /<AutomationRulesWorkspace>/);
  assert.match(page, /<AutomationRulesSecondary title="Rule scope/);
  assert.match(page, /<AutomationRulesSecondary title="Condition"/);
  assert.match(page, /<AutomationRulesSecondary title="Actions — parameter names only"/);
  assert.match(page, /<AutomationRulesSecondary title="Recent runs — latest 10 only">/);
  assert.match(page, /search and sorting cover loaded rows only/);
  assert.match(page, /Rule total unknown until/);
  assert.match(page, /Unknown version/);
  assert.match(page, /Unknown condition shape/);
  assert.match(page, /parameters:/);
  assert.doesNotMatch(page, /prettyJson\(action\.params\)|prettyJson\(raw\)|prettyJson\(initial\.condition\)/);
  assert.match(page, /useAutomationRulesLoad\(\)/);
  assert.match(page, /AutomationRulesStaleBanner/);
  assert.match(page, /Stale detail/);
  assert.match(page, /safeAutomationRuleError/);
  assert.doesNotMatch(page, /\.error\.message|details=\{error\.message\}/);
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(page, /loading && !hasLoaded/);
  assert.match(page, /error && !hasLoaded/);
  // Engine run shape: conditionResult boolean, ok outcomes, createdAt.
  assert.match(step5, /typeof conditionRaw === "boolean"/);
  assert.match(step5, /"Unknown outcome"/);
  assert.match(step5, /pick\(r, "createdAt", "created_at"\)/);
  const tail = css.slice(css.indexOf("#66 ITSM Automation Rules"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped\.itsm--automation-rules/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("itsm integrations #67 workspace contract", () => {
  const shell = read("src/renderer/pages/IntegrationsWorkspace.tsx");
  const page = read("src/renderer/pages/Integrations.tsx");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /itsm--scoped itsm--integrations/);
  assert.match(shell, /molecule\.itsm\.integrations\.focus\.v1/);
  assert.match(shell, /molecule\.itsm\.integrations\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\("\/app\/incidents"\)/);
  assert.match(shell, /configured is not live-verified/);
  assert.match(shell, /supported_untested/);
  assert.match(shell, /latest 10 only/);
  assert.match(page, /<IntegrationsWorkspace>/);
  assert.match(page, /<IntegrationsSecondary title="Capabilities"/);
  assert.match(page, /<IntegrationsSecondary title="Mappings"/);
  assert.match(page, /<IntegrationsSecondary title="Recent sync runs — latest 10 only"/);
  assert.match(page, /<IntegrationsSecondary title="Correlations/);
  assert.match(page, /search and sorting cover loaded rows only/);
  assert.match(page, /Instance total unknown until/);
  assert.match(page, /Unknown health/);
  assert.match(page, /Manual review source unavailable/);
  assert.match(page, /Health source unavailable/);
  assert.match(page, /Stale detail/);
  assert.match(page, /credential reference configured \(not shown\)/);
  assert.doesNotMatch(page, /prettyJson|authSecretId\}<\/span>/);
  assert.match(page, /useIntegrationsLoad\(\)/);
  assert.match(page, /IntegrationsStaleBanner/);
  assert.match(page, /safeIntegrationError/);
  assert.doesNotMatch(page, /\.error\.message|details=\{error\.message\}/);
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(page, /loading && !hasLoaded/);
  assert.match(page, /error && !hasLoaded/);
  const tail = css.slice(css.indexOf("#67 ITSM Integrations"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.itsm(?!-)/m);
  assert.match(tail, /\.itsm--scoped\.itsm--integrations/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("intelligence search #68 workspace contract", () => {
  const shell = read("src/renderer/pages/SearchWorkspace.tsx");
  const page = read("src/renderer/pages/Search.tsx");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /intelligence--scoped intelligence--search/);
  assert.match(shell, /molecule\.intelligence\.search\.focus\.v1/);
  assert.match(shell, /molecule\.intelligence\.search\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\("\/app\/search\/status"\)/);
  assert.match(shell, /navigate\("\/app\/intelligence"\)/);
  assert.match(shell, /permission-filtered/);
  assert.match(shell, /empty page is not proof/);
  assert.match(shell, /25 results|25 per page/);
  assert.match(page, /<SearchWorkspace>/);
  assert.match(page, /<SearchSecondary/);
  assert.match(page, /Advanced filters/);
  assert.match(page, /engine-reported/);
  assert.match(page, /Result total unknown until/);
  assert.match(page, /Index status unavailable/);
  assert.match(page, /No records you may read match/);
  assert.match(page, /useSearchLoad\(\)/);
  assert.match(page, /SearchStaleBanner/);
  assert.match(page, /safeSearchError/);
  assert.doesNotMatch(page, /details=\{[^}]*error\.message/);
  assert.match(shell, /Stale results — the last successful search/);
  assert.match(page, /loading && !hasLoaded/);
  assert.match(page, /error && !hasLoaded/);
  const tail = css.slice(css.indexOf("#68 Intelligence Search"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.intelligence(?!-)/m);
  assert.match(tail, /\.intelligence--scoped \.intelligence-subtabs/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("intelligence search index #69 workspace contract", () => {
  const shell = read("src/renderer/pages/SearchIndexWorkspace.tsx");
  const page = read("src/renderer/pages/SearchStatus.tsx");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /intelligence--scoped intelligence--search-index/);
  assert.match(shell, /molecule\.intelligence\.searchIndex\.focus\.v1/);
  assert.match(shell, /molecule\.intelligence\.searchIndex\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\("\/app\/search"\)/);
  assert.match(shell, /navigate\("\/app\/intelligence"\)/);
  assert.match(shell, /configured is not available/);
  assert.match(shell, /never zero/);
  assert.match(shell, /secret reference only/);
  assert.match(page, /<SearchIndexWorkspace>/);
  assert.match(page, /<SearchIndexSecondary title="Elasticsearch detail">/);
  assert.match(page, /<SearchIndexSecondary title="Indexed-field mappings/);
  assert.match(page, /<SearchIndexSecondary title="Elasticsearch administration">/);
  assert.match(page, /Unknown provider/);
  assert.match(page, /Unknown state/);
  assert.match(page, /Mappings unknown/);
  assert.match(page, /Error recorded \(detail not shown\)/);
  assert.match(page, /useSearchIndexLoad\(\)/);
  assert.match(page, /SearchIndexStaleBanner/);
  assert.match(page, /safeSearchIndexError/);
  assert.doesNotMatch(page, /\.error\.message|details=\{error\.message\}/);
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(page, /loading && !hasLoaded/);
  assert.match(page, /error && !hasLoaded/);
  const tail = css.slice(css.indexOf("#69 Intelligence Search Index"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.intelligence(?!-)/m);
  assert.match(tail, /\.intelligence--scoped\.intelligence--search-index/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("intelligence decision #70 workspace contract", () => {
  const shell = read("src/renderer/pages/DecisionWorkspace.tsx");
  const page = read("src/renderer/pages/DecisionIntelligence.tsx");
  const step9 = read("src/renderer/lib/step9.ts");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /intelligence--scoped intelligence--decision/);
  assert.match(shell, /molecule\.intelligence\.decision\.focus\.v1/);
  assert.match(shell, /molecule\.intelligence\.decision\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\("\/app\/search"\)/);
  assert.match(shell, /navigate\("\/app\/search\/status"\)/);
  assert.match(shell, /never\s+auto-applied/);
  assert.match(shell, /no confidence score/);
  assert.match(page, /<DecisionWorkspace>/);
  assert.match(page, /<DecisionSecondary title="Laya prototype \(evaluation-only\)">/);
  assert.match(page, /<DecisionSecondary title="Model registry">/);
  assert.match(page, /<DecisionSecondary title="Datasets">/);
  assert.match(page, /<DecisionSecondary title="Evaluations">/);
  assert.match(page, /<DecisionSecondary title="Advanced intelligence \(Step 12\)">/);
  assert.match(page, /Review queue unavailable/);
  assert.match(page, /Source unavailable or stale/);
  assert.match(page, /useDecisionLoad\(\)/);
  assert.match(page, /DecisionStaleBanner/);
  assert.match(page, /safeDecisionError/);
  assert.doesNotMatch(page, /\.error\.message|details=\{error\.message\}/);
  assert.match(shell, /Stale data — the last successful load/);
  assert.match(page, /loading && !hasLoaded/);
  assert.match(page, /error && !hasLoaded/);
  assert.match(step9, /return "Unknown state"/);
  assert.match(step9, /return "Unknown health"/);
  const tail = css.slice(css.indexOf("#70 Intelligence Decision"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.intelligence(?!-)/m);
  assert.match(tail, /\.intelligence--scoped\.intelligence--decision/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("administration secret references #71 workspace contract", () => {
  const shell = read("src/renderer/pages/SecretsWorkspace.tsx");
  const page = read("src/renderer/pages/Secrets.tsx");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /admin--scoped admin--secrets/);
  assert.match(shell, /molecule\.admin\.secrets\.focus\.v1/);
  assert.match(shell, /molecule\.admin\.secrets\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\(tab\.path\)/);
  assert.match(shell, /"\/app\/vault"/);
  assert.match(shell, /"\/app\/health"/);
  assert.match(shell, /"\/app\/settings"/);
  assert.match(shell, /write-only and never shown/);
  assert.match(shell, /never an empty list/);
  assert.match(page, /<SecretsWorkspace>/);
  assert.match(page, /<SecretsSecondary title="References, metadata, and material">/);
  assert.match(page, /useSecretsLoad\(\)/);
  assert.match(page, /SecretsStaleBanner/);
  assert.match(page, /safeSecretError/);
  assert.doesNotMatch(page, /\.error\.message|details=\{error\.message\}/);
  assert.doesNotMatch(page, /allowShowHide/);
  assert.match(page, /there is no reveal/);
  assert.match(page, /disabled=\{rotate\}/);
  assert.match(page, /Unknown type/);
  assert.match(page, /Unknown date/);
  assert.match(page, /loading && !secretsLoad\.hasLoaded/);
  assert.match(page, /error && !secretsLoad\.hasLoaded/);
  assert.match(shell, /Stale data — the last successful load/);
  const tail = css.slice(css.indexOf("#71 Administration Secret References"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.admin(?!-)/m);
  assert.match(tail, /\.admin--scoped \.admin-subtabs/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("administration vault #72 workspace contract", () => {
  const shell = read("src/renderer/pages/VaultWorkspace.tsx");
  const page = read("src/renderer/pages/Vault.tsx");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /admin--scoped admin--vault/);
  assert.match(shell, /molecule\.admin\.vault\.focus\.v1/);
  assert.match(shell, /molecule\.admin\.vault\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\(tab\.path\)/);
  assert.match(shell, /"\/app\/secrets"/);
  assert.match(shell, /"\/app\/health"/);
  assert.match(shell, /"\/app\/settings"/);
  assert.match(shell, /values never shown/);
  assert.match(shell, /never an empty list or a zero count/);
  assert.match(page, /<VaultWorkspace>/);
  assert.match(page, /<VaultSecondary title="Envelope encryption, bindings, and recovery">/);
  assert.match(page, /applySource\(prev, st, isRecord\)/);
  assert.match(page, /applySource\(prev, sec, isArray\)/);
  assert.match(page, /applySource\(prev, bind, isArray\)/);
  assert.match(page, /applySource\(prev, aud, isRecord\)/);
  assert.match(page, /VaultStaleBanner/);
  assert.match(page, /safeVaultError/);
  assert.doesNotMatch(page, /\.error\.message|details=\{error\.message\}/);
  assert.doesNotMatch(page, /allowShowHide/);
  assert.match(page, /write-only, never displayed again/);
  assert.match(page, /not an empty or zero reading/);
  assert.match(page, /not an empty vault/);
  assert.match(page, /not an empty binding list/);
  assert.match(page, /No secrets recorded/);
  assert.match(page, /loading && !status\.hasLoaded/);
  assert.match(shell, /Stale data — the latest refresh failed/);
  const tail = css.slice(css.indexOf("#72 Administration Vault"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.admin(?!-)/m);
  assert.match(tail, /\.admin--scoped\.admin--vault/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("administration service health #73 workspace contract", () => {
  const shell = read("src/renderer/pages/HealthWorkspace.tsx");
  const page = read("src/renderer/pages/Health.tsx");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /admin--scoped admin--health/);
  assert.match(shell, /molecule\.admin\.health\.focus\.v1/);
  assert.match(shell, /molecule\.admin\.health\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\(tab\.path\)/);
  assert.match(shell, /"\/app\/secrets"/);
  assert.match(shell, /"\/app\/vault"/);
  assert.match(shell, /"\/app\/settings"/);
  assert.match(shell, /configured is not running/);
  assert.match(shell, /never an empty list or a zero/);
  assert.match(page, /<HealthWorkspace>/);
  assert.match(page, /<HealthSecondary title="Known services/);
  assert.match(page, /applySource\(prev, statusRes, isRecord\)/);
  assert.match(page, /applySource\(prev, healthRes, isArray\)/);
  assert.match(page, /HealthStaleBanner/);
  assert.match(page, /safeHealthError/);
  assert.doesNotMatch(page, /\.error\.message|details=\{error\.message\}/);
  assert.match(page, /Unknown state/);
  assert.match(page, /Unknown date/);
  assert.match(page, /state unknown, not healthy/);
  assert.match(page, /not an empty or healthy reading/);
  assert.match(page, /loading && !health\.hasLoaded/);
  assert.match(page, /health\.error && !health\.hasLoaded/);
  assert.match(shell, /Stale data — the latest refresh failed/);
  const tail = css.slice(css.indexOf("#73 Administration Service Health"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.admin(?!-)/m);
  assert.match(tail, /\.admin--scoped\.admin--health/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("administration approvals #74 workspace contract", () => {
  const shell = read("src/renderer/pages/ApprovalsWorkspace.tsx");
  const page = read("src/renderer/pages/Approvals.tsx");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /admin--scoped admin--approvals/);
  assert.match(shell, /molecule\.admin\.approvals\.focus\.v1/);
  assert.match(shell, /molecule\.admin\.approvals\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\(tab\.path\)/);
  assert.match(shell, /"\/app\/secrets"/);
  assert.match(shell, /"\/app\/vault"/);
  assert.match(shell, /"\/app\/health"/);
  assert.match(shell, /"\/app\/settings"/);
  assert.match(shell, /never an execution/);
  assert.match(shell, /never an empty queue or a zero/);
  assert.match(shell, /decisions are not\s+offered on stale data/);
  assert.match(page, /<ApprovalsWorkspace>/);
  assert.match(page, /<ApprovalsSecondary title="What approval does and does not do">/);
  assert.match(page, /<ApprovalsSecondary title="Who can request and decide">/);
  assert.match(page, /applySource\(prev, statusRes, isRecord\)/);
  assert.match(page, /applySource\(prev, approvalsRes, isArray\)/);
  assert.match(page, /ApprovalsStaleBanner/);
  assert.match(page, /safeApprovalError/);
  assert.doesNotMatch(page, /\.error\.message|details=\{error\.message\}/);
  assert.doesNotMatch(page, /WORKFLOW_STATES|Ready for execution|Recovery required/);
  assert.match(page, /Unknown state/);
  assert.match(page, /Unknown date/);
  assert.match(page, /Count unknown/);
  assert.match(page, /not an empty queue/);
  assert.match(page, /self-approval and self-rejection/);
  assert.match(page, /aaa\.intent:read/);
  assert.match(page, /aaa\.apply:request/);
  assert.match(page, /change:approve/);
  assert.match(page, /mutationsPaused/);
  assert.match(page, /loading && !approvals\.hasLoaded/);
  assert.match(page, /approvals\.error && !approvals\.hasLoaded/);
  assert.match(shell, /Stale data — the latest refresh failed/);
  const tail = css.slice(css.indexOf("#74 Administration Approvals"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.admin(?!-)/m);
  assert.match(tail, /\.admin--scoped\.admin--approvals/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("administration settings #75 workspace contract", () => {
  const shell = read("src/renderer/pages/SettingsWorkspace.tsx");
  const page = read("src/renderer/pages/Settings.tsx");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /admin--scoped admin--settings/);
  assert.match(shell, /molecule\.admin\.settings\.focus\.v1/);
  assert.match(shell, /molecule\.admin\.settings\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\(tab\.path\)/);
  assert.match(shell, /"\/app\/secrets"/);
  assert.match(shell, /"\/app\/vault"/);
  assert.match(shell, /"\/app\/health"/);
  assert.match(shell, /"\/app\/approvals"/);
  assert.match(shell, /"\/app\/profile"/);
  assert.match(shell, /"\/app\/help"/);
  assert.match(shell, /never sent/);
  assert.match(shell, /saving is paused on\s+stale settings/);
  assert.match(shell, /never the built-in defaults/);
  assert.match(page, /<SettingsWorkspace>/);
  assert.match(page, /<SettingsSecondary title="What the engine stores/);
  assert.match(page, /<SettingsSecondary title="About Molecule">/);
  assert.match(page, /applySource<AppStatus>\(prev, statusRes, isRecord\)/);
  assert.match(page, /applySource<AppSettings>\(prev, settingsRes, isRecord\)/);
  assert.match(page, /SettingsStaleBanner/);
  assert.match(page, /safeSettingsError\(res\.error\)/);
  assert.match(page, /savePaused/);
  assert.match(page, /policy:admin/);
  assert.match(page, /update:admin/);
  assert.match(page, /not the built-in defaults presented as engine values/);
  assert.match(page, /loading && !settingsSource\.hasLoaded/);
  assert.match(page, /settingsSource\.error && !settingsSource\.hasLoaded/);
  assert.match(page, /loading && !statusSource\.hasLoaded/);
  assert.match(page, /Unknown — instance status unavailable/);
  assert.doesNotMatch(page, /0\.2\.0-phase-c/);
  assert.match(shell, /Stale data — the latest refresh failed/);
  const tail = css.slice(css.indexOf("#75 Administration Settings"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.admin(?!-)/m);
  assert.match(tail, /\.admin--scoped\.admin--settings/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("administration profile #76 workspace contract", () => {
  const shell = read("src/renderer/pages/ProfileWorkspace.tsx");
  const page = read("src/renderer/pages/HelpProfile.tsx");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /admin--scoped admin--profile/);
  assert.match(shell, /molecule\.admin\.profile\.focus\.v1/);
  assert.match(shell, /molecule\.admin\.profile\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\(tab\.path\)/);
  assert.match(shell, /"\/app\/secrets"/);
  assert.match(shell, /"\/app\/vault"/);
  assert.match(shell, /"\/app\/health"/);
  assert.match(shell, /"\/app\/approvals"/);
  assert.match(shell, /"\/app\/settings"/);
  assert.match(shell, /"\/app\/help"/);
  assert.match(shell, /aria-current="page">Profile/);
  assert.match(shell, /sign-in\s+snapshot/);
  assert.match(shell, /never\s+presented as current/);
  assert.match(shell, /Design\s+preview is not\s+authentication/);
  assert.match(shell, /No session token, password, MFA/);
  assert.match(page, /<ProfileWorkspace>/);
  assert.match(page, /<ProfileSecondary title="What API tokens will and will not do">/);
  assert.match(page, /<ProfileSecondary title="Where secrets live today">/);
  assert.match(page, /getApi\(\)\.refreshSession\(\)/);
  assert.match(page, /ProfileStaleBanner stale=\{stale\}/);
  assert.match(page, /setStale\(true\)/);
  assert.match(page, /Unknown — not reported/);
  assert.match(page, /Unknown in design preview/);
  assert.match(page, /Not available yet/);
  assert.match(page, /issue #34/);
  assert.match(page, /the engine enforces/);
  assert.doesNotMatch(page, /session\.sessionId|\.error\.message/);
  assert.match(shell, /Stale data — this session could not be re-verified/);
  const tail = css.slice(css.indexOf("#76 Administration Profile"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.admin(?!-)/m);
  assert.match(tail, /\.admin--scoped\.admin--profile/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("administration help #77 workspace contract", () => {
  const shell = read("src/renderer/pages/HelpWorkspace.tsx");
  const page = read("src/renderer/pages/HelpProfile.tsx");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /admin--scoped admin--help/);
  assert.match(shell, /molecule\.admin\.help\.focus\.v1/);
  assert.match(shell, /molecule\.admin\.help\.guide\.v1/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  assert.match(shell, /open=\{!focus && open\}/);
  assert.match(shell, /navigate\(tab\.path\)/);
  for (const p of ["/app/secrets","/app/vault","/app/health","/app/approvals","/app/settings","/app/profile"]) {
    assert.ok(shell.includes(`"${p}"`), p);
  }
  assert.match(shell, /aria-current="page">Help/);
  assert.match(shell, /only shortcuts that exist in this build/);
  assert.match(shell, /fires even while typing/);
  assert.match(shell, /never fire\s+while typing/);
  assert.match(shell, /no support desk, external/);
  assert.match(shell, /never healthy, empty or zero/);
  assert.match(page, /<HelpWorkspace>/);
  assert.match(page, /<HelpSecondary title="Automation Studio in five steps">/);
  assert.match(page, /<HelpSecondary title="Where things live">/);
  assert.match(page, /<HelpSecondary title="What this page does not do">/);
  assert.match(page, /Ctrl\/Cmd\+Y/);
  assert.match(page, /never fire while you are typing/);
  assert.match(page, /only with manage permission/);
  assert.match(page, /can never approve itself/);
  assert.doesNotMatch(page, /Shortcuts never fire while you are typing/);
  const tail = css.slice(css.indexOf("#77 Administration Help"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.admin(?!-)/m);
  assert.match(tail, /\.admin--scoped\.admin--help/);
  assert.match(tail, /prefers-reduced-motion/);
});

test("final P0 approvals version, delegation step, custom fields contract", () => {
  const cf = read("src/renderer/pages/CustomFields.tsx");
  for (const t of ["textarea","integer","decimal","datetime","multi-choice","duration","url","email","ip-address","subnet","mac-address","hostname","ci-reference","user-reference","record-reference"]) {
    assert.ok(cf.includes(`"${t}"`), t);
  }
  for (const rt of ["incident","change","problem","request","ci","catalog","knowledge"]) {
    assert.ok(cf.includes(`"${rt}"`), rt);
  }
  assert.match(cf, /listCustomFieldDefinitions\(true, recordType\)/);
  assert.match(cf, /recordType: values\.recordType/);
  assert.doesNotMatch(cf, /recordType: "incident",\n\s+key: values\.key/);
  const ipc = read("src/shared/ipc.ts");
  assert.match(ipc, /RevokeChangeApprovalRequest \{[^}]*expectedVersion: number/);
  const rustGeneric = read("rust/src/itsm_step4.rs");
  assert.match(rustGeneric, /expectedVersion is MANDATORY for decide\/delegate\/revoke/);
  assert.match(rustGeneric, /"stepIndex": step_index/);
  assert.match(rustGeneric, /delegation_slot_valid/);
  assert.match(rustGeneric, /caller_slots_for_step/);
  assert.match(rustGeneric, /delegated_from/);
  const rustChange = read("rust/src/itsm.rs");
  assert.match(rustChange, /expectedVersion is MANDATORY for decide\/delegate/);
  assert.match(rustChange, /expectedVersion is MANDATORY for revoke/);
  assert.match(rustChange, /"stepIndex": current_step/);
});

test("scripts #31 workspace (display rename, internal qapp ids): collapsible focus scoped honest sandbox propose-only", () => {
  const shell = read("src/renderer/pages/QappsWorkspace.tsx");
  const page = read("src/renderer/pages/Qapps.tsx");
  const css = read("src/renderer/styles/components.css");
  assert.match(shell, /qapps-workspace qapps--scoped/);
  assert.match(shell, /molecule\.qapps\.focus\.v1/);
  assert.match(shell, /molecule\.qapps\.guide\.v1/);
  assert.match(shell, /aria-current="page"/);
  assert.match(shell, /aria-pressed=\{focus\}/);
  // Honest sandbox/propose-only model, stated where authors publish.
  assert.match(shell, /never runs unsandboxed/);
  assert.match(shell, /simulation never executes Python/);
  assert.match(shell, /deny-by-default/);
  assert.match(page, /<QappsWorkspace>/);
  assert.match(page, /real sandboxed run, not a simulation/);
  assert.match(page, /nothing was applied/);
  assert.match(page, /published versions are immutable/);
  assert.match(page, /hasPermission\("qapp:author"\)/);
  assert.match(page, /hasPermission\("qapp:run"\)/);
  // Failed load is unavailable/stale, never empty/zero.
  assert.match(page, /Script definitions unavailable/);
  assert.match(page, /may be stale/);
  const tail = css.slice(css.indexOf("Qapps (#31)"));
  assert.doesNotMatch(tail, /(?:^|[,{}]\s*)\.qapps(?!-)/m);
  assert.match(tail, /\.qapps--scoped/);
  assert.match(tail, /prefers-reduced-motion/);
  // Display rename to Scripts: route + nav under Automation Studio,
  // internal permission stays qapp:read, legacy route redirects.
  assert.match(page, /title="Scripts"/);
  assert.match(shell, /aria-label="Scripts"/);
  assert.match(shell, /How Scripts work/);
  assert.doesNotMatch(page + shell, /"[^"]*\bQapps?\b[^"]*"/);
  assert.match(read("src/renderer/App.tsx"), /"\/app\/scripts": \(\) => <QappsPage \/>/);
  assert.match(read("src/renderer/App.tsx"), /"\/app\/qapps": \(\) => <LegacyQappsRedirect \/>/);
  assert.match(read("src/renderer/App.tsx"), /navigateForce\("\/app\/scripts"\)/);
  assert.match(read("src/renderer/pages/Shell.tsx"), /path: "\/app\/scripts", label: "Scripts", icon: "bolt", permission: "qapp:read"/);
});

test("header degraded badge refreshes and clears at lag 0 (#79)", () => {
  const box = read("src/renderer/components/GlobalSearchBox.tsx");
  assert.match(box, /setInterval\(refresh, 15_000\)/);
  assert.match(box, /addEventListener\("focus", refresh\)/);
  assert.match(box, /visibilitychange/);
  assert.match(box, /setLag\(res\.data\.lag\)/);
  assert.match(box, /setDegraded\(res\.data\.degraded === true\)/);
  assert.doesNotMatch(box, /one\s*\n?\s*\*?\s*`search\.status` read per shell mount/);
});

test("session permissions refresh live so new grants reach nav (qapp:read)", () => {
  const app = read("src/renderer/App.tsx");
  assert.match(app, /refreshSession\(\)/);
  assert.match(app, /setInterval\(refresh, 30_000\)/);
  assert.match(app, /permissions: cur\.permissions/);
  // Engine side: Admin builtin = ALL_PERMISSIONS incl. qapp:read,
  // migration v34 seeds it, auth.me resolves live from DB.
  assert.match(read("rust/src/engine.rs"), /"qapp:read",\s*\n\s*"qapp:author"/);
  assert.match(read("rust/src/migrations.rs"), /VALUES \('Admin', 'qapp:read'\)/);
  assert.match(read("rust/src/handlers.rs"), /"permissions": ctx\.permissions/);
});

test("updater self-swap (#80): poll, phase labels, log visibility, operator error", () => {
  const page = read("src/renderer/pages/Settings.tsx");
  const bridge = read("src/renderer/lib/webBridge.ts");
  // Contract type: selfswap inside updaterStatus, merged logTail.
  assert.match(bridge, /export interface UpdaterSelfswap \{/);
  for (const field of ["active", "phase", "operationId", "candidateCommit", "logTail", "error", "needsOperator"]) {
    assert.match(bridge, new RegExp(`\\b${field}\\?:`));
  }
  assert.match(bridge, /selfswap\?: UpdaterSelfswap \| null;/);
  // Every self-swap phase has a human stageLabel.
  for (const phase of ["pull", "build-updater", "handover", "health", "prune", "promote", "rolled-back", "operator-recovery"]) {
    assert.match(page, new RegExp(`"?${phase}"?: "`));
  }
  // Polling/running do not depend on a runningOperationId.
  assert.match(page, /const selfswapActive = selfswap\?\.active === true;/);
  assert.match(page, /const running =\n    !!runningOperationId \|\|\n    selfswapActive \|\|/);
  assert.match(page, /if \(!running && !selfswapActive\) return;/);
  // Phase logs stay visible during the swap and after a refresh
  // when only a logTail remains (nothing running).
  assert.match(page, /const showLiveCard =[\s\S]*?logLines\.length > 0 \|\|/);
  assert.match(page, /className="mono update-log-pane"/);
  assert.match(page, /selfswap\?\.logTail \?\? \[\]/);
  // Operator recovery is an honest, blocking error, not a stage
  // that silently clears: alert + cause + check/update disabled.
  assert.match(page, /selfswapPhase === "operator-recovery"/);
  assert.match(page, /<strong>Operator recovery required\.<\/strong> The updater/);
  assert.match(page, /Self-swap error: \{selfswapError\}/);
  assert.match(page, /running \|\| selfswapNeedsOperator\} onClick=\{\(\) => void handleCheck\(\)\}/);
});
