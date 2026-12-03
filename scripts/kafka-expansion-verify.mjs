/**
 * Kafka-expansion verification driver (scripts/kafka-expansion-verify.mjs).
 *
 * Engine-only: drives the BUILT binary over stdio JSON-RPC with a fresh
 * throwaway data dir. Covers: migration v17 on a fresh DB (schema
 * version 17, 349 registry rows, 3 new nullable outbox envelope
 * columns); the machine-checkable catalogue (502 entries: 349
 * registered + 153 §5 proposed, counts agree with the live registry);
 * the 4 audit drops absent and §5 names unregistered; unknown event
 * type / unsupported version refused; the 9 wired emissions
 * (session_created, sla.paused/resumed, knowledge submitted_for_review /
 * feedback_recorded / expired / archived, approval.delegated,
 * integration.instance_updated) appearing in the outbox; step_skipped
 * never emitted (OPEN-14-5); replay idempotence (same event_ids).
 *
 * STEP 16 UPDATE (2026-12-02): migration v18 registers 58 relay
 * event types (registry 349 -> 424; catalogue 502 -> 549 entries:
 * 424 registered + 125 §5 proposed — 28 formerly-proposed relay
 * events are now registered, so the proposed count falls 153 -> 125
 * and `molecule.relay.job.created` moves from the §5-proposed list
 * to registered). The assertions below track the Step 16 numbers;
 * the expansion's own guarantees (4 audit drops absent, unknown /
 * unsupported-version refused, the 9 wired emissions, step_skipped
 * never emitted, replay idempotence) are unchanged.
 *
 * Topic mapping is NOT asserted here: no IPC method exposes a topic,
 * so the mapping is asserted by the Rust unit test
 * `kafka::tests::catalogue_matches_registry_and_topics`, which calls
 * topic_for() directly and fails on any registry/catalogue divergence.
 * This script checks the catalogue file's topics agree with the
 * expected topic names for the wired events (file-level check only).
 *
 * Usage: node scripts/kafka-expansion-verify.mjs
 * Exits 0 only when every check passes. No real tenants, no real
 * credentials, no network beyond loopback. All temp dirs are removed
 * on exit; no stray processes are left running.
 */
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, copyFileSync, mkdirSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import readline from "node:readline";
import { DatabaseSync } from "node:sqlite";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const RELEASE_BIN = join(ROOT, "rust", "target", "release", "molecule-engine");
const ENGINE = join(ROOT, "dist", "engine", "molecule-engine");
const PASSWORD = "CheckPass123!Step14";

let failures = 0;
let passes = 0;
const ok = (name, cond, detail = "") => {
  console.log(`  [${cond ? "PASS" : "FAIL"}] ${name}${detail ? ` — ${detail}` : ""}`);
  if (cond) passes += 1;
  else failures += 1;
};

if (!existsSync(RELEASE_BIN)) {
  console.error(`[kafka-expansion-verify] release binary missing: ${RELEASE_BIN} — run cargo build --release in rust/ first.`);
  process.exit(1);
}
mkdirSync(join(ROOT, "dist", "engine"), { recursive: true });
copyFileSync(RELEASE_BIN, ENGINE);

// ---------------------------------------------------------------------------
// Engine stdio client (mirrors scripts/step14-verify.mjs)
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
  return { api, stop, proc };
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

async function eventsOf(api, admin, eventType) {
  const res = await api("events.list", { sessionId: admin, eventType, limit: 200 });
  return res.ok ? (res.data.events ?? []) : [];
}
const hasEvent = async (api, admin, eventType) => (await eventsOf(api, admin, eventType)).length > 0;

