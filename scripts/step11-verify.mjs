/**
 * Step 11 verification driver (scripts/step11-verify.mjs).
 *
 * Part A — engine checklist against the BUILT binary
 * (dist/engine/molecule-engine) over stdio JSON-RPC with a fresh
 * throwaway data dir, talking to a loopback stub Elasticsearch
 * implemented in this file (Node http server mimicking the ES REST
 * subset the provider uses: GET /, _cluster/health, index CRUD,
 * _bulk, _search, _doc DELETE, _delete_by_query). Covers: status
 * honesty on a fresh DB (provider fts5, ES not-configured with the
 * Step 11 note, pinned version 9.5.7, OPEN-11-1 bundling gate) +
 * getConfig defaults; configure (Model B, loopback stub URL,
 * apiKeySecretId) -> probe available + cluster version; index on
 * create/update/delete incl. soft-delete removal; both indexes
 * maintained; rebuild identical; permission-aware results via ES;
 * redaction fail-closed (AKIA value never in the stub index, never
 * searchable; API-key value never in any response); ranking
 * (title outranks body); degrade (stub down -> provider fts5,
 * degraded true, D-10 notice verbatim, FTS5 serves, no stale ES
 * results; probe after recovery -> ES primary again, pending
 * drained); configure validation + search:admin gating; audit
 * chain valid. Migration fresh->v13 is covered by the Rust
 * migration tests (cargo test --release), not here.
 *
 * Part B — headless Electron (Xvfb + CDP): seeds a second throwaway
 * data dir through the engine (admin + one incident, ES configured
 * against a second stub that stays up for the session), launches
 * the built app against it, signs in via CDP, opens /app/search
 * (provider Elasticsearch), /app/search/status (ES card, available)
 * and — with the stub stopped — /app/search again (D-10 notice
 * banner), screenshotting each into docs/screenshots/step11/.
 *
 * Usage: node scripts/step11-verify.mjs [--engine-only]
 * Exits 0 only when every check passes. No real cluster, no real
 * credentials, no network beyond loopback. All temp dirs are removed
 * on exit; no stray processes are left running.
 */
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import http from "node:http";
import readline from "node:readline";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const ENGINE = join(ROOT, "dist/engine/molecule-engine");
const SCREEN_DIR = join(ROOT, "docs/screenshots/step11");
const ENGINE_ONLY = process.argv.includes("--engine-only");
const PASSWORD = "CheckPass123!Step11";
const API_KEY_VALUE = "verify-api-key-TESTVALUE-step11";

let failures = 0;
const ok = (name, cond, detail = "") => {
  console.log(`  [${cond ? "PASS" : "FAIL"}] ${name}${detail ? ` — ${detail}` : ""}`);
  if (!cond) failures += 1;
};

