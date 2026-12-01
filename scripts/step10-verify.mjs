/**
 * Step 10 verification driver (scripts/step10-verify.mjs).
 *
 * Part A — engine checklist against the BUILT binary
 * (dist/engine/molecule-engine) over stdio JSON-RPC with a fresh
 * throwaway data dir. Covers: prototype status honesty (runtime
 * not-configured, ordered load checklist, missing crates,
 * evaluation-only, production wiring blocked, D-08 cloud allow-list
 * empty); checkpoint registry (recommended identity registers as
 * proposed, duplicates refused, non-Apache licence / non-18 opset
 * refused, intel:admin only); prototype run (rules) over held-out
 * data reproduces the Step 9 baseline (classification macroF1
 * ≈ 0.857, abstention 1/7) with calibration / abstention analysis
 * and margin 0; duplicate run (precision/recall/MRR 1.0, computed
 * calibration, ECE 0.1 on the twin fixture); prototype run
 * (laya-onnx / onnx-local) recorded as blocked with NULL metrics,
 * never faked; change.risk and train-split runs refused;
 * permission gating (intel:admin); audit chain valid. Migration
 * fresh->v12 is covered by the Rust migration tests
 * (cargo test --release), not here.
 *
 * Part B — headless Electron (Xvfb + CDP): seeds a second throwaway
 * data dir through the engine (admin + classification fixture +
 * held-out dataset + Step 9 baseline evaluation + one completed
 * rules prototype run + one blocked laya-onnx run + registered
 * checkpoint), launches the built app against it, signs in via CDP,
 * opens /app/intelligence, and screenshots the Laya prototype
 * section and an open run-details dialog into
 * docs/screenshots/step10/.
 *
 * Usage: node scripts/step10-verify.mjs [--engine-only]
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
const SCREEN_DIR = join(ROOT, "docs/screenshots/step10");
const ENGINE_ONLY = process.argv.includes("--engine-only");
const PASSWORD = "CheckPass123!Step10";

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

const CHECKPOINT = {
  checkpointId: "convaiinnovations/laya-multilingual",
  revision: "44240c3b14f06c5559c20adeb61eb6aa89fa2007",
  licence: "apache-2.0",
  opset: 18,
  sourceUrl: "https://huggingface.co/convaiinnovations/laya",
  artifactSizeBytes: 643835514,
  exportProvenance: { source: "safetensors, converted once at export time" },
  notes: "Step 10 verify: recommended prototype checkpoint identity.",
};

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
  const ds = await api("intel.dataset.create", { sessionId: admin, useCase: "incident.classification", split: "held-out", provenance: { source: "step10 verify fixture" } });
  const dsId = ds.data.datasetId;
  for (const [id, category] of ids) {
    await api("intel.dataset.addRow", { sessionId: admin, datasetId: dsId, recordType: "incident", recordId: id, label: { category } });
  }
  return dsId;
}

// ---------------------------------------------------------------------------
// Part A — engine checklist
// ---------------------------------------------------------------------------
console.log("Part A — engine checklist (fresh throwaway data dir)");
const dirA = mkdtempSync(join(tmpdir(), "molecule-step10-verify-"));
const engA = startEngine(dirA);
try {
  const ping = await engA.api("app.ping");
  ok("app.ping", ping.ok === true);
  const { admin, op, ro } = await setupUsers(engA.api);
  ok("first admin + operator + read-only + second admin logins", Boolean(admin && op && ro));

  // --- Prototype status honesty ---
  const st = await engA.api("intel.prototype.status", { sessionId: admin });
  ok("intel.prototype.status readable", st.ok === true, st.message ?? "");
  ok("harness is evaluation-only, rules stays active", st.data?.evaluationOnly === true && st.data?.activeProvider === "rules");
  ok("runtime not-configured for laya-onnx", st.data?.runtime?.state === "not-configured" && st.data?.runtime?.provider === "laya-onnx");
  ok("blocked reason cites OPEN-9-1", (st.data?.runtime?.blockedReason ?? "").includes("OPEN-9-1"));
  const crates = st.data?.runtime?.missingCrates ?? [];
  ok("missing crates name ort + laya-onnx + tokenizers", crates.some((c) => c.includes("ort =2.0.0-rc.15")) && crates.some((c) => c.includes("laya-onnx")) && crates.some((c) => c.includes("tokenizers")), JSON.stringify(crates));
  const checks = st.data?.runtime?.loadChecklist?.checks ?? [];
  ok("load checklist has 5 checks, all blocked/not-verified", checks.length === 5 && checks.every((c) => c.status === "blocked" || c.status === "not-verified"), JSON.stringify(checks.map((c) => `${c.check}:${c.status}`)));
  ok("production wiring blocked (standing gate)", st.data?.productionWiring?.allowed === false && (st.data?.productionWiring?.note ?? "").includes("second explicit approval"));
  ok("cloud inference not allowed (D-08)", st.data?.cloudInference?.allowed === false);
  ok("no checkpoint registered yet", st.data?.checkpoint === null && st.data?.counts?.checkpoints === 0 && st.data?.counts?.runs === 0);
  const roSt = await engA.api("intel.prototype.status", { sessionId: ro });
  ok("read-only can read prototype status", roSt.ok === true && roSt.data?.runtime?.state === "not-configured");

  // --- Checkpoint registry ---
  const reg = await engA.api("intel.prototype.checkpoint.register", { sessionId: admin, ...CHECKPOINT });
  ok("recommended checkpoint registers as proposed", reg.ok && reg.data.status === "proposed" && reg.data.opset === 18 && reg.data.licence === "apache-2.0", reg.message ?? "");
  ok("sha256 stays NULL until verified", reg.ok && reg.data.sha256 === null);
  const dup = await engA.api("intel.prototype.checkpoint.register", { sessionId: admin, ...CHECKPOINT });
  ok("duplicate checkpoint registration refused", !dup.ok && dup.code === "CONFLICT", dup.message ?? "");
  const badLic = await engA.api("intel.prototype.checkpoint.register", { sessionId: admin, ...CHECKPOINT, checkpointId: "example/other", revision: "deadbeef", licence: "polyform-noncommercial-1.0.0" });
  ok("non-Apache licence refused", !badLic.ok && badLic.code === "VALIDATION_FAILED", badLic.message ?? "");
  const badOpset = await engA.api("intel.prototype.checkpoint.register", { sessionId: admin, ...CHECKPOINT, checkpointId: "example/other", revision: "deadbeef", opset: 17 });
  ok("non-18 opset refused", !badOpset.ok && badOpset.code === "VALIDATION_FAILED", badOpset.message ?? "");
  const opReg = await engA.api("intel.prototype.checkpoint.register", { sessionId: op, ...CHECKPOINT, checkpointId: "example/other", revision: "deadbeef" });
  ok("operator cannot register checkpoints (intel:admin)", !opReg.ok && opReg.code === "PERMISSION_DENIED", opReg.message ?? "");
  const ckList = await engA.api("intel.prototype.checkpoint.list", { sessionId: admin });
  ok("checkpoint list has exactly the one registered", ckList.ok && ckList.data.total === 1, JSON.stringify(ckList.data?.total));

  // --- Prototype run (rules) reproduces the Step 9 baseline ---
  const heldId = await classificationHeldOut(engA.api, admin, op);
  const ev = await engA.api("intel.evaluation.run", { sessionId: admin, useCase: "incident.classification", modelId: "rules-classification", version: "1.0.0", datasetId: heldId });
  ok("Step 9 baseline evaluation passes (macroF1 ~0.857)", ev.ok && ev.data.passed === true && Math.abs(ev.data.metrics.macroF1 - 0.857) < 0.01, JSON.stringify(ev.data?.metrics?.macroF1));
  const run = await engA.api("intel.prototype.run", { sessionId: admin, useCase: "incident.classification", providerId: "rules", datasetId: heldId });
  ok("prototype rules run completes", run.ok && run.data.status === "completed" && run.data.runId === "PR-000001", run.message ?? "");
  ok("prototype reproduces baseline macroF1 + abstention", run.ok && Math.abs(run.data.metrics.macroF1 - 0.857) < 0.01 && Math.abs(run.data.metrics.abstentionRate - 1 / 7) < 0.01, JSON.stringify(run.data?.metrics));
  ok("baseline margin is 0 vs the Step 9 evaluation", run.ok && run.data.baselineMargin === 0 && JSON.stringify(run.data.baselineMetrics) === JSON.stringify(ev.data.metrics));
  ok("classification calibration honestly not-applicable", run.ok && run.data.calibration?.status === "not-applicable", JSON.stringify(run.data?.calibration?.status));
  ok("abstention analysis: 1 abstention, byActualClass other=1", run.ok && run.data.abstention?.abstentions === 1 && run.data.abstention?.byActualClass?.other === 1, JSON.stringify(run.data?.abstention));

  // --- Duplicate run: calibration computed ---
  const x = await incident(engA.api, op, "BGP flapping on edge-01", "BGP sessions on edge-01 flap every few minutes, routes drop.", "network.routing-switching");
  const y = await incident(engA.api, op, "BGP flapping on edge-02", "BGP sessions on edge-02 flap every few minutes, routes drop.", "network.routing-switching");
  const z = await incident(engA.api, op, "Printer jam on floor 3", "The office printer keeps jamming when printing large jobs.", "other");
  const dupDs = await engA.api("intel.dataset.create", { sessionId: admin, useCase: "incident.duplicate_detection", split: "held-out", provenance: { source: "step10 verify fixture" } });
  const dupDsId = dupDs.data.datasetId;
  await engA.api("intel.dataset.addRow", { sessionId: admin, datasetId: dupDsId, recordType: "incident", recordId: x.data.id, label: { duplicateOf: y.data.id } });
  await engA.api("intel.dataset.addRow", { sessionId: admin, datasetId: dupDsId, recordType: "incident", recordId: z.data.id, label: { duplicateOf: null } });
  await engA.api("intel.evaluation.run", { sessionId: admin, useCase: "incident.duplicate_detection", modelId: "rules-duplicate-detection", version: "1.0.0", datasetId: dupDsId });
  const dupRun = await engA.api("intel.prototype.run", { sessionId: admin, useCase: "incident.duplicate_detection", providerId: "rules", datasetId: dupDsId });
  ok("duplicate prototype run: precision/recall/MRR 1.0", dupRun.ok && dupRun.data.metrics.precision === 1 && dupRun.data.metrics.recall === 1 && dupRun.data.metrics.meanReciprocalRank === 1, JSON.stringify(dupRun.data?.metrics));
  ok("duplicate calibration computed (ECE 0.1, twin in top bin)", dupRun.ok && dupRun.data.calibration?.status === "computed" && dupRun.data.calibration?.expectedCalibrationError === 0.1 && dupRun.data.calibration?.scoredRows === 1, JSON.stringify(dupRun.data?.calibration));

  // --- Blocked Laya runs: recorded, never faked ---
  const layaRun = await engA.api("intel.prototype.run", { sessionId: admin, useCase: "incident.classification", providerId: "laya-onnx", datasetId: heldId, checkpointId: "convaiinnovations/laya-multilingual" });
  ok("laya-onnx run recorded as blocked", layaRun.ok && layaRun.data.status === "blocked" && layaRun.data.runId === "PR-000003", layaRun.message ?? "");
  ok("blocked run has NULL metrics/calibration/abstention/passed", layaRun.ok && layaRun.data.metrics === null && layaRun.data.calibration === null && layaRun.data.abstention === null && layaRun.data.passed === null);
  ok("blocked reason cites OPEN-9-1 + crate_approval", (layaRun.data?.blockedReason ?? "").includes("OPEN-9-1") && (layaRun.data?.blockedReason ?? "").includes("crate_approval"));
  const onnxRun = await engA.api("intel.prototype.run", { sessionId: admin, useCase: "incident.classification", providerId: "onnx-local", datasetId: heldId });
  ok("onnx-local run blocked the same way", onnxRun.ok && onnxRun.data.status === "blocked" && onnxRun.data.metrics === null);
  const badCk = await engA.api("intel.prototype.run", { sessionId: admin, useCase: "incident.classification", providerId: "laya-onnx", datasetId: heldId, checkpointId: "example/never-registered" });
  ok("unregistered checkpoint refused for a laya run", !badCk.ok && badCk.code === "VALIDATION_FAILED", badCk.message ?? "");
  const riskRun = await engA.api("intel.prototype.run", { sessionId: admin, useCase: "change.risk", providerId: "rules", datasetId: heldId });
  ok("change.risk prototype run refused (gated, S-14)", !riskRun.ok && riskRun.code === "VALIDATION_FAILED" && (riskRun.message ?? "").includes("gated"), riskRun.message ?? "");
  const train = await engA.api("intel.dataset.create", { sessionId: admin, useCase: "incident.classification", split: "train", provenance: { source: "step10 verify fixture" } });
  const trainRun = await engA.api("intel.prototype.run", { sessionId: admin, useCase: "incident.classification", providerId: "rules", datasetId: train.data.datasetId });
  ok("train-split prototype run refused", !trainRun.ok && trainRun.code === "VALIDATION_FAILED", trainRun.message ?? "");
  const opRun = await engA.api("intel.prototype.run", { sessionId: op, useCase: "incident.classification", providerId: "rules", datasetId: heldId });
  ok("operator cannot run the prototype (intel:admin)", !opRun.ok && opRun.code === "PERMISSION_DENIED", opRun.message ?? "");
  const runList = await engA.api("intel.prototype.run.list", { sessionId: admin });
  ok("prototype run list has 4 runs (2 completed, 2 blocked)", runList.ok && runList.data.total === 4, JSON.stringify(runList.data?.total));
  const st2 = await engA.api("intel.prototype.status", { sessionId: admin });
  ok("status counts updated (1 checkpoint, 2 completed, 2 blocked)", st2.ok && st2.data.counts.checkpoints === 1 && st2.data.counts.completedRuns === 2 && st2.data.counts.blockedRuns === 2, JSON.stringify(st2.data?.counts));
  const full = await engA.api("intel.status", { sessionId: admin });
  ok("intel.status carries prototype counts", full.ok && full.data.counts.prototypeCheckpoints === 1 && full.data.counts.prototypeRuns === 4, JSON.stringify(full.data?.counts));

  // --- Audit chain ---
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
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const dirB = mkdtempSync(join(tmpdir(), "molecule-step10-e2e-"));
const engB = startEngine(dirB);
let electronProc = null;
try {
  const { admin, op } = await setupUsers(engB.api);
  const regB = await engB.api("intel.prototype.checkpoint.register", { sessionId: admin, ...CHECKPOINT });
  ok("seed: checkpoint registered", regB.ok === true, regB.message ?? "");
  const heldIdB = await classificationHeldOut(engB.api, admin, op);
  const evB = await engB.api("intel.evaluation.run", { sessionId: admin, useCase: "incident.classification", modelId: "rules-classification", version: "1.0.0", datasetId: heldIdB });
  ok("seed: Step 9 baseline evaluation", evB.ok && evB.data.passed === true, evB.message ?? "");
  const runB = await engB.api("intel.prototype.run", { sessionId: admin, useCase: "incident.classification", providerId: "rules", datasetId: heldIdB });
  ok("seed: completed rules prototype run", runB.ok && runB.data.status === "completed", runB.message ?? "");
  const blockedB = await engB.api("intel.prototype.run", { sessionId: admin, useCase: "incident.classification", providerId: "laya-onnx", datasetId: heldIdB, checkpointId: "convaiinnovations/laya-multilingual" });
  ok("seed: blocked laya-onnx prototype run", blockedB.ok && blockedB.data.status === "blocked", blockedB.message ?? "");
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
    console.log(`  screenshot: docs/screenshots/step10/${name}`);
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
  ok("prototype section present with badges", await evalJs("document.body.innerText.includes('Laya prototype (evaluation-only)') && document.body.innerText.includes('Prototype') && document.body.innerText.includes('Evaluation-only')"));
  ok("prototype section shows blocked runtime + missing crates", await evalJs("document.body.innerText.includes('not-configured') && document.body.innerText.includes('ort =2.0.0-rc.15')"));
  ok("prototype section shows the registered checkpoint", await evalJs("document.body.innerText.includes('convaiinnovations/laya-multilingual')"));
  ok("prototype runs table shows completed + blocked runs", await evalJs("document.body.innerText.includes('PR-000001') && document.body.innerText.includes('PR-000002')"));

  // Scroll to the prototype card and screenshot it.
  await evalJs(`(() => {
    const h = [...document.querySelectorAll("h2")].find((e) => e.textContent.includes("Laya prototype"));
    if (h) h.scrollIntoView({ block: "start" });
    return h ? "scrolled" : "no prototype card";
  })()`);
  await sleep(800);
  await shot("01-prototype-overview-1440.png");

  // Open the completed run's Details dialog (PR-000001).
  const detailsOpened = await evalJs(`(() => {
    const rows = [...document.querySelectorAll("tr")];
    const row = rows.find((tr) =>
      tr.textContent.includes("PR-000001") &&
      [...tr.querySelectorAll("button")].some((b) => b.textContent.trim() === "Details"));
    if (!row) return "no PR-000001 row with a Details button";
    const btn = [...row.querySelectorAll("button")].find((b) => b.textContent.trim() === "Details");
    btn.click();
    return "opened";
  })()`);
  await sleep(1500);
  ok("run details dialog opened", detailsOpened === "opened", String(detailsOpened));
  ok("run details show calibration + abstention", await evalJs("document.body.innerText.includes('Calibration') && document.body.innerText.includes('Abstention analysis')"));
  await shot("02-prototype-run-details-1440.png");
  await evalJs(`(() => {
    const btns = [...document.querySelectorAll("button")].filter((b) => b.textContent.trim() === "Close");
    if (btns.length) btns[btns.length - 1].click();
    return "closed";
  })()`);
  await sleep(1000);

  // Open the blocked run's Details dialog (PR-000002).
  const blockedOpened = await evalJs(`(() => {
    const rows = [...document.querySelectorAll("tr")];
    const row = rows.find((tr) =>
      tr.textContent.includes("PR-000002") &&
      [...tr.querySelectorAll("button")].some((b) => b.textContent.trim() === "Details"));
    if (!row) return "no PR-000002 row with a Details button";
    const btn = [...row.querySelectorAll("button")].find((b) => b.textContent.trim() === "Details");
    btn.click();
    return "opened";
  })()`);
  await sleep(1500);
  ok("blocked run details dialog opened", blockedOpened === "opened", String(blockedOpened));
  ok("blocked run details show the blocked reason, no metrics", await evalJs("document.body.innerText.includes('Why this run is blocked') && document.body.innerText.includes('OPEN-9-1')"));
  await shot("03-prototype-blocked-run-1440.png");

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
console.log(`Step 10 verification done — total failures: ${failures}`);
process.exit(failures > 0 ? 1 : 0);
