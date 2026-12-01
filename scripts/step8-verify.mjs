/**
 * Step 8 verification driver (scripts/step8-verify.mjs).
 *
 * Part A — engine checklist against the BUILT binary
 * (dist/engine/molecule-engine) over stdio JSON-RPC with a fresh
 * throwaway data dir and one in-process loopback stub HTTP server
 * (127.0.0.1 only) that mimics all seven platform adapters' auth,
 * list envelopes, and record shapes from their dossiers. Covers, per
 * adapter (D-12 order; SMAX gated): profile + default incident
 * mapping readable and valid (S-01/S-03), instance create guards
 * (below-floor version refused, unsupported auth method refused),
 * connection test success / auth-failure / SolarWinds 406 ->
 * version_unsupported, capability discovery promoting incidents.read
 * to supported_verified, poller (untrusted held, trusted mirror
 * import, read-only mirror), and the SMAX gate. Migration fresh->v10
 * is covered by the Rust migration tests (cargo test --release),
 * not here.
 *
 * Part B — headless Electron (Xvfb + CDP): seeds a second throwaway
 * data dir through the engine (admin + a trusted ServiceNow instance
 * with one imported mirror + an untrusted Jira instance with one held
 * review), launches the built app against it, signs in via CDP, opens
 * /app/integrations, and screenshots the instances tab, adapter
 * registry, an open adapter profile, instance detail, and review
 * queue into docs/screenshots/step8/.
 *
 * Usage: node scripts/step8-verify.mjs [--engine-only]
 * Exits 0 only when every check passes. No real tenants, no real
 * credentials, no network beyond loopback. All temp dirs are removed
 * on exit; no stray processes are left running.
 */
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtempSync, rmSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import readline from "node:readline";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const ENGINE = join(ROOT, "dist/engine/molecule-engine");
const SCREEN_DIR = join(ROOT, "docs/screenshots/step8");
const ENGINE_ONLY = process.argv.includes("--engine-only");
const PASSWORD = "CheckPass123!Step8";

let failures = 0;
const ok = (name, cond, detail = "") => {
  console.log(`  [${cond ? "PASS" : "FAIL"}] ${name}${detail ? ` — ${detail}` : ""}`);
  if (!cond) failures += 1;
};

// ---------------------------------------------------------------------------
// Loopback stub (mirrors rust/tests/itsm_step8_tests.rs Stub)
// ---------------------------------------------------------------------------
const stubState = { force401: false, force406Solarwinds: false };

const records = {
  servicenow: { sys_id: "SN-1", number: "INC0000001", short_description: "Core switch down", description: "The core switch stopped responding.", priority: "1", state: "1", category: "network.device-down", sys_created_on: "2026-12-01T00:00:00Z", sys_updated_on: "2026-12-01T00:00:00Z" },
  helix: { "Request ID": "HELIX-1", "Incident Number": "INC1001", Description: "Core switch down", Impact: "1-Extensive/Widespread", Status: "New", "Last Modified Date": "2026-12-01T00:00:00Z" },
  jira: { issueKey: "HELPDESK-1", summary: "VPN tunnel flapping", currentStatus: { status: "Open", statusDate: "2026-12-01T01:00:00Z" }, reporter: { displayName: "Ada" }, requestFieldValues: [{ fieldId: "description", label: "Description", value: "The tunnel drops every hour." }] },
  manageengine: { id: "ME-1", subject: "VPN tunnel flapping", description: "The tunnel drops every hour.", priority: "Critical", status: "Open", category: "network.vpn", created_time: 1733011200000, modified_time: 1733014800000 },
  ivanti: { RecID: "IV-1", Subject: "Firewall rule change", Description: "Add a rule for the new DMZ host.", Priority: "High", Status: "New", Category: "network.firewall" },
  freshservice: { id: 7, subject: "Core switch down", description: "The core switch stopped responding.", priority: 4, status: 2, category: "network.device-down", created_at: "2026-12-01T00:00:00Z", updated_at: "2026-12-01T00:00:00Z" },
  solarwinds: { id: "SW-1", number: 42, name: "Core switch down", description: "The core switch stopped responding.", priority: "Critical", state: "New", category: { name: "network.device-down" }, updated_at: "2026-12-01T00:00:00Z" },
};