// ---------------------------------------------------------------------------
// Loopback Elasticsearch stub (Node http). State lives in `stub`.
// ---------------------------------------------------------------------------
function startStub() {
  const stub = {
    docs: new Map(),
    indexExists: false,
    down: false,
    authHeaders: [],
    server: null,
    port: 0,
  };
  const searchDocs = (body) => {
    if (body.aggs) {
      const counts = {};
      for (const doc of stub.docs.values()) {
        counts[doc.record_type] = (counts[doc.record_type] || 0) + 1;
      }
      const buckets = Object.entries(counts)
        .sort(([a], [b]) => (a < b ? -1 : 1))
        .map(([key, doc_count]) => ({ key, doc_count }));
      return { hits: { total: { value: 0 }, hits: [] }, aggregations: { by_type: { buckets } } };
    }
    const q = body.query || {};
    const boolQ = q.bool || {};
    const must = boolQ.must || [];
    const filter = boolQ.filter || [];
    const scored = [];
    for (const [id, doc] of stub.docs) {
      let pass = true;
      for (const f of filter) {
        if (f.terms?.record_type && !f.terms.record_type.includes(doc.record_type)) pass = false;
        if (f.term) {
          for (const [field, want] of Object.entries(f.term)) {
            if (doc[field] !== want) pass = false;
          }
        }
        if (f.range?.created_at) {
          if (f.range.created_at.gte && doc.created_at < f.range.created_at.gte) pass = false;
          if (f.range.created_at.lte && doc.created_at > f.range.created_at.lte) pass = false;
        }
      }
      if (!pass) continue;
      if (q.match_all) { scored.push([1, id, doc]); continue; }
      const title = (doc.title || "").toLowerCase();
      const bodyText = (doc.body || "").toLowerCase();
      let score = 0;
      for (const clause of must) {
        const mm = clause.multi_match;
        if (!mm) continue;
        const query = (mm.query || "").toLowerCase();
        if (mm.type === "phrase") {
          if (title.includes(query)) score += 10;
          else if (bodyText.includes(query)) score += 1;
          else { score = -1; break; }
        } else {
          const terms = query.split(/\s+/).filter(Boolean);
          const inTitle = terms.every((t) => title.includes(t));
          const inBody = terms.every((t) => bodyText.includes(t));
          if (inTitle) score += 10;
          else if (inBody) score += 1;
          else { score = -1; break; }
        }
      }
      if (score >= 0) scored.push([score, id, doc]);
    }
    scored.sort((a, b) => b[0] - a[0] || (a[1] < b[1] ? -1 : 1));
    const size = body.size ?? 10;
    return {
      hits: {
        total: { value: scored.length },
        hits: scored.slice(0, size).map(([score, id, doc]) => ({ _id: id, _score: score, _source: doc })),
      },
    };
  };
  const server = http.createServer((req, res) => {
    const auth = req.headers.authorization || "";
    if (auth) stub.authHeaders.push(auth);
    if (stub.down) { req.socket.destroy(); return; }
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => {
      const raw = Buffer.concat(chunks).toString("utf8");
      const url = req.url || "/";
      const send = (status, obj) => {
        const body = JSON.stringify(obj);
        res.writeHead(status, { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(body) });
        res.end(body);
      };
      if (req.method === "GET" && url === "/") return send(200, { version: { number: "9.5.7" }, cluster_name: "stub" });
      if (req.method === "GET" && url === "/_cluster/health") return send(200, { status: "green", cluster_name: "stub" });
      if (req.method === "GET" && url === "/molecule_itsm_v1") {
        return stub.indexExists
          ? send(200, { molecule_itsm_v1: { mappings: {} } })
          : send(404, { error: { type: "index_not_found_exception" } });
      }
      if (req.method === "PUT" && url === "/molecule_itsm_v1") { stub.indexExists = true; return send(200, { acknowledged: true }); }
      if (req.method === "DELETE" && url === "/molecule_itsm_v1") { stub.indexExists = false; stub.docs.clear(); return send(200, { acknowledged: true }); }
      if (req.method === "POST" && url === "/_bulk") {
        const items = [];
        const lines = raw.split("\n");
        for (let i = 0; i < lines.length; i += 2) {
          if (!lines[i].trim()) continue;
          let action; try { action = JSON.parse(lines[i]); } catch { continue; }
          const id = action?.index?._id;
          if (!id || lines[i + 1] === undefined) continue;
          let doc; try { doc = JSON.parse(lines[i + 1]); } catch { continue; }
          stub.docs.set(id, doc);
          items.push({ index: { _id: id, status: 201 } });
        }
        return send(200, { errors: false, items });
      }
      if (req.method === "POST" && url === "/molecule_itsm_v1/_search") {
        let parsed = {};
        try { parsed = JSON.parse(raw || "{}"); } catch { /* empty */ }
        return send(200, searchDocs(parsed));
      }
      if (req.method === "DELETE" && url.startsWith("/molecule_itsm_v1/_doc/")) {
        const id = decodeURIComponent(url.slice("/molecule_itsm_v1/_doc/".length));
        stub.docs.delete(id);
        return send(200, { result: "deleted" });
      }
      if (req.method === "POST" && url === "/molecule_itsm_v1/_delete_by_query") {
        let parsed = {};
        try { parsed = JSON.parse(raw || "{}"); } catch { /* empty */ }
        const rt = parsed?.query?.term?.record_type;
        let deleted = 0;
        for (const [id, doc] of [...stub.docs]) {
          if (!rt || doc.record_type === rt) { stub.docs.delete(id); deleted += 1; }
        }
        return send(200, { deleted });
      }
      return send(404, { error: "not found" });
    });
  });
  return new Promise((resolve) => {
    server.listen(0, "127.0.0.1", () => {
      stub.server = server;
      stub.port = server.address().port;
      resolve(stub);
    });
  });
}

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
  for (const [username, roles] of [["op1", ["Network Engineer-Operator"]], ["ro1", ["Read-Only"]], ["appr1", ["Approver"]]]) {
    await api("users.create", { sessionId: admin, username, password: PASSWORD, displayName: username, roles });
  }
  return { admin, op: await login("op1"), ro: await login("ro1"), appr: await login("appr1") };
}

