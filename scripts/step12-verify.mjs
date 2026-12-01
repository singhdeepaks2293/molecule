/**
 * Step 12 verification driver (scripts/step12-verify.mjs).
 *
 * Part A — engine checklist against the BUILT binary
 * (dist/engine/molecule-engine) over stdio JSON-RPC with a fresh
 * throwaway data dir. Covers: migration v14 tables exist on a fresh
 * DB (intel.status carries comparisons/calibrations/gateVerdicts
 * counts; the migration itself is covered by the Rust migration
 * tests, cargo test --release); per-use-case thresholds (defaults,
 * set round-trip with previous values, validation, intel:admin
 * gating); triage classification end to end (request -> suggestion
 * -> feedback, never auto-applied -> evaluation -> feedback summary
 * with new-since-evaluation counts and the re-evaluation
 * recommendation); event consumer generating BOTH use cases per new
 * incident, idempotent per (event, use case); model comparison on
 * held-out data (rules baseline vs blocked providers, margins
 * honest: rules 0, blocked NULL); calibration fitting on
 * calibration-split data (duplicate fitted with method + grid
 * temperature + ECE, classification not-applicable, laya-onnx
 * blocked with OPEN-9-1, held-out refused); change-risk gate
 * verdict refused with per-condition evidence (S-14); threshold
 * changes changing behaviour (minKeywordHits); model rollback
 * restoring the previous rule-pack version; audit chain valid.
 * No live Laya inference runs anywhere in this script.
 *
 * Part B — headless Electron (Xvfb + CDP): seeds a second throwaway
 * data dir through the engine (admin + classification fixture +
 * held-out dataset + baseline evaluation + twin incidents with
 * dispatched consumer suggestions + one comparison + one fitted
 * calibration + one refused gate verdict), launches the built app
 * against it, signs in via CDP, opens /app/intelligence, and
 * screenshots the Advanced intelligence card, an open comparison
 * details section and an open calibration details section into
 * docs/screenshots/step12/, then opens an incident detail page and
 * screenshots the contextual intelligence panel.
 *
 * Usage: node scripts/step12-verify.mjs [--engine-only]
 * Exits 0 only when every check passes. No real tenants, no real
 * credentials, no network beyond loopback. All temp dirs are removed
 * on exit; no stray processes are left running.
 */
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import readline from "node:readline";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const ENGINE = join(ROOT, "dist/engine/molecule-engine");
const SCREEN_DIR = join(ROOT, "docs/screenshots/step12");
const ENGINE_ONLY = process.argv.includes("--engine-only");
const PASSWORD = "CheckPass123!Step12";

let failures = 0;
const ok = (name, cond, detail = "") => {
  console.log(`  [${cond ? "PASS" : "FAIL"}] ${name}${detail ? ` — ${detail}` : ""}`);
  if (!cond) failures += 1;
};

// ---------------------------------------------------------------------------
// Engine stdio client
// ---------------------------------------------------------------------------
function startEngine(dataDir) {
  const proc = spawn(ENGINE, [], {
    env: { ...process.env, MOLECULE_DATA_DIR: dataDir },
    stdio: ["pipe", "pipe", "inherit"],
  });
  const lines = readline.createInterface({ input: proc.stdout });
  const pending = new Map();
  let nextId = 1;
  lines.on("line", (line) => {
    let msg;
    try { msg = JSON.parse(line); } catch { return; }
    if (msg.id !== undefined && pending.has(msg.id)) {
      pending.get(msg.id)(msg);
      pending.delete(msg.id);
    }
  });
  const call = (method, params = {}) =>
    new Promise((resolve, reject) => {
      const id = nextId++;
      const timer = setTimeout(() => reject(new Error(`timeout waiting for ${method}`)), 20000);
      pending.set(id, (msg) => { clearTimeout(timer); resolve(msg); });
      proc.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
    });
  const api = async (method, params = {}) => {
    const res = await call(method, params);
    if (res.error) return { ok: false, code: String(res.error.code), message: res.error.message };
    const r = res.result ?? {};
    if (r.ok === false) return { ok: false, code: r.error?.code, message: r.error?.message };
    return { ok: true, data: r.data ?? r };
  };
  const stop = async () => {
    if (proc.exitCode !== null || proc.signalCode !== null) return;
    proc.kill("SIGTERM");
    await new Promise((r) => proc.on("exit", r));
  };
  return { call, api, stop };
}

async function setupUsers(api) {
  const setup = await api("auth.setupFirstAdmin", { username: "check-admin", password: PASSWORD, displayName: "Check Admin" });
  if (!setup.ok) throw new Error(`first admin failed: ${setup.message}`);
  const login = async (username) => {
    const r = await api("auth.login", { username, password: PASSWORD });
    return r.data.sessionId;
  };
  const admin = await login("check-admin");
  for (const [username, roles] of [["op1", ["Network Engineer-Operator"]], ["ro1", ["Read-Only"]], ["admin2", ["Admin"]]]) {
    await api("users.create", { sessionId: admin, username, password: PASSWORD, displayName: username, roles });
  }
  return { admin, op: await login("op1"), ro: await login("ro1"), admin2: await login("admin2") };
}

const incident = async (api, op, title, description, category) =>
  api("itsm.incident.create", { sessionId: op, title, description, category, impact: 2, urgency: 2, assignmentGroup: "netops" });