const stub = createServer((req, res) => {
  const url = new URL(req.url ?? "/", "http://127.0.0.1");
  const json = (status, body, extra = {}) => {
    const text = JSON.stringify(body);
    res.writeHead(status, { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(text), ...extra });
    res.end(text);
  };
  if (stubState.force401) return json(401, { error: "unauthorized" });
  const auth = (name) => (req.headers[name.toLowerCase()] ?? "");
  const p = url.pathname;
  if (p.startsWith("/api/now/v2/table/incident")) {
    if (!auth("authorization").startsWith("Basic ")) return json(401, { error: "unauthorized" });
    json(200, { result: [records.servicenow] });
  } else if (p.startsWith("/api/arsys/v1/entry/")) {
    if (!auth("authorization").startsWith("AR-JWT ")) return json(401, { error: "unauthorized" });
    json(200, { entries: [{ values: records.helix }] });
  } else if (p.startsWith("/rest/servicedeskapi/request")) {
    if (!auth("authorization").startsWith("Basic ")) return json(401, { error: "unauthorized" });
    json(200, { values: [records.jira], isLastPage: true });
  } else if (p.startsWith("/api/v3/requests")) {
    if (!auth("authtoken")) return json(401, { error: "unauthorized" });
    json(200, { requests: [records.manageengine], list_info: { has_more_rows: false } });
  } else if (p.startsWith("/api/odatav2/businessobject/incidents")) {
    if (!auth("authorization").startsWith("rest_api_key=")) return json(401, { error: "unauthorized" });
    json(200, { value: [records.ivanti] });
  } else if (p.startsWith("/api/v2/tickets")) {
    if (!auth("authorization").startsWith("Basic ")) return json(401, { error: "unauthorized" });
    json(200, { tickets: [records.freshservice] });
  } else if (p.startsWith("/incidents.json")) {
    if (!auth("x-samanage-authorization").startsWith("Bearer ")) return json(401, { error: "unauthorized" });
    if (stubState.force406Solarwinds) return json(406, { error: "unsupported API version" });
    json(200, { incidents: [records.solarwinds] });
  } else {
    json(404, { error: "not found" });
  }
});
await new Promise((resolve) => stub.listen(0, "127.0.0.1", resolve));
const stubPort = stub.address().port;
const baseUrl = `http://127.0.0.1:${stubPort}`;
console.log(`stub listening on ${baseUrl}`);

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
  for (const [username, roles] of [["op1", ["Network Engineer-Operator"]], ["ro1", ["Read-Only"]]]) {
    await api("users.create", { sessionId: admin, username, password: PASSWORD, displayName: username, roles });
  }
  return { admin, op: await login("op1"), ro: await login("ro1") };
}

/** (adapterKey, floor, below-floor, authMethod, secret value, external id, title, P-code, category) */
const ADAPTERS = [
  ["servicenow", "v2", "v1", "basic", "snow-user:snow-pass", "SN-1", "Core switch down", "P1", "network.device-down"],
  ["helix", "26.2", "26.1", "ar-jwt", "helix-jwt-token", "HELIX-1", "Core switch down", "P1", "other"],
  ["jira", "v3", "v2", "basic", "ada@example.com:jira-token", "HELPDESK-1", "VPN tunnel flapping", "P2", "other"],
  ["manageengine", "v3", "v2", "api-key", "me-token", "ME-1", "VPN tunnel flapping", "P1", "network.vpn"],
  ["ivanti", "odatav2", "v1", "rest-api-key", "ivanti-key-ref", "IV-1", "Firewall rule change", "P1", "network.firewall"],
  ["freshservice", "v2", "v1", "basic", "fresh-api-key:X", "7", "Core switch down", "P1", "network.device-down"],
  ["solarwinds", "v2.1", "v2.0", "samanage", "sw-token", "SW-1", "Core switch down", "P1", "network.device-down"],
];

async function makePlatformInstance(api, admin, key, floor, method, secretValue, { trusted = false } = {}) {
  const secret = await api("aaa.secrets.create", { sessionId: admin, name: `k-${key}`, kind: "api-key", reference: `stub/${key}`, value: secretValue });
  const inst = await api("integration.instance.create", {
    sessionId: admin, adapterKey: key, displayName: `${key} stub`, baseUrl, apiVersion: floor,
    authMethod: method, authSecretId: secret.data.id, allowPlaintextLoopback: true,
  });
  if (!inst.ok) throw new Error(`instance ${key} failed: ${inst.message}`);
  const id = inst.data.id;
  const def = await api("integration.adapter.defaultMapping", { sessionId: admin, adapterKey: key, aggregate: "incident" });
  if (!def.ok) throw new Error(`default mapping ${key} failed: ${def.message}`);
  const mapping = await api("integration.mapping.create", { sessionId: admin, instanceId: id, definition: def.data.definition });
  if (!mapping.ok) throw new Error(`mapping ${key} failed: ${mapping.message}`);
  await api("integration.mapping.activate", { sessionId: admin, mappingId: mapping.data.id, reason: "verify fixture" });
  if (trusted) {
    // S-02: trusted auto-import requires a successful connection test
    // first — run it here so the seed is valid.
    const test = await api("integration.instance.testConnection", { sessionId: admin, instanceId: id });
    if (!test.ok || test.data.outcome !== "success") throw new Error(`connection test ${key} failed: ${test.message ?? JSON.stringify(test.data)}`);
    const upd = await api("integration.instance.update", { sessionId: admin, instanceId: id, trustedAutoImport: true });
    if (!upd.ok) throw new Error(`trust opt-in ${key} failed: ${upd.message}`);
  }
  return id;
}

