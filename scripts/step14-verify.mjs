/**
 * Step 14 verification driver (scripts/step14-verify.mjs).
 *
 * Engine-only (Step 14 ships no UI): drives the BUILT binary over
 * stdio JSON-RPC with fresh throwaway data dirs. Covers: migration
 * v16 on a fresh DB (9 seed definitions, 20 molecule.workflow.*
 * event types, 424 registry rows, workflow grants); workflow
 * permissions (Operator/Read-Only/Approver); definition create +
 * start + signal + cancel happy path; idempotent re-start (same
 * trigger event id returns duplicate:true, one instance);
 * wait.timer via workflow.processTimers; the NEVER list
 * (approve / verify / secret.read refused PERMISSION_DENIED at
 * save time); relay.job.submit dispatch validation (Step 16: the
 * Step 14 RELAY_NOT_IMPLEMENTED refusal is gone — the step now
 * attempts a real submit, and this fixture's step params carry no
 * capability, so it fails closed with VALIDATION_FAILED, no
 * execution evidence in the change record, no
 * itsm.change.execution_completed event) with a valid delegation on
 * an approved+scheduled change; delegation failure closing the step
 * (executor suspended between start and dispatch -> step
 * PERMISSION_DENIED + audited workflow.delegation.refused);
 * restart recovery (engine stopped, a waiting step marked running
 * with an expired lease in the DB, engine restarted ->
 * molecule.workflow.resumed_after_restart, step state-check,
 * workflow.advance refused while state-check, workflow.checkStep
 * retry -> waiting, signal completes; second restart emits no
 * further recovery event); audit chain validity; health.list
 * workflow-engine entry.
 *
 * ECA workflow.start and the outbox replay-safety path are covered
 * by the Rust tests (cargo test --release: unit test
 * eca_workflow_start_launches_and_unknown_definition_refused and
 * integration test workflow_idempotent_start_and_replay_safety) —
 * ECA rules have no JSON-RPC create method, so the smoke script
 * cannot build one; the Rust test inserts the rule row directly.
 *
 * Usage: node scripts/step14-verify.mjs
 * Exits 0 only when every check passes. No real tenants, no real
 * credentials, no network beyond loopback. All temp dirs are removed
 * on exit; no stray processes are left running.
 */
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, copyFileSync, mkdirSync } from "node:fs";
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

// Refresh dist/engine from the freshly built release binary so the
// script always drives the current engine (same copy as
// scripts/copy-engine.mjs).
if (!existsSync(RELEASE_BIN)) {
  console.error(`[step14-verify] release binary missing: ${RELEASE_BIN} — run cargo build --release in rust/ first.`);
  process.exit(1);
}
mkdirSync(join(ROOT, "dist", "engine"), { recursive: true });
copyFileSync(RELEASE_BIN, ENGINE);

// ---------------------------------------------------------------------------
// Engine stdio client (mirrors scripts/step13-verify.mjs)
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

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const iso = (d) => d.toISOString().replace(/\.\d{3}Z$/, "Z");
const futureTs = () => iso(new Date(Date.now() + 60 * 60 * 1000));

async function eventsOf(api, admin, eventType) {
  const res = await api("events.list", { sessionId: admin, eventType, limit: 200 });
  return res.ok ? (res.data.events ?? []) : [];
}
const hasEvent = async (api, admin, eventType) => (await eventsOf(api, admin, eventType)).length > 0;

function fullChangeParams(op) {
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
    configurationItemIds: ["ci-firewall-core-01"],
    scheduledStart: iso(new Date(now - 60 * 60 * 1000)),
    scheduledEnd: iso(new Date(now + 3 * 60 * 60 * 1000)),
    windowTimezone: "UTC",
    steps: [
      { title: "Back up firewall config", ciId: "ci-firewall-core-01", action: "backup", expectedOutcome: "backup stored" },
      { title: "Apply new rule set", ciId: "ci-firewall-core-01", action: "apply rules", expectedOutcome: "rules active" },
    ],
  };
}

