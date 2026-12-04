/**
 * Step 16 Relay UI render check (scripts/step16-relay-ui-verify.mjs).
 *
 * UI-only: two modes, both headless Electron under Xvfb + CDP.
 *
 * Part A — real engine (normal build): seeds a throwaway engine
 * data dir (first admin), launches the BUILT Electron app, signs in
 * via CDP, opens /app/relay. The engine now implements `relay.*`
 * (Step 16) and mints the `relay:read` grant for Admin, so the page
 * must render the real Relay page for Admin — the health card, not
 * the permission gate and not fake rows. The stdio call proves the
 * same at the engine level. The permission gate is still covered:
 * an Approver (no relay permission at all) gets PERMISSION_DENIED
 * from `relay.health` over stdio AND sees the honest "No relay
 * permission" state in a second browser launch. Issue #16: the
 * Part A engine runs the fake worker in reject mode, seeds one lab
 * target, and submits a job the worker rejects at the envelope —
 * the UI must render the safe rejection reason in the job detail
 * (message, stage, check id, code, "rejected before target
 * execution", no raw envelope/credential/worker text) and the
 * "rejected" state filter must return that job (and hide it under
 * "completed").
 *
 * Part B — design preview (VITE_DESIGN_PREVIEW=1 build): no login
 * is needed (preview auto-enters the shell) and the renderer
 * returns the honest preview defaults, so the full page renders:
 * the runtime-not-installed health card, empty lists, the
 * read-only submit form, and the not-implemented states. Part B
 * rebuilds the normal build at the end so dist/ is left as it was.
 *
 * What it does NOT prove: the relay.* methods themselves (engine
 * worker's scope), the Docker image build (no Docker in the
 * sandbox), or any live-device behaviour.
 *
 * Usage: npm run build && node scripts/step16-relay-ui-verify.mjs
 * Exits 0 only when every check passes. No real tenants, no real
 * credentials, no network beyond loopback. All temp dirs are removed
 * on exit; no stray processes are left running.
 */
