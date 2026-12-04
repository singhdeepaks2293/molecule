/**
 * Step 16 verification driver (scripts/step16-verify.mjs).
 *
 * Engine-only driver (the Relay UI is verified separately by
 * scripts/step16-relay-ui-verify.mjs, 34/34 headless): drives the
 * BUILT binary over stdio JSON-RPC with a fresh throwaway data
 * dir, with the fake worker (rust/tests/fake_relay_worker.py,
 * stdlib only) wired via MOLECULE_RELAY_WORKER +
 * MOLECULE_RELAY_PYTHON — the engine spawns the fake worker, signs
 * job envelopes with the fd-3 HMAC key, and verifies the fake
 * worker's signed results, exactly as it would the real worker.
 * No device is ever contacted.
 *
 * Covers: schema v18 on a fresh DB (58 v18 event types, 407
 * registry rows, relay_jobs + device_evidence + relay_groups
 * tables); all 37 relay.* methods reachable (read paths +
 * submit/cancel + hostkey trust/rotate + evidence list/get/chunk/
 * delete + endpoint create/update/retire + platform facts +
 * credentials + compareBaseline + capabilities); a real
 * inventory.collect job via the fake worker (job closed,
 * lifecycle events in order, platform facts updated from the
 * worker's facts, evidence hash match via the API content AND
 * the content-addressed file on disk); permissions (Operator
 * cannot submit, Read-Only cannot trust host keys or read
 * evidence, Approver cannot read relay at all); lab-only +
 * capability refusals (NOT_LAB_GROUP, NO_RELAY_GROUP,
 * UNSUPPORTED_CAPABILITY, NO_TRUSTED_HOST_KEY — refusals create
 * no job row); the workflow step (approved change + delegation ->
 * instance completed, job linked to the instance); the signal
 * path (waiting instance + linked submit -> relay-job-result
 * signal row, consumed via workflow.signal, no new instance
 * started); unknown method refused (JSON-RPC -32601); audit
 * chain valid; health.list relay-worker entry.
 *
 * Usage: node scripts/step16-verify.mjs
 * Exits 0 only when every check passes. All temp dirs are removed
 * on exit; no stray processes are left running.
 */
