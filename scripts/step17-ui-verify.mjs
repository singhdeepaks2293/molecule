/**
 * Step 17 Checks UI render check (scripts/step17-ui-verify.mjs).
 *
 * UI-only: two modes, both headless Electron under Xvfb + CDP
 * (same shape as scripts/step16-relay-ui-verify.mjs).
 *
 * Part A — real engine (normal build): seeds a throwaway engine
 * data dir (first admin), probes every Step 17 method over the
 * stdio JSON-RPC surface as Admin, then as Approver. A method
 * counts as IMPLEMENTED when the engine answers it — ok, or a
 * domain refusal (PERMISSION_DENIED / VALIDATION_FAILED /
 * NOT_FOUND / …). It counts as NOT IMPLEMENTED only when the
 * engine answers "unknown method" (JSON-RPC -32601, or an
 * ApiResult code naming an unknown method). The script exits
 * non-zero while any method is not implemented, and names
 * exactly which ones, so the UI worker and the engine worker
 * can see the gap without guessing. The Approver permission
 * assertions run only for methods that are implemented.
 *
 * Part B — design preview (VITE_DESIGN_PREVIEW=1 build): no
 * login is needed (preview auto-enters the shell) and the
 * renderer returns the honest preview defaults, so the full
 * pages render: the Checks page (packs list empty, Runs and
 * Coverage tabs, the TextFSM-templates link), the pack editor
 * (Form / YAML tabs, test-before-publish section), and the
 * TextFSM templates page (list empty, three-pane editor
 * affordances). Part B rebuilds the normal build at the end so
 * dist/ is left as it was.
 *
 * What it does NOT prove: the checks.* / textfsm.* methods
 * themselves (engine worker's scope), the Relay worker parse
 * path, the Docker image build (no Docker in the sandbox), or
 * any live-device behaviour.
 *
 * Usage: npm run build && node scripts/step17-ui-verify.mjs
 * Exits 0 only when every check passes. No real tenants, no real
 * credentials, no network beyond loopback. All temp dirs are
 * removed on exit; no stray processes are left running.
 */