console.log("Kafka expansion verify — engine checklist (fresh throwaway data dir)");
const dirA = mkdtempSync(join(tmpdir(), "molecule-kafka-exp-verify-"));
const engA = startEngine(dirA);
try {
  const ping = await engA.api("app.ping");
  ok("app.ping", ping.ok === true);
  const { admin, op, appr } = await setupUsers(engA.api);
  ok("first admin + operator + approver + read-only logins", Boolean(admin && op && appr));

  // --- Registry: 424 types (349 expansion baseline + 58 Step 16 relay + 16 Step 17 checks + 1 Step 17 release rotation), drops absent, §5 unregistered ---
  const schemas = await engA.api("events.schema.list", { sessionId: admin });
  const schemaList = schemas.ok ? schemas.data : [];
  ok("event registry holds 424 types at v1 (168 baseline + 181 expansion + 58 Step 16 relay + 16 Step 17 checks + 1 Step 17 release rotation)", schemas.ok && schemaList.length === 424, `${schemaList.length} types`);
  for (const t of ["itsm.sla.paused", "itsm.knowledge.submitted_for_review", "molecule.security.session_created", "itsm.approval.delegated", "itsm.integration.instance_updated", "molecule.workflow.step_skipped", "itsm.sync.batch_started", "itsm.catalog.item.published"]) {
    ok(`${t} registered at v1`, schemaList.some((s) => s.eventType === t && s.schemaId === `${t}/v1`));
  }
  for (const dropped of ["itsm.cmdb.ci.discovered", "itsm.cmdb.ci.reconciliation_conflict", "itsm.sync.record_quarantined", "itsm.customfield.definition_deprecated"]) {
    const got = await engA.api("events.schema.get", { sessionId: admin, eventType: dropped });
    ok(`audit drop ${dropped} is not registered`, !got.ok && got.code === "VALIDATION_FAILED", got.code ?? "");
  }
  for (const proposed of ["molecule.discovery.run.started", "itsm.asset.created"]) {
    const got = await engA.api("events.schema.get", { sessionId: admin, eventType: proposed });
    ok(`§5 proposed ${proposed} is catalogue-only, not registered`, !got.ok && got.code === "VALIDATION_FAILED", got.code ?? "");
  }
  ok("§5-proposed molecule.relay.job.created is REGISTERED in Step 16 (v18)", schemaList.some((s) => s.eventType === "molecule.relay.job.created" && s.schemaId === "molecule.relay.job.created/v1"));

  // --- Schema compatibility: unknown type / unsupported version refused ---
  const unknown = await engA.api("events.schema.get", { sessionId: admin, eventType: "itsm.incident.nope" });
  ok("unknown event type refused", !unknown.ok && unknown.code === "VALIDATION_FAILED", unknown.code ?? "");
  const v2 = await engA.api("events.schema.get", { sessionId: admin, eventType: "itsm.sla.paused", version: 2 });
  ok("unsupported schema version refused", !v2.ok && v2.code === "VALIDATION_FAILED", v2.code ?? "");

  // --- Catalogue file counts agree with the live registry ---
  const catalogue = JSON.parse(readFileSync(join(ROOT, "rust", "event_catalogue.json"), "utf8"));
  ok("catalogue file holds 549 entries", catalogue.length === 549, `${catalogue.length} entries`);
  ok("catalogue holds 125 proposed §5 entries", catalogue.filter((e) => e.emission_status === "proposed").length === 125);
  ok("catalogue registered entries match the live registry count", catalogue.filter((e) => e.emission_status !== "proposed").length === schemaList.length);
  ok("catalogue has no local_only entries", catalogue.every((e) => e.local_only === false));
  const expectedTopics = {
    "molecule.security.session_created": "molecule.security.events.v1",
    "itsm.sla.paused": "molecule.itsm.sla.v1",
    "itsm.knowledge.submitted_for_review": "molecule.itsm.knowledge.v1",
    "itsm.approval.delegated": "molecule.itsm.approvals.v1",
    "itsm.integration.instance_updated": "molecule.itsm.integrations.v1",
  };
  const byEvent = Object.fromEntries(catalogue.map((e) => [e.event, e]));
  ok(
    "catalogue topics for the wired events match the expected topics (topic_for itself is asserted by the Rust unit test)",
    Object.entries(expectedTopics).every(([ev, topic]) => byEvent[ev]?.topic === topic),
  );

  // --- Wired emission: session_created (4 logins in setupUsers) ---
  const sessions = await eventsOf(engA.api, admin, "molecule.security.session_created");
  ok("molecule.security.session_created emitted once per login", sessions.length === 4, `${sessions.length} events`);
  const one = sessions[0] ? await engA.api("events.get", { sessionId: admin, eventId: sessions[0].event_id }) : { ok: false };
  ok("outbox envelope carries the new v17 fields (null when unset)", one.ok && "trace_id" in one.data && "idempotency_key" in one.data && "data_classification" in one.data && one.data.trace_id === null && one.data.idempotency_key === null && one.data.data_classification === null, JSON.stringify(one.data ?? one.message));

  // --- Wired emission: SLA pause / resume ---
  const inc = await engA.api("itsm.incident.create", { sessionId: op, title: "P1 outage", description: "Core down.", category: "network.link-down", impact: 1, urgency: 1 });
  ok("incident created for SLA test", inc.ok, inc.message ?? "");
  await engA.api("itsm.sla.evaluate", { sessionId: op, entityType: "incident", entityId: inc.data.id });
  const paused = await engA.api("itsm.sla.pause", { sessionId: admin, entityType: "incident", entityId: inc.data.id, reason: "Waiting on the vendor." });
  ok("SLA pause succeeds", paused.ok && paused.data.slaPaused === true, paused.message ?? "");
  ok("itsm.sla.paused appears in the outbox", await hasEvent(engA.api, admin, "itsm.sla.paused"));
  const resumed = await engA.api("itsm.sla.resume", { sessionId: admin, entityType: "incident", entityId: inc.data.id });
  ok("SLA resume succeeds", resumed.ok && resumed.data.slaPaused === false, resumed.message ?? "");
  ok("itsm.sla.resumed appears in the outbox", await hasEvent(engA.api, admin, "itsm.sla.resumed"));

  // --- Wired emission: knowledge lifecycle ---
  const kb = await engA.api("itsm.knowledge.create", { sessionId: op, title: "How to replace a core SFP", body: "1. Move traffic. 2. Replace. 3. Verify.", category: "network" });
  ok("knowledge article created", kb.ok, kb.message ?? "");
  const submitted = await engA.api("itsm.knowledge.submitForReview", { sessionId: op, id: kb.data.id });
  ok("knowledge submitted for review", submitted.ok && submitted.data.state === "review", submitted.data?.state ?? submitted.message);
  ok("itsm.knowledge.submitted_for_review appears in the outbox", await hasEvent(engA.api, admin, "itsm.knowledge.submitted_for_review"));
  const published = await engA.api("itsm.knowledge.publish", { sessionId: op, id: kb.data.id, reviewerId: "appr1" });
  ok("knowledge published", published.ok && published.data.state === "published", published.data?.state ?? published.message);
  const feedback = await engA.api("itsm.knowledge.addFeedback", { sessionId: op, id: kb.data.id, helpful: true });
  ok("knowledge feedback recorded", feedback.ok, feedback.message ?? "");
  ok("itsm.knowledge.feedback_recorded appears in the outbox", await hasEvent(engA.api, admin, "itsm.knowledge.feedback_recorded"));
  const expired = await engA.api("itsm.knowledge.expire", { sessionId: op, id: kb.data.id });
  ok("knowledge expired", expired.ok && expired.data.state === "expired", expired.data?.state ?? expired.message);
  ok("itsm.knowledge.expired appears in the outbox", await hasEvent(engA.api, admin, "itsm.knowledge.expired"));
  const kb2 = await engA.api("itsm.knowledge.create", { sessionId: op, title: "Old runbook", body: "Steps.", category: "network" });
  const archived = await engA.api("itsm.knowledge.archive", { sessionId: op, id: kb2.data.id });
  ok("knowledge archived", archived.ok && archived.data.state === "archived", archived.data?.state ?? archived.message);
  ok("itsm.knowledge.archived appears in the outbox", await hasEvent(engA.api, admin, "itsm.knowledge.archived"));

  // --- Wired emission: approval delegation ---
  const kb3 = await engA.api("itsm.knowledge.create", { sessionId: op, title: "Firewall change runbook", body: "Steps.", category: "network" });
  await engA.api("itsm.knowledge.submitForReview", { sessionId: op, id: kb3.data.id });
  const approval = await engA.api("itsm.knowledge.requestApproval", { sessionId: op, id: kb3.data.id, policy: { type: "single", steps: [{ deciders: { roles: ["Approver"] } }] } });
  ok("approval requested for delegation test", approval.ok, approval.message ?? "");
  const delegated = await engA.api("itsm.approval.decide", { sessionId: admin, approvalId: approval.data.id, delegateTo: "appr1" });
  ok("approval delegated", delegated.ok, delegated.message ?? "");
  ok("itsm.approval.delegated appears in the outbox", await hasEvent(engA.api, admin, "itsm.approval.delegated"));

  // --- Wired emission: integration instance update ---
  const inst = await engA.api("integration.instance.create", { sessionId: admin, adapterKey: "generic-rest", displayName: "Stub ITSM", baseUrl: "http://127.0.0.1:9", apiVersion: "3.2", authMethod: "api-key", allowPlaintextLoopback: true });
  ok("integration instance created", inst.ok, inst.message ?? "");
  ok("itsm.integration.instance_created is NOT emitted (connected already records creation)", !(await hasEvent(engA.api, admin, "itsm.integration.instance_created")));
  const updated = await engA.api("integration.instance.update", { sessionId: admin, instanceId: inst.data.id, displayName: "Renamed stub" });
  ok("integration instance updated", updated.ok, updated.message ?? "");
  ok("itsm.integration.instance_updated appears in the outbox", await hasEvent(engA.api, admin, "itsm.integration.instance_updated"));

  // --- step_skipped is never emitted (OPEN-14-5) ---
  ok("molecule.workflow.step_skipped never appears in the outbox", !(await hasEvent(engA.api, admin, "molecule.workflow.step_skipped")));

  // --- Replay idempotence: same event_ids, no new rows ---
  // Replay only requeues dispatched/failed/dead_letter rows, so
  // dispatch first (kafka deliveries fail retryably — no client —
  // and the rows land in 'failed').
  await engA.api("itsm.outbox.dispatch", { sessionId: admin });
  const before = await engA.api("events.list", { sessionId: admin, aggregateId: inc.data.id, limit: 200 });
  const beforeIds = (before.ok ? before.data.events : []).map((e) => e.event_id).sort();
  ok("incident has outbox events to replay", beforeIds.length > 0, `${beforeIds.length} events`);
  const replayed = await engA.api("itsm.outbox.replay", { sessionId: admin, aggregateId: inc.data.id, reason: "replay after outage (idempotence check)" });
  const replayedIds = (replayed.ok ? replayed.data.replayed : []).slice().sort();
  ok("replay requeues the SAME event_ids", JSON.stringify(replayedIds) === JSON.stringify(beforeIds), `${replayedIds.length} replayed vs ${beforeIds.length} original`);
  const after = await engA.api("events.list", { sessionId: admin, aggregateId: inc.data.id, limit: 200 });
  ok("replay does not duplicate outbox rows", after.ok && after.data.events.length === beforeIds.length, `${after.data?.events?.length ?? "?"} rows`);

  await engA.stop();

  // --- Direct DB checks (engine stopped): schema version + columns ---
  {
    const db = new DatabaseSync(join(dirA, "molecule.db"));
    const maxVersion = db.prepare("SELECT MAX(version) AS v FROM schema_migrations").get().v;
    ok("schema version is 21 (migration v21 applied)", maxVersion === 21, `version ${maxVersion}`);
    const registryCount = db.prepare("SELECT COUNT(*) AS n FROM event_schemas").get().n;
    ok("event_schemas holds 424 rows", registryCount === 424, `${registryCount} rows`);
    for (const col of ["trace_id", "idempotency_key", "data_classification"]) {
      const row = db.prepare("SELECT \"notnull\" AS nn FROM pragma_table_info('itsm_outbox') WHERE name = ?").get(col);
      ok(`itsm_outbox.${col} exists and is nullable`, Boolean(row) && row.nn === 0);
    }
    db.close();
  }
} catch (e) {
  console.error(`[kafka-expansion-verify] threw: ${e.stack ?? e}`);
  failures += 1;
  await engA.stop();
} finally {
  rmSync(dirA, { recursive: true, force: true });
}

console.log(`\nKafka expansion verify: ${passes} passed, ${failures} failed.`);
if (failures > 0) process.exit(1);
console.log("Kafka expansion verify: all checks passed.");