import { spawn, execSync } from "node:child_process";
import { mkdtempSync, rmSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import readline from "node:readline";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const ENGINE = join(ROOT, "dist/engine/molecule-engine");
const SCREEN_DIR = join(ROOT, "docs/screenshots/step16");
const PASSWORD = "CheckPass123!Step16";

let failures = 0;
let passes = 0;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const ok = (name, cond, detail = "") => {
  console.log(`  [${cond ? "PASS" : "FAIL"}] ${name}${detail ? ` — ${detail}` : ""}`);
  if (cond) passes += 1;
  else failures += 1;
};

// ---------------------------------------------------------------------------
// Engine stdio client (same shape as scripts/step12-verify.mjs)
// ---------------------------------------------------------------------------
function startEngine(dataDir, extraEnv = {}) {
  const proc = spawn(ENGINE, [], {
    env: { ...process.env, MOLECULE_DATA_DIR: dataDir, ...extraEnv },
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
  return { api, stop };
}

// ---------------------------------------------------------------------------
// CDP driver (same shape as scripts/step12-verify.mjs Part B)
// ---------------------------------------------------------------------------
async function launchElectron(dataDir, extraEnv = {}) {
  const electronBin = join(ROOT, "node_modules/.bin/electron");
  const proc = spawn("xvfb-run", ["-a", electronBin, ".", "--remote-debugging-port=9222", "--no-sandbox"], {
    cwd: ROOT,
    detached: true,
    env: { ...process.env, MOLECULE_DATA_DIR: dataDir, ELECTRON_DISABLE_SECURITY_WARNINGS: "1", ...extraEnv },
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
    console.log(`  screenshot: docs/screenshots/step16/${name}`);
  };
  const textHas = async (needle) => evalJs(`document.body.innerText.includes(${JSON.stringify(needle)})`);
  await cdp("Page.enable");
  await cdp("Runtime.enable");
  await cdp("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  await sleep(2000);
  const stop = () => {
    try { ws.close(); } catch { /* already closed */ }
    try { process.kill(-proc.pid, "SIGTERM"); } catch { /* already gone */ }
  };
  return { evalJs, shot, textHas, stop };
}

async function loginViaCdp(drv, username = "check-admin") {
  const filled = await drv.evalJs(`(() => {
    const set = (el, v) => {
      const proto = el.tagName === "TEXTAREA" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
      Object.getOwnPropertyDescriptor(proto, "value").set.call(el, v);
      el.dispatchEvent(new Event("input", { bubbles: true }));
    };
    const u = document.querySelector('input[autocomplete="username"]');
    const p = document.querySelector('input[autocomplete="current-password"]');
    if (!u || !p) return "login form not found";
    set(u, ${JSON.stringify(username)}); set(p, ${JSON.stringify(PASSWORD)});
    document.querySelector('button[type="submit"]').click();
    return "submitted";
  })()`);
  ok("CDP login submitted", filled === "submitted", String(filled));
  let hash = "";
  for (let i = 0; i < 30; i++) {
    await sleep(1000);
    hash = await drv.evalJs("window.location.hash");
    if (hash.startsWith("#/app/overview")) break;
  }
  ok("signed in, shell reached", hash.startsWith("#/app/overview"), hash);
}

// ---------------------------------------------------------------------------
// Part A — real engine, normal build
// ---------------------------------------------------------------------------
mkdirSync(SCREEN_DIR, { recursive: true });
console.log("Part A — real engine (normal build)");
const dirA = mkdtempSync(join(tmpdir(), "molecule-step16-relay-ui-a-"));
// Issue #16: the Part A engine runs the fake worker in reject
// mode, so a submitted job is rejected at the envelope and the
// UI can be checked against a live rejected job.
const REJECT_ENV = {
  MOLECULE_RELAY_WORKER: join(ROOT, "rust/tests/fake_relay_worker.py"),
  MOLECULE_RELAY_PYTHON: "/usr/bin/python3",
  FAKE_WORKER_REJECT: "unsupported-capability",
};
const engA = startEngine(dirA, REJECT_ENV);
let rejectedJobId = "";
let drvA = null;
try {
  const setup = await engA.api("auth.setupFirstAdmin", {
    username: "check-admin",
    password: PASSWORD,
    displayName: "Check Admin",
  });
  ok("seed: first admin created", setup.ok, setup.message ?? "");
  if (!setup.ok) throw new Error("first admin setup failed");
  const login = await engA.api("auth.login", { username: "check-admin", password: PASSWORD });
  ok("seed: admin login works", login.ok, login.message ?? "");
  const adminSession = login.data.sessionId;
  // The engine implements relay.* now (Step 16) and Admin holds
  // relay:read — relay.health succeeds at the engine level.
  const health = await engA.api("relay.health", { sessionId: adminSession });
  ok("baseline: engine answers relay.health (Step 16 implemented)", health.ok, health.message ?? "");
  ok("baseline: Admin holds relay:read", health.ok && health.data?.runtime?.state !== undefined, JSON.stringify(health.data?.runtime ?? health.message));
  // Approver holds no relay permission: engine enforcement first.
  const apprCreate = await engA.api("users.create", { sessionId: adminSession, username: "check-appr", password: PASSWORD, displayName: "check-appr", roles: ["Approver"] });
  ok("seed: approver user created", apprCreate.ok, apprCreate.message ?? "");
  const apprLogin = await engA.api("auth.login", { username: "check-appr", password: PASSWORD });
  ok("seed: approver login works", apprLogin.ok, apprLogin.message ?? "");
  const apprHealth = await engA.api("relay.health", { sessionId: apprLogin.data.sessionId });
  ok("Approver relay.health refused PERMISSION_DENIED", !apprHealth.ok && apprHealth.code === "PERMISSION_DENIED", apprHealth.code ?? "");
  // Issue #16: seed one lab target and submit a job the fake
  // worker rejects at the envelope (unsupported-capability) —
  // the job closes failed with CAPABILITY_NOT_SUPPORTED and a
  // job-level rejection object; the UI must render the safe
  // reason for it (checked in the browser below).
  const ci = await engA.api("itsm.cmdb.createCi", { sessionId: adminSession, ciClass: "switch", name: "ui-rej-switch", ownerId: "check-admin", attributes: { managementIp: "10.0.99.91" } });
  ok("seed: lab CI created", ci.ok, ci.message ?? "");
  const ciId = ci.data.id;
  const grp = await engA.api("relay.group.create", { sessionId: adminSession, name: "lab-ui-rej", rolloutStage: "canary", labOnly: true });
  ok("seed: lab group created", grp.ok, grp.message ?? "");
  const groupId = grp.data.id;
  const member = await engA.api("relay.group.addMember", { sessionId: adminSession, groupId, ciId });
  ok("seed: CI added to group", member.ok, member.message ?? "");
  const ep = await engA.api("relay.endpoint.create", { sessionId: adminSession, ciId, kind: "ssh", address: "10.0.99.91", port: 22, transport: "ssh", isPrimary: true });
  ok("seed: endpoint created", ep.ok, ep.message ?? "");
  const facts = await engA.api("relay.device.setPlatformFacts", { sessionId: adminSession, ciId, platform: "ios-xe", platformVersion: "17.9.1", model: "PRE-SET-MODEL", serial: "PRE-SET-SERIAL", source: "manual", confidence: "unverified" });
  ok("seed: platform facts set", facts.ok, facts.message ?? "");
  const cred = await engA.api("relay.device.setCredential", { sessionId: adminSession, ciId, endpointId: ep.data.id, kind: "password", privilege: "read-only", username: "labuser", value: "lab-secret-password" });
  ok("seed: credential set", cred.ok, cred.message ?? "");
  const hk = await engA.api("relay.hostkey.trust", { sessionId: adminSession, host: "10.0.99.91", fingerprint: "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", endpointId: ep.data.id });
  ok("seed: host key trusted", hk.ok, hk.message ?? "");
  const rejJob = await engA.api("relay.job.submit", { sessionId: adminSession, capability: "inventory.collect", targetCiId: ciId, groupId, idempotencyKey: "ui-rej-1" });
  ok("seed: rejected job submitted and closed", rejJob.ok && rejJob.data?.state === "closed", rejJob.message ?? JSON.stringify(rejJob.data ?? {}));
  ok("engine: rejected job carries CAPABILITY_NOT_SUPPORTED", rejJob.data?.failureCode === "CAPABILITY_NOT_SUPPORTED", String(rejJob.data?.failureCode ?? ""));
  ok("engine: rejected job carries the rejection object", rejJob.data?.rejection?.reasonKey === "unsupported-capability" && rejJob.data?.rejection?.checkId === "envelope_check_5", JSON.stringify(rejJob.data?.rejection ?? {}));
  rejectedJobId = rejJob.data?.jobId ?? "";
  await engA.stop();

  drvA = await launchElectron(dirA);
  await loginViaCdp(drvA);
  await drvA.evalJs("window.location.hash = '#/app/relay'");
  await sleep(2500);
  ok("Relay route mounts", await drvA.textHas("Relay"));
  // Admin holds relay:read, so the real page renders — the health
  // card, not the permission gate, and no fake rows.
  ok("health card renders for Admin", await drvA.textHas("Relay health"));
  ok("no permission gate for Admin", !(await drvA.textHas("No relay permission")));
  ok("no fake job rows", !(await drvA.textHas("Relay job RLY-")));
  await drvA.shot("01-relay-page-1440.png");
  // Issue #16 (§9.6): the live rejected job renders the safe
  // reason — engine-composed message, stage, check id, code —
  // with no raw envelope, credential, or worker text, and the
  // "rejected" filter returns it (and only it).
  ok("rejected job row listed", await drvA.textHas(rejectedJobId));
  const clicked = await drvA.evalJs(`(() => {
    const btns = [...document.querySelectorAll("button.link-button")];
    const b = btns.find((x) => x.textContent.includes(${JSON.stringify(rejectedJobId)}));
    if (!b) return "job button not found";
    b.click();
    return "clicked";
  })()`);
  ok("rejected job row opens the detail dialog", clicked === "clicked", String(clicked));
  await sleep(1500);
  ok("job detail dialog opens", await drvA.textHas(`Relay job — ${rejectedJobId}`));
  ok("detail shows the safe rejection message", await drvA.textHas("The worker does not support this capability on IOS-XE."));
  ok("detail says rejected before target execution", await drvA.textHas("rejected before target execution"));
  ok("detail shows the rejection stage", await drvA.textHas("envelope_validation"));
  ok("detail shows the envelope check id", await drvA.textHas("envelope_check_5"));
  ok("detail shows the failure code", await drvA.textHas("CAPABILITY_NOT_SUPPORTED"));
  ok("detail shows the rejected target row", await drvA.textHas("Rejected"));
  ok("detail shows no raw envelope text", !(await drvA.textHas("dispatchId")));
  ok("detail shows no credential text", !(await drvA.textHas("lab-secret-password")));
  ok("detail shows no worker exception text", !(await drvA.textHas("FAKE-WORKER")) && !(await drvA.textHas("Traceback")));
  // Close the dialog (Esc), then exercise the "rejected" filter.
  await drvA.evalJs(`document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
  await sleep(800);
  ok("detail dialog closed", !(await drvA.textHas(`Relay job — ${rejectedJobId}`)));
  const setFilter = async (value) => drvA.evalJs(`(() => {
    const sel = document.querySelector("#relay-job-state-filter");
    if (!sel) return "filter not found";
    Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(sel, ${JSON.stringify(value)});
    sel.dispatchEvent(new Event("change", { bubbles: true }));
    return "set";
  })()`);
  ok("state filter set to rejected", (await setFilter("rejected")) === "set");
  await sleep(800);
  ok('"rejected" filter returns the rejected job', await drvA.textHas(rejectedJobId));
  ok("state filter set to completed", (await setFilter("completed")) === "set");
  await sleep(800);
  ok('"completed" filter hides the rejected job', !(await drvA.textHas(rejectedJobId)));
  drvA.stop();
  drvA = null;
  await sleep(2000);

  // Second launch, same data dir, as Approver: the honest gate.
  drvA = await launchElectron(dirA);
  await loginViaCdp(drvA, "check-appr");
  await drvA.evalJs("window.location.hash = '#/app/relay'");
  await sleep(2500);
  ok("Relay route mounts for Approver", await drvA.textHas("Relay"));
  ok("honest no-permission state for Approver", await drvA.textHas("No relay permission"));
  ok("permission state names relay:read", await drvA.textHas("relay:read"));
  ok("no health card behind the gate", !(await drvA.textHas("Relay health")));
  ok("no fake job rows behind the gate", !(await drvA.textHas("Relay job RLY-")));
  await drvA.shot("01-relay-no-permission-1440.png");
} finally {
  if (drvA) drvA.stop();
  await engA.stop();
  rmSync(dirA, { recursive: true, force: true });
}
console.log(`Part A done — failures so far: ${failures}`);
if (failures > 0) process.exit(1);

// ---------------------------------------------------------------------------
// Part B — design preview (full page render from preview defaults)
// ---------------------------------------------------------------------------
console.log("Part B — design preview (full page render)");
console.log("  rebuilding with VITE_DESIGN_PREVIEW=1 …");
execSync("npm run build", { cwd: ROOT, env: { ...process.env, VITE_DESIGN_PREVIEW: "1" }, stdio: "ignore" });
const dirB = mkdtempSync(join(tmpdir(), "molecule-step16-relay-ui-b-"));
let drvB = null;
try {
  drvB = await launchElectron(dirB);
  // Preview starts at #/first-admin and auto-enters the shell only
  // on a shell route (canEnterShell is true in preview) — navigate
  // straight to the Relay route; no login form exists.
  await drvB.evalJs("window.location.hash = '#/app/relay'");
  await sleep(2500);
  ok("preview shell reached (no login)", await drvB.evalJs("window.location.hash.startsWith('#/app/')"));
  ok("preview nav has Relay entry", await drvB.textHas("Relay"));
  ok("Relay page rendered", await drvB.textHas("Relay health"));
  ok("groups section rendered", await drvB.textHas("Relay groups"));
  ok("nodes section rendered", await drvB.textHas("Relay nodes"));
  ok("jobs section rendered", await drvB.textHas("Relay jobs"));
  ok("submit form rendered (read-only jobs)", await drvB.textHas("Submit a read-only job"));
  ok("evidence section rendered", await drvB.textHas("Evidence"));
  ok("host keys section rendered", await drvB.textHas("Trusted host keys"));
  ok("not-in-Step-16 section rendered", await drvB.textHas("Not in Step 16"));

  // Honest preview defaults: runtime not installed (no engine in
  // preview), every list empty — never a fake green, never fake rows.
  ok("health honestly reports runtime not installed", await drvB.textHas("Relay runtime not installed"));
  ok("no fake green runtime state", !(await drvB.textHas("Bundled — interpreter present")));
  ok("groups empty, honestly", await drvB.textHas("No relay groups"));
  ok("nodes empty, honestly", await drvB.textHas("No relay nodes"));
  ok("jobs empty, honestly", await drvB.textHas("No relay jobs"));
  ok("evidence empty, honestly", await drvB.textHas("No evidence"));
  ok("host keys empty, honestly", await drvB.textHas("No trusted host keys"));
  ok("no fake job rows rendered", !(await drvB.textHas("Relay job RLY-")));

  // Read-only capabilities offered; write capabilities shown as
  // honestly not-implemented, never submittable.
  const capOptions = await drvB.evalJs(
    "[...document.querySelectorAll('#relay-submit-capability option')].map(o => o.value).join(',')",
  );
  ok(
    "read-only capabilities offered (compareBaseline is a method, not a job)",
    capOptions === "inventory.collect,config.fetch,config.backup",
    String(capOptions),
  );
  ok("write capabilities listed as not implemented", await drvB.textHas("config.apply") && await drvB.textHas("Not implemented"));
  ok("remote Relay listed as not in Step 16", await drvB.textHas("Remote Relay"));
  ok("host-key trust offered, rotation disabled", await drvB.textHas("Trust host key") && await drvB.textHas("Rotate host key"));

  await drvB.shot("02-relay-page-1440.png");
} finally {
  if (drvB) drvB.stop();
  rmSync(dirB, { recursive: true, force: true });
  // Leave dist/ as the normal build, not the preview build.
  console.log("  rebuilding normal build …");
  execSync("npm run build", { cwd: ROOT, stdio: "ignore" });
}
console.log(`\nStep 16 Relay UI render check — ${passes} passed, ${failures} failed.`);
if (failures > 0) process.exit(1);