import { spawn, execSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, copyFileSync, mkdirSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import readline from "node:readline";
import { DatabaseSync } from "node:sqlite";
import { createHash } from "node:crypto";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const RELEASE_BIN = join(ROOT, "rust", "target", "release", "molecule-engine");
const ENGINE = join(ROOT, "dist", "engine", "molecule-engine");
const FAKE_WORKER = join(ROOT, "rust", "tests", "fake_relay_worker.py");
const PASSWORD = "CheckPass123!Step16";

let failures = 0;
let passes = 0;
const ok = (name, cond, detail = "") => {
  console.log(`  [${cond ? "PASS" : "FAIL"}] ${name}${detail ? ` — ${detail}` : ""}`);
  if (cond) passes += 1;
  else failures += 1;
};

if (!existsSync(RELEASE_BIN)) {
  console.error(`[step16-verify] release binary missing: ${RELEASE_BIN} — run cargo build --release in rust/ first.`);
  process.exit(1);
}
if (!existsSync(FAKE_WORKER)) {
  console.error(`[step16-verify] fake worker missing: ${FAKE_WORKER}`);
  process.exit(1);
}
mkdirSync(join(ROOT, "dist", "engine"), { recursive: true });
copyFileSync(RELEASE_BIN, ENGINE);

// MOLECULE_RELAY_PYTHON must name an existing file — resolve
// python3 to an absolute path.
let python3 = "/usr/bin/python3";
try {
  const found = execSync("which python3", { encoding: "utf8" }).trim();
  if (found && existsSync(found)) python3 = found;
} catch { /* keep the fallback */ }
if (!existsSync(python3)) {
  console.error(`[step16-verify] no python3 found for MOLECULE_RELAY_PYTHON`);
  process.exit(1);
}

// ---------------------------------------------------------------------------
// Engine stdio client (mirrors scripts/step14-verify.mjs)
// ---------------------------------------------------------------------------
function startEngine(dataDir) {
  const proc = spawn(ENGINE, [], {
    env: {
      ...process.env,
      MOLECULE_DATA_DIR: dataDir,
      MOLECULE_RELAY_WORKER: FAKE_WORKER,
      MOLECULE_RELAY_PYTHON: python3,
    },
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
    if (res.error) return { ok: false, code: String(res.error.code), message: res.error.message, raw: res };
    const r = res.result ?? {};
    if (r.ok === false) return { ok: false, code: r.error?.code, message: r.error?.message };
    return { ok: true, data: r.data ?? r };
  };
  const stop = async () => {
    if (proc.exitCode !== null || proc.signalCode !== null) return;
    proc.kill("SIGTERM");
    await new Promise((r) => proc.on("exit", r));
  };
  return { api, call, stop, proc };
}

async function setupUsers(api) {
  const setup = await api("auth.setupFirstAdmin", { username: "check-admin", password: PASSWORD, displayName: "Check Admin" });
  if (!setup.ok) throw new Error(`first admin failed: ${setup.message}`);
  const login = async (username, password = PASSWORD) => {
    const r = await api("auth.login", { username, password });
    return r.ok ? r.data.sessionId : null;
  };
  const admin = await login("check-admin");
  for (const [username, roles] of [
    ["op1", ["Network Engineer-Operator"]],
    ["appr1", ["Approver"]],
    ["ro1", ["Read-Only"]],
  ]) {
    await api("users.create", { sessionId: admin, username, password: PASSWORD, displayName: username, roles });
  }
  return { admin, op: await login("op1"), appr: await login("appr1"), ro: await login("ro1") };
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const iso = (d) => d.toISOString().replace(/\.\d{3}Z$/, "Z");
const futureTs = () => iso(new Date(Date.now() + 60 * 60 * 1000));
const sha256Hex = (bytes) => createHash("sha256").update(bytes).digest("hex");

async function eventsOf(api, admin, eventType) {
  const res = await api("events.list", { sessionId: admin, eventType, limit: 200 });
  return res.ok ? (res.data.events ?? []) : [];
}
const hasEvent = async (api, admin, eventType) => (await eventsOf(api, admin, eventType)).length > 0;

function fullChangeParams(op, ciId) {
  const now = Date.now();
  return {
    sessionId: op,
    title: "Replace core firewall rule set",
    description: "Tighten ingress rules on the core firewall.",
    changeType: "normal",
    riskLevel: "medium",
    riskAssessment: "Blast radius: core firewall; rollback via saved config.",
    impactAssessment: "Brief traffic interruption possible during apply.",
    implementationPlan: "1. Backup config. 2. Apply rules. 3. Verify traffic.",
    verificationPlan: "Check rule hit counts and test traffic.",
    backoutPlan: "Restore the saved config and verify.",
    configurationItemIds: [ciId],
    scheduledStart: iso(new Date(now - 60 * 60 * 1000)),
    scheduledEnd: iso(new Date(now + 3 * 60 * 60 * 1000)),
    windowTimezone: "UTC",
    steps: [
      { title: "Back up firewall config", ciId, action: "backup", expectedOutcome: "backup stored" },
      { title: "Apply new rule set", ciId, action: "apply rules", expectedOutcome: "rules active" },
    ],
  };
}

// ---------------------------------------------------------------------------
// Part A — schema v18, all 37 methods, real job, evidence, permissions
// ---------------------------------------------------------------------------
console.log("Part A — schema v18, 37 relay methods, real job via fake worker");
const dirA = mkdtempSync(join(tmpdir(), "molecule-step16-verify-"));
const engA = startEngine(dirA);
try {
  const ping = await engA.api("app.ping");
  ok("app.ping", ping.ok === true);
  const { admin, op, appr, ro } = await setupUsers(engA.api);
  ok("first admin + operator + approver + read-only logins", Boolean(admin && op && appr && ro));

  // --- Schema v18 ---
  const schemas = await engA.api("events.schema.list", { sessionId: admin });
  const schemaList = schemas.ok ? schemas.data : [];
  ok("event registry holds 424 types (168 baseline + 181 v17 + 58 v18 + 16 v19 + 1 v20)", schemas.ok && schemaList.length === 424, `${schemaList.length} types`);
  for (const ev of ["molecule.relay.job.created", "molecule.relay.group_created", "molecule.relay.evidence_stored", "molecule.relay.worker_crashed", "itsm.cmdb.endpoint_created", "itsm.cmdb.device_credential_suspended"]) {
    ok(`v18 event registered: ${ev}`, schemaList.some((s) => s.eventType === ev && s.schemaId === `${ev}/v1`));
  }
  {
    const db = new DatabaseSync(join(dirA, "molecule.db"), { readOnly: true });
    const maxVer = db.prepare("SELECT MAX(version) AS v FROM schema_migrations").get().v;
    ok("schema_migrations latest version is 24", maxVer === 24, `v${maxVer}`);
    for (const table of ["relay_jobs", "relay_groups", "relay_group_members", "relays", "relay_host_keys", "device_endpoints", "device_platform_facts", "device_credentials", "device_platform_capabilities", "device_evidence"]) {
      const row = db.prepare("SELECT COUNT(*) AS n FROM sqlite_master WHERE type = 'table' AND name = ?").get(table);
      ok(`v18 table exists: ${table}`, row.n === 1);
    }
    const grants = db.prepare("SELECT COUNT(*) AS n FROM role_permissions WHERE permission LIKE 'relay:%'").get().n;
    ok("relay:* permission grants seeded", grants >= 5, `${grants} grants`);
    db.close();
  }
  const healthList = await engA.api("health.list", { sessionId: admin });
  ok("health.list includes a relay-worker entry", healthList.ok && healthList.data.some((e) => e.service === "relay-worker"));

  // --- Lab fixture: CI + lab group + endpoint + facts + credential + host key ---
  const ci = await engA.api("itsm.cmdb.createCi", { sessionId: op, ciClass: "switch", name: "sw-lab-01", ownerId: "op1", attributes: { managementIp: "10.0.99.1" } });
  ok("lab CI created", ci.ok, ci.message ?? "");
  const ciId = ci.data.id;
  const group = await engA.api("relay.group.create", { sessionId: admin, name: "lab-sw-01", rolloutStage: "canary", labOnly: true });
  ok("relay.group.create (lab-only)", group.ok && group.data.rolloutStage === "canary" && group.data.labOnly === true, group.message ?? "");
  const groupId = group.data.id;
  const addMember = await engA.api("relay.group.addMember", { sessionId: admin, groupId, ciId });
  ok("relay.group.addMember", addMember.ok && addMember.data.memberCount === 1, addMember.message ?? "");
  const endpoint = await engA.api("relay.endpoint.create", { sessionId: admin, ciId, kind: "ssh", address: "10.0.99.1", port: 22, transport: "ssh", isPrimary: true });
  ok("relay.endpoint.create", endpoint.ok && endpoint.data.state === "active", endpoint.message ?? "");
  const endpointId = endpoint.data.id;
  const facts = await engA.api("relay.device.setPlatformFacts", { sessionId: admin, ciId, platform: "ios-xe", platformVersion: "17.9.1", model: "PRE-SET-MODEL", serial: "PRE-SET-SERIAL", source: "manual", confidence: "unverified" });
  ok("relay.device.setPlatformFacts", facts.ok && facts.data.facts.model === "PRE-SET-MODEL", facts.message ?? "");
  const cred = await engA.api("relay.device.setCredential", { sessionId: admin, ciId, endpointId, kind: "password", privilege: "read-only", username: "labuser", value: "lab-secret-password" });
  ok("relay.device.setCredential (reference only, value never returned)", cred.ok && Boolean(cred.data.credentialRef) && !("value" in cred.data) && !("password" in cred.data), cred.message ?? "");
  const credentialId = cred.data.id;
  const hostkey = await engA.api("relay.hostkey.trust", { sessionId: admin, host: "10.0.99.1", fingerprint: "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", endpointId });
  ok("relay.hostkey.trust", hostkey.ok && hostkey.data.host === "10.0.99.1" && hostkey.data.fingerprint.startsWith("SHA256:"), hostkey.message ?? "");
  const hostkeyId = hostkey.data.id;

  // --- Health before any job: worker installed, not started ---
  const health0 = await engA.api("relay.health", { sessionId: admin });
  ok("relay.health before any job: worker stopped, runtime bundled", health0.ok && health0.data.worker.state === "stopped" && health0.data.runtime.state === "bundled", JSON.stringify(health0.data?.worker ?? health0.message));

  // --- Read paths (empty / seeded state) ---
  const caps = await engA.api("relay.platform.listCapabilities", { sessionId: admin, platform: "ios-xe" });
  ok("relay.platform.listCapabilities (ios-xe seed row, 6 capabilities)", caps.ok && Array.isArray(caps.data) && caps.data.length === 6, `${caps.data?.length ?? caps.message} entries`);
  const groups = await engA.api("relay.group.list", { sessionId: admin });
  ok("relay.group.list returns a bare array", groups.ok && Array.isArray(groups.data) && groups.data.length === 1);
  const groupGet = await engA.api("relay.group.get", { sessionId: admin, groupId });
  ok("relay.group.get", groupGet.ok && groupGet.data.id === groupId);
  const nodes0 = await engA.api("relay.node.list", { sessionId: admin });
  ok("relay.node.list returns a bare array (empty)", nodes0.ok && Array.isArray(nodes0.data) && nodes0.data.length === 0);
  const keys = await engA.api("relay.hostkey.list", { sessionId: admin });
  ok("relay.hostkey.list returns a bare array", keys.ok && Array.isArray(keys.data) && keys.data.length === 1);
  const endpoints = await engA.api("relay.endpoint.list", { sessionId: admin, ciId });
  ok("relay.endpoint.list returns a bare array", endpoints.ok && Array.isArray(endpoints.data) && endpoints.data.length === 1);
  const endpointGet = await engA.api("relay.endpoint.get", { sessionId: admin, endpointId });
  ok("relay.endpoint.get", endpointGet.ok && endpointGet.data.id === endpointId);
  const factsGet = await engA.api("relay.device.getPlatformFacts", { sessionId: admin, ciId });
  ok("relay.device.getPlatformFacts", factsGet.ok && factsGet.data.platform === "ios-xe");
  const creds = await engA.api("relay.device.listCredentials", { sessionId: admin, ciId });
  ok("relay.device.listCredentials returns a bare array (references only)", creds.ok && Array.isArray(creds.data) && creds.data.length === 1 && !("value" in creds.data[0]));
  const ev0 = await engA.api("relay.evidence.list", { sessionId: admin });
  ok("relay.evidence.list returns {evidence, total} (empty)", ev0.ok && Array.isArray(ev0.data.evidence) && ev0.data.total === 0);
  const jobs0 = await engA.api("relay.job.list", { sessionId: admin });
  ok("relay.job.list returns {jobs, total} (empty)", jobs0.ok && Array.isArray(jobs0.data.jobs) && jobs0.data.total === 0);

  // --- Nodes: register / get / suspend / revoke ---
  const node = await engA.api("relay.node.register", { sessionId: admin, groupId, displayName: "relay-node-1", version: "16.0.0" });
  ok("relay.node.register", node.ok && node.data.state === "enrolled", node.message ?? "");
  const nodeId = node.data.id;
  const nodeGet = await engA.api("relay.node.get", { sessionId: admin, nodeId });
  ok("relay.node.get", nodeGet.ok && nodeGet.data.id === nodeId);
  const nodeList = await engA.api("relay.node.list", { sessionId: admin, groupId });
  ok("relay.node.list (group filter)", nodeList.ok && nodeList.data.length === 1);
  const nodeSusp = await engA.api("relay.node.suspend", { sessionId: admin, nodeId });
  ok("relay.node.suspend", nodeSusp.ok && nodeSusp.data.state === "suspended", nodeSusp.message ?? "");
  const nodeRev = await engA.api("relay.node.revoke", { sessionId: admin, nodeId });
  ok("relay.node.revoke", nodeRev.ok && nodeRev.data.state === "revoked", nodeRev.message ?? "");

  // --- Permissions (before any job runs) ---
  const opSubmit = await engA.api("relay.job.submit", { sessionId: op, capability: "inventory.collect", targetCiId: ciId, groupId });
  ok("Operator cannot submit (relay:submit is Admin-only)", !opSubmit.ok && opSubmit.code === "PERMISSION_DENIED", opSubmit.code ?? "");
  const roTrust = await engA.api("relay.hostkey.trust", { sessionId: ro, host: "10.0.99.1", fingerprint: "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", endpointId });
  ok("Read-Only cannot trust host keys", !roTrust.ok && roTrust.code === "PERMISSION_DENIED", roTrust.code ?? "");
  const roEv = await engA.api("relay.evidence.list", { sessionId: ro });
  ok("Read-Only cannot read evidence", !roEv.ok && roEv.code === "PERMISSION_DENIED", roEv.code ?? "");
  const apprHealth = await engA.api("relay.health", { sessionId: appr });
  ok("Approver cannot read relay at all", !apprHealth.ok && apprHealth.code === "PERMISSION_DENIED", apprHealth.code ?? "");

  // --- Refusals create no job row ---
  const prodCi = await engA.api("itsm.cmdb.createCi", { sessionId: op, ciClass: "switch", name: "sw-prod-01", ownerId: "op1", attributes: { managementIp: "10.0.99.9" } });
  const prodGroup = await engA.api("relay.group.create", { sessionId: admin, name: "prod-group", rolloutStage: "canary", labOnly: false });
  await engA.api("relay.group.addMember", { sessionId: admin, groupId: prodGroup.data.id, ciId: prodCi.data.id });
  const notLab = await engA.api("relay.job.submit", { sessionId: admin, capability: "inventory.collect", targetCiId: prodCi.data.id, groupId: prodGroup.data.id });
  ok("non-lab group submit refused (NOT_LAB_GROUP)", !notLab.ok && notLab.code === "VALIDATION_FAILED" && (notLab.message ?? "").includes("NOT_LAB_GROUP"), notLab.message ?? "");
  const noGroup = await engA.api("itsm.cmdb.createCi", { sessionId: op, ciClass: "switch", name: "sw-orphan-01", ownerId: "op1", attributes: { managementIp: "10.0.99.10" } });
  const noGroupSubmit = await engA.api("relay.job.submit", { sessionId: admin, capability: "inventory.collect", targetCiId: noGroup.data.id });
  ok("CI in no group refused (NO_RELAY_GROUP)", !noGroupSubmit.ok && (noGroupSubmit.message ?? "").includes("NO_RELAY_GROUP"), noGroupSubmit.message ?? "");
  const badCap = await engA.api("relay.job.submit", { sessionId: admin, capability: "config.apply", targetCiId: ciId, groupId });
  ok("undispatched capability refused (UNSUPPORTED_CAPABILITY)", !badCap.ok && badCap.code === "UNSUPPORTED_CAPABILITY", badCap.code ?? "");

  // --- Real job via the fake worker ---
  const job = await engA.api("relay.job.submit", { sessionId: admin, capability: "inventory.collect", targetCiId: ciId, groupId, idempotencyKey: "step16-verify-1" });
  ok("relay.job.submit inventory.collect (real job via fake worker)", job.ok && job.data.state === "closed", job.message ?? JSON.stringify(job.data ?? ""));
  const jobId = job.data?.jobId;
  const health1 = await engA.api("relay.health", { sessionId: admin });
  ok("relay.health after the job: worker running", health1.ok && health1.data.worker.state === "running", JSON.stringify(health1.data?.worker ?? health1.message));
  const detail = await engA.api("relay.job.get", { sessionId: admin, jobId });
  ok("relay.job.get", detail.ok && detail.data.job.jobId === jobId, detail.message ?? "");
  const target = detail.data?.targets?.[0];
  ok("job target completed", target?.status === "completed" && target?.ciId === ciId, JSON.stringify(target ?? detail.message));
  const eventKinds = (detail.data?.events ?? []).map((e) => e.eventType);
  for (const want of ["molecule.relay.job.created", "molecule.relay.job.validated", "molecule.relay.job.dispatched", "molecule.relay.job.acknowledged", "molecule.relay.job.started", "molecule.relay.job.completed", "molecule.relay.job.evaluated", "molecule.relay.job.closed"]) {
    ok(`job event emitted: ${want}`, eventKinds.includes(want));
  }
  ok("job.created event in the outbox stream", await hasEvent(engA.api, admin, "molecule.relay.job.created"));
  ok("evidence_stored event in the outbox stream", await hasEvent(engA.api, admin, "molecule.relay.evidence_stored"));

  // --- Platform facts updated from the worker's facts ---
  const factsAfter = await engA.api("relay.device.getPlatformFacts", { sessionId: admin, ciId });
  ok("platform facts updated from the worker (model DRN-9300)", factsAfter.ok && factsAfter.data.facts.model === "DRN-9300" && factsAfter.data.facts.serial === "FAKE-SERIAL-001", JSON.stringify(factsAfter.data?.facts ?? factsAfter.message));
  ok("platform facts source inventory.collect, single-source", factsAfter.data.facts.source === "inventory.collect" && factsAfter.data.facts.confidence === "single-source");

  // --- compareBaseline: stored facts match the job's facts ---
  const baseline = await engA.api("relay.device.compareBaseline", { sessionId: admin, ciId });
  ok("relay.device.compareBaseline matches after inventory.collect", baseline.ok && baseline.data.matches === true && baseline.data.differences.length === 0, JSON.stringify(baseline.data ?? baseline.message));
  await engA.api("relay.device.setPlatformFacts", { sessionId: admin, ciId, platform: "ios-xe", platformVersion: "17.9.1", model: "CHANGED-MODEL", serial: "PRE-SET-SERIAL", source: "manual", confidence: "unverified" });
  const baseline2 = await engA.api("relay.device.compareBaseline", { sessionId: admin, ciId });
  ok("compareBaseline reports a drifted model", baseline2.ok && baseline2.data.matches === false && baseline2.data.differences.some((d) => d.field === "model"), JSON.stringify(baseline2.data ?? baseline2.message));

  // --- Evidence: hash match via API content AND the stored file ---
  const refs = target?.evidenceRefs ?? [];
  ok("job target carries evidence", refs.length >= 1, `${refs.length} refs`);
  const evidenceId = refs[0];
  const ev = await engA.api("relay.evidence.get", { sessionId: admin, evidenceId });
  ok("relay.evidence.get", ev.ok && typeof ev.data.content === "string" && ev.data.content.includes("inventory.collect"), ev.message ?? "");
  const sha = ev.data.sha256;
  ok("evidence content hash matches the reported sha256", sha256Hex(Buffer.from(ev.data.content, "utf8")) === sha);
  const storedPath = join(dirA, "evidence", sha.slice(0, 2), sha);
  ok("evidence stored content-addressed on disk", existsSync(storedPath));
  ok("stored file hash matches the reported sha256", sha256Hex(readFileSync(storedPath)) === sha);
  const chunk = await engA.api("relay.evidence.getChunk", { sessionId: admin, evidenceId, offset: 0, length: 64 });
  ok("relay.evidence.getChunk returns base64 for the first bytes", chunk.ok && chunk.data.length > 0 && Buffer.from(chunk.data.base64, "base64").toString("utf8") === ev.data.content.slice(0, chunk.data.length), chunk.message ?? "");
  const evList = await engA.api("relay.evidence.list", { sessionId: admin, jobId });
  ok("relay.evidence.list (job filter)", evList.ok && evList.data.total === 1);

  // --- Cancel a terminal job: no-op returning the job ---
  const cancelled = await engA.api("relay.job.cancel", { sessionId: admin, jobId, reason: "no longer needed" });
  ok("relay.job.cancel on a closed job is a no-op", cancelled.ok && cancelled.data.jobId === jobId && cancelled.data.state === "closed", cancelled.message ?? "");
  const cancelNoReason = await engA.api("relay.job.cancel", { sessionId: admin, jobId });
  ok("relay.job.cancel without a reason is refused", !cancelNoReason.ok && cancelNoReason.code === "VALIDATION_FAILED", cancelNoReason.code ?? "");

  // --- Host key rotate ---
  const rotated = await engA.api("relay.hostkey.rotate", { sessionId: admin, endpointId, fingerprint: "SHA256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=" });
  ok("relay.hostkey.rotate", rotated.ok && rotated.data.fingerprint.startsWith("SHA256:BBBB"), rotated.message ?? "");
  const keysAfter = await engA.api("relay.hostkey.list", { sessionId: admin, endpointId });
  ok("old host key revoked after rotate (one trusted key)", keysAfter.ok && keysAfter.data.length === 1 && keysAfter.data[0].id === rotated.data.id);

  // --- Endpoint update / retire (second endpoint, the job's stays) ---
  const ep2 = await engA.api("relay.endpoint.create", { sessionId: admin, ciId, kind: "ssh", address: "10.0.99.2", port: 2222, transport: "ssh" });
  ok("second endpoint created", ep2.ok, ep2.message ?? "");
  const ep2Upd = await engA.api("relay.endpoint.update", { sessionId: admin, endpointId: ep2.data.id, port: 2202 });
  ok("relay.endpoint.update", ep2Upd.ok && ep2Upd.data.port === 2202, ep2Upd.message ?? "");
  const ep2Ret = await engA.api("relay.endpoint.retire", { sessionId: admin, endpointId: ep2.data.id });
  ok("relay.endpoint.retire", ep2Ret.ok && ep2Ret.data.state === "retired", ep2Ret.message ?? "");

  // --- Capabilities: set + list ---
  const setCap = await engA.api("relay.platform.setCapability", { sessionId: admin, platform: "ios-xe", capability: "dry_run", supported: true });
  ok("relay.platform.setCapability", setCap.ok && setCap.data.supported === true, setCap.message ?? "");
  const capsAfter = await engA.api("relay.platform.listCapabilities", { sessionId: admin, platform: "ios-xe" });
  ok("dry_run reports supported after setCapability", capsAfter.ok && capsAfter.data.some((c) => c.capability === "dry_run" && c.supported === true));
  const badCapName = await engA.api("relay.platform.setCapability", { sessionId: admin, platform: "ios-xe", capability: "nope", supported: true });
  ok("unknown capability name refused", !badCapName.ok && badCapName.code === "VALIDATION_FAILED", badCapName.code ?? "");

  // --- Group member remove / suspend / revoke (second group) ---
  const group2 = await engA.api("relay.group.create", { sessionId: admin, name: "lab-group-2", rolloutStage: "canary", labOnly: true });
  const addToOther = await engA.api("relay.group.addMember", { sessionId: admin, groupId: group2.data.id, ciId });
  ok("adding a CI that is already in another group is refused (one group per device)", !addToOther.ok && addToOther.code === "VALIDATION_FAILED", addToOther.code ?? "");
  const removeOther = await engA.api("relay.group.removeMember", { sessionId: admin, groupId: group2.data.id, ciId });
  ok("removing a non-member is refused", !removeOther.ok && removeOther.code === "VALIDATION_FAILED", removeOther.code ?? "");
  const susp = await engA.api("relay.group.suspend", { sessionId: admin, groupId: group2.data.id });
  ok("relay.group.suspend", susp.ok && susp.data.state === "suspended", susp.message ?? "");
  const rev = await engA.api("relay.group.revoke", { sessionId: admin, groupId: group2.data.id });
  ok("relay.group.revoke", rev.ok && rev.data.state === "revoked", rev.message ?? "");

  // --- Unknown method refused (JSON-RPC -32601) ---
  const unknown = await engA.call("relay.nope", { sessionId: admin });
  ok("unknown relay method refused with -32601", unknown.error?.code === -32601 && (unknown.error?.message ?? "").includes("Method not found"), JSON.stringify(unknown.error ?? unknown.result));

  // --- Workflow step: approved change + delegation -> real job ---
  const ch = await engA.api("itsm.change.create", fullChangeParams(op, ciId));
  ok("change created for the workflow step", ch.ok, ch.message ?? "");
  const chId = ch.data.id;
  const reqAppr = await engA.api("itsm.change.requestApproval", { sessionId: op, id: chId, version: ch.data.version, policy: { type: "single", deciders: ["appr1"], expiryMinutes: 1440 } });
  ok("change approval requested", reqAppr.ok && reqAppr.data.lifecycleState === "pending-approval");
  const decided = await engA.api("itsm.change.decideApproval", { sessionId: appr, id: chId, decision: "approve", reason: "Reviewed, risk acceptable." });
  ok("change approved", decided.ok && decided.data.lifecycleState === "approved");
  const relayDef = await engA.api("workflow.definition.create", {
    sessionId: admin, id: "wf-relay-step16", name: "Relay step (Step 16)",
    trigger: { eventType: "itsm.change.approved", condition: null },
    steps: [{ key: "submit-relay-job", type: "relay.job.submit", params: { capability: "inventory.collect", ciId }, maxAttempts: 1 }],
  });
  ok("relay workflow definition created", relayDef.ok, relayDef.message ?? "");
  const relayStarted = await engA.api("workflow.start", {
    sessionId: admin, definitionId: "wf-relay-step16", triggerEventId: "evt-relay-step16-1",
    delegation: { executor: "check-admin", changeId: chId, expiresAt: futureTs() },
  });
  ok("workflow relay step completes (real job ran)", relayStarted.ok && relayStarted.data.status === "completed", relayStarted.data?.status ?? relayStarted.message);
  const jobsForCi = await engA.api("relay.job.list", { sessionId: admin, ciId });
  ok("two jobs now exist for the CI (RPC + workflow step)", jobsForCi.ok && jobsForCi.data.total === 2, `${jobsForCi.data?.total ?? jobsForCi.message}`);

  // --- Signal path: waiting instance + linked submit -> signal row ---
  const waitDef = await engA.api("workflow.definition.create", {
    sessionId: admin, id: "wf-relay-wait", name: "Wait for relay result",
    trigger: { eventType: "itsm.incident.created", condition: null },
    steps: [{ key: "wait-result", type: "wait.signal", params: { signalName: "relay-job-result" }, maxAttempts: 1 }],
  });
  ok("wait definition created", waitDef.ok, waitDef.message ?? "");
  const waitStarted = await engA.api("workflow.start", { sessionId: admin, definitionId: "wf-relay-wait", triggerEventId: "evt-relay-wait-1" });
  ok("instance starts waiting on relay-job-result", waitStarted.ok && waitStarted.data.status === "waiting", waitStarted.data?.status ?? waitStarted.message);
  const waitId = waitStarted.data.id;
  const badLink = await engA.api("relay.job.submit", { sessionId: admin, capability: "inventory.collect", targetCiId: ciId, groupId, workflowInstanceId: "wf-missing" });
  ok("linking to a missing instance is refused", !badLink.ok && (badLink.message ?? "").includes("names no workflow instance"), badLink.message ?? "");
  const linkedJob = await engA.api("relay.job.submit", { sessionId: admin, capability: "config.fetch", targetCiId: ciId, groupId, workflowInstanceId: waitId, idempotencyKey: "step16-verify-2" });
  ok("linked job runs (config.fetch)", linkedJob.ok && linkedJob.data.state === "closed", linkedJob.message ?? "");
  {
    const db = new DatabaseSync(join(dirA, "molecule.db"), { readOnly: true });
    const sig = db.prepare("SELECT name, payload_json AS payload, consumed FROM workflow_signals WHERE instance_id = ?").get(waitId);
    ok("relay-job-result signal row delivered to the waiting instance", Boolean(sig) && sig.name === "relay-job-result" && sig.consumed === 0, JSON.stringify(sig ?? null));
    const payload = sig ? JSON.parse(sig.payload) : {};
    ok("signal payload names the finished job", payload.jobId === linkedJob.data.jobId && payload.status === "closed");
    const instances = db.prepare("SELECT COUNT(*) AS n FROM workflow_instances").get().n;
    ok("no new instance started by the job result (no trigger hop)", instances === 2, `${instances} instances`);
    db.close();
  }
  const consumed = await engA.api("workflow.signal", { sessionId: admin, instanceId: waitId, name: "relay-job-result", payload: {} });
  ok("consuming the signal completes the waiting instance", consumed.ok && consumed.data.status === "completed", consumed.data?.status ?? consumed.message);

  // --- Credential revoke (after the jobs: resolve_target only
  // uses active credentials, so revoking earlier would break the
  // workflow/signal jobs above) ---
  const credRev = await engA.api("relay.device.revokeCredential", { sessionId: admin, credentialId });
  ok("relay.device.revokeCredential", credRev.ok && credRev.data.state === "revoked", credRev.message ?? "");
  const credsAfter = await engA.api("relay.device.listCredentials", { sessionId: admin, ciId });
  ok("revoked credential still listed (references only)", credsAfter.ok && credsAfter.data.length === 1 && credsAfter.data[0].state === "revoked");

  // --- Evidence delete (soft-delete; the later jobs' evidence
  // stays listed, so the check filters by the first job) ---
  const evDel = await engA.api("relay.evidence.delete", { sessionId: admin, evidenceId });
  ok("relay.evidence.delete", evDel.ok && evDel.data.deleted === true, evDel.message ?? "");
  const evListAfter = await engA.api("relay.evidence.list", { sessionId: admin, jobId });
  ok("deleted evidence no longer listed for its job", evListAfter.ok && evListAfter.data.total === 0);

  // --- Audit chain validity ---
  const verify = await engA.api("audit.verifyChain", { sessionId: admin });
  ok("audit chain verifies", verify.ok && verify.data.valid === true, JSON.stringify(verify.data ?? verify.message));

  await engA.stop();
} catch (e) {
  console.error(`[step16-verify] Part A threw: ${e.stack ?? e}`);
  failures += 1;
  await engA.stop();
} finally {
  rmSync(dirA, { recursive: true, force: true });
}

console.log(`\nStep 16 verify: ${passes} passed, ${failures} failed.`);
if (failures > 0) process.exit(1);
console.log("Step 16 verify: all checks passed.");