// ---------------------------------------------------------------------------
// Part A — engine checklist
// ---------------------------------------------------------------------------
console.log("Part A — engine checklist (fresh throwaway data dir)");
const dirA = mkdtempSync(join(tmpdir(), "molecule-step8-verify-"));
const engA = startEngine(dirA);
try {
  const ping = await engA.api("app.ping");
  ok("app.ping", ping.ok === true);
  const { admin, op, ro } = await setupUsers(engA.api);
  ok("first admin + operator + read-only logins", Boolean(admin && op && ro));

  const reg = await engA.api("integration.adapters.list", { sessionId: admin });
  const adapters = reg.data?.adapters ?? [];
  ok("registry lists 10 adapters", adapters.length === 10, `got ${adapters.length}`);
  for (const [key, floor] of ADAPTERS) {
    const a = adapters.find((x) => x.adapterKey === key);
    ok(`${key} implemented at floor ${floor}`, a?.implementation === "implemented" && a?.minApiVersion === floor, JSON.stringify(a?.minApiVersion));
  }
  const smax = adapters.find((a) => a.adapterKey === "smax");
  ok("SMAX stays not-implemented, gated (S-08)", smax?.implementation === "not-implemented" && (smax?.notes ?? "").includes("GATED"));
  ok("custom-sdk stays not-implemented (post-v1)", adapters.find((a) => a.adapterKey === "custom-sdk")?.implementation === "not-implemented");

  for (const [key, floor, below, method, secretValue, externalId, title, priority, category] of ADAPTERS) {
    // Profile + default mapping.
    const profile = await engA.api("integration.adapter.profile", { sessionId: admin, adapterKey: key });
    ok(`${key}: profile readable, gated=false`, profile.ok && profile.data.gated === false && (profile.data.authMethods ?? []).length > 0, JSON.stringify(profile.data?.authMethods?.map((m) => m.method)));
    const def = await engA.api("integration.adapter.defaultMapping", { sessionId: admin, adapterKey: key, aggregate: "incident" });
    ok(`${key}: default incident mapping readable`, def.ok && (def.data.definition?.fields ?? []).length > 0);

    // Create guards.
    const secret = await engA.api("aaa.secrets.create", { sessionId: admin, name: `guard-${key}`, kind: "api-key", reference: "stub", value: "v" });
    const sid = secret.data.id;
    const belowRes = await engA.api("integration.instance.create", { sessionId: admin, adapterKey: key, displayName: "x", baseUrl, apiVersion: below, authMethod: method, authSecretId: sid, allowPlaintextLoopback: true });
    ok(`${key}: below-floor version ${below} refused (S-08)`, !belowRes.ok && belowRes.code === "VALIDATION_FAILED", belowRes.code);
    const wrongMethod = method === "basic" ? "samanage" : "basic";
    const wrongRes = await engA.api("integration.instance.create", { sessionId: admin, adapterKey: key, displayName: "x", baseUrl, apiVersion: floor, authMethod: wrongMethod, authSecretId: sid, allowPlaintextLoopback: true });
    ok(`${key}: unsupported auth method ${wrongMethod} refused`, !wrongRes.ok && wrongRes.code === "VALIDATION_FAILED", wrongRes.code);

    // Instance + connection test + discovery + poller.
    const id = await makePlatformInstance(engA.api, admin, key, floor, method, secretValue);
    let t = await engA.api("integration.instance.testConnection", { sessionId: admin, instanceId: id });
    ok(`${key}: connection test success`, t.ok && t.data.outcome === "success" && t.data.reachable && t.data.authOk && t.data.versionOk, JSON.stringify(t.data));
    const caps = await engA.api("integration.capabilities.discover", { sessionId: op, instanceId: id });
    const read = (caps.data?.capabilities ?? []).find((c) => c.capability === "incidents.read");
    ok(`${key}: discovery promotes incidents.read to supported_verified`, caps.ok && read?.state === "supported_verified", JSON.stringify(read));
    stubState.force401 = true;
    t = await engA.api("integration.instance.testConnection", { sessionId: admin, instanceId: id });
    ok(`${key}: connection test auth failure`, t.ok && t.data.outcome === "failed" && t.data.errorCode === "auth_failed", JSON.stringify(t.data));
    stubState.force401 = false;
    // Re-test success: trusted auto-import (S-02) requires the latest
    // connection test to have passed.
    t = await engA.api("integration.instance.testConnection", { sessionId: admin, instanceId: id });
    ok(`${key}: connection test success after auth failure clears`, t.ok && t.data.outcome === "success", JSON.stringify(t.data));

    let run = await engA.api("integration.sync.run", { sessionId: op, instanceId: id });
    ok(`${key}: untrusted sync holds 1 for review`, run.ok && run.data.counts.needsReview === 1 && run.data.counts.imported === 0, JSON.stringify(run.data?.counts));
    const trust = await engA.api("integration.instance.update", { sessionId: admin, instanceId: id, trustedAutoImport: true });
    ok(`${key}: trusted auto-import opt-in`, trust.ok && trust.data.trustedAutoImport === true);
    run = await engA.api("integration.sync.run", { sessionId: op, instanceId: id });
    ok(`${key}: trusted sync imports 1 mirror`, run.ok && run.data.counts.imported === 1, JSON.stringify(run.data?.counts));
    const list = await engA.api("itsm.incident.list", { sessionId: admin, limit: 100 });
    const mirror = (list.data?.incidents ?? []).find((i) => i.externalId === externalId);
    ok(`${key}: mirror fields (title/priority/category/lifecycle/owner)`, mirror?.title === title && mirror?.priority === priority && mirror?.category === category && mirror?.lifecycleState === "new" && mirror?.ownership === "external" && mirror?.originSystem === key, JSON.stringify(mirror));
    const edit = await engA.api("itsm.incident.update", { sessionId: op, id: mirror.id, version: mirror.version, title: "Edited locally" });
    ok(`${key}: Molecule edit of mirror refused (S-01)`, !edit.ok && edit.code === "PERMISSION_DENIED" && (edit.message ?? "").includes(key), edit.code);
  }

  // SolarWinds 406 -> version_unsupported (never retried).
  const sw = ADAPTERS.find(([k]) => k === "solarwinds");
  const swSecret = await engA.api("aaa.secrets.create", { sessionId: admin, name: "sw-406", kind: "api-key", reference: "stub", value: sw[4] });
  const swInst = await engA.api("integration.instance.create", { sessionId: admin, adapterKey: "solarwinds", displayName: "sw 406", baseUrl, apiVersion: "v2.1", authMethod: "samanage", authSecretId: swSecret.data.id, allowPlaintextLoopback: true });
  stubState.force406Solarwinds = true;
  const swTest = await engA.api("integration.instance.testConnection", { sessionId: admin, instanceId: swInst.data.id });
  ok("solarwinds: 406 maps to version_unsupported", swTest.ok && swTest.data.outcome === "failed" && swTest.data.errorCode === "version_unsupported", JSON.stringify(swTest.data));
  stubState.force406Solarwinds = false;
  const swTest2 = await engA.api("integration.instance.testConnection", { sessionId: admin, instanceId: swInst.data.id });
  ok("solarwinds: connection test success once 406 clears", swTest2.ok && swTest2.data.outcome === "success");

  // SMAX gate end to end.
  const smaxProfile = await engA.api("integration.adapter.profile", { sessionId: admin, adapterKey: "smax" });
  ok("smax: profile gated with S-08 reason", smaxProfile.ok && smaxProfile.data.gated === true && (smaxProfile.data.gateReason ?? "").includes("S-08"));
  const smaxMap = await engA.api("integration.adapter.defaultMapping", { sessionId: admin, adapterKey: "smax", aggregate: "incident" });
  ok("smax: default mapping refused (typed unsupported)", !smaxMap.ok && smaxMap.code === "UNSUPPORTED_CAPABILITY", smaxMap.code);
  const smaxCreate = await engA.api("integration.instance.create", { sessionId: admin, adapterKey: "smax", displayName: "x", baseUrl, apiVersion: "26.2", authMethod: "api-key", allowPlaintextLoopback: true });
  ok("smax: instance create refused (gated)", !smaxCreate.ok && smaxCreate.code === "UNSUPPORTED_CAPABILITY", smaxCreate.code);
} finally {
  await engA.stop();
  rmSync(dirA, { recursive: true, force: true });
}
console.log(`Part A done — failures so far: ${failures}`);
if (failures > 0) {
  stub.close();
  process.exit(1);
}
if (ENGINE_ONLY) {
  stub.close();
  console.log("engine-only mode: skipping Electron screenshots");
  process.exit(0);
}

