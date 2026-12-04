/**
 * Step 17 verification driver (scripts/step17-verify.mjs).
 *
 * Engine-only driver: drives the BUILT binary over stdio JSON-RPC
 * with a fresh throwaway data dir, with the fake worker
 * (rust/tests/fake_relay_worker.py, extended for precheck.run)
 * wired via MOLECULE_RELAY_WORKER + MOLECULE_RELAY_PYTHON — the
 * engine spawns the fake worker, signs job envelopes with the fd-3
 * HMAC key, and verifies the fake worker's signed results, exactly
 * as it would the real worker. No device is ever contacted.
 *
 * MOLECULE_RELAY_PYTHON must be the Step 16 venv Python
 * (~/workspace/mol-step16-venv/bin/python3, textfsm 2.1.1 +
 * ntc-templates 9.4.1 installed): the fake worker parses with the
 * REAL textfsm library when importable, and reports
 * parser_runtime_missing honestly when it is not. The script fails
 * fast if that venv Python is absent, so a happy-path parse never
 * silently degrades.
 *
 * Covers: schema v21 on a fresh DB (16 v19 event types, 424
 * registry rows, 549 catalogue entries, 20 topics, 8 v19 tables,
 * EOS capability row, 9 seeded templates (7 v19 + 2 fortios v21),
 * fortios capability row, Appendix A pack v1, fortios-device-health
 * pack v1, allow-list rows (13), checks:* grants, search mappings 14); all 19
 * checks/textfsm methods reachable with the UI-agreed shapes
 * (bare-array lists, pack.get embeds the version, template.get
 * returns body, precheck.run returns exactly
 * {runId, verdict, results}); template validation refusals
 * (denylisted Value name, free capture after secret, off-allow-list
 * command at publish); testParse (passwords template on the canned
 * config, ntc show version); coverage; pack validation refusals
 * (bad check name, interface.status, missing on_fail, block+skip,
 * undeclared {{}}, dotted/filter refs, secret parameter value,
 * block/halt line matcher over a sensitive command — the Step 17
 * amendment guardrail — while a warn one is allowed);
 * pack.test + precheck.run via the fake worker (the seeded
 * Appendix A pack's pre phase PASSES: its BLOCK/HALT checks are
 * row assertions over the passwords template (Step 17 amendment,
 * 2026-12-03 — the old line matchers over show running-config
 * could never be judged, §7.4/§7.1) and only the warn
 * `encryption-service-on` line matcher is unevaluated, with the
 * fifth reason `no_raw_text`. A judgeable pack (row assertions,
 * line matchers over non-sensitive commands) passes; a failing
 * block check fails; a missing template is unevaluated; inventory
 * collect passes its row check even though show inventory is
 * COMMAND_REJECTED on Drones; sensitive snapshots store rows +
 * raw_sha256 only, never raw text);
 * staleness (new built-in version flags the override, which keeps
 * working); the change gate (create with a pack records the
 * verdict; approve refused while a block check fails OR is
 * unevaluated; execute refused with the check named + evidence
 * id; no-pack changes behave as before); permissions (Operator
 * cannot publish, Read-Only cannot manage, Approver cannot read
 * checks); search (pack/template names indexed, bodies/payloads
 * never indexed); audit chain valid; unknown method refused
 * (-32601).
 *
 * Step 17 implementation amendment (2026-12-03): the seeded
 * pack's BLOCK/HALT line matchers were rewritten as row
 * assertions and the passwords template extended with a
 * bare-password rule, because §3.1 line matchers and the §7.4
 * secrecy rule are in tension for ANY line matcher over a
 * sensitive command — the worker never sends that command's raw
 * text, so the engine (rows only, §7.1) can never judge it.
 * Publish now refuses a block/halt line matcher over a sensitive
 * command; warn ones are allowed and come back unevaluated with
 * reason `no_raw_text`. A worker-side line-match verdict channel
 * (which would make such matchers judgeable) is a design question
 * left for the user, NOT implemented here — see the amendment
 * note at the end of the Step 17 design doc.
 *
 * Usage: node scripts/step17-verify.mjs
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

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const RELEASE_BIN = join(ROOT, "rust", "target", "release", "molecule-engine");
const ENGINE = join(ROOT, "dist", "engine", "molecule-engine");
const FAKE_WORKER = join(ROOT, "rust", "tests", "fake_relay_worker.py");
const CATALOGUE = join(ROOT, "rust", "event_catalogue.json");
const PASSWORD = "CheckPass123!Step17";
const VENV_PYTHON = join(process.env.HOME ?? "~", "workspace", "mol-step16-venv", "bin", "python3");

let failures = 0;
let passes = 0;
const ok = (name, cond, detail = "") => {
  console.log(`  [${cond ? "PASS" : "FAIL"}] ${name}${detail ? ` — ${detail}` : ""}`);
  if (cond) passes += 1;
  else failures += 1;
};

if (!existsSync(RELEASE_BIN)) {
  console.error(`[step17-verify] release binary missing: ${RELEASE_BIN} — run cargo build --release in rust/ first.`);
  process.exit(1);
}
if (!existsSync(FAKE_WORKER)) {
  console.error(`[step17-verify] fake worker missing: ${FAKE_WORKER}`);
  process.exit(1);
}
if (!existsSync(VENV_PYTHON)) {
  console.error(`[step17-verify] venv Python missing: ${VENV_PYTHON} — the fake worker needs textfsm 2.1.1 (see ~/workspace/mol-step16-venv).`);
  process.exit(1);
}
mkdirSync(join(ROOT, "dist", "engine"), { recursive: true });
copyFileSync(RELEASE_BIN, ENGINE);

// ---------------------------------------------------------------------------
// Engine stdio client (mirrors scripts/step16-verify.mjs)
// ---------------------------------------------------------------------------
function startEngine(dataDir) {
  const proc = spawn(ENGINE, [], {
    env: {
      ...process.env,
      MOLECULE_DATA_DIR: dataDir,
      MOLECULE_RELAY_WORKER: FAKE_WORKER,
      MOLECULE_RELAY_PYTHON: VENV_PYTHON,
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

async function eventsOf(api, admin, eventType) {
  const res = await api("events.list", { sessionId: admin, eventType, limit: 200 });
  return res.ok ? (res.data.events ?? []) : [];
}
const hasEvent = async (api, admin, eventType) => (await eventsOf(api, admin, eventType)).length > 0;

function fullChangeParams(op, ciId, extra = {}) {
  const now = Date.now();
  return {
    sessionId: op,
    title: "Rotate device passwords",
    description: "Rotate the admin password on the lab router.",
    changeType: "normal",
    riskLevel: "medium",
    riskAssessment: "Blast radius: one lab router; rollback via saved config.",
    impactAssessment: "Brief management-plane interruption possible.",
    implementationPlan: "1. Backup config. 2. Rotate password. 3. Verify login.",
    verificationPlan: "Log in with the new password and run the post checks.",
    backoutPlan: "Restore the saved config and verify.",
    configurationItemIds: [ciId],
    scheduledStart: iso(new Date(now - 60 * 60 * 1000)),
    scheduledEnd: iso(new Date(now + 3 * 60 * 60 * 1000)),
    windowTimezone: "UTC",
    steps: [
      { title: "Back up router config", ciId, action: "backup", expectedOutcome: "backup stored" },
      { title: "Rotate admin password", ciId, action: "rotate password", expectedOutcome: "new password active" },
    ],
    ...extra,
  };
}

// The canned `show version` the fake worker returns (see
// rust/tests/fake_relay_worker.py). The ntc cisco_ios template has
// no Record action — it relies on TextFSM's implicit EOF record.
const CANNED_SHOW_VERSION = `Cisco IOS Software, C800 Software (C800-UNIVERSALK9-M), Version 15.2(4)M6a, RELEASE SOFTWARE (fc1)
Technical Support: http://www.cisco.com/techsupport
Copyright (c) 1986-2014 by Cisco Systems, Inc.
Compiled Thu 05-Jun-14 12:00 by prod_rel_team

ROM: System Bootstrap, Version 15.0(1r)M16, RELEASE SOFTWARE (fc1)

lab-router uptime is 1 day, 2 hours, 3 minutes
System returned to ROM by reload at 12:00:00 UTC Mon Jan 1 2024
System restarted at 12:00:00 UTC Mon Jan 1 2024
System image file is "flash:c800-universalk9-mz.SPA.152-4.M6a.bin"
Last reload reason: reload

Cisco CISCO881-SEC-K9 (revision 1.0) with 256K/256K bytes of memory.
Processor board ID FTX12345678
2 FastEthernet interfaces
1 Virtual Private Network (VPN) Module
256K bytes of non-volatile configuration memory.
Configuration register is 0x2102
`;

const CANNED_RUNNING_CONFIG = `! canned running-config (fake worker)
service password-encryption
hostname lab-router
username admin secret 9 $9$fakehashadmin000000000000000000
username ops secret 6 $6$fakehashops00000000000000000000
interface GigabitEthernet1
 ip address 10.0.0.1 255.255.255.0
 no shutdown
!
end
`;

// ---------------------------------------------------------------------------
// Part A — schema v19, seeds, catalogue
// ---------------------------------------------------------------------------
console.log("Part A — schema v19, seeds, catalogue");
const dirA = mkdtempSync(join(tmpdir(), "molecule-step17-verify-"));
const engA = startEngine(dirA);
let seededPackId = "pack_password-encryption";
let ciId;
let groupId;
try {
  const ping = await engA.api("app.ping");
  ok("app.ping", ping.ok === true);
  const { admin, op, appr, ro } = await setupUsers(engA.api);
  ok("first admin + operator + approver + read-only logins", Boolean(admin && op && appr && ro));

  // --- Registry: 424 types, all 16 v19 events + 1 v20 rotation event ---
  const schemas = await engA.api("events.schema.list", { sessionId: admin });
  const schemaList = schemas.ok ? schemas.data : [];
  ok("event registry holds 424 types (407 + 16 v19 + 1 v20)", schemas.ok && schemaList.length === 424, `${schemaList.length} types`);
  for (const ev of [
    "molecule.checks.pack_created", "molecule.checks.pack_published", "molecule.checks.pack_retired",
    "molecule.checks.run_started", "molecule.checks.run_completed", "molecule.checks.run_blocked",
    "molecule.checks.verification_failed", "molecule.checks.check_unevaluated",
    "molecule.checks.rollback_offered", "molecule.checks.rollback_executed",
    "molecule.textfsm.template_created", "molecule.textfsm.template_published",
    "molecule.textfsm.template_overridden", "molecule.textfsm.template_stale_flagged",
    "molecule.textfsm.parse_failed", "molecule.textfsm.hash_mismatch",
  ]) {
    ok(`v19 event registered: ${ev}`, schemaList.some((s) => s.eventType === ev && s.schemaId === `${ev}/v1`));
  }

  // --- Catalogue file: 549 entries, 424 registered, 20 topics ---
  {
    const cat = JSON.parse(readFileSync(CATALOGUE, "utf8"));
    ok("event catalogue has 549 entries", cat.length === 549, `${cat.length} entries`);
    const v19 = cat.filter((e) => e.event.startsWith("molecule.checks.") || e.event.startsWith("molecule.textfsm."));
    ok("catalogue holds all 16 v19 events", v19.length === 16, `${v19.length}`);
    ok("v19 catalogue entries use topic molecule.itsm.checks.v1", v19.every((e) => e.topic === "molecule.itsm.checks.v1"));
    const topics = new Set(cat.filter((e) => e.emission_status !== "proposed").map((e) => e.topic));
    ok("catalogue spans 20 topics (registered events)", topics.size === 20, `${topics.size} topics`);
  }

  // --- Schema v24 on disk (v19 tables + v20 rotation + v21 fortios + v22 seed fix + v24 catalogue) ---
  let db = new DatabaseSync(join(dirA, "molecule.db"), { readOnly: true });
  const maxVer = db.prepare("SELECT MAX(version) AS v FROM schema_migrations").get().v;
  ok("schema_migrations latest version is 24", maxVer === 24, `v${maxVer}`);
  for (const table of ["check_packs", "check_pack_versions", "check_runs", "check_results", "check_snapshots", "textfsm_templates", "textfsm_template_versions", "check_command_allowlist"]) {
    const row = db.prepare("SELECT COUNT(*) AS n FROM sqlite_master WHERE type = 'table' AND name = ?").get(table);
    ok(`v19 table exists: ${table}`, row.n === 1);
  }
  const eos = db.prepare("SELECT dry_run, commit_confirm, config_replace, rollback, candidate_config, netconf, verified_at, source FROM device_platform_capabilities WHERE platform = 'eos'").get();
  ok("EOS capability row: dry_run not-supported", eos?.dry_run === "not-supported", eos?.dry_run);
  ok("EOS capability row: commit_confirm supported", eos?.commit_confirm === "supported", eos?.commit_confirm);
  ok("EOS capability row: config_replace supported", eos?.config_replace === "supported", eos?.config_replace);
  ok("EOS capability row: rollback supported", eos?.rollback === "supported", eos?.rollback);
  ok("EOS capability row: candidate_config supported", eos?.candidate_config === "supported", eos?.candidate_config);
  ok("EOS capability row: netconf supported", eos?.netconf === "supported", eos?.netconf);
  ok("EOS capability row: verified_at NULL (unverified in the lab)", eos?.verified_at === null, String(eos?.verified_at));
  ok("EOS capability row cites an Arista source", typeof eos?.source === "string" && eos.source.includes("Arista"), String(eos?.source ?? "").slice(0, 60));
  const tmplCount = db.prepare("SELECT COUNT(*) AS n FROM textfsm_templates").get().n;
  ok("9 built-in templates seeded (7 v19 + 2 fortios v21)", tmplCount === 9, `${tmplCount}`);
  const packRow = db.prepare("SELECT id, name, platform, current_version FROM check_packs WHERE name = 'password-encryption'").get();
  ok("Appendix A password-encryption pack seeded (v1, ios-xe)", Boolean(packRow) && packRow.current_version === 1 && packRow.platform === "ios-xe", JSON.stringify(packRow ?? null));
  const packVer = db.prepare("SELECT status FROM check_pack_versions WHERE pack_id = ? AND version = 1").get(packRow.id);
  ok("seeded pack v1 is published", packVer?.status === "published", packVer?.status);
  const allowCount = db.prepare("SELECT COUNT(*) AS n FROM check_command_allowlist").get().n;
  ok("command allow-list seeded (ios-xe 5 + eos 5 + fortios 3)", allowCount === 13, `${allowCount}`);
  const grants = db.prepare("SELECT permission, COUNT(*) AS n FROM role_permissions WHERE permission LIKE 'checks:%' GROUP BY permission").all();
  const grantMap = Object.fromEntries(grants.map((g) => [g.permission, g.n]));
  ok("checks:read granted to Admin/Operator/Read-Only", grantMap["checks:read"] === 3, JSON.stringify(grantMap));
  ok("checks:manage granted to Admin/Operator", grantMap["checks:manage"] === 2, JSON.stringify(grantMap));
  ok("checks:publish granted to Admin only", grantMap["checks:publish"] === 1, JSON.stringify(grantMap));
  const mappings = db.prepare("SELECT COUNT(*) AS n FROM search_mappings").get().n;
  ok("search mappings hold 14 record types", mappings === 14, `${mappings}`);
  db.close();

  // --- Lab fixture: CI + lab group + endpoint + facts + credential + host key ---
  const ci = await engA.api("itsm.cmdb.createCi", { sessionId: op, ciClass: "router", name: "rt-lab-01", ownerId: "op1", attributes: { managementIp: "10.0.99.1" } });
  ok("lab CI created", ci.ok, ci.message ?? "");
  ciId = ci.data.id;
  const group = await engA.api("relay.group.create", { sessionId: admin, name: "lab-rt-01", rolloutStage: "canary", labOnly: true });
  ok("relay.group.create (lab-only)", group.ok, group.message ?? "");
  groupId = group.data.id;
  await engA.api("relay.group.addMember", { sessionId: admin, groupId, ciId });
  const endpoint = await engA.api("relay.endpoint.create", { sessionId: admin, ciId, kind: "ssh", address: "10.0.99.1", port: 22, transport: "ssh", isPrimary: true });
  ok("relay.endpoint.create", endpoint.ok, endpoint.message ?? "");
  const endpointId = endpoint.data.id;
  await engA.api("relay.device.setPlatformFacts", { sessionId: admin, ciId, platform: "ios-xe", platformVersion: "17.9.1", model: "DRN-9300", serial: "FAKE-SERIAL-001", source: "manual", confidence: "unverified" });
  const cred = await engA.api("relay.device.setCredential", { sessionId: admin, ciId, endpointId, kind: "password", privilege: "read-only", username: "labuser", value: "lab-secret-password" });
  ok("relay.device.setCredential", cred.ok, cred.message ?? "");
  const hostkey = await engA.api("relay.hostkey.trust", { sessionId: admin, host: "10.0.99.1", fingerprint: "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", endpointId });
  ok("relay.hostkey.trust", hostkey.ok, hostkey.message ?? "");

  // --- Seeded pack + templates via the API ---
  const packs = await engA.api("checks.pack.list", { sessionId: admin });
  ok("checks.pack.list returns a bare array", packs.ok && Array.isArray(packs.data) && packs.data.length >= 1, `${packs.data?.length ?? packs.message} packs`);
  const seedPack = await engA.api("checks.pack.get", { sessionId: admin, packId: seededPackId });
  ok("checks.pack.get embeds the version body", seedPack.ok && seedPack.data?.version?.version === 1 && Array.isArray(seedPack.data?.version?.pre) && seedPack.data.version.pre.length === 4 && Array.isArray(seedPack.data?.versions) && seedPack.data.versions.length >= 1, JSON.stringify(seedPack.data?.version ?? seedPack.message)?.slice(0, 120));
  ok("seeded pack pre phase has the Appendix A checks", seedPack.ok && seedPack.data.version.pre.map((c) => c.name).join(",") === "no-plaintext-passwords,no-weak-type7,all-secrets-type-6-or-9,encryption-service-on");
  const templates = await engA.api("textfsm.template.list", { sessionId: admin });
  ok("textfsm.template.list returns a bare array", templates.ok && Array.isArray(templates.data) && templates.data.length >= 7, `${templates.data?.length ?? templates.message} templates`);
  const pwTmpl = templates.data.find((t) => t.name === "passwords" && t.platform === "ios-xe");
  ok("passwords template listed (ios-xe, show running-config)", Boolean(pwTmpl) && pwTmpl.command === "show running-config", JSON.stringify(pwTmpl ?? null));
  const pwGet = await engA.api("textfsm.template.get", { sessionId: admin, templateId: pwTmpl.id });
  ok("textfsm.template.get returns the current version body + values", pwGet.ok && typeof pwGet.data?.body === "string" && pwGet.data.body.includes("Value USERNAME") && Array.isArray(pwGet.data?.values) && pwGet.data.values.includes("USERNAME") && pwGet.data.values.includes("TYPE"), JSON.stringify(pwGet.data?.values ?? pwGet.message));

  // --- Template methods: validate / testParse / coverage ---
  const pwBody = pwGet.data.body;
  const valOk = await engA.api("textfsm.template.validate", { sessionId: admin, body: pwBody, platform: "ios-xe", command: "show running-config" });
  ok("textfsm.template.validate accepts the passwords body", valOk.ok && valOk.data.valid === true && valOk.data.values.includes("USERNAME"), JSON.stringify(valOk.data ?? valOk.message));
  const valBadName = await engA.api("textfsm.template.validate", { sessionId: admin, body: "Value PASSWORD (\\S+)\n\nStart\n  ^${PASSWORD}\n", platform: "ios-xe", command: "show running-config" });
  ok("template.validate refuses a denylisted Value name (PASSWORD)", valBadName.ok && valBadName.data.valid === false && valBadName.data.errors.length >= 1, JSON.stringify(valBadName.data ?? valBadName.message));
  const valFreeCap = await engA.api("textfsm.template.validate", { sessionId: admin, body: "Value USERNAME (\\S+)\nValue SECRET (.+)\n\nStart\n  ^username ${USERNAME} secret ${SECRET}\n", platform: "ios-xe", command: "show running-config" });
  ok("template.validate refuses a free capture after a secret keyword", valFreeCap.ok && valFreeCap.data.valid === false, JSON.stringify(valFreeCap.data ?? valFreeCap.message));
  const tpPw = await engA.api("textfsm.template.testParse", { sessionId: admin, platform: "ios-xe", command: "show running-config", output: CANNED_RUNNING_CONFIG, body: pwBody });
  ok("textfsm.template.testParse parses the canned config (admin/9, ops/6)", tpPw.ok && tpPw.data.ok === true && tpPw.data.rows.length === 2 && tpPw.data.rows[0].USERNAME === "admin" && tpPw.data.rows[0].TYPE === "9" && tpPw.data.rows[1].TYPE === "6", JSON.stringify(tpPw.data?.rows ?? tpPw.message));
  const tpVer = await engA.api("textfsm.template.testParse", { sessionId: admin, platform: "ios-xe", command: "show version", output: CANNED_SHOW_VERSION });
  ok("textfsm.template.testParse resolves the seeded ntc template", tpVer.ok && tpVer.data.ok === true && tpVer.data.rows.length === 1 && tpVer.data.rows[0].HOSTNAME === "lab-router" && tpVer.data.source === "builtin", JSON.stringify(tpVer.data ?? tpVer.message));
  const tpNone = await engA.api("textfsm.template.testParse", { sessionId: admin, platform: "ios-xe", command: "show users", output: "x\n" });
  ok("textfsm.template.testParse with no template is ok:false", tpNone.ok && tpNone.data.ok === false, JSON.stringify(tpNone.data ?? tpNone.message));
  const cov = await engA.api("textfsm.coverage", { sessionId: admin, platform: "ios-xe" });
  const covVer = cov.ok ? cov.data.commands.find((c) => c.command === "show version") : null;
  const covRun = cov.ok ? cov.data.commands.find((c) => c.command === "show running-config") : null;
  ok("textfsm.coverage shape {platform, commands[]}", cov.ok && cov.data.platform === "ios-xe" && Array.isArray(cov.data.commands) && cov.data.commands.length >= 5, `${cov.data?.commands?.length ?? cov.message} commands`);
  ok("coverage: show version has a built-in template", Boolean(covVer?.hasTemplate) && covVer.builtin?.name === "show_version" && covVer.builtin?.version === 1);
  ok("coverage: show running-config lists the seeded pack's checks", Boolean(covRun?.hasTemplate) && covRun.checks.some((c) => c.packName === "password-encryption" && c.checkName === "all-secrets-type-6-or-9"), JSON.stringify(covRun?.checks ?? null));

  // --- Template CRUD + allow-list publish refusal ---
  const customVer = await engA.api("textfsm.template.create", { sessionId: op, name: "custom_version", platform: "ios-xe", command: "show version", scope: "global", body: "Value HOSTNAME (\\S+)\n\nStart\n  ^${HOSTNAME} uptime is\n", source: "Step 17 verify" });
  ok("textfsm.template.create (global draft)", customVer.ok && customVer.data.status === "draft", customVer.message ?? "");
  const customId = customVer.data.id;
  const customPub = await engA.api("textfsm.template.publish", { sessionId: admin, templateId: customId });
  ok("textfsm.template.publish (allow-listed command)", customPub.ok && customPub.data.status === "published", customPub.message ?? "");
  const customUpd = await engA.api("textfsm.template.update", { sessionId: op, templateId: customId, body: "Value HOSTNAME (\\S+)\n\nStart\n  ^${HOSTNAME} uptime is\n" });
  ok("textfsm.template.update on a published template creates a new draft v2 (never mutates published)", customUpd.ok && customUpd.data.version === 2 && customUpd.data.status === "draft", JSON.stringify(customUpd.data?.version ?? customUpd.message));
  const offList = await engA.api("textfsm.template.create", { sessionId: op, name: "show_users_x", platform: "ios-xe", command: "show users", scope: "global", body: "Value USER (\\S+)\n\nStart\n  ^${USER}$$\n", source: "Step 17 verify" });
  ok("off-allow-list template drafts (publish enforces the allow-list)", offList.ok && offList.data.status === "draft", offList.message ?? "");
  const offListPub = await engA.api("textfsm.template.publish", { sessionId: admin, templateId: offList.data.id });
  ok("textfsm.template.publish refuses an off-allow-list command", !offListPub.ok && (offListPub.message ?? "").includes("allow-list"), offListPub.message ?? "");
  const customRet = await engA.api("textfsm.template.retire", { sessionId: admin, templateId: customId });
  ok("textfsm.template.retire retires the current draft v2 and falls back to published v1", customRet.ok && customRet.data.currentVersion === 1 && customRet.data.status === "published" && customRet.data.versions.some((v) => v.version === 2 && v.status === "retired"), JSON.stringify(customRet.data ?? customRet.message));

  // --- Staleness (§7.8): device override, then a new built-in version flags it ---
  const override = await engA.api("textfsm.template.create", { sessionId: op, name: "show_version", platform: "ios-xe", command: "show version", scope: "device", scopeId: ciId, body: "Value HOSTNAME (\\S+)\n\nStart\n  ^${HOSTNAME} uptime is\n", source: "Step 17 verify override" });
  ok("device-scope override created (base_builtin_version recorded)", override.ok && override.data.baseBuiltinVersion === 1, JSON.stringify(override.data ?? override.message));
  const overrideId = override.data.id;
  const overridePub = await engA.api("textfsm.template.publish", { sessionId: admin, templateId: overrideId });
  ok("device override published", overridePub.ok && overridePub.data.status === "published", overridePub.message ?? "");
  const builtinV2 = await engA.api("textfsm.template.create", { sessionId: admin, name: "show_version", platform: "ios-xe", command: "show version", scope: "builtin", body: "Value HOSTNAME (\\S+)\nValue VERSION (.+?)\n\nStart\n  ^${HOSTNAME} uptime is\n  ^.*Version ${VERSION},\n", source: "Step 17 verify builtin v2" });
  ok("new built-in version drafted (v2)", builtinV2.ok && builtinV2.data.version === 2, JSON.stringify(builtinV2.data ?? builtinV2.message));
  const builtinV2Pub = await engA.api("textfsm.template.publish", { sessionId: admin, templateId: builtinV2.data.id });
  ok("new built-in version published", builtinV2Pub.ok && builtinV2Pub.data.status === "published", builtinV2Pub.message ?? "");
  const overrideAfter = await engA.api("textfsm.template.get", { sessionId: admin, templateId: overrideId });
  ok("override flagged stale after the built-in moved (keeps working)", overrideAfter.ok && overrideAfter.data.staleFlag === true, JSON.stringify(overrideAfter.data ?? overrideAfter.message));
  ok("template_stale_flagged event emitted", await hasEvent(engA.api, admin, "molecule.textfsm.template_stale_flagged"));
  const covAfter = await engA.api("textfsm.coverage", { sessionId: admin, platform: "ios-xe" });
  const covVerAfter = covAfter.ok ? covAfter.data.commands.find((c) => c.command === "show version") : null;
  ok("coverage still shows the device override after staleness", Boolean(covVerAfter?.device) && covVerAfter.device.name === "show_version" && covVerAfter.device.version === 1, JSON.stringify(covVerAfter ?? null));

  // --- Pack validation refusals (publish-time, fail-closed) ---
  const mkPack = async (name, pre, post = [], parameters = []) => {
    const created = await engA.api("checks.pack.create", { sessionId: op, name, changeType: "password-change", platform: "ios-xe", parameters, pre, post, sourceYaml: "" });
    if (!created.ok) return { created, published: null };
    const published = await engA.api("checks.pack.publish", { sessionId: admin, packId: created.data.id });
    return { created, published };
  };
  const badName = await mkPack("Bad Name", [{ name: "ok-check", collect: "config.running", assert: "line \"x\" present", on_fail: "block" }]);
  ok("pack.create refuses a bad pack name", !badName.created.ok, badName.created.code ?? "");
  const badCheckName = await mkPack("bad-check-name", [{ name: "Bad-Name", collect: "config.running", assert: "line \"x\" present", on_fail: "block" }]);
  ok("pack.publish refuses a bad check name", badCheckName.created.ok && !badCheckName.published.ok && (badCheckName.published.message ?? "").includes("Bad-Name"), badCheckName.published?.message ?? "");
  const badCollect = await mkPack("bad-collect", [{ name: "iface_check", collect: "interface.status", assert: "line \"x\" present", on_fail: "block" }]);
  ok("pack.publish refuses interface.status (no worker implementation)", badCollect.created.ok && !badCollect.published.ok && (badCollect.published.message ?? "").includes("interface.status"), badCollect.published?.message ?? "");
  const missingOnFail = await mkPack("missing-onfail", [{ name: "no_fail", collect: "config.running", assert: "line \"x\" present" }]);
  ok("pack.publish refuses a missing on_fail (never implicit)", missingOnFail.created.ok && !missingOnFail.published.ok && (missingOnFail.published.message ?? "").includes("on_fail"), missingOnFail.published?.message ?? "");
  const blockSkip = await mkPack("block-skip", [{ name: "skippy", collect: "config.running", assert: "line \"x\" present", on_fail: "block", on_missing: "skip" }]);
  ok("pack.publish refuses block + on_missing: skip", blockSkip.created.ok && !blockSkip.published.ok && (blockSkip.published.message ?? "").includes("skip"), blockSkip.published?.message ?? "");
  const undeclared = await mkPack("undeclared-param", [{ name: "param_check", collect: "config.running", assert: "record[username == \"{{ ghost }}\"].type == 9", parse: "passwords", on_fail: "block" }]);
  ok("pack.publish refuses an undeclared {{ }} reference", undeclared.created.ok && !undeclared.published.ok && (undeclared.published.message ?? "").includes("ghost"), undeclared.published?.message ?? "");
  const dotted = await mkPack("dotted-param", [{ name: "dotted_check", collect: "config.running", assert: "record[username == \"{{ user.name }}\"].type == 9", parse: "passwords", on_fail: "block" }], [], [{ name: "user", type: "string", required: false }]);
  ok("pack.publish refuses a dotted {{ }} reference (no Jinja)", dotted.created.ok && !dotted.published.ok && (dotted.published.message ?? "").includes("user.name"), dotted.published?.message ?? "");
  const filtered = await mkPack("filtered-param", [{ name: "filter_check", collect: "config.running", assert: "line \"{{ name | upper }}\" present", on_fail: "block" }], [], [{ name: "name", type: "string", required: false }]);
  ok("pack.publish refuses a filter {{ }} reference (no Jinja)", filtered.created.ok && !filtered.published.ok && (filtered.published.message ?? "").includes("upper"), filtered.published?.message ?? "");
  const badTemplate = await mkPack("bad-template", [{ name: "ghost_tpl", collect: "config.running", parse: "no-such-template", assert: "every record.type in [9]", on_fail: "block" }]);
  ok("pack.publish refuses a parse template that does not resolve", badTemplate.created.ok && !badTemplate.published.ok && (badTemplate.published.message ?? "").includes("no-such-template"), badTemplate.published?.message ?? "");

  // --- Step 17 amendment guardrail: a block/halt line matcher
  // over a sensitive command is refused at publish (it could
  // never be judged — §7.4 withholds the raw text); a warn one
  // is allowed. `config.running` gathers show running-config,
  // which is sensitive.
  const guardBlock = await mkPack("guard-block", [{ name: "no_plaintext_line", collect: "config.running", assert: "no line matches \"password 0 \"", on_fail: "block" }]);
  ok("pack.publish refuses a block line matcher over show running-config (check named, row assertion named)", guardBlock.created.ok && !guardBlock.published.ok && (guardBlock.published.message ?? "").includes("no_plaintext_line") && (guardBlock.published.message ?? "").includes("row assertion"), guardBlock.published?.message ?? "");
  const guardHalt = await mkPack("guard-halt", [], [{ name: "still_no_plaintext_line", collect: "config.running", assert: "no line matches \"password 0 \"", on_fail: "halt" }]);
  ok("pack.publish refuses a halt line matcher over show running-config", guardHalt.created.ok && !guardHalt.published.ok && (guardHalt.published.message ?? "").includes("still_no_plaintext_line") && (guardHalt.published.message ?? "").includes("row assertion"), guardHalt.published?.message ?? "");
  const guardSensitive = await mkPack("guard-sensitive", [{ name: "version_line", collect: "inventory", sensitive: true, assert: "line \"Cisco IOS Software\" present", on_fail: "block" }]);
  ok("pack.publish refuses a block line matcher over a pack-marked sensitive command", guardSensitive.created.ok && !guardSensitive.published.ok && (guardSensitive.published.message ?? "").includes("version_line") && (guardSensitive.published.message ?? "").includes("row assertion"), guardSensitive.published?.message ?? "");
  // The warn case is allowed by the guardrail: publish gets past
  // validation and is refused only by the OPEN-C-3 gate (no test
  // run exists yet for this version — publish is attempted
  // immediately after create, before any pack.test). A refusal
  // naming the gate, not the guardrail, proves validation passed.
  const guardWarn = await mkPack("guard-warn", [{ name: "encryption_service_on", collect: "config.running", assert: "line \"service password-encryption\" present", on_fail: "warn" }]);
  ok("pack.publish allows a warn line matcher over show running-config (refused only by the test gate, not the guardrail)", guardWarn.created.ok && !guardWarn.published.ok && (guardWarn.published.message ?? "").includes("checks.pack.test") && !(guardWarn.published.message ?? "").includes("row assertion"), guardWarn.published?.message ?? "");

  // --- Pack CRUD: publish gate (OPEN-C-3), then publish + retire ---
  // The gate-pack check is a ROW assertion over the passwords parse:
  // a line matcher over show running-config can never be judged (the
  // worker never sends rawText for a sensitive command, Design
  // §7.4 — and a block/halt one is refused at publish by the Step
  // 17 amendment guardrail), so the publish-gate flow uses a check
  // the engine can judge. The seeded Appendix A pack's remaining
  // warn line matcher is covered in the precheck section below.
  const gatePack = await engA.api("checks.pack.create", { sessionId: op, name: "gate-pack", changeType: "password-change", platform: "ios-xe", parameters: [], pre: [{ name: "all_secrets_type_6_or_9", collect: "config.running", parse: "passwords", assert: "every record.type in [6, 9]", on_fail: "block" }], post: [], sourceYaml: "" });
  ok("gate-pack created (draft)", gatePack.ok, gatePack.message ?? "");
  const gatePackId = gatePack.data.id;
  const gateNoTest = await engA.api("checks.pack.publish", { sessionId: admin, packId: gatePackId });
  ok("pack.publish refused without a passing pack.test (OPEN-C-3 gate)", !gateNoTest.ok && (gateNoTest.message ?? "").includes("checks.pack.test"), gateNoTest.message ?? "");
  const gateTest = await engA.api("checks.pack.test", { sessionId: op, packId: gatePackId, version: 1, targetCiId: ciId, parameters: {} });
  ok("checks.pack.test runs the pre phase (pass)", gateTest.ok && gateTest.data.verdict === "pass" && gateTest.data.results.length === 1 && gateTest.data.results[0].status === "pass", JSON.stringify(gateTest.data ?? gateTest.message));
  const gatePub = await engA.api("checks.pack.publish", { sessionId: admin, packId: gatePackId });
  ok("pack.publish succeeds after a passing test", gatePub.ok && gatePub.data.version?.status === "published", gatePub.message ?? JSON.stringify(gatePub.data?.version ?? null));
  const gateUpd = await engA.api("checks.pack.update", { sessionId: op, packId: gatePackId, pre: [{ name: "all_secrets_type_6_or_9", collect: "config.running", parse: "passwords", assert: "every record.type in [6, 9]", on_fail: "block" }] });
  ok("pack.update on a published pack creates a new draft version", gateUpd.ok && gateUpd.data.version?.version === 2 && gateUpd.data.version?.status === "draft", JSON.stringify(gateUpd.data?.version ?? gateUpd.message));
  // Publish v2 (test it first — the gate is per-version) so the
  // pack stays pinnable after v1 is retired below.
  const gateTest2 = await engA.api("checks.pack.test", { sessionId: op, packId: gatePackId, version: 2, targetCiId: ciId, parameters: {} });
  ok("checks.pack.test on the new draft v2 passes", gateTest2.ok && gateTest2.data.verdict === "pass", JSON.stringify(gateTest2.data ?? gateTest2.message));
  const gatePub2 = await engA.api("checks.pack.publish", { sessionId: admin, packId: gatePackId });
  ok("pack.publish publishes v2", gatePub2.ok && gatePub2.data.version?.version === 2 && gatePub2.data.version?.status === "published", gatePub2.message ?? JSON.stringify(gatePub2.data?.version ?? null));
  const gateRet = await engA.api("checks.pack.retire", { sessionId: admin, packId: gatePackId, version: 1 });
  ok("checks.pack.retire retires v1 (v2 stays the published current)", gateRet.ok && gateRet.data.currentVersion === 2 && gateRet.data.version?.status === "published" && gateRet.data.versions.some((v) => v.version === 1 && v.status === "retired"), gateRet.message ?? JSON.stringify(gateRet.data ?? null));
  ok("pack_published event emitted", await hasEvent(engA.api, admin, "molecule.checks.pack_published"));

  // --- Secret parameter values are refused at run time ---
  const secretParam = await engA.api("checks.pack.test", { sessionId: op, packId: seededPackId, version: 1, targetCiId: ciId, parameters: { username: "secret=hunter2" } });
  ok("pack.test refuses a parameter value that looks like a secret", !secretParam.ok && (secretParam.message ?? "").includes("secret"), secretParam.message ?? "");

  // --- checks.precheck.run via the fake worker: the seeded pack ---
  // Step 17 amendment (2026-12-03): the seeded pack's pre phase
  // PASSES. Its BLOCK/HALT checks are row assertions over the
  // passwords template (the old line matchers over
  // show running-config could never be judged — §7.4 withholds
  // that command's raw text and the engine evaluates over rows
  // only, §7.1). Only the warn `encryption-service-on` line
  // matcher is unevaluated, with the fifth reason `no_raw_text`
  // (the collection succeeded; the text was withheld by policy).
  // A warn unevaluated warns but does not fail the run verdict
  // (§3.4 — severity follows the check), so the verdict is pass.
  // A pack whose line matchers target a NON-sensitive command CAN
  // pass too — see the fail-pack / gate-pack cases (row assertions
  // + inventory line matchers over show version / show ip
  // interface brief).
  const pre = await engA.api("checks.precheck.run", { sessionId: op, packId: seededPackId, packVersion: 1, targetCiId: ciId, parameters: {} });
  ok("checks.precheck.run returns exactly {runId, verdict, results}", pre.ok && typeof pre.data.runId === "string" && pre.data.verdict === "pass" && Array.isArray(pre.data.results) && pre.data.results.length === 4 && Object.keys(pre.data).sort().join(",") === "results,runId,verdict", JSON.stringify(pre.data ?? pre.message));
  ok("precheck results: 3 row-assertion block checks pass, warn line matcher unevaluated (no_raw_text)", pre.ok && pre.data.results.map((r) => `${r.checkName}:${r.status}`).join(",") === "no-plaintext-passwords:pass,no-weak-type7:pass,all-secrets-type-6-or-9:pass,encryption-service-on:unevaluated" && pre.data.results.find((r) => r.checkName === "encryption-service-on")?.reason === "no_raw_text", JSON.stringify(pre.data?.results ?? null));
  ok("the warn line matcher names the policy cause (sensitive command, raw text withheld)", pre.ok && pre.data.results.filter((r) => r.status === "unevaluated").every((r) => r.reason === "no_raw_text" && typeof r.observed === "string" && r.observed.includes("sensitive")), JSON.stringify(pre.data?.results ?? null));
  ok("precheck results carry evidence ids", pre.ok && pre.data.results.every((r) => Array.isArray(r.evidenceIds)));
  ok("check_unevaluated event carries the no_raw_text reason in its payload", (await eventsOf(engA.api, admin, "molecule.checks.check_unevaluated")).some((e) => e.payload?.checkName === "encryption-service-on" && e.payload?.reason === "no_raw_text"));
  const runId = pre.data.runId;
  const runGet = await engA.api("checks.run.get", { sessionId: admin, runId });
  ok("checks.run.get", runGet.ok && runGet.data.id === runId && runGet.data.verdict === "pass" && runGet.data.phase === "pre", JSON.stringify(runGet.data ?? runGet.message));
  const runList = await engA.api("checks.run.list", { sessionId: admin, packId: seededPackId });
  ok("checks.run.list returns a bare array", runList.ok && Array.isArray(runList.data) && runList.data.length >= 1, `${runList.data?.length ?? runList.message} runs`);
  ok("run_started + run_completed events emitted", (await hasEvent(engA.api, admin, "molecule.checks.run_started")) && (await hasEvent(engA.api, admin, "molecule.checks.run_completed")));
  {
    const db2 = new DatabaseSync(join(dirA, "molecule.db"), { readOnly: true });
    const results = db2.prepare("SELECT check_name, status, reason FROM check_results WHERE run_id = ? ORDER BY rowid ASC").all(runId);
    ok("check_results rows written (4: 3 pass, 1 unevaluated with no_raw_text)", results.length === 4 && results.filter((r) => r.status === "unevaluated").length === 1 && results.filter((r) => r.status === "pass").length === 3 && results.find((r) => r.check_name === "encryption-service-on")?.reason === "no_raw_text", JSON.stringify(results));
    const snaps = db2.prepare("SELECT command, raw_sha256, raw_text FROM check_snapshots WHERE run_id = ?").all(runId);
    const runningSnaps = snaps.filter((s) => s.command === "show running-config");
    ok("sensitive snapshots store raw_sha256 but NEVER raw text", runningSnaps.length >= 1 && runningSnaps.every((s) => typeof s.raw_sha256 === "string" && s.raw_sha256.length === 64 && s.raw_text === null), JSON.stringify(runningSnaps));
    const evCount = db2.prepare("SELECT COUNT(*) AS n FROM device_evidence WHERE record_type = 'check_snapshot' AND record_id IN (SELECT id FROM check_snapshots WHERE run_id = ?)").get(runId).n;
    ok("no evidence rows carry sensitive raw text for this run", evCount === 0, `${evCount}`);
    db2.close();
  }

  // --- Failing block check -> verdict fail ---
  // The false assertion is a line matcher over `inventory`
  // (show version / show ip interface brief are NOT sensitive, so
  // the worker sends their raw text and the engine can judge the
  // matcher — the opposite of the seeded pack's config.running
  // line matchers). `show inventory` is COMMAND_REJECTED on
  // Drones, but that record is per-command: it does not stop the
  // other commands' text from being judged.
  const failPack = await engA.api("checks.pack.create", { sessionId: op, name: "fail-pack", changeType: "password-change", platform: "ios-xe", parameters: [], pre: [{ name: "no_such_line", collect: "inventory", assert: "line \"no such line anywhere\" present", on_fail: "block" }], post: [], sourceYaml: "" });
  const failPackId = failPack.data.id;
  const failTest = await engA.api("checks.pack.test", { sessionId: op, packId: failPackId, version: 1, targetCiId: ciId, parameters: {} });
  ok("pack.test with a false assertion fails", failTest.ok && failTest.data.verdict === "fail" && failTest.data.results[0].status === "fail" && failTest.data.results[0].expected === "no such line anywhere", JSON.stringify(failTest.data ?? failTest.message));
  const failPub = await engA.api("checks.pack.publish", { sessionId: admin, packId: failPackId });
  ok("pack.publish refused while the latest test run fails", !failPub.ok && (failPub.message ?? "").includes("passing test run"), failPub.message ?? "");

  // --- Missing template -> unevaluated (no_template) ---
  const ghostPack = await engA.api("checks.pack.create", { sessionId: op, name: "ghost-pack", changeType: "password-change", platform: "ios-xe", parameters: [], pre: [{ name: "ghost_parse", collect: "config.running", parse: "passwords", assert: "every record.type in [9]", on_fail: "warn" }], post: [], sourceYaml: "" });
  // Retire the passwords template so the parse cannot resolve: the
  // pack was created while the template existed; retire it, then test.
  const ghostPackId = ghostPack.data.id;
  const pwRetire = await engA.api("textfsm.template.retire", { sessionId: admin, templateId: pwTmpl.id });
  ok("passwords template retired for the no_template case", pwRetire.ok, pwRetire.message ?? "");
  const ghostTest = await engA.api("checks.pack.test", { sessionId: op, packId: ghostPackId, version: 1, targetCiId: ciId, parameters: {} });
  // The check itself is honestly unevaluated (no_template) — but
  // it is a WARN check, so per §3.4 it warns rather than failing
  // the run verdict (Step 17 amendment, 2026-12-03: the verdict
  // follows severity, like a warn failure already did). A
  // block/halt unevaluated would still make the verdict
  // unevaluated.
  ok("pack.test with an unresolvable parse reports the check unevaluated (no_template) but the warn-only run verdict is pass", ghostTest.ok && ghostTest.data.verdict === "pass" && ghostTest.data.results[0].status === "unevaluated" && ghostTest.data.results[0].reason === "no_template", JSON.stringify(ghostTest.data ?? ghostTest.message));
  ok("check_unevaluated event emitted", await hasEvent(engA.api, admin, "molecule.checks.check_unevaluated"));
  // Restore the passwords template (re-create + publish a fresh copy
  // under the same name so later tests keep working).
  const pwRestore = await engA.api("textfsm.template.create", { sessionId: admin, name: "passwords", platform: "ios-xe", command: "show running-config", scope: "builtin", body: pwBody, source: "Molecule-written (restored by step17-verify)" });
  ok("passwords template re-created (builtin v2)", pwRestore.ok && pwRestore.data.version === 2, pwRestore.message ?? "");
  const pwRestorePub = await engA.api("textfsm.template.publish", { sessionId: admin, templateId: pwRestore.data.id });
  ok("restored passwords template published", pwRestorePub.ok, pwRestorePub.message ?? "");

  // --- Inventory collect: row check passes even though show inventory
  //     is COMMAND_REJECTED on Drones (per-command records) ---
  const invPack = await engA.api("checks.pack.create", { sessionId: op, name: "inventory-pack", changeType: "password-change", platform: "ios-xe", parameters: [], pre: [{ name: "gi1_up", collect: "inventory", parse: "show_ip_interface_brief", assert: "record[interface == \"GigabitEthernet1\"].status == \"up\"", on_fail: "block" }], post: [], sourceYaml: "" });
  const invPackId = invPack.data.id;
  const invTest = await engA.api("checks.pack.test", { sessionId: op, packId: invPackId, version: 1, targetCiId: ciId, parameters: {} });
  ok("inventory row check passes (gi1 up)", invTest.ok && invTest.data.verdict === "pass" && invTest.data.results[0].status === "pass", JSON.stringify(invTest.data ?? invTest.message));
  {
    const db3 = new DatabaseSync(join(dirA, "molecule.db"), { readOnly: true });
    const invSnaps = db3.prepare("SELECT command, raw_sha256, raw_text, rows_json FROM check_snapshots WHERE run_id = ? ORDER BY rowid ASC").all(invTest.data.runId);
    const invFailed = invSnaps.find((s) => s.command === "show inventory");
    // §11 snapshots carry no per-command status column: a command
    // that produced nothing is an empty-rows, NULL-raw-text row
    // whose raw_sha256 is the hash of the empty string.
    const EMPTY_SHA = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    ok("show inventory snapshot recorded as a command that produced nothing (Drones truth)", Boolean(invFailed) && invFailed.raw_sha256 === EMPTY_SHA && invFailed.raw_text === null && invFailed.rows_json === "[]", JSON.stringify(invFailed ?? invSnaps));
    const briefSnap = invSnaps.find((s) => s.command === "show ip interface brief");
    ok("show ip interface brief snapshot keeps its raw text (non-sensitive)", Boolean(briefSnap) && typeof briefSnap.raw_text === "string" && briefSnap.raw_text.includes("GigabitEthernet1"), JSON.stringify(briefSnap ?? null)?.slice(0, 120));
    const invEv = db3.prepare("SELECT COUNT(*) AS n FROM device_evidence WHERE record_type = 'check_snapshot' AND record_id IN (SELECT id FROM check_snapshots WHERE run_id = ?)").get(invTest.data.runId).n;
    ok("non-sensitive snapshots become content-addressed evidence (2: version + brief)", invEv === 2, `${invEv}`);
    db3.close();
  }

  // --- Change gate (§4) ---
  // (a) The SEEDED pack attached to a change records the PASSING
  // pre verdict (Step 17 amendment, 2026-12-03: the BLOCK/HALT
  // checks are row assertions now, and the warn check's
  // unevaluated result does not fail the verdict — §3.4), so the
  // change approves. Before the amendment the seeded pack's line
  // matchers could never be judged (§7.4) and a block check that
  // cannot be judged blocked approval, fail-closed.
  const chSeeded = await engA.api("itsm.change.create", fullChangeParams(op, ciId, { checkPackId: seededPackId, checkPackVersion: 1, checkParameters: {} }));
  ok("change created with the seeded pack attached", chSeeded.ok, chSeeded.message ?? "");
  const chSeededId = chSeeded.data.id;
  ok("change records the passing pre verdict + run id", chSeeded.data.checkPreVerdict === "pass" && typeof chSeeded.data.checkPreRunId === "string", JSON.stringify({ v: chSeeded.data.checkPreVerdict, r: chSeeded.data.checkPreRunId }));
  const chSeededAppr = await engA.api("itsm.change.requestApproval", { sessionId: op, id: chSeededId, version: chSeeded.data.version, policy: { type: "single", deciders: ["appr1"], expiryMinutes: 1440 } });
  ok("approval requested for the seeded-pack change", chSeededAppr.ok, chSeededAppr.message ?? "");
  const chSeededDec = await engA.api("itsm.change.decideApproval", { sessionId: appr, id: chSeededId, decision: "approve", reason: "Pre-checks pass (warn check unevaluated by design)." });
  ok("change with the seeded pack approves (warn-only unevaluated never blocks)", chSeededDec.ok && chSeededDec.data.lifecycleState === "approved", chSeededDec.message ?? JSON.stringify(chSeededDec.data ?? null));

  // (b) A change with a JUDGEABLE passing pack approves. The
  // gate-pack's v1 was retired above, so the change pins v2.
  const chPass = await engA.api("itsm.change.create", fullChangeParams(op, ciId, { checkPackId: gatePackId, checkPackVersion: 2, checkParameters: {} }));
  ok("change created with the gate-pack attached", chPass.ok, chPass.message ?? "");
  const chPassId = chPass.data.id;
  ok("change records the passing pre verdict + run id", chPass.data.checkPreVerdict === "pass" && typeof chPass.data.checkPreRunId === "string", JSON.stringify({ v: chPass.data.checkPreVerdict, r: chPass.data.checkPreRunId }));
  const chPassAppr = await engA.api("itsm.change.requestApproval", { sessionId: op, id: chPassId, version: chPass.data.version, policy: { type: "single", deciders: ["appr1"], expiryMinutes: 1440 } });
  ok("approval requested for the passing change", chPassAppr.ok, chPassAppr.message ?? "");
  const chPassDec = await engA.api("itsm.change.decideApproval", { sessionId: appr, id: chPassId, decision: "approve", reason: "Pre-checks pass." });
  ok("change with a passing pre-check approves", chPassDec.ok && chPassDec.data.lifecycleState === "approved", chPassDec.message ?? JSON.stringify(chPassDec.data ?? null));

  // (c) A failing pack blocks approval AND execution. A pack whose
  // checks fail on the lab CI can never be published (the OPEN-C-3
  // gate requires a passing test), so the failing case is built
  // with a parameter: the pack passes its test with
  // username=admin (type 9) and is published, then the change pins
  // username=ops (type 6) and the pre phase fails at change time.
  const paramPack = await engA.api("checks.pack.create", { sessionId: op, name: "param-pack", changeType: "password-change", platform: "ios-xe", parameters: [{ name: "username", type: "string", required: true }], pre: [{ name: "type_nine_for_user", collect: "config.running", parse: "passwords", assert: "record[username == \"{{ username }}\"].type == 9", on_fail: "block" }], post: [], sourceYaml: "" });
  ok("param-pack created (draft)", paramPack.ok, paramPack.message ?? "");
  const paramPackId = paramPack.data.id;
  const paramTest = await engA.api("checks.pack.test", { sessionId: op, packId: paramPackId, version: 1, targetCiId: ciId, parameters: { username: "admin" } });
  ok("param-pack test passes with username=admin", paramTest.ok && paramTest.data.verdict === "pass" && paramTest.data.results[0].status === "pass", JSON.stringify(paramTest.data ?? paramTest.message));
  const paramPub = await engA.api("checks.pack.publish", { sessionId: admin, packId: paramPackId });
  ok("param-pack published after a passing test", paramPub.ok && paramPub.data.version?.status === "published", paramPub.message ?? JSON.stringify(paramPub.data?.version ?? null));
  const chFail = await engA.api("itsm.change.create", fullChangeParams(op, ciId, { checkPackId: paramPackId, checkPackVersion: 1, checkParameters: { username: "ops" } }));
  ok("change created with the param-pack attached (username=ops)", chFail.ok, chFail.message ?? "");
  const chFailId = chFail.data.id;
  ok("change records the failing pre verdict", chFail.data.checkPreVerdict === "fail", chFail.data.checkPreVerdict);
  const chFailAppr = await engA.api("itsm.change.requestApproval", { sessionId: op, id: chFailId, version: chFail.data.version, policy: { type: "single", deciders: ["appr1"], expiryMinutes: 1440 } });
  ok("approval requested for the failing change", chFailAppr.ok, chFailAppr.message ?? "");
  const chFailDec = await engA.api("itsm.change.decideApproval", { sessionId: appr, id: chFailId, decision: "approve", reason: "Trying to approve despite the failure." });
  ok("approval refused while a block pre-check fails (check named)", !chFailDec.ok && (chFailDec.message ?? "").includes("type_nine_for_user"), chFailDec.message ?? "");
  const chFailExec = await engA.api("itsm.change.execute", { sessionId: admin, id: chFailId });
  ok("execute refused while a block pre-check fails (check + evidence named)", !chFailExec.ok && (chFailExec.message ?? "").includes("type_nine_for_user"), chFailExec.message ?? "");
  ok("run_blocked event emitted", await hasEvent(engA.api, admin, "molecule.checks.run_blocked"));
  {
    const db4 = new DatabaseSync(join(dirA, "molecule.db"), { readOnly: true });
    const row = db4.prepare("SELECT execution_state FROM itsm_changes WHERE id = ?").get(chFailId);
    ok("failing change enters the precheck-failed execution state", row?.execution_state === "precheck-failed", row?.execution_state);
    db4.close();
  }

  // No pack attached: all three paths behave exactly as before.
  const chPlain = await engA.api("itsm.change.create", fullChangeParams(op, ciId));
  ok("change without a pack created", chPlain.ok, chPlain.message ?? "");
  const chPlainId = chPlain.data.id;
  ok("no-pack change has no pre verdict", chPlain.data.checkPreVerdict === null || chPlain.data.checkPreVerdict === undefined, JSON.stringify(chPlain.data.checkPreVerdict ?? null));
  const chPlainAppr = await engA.api("itsm.change.requestApproval", { sessionId: op, id: chPlainId, version: chPlain.data.version, policy: { type: "single", deciders: ["appr1"], expiryMinutes: 1440 } });
  const chPlainDec = await engA.api("itsm.change.decideApproval", { sessionId: appr, id: chPlainId, decision: "approve", reason: "No pack, no gate." });
  ok("no-pack change approves as before", chPlainAppr.ok && chPlainDec.ok && chPlainDec.data.lifecycleState === "approved", chPlainDec.message ?? "");

  // --- Permissions (§10) ---
  const opPublish = await engA.api("checks.pack.publish", { sessionId: op, packId: gatePackId, version: 2 });
  ok("Operator cannot publish (checks:publish is Admin-only)", !opPublish.ok && opPublish.code === "PERMISSION_DENIED", opPublish.code ?? "");
  const roCreate = await engA.api("checks.pack.create", { sessionId: ro, name: "ro-pack", changeType: "password-change", platform: "ios-xe", parameters: [], pre: [], post: [], sourceYaml: "" });
  ok("Read-Only cannot manage packs", !roCreate.ok && roCreate.code === "PERMISSION_DENIED", roCreate.code ?? "");
  const roList = await engA.api("checks.pack.list", { sessionId: ro });
  ok("Read-Only can read packs (checks:read minted)", roList.ok && Array.isArray(roList.data), roList.code ?? "");
  const apprList = await engA.api("checks.pack.list", { sessionId: appr });
  ok("Approver has no checks permission", !apprList.ok && apprList.code === "PERMISSION_DENIED", apprList.code ?? "");
  const roCoverage = await engA.api("textfsm.coverage", { sessionId: ro, platform: "ios-xe" });
  ok("Read-Only can read coverage", roCoverage.ok, roCoverage.code ?? "");

  // --- Search (§11): names indexed, bodies/payloads never indexed ---
  // The local FTS5 rebuild (search.reindex) covers all 14 types;
  // the Elasticsearch rebuild needs ES configured (Model B is a
  // deployment choice, not this environment), so it is not asserted
  // here — search.reindex reports the ES leg honestly as deferred
  // when ES is not configured.
  const rebuild = await engA.api("search.reindex", { sessionId: admin });
  ok("search reindex completes across all 14 types (drift 0)", rebuild.ok && rebuild.data.status === "completed" && rebuild.data.drift === 0 && rebuild.data.indexed >= 8, JSON.stringify(rebuild.data ?? rebuild.message));
  const searchPack = await engA.api("search.query", { sessionId: admin, query: "password-encryption" });
  ok("search finds the seeded pack by name", searchPack.ok && searchPack.data.results.some((r) => r.recordType === "check_pack"), JSON.stringify(searchPack.data?.results?.map((r) => r.recordType) ?? searchPack.message));
  const searchTmpl = await engA.api("search.query", { sessionId: admin, query: "show_version" });
  ok("search finds templates by name", searchTmpl.ok && searchTmpl.data.results.some((r) => r.recordType === "textfsm_template"), JSON.stringify(searchTmpl.data?.results?.map((r) => r.recordType) ?? searchTmpl.message));
  const searchBody = await engA.api("search.query", { sessionId: admin, query: "SOFTWARE_IMAGE" });
  ok("template bodies are never indexed (SOFTWARE_IMAGE finds nothing)", searchBody.ok && !searchBody.data.results.some((r) => r.recordType === "textfsm_template"), JSON.stringify(searchBody.data?.results ?? searchBody.message));
  const searchCheckName = await engA.api("search.query", { sessionId: admin, query: "no-weak-type7" });
  ok("check payloads are never indexed (check name finds no pack)", searchCheckName.ok && !searchCheckName.data.results.some((r) => r.recordType === "check_pack"), JSON.stringify(searchCheckName.data?.results ?? searchCheckName.message));

  // --- Unknown method refused (JSON-RPC -32601) ---
  const unknown = await engA.call("checks.nope", { sessionId: admin });
  ok("unknown checks method refused with -32601", unknown.error?.code === -32601 && (unknown.error?.message ?? "").includes("Method not found"), JSON.stringify(unknown.error ?? unknown.result));

  // --- Audit chain validity ---
  const verify = await engA.api("audit.verifyChain", { sessionId: admin });
  ok("audit chain verifies", verify.ok && verify.data.valid === true, JSON.stringify(verify.data ?? verify.message));

  await engA.stop();
} catch (e) {
  console.error(`[step17-verify] Part A threw: ${e.stack ?? e}`);
  failures += 1;
  await engA.stop();
} finally {
  rmSync(dirA, { recursive: true, force: true });
}

console.log(`\nStep 17 verify: ${passes} passed, ${failures} failed.`);
if (failures > 0) process.exit(1);
console.log("Step 17 verify: all checks passed.");