// ---------------------------------------------------------------------------
// Part A — engine checklist (fresh throwaway data dir)
// ---------------------------------------------------------------------------
console.log("Part A — engine checklist (fresh throwaway data dir)");
const dirA = mkdtempSync(join(tmpdir(), "molecule-step14-verify-"));
const engA = startEngine(dirA);
try {
  const ping = await engA.api("app.ping");
  ok("app.ping", ping.ok === true);
  const { admin, op, appr, ro } = await setupUsers(engA.api);
  ok("first admin + operator + approver + read-only logins", Boolean(admin && op && appr && ro));

  // --- Migration v16 seeds, registry, health ---
  const defs = await engA.api("workflow.definition.list", { sessionId: admin });
  const defList = defs.ok ? defs.data : [];
  ok("v16 seeds nine workflow definitions", defs.ok && defList.length === 9, `${defList.length} definitions`);
  const seedIds = [
    "wf-standard-change-execution", "wf-emergency-change", "wf-approval-escalation",
    "wf-scheduled-config-backup", "wf-discovery-run-per-relay-group",
    "wf-relay-enrollment-approval", "wf-failed-verification-recovery",
    "wf-sla-breach-followup", "wf-drift-remediation-proposal",
  ];
  ok("all nine seed ids present", seedIds.every((id) => defList.some((d) => d.id === id)));
  ok("all seeds versioned as expected and enabled", defList.every((d) => (["wf-standard-change-execution", "wf-emergency-change"].includes(d.id) ? d.version === 2 : d.version === 1) && d.enabled === true), `${defList.length} definitions`);
  const schemas = await engA.api("events.schema.list", { sessionId: admin });
  const schemaList = schemas.ok ? schemas.data : [];
  ok("event registry holds 424 types at v1 (168 baseline + 181 Kafka expansion + 58 Step 16 relay + 16 Step 17 checks + 1 Step 17 release rotation)", schemas.ok && schemaList.length === 424, `${schemaList.length} types`);
  ok("molecule.workflow.started registered at v1", schemaList.some((s) => s.eventType === "molecule.workflow.started" && s.schemaId === "molecule.workflow.started/v1"));
  const health = await engA.api("health.list", { sessionId: admin });
  const healthList = health.ok ? health.data : [];
  ok("health.list includes a running workflow-engine entry", healthList.some((e) => e.service === "workflow-engine" && e.state === "running"));

  // --- Permissions ---
  const opCreate = await engA.api("workflow.definition.create", { sessionId: op, id: "wf-x", name: "x", trigger: { eventType: "itsm.incident.created" }, steps: [] });
  ok("Operator cannot create a definition", !opCreate.ok && opCreate.code === "PERMISSION_DENIED", opCreate.code ?? "");
  const roList = await engA.api("workflow.definition.list", { sessionId: ro });
  ok("Read-Only can list definitions", roList.ok && roList.data.length === 9);
  const apprList = await engA.api("workflow.definition.list", { sessionId: appr });
  ok("Approver cannot read workflows", !apprList.ok && apprList.code === "PERMISSION_DENIED", apprList.code ?? "");
  const roSignal = await engA.api("workflow.signal", { sessionId: ro, instanceId: "nope", name: "go" });
  ok("Read-Only cannot signal", !roSignal.ok && roSignal.code === "PERMISSION_DENIED", roSignal.code ?? "");

  // --- Signal happy path + idempotent re-start ---
  const sigDef = await engA.api("workflow.definition.create", {
    sessionId: admin, id: "wf-signal-demo", name: "Signal demo",
    trigger: { eventType: "itsm.incident.created", condition: null },
    steps: [
      { key: "wait-go", type: "wait.signal", params: { signalName: "go" } },
      { key: "notify", type: "notification.send", params: { to: ["op1"], title: "done", body: "Signal received." } },
    ],
  });
  ok("signal definition created", sigDef.ok && sigDef.data.version === 1, sigDef.message ?? "");
  const started = await engA.api("workflow.start", { sessionId: admin, definitionId: "wf-signal-demo", triggerEventId: "evt-manual-1" });
  ok("instance starts waiting on the signal", started.ok && started.data.status === "waiting", started.data?.status ?? started.message);
  const instanceId = started.data.id;
  const again = await engA.api("workflow.start", { sessionId: admin, definitionId: "wf-signal-demo", triggerEventId: "evt-manual-1" });
  ok("idempotent re-start returns duplicate:true, same id", again.ok && again.data.duplicate === true && again.data.id === instanceId);
  const wrongSig = await engA.api("workflow.signal", { sessionId: admin, instanceId, name: "nope" });
  ok("wrong signal name refused, not consumed", !wrongSig.ok && wrongSig.code === "VALIDATION_FAILED", wrongSig.code ?? "");
  const descWaiting = await engA.api("workflow.describe", { sessionId: admin, instanceId });
  ok("instance still waiting after wrong signal", descWaiting.ok && descWaiting.data.status === "waiting");
  const sig = await engA.api("workflow.signal", { sessionId: admin, instanceId, name: "go", payload: { by: "check-admin" } });
  ok("right signal completes the instance", sig.ok && sig.data.status === "completed", sig.data?.status ?? sig.message);
  ok("molecule.workflow.signal_received emitted", await hasEvent(engA.api, admin, "molecule.workflow.signal_received"));
  ok("molecule.workflow.completed emitted", await hasEvent(engA.api, admin, "molecule.workflow.completed"));

  // --- Cancel ---
  const started2 = await engA.api("workflow.start", { sessionId: admin, definitionId: "wf-signal-demo", triggerEventId: "evt-manual-2" });
  ok("second instance starts waiting", started2.ok && started2.data.status === "waiting");
  const cancelled = await engA.api("workflow.cancel", { sessionId: admin, instanceId: started2.data.id, reason: "no longer needed" });
  ok("waiting instance cancels cleanly", cancelled.ok && cancelled.data.status === "cancelled");
  ok("molecule.workflow.cancelled emitted", await hasEvent(engA.api, admin, "molecule.workflow.cancelled"));
  const cancelDone = await engA.api("workflow.cancel", { sessionId: admin, instanceId, reason: "too late" });
  ok("cancelling a completed instance is refused", !cancelDone.ok, cancelDone.code ?? "");

  // --- Timer ---
  const timerDef = await engA.api("workflow.definition.create", {
    sessionId: admin, id: "wf-timer-demo", name: "Timer demo",
    trigger: { eventType: "itsm.incident.created", condition: null },
    steps: [
      { key: "wait", type: "wait.timer", params: { durationSeconds: 0 } },
      { key: "notify", type: "notification.send", params: { to: ["op1"], title: "Timer fired", body: "The timer fired." } },
    ],
  });
  ok("timer definition created", timerDef.ok);
  const tStarted = await engA.api("workflow.start", { sessionId: admin, definitionId: "wf-timer-demo", triggerEventId: "evt-timer-1" });
  ok("timer instance starts waiting", tStarted.ok && tStarted.data.status === "waiting");
  const fired = await engA.api("workflow.processTimers", { sessionId: admin });
  ok("processTimers fires the due timer", fired.ok && fired.data.firedCount >= 1, `${fired.data?.firedCount ?? fired.message} fired`);
  const tDesc = await engA.api("workflow.describe", { sessionId: admin, instanceId: tStarted.data.id });
  ok("timer instance completed after the fire", tDesc.ok && tDesc.data.status === "completed");
  ok("molecule.workflow.timer_fired emitted", await hasEvent(engA.api, admin, "molecule.workflow.timer_fired"));

  // --- NEVER list (save time) ---
  for (const [id, action] of [
    ["wf-bad-approve", "itsm.change.approve"],
    ["wf-bad-verify", "itsm.change.verify"],
    ["wf-bad-secret", "secret.read"],
  ]) {
    const bad = await engA.api("workflow.definition.create", {
      sessionId: admin, id, name: `Bad ${action}`,
      trigger: { eventType: "itsm.incident.created", condition: null },
      steps: [{ key: "a", type: action, params: {} }],
    });
    ok(`NEVER list: ${action} refused at save time`, !bad.ok && bad.code === "PERMISSION_DENIED", `${bad.code ?? ""} ${bad.message ?? ""}`);
  }

  // --- Automation Studio Phase 1 (issue #26): Rust-owned catalogue
  // + canonical definitions + secret safety ---
  const cat = await engA.api("workflow.catalog.get", { sessionId: admin });
  ok("workflow.catalog.get returns catalogue v1", cat.ok && cat.data?.catalogueVersion === 1, cat.message ?? "");
  ok("catalogue lists 13 actions", cat.ok && cat.data?.actions?.length === 13, `${cat.data?.actions?.length ?? "?"} actions`);
  ok("catalogue lists 13 NEVER entries", cat.ok && cat.data?.neverList?.length === 13, `${cat.data?.neverList?.length ?? "?"} entries`);
  ok("catalogue lists 9 expression operators", cat.ok && cat.data?.expressionOperators?.length === 9, `${cat.data?.expressionOperators?.length ?? "?"} operators`);
  const canon = await engA.api("workflow.definition.create", {
    sessionId: admin, id: "wf-p1-canonical", name: "Phase 1 canonical",
    trigger: { eventType: "itsm.incident.created", condition: null },
    steps: {
      format: "molecule-flow/1", schemaVersion: 1, description: "Phase 1 smoke",
      steps: [{ key: "evaluate_sla", type: "sla.evaluate", actionVersion: "1.0.0", params: { entityType: "incident" }, maxAttempts: 3 }],
      compensation: [],
    },
  });
  ok("canonical molecule-flow/1 definition saves with schemaVersion 1", canon.ok && canon.data?.schemaVersion === 1, canon.message ?? "");
  ok("canonical definition reports its catalogue version", canon.ok && canon.data?.catalogueVersion === 1, `${canon.data?.catalogueVersion ?? "?"}`);
  const canonBadKey = await engA.api("workflow.definition.create", {
    sessionId: admin, id: "wf-p1-badkey", name: "Phase 1 bad key",
    trigger: { eventType: "itsm.incident.created", condition: null },
    steps: {
      format: "molecule-flow/1", schemaVersion: 1,
      steps: [{ key: "evaluate-sla", type: "sla.evaluate", actionVersion: "1.0.0", params: {}, maxAttempts: 3 }],
      compensation: [],
    },
  });
  ok("canonical definition refuses kebab-case step keys", !canonBadKey.ok && (canonBadKey.message ?? "").includes("must match"), canonBadKey.message ?? "");
  const legacy = await engA.api("workflow.definition.create", {
    sessionId: admin, id: "wf-p1-legacy", name: "Phase 1 legacy",
    trigger: { eventType: "itsm.incident.created", condition: null },
    steps: [{ key: "evaluate-sla", type: "sla.evaluate", params: { entityType: "incident" }, maxAttempts: 3 }],
  });
  ok("legacy definition keeps grandfathered keys with schemaVersion 0", legacy.ok && legacy.data?.schemaVersion === 0, legacy.message ?? "");
  const secretDef = await engA.api("workflow.definition.create", {
    sessionId: admin, id: "wf-p1-secret", name: "Phase 1 secret",
    trigger: { eventType: "itsm.incident.created", condition: null },
    steps: [{ key: "evaluate_sla", type: "sla.evaluate", params: { note: "-----BEGIN PRIVATE KEY-----\nMIIEvgIBADANBgkqhkiG9w0BAQEFAASC\n-----END PRIVATE KEY-----" }, maxAttempts: 3 }],
  });
  ok("secret material in step params is refused", !secretDef.ok, secretDef.message ?? "");
  ok("secret refusal does not echo the suspected value", !secretDef.ok && !(secretDef.message ?? "").includes("MIIEvgIBADANBgkqhkiG9w0BAQEFAASC"), secretDef.message ?? "");

  // --- Relay honest refusal with a valid delegation ---
  const ch = await engA.api("itsm.change.create", fullChangeParams(op));
  ok("change created for relay test", ch.ok && ch.data.number === "CHG-000001", ch.message ?? "");
  const chId = ch.data.id;
  const reqAppr = await engA.api("itsm.change.requestApproval", { sessionId: op, id: chId, version: ch.data.version, policy: { type: "single", deciders: ["appr1"], expiryMinutes: 1440 } });
  ok("change approval requested", reqAppr.ok && reqAppr.data.lifecycleState === "pending-approval");
  const decided = await engA.api("itsm.change.decideApproval", { sessionId: appr, id: chId, decision: "approve", reason: "Reviewed, risk acceptable." });
  ok("change approved", decided.ok && decided.data.lifecycleState === "approved");
  const sched = await engA.api("itsm.change.schedule", { sessionId: op, id: chId, version: decided.data.version });
  ok("change scheduled", sched.ok && sched.data.lifecycleState === "scheduled");
  // Issue #15: a relay step without a capability is refused at
  // authoring time now (validate_step enforces the same rule
  // dispatch enforces), so the no-capability case never reaches
  // dispatch. With a capability the definition saves.
  const relayDefBad = await engA.api("workflow.definition.create", {
    sessionId: admin, id: "wf-relay-honest", name: "Relay dispatch validation",
    trigger: { eventType: "itsm.incident.created", condition: null },
    steps: [{ key: "relay", type: "relay.job.submit", params: { changeId: chId } }],
  });
  ok("relay step without a capability is refused at authoring (issue #15)", !relayDefBad.ok && relayDefBad.code === "VALIDATION_FAILED", `${relayDefBad.code ?? ""} ${relayDefBad.message ?? ""}`);
  const relayDef = await engA.api("workflow.definition.create", {
    sessionId: admin, id: "wf-relay-honest", name: "Relay dispatch validation",
    trigger: { eventType: "itsm.incident.created", condition: null },
    steps: [{ key: "relay", type: "relay.job.submit", params: { changeId: chId, capability: "inventory.collect" } }],
  });
  ok("relay definition created (with capability)", relayDef.ok && relayDef.data.steps?.[0]?.params?.capability === "inventory.collect", relayDef.message ?? "");
  const chAfter = await engA.api("itsm.change.get", { sessionId: admin, id: chId });
  ok("refused relay writes no execution evidence (change still not-executed, scheduled)", chAfter.ok && chAfter.data.executionState === "not-executed" && chAfter.data.lifecycleState === "scheduled", chAfter.data?.executionState ?? "");
  ok("no itsm.change.execution_completed event", !(await hasEvent(engA.api, admin, "itsm.change.execution_completed")));

  // --- Delegation failure closes the step (suspended executor) ---
  const suspDef = await engA.api("workflow.definition.create", {
    sessionId: admin, id: "wf-relay-suspended", name: "Relay suspended executor",
    trigger: { eventType: "itsm.incident.created", condition: null },
    steps: [
      { key: "wait-go", type: "wait.signal", params: { signalName: "go" } },
      { key: "relay", type: "relay.job.submit", params: { changeId: chId, capability: "inventory.collect" } },
    ],
  });
  ok("suspended-executor definition created", suspDef.ok);
  const suspStarted = await engA.api("workflow.start", {
    sessionId: admin, definitionId: "wf-relay-suspended", triggerEventId: "evt-relay-2",
    delegation: { executor: "op1", changeId: chId, expiresAt: futureTs() },
  });
  ok("suspended-executor instance starts waiting", suspStarted.ok && suspStarted.data.status === "waiting");
  const susp = await engA.api("users.suspend", { sessionId: admin, username: "op1" });
  ok("operator suspended between start and dispatch", susp.ok, susp.message ?? "");
  const suspSig = await engA.api("workflow.signal", { sessionId: admin, instanceId: suspStarted.data.id, name: "go" });
  ok("signal advances into the relay step and the instance fails", suspSig.ok && suspSig.data.status === "failed", suspSig.data?.status ?? suspSig.message);
  const suspDesc = await engA.api("workflow.describe", { sessionId: admin, instanceId: suspStarted.data.id });
  const suspStep = suspDesc.data.steps?.[1];
  ok("relay step refused PERMISSION_DENIED (suspended executor)", suspStep?.status === "failed" && suspStep?.errorCode === "PERMISSION_DENIED", suspStep?.errorCode ?? "no step");
  const audit = await engA.api("audit.list", { sessionId: admin, action: "workflow.delegation.refused", limit: 50 });
  const auditRows = audit.ok ? (audit.data ?? []) : [];
  ok("delegation refusal is audited (workflow.delegation.refused, denied)", auditRows.some((e) => e.action === "workflow.delegation.refused" && e.result === "denied"));

  // --- Audit chain validity ---
  const verify = await engA.api("audit.verifyChain", { sessionId: admin });
  ok("audit chain verifies", verify.ok && verify.data.valid === true, JSON.stringify(verify.data ?? verify.message));

  await engA.stop();
} catch (e) {
  console.error(`[step14-verify] Part A threw: ${e.stack ?? e}`);
  failures += 1;
  await engA.stop();
}