// ---------------------------------------------------------------------------
// Part B — headless Electron (Xvfb + CDP) screenshots
// ---------------------------------------------------------------------------
console.log("Part B — headless Electron screenshots");
mkdirSync(SCREEN_DIR, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const dirB = mkdtempSync(join(tmpdir(), "molecule-step8-e2e-"));
const engB = startEngine(dirB);
let electronProc = null;
try {
  const { admin } = await setupUsers(engB.api);
  // Trusted ServiceNow instance with 1 imported mirror + untrusted Jira
  // instance with 1 held review, so every tab has real content.
  const snId = await makePlatformInstance(engB.api, admin, "servicenow", "v2", "basic", "snow-user:snow-pass", { trusted: true });
  let run = await engB.api("integration.sync.run", { sessionId: admin, instanceId: snId });
  ok("seed: trusted ServiceNow imports 1 mirror", run.ok && run.data.counts.imported === 1, JSON.stringify(run.data?.counts));
  const jiraId = await makePlatformInstance(engB.api, admin, "jira", "v3", "basic", "ada@example.com:jira-token", { trusted: false });
  run = await engB.api("integration.sync.run", { sessionId: admin, instanceId: jiraId });
  ok("seed: untrusted Jira holds 1 review", run.ok && run.data.counts.needsReview === 1, JSON.stringify(run.data?.counts));
  await engB.api("integration.capabilities.discover", { sessionId: admin, instanceId: snId });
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
    const { writeFileSync } = await import("node:fs");
    writeFileSync(join(SCREEN_DIR, name), Buffer.from(r.data, "base64"));
    console.log(`  screenshot: docs/screenshots/step8/${name}`);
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
  await evalJs("window.location.hash = '#/app/integrations'");
  await sleep(2500);
  ok("Integrations page rendered", await evalJs("document.body.innerText.includes('Integrations')"));
  await shot("01-instances-dark-1440.png");

  const clickTab = async (label) => {
    const r = await evalJs(`(() => {
      const tabs = [...document.querySelectorAll('[role="tab"], button')].filter((b) => b.textContent.trim().startsWith(${JSON.stringify(label)}));
      if (!tabs.length) return "tab not found: ${label}";
      tabs[0].click();
      return "clicked";
    })()`);
    await sleep(1500);
    return r;
  };
  ok("registry tab opened", (await clickTab("Adapter registry")) === "clicked");
  await shot("02-adapter-registry-dark-1440.png");

  // Open the ServiceNow adapter profile inside the registry tab.
  const profileOpened = await evalJs(`(() => {
    const rows = [...document.querySelectorAll("tr")];
    const row = rows.find((tr) => tr.textContent.includes("ServiceNow"));
    if (!row) return "no ServiceNow row";
    const btn = [...row.querySelectorAll("button")].find((b) => b.textContent.trim() === "View profile");
    if (!btn) return "no View profile button in ServiceNow row";
    btn.click();
    return "opened";
  })()`);
  await sleep(1500);
  ok("adapter profile opened", profileOpened === "opened", String(profileOpened));
  // The profile card renders below the registry table; scroll it into
  // view so the screenshot shows it.
  await evalJs(`(() => {
    const h = [...document.querySelectorAll("h2")].find((e) => e.textContent.includes("adapter profile"));
    if (h) h.scrollIntoView({ block: "start" });
    return h ? "scrolled" : "no profile card";
  })()`);
  await sleep(800);
  await shot("03-adapter-profile-dark-1440.png");

  // Back to instances; open the ServiceNow instance detail.
  ok("instances tab opened", (await clickTab("Instances")) === "clicked");
  const opened = await evalJs(`(() => {
    const btns = [...document.querySelectorAll("button")].filter((b) => b.textContent.trim() === "Open");
    if (!btns.length) return "no Open button";
    btns[0].click();
    return "opened";
  })()`);
  await sleep(2000);
  ok("instance detail opened", opened === "opened", String(opened));
  await shot("04-instance-detail-dark-1440.png");

  ok("review tab opened", (await clickTab("Manual review")) === "clicked");
  await shot("05-review-queue-dark-1440.png");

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
  stub.close();
}
console.log(`Step 8 verification done — total failures: ${failures}`);
process.exit(failures > 0 ? 1 : 0);