const CLASS_ROWS = [
  ["VPN tunnel drops every hour", "The tunnel drops and re-establishes hourly.", "network.vpn"],
  ["DNS resolution failing for branch users", "Branch users cannot resolve internal names.", "network.dns-dhcp"],
  ["BGP session flapping on edge router", "Routes drop when the session flaps.", "network.routing-switching"],
  ["Wireless clients cannot join SSID", "Laptops fail to associate with the office SSID.", "network.wireless"],
  ["Firewall rule blocking legitimate traffic", "A new rule drops traffic it should allow.", "network.firewall"],
  ["Disk full on backup server", "The backup volume reached 100 percent.", "network.capacity"],
  ["Office plants need watering", "The ferns on the third floor look thirsty.", "other"],
];

async function classificationHeldOut(api, admin, op) {
  const ids = [];
  for (const [t, d, c] of CLASS_ROWS) {
    const inc = await incident(api, op, t, d, c);
    ids.push([inc.data.id, c]);
  }
  const ds = await api("intel.dataset.create", { sessionId: admin, useCase: "incident.classification", split: "held-out", provenance: { source: "step12 verify fixture" } });
  const dsId = ds.data.datasetId;
  for (const [id, category] of ids) {
    await api("intel.dataset.addRow", { sessionId: admin, datasetId: dsId, recordType: "incident", recordId: id, label: { category } });
  }
  return dsId;
}