const incident = async (api, op, title, description) =>
  api("itsm.incident.create", { sessionId: op, title, description, category: "network.link-down", impact: 2, urgency: 2, assignmentGroup: "netops" });

// ---------------------------------------------------------------------------
// Part A — engine checklist
// ---------------------------------------------------------------------------
console.log("Part A — engine checklist (fresh throwaway data dir)");
const stubA = await startStub();
const dirA = mkdtempSync(join(tmpdir(), "molecule-step11-verify-"));
const engA = startEngine(dirA);
try {
  const ping = await engA.api("app.ping");
  ok("app.ping", ping.ok === true);
  const { admin, op, ro, appr } = await setupUsers(engA.api);
  ok("first admin + operator + approver + read-only logins", Boolean(admin && op && ro && appr));

  // --- Status honesty on a fresh DB ---
  const st0 = await engA.api("search.status", { sessionId: admin });
  ok("fresh status: provider fts5", st0.ok && st0.data?.provider === "fts5");
  ok("fresh status: ES not-configured with Step 11 note", st0.ok && st0.data?.elasticsearch?.state === "not-configured" && (st0.data?.elasticsearch?.note ?? "").includes("Step 11"), st0.data?.elasticsearch?.note);
  ok("fresh status: pinned version 9.5.7", st0.ok && st0.data?.elasticsearch?.pinnedVersion === "9.5.7");
  ok("fresh status: bundling gate cites OPEN-11-1", st0.ok && (st0.data?.elasticsearch?.bundlingGate ?? "").includes("OPEN-11-1"));
  const cfg0 = await engA.api("search.elasticsearch.getConfig", { sessionId: admin });
  ok("fresh getConfig: disabled, model b, no secret", cfg0.ok && cfg0.data?.enabled === false && cfg0.data?.model === "b" && cfg0.data?.apiKeySecretId === null, JSON.stringify(cfg0.data));
  const health0 = await engA.api("health.list", { sessionId: admin });
  const esHealth0 = (health0.data ?? []).find((e) => e.service === "search-elasticsearch");
  ok("health.list has search-elasticsearch entry (not-configured)", Boolean(esHealth0) && esHealth0.state === "not-configured", JSON.stringify(esHealth0));

  // --- Configure validation + gating (before a working config) ---
  const secret = await engA.api("aaa.secrets.create", { sessionId: admin, name: "es-api-key", kind: "api-key", reference: "elasticsearch/local", value: API_KEY_VALUE });
  ok("API-key secret created", secret.ok === true, secret.message ?? "");
  const secretId = secret.data.id;
  const badUrl = await engA.api("search.elasticsearch.configure", { sessionId: admin, model: "b", baseUrl: "http://192.168.1.10:9200", apiKeySecretId: secretId });
  ok("non-loopback Model B URL refused", !badUrl.ok && (badUrl.message ?? "").includes("loopback"), badUrl.message ?? "");
  const badSecret = await engA.api("search.elasticsearch.configure", { sessionId: admin, model: "b", baseUrl: `http://127.0.0.1:${stubA.port}`, apiKeySecretId: "secret-no-such" });
  ok("unknown API-key secret refused", !badSecret.ok && (badSecret.message ?? "").includes("does not exist"), badSecret.message ?? "");
  const opCfg = await engA.api("search.elasticsearch.configure", { sessionId: op, model: "b", baseUrl: `http://127.0.0.1:${stubA.port}`, apiKeySecretId: secretId });
  ok("operator cannot configure (search:admin)", !opCfg.ok && opCfg.code === "PERMISSION_DENIED", opCfg.message ?? "");

  // --- Configure + probe ---
  const cfg = await engA.api("search.elasticsearch.configure", { sessionId: admin, model: "b", baseUrl: `http://127.0.0.1:${stubA.port}`, apiKeySecretId: secretId });
  ok("configure Model B against the stub", cfg.ok && cfg.data?.enabled === true && cfg.data?.model === "b" && cfg.data?.clusterVersion === "9.5.7", JSON.stringify(cfg.data));
  ok("configure response never carries the API-key value", cfg.ok && !JSON.stringify(cfg.data).includes("TESTVALUE"));
  const probe = await engA.api("search.elasticsearch.probe", { sessionId: admin });
  ok("probe reports available + cluster version", probe.ok && probe.data?.state === "available" && probe.data?.clusterVersion === "9.5.7", JSON.stringify(probe.data));
  const health1 = await engA.api("health.list", { sessionId: admin });
  const esHealth1 = (health1.data ?? []).find((e) => e.service === "search-elasticsearch");
  ok("health.list entry running after probe", Boolean(esHealth1) && esHealth1.state === "running", JSON.stringify(esHealth1));

  // --- Index on create / update / delete; both indexes maintained ---
  const inc = await incident(engA.api, op, "Zebra verify incident", "Uplink drops every few minutes.");
  ok("incident created", inc.ok === true, inc.message ?? "");
  const incId = inc.data.id;
  const incNumber = inc.data.number;
  const q1 = await engA.api("search.query", { sessionId: admin, query: "zebra verify" });
  ok("search via ES after create", q1.ok && q1.data?.provider === "elasticsearch" && q1.data?.degraded === false && q1.data?.results?.length === 1 && q1.data?.results[0]?.recordId === incId, JSON.stringify(q1.data?.provider));
  ok("stub holds the incident doc", stubA.docs.has(`incident:${incNumber}`));
  const upd = await engA.api("itsm.incident.update", { sessionId: op, id: incId, version: inc.data.version, title: "Zebra verify incident resolved" });
  ok("incident updated", upd.ok === true, upd.message ?? "");
  const q2 = await engA.api("search.query", { sessionId: admin, query: "zebra resolved" });
  ok("updated title searchable via ES", q2.ok && q2.data?.results?.length === 1);
  const st1 = await engA.api("search.status", { sessionId: admin });
  ok("both indexes agree (incident count 1)", st1.ok && st1.data?.counts?.incident === 1 && st1.data?.elasticsearch?.counts?.incident === 1, JSON.stringify({ fts: st1.data?.counts?.incident, es: st1.data?.elasticsearch?.counts?.incident }));

  // --- Permission-aware results via ES ---
  const qAppr = await engA.api("search.query", { sessionId: appr, query: "zebra verify" });
  ok("approver sees no incident results via ES", qAppr.ok && qAppr.data?.provider === "elasticsearch" && (qAppr.data?.results?.length ?? -1) === 0);
  const qRo = await engA.api("search.query", { sessionId: ro, query: "zebra verify" });
  ok("read-only sees the incident via ES", qRo.ok && qRo.data?.results?.length === 1);

  // --- Ranking: title outranks body ---
  const t1 = await incident(engA.api, op, "Quokka core outage", "Routine note.");
  const t2 = await incident(engA.api, op, "Routine maintenance window", "Investigating a quokka-related alert.");
  const qRank = await engA.api("search.query", { sessionId: admin, query: "quokka" });
  ok("title match outranks body match via ES", qRank.ok && qRank.data?.results?.length === 2 && qRank.data?.results[0]?.recordId === t1.data.id, JSON.stringify(qRank.data?.results?.map((r) => r.recordId)));
  ok("snippets non-empty", qRank.ok && (qRank.data?.results[0]?.snippet ?? "").length > 0);

  // --- Redaction fail-closed ---
  const akia = ["AKIA", "IOSFODNN7EXAMPLE"].join("");
  const leak = await incident(engA.api, op, "Leaked key in ticket", `The key ${akia} was pasted here.`);
  ok("leak incident created", leak.ok === true, leak.message ?? "");
  await engA.api("search.query", { sessionId: admin, query: "leaked key" });
  const dump = JSON.stringify([...stubA.docs.values()]);
  ok("AKIA value never in the stub index", !dump.includes(akia));
  ok("API-key value never in the stub index", !dump.includes("TESTVALUE"));
  const qAkia = await engA.api("search.query", { sessionId: admin, query: akia });
  ok("AKIA value not searchable via ES", qAkia.ok && (qAkia.data?.results?.length ?? -1) === 0);
  ok("every stub request carried ApiKey auth (and only that)", stubA.authHeaders.length > 0 && stubA.authHeaders.every((h) => h === `ApiKey ${API_KEY_VALUE}`));

  // --- Degrade: stub down -> FTS5 + D-10 notice; recover -> ES again ---
  stubA.down = true;
  const qDown = await engA.api("search.query", { sessionId: admin, query: "zebra verify" });
  ok("stub down: provider fts5, degraded, D-10 notice verbatim", qDown.ok && qDown.data?.provider === "fts5" && qDown.data?.degraded === true && qDown.data?.degradationNotice === "search degraded — Elasticsearch unavailable", JSON.stringify({ p: qDown.data?.provider, d: qDown.data?.degraded, n: qDown.data?.degradationNotice }));
  ok("stub down: FTS5 still serves the incident", qDown.ok && qDown.data?.results?.length === 1 && qDown.data?.results[0]?.recordId === incId);
  const stDown = await engA.api("search.status", { sessionId: admin });
  ok("status reports degraded + notice while down", stDown.ok && stDown.data?.degraded === true && stDown.data?.degradationNotice === "search degraded — Elasticsearch unavailable" && stDown.data?.elasticsearch?.state === "unavailable");
  // A record created while the cluster is down is queued, never lost.
  const downInc = await incident(engA.api, op, "While down incident", "Created during the outage.");
  ok("incident created while ES down (FTS5 still works)", downInc.ok === true, downInc.message ?? "");
  // A query runs catch-up: the mirror attempt fails and the record is queued.
  const qDownInc = await engA.api("search.query", { sessionId: admin, query: "while down incident" });
  ok("record created while down is served by FTS5", qDownInc.ok && qDownInc.data?.provider === "fts5" && qDownInc.data?.results?.length === 1);
  const stQueued = await engA.api("search.status", { sessionId: admin });
  ok("pending queue holds the record created while down", stQueued.ok && (stQueued.data?.elasticsearch?.pendingDocuments ?? 0) >= 1, JSON.stringify(stQueued.data?.elasticsearch?.pendingDocuments));
  stubA.down = false;
  const probe2 = await engA.api("search.elasticsearch.probe", { sessionId: admin });
  ok("probe after recovery reports degraded (pending queue) not available", probe2.ok && probe2.data?.state === "degraded", JSON.stringify(probe2.data?.state));
  const qUp = await engA.api("search.query", { sessionId: admin, query: "zebra verify" });
  ok("after recovery: ES primary again, pending drained", qUp.ok && qUp.data?.provider === "elasticsearch" && qUp.data?.degraded === false && qUp.data?.results?.length === 1);

  // --- Rebuild identical ---
  const beforeIds = [...stubA.docs.keys()].sort();
  stubA.docs.clear();
  stubA.indexExists = false;
  const rebuilt = await engA.api("search.elasticsearch.rebuild", { sessionId: admin });
  ok("rebuild completes with zero drift", rebuilt.ok && rebuilt.data?.status === "completed" && rebuilt.data?.drift === 0, JSON.stringify(rebuilt.data));
  const afterIds = [...stubA.docs.keys()].sort();
  ok("rebuild restores the identical doc set", JSON.stringify(afterIds) === JSON.stringify(beforeIds), `${beforeIds.length} vs ${afterIds.length}`);

  // --- Soft-delete removes the ES document ---
  const del = await engA.api("itsm.incident.delete", { sessionId: admin, id: incId, reason: "verify cleanup" });
  ok("incident soft-deleted", del.ok === true, del.message ?? "");
  const qDel = await engA.api("search.query", { sessionId: admin, query: "zebra verify" });
  ok("deleted incident not searchable via ES", qDel.ok && (qDel.data?.results?.length ?? -1) === 0);
  ok("deleted incident doc removed from the stub", !stubA.docs.has(`incident:${incNumber}`));

  // --- Disable returns to FTS5-only ---
  const dis = await engA.api("search.elasticsearch.disable", { sessionId: admin });
  ok("disable returns enabled=false", dis.ok && dis.data?.enabled === false);
  const stDis = await engA.api("search.status", { sessionId: admin });
  ok("after disable: ES not-configured, provider fts5", stDis.ok && stDis.data?.elasticsearch?.state === "not-configured" && stDis.data?.provider === "fts5");

  // --- Audit chain ---
  const audit = await engA.api("audit.verifyChain", { sessionId: admin });
  ok("audit chain valid", audit.ok && audit.data?.valid === true && (audit.data?.checked ?? 0) > 0, JSON.stringify(audit.data));
} finally {
  await engA.stop();
  stubA.server.close();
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
const stubB = await startStub();
const dirB = mkdtempSync(join(tmpdir(), "molecule-step11-e2e-"));
const engB = startEngine(dirB);
let electronProc = null;
try {
  const { admin, op } = await setupUsers(engB.api);
  const secretB = await engB.api("aaa.secrets.create", { sessionId: admin, name: "es-api-key", kind: "api-key", reference: "elasticsearch/local", value: API_KEY_VALUE });
  ok("seed: API-key secret created", secretB.ok === true, secretB.message ?? "");
  const cfgB = await engB.api("search.elasticsearch.configure", { sessionId: admin, model: "b", baseUrl: `http://127.0.0.1:${stubB.port}`, apiKeySecretId: secretB.data.id });
  ok("seed: ES configured against the stub", cfgB.ok && cfgB.data?.enabled === true && cfgB.data?.clusterVersion === "9.5.7", cfgB.message ?? "");
  const incB = await incident(engB.api, op, "Zebra verify incident", "Uplink drops every few minutes.");
  ok("seed: incident created", incB.ok === true, incB.message ?? "");
  await engB.api("search.query", { sessionId: admin, query: "zebra verify" });
  ok("seed: incident indexed in the stub", stubB.docs.has(`incident:${incB.data.number}`));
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
    console.log(`  screenshot: docs/screenshots/step11/${name}`);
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

  // Search page: provider Elasticsearch, incident found.
  await evalJs("window.location.hash = '#/app/search?q=zebra%20verify'");
  await sleep(3000);
  ok("search page shows the incident", await evalJs("document.body.innerText.includes('Zebra verify incident')"));
  ok("search page names the Elasticsearch provider", await evalJs("document.body.innerText.includes('Elasticsearch')"));
  await shot("01-search-elasticsearch-1440.png");

  // Status page: ES card, available.
  await evalJs("window.location.hash = '#/app/search/status'");
  await sleep(2500);
  ok("status page shows the Elasticsearch card", await evalJs("document.body.innerText.includes('Elasticsearch') && document.body.innerText.includes('Deployment model')"));
  ok("status page shows ES available", await evalJs("document.body.innerText.includes('available')"));
  ok("status page shows the bundling gate note", await evalJs("document.body.innerText.includes('OPEN-11-1')"));
  ok("status page shows ES administration", await evalJs("document.body.innerText.includes('Elasticsearch administration') && document.body.innerText.includes('Configure Elasticsearch')"));
  await shot("02-search-status-es-1440.png");

  // Degraded: stop the stub, search again — the D-10 notice appears.
  stubB.down = true;
  await evalJs("window.location.hash = '#/app/search?q=zebra%20verify'");
  await sleep(3000);
  ok("degraded search shows the D-10 notice", await evalJs("document.body.innerText.includes('search degraded — Elasticsearch unavailable')"));
  ok("degraded search still shows the incident (FTS5)", await evalJs("document.body.innerText.includes('Zebra verify incident')"));
  await shot("03-search-degraded-1440.png");
  stubB.down = false;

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
  stubB.server.close();
  rmSync(dirB, { recursive: true, force: true });
}
console.log(`Step 11 verification done — total failures: ${failures}`);
process.exit(failures > 0 ? 1 : 0);
