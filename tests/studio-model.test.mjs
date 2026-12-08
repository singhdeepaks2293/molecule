// Studio model tests: compile lib/studio.ts (+deps) to /tmp, then assert.
import { execSync } from "node:child_process";
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const out = mkdtempSync(join(tmpdir(), "studio-test-"));
execSync(
  `./node_modules/.bin/tsc src/renderer/lib/studio.ts --outDir ${out} --module nodenext --target es2022 --moduleResolution nodenext --skipLibCheck`,
  { stdio: "pipe" },
);
const studio = await import(join(out, "renderer/lib/studio.js"));

const catalogue = {
  format: "molecule-flow/1", catalogueVersion: 4, notes: [],
  actions: [{
    type: "notification.send", version: "1", versions: ["1"], displayName: "Send notification",
    category: "notification", description: "", inputSchema: { type: "object", required: ["to"], properties: { to: { type: "array" } } },
    outputSchema: {}, requiredPermissions: [], requiresDelegation: false, supported: true,
    supportNote: null, simulation: { supported: true, note: "" },
  }],
  neverList: [{ type: "secrets.read", reason: "never" }],
  controlSteps: ["control.condition","control.loop","control.parallel","control.set_variable"].map(type=>({type,displayName:type,description:""})), triggerTypes: [], expressionOperators: [], relayCapabilities: [],
};

test("templates use real actions and validate clean-ish", () => {
  for (const t of studio.STUDIO_TEMPLATES) {
    const made = t.make();
    assert.ok(made.steps.length > 0, t.key);
    const issues = studio.validateDraft({ ...made, compensation: made.compensation }, null, true);
    assert.equal(issues.filter((i) => i.level === "error").length, 0, `${t.key}: ${JSON.stringify(issues)}`);
  }
});

test("nested walk/find/count with branch labels", () => {
  const made = studio.STUDIO_TEMPLATES[0].make();
  assert.equal(studio.countSteps(made.steps), 5);
  const loc = studio.findStep(made.steps, "notify-ok");
  assert.equal(loc.branchLabel, "else");
  assert.equal(loc.depth, 1);
});

test("validation refuses NEVER and duplicate keys", () => {
  const issues = studio.validateDraft({
    id: "x", name: "x", triggerEventType: "itsm.incident.created",
    steps: [
      { key: "a", type: "secrets.read", params: {}, maxAttempts: 1 },
      { key: "a", type: "notification.send", params: {}, maxAttempts: 1 },
    ],
    compensation: [],
  }, catalogue, true);
  assert.ok(issues.some((i) => i.message.includes("NEVER")));
  assert.ok(issues.some((i) => i.message.includes("duplicate")));
  assert.ok(issues.some((i) => i.message.includes('"to" is required')));
});

test("simulation traces branch taken, skips other, honest labels", () => {
  const made = studio.STUDIO_TEMPLATES[0].make();
  const trace = studio.simulate(made.steps, made.sampleInput, catalogue);
  const byKey = Object.fromEntries(trace.map((t) => [t.key, t.status]));
  assert.equal(byKey["notify-oncall"], "simulated");
  assert.equal(byKey["notify-ok"], "skipped");
  assert.ok(trace.every((t) => !/executed|delivered/i.test(t.detail)));
});

test("simulation loop + set_variable + wait", () => {
  const made = studio.STUDIO_TEMPLATES[1].make();
  const trace = studio.simulate(made.steps, made.sampleInput, catalogue);
  assert.equal(trace.filter((t) => t.key === "mark-device").length, 2);
  const change = studio.STUDIO_TEMPLATES[2].make();
  const t2 = studio.simulate(change.steps, change.sampleInput, null);
  assert.equal(t2.find((t) => t.key === "wait-decision").status, "waiting");
});

test("schema fields from catalogue inputSchema", () => {
  const fields = studio.schemaFields(catalogue.actions[0]);
  assert.deepEqual(fields.map((f) => [f.name, f.kind, f.required]), [["to", "json", true]]);
});

test("edit history: record/undo/redo, redo invalidated, cap", () => {
  let h = studio.emptyHistory();
  assert.equal(studio.historyUndo(h, "a").restored, null);
  h = studio.historyRecord(h, "v0");
  h = studio.historyRecord(h, "v1");
  let r = studio.historyUndo(h, "v2");
  assert.equal(r.restored, "v1");
  r = studio.historyUndo(r.history, r.restored);
  assert.equal(r.restored, "v0");
  r = studio.historyRedo(r.history, r.restored);
  assert.equal(r.restored, "v1");
  // a fresh edit after undo clears the redo stack
  h = studio.historyRecord(r.history, "v1");
  assert.equal(h.future.length, 0);
  assert.equal(studio.historyRedo(h, "vx").restored, null);
  // cap keeps the newest snapshots
  let big = studio.emptyHistory();
  for (let i = 0; i < 60; i++) big = studio.historyRecord(big, i);
  assert.equal(big.past.length, studio.HISTORY_LIMIT);
  assert.equal(big.past[big.past.length - 1], 59);
});