import { spawn, execSync } from "node:child_process";
import { mkdtempSync, rmSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import readline from "node:readline";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const ENGINE = join(ROOT, "dist/engine/molecule-engine");
const SCREEN_DIR = join(ROOT, "docs/screenshots/step17");
const PASSWORD = "CheckPass123!Step17";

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
    if (res.error) return { ok: false, rpcError: true, code: String(res.error.code), message: res.error.message };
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

/** A method is "not implemented" only when the engine says the
 *  method itself is unknown. Any other answer — ok, or a domain
 *  refusal (validation, permission, not-found) — proves the
 *  method exists in the engine's dispatch table. */
function isUnknownMethod(res) {
  if (res.rpcError) {
    return res.code === "-32601" || /unknown method/i.test(res.message ?? "");
  }
  return (
    res.code !== undefined &&
    ["UNKNOWN_METHOD", "METHOD_NOT_FOUND", "UNKNOWN"].includes(res.code) &&
    /unknown method/i.test(res.message ?? "")
  );
}

// ---------------------------------------------------------------------------
// CDP driver (same shape as scripts/step16-relay-ui-verify.mjs)
// ---------------------------------------------------------------------------
async function launchElectron(dataDir) {
  const electronBin = join(ROOT, "node_modules/.bin/electron");
  const proc = spawn("xvfb-run", ["-a", electronBin, ".", "--remote-debugging-port=9222", "--no-sandbox"], {
    cwd: ROOT,
    detached: true,
    env: { ...process.env, MOLECULE_DATA_DIR: dataDir, ELECTRON_DISABLE_SECURITY_WARNINGS: "1" },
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
    console.log(`  screenshot: docs/screenshots/step17/${name}`);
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

// ---------------------------------------------------------------------------
// Part A — real engine: probe the Step 17 method contract
// ---------------------------------------------------------------------------
const STEP17_METHODS = [
  // checks.pack.*
  ["checks.pack.create", { name: "step17-probe-pack", changeType: "vlan_add", platform: "ios-xe", parameters: [], pre: [], post: [] }],
  ["checks.pack.get", { packId: "step17-probe-pack" }],
  ["checks.pack.list", {}],
  ["checks.pack.update", { packId: "step17-probe-pack", version: 1, parameters: [], pre: [], post: [] }],
  ["checks.pack.publish", { packId: "step17-probe-pack", version: 1 }],
  ["checks.pack.retire", { packId: "step17-probe-pack", version: 1 }],
  ["checks.pack.test", { packId: "step17-probe-pack", version: 1, targetCiId: "ci-lab-drones-1", parameters: {} }],
  // checks.precheck.run / checks.run.*
  ["checks.precheck.run", { packId: "step17-probe-pack", packVersion: 1, targetCiId: "ci-lab-drones-1" }],
  ["checks.run.get", { runId: "run-step17-probe" }],
  ["checks.run.list", {}],
  // textfsm.template.*
  ["textfsm.template.create", { name: "step17-probe-template", platform: "ios-xe", command: "show vlan brief", scope: "global", body: "Value VLAN_ID (\\d+)\n\nStart\n  ^${VLAN_ID} -> Record\n" }],
  ["textfsm.template.get", { templateId: "step17-probe-template" }],
  ["textfsm.template.list", {}],
  ["textfsm.template.update", { templateId: "step17-probe-template", version: 1, body: "Value VLAN_ID (\\d+)\n\nStart\n  ^${VLAN_ID} -> Record\n" }],
  ["textfsm.template.publish", { templateId: "step17-probe-template", version: 1 }],
  ["textfsm.template.retire", { templateId: "step17-probe-template", version: 1 }],
  ["textfsm.template.validate", { body: "Value VLAN_ID (\\d+)\n\nStart\n  ^${VLAN_ID} -> Record\n", platform: "ios-xe", command: "show vlan brief" }],
  ["textfsm.template.testParse", { platform: "ios-xe", command: "show vlan brief", output: "1 default active\n" }],
  ["textfsm.coverage", { platform: "ios-xe" }],
];

mkdirSync(SCREEN_DIR, { recursive: true });
console.log("Part A — real engine (Step 17 method probe)");
const dirA = mkdtempSync(join(tmpdir(), "molecule-step17-ui-a-"));
const engA = startEngine(dirA);
const notImplemented = [];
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

  for (const [method, params] of STEP17_METHODS) {
    const res = await engA.api(method, { sessionId: adminSession, ...params });
    if (isUnknownMethod(res)) {
      notImplemented.push(method);
      ok(`engine implements ${method}`, false, `unknown method — ${res.message ?? res.code ?? ""}`);
    } else {
      ok(`engine implements ${method}`, true, res.ok ? "ok" : `${res.code ?? ""}: ${res.message ?? ""}`);
    }
  }

  // Shape checks, only where the engine answered ok.
  const packList = await engA.api("checks.pack.list", { sessionId: adminSession });
  if (packList.ok) {
    ok("checks.pack.list returns an array", Array.isArray(packList.data), JSON.stringify(packList.data)?.slice(0, 120) ?? "");
  }
  const tplList = await engA.api("textfsm.template.list", { sessionId: adminSession });
  if (tplList.ok) {
    ok("textfsm.template.list returns an array", Array.isArray(tplList.data), "");
  }
  const coverage = await engA.api("textfsm.coverage", { sessionId: adminSession, platform: "ios-xe" });
  if (coverage.ok) {
    ok("textfsm.coverage returns commands", Array.isArray(coverage.data?.commands), "");
  }
  const validate = await engA.api("textfsm.template.validate", {
    sessionId: adminSession,
    body: "Value VLAN_ID (\\d+)\n\nStart\n  ^${VLAN_ID} -> Record\n",
    platform: "ios-xe",
    command: "show vlan brief",
  });
  if (validate.ok) {
    ok(
      "textfsm.template.validate returns valid/errors/values",
      typeof validate.data?.valid === "boolean" && Array.isArray(validate.data?.errors) && Array.isArray(validate.data?.values),
      JSON.stringify(validate.data),
    );
  }

  // Approver holds no checks permission (design §10): engine
  // enforcement first — only asserted when the methods exist.
  if (!notImplemented.includes("checks.pack.list")) {
    const apprCreate = await engA.api("users.create", { sessionId: adminSession, username: "check-appr", password: PASSWORD, displayName: "check-appr", roles: ["Approver"] });
    ok("seed: approver user created", apprCreate.ok, apprCreate.message ?? "");
    const apprLogin = await engA.api("auth.login", { username: "check-appr", password: PASSWORD });
    ok("seed: approver login works", apprLogin.ok, apprLogin.message ?? "");
    const apprList = await engA.api("checks.pack.list", { sessionId: apprLogin.data.sessionId });
    ok("Approver checks.pack.list refused PERMISSION_DENIED", !apprList.ok && apprList.code === "PERMISSION_DENIED", apprList.code ?? "");
  } else {
    console.log("  (skipping Approver permission probe — checks.pack.list not implemented)");
  }
  await engA.stop();
} finally {
  await engA.stop();
  rmSync(dirA, { recursive: true, force: true });
}
console.log(`Part A done — failures so far: ${failures}`);
if (notImplemented.length > 0) {
  console.log(`  NOT IMPLEMENTED in the engine (${notImplemented.length}): ${notImplemented.join(", ")}`);
  console.log("  The UI is written against these method names (Step 17 brief contract); Part B still runs.");
}

// ---------------------------------------------------------------------------
// Part B — design preview (full page render from preview defaults)
// ---------------------------------------------------------------------------
console.log("Part B — design preview (full page render)");
console.log("  rebuilding with VITE_DESIGN_PREVIEW=1 …");
execSync("npm run build", { cwd: ROOT, env: { ...process.env, VITE_DESIGN_PREVIEW: "1" }, stdio: "ignore" });
const dirB = mkdtempSync(join(tmpdir(), "molecule-step17-ui-b-"));
let drvB = null;
try {
  drvB = await launchElectron(dirB);
  // Preview starts at #/first-admin and auto-enters the shell only
  // on a shell route — navigate straight to the Checks route; no
  // login form exists.
  await drvB.evalJs("window.location.hash = '#/app/checks'");
  await sleep(2500);
  ok("preview shell reached (no login)", await drvB.evalJs("window.location.hash.startsWith('#/app/')"));
  ok("preview nav has Checks entry", await drvB.textHas("Checks"));
  ok("Checks page rendered", await drvB.textHas("Check packs"));
  ok("packs tab rendered", await drvB.textHas("Check packs"));
  ok("runs tab rendered", await drvB.textHas("Runs"));
  ok("coverage tab rendered", await drvB.textHas("Coverage"));
  ok("packs empty, honestly", await drvB.textHas("No check packs"));
  ok("no fake pack rows rendered", !(await drvB.textHas("password-encryption")));
  ok("TextFSM templates link present", await drvB.textHas("TextFSM templates"));
  await drvB.shot("01-checks-page-1440.png");

  // Coverage tab: honest empty state, gap wording present.
  await drvB.evalJs(`[...document.querySelectorAll('[role="tab"]')].find(b => b.textContent.trim() === 'Coverage')?.click()`);
  await sleep(2000);
  ok("coverage tab renders", await drvB.textHas("TextFSM coverage"));
  ok("coverage gap wording present", await drvB.textHas("no template"));
  await drvB.shot("02-checks-coverage-1440.png");

  // Pack editor: New check pack opens the dual editor.
  await drvB.evalJs("window.location.hash = '#/app/checks'");
  await sleep(1500);
  await drvB.evalJs(`[...document.querySelectorAll('button')].find(b => b.textContent.trim() === 'New check pack')?.click()`);
  await sleep(1500);
  ok("pack editor rendered", await drvB.textHas("New check pack"));
  ok("editor has Form tab", await drvB.textHas("Form"));
  ok("editor has YAML tab", await drvB.textHas("YAML"));
  ok("editor shows test-before-publish", await drvB.textHas("Test before publish"));
  ok("editor states publish is versioned, not Git", await drvB.textHas("no Git file"));
  await drvB.shot("03-check-pack-editor-1440.png");

  // TextFSM templates page.
  await drvB.evalJs("window.location.hash = '#/app/textfsm-templates'");
  await sleep(2500);
  ok("TextFSM templates page rendered", await drvB.textHas("TextFSM templates"));
  ok("templates empty, honestly", await drvB.textHas("No TextFSM templates"));
  ok("no fake template rows rendered", !(await drvB.textHas("show vlan brief")));
  ok("new template offered", await drvB.textHas("New template"));
  ok("resolution order stated", await drvB.textHas("device override"));
  await drvB.shot("04-textfsm-templates-1440.png");

  // New template dialog: three-pane editor affordances are in
  // the detail dialog; the create dialog carries the secret
  // denylist note and scope picker.
  await drvB.evalJs(`[...document.querySelectorAll('button')].find(b => b.textContent.trim() === 'New template')?.click()`);
  await sleep(1500);
  ok("new template dialog rendered", await drvB.textHas("New TextFSM template"));
  ok("scope picker present", await drvB.textHas("Scope"));
  ok("secret denylist note present", await drvB.textHas("password, secret, key"));
} finally {
  if (drvB) drvB.stop();
  rmSync(dirB, { recursive: true, force: true });
  // Leave dist/ as the normal build, not the preview build.
  console.log("  rebuilding normal build …");
  execSync("npm run build", { cwd: ROOT, stdio: "ignore" });
}
console.log(`\nStep 17 Checks UI render check — ${passes} passed, ${failures} failed.`);
if (notImplemented.length > 0) {
  console.log(`Engine gap: ${notImplemented.length} Step 17 method(s) not implemented: ${notImplemented.join(", ")}`);
}
if (failures > 0) process.exit(1);