async function duplicateCalibration(api, admin, op) {
  const t1 = await incident(api, op, "BGP flapping on edge-01", "BGP sessions on edge-01 flap every few minutes, routes drop.", "network.routing-switching");
  const t2 = await incident(api, op, "BGP flapping on edge-02", "BGP sessions on edge-02 flap every few minutes, routes drop.", "network.routing-switching");
  const t3 = await incident(api, op, "VPN tunnel drops every hour", "The tunnel drops and re-establishes hourly.", "network.vpn");
  const t4 = await incident(api, op, "VPN tunnel keeps dropping", "The tunnel drops and reconnects every hour.", "network.vpn");
  const t5 = await incident(api, op, "Printer jam on floor 3", "The office printer keeps jamming when printing large jobs.", "other");
  const t6 = await incident(api, op, "Office plants need watering", "The ferns on the third floor look thirsty.", "other");
  const ds = await api("intel.dataset.create", { sessionId: admin, useCase: "incident.duplicate_detection", split: "calibration", provenance: { source: "step12 verify fixture" } });
  const dsId = ds.data.datasetId;
  for (const [inc, dupOf] of [[t1, t2], [t2, t1], [t3, t4], [t4, t3], [t5, null], [t6, null]]) {
    await api("intel.dataset.addRow", { sessionId: admin, datasetId: dsId, recordType: "incident", recordId: inc.data.id, label: { duplicateOf: dupOf ? dupOf.data.id : null } });
  }
  return dsId;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// ---------------------------------------------------------------------------
// Part A — engine checklist
// ---------------------------------------------------------------------------
console.log("Part A — engine checklist (fresh throwaway data dir)");
const dirA = mkdtempSync(join(tmpdir(), "molecule-step12-verify-"));
const engA = startEngine(dirA);
try {
  const ping = await engA.api("app.ping");
  ok("app.ping", ping.ok === true);
  const { admin, op, ro, admin2 } = await setupUsers(engA.api);
  ok("first admin + operator + read-only + second admin logins", Boolean(admin && op && ro && admin2));

  // --- Migration v14 tables exist on a fresh DB ---
  const st0 = await engA.api("intel.status", { sessionId: admin });
  ok("intel.status carries Step 12 counts (v14 tables exist)", st0.ok && st0.data?.counts?.comparisons === 0 && st0.data?.counts?.calibrations === 0 && st0.data?.counts?.gateVerdicts === 0, JSON.stringify(st0.data?.counts));

  // --- Thresholds ---
  const dupThr = await engA.api("intel.usecase.thresholds.get", { sessionId: admin, useCase: "incident.duplicate_detection" });
  ok("duplicate thresholds default to 0.35 / 5", dupThr.ok && dupThr.data.thresholds.minSimilarity === 0.35 && dupThr.data.thresholds.maxCandidates === 5, JSON.stringify(dupThr.data?.thresholds));
  const clsThr = await engA.api("intel.usecase.thresholds.get", { sessionId: admin, useCase: "incident.classification" });
  ok("classification threshold defaults to minKeywordHits 1", clsThr.ok && clsThr.data.thresholds.minKeywordHits === 1, JSON.stringify(clsThr.data?.thresholds));
  const riskThr = await engA.api("intel.usecase.thresholds.get", { sessionId: admin, useCase: "change.risk" });
  ok("change.risk is gated with minHistoryPerClass 30", riskThr.ok && riskThr.data.status === "gated" && riskThr.data.thresholds.minHistoryPerClass === 30, JSON.stringify(riskThr.data));
  const roThr = await engA.api("intel.usecase.thresholds.get", { sessionId: ro, useCase: "incident.duplicate_detection" });
  ok("read-only can read thresholds", roThr.ok && roThr.data.thresholds.minSimilarity === 0.35);
  const setThr = await engA.api("intel.usecase.thresholds.set", { sessionId: admin, useCase: "incident.duplicate_detection", thresholds: { minSimilarity: 0.5 } });
  ok("threshold set round-trips with previous values", setThr.ok && setThr.data.thresholds.minSimilarity === 0.5 && setThr.data.previousThresholds.minSimilarity === 0.35 && setThr.data.thresholds.maxCandidates === 5, JSON.stringify(setThr.data));
  const badThr1 = await engA.api("intel.usecase.thresholds.set", { sessionId: admin, useCase: "incident.duplicate_detection", thresholds: { minSimilarity: 0 } });
  ok("minSimilarity 0 refused", !badThr1.ok && badThr1.code === "VALIDATION_FAILED");
  const badThr2 = await engA.api("intel.usecase.thresholds.set", { sessionId: admin, useCase: "incident.classification", thresholds: { minSimilarity: 0.5 } });
  ok("wrong-use-case key refused", !badThr2.ok && badThr2.code === "VALIDATION_FAILED");
  const badThr3 = await engA.api("intel.usecase.thresholds.set", { sessionId: admin, useCase: "incident.duplicate_detection", thresholds: {} });
  ok("empty thresholds refused", !badThr3.ok && badThr3.code === "VALIDATION_FAILED");
  const opThr = await engA.api("intel.usecase.thresholds.set", { sessionId: op, useCase: "incident.duplicate_detection", thresholds: { minSimilarity: 0.4 } });
  ok("operator cannot set thresholds (intel:admin)", !opThr.ok && opThr.code === "PERMISSION_DENIED");
  // Restore the default so later duplicate behaviour is unchanged.
  await engA.api("intel.usecase.thresholds.set", { sessionId: admin, useCase: "incident.duplicate_detection", thresholds: { minSimilarity: 0.35 } });

  // --- Triage classification end to end ---
  const inc = await incident(engA.api, op, "BGP flapping on edge-01", "BGP sessions flap every few minutes, routes drop.", "other");
  const dec = await engA.api("intel.decision.request", { sessionId: op, recordType: "incident", recordId: inc.data.id, recordVersion: 1, useCase: "incident.classification" });
  ok("classification request proposes network.routing-switching", dec.ok && dec.data.state === "proposed" && dec.data.result?.choice === "network.routing-switching", JSON.stringify(dec.data?.result));
  const fb = await engA.api("intel.feedback.record", { sessionId: op, decisionId: dec.data.decisionId, finalDecision: "accepted" });
  ok("feedback accepted", fb.ok && fb.data.humanDecision === "accepted", fb.message ?? "");
  const got = await engA.api("itsm.incident.get", { sessionId: op, number: inc.data.number });
  ok("feedback never auto-applies (record stays 'other')", got.ok && got.data.category === "other", JSON.stringify(got.data?.category));
  const heldId = await classificationHeldOut(engA.api, admin, op);
  const ev = await engA.api("intel.evaluation.run", { sessionId: admin, useCase: "incident.classification", modelId: "rules-classification", version: "1.0.0", datasetId: heldId });
  ok("held-out evaluation passes (macroF1 ~0.857)", ev.ok && ev.data.passed === true && Math.abs(ev.data.metrics.macroF1 - 0.857) < 0.01, JSON.stringify(ev.data?.metrics?.macroF1));
  const sum = await engA.api("intel.feedback.summary", { sessionId: admin });
  const clsSum = (sum.data?.perUseCase ?? []).find((u) => u.useCase === "incident.classification");
  ok("feedback summary: 1 accepted, none new since evaluation", sum.ok && clsSum?.feedback === 1 && clsSum?.accepted === 1 && clsSum?.newFeedbackSinceLastEvaluation === 0, JSON.stringify(clsSum));
  // The summary compares second-precision timestamps: wait past a
  // second boundary so the next feedback is unambiguously new.
  await sleep(1200);
  const inc2 = await incident(engA.api, op, "VPN tunnel drops every hour", "The tunnel drops and re-establishes hourly.", "other");
  const dec2 = await engA.api("intel.decision.request", { sessionId: op, recordType: "incident", recordId: inc2.data.id, recordVersion: 1, useCase: "incident.classification" });
  await engA.api("intel.feedback.record", { sessionId: op, decisionId: dec2.data.decisionId, finalDecision: "rejected", correctionReason: "wrong_category" });
  const sum2 = await engA.api("intel.feedback.summary", { sessionId: admin });
  const clsSum2 = (sum2.data?.perUseCase ?? []).find((u) => u.useCase === "incident.classification");
  ok("feedback summary: 2 total, 1 rejected, 1 new since evaluation", sum2.ok && clsSum2?.feedback === 2 && clsSum2?.rejected === 1 && clsSum2?.newFeedbackSinceLastEvaluation === 1, JSON.stringify(clsSum2));
  ok("feedback summary recommends re-running evaluation", (clsSum2?.recommendation ?? "").includes("re-run intel.evaluation.run"), clsSum2?.recommendation ?? "");
  const opSum = await engA.api("intel.feedback.summary", { sessionId: op });
  ok("operator cannot read the feedback summary (intel:admin)", !opSum.ok && opSum.code === "PERMISSION_DENIED");

  // --- Event consumer: both use cases, idempotent ---
  const x = await incident(engA.api, op, "BGP flapping on edge-01", "BGP sessions on edge-01 flap every few minutes, routes drop.", "network.routing-switching");
  const y = await incident(engA.api, op, "BGP flapping on edge-02", "BGP sessions on edge-02 flap every few minutes, routes drop.", "network.routing-switching");
  const z = await incident(engA.api, op, "Printer jam on floor 3", "The office printer keeps jamming when printing large jobs.", "other");
  await engA.api("itsm.outbox.dispatch", { sessionId: admin, limit: 100 });
  const qy = await engA.api("intel.decision.list", { sessionId: admin, sourceRecordId: y.data.id, limit: 100 });
  const autoY = (qy.data?.decisions ?? []).filter((d) => d.triggerEventId && d.state === "proposed");
  ok("consumer generated duplicate + classification for the twin", autoY.length === 2 && autoY.some((d) => d.useCase === "incident.duplicate_detection") && autoY.some((d) => d.useCase === "incident.classification"), JSON.stringify(autoY.map((d) => d.useCase)));
  const qx = await engA.api("intel.decision.list", { sessionId: admin, sourceRecordId: x.data.id, limit: 100 });
  ok("consumer generated both use cases for the first twin too", (qx.data?.decisions ?? []).filter((d) => d.triggerEventId).length === 2, JSON.stringify((qx.data?.decisions ?? []).length));
  await engA.api("itsm.outbox.dispatch", { sessionId: admin, limit: 100 });
  const qy2 = await engA.api("intel.decision.list", { sessionId: admin, sourceRecordId: y.data.id, limit: 100 });
  ok("re-dispatch creates no duplicate suggestions", (qy2.data?.decisions ?? []).filter((d) => d.triggerEventId).length === 2, JSON.stringify((qy2.data?.decisions ?? []).length));
  const qz = await engA.api("intel.decision.list", { sessionId: admin, sourceRecordId: z.data.id, limit: 100 });
  ok("dissimilar incident generates no suggestion (abstention-first)", (qz.data?.decisions ?? []).length === 0, JSON.stringify((qz.data?.decisions ?? []).length));

  // --- Model comparison ---
  const cmp = await engA.api("intel.compare.run", { sessionId: admin, useCase: "incident.classification", datasetId: heldId });
  ok("comparison CM-000001 runs, rules baseline", cmp.ok && cmp.data.comparisonId === "CM-000001" && cmp.data.baselineProvider === "rules", cmp.message ?? "");
  const cmpRules = (cmp.data?.results?.providers ?? []).find((p) => p.providerId === "rules");
  ok("rules completed: macroF1 ~0.857, margin 0, passed", cmpRules?.status === "completed" && Math.abs(cmpRules.headlineF1 - 0.857) < 0.01 && cmpRules.marginVsBaseline === 0 && cmpRules.passed === true && cmpRules.rowsEvaluated === 7, JSON.stringify(cmpRules));
  for (const stub of ["laya-onnx", "onnx-local"]) {
    const p = (cmp.data?.results?.providers ?? []).find((pp) => pp.providerId === stub);
    ok(`${stub} blocked with NULL metrics/margin (never faked)`, p?.status === "blocked" && p?.metrics === null && p?.headlineF1 === null && p?.marginVsBaseline === null && (p?.blockedReason ?? "").includes("Not configured"), JSON.stringify(p?.blockedReason));
  }
  const cmpList = await engA.api("intel.compare.list", { sessionId: admin });
  ok("comparison list has 1", cmpList.ok && cmpList.data.total === 1, JSON.stringify(cmpList.data?.total));
  const cmpGet = await engA.api("intel.compare.get", { sessionId: admin, comparisonId: "CM-000001" });
  ok("comparison get round-trips", cmpGet.ok && cmpGet.data.comparisonId === "CM-000001");
  const cmpRisk = await engA.api("intel.compare.run", { sessionId: admin, useCase: "change.risk", datasetId: heldId });
  ok("change.risk comparison refused (gated, S-14)", !cmpRisk.ok && cmpRisk.code === "VALIDATION_FAILED", cmpRisk.message ?? "");
  const freshTrain = await incident(engA.api, op, "VPN tunnel drops every hour", "The tunnel drops and re-establishes hourly.", "network.vpn");
  const trainDs = await engA.api("intel.dataset.create", { sessionId: admin, useCase: "incident.classification", split: "train", provenance: { source: "step12 verify fixture" } });
  await engA.api("intel.dataset.addRow", { sessionId: admin, datasetId: trainDs.data.datasetId, recordType: "incident", recordId: freshTrain.data.id, label: { category: "network.vpn" } });
  const cmpTrain = await engA.api("intel.compare.run", { sessionId: admin, useCase: "incident.classification", datasetId: trainDs.data.datasetId });
  ok("train-split comparison refused", !cmpTrain.ok && cmpTrain.code === "VALIDATION_FAILED", cmpTrain.message ?? "");
  const cmpOp = await engA.api("intel.compare.run", { sessionId: op, useCase: "incident.classification", datasetId: heldId });
  ok("operator cannot run a comparison (intel:admin)", !cmpOp.ok && cmpOp.code === "PERMISSION_DENIED");

  // --- Calibration fitting ---
  const calDsId = await duplicateCalibration(engA.api, admin, op);
  const fit = await engA.api("intel.calibration.fit", { sessionId: admin, useCase: "incident.duplicate_detection", datasetId: calDsId });
  ok("duplicate calibration fitted (CAL-000001)", fit.ok && fit.data.calibrationId === "CAL-000001" && fit.data.status === "fitted" && fit.data.method === "temperature-scaling-grid-v1", fit.message ?? "");
  ok("fitted temperature is on the grid, ECE never worsens, 6 rows, 5 bins", fit.ok && [0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0].includes(fit.data.temperature) && fit.data.eceAfter <= fit.data.eceBefore && fit.data.rowsEvaluated === 6 && (fit.data.bins ?? []).length === 5, JSON.stringify({ t: fit.data?.temperature, before: fit.data?.eceBefore, after: fit.data?.eceAfter }));
  ok("fitted calibration is a recorded artifact, not applied live", (fit.data?.notes ?? "").includes("NOT applied to live decisions"), fit.data?.notes ?? "");
  const clsCalDs = await engA.api("intel.dataset.create", { sessionId: admin, useCase: "incident.classification", split: "calibration", provenance: { source: "step12 verify fixture" } });
  const clsCalId = clsCalDs.data.datasetId;
  for (const [t, d, c] of CLASS_ROWS) {
    const incC = await incident(engA.api, op, `${t} (cal)`, d, c);
    await engA.api("intel.dataset.addRow", { sessionId: admin, datasetId: clsCalId, recordType: "incident", recordId: incC.data.id, label: { category: c } });
  }
  const fitNa = await engA.api("intel.calibration.fit", { sessionId: admin, useCase: "incident.classification", datasetId: clsCalId });
  ok("classification calibration honestly not-applicable", fitNa.ok && fitNa.data.status === "not-applicable" && fitNa.data.temperature === null && fitNa.data.eceBefore === null, JSON.stringify(fitNa.data?.status));
  const fitBlocked = await engA.api("intel.calibration.fit", { sessionId: admin, useCase: "incident.duplicate_detection", datasetId: calDsId, providerId: "laya-onnx" });
  ok("laya-onnx calibration recorded blocked with OPEN-9-1", fitBlocked.ok && fitBlocked.data.status === "blocked" && (fitBlocked.data.blockedReason ?? "").includes("OPEN-9-1") && fitBlocked.data.temperature === null, JSON.stringify(fitBlocked.data?.blockedReason));
  const freshHeld = await incident(engA.api, op, "BGP flapping on edge-03", "BGP sessions on edge-03 flap every few minutes, routes drop.", "network.routing-switching");
  const heldDs = await engA.api("intel.dataset.create", { sessionId: admin, useCase: "incident.duplicate_detection", split: "held-out", provenance: { source: "step12 verify fixture" } });
  await engA.api("intel.dataset.addRow", { sessionId: admin, datasetId: heldDs.data.datasetId, recordType: "incident", recordId: freshHeld.data.id, label: { duplicateOf: null } });
  const fitHeld = await engA.api("intel.calibration.fit", { sessionId: admin, useCase: "incident.duplicate_detection", datasetId: heldDs.data.datasetId });
  ok("held-out dataset refused for fitting (S-20)", !fitHeld.ok && fitHeld.code === "VALIDATION_FAILED", fitHeld.message ?? "");
  const calList = await engA.api("intel.calibration.list", { sessionId: admin });
  ok("calibration list has 3 (fitted, not-applicable, blocked)", calList.ok && calList.data.total === 3, JSON.stringify(calList.data?.total));
  const calGet = await engA.api("intel.calibration.get", { sessionId: admin, calibrationId: "CAL-000001" });
  ok("calibration get round-trips", calGet.ok && calGet.data.status === "fitted");
  const fitOp = await engA.api("intel.calibration.fit", { sessionId: op, useCase: "incident.duplicate_detection", datasetId: calDsId });
  ok("operator cannot fit calibration (intel:admin)", !fitOp.ok && fitOp.code === "PERMISSION_DENIED");

  // --- Change-risk gate verdict ---
  const gate = await engA.api("intel.changerisk.gate", { sessionId: admin });
  ok("gate verdict GV-000001 refused", gate.ok && gate.data.verdictId === "GV-000001" && gate.data.useCase === "change.risk" && gate.data.verdict === "refused", gate.message ?? "");
  ok("all three gate conditions unmet", (gate.data?.conditions ?? []).length === 3 && (gate.data.conditions ?? []).every((c) => c.met === false), JSON.stringify(gate.data?.conditions?.map((c) => c.id)));
  ok("gate evidence: 0 closed, required 30, 0 passed evals, 0 fits, 0 abstentions", gate.data?.evidence?.closedTotal === 0 && gate.data.evidence.requiredMinHistory === 30 && gate.data.evidence.passedEvaluations === 0 && gate.data.evidence.fittedCalibrations === 0 && gate.data.evidence.abstainedDecisions === 0, JSON.stringify(gate.data?.evidence));
  ok("gate notes: recording a verdict does not un-gate", (gate.data?.notes ?? "").includes("does not un-gate"), gate.data?.notes ?? "");
  const gateList = await engA.api("intel.changerisk.gate.list", { sessionId: ro });
  ok("read-only can list gate verdicts", gateList.ok && gateList.data.total === 1, JSON.stringify(gateList.data?.total));
  const gateGet = await engA.api("intel.changerisk.gate.get", { sessionId: ro, verdictId: "GV-000001" });
  ok("read-only can read a gate verdict", gateGet.ok && gateGet.data.verdict === "refused");
  const gateOp = await engA.api("intel.changerisk.gate", { sessionId: op });
  ok("operator cannot run the gate (intel:admin)", !gateOp.ok && gateOp.code === "PERMISSION_DENIED");

  // --- Threshold changes are real behaviour ---
  const wifi = await incident(engA.api, op, "WiFi is down in the lobby", "Guests cannot connect.", "other");
  await engA.api("intel.usecase.thresholds.set", { sessionId: admin, useCase: "incident.classification", thresholds: { minKeywordHits: 2 } });
  const wifiAbstain = await engA.api("intel.decision.request", { sessionId: op, recordType: "incident", recordId: wifi.data.id, recordVersion: 1, useCase: "incident.classification" });
  ok("minKeywordHits 2 makes a single-stem classification abstain", wifiAbstain.ok && wifiAbstain.data.state === "abstained" && (wifiAbstain.data.result?.abstention?.detail ?? "").includes("minKeywordHits"), JSON.stringify(wifiAbstain.data?.result));
  await engA.api("intel.usecase.thresholds.set", { sessionId: admin, useCase: "incident.classification", thresholds: { minKeywordHits: 1 } });
  const wifiDecide = await engA.api("intel.decision.request", { sessionId: op, recordType: "incident", recordId: wifi.data.id, recordVersion: 1, useCase: "incident.classification" });
  ok("minKeywordHits 1 restores the wireless suggestion", wifiDecide.ok && wifiDecide.data.state === "proposed" && wifiDecide.data.result?.choice === "network.wireless", JSON.stringify(wifiDecide.data?.result));

  // --- Model rollback restores the previous rule-pack version ---
  const reg = await engA.api("intel.model.register", { sessionId: admin, modelId: "rules-classification", version: "1.1.0", useCase: "incident.classification", kind: "rule_based", runtime: "rules", owner: "check-admin", trainingProvenance: { source: "in-tree rules" }, limitations: "step12 verify version" });
  ok("rules-classification v1.1.0 registers as proposed", reg.ok && reg.data.status === "proposed", reg.message ?? "");
  const ev11 = await engA.api("intel.evaluation.run", { sessionId: admin, useCase: "incident.classification", modelId: "rules-classification", version: "1.1.0", datasetId: heldId });
  ok("v1.1.0 evaluation passes", ev11.ok && ev11.data.passed === true, ev11.message ?? "");
  const ownApprove = await engA.api("intel.model.approve", { sessionId: admin, modelId: "rules-classification", version: "1.1.0", evaluationId: ev11.data.evaluationId });
  ok("owner cannot approve their own model (separation of duties)", !ownApprove.ok && ownApprove.code === "PERMISSION_DENIED", ownApprove.message ?? "");
  const approve = await engA.api("intel.model.approve", { sessionId: admin2, modelId: "rules-classification", version: "1.1.0", evaluationId: ev11.data.evaluationId });
  ok("second admin approves v1.1.0", approve.ok && approve.data.status === "approved", approve.message ?? "");
  const activate = await engA.api("intel.model.activate", { sessionId: admin2, modelId: "rules-classification", version: "1.1.0" });
  ok("v1.1.0 activates", activate.ok && activate.data.status === "active", activate.message ?? "");
  const seeded = await engA.api("intel.model.get", { sessionId: admin, modelId: "rules-classification", version: "1.0.0" });
  ok("activation supersedes v1.0.0 to deprecated", seeded.ok && seeded.data.status === "deprecated", JSON.stringify(seeded.data?.status));
  const rolled = await engA.api("intel.model.rollback", { sessionId: admin2, modelId: "rules-classification", version: "1.0.0", reason: "Step 12 verify: rollback restores the previous rule-pack version." });
  ok("rollback re-activates v1.0.0", rolled.ok && rolled.data.status === "active", rolled.message ?? "");
  const old = await engA.api("intel.model.get", { sessionId: admin, modelId: "rules-classification", version: "1.1.0" });
  ok("rollback deprecates v1.1.0", old.ok && old.data.status === "deprecated", JSON.stringify(old.data?.status));

  // --- Status counts + audit chain ---
  const st1 = await engA.api("intel.status", { sessionId: admin });
  ok("intel.status counts: 1 comparison, 3 calibrations, 1 gate verdict", st1.ok && st1.data?.counts?.comparisons === 1 && st1.data?.counts?.calibrations === 3 && st1.data?.counts?.gateVerdicts === 1, JSON.stringify(st1.data?.counts));
  const audit = await engA.api("audit.verifyChain", { sessionId: admin });
  ok("audit chain valid", audit.ok && audit.data?.valid === true && (audit.data?.checked ?? 0) > 0, JSON.stringify(audit.data));
} finally {
  await engA.stop();
  rmSync(dirA, { recursive: true, force: true });
}
console.log(`Part A done — failures so far: ${failures}`);
if (failures > 0) {
  process.exit(1);
}
if (ENGINE_ONLY) {
  console.log("engine-only mode: skipping Electron screenshots");
  process.exit(0);
}

// ---------------------------------------------------------------------------
// Part B — headless Electron (Xvfb + CDP) screenshots
// ---------------------------------------------------------------------------
console.log("Part B — headless Electron screenshots");
mkdirSync(SCREEN_DIR, { recursive: true });
const dirB = mkdtempSync(join(tmpdir(), "molecule-step12-e2e-"));
const engB = startEngine(dirB);
let electronProc = null;
try {
  const { admin, op } = await setupUsers(engB.api);
  const heldIdB = await classificationHeldOut(engB.api, admin, op);
  const evB = await engB.api("intel.evaluation.run", { sessionId: admin, useCase: "incident.classification", modelId: "rules-classification", version: "1.0.0", datasetId: heldIdB });
  ok("seed: Step 9 baseline evaluation", evB.ok && evB.data.passed === true, evB.message ?? "");
  const xB = await incident(engB.api, op, "BGP flapping on edge-01", "BGP sessions on edge-01 flap every few minutes, routes drop.", "network.routing-switching");
  const yB = await incident(engB.api, op, "BGP flapping on edge-02", "BGP sessions on edge-02 flap every few minutes, routes drop.", "network.routing-switching");
  await engB.api("itsm.outbox.dispatch", { sessionId: admin, limit: 100 });
  const qB = await engB.api("intel.decision.list", { sessionId: admin, state: "proposed", limit: 100 });
  // Both twins exist at dispatch time: each gets a duplicate and a
  // classification suggestion (4 proposed decisions; the fixture
  // incidents also get classification suggestions, so assert >= 4
  // and that both twins are covered).
  const twinDecisions = (qB.data?.decisions ?? []).filter((d) => d.sourceRecord?.id === xB.data.id || d.sourceRecord?.id === yB.data.id);
  ok("seed: 4 proposed decisions for the twins (duplicate + classification each)", twinDecisions.length === 4, JSON.stringify(twinDecisions.length));
  const cmpB = await engB.api("intel.compare.run", { sessionId: admin, useCase: "incident.classification", datasetId: heldIdB });
  ok("seed: comparison CM-000001", cmpB.ok && cmpB.data.comparisonId === "CM-000001", cmpB.message ?? "");
  const calDsB = await duplicateCalibration(engB.api, admin, op);
  const fitB = await engB.api("intel.calibration.fit", { sessionId: admin, useCase: "incident.duplicate_detection", datasetId: calDsB });
  ok("seed: fitted duplicate calibration CAL-000001", fitB.ok && fitB.data.status === "fitted", fitB.message ?? "");
  const gateB = await engB.api("intel.changerisk.gate", { sessionId: admin });
  ok("seed: refused gate verdict GV-000001", gateB.ok && gateB.data.verdict === "refused", gateB.message ?? "");
  await engB.stop();

  const electronBin = join(ROOT, "node_modules/.bin/electron");
  electronProc = spawn("xvfb-run", ["-a", electronBin, ".", "--remote-debugging-port=9222", "--no-sandbox"], {
    cwd: ROOT,
    detached: true,
    env: { ...process.env, MOLECULE_DATA_DIR: dirB, ELECTRON_DISABLE_SECURITY_WARNINGS: "1" },
    stdio: ["ignore", "ignore", "inherit"],
  });

  let targets = null;
  for (let i = 0; i < 60; i++) {
    await sleep(1000);
    try {
      const res = await fetch("http://127.0.0.1:9222/json/list");
      targets = await res.json();
      if (targets.some((t) => t.type === "page")) break;
    } catch { /* not up yet */ }
  }
  const page = (targets ?? []).find((t) => t.type === "page");
  ok("Electron page target appears on CDP", Boolean(page));
  if (!page) throw new Error("no CDP page target");

  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
  let nextCdp = 1;
  const cdpPending = new Map();
  ws.onmessage = (ev) => {
    const msg = JSON.parse(ev.data);
    if (msg.id !== undefined && cdpPending.has(msg.id)) {
      cdpPending.get(msg.id)(msg);
      cdpPending.delete(msg.id);
    }
  };
  const cdp = (method, params = {}) =>
    new Promise((resolve, reject) => {
      const id = nextCdp++;
      const timer = setTimeout(() => reject(new Error(`CDP timeout: ${method}`)), 30000);
      cdpPending.set(id, (msg) => { clearTimeout(timer); msg.error ? reject(new Error(`${method}: ${JSON.stringify(msg.error)}`)) : resolve(msg.result); });
      ws.send(JSON.stringify({ id, method, params }));
    });
  const evalJs = async (expression) => {
    const r = await cdp("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
    if (r.exceptionDetails) throw new Error(`evaluate failed: ${JSON.stringify(r.exceptionDetails)}`);
    return r.result?.value;
  };
  const shot = async (name) => {
    const r = await cdp("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(SCREEN_DIR, name), Buffer.from(r.data, "base64"));
    console.log(`  screenshot: docs/screenshots/step12/${name}`);
  };

  await cdp("Page.enable");
  await cdp("Runtime.enable");
  await cdp("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  await sleep(2000);

  const filled = await evalJs(`(() => {
    const set = (el, v) => {
      const proto = el.tagName === "TEXTAREA" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
      Object.getOwnPropertyDescriptor(proto, "value").set.call(el, v);
      el.dispatchEvent(new Event("input", { bubbles: true }));
    };
    const u = document.querySelector('input[autocomplete="username"]');
    const p = document.querySelector('input[autocomplete="current-password"]');
    if (!u || !p) return "login form not found";
    set(u, "check-admin"); set(p, ${JSON.stringify(PASSWORD)});
    document.querySelector('button[type="submit"]').click();
    return "submitted";
  })()`);
  ok("CDP login submitted", filled === "submitted", String(filled));
  let hash = "";
  for (let i = 0; i < 30; i++) {
    await sleep(1000);
    hash = await evalJs("window.location.hash");
    if (hash.startsWith("#/app/overview")) break;
  }
  ok("signed in, shell reached", hash.startsWith("#/app/overview"), hash);
  await evalJs("window.location.hash = '#/app/intelligence'");
  await sleep(2500);
  ok("Decision Intelligence page rendered", await evalJs("document.body.innerText.includes('Decision Intelligence')"));
  ok("Advanced intelligence (Step 12) card present", await evalJs("document.body.innerText.includes('Advanced intelligence (Step 12)')"));
  ok("Step 12 card shows comparison, calibration and gate verdict", await evalJs("document.body.innerText.includes('CM-000001') && document.body.innerText.includes('CAL-000001') && document.body.innerText.includes('GV-000001')"));
  ok("gate verdict shown as refused", await evalJs("document.body.innerText.includes('Refused')"));
  ok("review queue shows both use cases for the twins", await evalJs("document.body.innerText.includes('incident.duplicate_detection') && document.body.innerText.includes('incident.classification')"));

  // Scroll to the Step 12 card and screenshot it.
  await evalJs(`(() => {
    const h = [...document.querySelectorAll("h2")].find((e) => e.textContent.includes("Advanced intelligence"));
    if (h) h.scrollIntoView({ block: "start" });
    return h ? "scrolled" : "no Step 12 card";
  })()`);
  await sleep(800);
  await shot("01-advanced-intelligence-1440.png");

  // Open the comparison's Details section (CM-000001 row).
  const cmpOpened = await evalJs(`(() => {
    const rows = [...document.querySelectorAll("tr")];
    const row = rows.find((tr) =>
      tr.textContent.includes("CM-000001") &&
      [...tr.querySelectorAll("button")].some((b) => b.textContent.trim() === "Details"));
    if (!row) return "no CM-000001 row with a Details button";
    const btn = [...row.querySelectorAll("button")].find((b) => b.textContent.trim() === "Details");
    btn.click();
    return "opened";
  })()`);
  await sleep(1200);
  ok("comparison details opened", cmpOpened === "opened", String(cmpOpened));
  ok("comparison details show per-provider results", await evalJs("document.body.innerText.includes('laya-onnx') && document.body.innerText.includes('blocked')"));
  await evalJs(`(() => {
    const h = [...document.querySelectorAll("h4")].find((e) => e.textContent.includes("Providers — CM-000001"));
    if (h) h.scrollIntoView({ block: "start" });
    return h ? "scrolled" : "no providers heading";
  })()`);
  await sleep(800);
  await shot("02-comparison-details-1440.png");

  // Open the calibration's bins section (CAL-000001 row; the button
  // is labelled "Bins", not "Details").
  const calOpened = await evalJs(`(() => {
    const rows = [...document.querySelectorAll("tr")];
    const row = rows.find((tr) =>
      tr.textContent.includes("CAL-000001") &&
      [...tr.querySelectorAll("button")].some((b) => b.textContent.trim() === "Bins"));
    if (!row) return "no CAL-000001 row with a Bins button";
    const btn = [...row.querySelectorAll("button")].find((b) => b.textContent.trim() === "Bins");
    btn.click();
    return "opened";
  })()`);
  await sleep(1200);
  ok("calibration details opened", calOpened === "opened", String(calOpened));
  ok("calibration bins shown for the fitted calibration", await evalJs("document.body.innerText.includes('Calibration bins') && document.body.innerText.includes('CAL-000001')"));
  await evalJs(`(() => {
    const h = [...document.querySelectorAll("h4")].find((e) => e.textContent.includes("Calibration bins — CAL-000001"));
    if (h) h.scrollIntoView({ block: "start" });
    return h ? "scrolled" : "no bins heading";
  })()`);
  await sleep(800);
  await shot("03-calibration-details-1440.png");

  // Incident detail page: the contextual intelligence panel for a twin.
  await evalJs(`window.location.hash = '#/app/incidents/${xB.data.number}'`);
  await sleep(2500);
  ok("incident detail page rendered", await evalJs(`document.body.innerText.includes(${JSON.stringify(xB.data.number)})`));
  ok("contextual intelligence panel present", await evalJs("document.body.innerText.includes('Intelligence — suggestions for this incident')"));
  ok("panel shows both suggestion types", await evalJs("document.body.innerText.includes('incident.duplicate_detection') && document.body.innerText.includes('incident.classification')"));
  await evalJs(`(() => {
    const h = [...document.querySelectorAll("h2")].find((e) => e.textContent.includes("Intelligence — suggestions"));
    if (h) h.scrollIntoView({ block: "start" });
    return h ? "scrolled" : "no intelligence panel";
  })()`);
  await sleep(800);
  await shot("04-incident-intelligence-panel-1440.png");

  const title = await evalJs("document.title");
  ok("page title present", typeof title === "string" && title.length > 0, title);
  ws.close();
} finally {
  if (electronProc) {
    try { process.kill(-electronProc.pid, "SIGTERM"); } catch { /* already gone */ }
    await sleep(2000);
    try { process.kill(-electronProc.pid, "SIGKILL"); } catch { /* already gone */ }
  }
  await engB.stop().catch(() => {});
  rmSync(dirB, { recursive: true, force: true });
}
console.log(`Step 12 verification done — total failures: ${failures}`);
process.exit(failures > 0 ? 1 : 0);