test("pane width clamp + minimap scale", () => {
  assert.equal(studio.clampPaneWidth(100, 200, 440, 280), 200);
  assert.equal(studio.clampPaneWidth(999, 200, 440, 280), 440);
  assert.equal(studio.clampPaneWidth(300.6, 200, 440, 280), 301);
  assert.equal(studio.clampPaneWidth(Number.NaN, 200, 440, 280), 280);
  assert.equal(studio.minimapScale(640, 360, 184, 124), 184 / 640);
  assert.equal(studio.minimapScale(640, 2000, 184, 124), 124 / 2000);
  assert.equal(studio.minimapScale(0, 0, 184, 124), 1);
});

test("simulation honesty: unsupported/unknown never simulated", () => {
  const step = (key,type)=>({key,type,params:{},maxAttempts:1});
  const noSim = {...catalogue, actions:[{...catalogue.actions[0], simulation:{supported:false,note:"relay only"}}]};
  assert.equal(studio.simulate([step("a","notification.send")],{},noSim)[0].status,"unsupported");
  assert.equal(studio.simulate([step("b","unknown.action")],{},catalogue)[0].status,"unsupported");
  assert.equal(studio.simulate([step("c","notification.send")],{},null)[0].status,"unsupported");
  const loop = studio.simulate([{key:"l",type:"control.loop",params:{},maxAttempts:1,count:25,body:[]}],{},catalogue);
  assert.match(loop[0].detail,/truncated to first 20/);
});

test("fresh template draft id never lands on an existing definition", () => {
  assert.equal(studio.freshTemplateDraftId("wf-device-health", []), "wf-device-health");
  assert.equal(
    studio.freshTemplateDraftId("wf-device-health", ["wf-device-health"]),
    "wf-device-health-2");
  assert.equal(
    studio.freshTemplateDraftId("wf-device-health",
      ["wf-device-health", "wf-device-health-2", "wf-device-health-3"]),
    "wf-device-health-4");
  // Unrelated ids do not force a suffix; 128-char engine limit holds.
  assert.equal(studio.freshTemplateDraftId("wf-x", ["wf-y"]), "wf-x");
  const long = "w".repeat(128);
  const fresh = studio.freshTemplateDraftId(long, [long]);
  assert.ok(fresh.length <= 128 && fresh.endsWith("-2"));
});

test("template catalogue check: unknown is never supported", () => {
  const types = ["control.condition", "notification.send", "relay.job.submit", "secrets.read"];
  // No catalogue: everything unknown, control included —
  // catalogue.controlSteps is authoritative.
  const noCat = studio.templateCatalogueCheck(types, null);
  assert.deepEqual(noCat.map((c) => c.status), ["unknown", "unknown", "unknown", "unknown"]);
  // Loaded catalogue: supported / missing-unknown / NEVER distinct.
  const checks = studio.templateCatalogueCheck(types, catalogue);
  assert.deepEqual(checks.map((c) => c.status), ["control", "supported", "unknown", "never"]);
  // Unsupported action keeps its support note.
  const unsupported = {
    ...catalogue,
    actions: [{ ...catalogue.actions[0], supported: false, supportNote: "no driver yet" }],
  };
  const [c] = studio.templateCatalogueCheck(["notification.send"], unsupported);
  assert.equal(c.status, "unsupported");
  assert.equal(c.note, "no driver yet");
});

test("template load gate: fail-closed catalogue, unknown/never block, unsupported warns only", () => {
  const types = ["control.condition", "notification.send"];
  // Catalogue load failed: even control-only checks cannot authorize.
  assert.match(
    studio.templateLoadBlockReason(studio.templateCatalogueCheck(types, null), false),
    /fail-closed/);
  assert.match(studio.templateLoadBlockReason([], false), /fail-closed/);
  // Loaded catalogue, all checked: load may proceed.
  assert.equal(
    studio.templateLoadBlockReason(studio.templateCatalogueCheck(types, catalogue), true),
    null);
  // Unknown (missing from loaded catalogue) and NEVER block.
  assert.match(
    studio.templateLoadBlockReason(studio.templateCatalogueCheck(["relay.job.submit"], catalogue), true),
    /not in the loaded catalogue/);
  assert.match(
    studio.templateLoadBlockReason(studio.templateCatalogueCheck(["secrets.read"], catalogue), true),
    /NEVER list/);
  // Known-but-unsupported is declared: warned, not blocked.
  const unsupported = {
    ...catalogue,
    actions: [{ ...catalogue.actions[0], supported: false, supportNote: "no driver yet" }],
  };
  assert.equal(
    studio.templateLoadBlockReason(studio.templateCatalogueCheck(types, unsupported), true),
    null);
});

test("controlSteps authoritative: undeclared/unverifiable control is unknown", () => {
  const bare = { ...catalogue, controlSteps: [] };
  assert.equal(studio.templateCatalogueCheck(["control.condition"], bare)[0].status, "unknown");
  assert.equal(studio.templateCatalogueCheck(["control.condition"], null)[0].status, "unknown");
  assert.equal(studio.templateCatalogueCheck(["control.condition"], catalogue)[0].status, "control");
  assert.ok(studio.templateLoadBlockReason(studio.templateCatalogueCheck(["control.condition"], bare), true));
  const issues = studio.validateDraft({ id:"x", name:"x", triggerEventType:"t",
    steps:[{key:"a",type:"control.condition",params:{},maxAttempts:1,condition:{},then:[],else:[]}],
    compensation:[] }, bare, true);
  assert.ok(issues.some(i=>i.message.includes("catalogue.controlSteps")));
});
