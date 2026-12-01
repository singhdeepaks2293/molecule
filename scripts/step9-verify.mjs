/**
 * Step 9 verification driver (scripts/step9-verify.mjs).
 *
 * Part A — engine checklist against the BUILT binary
 * (dist/engine/molecule-engine) over stdio JSON-RPC with a fresh
 * throwaway data dir. Covers: status honesty (rules implemented /
 * available, laya-onnx + onnx-local not-configured stubs, change-risk
 * gated S-14, D-08 cloud allow-list empty, auto-acceptance empty);
 * feature extraction (allow-list-only, secret redacted); duplicate
 * suggestion + feedback (never auto-applies — the source record is
 * unchanged, second feedback is a CONFLICT); classification
 * abstention + record-version conflict; change-risk abstention with
 * no score; datasets (disjoint splits, secret label quarantines,
 * unquarantine); evaluation harness + model lifecycle (register ->
 * approve needs a passed evaluation for this version + separation of
 * duties -> activate -> rollback); event consumer (new-incident
 * event generates a suggestion idempotently); permission gating
 * (intel:admin). Migration fresh->v11 is covered by the Rust
 * migration tests (cargo test --release), not here.
 *
 * Part B — headless Electron (Xvfb + CDP): seeds a second throwaway
 * data dir through the engine (admin + two similar incidents so the
 * review queue has a real proposed decision + one classification
 * decision), launches the built app against it, signs in via CDP,
 * opens /app/intelligence, and screenshots the providers/use-case/
 * queue view, an open review dialog, and the model registry into
 * docs/screenshots/step9/.
 *
 * Usage: node scripts/step9-verify.mjs [--engine-only]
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
const SCREEN_DIR = join(ROOT, "docs/screenshots/step9");
const ENGINE_ONLY = process.argv.includes("--engine-only");
const PASSWORD = "CheckPass123!Step9";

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

// ---------------------------------------------------------------------------
// Part A — engine checklist
// ---------------------------------------------------------------------------
console.log("Part A — engine checklist (fresh throwaway data dir)");
const dirA = mkdtempSync(join(tmpdir(), "molecule-step9-verify-"));
const engA = startEngine(dirA);
try {
  const ping = await engA.api("app.ping");
  ok("app.ping", ping.ok === true);
  const { admin, op, ro, admin2 } = await setupUsers(engA.api);
  ok("first admin + operator + read-only + second admin logins", Boolean(admin && op && ro && admin2));

  // --- Status honesty ---
  const st = await engA.api("intel.status", { sessionId: admin });
  ok("intel.status readable", st.ok === true, st.message ?? "");
  const providers = st.data?.providers ?? [];
  ok("3 providers registered", providers.length === 3, `got ${providers.length}`);
  const rules = providers.find((p) => p.providerId === "rules");
  ok("rules provider implemented + available", rules?.status === "implemented" && rules?.health === "available" && rules?.kind === "rule_based", JSON.stringify({ status: rules?.status, health: rules?.health }));
  for (const stub of ["laya-onnx", "onnx-local"]) {
    const p = providers.find((x) => x.providerId === stub);
    ok(`${stub} is an honest not-configured stub`, p?.status === "not-configured" && p?.health === "unavailable" && (p?.healthReason ?? "").includes("Not configured"), JSON.stringify(p?.healthReason));
  }
  const useCases = st.data?.useCases ?? [];
  const dup = useCases.find((u) => u.useCase === "incident.duplicate_detection");
  const cls = useCases.find((u) => u.useCase === "incident.classification");
  const risk = useCases.find((u) => u.useCase === "change.risk");
  ok("duplicate + classification use cases active on rules", dup?.status === "active" && cls?.status === "active" && dup?.providerId === "rules" && cls?.providerId === "rules");
  ok("change.risk gated with S-14 reason", risk?.status === "gated" && (risk?.gateReason ?? "").includes("S-14"), risk?.gateReason);
  ok("D-08: cloud inference not allowed, allow-list empty", st.data?.cloudInference?.allowed === false && (st.data?.cloudInference?.activeProviders ?? []).length === 0);
  ok("contracts §5.2: auto-acceptance list starts empty", (st.data?.autoAcceptance?.enabledUseCases ?? []).length === 0);
  ok("seeded rule-pack cards active", (st.data?.counts?.models ?? 0) === 2, `got ${st.data?.counts?.models}`);

  // --- Feature extraction: allow-list-only, redacted ---
  const secretInc = await incident(engA.api, op, "VPN tunnel drops every hour", "The tunnel drops hourly. Rotating the api key now: api_key = \"sk_live_abcdef0123456789\".", "network.vpn");
  ok("incident created", secretInc.ok === true, secretInc.message ?? "");
  const feats = await engA.api("intel.features.extract", { sessionId: admin, recordType: "incident", recordId: secretInc.data.id });
  const featText = JSON.stringify(feats.data ?? {});
  ok("features: secret redacted, never leaked", feats.ok && !featText.includes("sk_live_abcdef0123456789") && featText.includes("[REDACTED]"));
  const keys = Object.keys(feats.data?.fields ?? {}).sort();
  ok(
    "features: exactly the allow-listed columns",
    JSON.stringify(keys) === JSON.stringify(["assigneeHash", "assignmentGroup", "category", "configurationItemId", "createdAt", "description", "impact", "lifecycleState", "priority", "reporterHash", "service", "subcategory", "title", "urgency"]),
    keys.join(","),
  );
  const badType = await engA.api("intel.features.extract", { sessionId: admin, recordType: "secret", recordId: "x" });
  ok("features: unknown record type refused", !badType.ok && badType.code === "VALIDATION_FAILED", badType.code);

  // --- Duplicate suggestion + feedback (never auto-applies) ---
  const a = await incident(engA.api, op, "VPN tunnel drops every hour", "The tunnel drops and re-establishes hourly.", "network.vpn");
  const b = await incident(engA.api, op, "VPN tunnel keeps dropping", "The tunnel drops and reconnects every hour.", "network.vpn");
  const dec = await engA.api("intel.decision.request", { sessionId: op, recordType: "incident", recordId: a.data.id, recordVersion: 1, useCase: "incident.duplicate_detection" });
  ok("duplicate decision proposed", dec.ok && dec.data.state === "proposed", JSON.stringify(dec.data?.state));
  const cands = dec.data?.result?.candidates ?? [];
  const twin = cands.find((c) => c.recordId === b.data.id);
  // The fixture also contains an earlier incident with the same title
  // ("VPN tunnel drops every hour"), which ties the twin's score —
  // the tie breaks by record number, so the twin need not rank first
  // here. Ranking itself is covered by the Rust tests (MRR 1.0 on a
  // tie-free fixture); what matters here is that the twin is found.
  ok("duplicate decision finds the twin (score ≥ 0.35)", cands.length >= 1 && twin !== undefined && twin.score >= 0.35, JSON.stringify(cands.map((c) => c.score)));
  ok("rules provider carries no confidence", dec.data.confidence === undefined);
  const before = await engA.api("itsm.incident.get", { sessionId: op, id: a.data.id });
  const fb = await engA.api("intel.feedback.record", { sessionId: op, decisionId: dec.data.decisionId, finalDecision: "accepted" });
  ok("feedback accepted", fb.ok && fb.data.humanDecision === "accepted" && fb.data.feedback?.finalDecision === "accepted", JSON.stringify(fb.data?.humanDecision));
  const after = await engA.api("itsm.incident.get", { sessionId: op, id: a.data.id });
  ok("feedback never auto-applies: incident unchanged", after.ok && after.data.duplicateOfId === before.data.duplicateOfId && after.data.version === before.data.version, `version ${before.data.version} -> ${after.data.version}`);
  const fb2 = await engA.api("intel.feedback.record", { sessionId: op, decisionId: dec.data.decisionId, finalDecision: "rejected", correctionReason: "wrong_duplicate" });
  ok("second feedback refused (CONFLICT)", !fb2.ok && fb2.code === "CONFLICT", fb2.code);
  const again = await engA.api("intel.decision.request", { sessionId: op, recordType: "incident", recordId: a.data.id, recordVersion: 1, useCase: "incident.duplicate_detection", decisionId: dec.data.decisionId });
  ok("caller-supplied decisionId is idempotent", again.ok && again.data.decisionId === dec.data.decisionId);

  // --- Classification: abstention + version conflict ---
  const plants = await incident(engA.api, op, "Office plants need watering", "The ferns on the third floor look thirsty.", "other");
  const clsDec = await engA.api("intel.decision.request", { sessionId: op, recordType: "incident", recordId: plants.data.id, recordVersion: 1, useCase: "incident.classification" });
  ok("classification abstains on unmatched text", clsDec.ok && clsDec.data.state === "abstained" && clsDec.data.result?.abstention?.reason === "insufficient_data", JSON.stringify(clsDec.data?.result));
  const stale = await engA.api("intel.decision.request", { sessionId: op, recordType: "incident", recordId: plants.data.id, recordVersion: 99, useCase: "incident.classification" });
  ok("stale record version refused (CONFLICT)", !stale.ok && stale.code === "CONFLICT", stale.code);

  // --- change.risk gated: no score ---
  const chg = await engA.api("itsm.change.create", {
    sessionId: op, title: "Replace core firewall rule set", description: "Tighten ingress rules.", changeType: "normal",
    riskLevel: "medium", riskAssessment: "Blast radius: core firewall.", impactAssessment: "Brief interruption possible.",
    implementationPlan: "1. Backup. 2. Apply. 3. Verify.", verificationPlan: "Check hit counts.", backoutPlan: "Restore saved config.",
    configurationItemIds: ["ci-firewall-core-01"], noCi: false,
    scheduledStart: new Date(Date.now() - 3600e3).toISOString(), scheduledEnd: new Date(Date.now() + 3 * 3600e3).toISOString(), windowTimezone: "UTC",
    steps: [{ title: "Back up firewall config", action: "backup", expectedOutcome: "backup stored" }],
  });
  ok("change created", chg.ok === true, chg.message ?? "");
  const riskDec = await engA.api("intel.decision.request", { sessionId: op, recordType: "change", recordId: chg.data.id, recordVersion: 1, useCase: "change.risk" });
  ok("change.risk abstains, produces no score", riskDec.ok && riskDec.data.state === "abstained" && JSON.stringify(riskDec.data.result ?? {}).includes("insufficient_data") && riskDec.data.confidence === undefined, JSON.stringify(riskDec.data?.result));

  // --- Datasets: disjoint splits + secret quarantine ---
  const mkDs = (useCase, split) => engA.api("intel.dataset.create", { sessionId: admin, useCase, split, provenance: { source: "step9 verify" } });
  const train = await mkDs("incident.classification", "train");
  const held = await mkDs("incident.classification", "held-out");
  ok("train + held-out datasets created", train.ok && held.ok, `${train.message ?? ""} ${held.message ?? ""}`);
  const row = await engA.api("intel.dataset.addRow", { sessionId: admin, datasetId: train.data.datasetId, recordType: "incident", recordId: a.data.id, label: { category: "network.vpn" } });
  ok("row added to train", row.ok && row.data.rowCount === 1, row.message ?? "");
  const clash = await engA.api("intel.dataset.addRow", { sessionId: admin, datasetId: held.data.datasetId, recordType: "incident", recordId: a.data.id, label: { category: "network.vpn" } });
  ok("same record in held-out refused (disjoint, S-20)", !clash.ok && clash.code === "CONFLICT", clash.code);
  const fresh = await incident(engA.api, op, "Unrelated printer queue jam", "The office printer queue is stuck.", "other");
  const secretRow = await engA.api("intel.dataset.addRow", { sessionId: admin, datasetId: held.data.datasetId, recordType: "incident", recordId: fresh.data.id, label: { category: "network.vpn", note: "api_key = \"sk_live_0123456789abcdef\"" } });
  ok("secret-shaped label refused (VALIDATION_FAILED)", !secretRow.ok && secretRow.code === "VALIDATION_FAILED", secretRow.code);
  const heldAfter = await engA.api("intel.dataset.get", { sessionId: admin, datasetId: held.data.datasetId });
  ok("dataset quarantined as a data incident", heldAfter.ok && heldAfter.data.status === "quarantined", heldAfter.data?.status);
  const unq = await engA.api("intel.dataset.unquarantine", { sessionId: admin, datasetId: held.data.datasetId, reason: "Reviewed: test fixture value, no real secret." });
  ok("admin can unquarantine with a reason", unq.ok && unq.data.status === "active", unq.message ?? "");

  // --- Evaluation harness + model lifecycle ---
  const fixture = [
    ["VPN tunnel drops every hour", "The tunnel drops and re-establishes hourly.", "network.vpn"],
    ["DNS resolution failing for branch users", "Branch users cannot resolve internal names.", "network.dns-dhcp"],
    ["BGP session flapping on edge router", "Routes drop when the session flaps.", "network.routing-switching"],
    ["Wireless clients cannot join SSID", "Laptops fail to associate with the office SSID.", "network.wireless"],
    ["Firewall rule blocking legitimate traffic", "A new rule drops traffic it should allow.", "network.firewall"],
    ["Disk full on backup server", "The backup volume reached 100 percent.", "network.capacity"],
    ["Office plants need watering", "The ferns on the third floor look thirsty.", "other"],
  ];
  for (const [t, d, c] of fixture) {
    const inc = await incident(engA.api, op, t, d, c);
    const r = await engA.api("intel.dataset.addRow", { sessionId: admin, datasetId: held.data.datasetId, recordType: "incident", recordId: inc.data.id, label: { category: c } });
    if (!r.ok) throw new Error(`fixture row failed: ${r.message}`);
  }
  const trainEv = await engA.api("intel.evaluation.run", { sessionId: admin, useCase: "incident.classification", modelId: "rules-classification", version: "1.0.0", datasetId: train.data.datasetId });
  ok("evaluation on a train split is refused", !trainEv.ok && trainEv.code === "VALIDATION_FAILED", trainEv.code);
  const ev = await engA.api("intel.evaluation.run", { sessionId: admin, useCase: "incident.classification", modelId: "rules-classification", version: "1.0.0", datasetId: held.data.datasetId });
  ok("held-out evaluation runs and passes", ev.ok && ev.data.passed === true, JSON.stringify(ev.data?.passed));
  const m = ev.data?.metrics ?? {};
  ok("classification macroF1 ≈ 0.857, abstention 1/7", Math.abs((m.macroF1 ?? 0) - 0.857) < 0.001 && Math.abs((m.abstentionRate ?? 0) - 1 / 7) < 0.001, JSON.stringify({ macroF1: m.macroF1, abstentionRate: m.abstentionRate }));
  ok("baseline is the rules provider itself (margin 0)", ev.data?.baselineMargin === 0 && (ev.data?.notes ?? "").includes("baseline"), ev.data?.notes);
  const model = await engA.api("intel.model.register", { sessionId: admin, modelId: "test-classifier", version: "0.1.0", useCase: "incident.classification", kind: "rule_based", runtime: "rules", owner: "admin", trainingProvenance: { source: "verify" }, limitations: "verify model" });
  ok("model registered as proposed", model.ok && model.data.status === "proposed", model.message ?? "");
  const wrongVer = await engA.api("intel.model.approve", { sessionId: admin2, modelId: "test-classifier", version: "0.1.0", evaluationId: ev.data.evaluationId });
  ok("approve refused without a passed evaluation for this version", !wrongVer.ok && wrongVer.code === "VALIDATION_FAILED", wrongVer.code);
  // A passed evaluation for 0.1.0: re-run the harness naming that version.
  const ev2 = await engA.api("intel.evaluation.run", { sessionId: admin, useCase: "incident.classification", modelId: "test-classifier", version: "0.1.0", datasetId: held.data.datasetId });
  ok("evaluation for the new model version passes", ev2.ok && ev2.data.passed === true, ev2.message ?? "");
  const selfApprove = await engA.api("intel.model.approve", { sessionId: admin, modelId: "test-classifier", version: "0.1.0", evaluationId: ev2.data.evaluationId });
  ok("owner cannot approve own model (separation of duties)", !selfApprove.ok && selfApprove.code === "PERMISSION_DENIED", selfApprove.code);
  const approved = await engA.api("intel.model.approve", { sessionId: admin2, modelId: "test-classifier", version: "0.1.0", evaluationId: ev2.data.evaluationId, conditions: "classification only" });
  ok("second admin approves", approved.ok && approved.data.status === "approved", approved.message ?? "");
  const activated = await engA.api("intel.model.activate", { sessionId: admin, modelId: "test-classifier", version: "0.1.0" });
  ok("activate works; seeded card superseded", activated.ok && activated.data.status === "active", activated.message ?? "");
  const rolled = await engA.api("intel.model.rollback", { sessionId: admin, modelId: "rules-classification", version: "1.0.0", reason: "verify rollback" });
  ok("rollback re-activates the seeded card", rolled.ok && rolled.data.status === "active", rolled.message ?? "");

  // --- Event consumer: suggestion generated idempotently ---
  const x = await incident(engA.api, op, "BGP flapping on edge-01", "BGP sessions on edge-01 flap every few minutes, routes drop.", "network.routing-switching");
  const y = await incident(engA.api, op, "BGP flapping on edge-02", "BGP sessions on edge-02 flap every few minutes, routes drop.", "network.routing-switching");
  const d1 = await engA.api("itsm.outbox.dispatch", { sessionId: admin, limit: 100 });
  ok("outbox dispatch runs", d1.ok === true && (d1.data?.dispatchedCount ?? 0) >= 2, JSON.stringify(d1.data?.dispatchedCount));
  const q1 = await engA.api("intel.decision.list", { sessionId: admin, sourceRecordId: y.data.id, limit: 100 });
  const auto = (q1.data?.decisions ?? []).filter((dd) => dd.triggerEventId && dd.state === "proposed");
  // Step 12: the consumer generates BOTH use cases per new incident
  // (duplicate + classification), one decision per (event, use case).
  const autoDup = auto.find((dd) => dd.useCase === "incident.duplicate_detection");
  const autoCls = auto.find((dd) => dd.useCase === "incident.classification");
  ok("consumer generated duplicate + classification suggestions for the twin (idempotent by event id + use case)", auto.length === 2 && (autoDup?.result?.candidates ?? [])[0]?.recordId === x.data.id && autoCls?.result?.choice === "network.routing-switching", JSON.stringify(auto.map((dd) => dd.decisionId)));
  const d2 = await engA.api("itsm.outbox.dispatch", { sessionId: admin, limit: 100 });
  const q2 = await engA.api("intel.decision.list", { sessionId: admin, sourceRecordId: y.data.id, limit: 100 });
  ok("re-dispatch creates no duplicate suggestion", d2.ok && (q2.data?.decisions ?? []).filter((dd) => dd.triggerEventId).length === 2, JSON.stringify((q2.data?.decisions ?? []).length));

  // --- Permission gating ---
  const opModel = await engA.api("intel.model.register", { sessionId: op, modelId: "nope", version: "1.0.0", useCase: "incident.classification", kind: "rule_based", runtime: "rules", owner: "op1" });
  ok("operator cannot register a model (intel:admin)", !opModel.ok && opModel.code === "PERMISSION_DENIED", opModel.code);
  const roDs = await engA.api("intel.dataset.list", { sessionId: ro });
  ok("read-only cannot list datasets (intel:admin)", !roDs.ok && roDs.code === "PERMISSION_DENIED", roDs.code);
  const roStatus = await engA.api("intel.status", { sessionId: ro });
  ok("read-only can read status", roStatus.ok === true);

  // --- Audit chain still valid after all of this ---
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
const dirB = mkdtempSync(join(tmpdir(), "molecule-step9-e2e-"));
const engB = startEngine(dirB);
let electronProc = null;
try {
  const { admin, op } = await setupUsers(engB.api);
  // Two similar incidents + dispatch so the review queue holds one
  // real proposed decision; one classification decision on demand.
  const a = await incident(engB.api, op, "VPN tunnel drops every hour", "The tunnel drops and re-establishes hourly.", "network.vpn");
  const b = await incident(engB.api, op, "VPN tunnel keeps dropping", "The tunnel drops and reconnects every hour.", "network.vpn");
  const d = await engB.api("itsm.outbox.dispatch", { sessionId: admin, limit: 100 });
  ok("seed: dispatch generated the suggestion", d.ok && (d.data?.dispatchedCount ?? 0) >= 2);
  const q = await engB.api("intel.decision.list", { sessionId: admin, state: "proposed", limit: 100 });
  // Four, not two: the consumer evaluates the record's CURRENT state
  // at dispatch time, and by then both twins exist — so each
  // incident's created-event finds the other as a candidate — and
  // since Step 12 each incident gets BOTH a duplicate and a
  // classification suggestion (2 use cases x 2 twins).
  ok("seed: 4 proposed decisions in the queue (duplicate + classification per twin)", (q.data?.decisions ?? []).length === 4, JSON.stringify((q.data?.decisions ?? []).map((x) => x.decisionId)));
  const cls = await engB.api("intel.decision.request", { sessionId: op, recordType: "incident", recordId: a.data.id, recordVersion: 1, useCase: "incident.classification" });
  ok("seed: classification decision proposed", cls.ok && cls.data.state === "proposed", cls.message ?? "");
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
    console.log(`  screenshot: docs/screenshots/step9/${name}`);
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
  ok("providers table shows rules + stubs", await evalJs("document.body.innerText.includes('laya-onnx') && document.body.innerText.includes('Not configured')"));
  ok("review queue shows the seeded decision", await evalJs("document.body.innerText.includes('VPN tunnel') || document.body.innerText.includes('incident.duplicate_detection')"));
  await shot("01-intelligence-overview-1440.png");

  // Open the review dialog for a DUPLICATE decision. The queue order
  // is not deterministic for same-second seeds (decision_list orders
  // by requested_at DESC, id DESC, and requested_at is second
  // precision), so pick the duplicate row by its use case instead of
  // taking the first Review button.
  const reviewOpened = await evalJs(`(() => {
    const rows = [...document.querySelectorAll("tr")];
    const row = rows.find((tr) =>
      tr.textContent.includes("incident.duplicate_detection") &&
      [...tr.querySelectorAll("button")].some((b) => b.textContent.trim() === "Review"));
    if (!row) return "no duplicate row with a Review button";
    const btn = [...row.querySelectorAll("button")].find((b) => b.textContent.trim() === "Review");
    btn.click();
    return "opened";
  })()`);
  await sleep(1500);
  ok("review dialog opened", reviewOpened === "opened", String(reviewOpened));
  ok("review dialog shows candidates + feedback form", await evalJs("document.body.innerText.includes('Similar incidents') && document.body.innerText.includes('Your review')"));
  await shot("02-review-dialog-1440.png");
  await evalJs(`(() => {
    const btns = [...document.querySelectorAll("button")].filter((b) => b.textContent.trim() === "Close");
    if (btns.length) btns[btns.length - 1].click();
    return "closed";
  })()`);
  await sleep(1000);

  // Scroll to the model registry (admin section) and screenshot it.
  await evalJs(`(() => {
    const h = [...document.querySelectorAll("h2")].find((e) => e.textContent.includes("Model registry"));
    if (h) h.scrollIntoView({ block: "start" });
    return h ? "scrolled" : "no model registry card";
  })()`);
  await sleep(800);
  ok("model registry visible", await evalJs("document.body.innerText.includes('rules-classification')"));
  await shot("03-model-registry-1440.png");

  // Scroll to the request-a-suggestion card.
  await evalJs(`(() => {
    const h = [...document.querySelectorAll("h2")].find((e) => e.textContent.includes("Request a suggestion"));
    if (h) h.scrollIntoView({ block: "start" });
    return h ? "scrolled" : "no request card";
  })()`);
  await sleep(800);
  await shot("04-request-suggestion-1440.png");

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
console.log(`Step 9 verification done — total failures: ${failures}`);
process.exit(failures > 0 ? 1 : 0);
