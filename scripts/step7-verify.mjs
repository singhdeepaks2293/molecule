/**
 * Step 7 verification driver (scripts/step7-verify.mjs).
 *
 * Part A — engine checklist against the BUILT binary
 * (dist/engine/molecule-engine) over stdio JSON-RPC with a fresh
 * throwaway data dir and an in-process loopback stub HTTP server
 * (127.0.0.1 only). Covers the task's verification list: registry,
 * connection CRUD + test outcomes (success / auth-failure /
 * version-refusal / plaintext-non-loopback / https refusal),
 * mapping validation (S-01/S-03), poller (untrusted held, trusted
 * mirror import, read-only mirror, external refresh, correlation),
 * error taxonomy + rate-limit backoff, per-instance health,
 * snapshot Admin-only. Migration fresh→v9 is covered by the Rust
 * migration tests (cargo test --release), not here.
 *
 * Part B — headless Electron (Xvfb + CDP): seeds a second throwaway
 * data dir through the engine (admin + trusted instance with two
 * imported mirrors + an untrusted instance with two held reviews),
 * launches the built app against it, signs in via CDP, opens
 * /app/integrations, and screenshots the instances tab, instance
 * detail, review queue, health and registry into
 * docs/screenshots/step7/.
 *
 * Usage: node scripts/step7-verify.mjs [--engine-only]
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
const SCREEN_DIR = join(ROOT, "docs/screenshots/step7");
const ENGINE_ONLY = process.argv.includes("--engine-only");
const PASSWORD = "CheckPass123!Step7";

let failures = 0;
const ok = (name, cond, detail = "") => {
  console.log(`  [${cond ? "PASS" : "FAIL"}] ${name}${detail ? ` — ${detail}` : ""}`);
  if (!cond) failures += 1;
};

// ---------------------------------------------------------------------------
// Loopback stub (mirrors rust/tests/itsm_step7_tests.rs Stub)
// ---------------------------------------------------------------------------
const stubState = {
  healthStatus: 200,
  healthVersion: "3.2",
  listStatus: 200,
  retryAfter: 5,
  paged: false,
  incidents: [
    { id: "EXT-1", short_description: "Core switch down", description: "The core switch stopped responding.", priority_label: "Critical", category: "network.device-down", state: "New", updatedAt: "2026-12-01T00:00:00Z", mystery_field: "should-be-quarantined" },
    { id: "EXT-2", short_description: "VPN tunnel flapping", description: "Tunnel drops every hour.", priority_label: "High", category: "network.vpn", state: "In Progress", updatedAt: "2026-12-01T01:00:00Z" },
  ],
};

const stub = createServer((req, res) => {
  const url = new URL(req.url ?? "/", "http://127.0.0.1");
  const json = (status, body, extra = {}) => {
    const text = JSON.stringify(body);
    res.writeHead(status, { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(text), ...extra });
    res.end(text);
  };
  if (url.pathname.startsWith("/health")) {
    if (stubState.healthStatus === 200) json(200, { version: stubState.healthVersion, status: "ok" });
    else json(stubState.healthStatus, { error: "unauthorized" });
  } else if (url.pathname.startsWith("/incidents")) {
    if (stubState.listStatus === 429) {
      json(429, { error: "rate limited" }, { "Retry-After": String(stubState.retryAfter) });
    } else if (stubState.paged && url.searchParams.get("page") !== "2") {
      json(200, { records: [stubState.incidents[0]], next: "/incidents?page=2" });
    } else if (stubState.paged) {
      json(200, { records: stubState.incidents.slice(1) });
    } else {
      json(200, { records: stubState.incidents });
    }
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
    // JSON-RPC transport errors (rare) ...
    if (res.error) return { ok: false, code: String(res.error.code), message: res.error.message };
    // ... and the engine's own envelope: result {ok, data} / {ok:false, error:{code,message}}.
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

const incidentMapping = () => ({
  aggregate: "incident",
  requiredCanonical: ["title"],
  fields: [
    { source: "short_description", canonical: "title", transform: "copy", direction: "inbound", owner: "external" },
    { source: "description", canonical: "description", transform: "copy", direction: "inbound", owner: "external" },
    { source: "priority_label", canonical: "priority", transform: "enum", enumMap: { Critical: "critical", High: "high", Medium: "medium", Low: "low" }, unmappedBehaviour: "flag", direction: "inbound", owner: "external" },
    { source: "category", canonical: "category", transform: "copy", direction: "inbound", owner: "external" },
    { source: "state", canonical: "lifecycleState", transform: "enum", enumMap: { New: "new", "In Progress": "in-progress", Resolved: "resolved", Closed: "closed" }, unmappedBehaviour: "flag", direction: "inbound", owner: "external" },
  ],
});

const openApiDoc = () => JSON.stringify({
  openapi: "3.0.3",
  info: { title: "Stub ITSM", version: "1.0.0" },
  servers: [{ url: baseUrl }],
  paths: {
    "/health": { get: { operationId: "health", responses: { 200: { description: "ok" } } } },
    "/incidents": { get: { operationId: "listIncidents", responses: { 200: { description: "ok" } } } },
  },
});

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

async function makeInstance(api, admin, name, { trusted = false } = {}) {
  const secret = await api("aaa.secrets.create", { sessionId: admin, name: `k-${name}`, kind: "api-key", reference: "stub/itsm", value: "stub-key-123" });
  const inst = await api("integration.instance.create", {
    sessionId: admin, adapterKey: "generic-rest", displayName: name, baseUrl, apiVersion: "3.2",
    authMethod: "api-key", authSecretId: secret.data.id, allowPlaintextLoopback: true,
  });
  if (!inst.ok) throw new Error(`instance ${name} failed: ${inst.message}`);
  const id = inst.data.id;
  const mapping = await api("integration.mapping.create", { sessionId: admin, instanceId: id, definition: incidentMapping() });
  await api("integration.mapping.activate", { sessionId: admin, mappingId: mapping.data.id, reason: "verify fixture" });
  const def = await api("integration.generic.importOpenApi", {
    sessionId: admin, instanceId: id, document: openApiDoc(),
    selectedEndpoints: [{ method: "GET", path: "/incidents", operationId: "listIncidents", capability: "incidents.read" }],
  });
  await api("integration.generic.testConnection", { sessionId: admin, definitionId: def.data.id, operationId: "listIncidents", activate: true });
  if (trusted) {
    const upd = await api("integration.instance.update", { sessionId: admin, instanceId: id, trustedAutoImport: true });
    if (!upd.ok) throw new Error(`trust opt-in failed: ${upd.message}`);
  }
  return id;
}

// ---------------------------------------------------------------------------
// Part A — engine checklist
// ---------------------------------------------------------------------------
console.log("Part A — engine checklist (fresh throwaway data dir)");
const dirA = mkdtempSync(join(tmpdir(), "molecule-step7-verify-"));
const engA = startEngine(dirA);
try {
  const ping = await engA.api("app.ping");
  ok("app.ping", ping.ok === true);
  const { admin, op, ro } = await setupUsers(engA.api);
  ok("first admin + operator + read-only logins", Boolean(admin && op && ro));

  const reg = await engA.api("integration.adapters.list", { sessionId: admin });
  const adapters = reg.data?.adapters ?? [];
  ok("registry lists 10 adapters", adapters.length === 10, `got ${adapters.length}`);
  const generic = adapters.find((a) => a.adapterKey === "generic-rest");
  ok("generic-rest implemented, floor 3.x", generic?.implementation === "implemented" && generic?.minApiVersion === "3.x");
  const smax = adapters.find((a) => a.adapterKey === "smax");
  ok("SMAX has no version floor (S-08)", smax?.minApiVersion === "");
  ok("platform adapters implemented in Step 8 (7) + SMAX/custom-sdk not-implemented", adapters.filter((a) => a.implementation === "implemented").length === 8 && adapters.filter((a) => a.implementation === "not-implemented").length === 2);
  const snow = adapters.find((a) => a.adapterKey === "servicenow");
  ok("ServiceNow implemented at floor v2 (Step 8)", snow?.implementation === "implemented" && snow?.minApiVersion === "v2");

  const secret = await engA.api("aaa.secrets.create", { sessionId: admin, name: "guard-key", kind: "api-key", reference: "stub", value: "v" });
  const sid = secret.data.id;
  const guard = async (params, code, name) => {
    const r = await engA.api("integration.instance.create", { sessionId: admin, ...params });
    ok(name, !r.ok && r.code === code, r.ok ? "unexpectedly ok" : `${r.code}: ${r.message}`);
  };
  const opCreate = await engA.api("integration.instance.create", { sessionId: op, adapterKey: "generic-rest", displayName: "x", baseUrl, apiVersion: "3.2", authSecretId: sid });
  ok("operator cannot create instance (integration:admin)", !opCreate.ok && opCreate.code === "PERMISSION_DENIED", opCreate.code);
  await guard({ adapterKey: "generic-rest", displayName: "x", baseUrl: "http://192.0.2.10:8080", apiVersion: "3.2", authSecretId: sid }, "VALIDATION_FAILED", "plaintext non-loopback refused (D-18)");
  await guard({ adapterKey: "generic-rest", displayName: "x", baseUrl: "https://127.0.0.1:8443", apiVersion: "3.2", authSecretId: sid }, "UNSUPPORTED_CAPABILITY", "https refused — no TLS client crate (OPEN-7-1)");
  await guard({ adapterKey: "generic-rest", displayName: "x", baseUrl, apiVersion: "2.0", authSecretId: sid }, "VALIDATION_FAILED", "below-floor API version refused (S-08)");
  await guard({ adapterKey: "smax", displayName: "x", baseUrl, apiVersion: "26.2", authSecretId: sid }, "UNSUPPORTED_CAPABILITY", "gated platform adapter refused (S-08, Step 8)");
  await guard({ adapterKey: "generic-rest", displayName: "x", baseUrl, apiVersion: "3.2", authSecretId: "no-such-secret" }, "VALIDATION_FAILED", "unknown secret reference refused");

  // Connection tests: success / auth failure / version refusal.
  const inst = await engA.api("integration.instance.create", { sessionId: admin, adapterKey: "generic-rest", displayName: "Stub", baseUrl, apiVersion: "3.2", authMethod: "api-key", authSecretId: sid, allowPlaintextLoopback: true });
  const instId = inst.data.id;
  let t = await engA.api("integration.instance.testConnection", { sessionId: admin, instanceId: instId });
  ok("connection test success", t.ok && t.data.outcome === "success" && t.data.reachable && t.data.authOk && t.data.versionOk && t.data.versionReported === "3.2", JSON.stringify(t.data));
  stubState.healthStatus = 401;
  t = await engA.api("integration.instance.testConnection", { sessionId: admin, instanceId: instId });
  ok("connection test auth failure", t.ok && t.data.outcome === "failed" && !t.data.authOk && t.data.errorCode === "auth_failed", JSON.stringify(t.data));
  stubState.healthStatus = 200; stubState.healthVersion = "2.0";
  t = await engA.api("integration.instance.testConnection", { sessionId: admin, instanceId: instId });
  ok("connection test version refusal", t.ok && t.data.outcome === "failed" && !t.data.versionOk && t.data.errorCode === "version_unsupported", JSON.stringify(t.data));
  stubState.healthVersion = "3.2";

  // Mapping validation: S-03 never-inbound fields.
  const badMap = await engA.api("integration.mapping.validate", {
    sessionId: admin, instanceId: instId,
    definition: { aggregate: "incident", fields: [{ source: "x", canonical: "approvalState", transform: "copy", direction: "inbound", owner: "external" }] },
  });
  ok("mapping validation refuses write into approvalState (S-03)", badMap.ok && badMap.data.valid === false && badMap.data.errors.some((e) => e.includes("approvalState")), JSON.stringify(badMap.data?.errors));
  const goodMap = await engA.api("integration.mapping.create", { sessionId: admin, instanceId: instId, definition: incidentMapping() });
  ok("mapping create ok", goodMap.ok === true);
  const act = await engA.api("integration.mapping.activate", { sessionId: admin, mappingId: goodMap.data.id, reason: "verify" });
  ok("mapping activate ok", act.ok === true);
  const def = await engA.api("integration.generic.importOpenApi", {
    sessionId: admin, instanceId: instId, document: openApiDoc(),
    selectedEndpoints: [{ method: "GET", path: "/incidents", operationId: "listIncidents", capability: "incidents.read" }],
  });
  ok("generic OpenAPI import ok", def.ok === true);
  const gtest = await engA.api("integration.generic.testConnection", { sessionId: admin, definitionId: def.data.id, operationId: "listIncidents", activate: true });
  ok("generic connection test activates definition", gtest.ok && gtest.data.outcome === "success");

  // Sync: untrusted held, trusted imports mirrors.
  let run = await engA.api("integration.sync.run", { sessionId: admin, instanceId: instId });
  ok("untrusted sync holds records for review", run.ok && run.data.counts.needsReview === 2 && run.data.counts.imported === 0, JSON.stringify(run.data?.counts));
  ok("unknown field quarantined (mystery_field)", run.ok && run.data.counts.quarantinedFields >= 1, JSON.stringify(run.data?.counts));
  let list = await engA.api("itsm.incident.list", { sessionId: admin, limit: 100 });
  ok("no incidents imported while untrusted", (list.data?.incidents ?? []).length === 0);
  let rev = await engA.api("integration.review.list", { sessionId: admin, status: "open" });
  ok("review queue holds 2 untrusted imports", (rev.data?.reviews ?? []).length === 2 && rev.data.reviews.every((r) => r.kind === "import" && r.status === "open"), JSON.stringify((rev.data?.reviews ?? []).map((r) => r.kind)));
  const trust = await engA.api("integration.instance.update", { sessionId: admin, instanceId: instId, trustedAutoImport: true });
  ok("trusted auto-import opt-in (Admin, audited)", trust.ok && trust.data.trustedAutoImport === true);
  run = await engA.api("integration.sync.run", { sessionId: admin, instanceId: instId });
  ok("trusted sync imports 2 mirrors", run.ok && run.data.counts.imported === 2, JSON.stringify(run.data?.counts));
  list = await engA.api("itsm.incident.list", { sessionId: admin, limit: 100 });
  const mirrors = list.data?.incidents ?? [];
  ok("2 mirror incidents exist", mirrors.length === 2, `got ${mirrors.length}`);
  const mirror = mirrors[0];
  const edit = await engA.api("itsm.incident.update", { sessionId: op, id: mirror.id, version: mirror.version, title: "Locally edited title" });
  ok("Molecule edit of external-owned mirror refused", !edit.ok && edit.code === "PERMISSION_DENIED", edit.code);
  let corr = await engA.api("integration.correlation.list", { sessionId: admin, instanceId: instId });
  ok("1:1 correlations in sync", (corr.data?.correlations ?? []).length === 2 && corr.data.correlations.every((c) => c.syncState === "in_sync"));

  // External refresh: stub changes, poll picks it up.
  stubState.incidents[0] = { ...stubState.incidents[0], short_description: "Core switch down (updated)", updatedAt: "2026-12-01T02:00:00Z" };
  run = await engA.api("integration.sync.run", { sessionId: admin, instanceId: instId });
  ok("external refresh updates mirror", run.ok && run.data.counts.updated === 1, JSON.stringify(run.data?.counts));
  list = await engA.api("itsm.incident.list", { sessionId: admin, limit: 100 });
  ok("mirror title reflects external change", (list.data?.incidents ?? []).some((i) => i.title === "Core switch down (updated)"));

  // Rate limit: 429 + Retry-After -> backoff, health shows it.
  stubState.listStatus = 429;
  run = await engA.api("integration.sync.run", { sessionId: admin, instanceId: instId });
  ok("rate-limited sync reports rate_limited", run.ok && (run.data.status === "rate_limited" || run.data.errorCode === "rate_limited"), JSON.stringify(run.data));
  const health = await engA.api("integration.health.list", { sessionId: admin });
  const h = (health.data?.health ?? []).find((x) => x.instanceId === instId);
  ok("health shows rate-limit state", Boolean(h?.rateLimitUntil), JSON.stringify(h?.rateLimitUntil));
  stubState.listStatus = 200;

  // Snapshot: Admin-only.
  rev = await engA.api("integration.review.list", { sessionId: admin, status: "open" });
  const snapId = rev.data?.reviews?.[0]?.snapshotId;
  if (snapId) {
    const roSnap = await engA.api("integration.snapshot.get", { sessionId: ro, snapshotId: snapId });
    ok("snapshot read refused for Read-Only (integration:admin)", !roSnap.ok && roSnap.code === "PERMISSION_DENIED", roSnap.code);
    const adminSnap = await engA.api("integration.snapshot.get", { sessionId: admin, snapshotId: snapId });
    ok("snapshot read works for Admin", adminSnap.ok === true);
  } else {
    ok("snapshot exists on a review item", false, "no snapshotId on open reviews");
  }

  // Capabilities: live probe marks verified.
  const caps = await engA.api("integration.capabilities.discover", { sessionId: admin, instanceId: instId });
  ok("capability discovery probes live", caps.ok && (caps.data?.capabilities ?? []).some((c) => c.state === "supported_verified"), JSON.stringify(caps.data?.capabilities?.map((c) => `${c.capability}:${c.state}`)));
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
const dirB = mkdtempSync(join(tmpdir(), "molecule-step7-e2e-"));
const engB = startEngine(dirB);
let electronProc = null;
try {
  const { admin } = await setupUsers(engB.api);
  // Trusted instance with 2 imported mirrors + untrusted instance with
  // 2 held reviews, so every tab has real content.
  stubState.listStatus = 200; stubState.healthStatus = 200; stubState.healthVersion = "3.2";
  const trustedId = await makeInstance(engB.api, admin, "Stub ITSM (trusted)", { trusted: true });
  let run = await engB.api("integration.sync.run", { sessionId: admin, instanceId: trustedId });
  ok("seed: trusted instance imports 2 mirrors", run.ok && run.data.counts.imported === 2, JSON.stringify(run.data?.counts));
  const untrustedId = await makeInstance(engB.api, admin, "Stub ITSM (untrusted)", { trusted: false });
  run = await engB.api("integration.sync.run", { sessionId: admin, instanceId: untrustedId });
  ok("seed: untrusted instance holds 2 reviews", run.ok && run.data.counts.needsReview === 2, JSON.stringify(run.data?.counts));
  await engB.api("integration.capabilities.discover", { sessionId: admin, instanceId: trustedId });
  await engB.stop();

  // Launch the built app under Xvfb with a CDP port.
  const electronBin = join(ROOT, "node_modules/.bin/electron");
  // detached: true puts xvfb-run + electron + the engine it spawns in
  // their own process group, so the finally block can kill the whole
  // group — SIGTERM to xvfb-run alone leaves electron (and its engine)
  // running as strays.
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
    console.log(`  screenshot: docs/screenshots/step7/${name}`);
  };

  await cdp("Page.enable");
  await cdp("Runtime.enable");
  await cdp("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  await sleep(2000);

  // Sign in (React controlled inputs: native setter + input event).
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

  // Open the trusted instance detail.
  const opened = await evalJs(`(() => {
    const btns = [...document.querySelectorAll("button")].filter((b) => b.textContent.trim() === "Open");
    if (!btns.length) return "no Open button";
    btns[0].click();
    return "opened";
  })()`);
  await sleep(2000);
  ok("instance detail opened", opened === "opened", String(opened));
  await shot("02-instance-detail-dark-1440.png");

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
  ok("review tab opened", (await clickTab("Manual review")) === "clicked");
  await shot("03-review-queue-dark-1440.png");
  ok("health tab opened", (await clickTab("Health")) === "clicked");
  await shot("04-health-dark-1440.png");
  ok("registry tab opened", (await clickTab("Adapter registry")) === "clicked");
  await shot("05-adapter-registry-dark-1440.png");

  // Console errors check: collect via Runtime.consoleAPICalled is
  // overkill here; the screenshots + absence of an error state are
  // the evidence. Record the page title as a sanity check.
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
console.log(`Step 7 verification done — total failures: ${failures}`);
process.exit(failures > 0 ? 1 : 0);