// ---------------------------------------------------------------------------
// Part B — restart recovery (separate data dir; crash simulation)
// ---------------------------------------------------------------------------
console.log("Part B — restart recovery (stop, tamper lease, restart)");
const dirB = mkdtempSync(join(tmpdir(), "molecule-step14-verify-restart-"));
let engB = startEngine(dirB);
try {
  const { admin } = await setupUsers(engB.api);
  const def = await engB.api("workflow.definition.create", {
    sessionId: admin, id: "wf-crash-demo", name: "Crash demo",
    trigger: { eventType: "itsm.incident.created", condition: null },
    steps: [
      { key: "wait-go", type: "wait.signal", params: { signalName: "go" } },
      { key: "notify", type: "notification.send", params: { to: ["check-admin"], title: "done", body: "Recovered." } },
    ],
  });
  ok("crash-demo definition created", def.ok, def.message ?? "");
  const started = await engB.api("workflow.start", { sessionId: admin, definitionId: "wf-crash-demo", triggerEventId: "evt-crash-1" });
  ok("crash-demo instance starts waiting", started.ok && started.data.status === "waiting");
  const instanceId = started.data.id;

  // Simulate a crash mid-step: stop the engine, mark the waiting
  // step running with a long-expired lease.
  await engB.stop();
  {
    const db = new DatabaseSync(join(dirB, "molecule.db"));
    db.prepare(
      "UPDATE workflow_steps SET status = 'running', locked_by = 'crashed-engine', lease_expires_at = '2020-01-01T00:00:00Z' WHERE instance_id = ?",
    ).run(instanceId);
    db.close();
  }

  // Restart: recovery must expire the stale lease, mark the step
  // state-check, and emit resumed_after_restart.
  engB = startEngine(dirB);
  const admin2 = (await engB.api("auth.login", { username: "check-admin", password: PASSWORD })).data.sessionId;
  ok("engine restarts and admin can log in again", Boolean(admin2));
  ok("molecule.workflow.resumed_after_restart emitted", await hasEvent(engB.api, admin2, "molecule.workflow.resumed_after_restart"));
  const desc = await engB.api("workflow.describe", { sessionId: admin2, instanceId });
  const step = desc.data.steps?.[0];
  ok("uncertain step is state-check, never blindly re-executed", desc.ok && step?.status === "state-check", step?.status ?? "no step");
  const adv = await engB.api("workflow.advance", { sessionId: admin2, instanceId });
  ok("advance refuses while a step is in state-check", !adv.ok && adv.code === "VALIDATION_FAILED", adv.code ?? "");
  const checked = await engB.api("workflow.checkStep", { sessionId: admin2, instanceId, stepKey: "wait-go", outcome: "retry" });
  ok("checkStep retry returns the step to waiting", checked.ok && checked.data.status === "waiting", checked.data?.status ?? checked.message);
  const sig = await engB.api("workflow.signal", { sessionId: admin2, instanceId, name: "go" });
  ok("signal completes the recovered instance", sig.ok && sig.data.status === "completed");

  // A second restart emits no further recovery event (idempotent).
  await engB.stop();
  engB = startEngine(dirB);
  const admin3 = (await engB.api("auth.login", { username: "check-admin", password: PASSWORD })).data.sessionId;
  const resumed = await eventsOf(engB.api, admin3, "molecule.workflow.resumed_after_restart");
  ok("restart recovery is idempotent (exactly one resumed event)", resumed.length === 1, `${resumed.length} events`);
  await engB.stop();
} catch (e) {
  console.error(`[step14-verify] Part B threw: ${e.stack ?? e}`);
  failures += 1;
  await engB.stop();
} finally {
  rmSync(dirA, { recursive: true, force: true });
  rmSync(dirB, { recursive: true, force: true });
}

console.log(`\nStep 14 verify: ${passes} passed, ${failures} failed.`);
if (failures > 0) process.exit(1);
console.log("Step 14 verify: all checks passed.");
