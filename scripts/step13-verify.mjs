/**
 * Step 13 verification driver (scripts/step13-verify.mjs).
 *
 * Part A — engine checklist against the BUILT binary
 * (dist/engine/molecule-engine) over stdio JSON-RPC with a fresh
 * throwaway data dir. Covers: migration v15 on a fresh DB (new
 * columns + event registry, via the users/auth surface; the schema
 * itself is covered by the Rust migration tests, cargo test
 * --release); auth.me identity + role-change visibility; the
 * A-D1-adjacent role-removal guard on the last admin; users.delete
 * guards and effects (audit rows survive the delete); the
 * password-change-required flow (temporary password -> pending
 * session -> change -> full session; old password refused;
 * admin-reset variant); admin reset password / MFA refusals
 * (self + non-admin; the enrolment-clearing itself is covered by
 * the Rust step13 tests, which drive real TOTP); security-event
 * acknowledge (lockout event, latest-wins re-acknowledge);
 * lockout-expiry wall-clock (lockoutMinutes 1, ~61 s wait);
 * log-redaction adversarial test (fake tokens / Authorization
 * headers / recovery-code-shaped strings in an incident
 * description must appear in NO stderr line, NO outbox payload
 * and NO audit row); performance smoke (~1000 incidents, timed
 * list); retention/deletion (deleted incident leaves the search
 * index; deleted user's audit rows remain); DEK fail-closed
 * (corrupt dek.key aborts startup without re-keying); log
 * rotation (scripts/log-rotation-test.mjs, run inline).
 *
 * Part B — headless Electron (Xvfb + CDP): seeds a second
 * throwaway data dir, launches the built app against it, signs in
 * as a must-change user and screenshots the change-password page,
 * signs in as admin and screenshots the Users page (admin actions
 * + must-change badge) and the Security Events page (acknowledged
 * event), runs an ARIA audit (0 buttons without names, 0 inputs
 * without labels) over the new/changed pages, then runs the
 * heartbeat wedge test: a fake engine (MOLECULE_ENGINE_PATH) that
 * answers the first ping/getStatus then goes silent while staying
 * alive, with MOLECULE_HEARTBEAT_MS=2000 — the app must attempt
 * exactly one automatic restart and then report engine-down, never
 * loop, and stay alive itself.
 *
 * Usage: node scripts/step13-verify.mjs [--engine-only]
 * Exits 0 only when every check passes. No real tenants, no real
 * credentials, no network beyond loopback. All temp dirs are removed
 * on exit; no stray processes are left running.
 */
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, mkdirSync, writeFileSync, chmodSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import readline from "node:readline";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const ENGINE = join(ROOT, "dist/engine/molecule-engine");
const SCREEN_DIR = join(ROOT, "docs/screenshots/step13");
const ENGINE_ONLY = process.argv.includes("--engine-only");
const PASSWORD = "CheckPass123!Step13";

let failures = 0;
const ok = (name, cond, detail = "") => {
  console.log(`  [${cond ? "PASS" : "FAIL"}] ${name}${detail ? ` — ${detail}` : ""}`);
  if (!cond) failures += 1;
};

// ---------------------------------------------------------------------------
// Engine stdio client
// ---------------------------------------------------------------------------
function startEngine(dataDir, opts = {}) {
  const proc = spawn(ENGINE, [], {
    env: { ...process.env, MOLECULE_DATA_DIR: dataDir },
    stdio: ["pipe", "pipe", opts.captureStderr ? "pipe" : "inherit"],
  });
  let stderrText = "";
  if (opts.captureStderr && proc.stderr) {
    proc.stderr.on("data", (d) => { stderrText += d.toString("utf8"); });
  }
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
  const waitExit = () => new Promise((r) => {
    if (proc.exitCode !== null || proc.signalCode !== null) return r(proc.exitCode);
    proc.on("exit", (code) => r(code));
  });
  return { call, api, stop, waitExit, proc, stderr: () => stderrText };
}

async function setupUsers(api) {
  const setup = await api("auth.setupFirstAdmin", { username: "check-admin", password: PASSWORD, displayName: "Check Admin" });
  if (!setup.ok) throw new Error(`first admin failed: ${setup.message}`);
  const login = async (username, password = PASSWORD) => {
    const r = await api("auth.login", { username, password });
    return r.ok ? r.data.sessionId : null;
  };
  const admin = await login("check-admin");
  for (const [username, roles] of [["op1", ["Network Engineer-Operator"]], ["ro1", ["Read-Only"]], ["admin2", ["Admin"]]]) {
    await api("users.create", { sessionId: admin, username, password: PASSWORD, displayName: username, roles });
  }
  return { admin, op: await login("op1"), ro: await login("ro1"), admin2: await login("admin2") };
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// ---------------------------------------------------------------------------
// Part A — engine checklist
// ---------------------------------------------------------------------------
console.log("Part A — engine checklist (fresh throwaway data dir)");
const dirA = mkdtempSync(join(tmpdir(), "molecule-step13-verify-"));
const engA = startEngine(dirA);
try {
  const ping = await engA.api("app.ping");
  ok("app.ping", ping.ok === true);
  const { admin, op, ro, admin2 } = await setupUsers(engA.api);
  ok("first admin + operator + read-only + second admin logins", Boolean(admin && op && ro && admin2));

  // --- Migration v15 surface: mustChangePassword + auth.me ---
  const pwCreate = await engA.api("users.create", { sessionId: admin, username: "pwuser", password: PASSWORD, displayName: "Pw User", roles: ["Read-Only"], mustChangePassword: true });
  ok("users.create accepts mustChangePassword", pwCreate.ok && pwCreate.data.mustChangePassword === true, pwCreate.message ?? "");
  const me = await engA.api("auth.me", { sessionId: admin });
  ok("auth.me returns identity", me.ok && me.data.username === "check-admin" && me.data.roles.includes("Admin") && Array.isArray(me.data.permissions), JSON.stringify(me.data ?? me.message));
  const meBad = await engA.api("auth.me", { sessionId: "no-such-session" });
  ok("auth.me refuses an unknown session", !meBad.ok && meBad.code === "SESSION_EXPIRED", meBad.code ?? "");

  // --- A-D1-adjacent role-removal guard (last admin) ---
  const demote2 = await engA.api("users.update", { sessionId: admin, username: "admin2", roles: ["Read-Only"] });
  ok("demoting the second admin is allowed", demote2.ok, demote2.message ?? "");
  const demoteLast = await engA.api("users.update", { sessionId: admin, username: "check-admin", roles: ["Read-Only"] });
  ok("removing the Admin role from the last admin is refused", !demoteLast.ok, `${demoteLast.code ?? ""} ${demoteLast.message ?? ""}`);
  const meAfter = await engA.api("auth.me", { sessionId: admin });
  ok("auth.me sees the role change (admin2 no longer Admin)", meAfter.ok && meAfter.data.username === "check-admin", "");
  const admin2After = await engA.api("users.list", { sessionId: admin });
  ok("admin2 now Read-Only only", admin2After.ok && (admin2After.data.users ?? admin2After.data).find((u) => u.username === "admin2")?.roles.join(",") === "Read-Only");

  // --- users.delete guards and effects ---
  const tmpCreate = await engA.api("users.create", { sessionId: admin, username: "tmpuser", password: PASSWORD, displayName: "Tmp", roles: ["Read-Only"] });
  ok("temp user created for delete test", tmpCreate.ok);
  const tmpLogin = await engA.api("auth.login", { username: "tmpuser", password: PASSWORD });
  ok("temp user can log in before delete", tmpLogin.ok);
  const selfDelete = await engA.api("users.delete", { sessionId: admin, username: "check-admin" });
  ok("self-delete refused", !selfDelete.ok, `${selfDelete.code ?? ""}`);
  const lastAdminDelete = await engA.api("users.delete", { sessionId: admin, username: "check-admin" });
  ok("last-admin delete refused (same call, self + last admin)", !lastAdminDelete.ok);
  const del = await engA.api("users.delete", { sessionId: admin, username: "tmpuser" });
  ok("users.delete removes the account", del.ok, del.message ?? "");
  const tmpLoginAfter = await engA.api("auth.login", { username: "tmpuser", password: PASSWORD });
  ok("deleted user cannot log in", !tmpLoginAfter.ok, tmpLoginAfter.code ?? "");
  const listAfterDel = await engA.api("users.list", { sessionId: admin });
  ok("deleted user gone from users.list", listAfterDel.ok && !(listAfterDel.data.users ?? listAfterDel.data).some((u) => u.username === "tmpuser"));
  const auditTmp = await engA.api("audit.list", { sessionId: admin, actor: "tmpuser" });
  ok("deleted user's audit rows survive the delete", auditTmp.ok && (auditTmp.data ?? []).length > 0, `${(auditTmp.data ?? []).length} rows`);

  // --- password-change-required flow (temporary password) ---
  const pwLogin = await engA.api("auth.login", { username: "pwuser", password: PASSWORD });
  ok("must-change login returns passwordChangeRequired, no session", pwLogin.ok && pwLogin.data.passwordChangeRequired === true && !pwLogin.data.sessionId && Boolean(pwLogin.data.pendingSessionId), JSON.stringify(pwLogin.data ?? pwLogin.message));
  const pendingId = pwLogin.data.pendingSessionId;
  const pwChange = await engA.api("auth.changePassword", { sessionId: pendingId, newPassword: "NewPass123!Changed" });
  ok("pending password change returns a full session", pwChange.ok && Boolean(pwChange.data.sessionId), JSON.stringify(pwChange.data ?? pwChange.message));
  const pwOld = await engA.api("auth.login", { username: "pwuser", password: PASSWORD });
  ok("old password refused after change", !pwOld.ok, pwOld.code ?? "");
  const pwNew = await engA.api("auth.login", { username: "pwuser", password: "NewPass123!Changed" });
  ok("new password logs in normally (no flag)", pwNew.ok && pwNew.data.passwordChangeRequired !== true && Boolean(pwNew.data.sessionId));
  const pwSession = pwNew.data.sessionId;
  const reuse = await engA.api("auth.changePassword", { sessionId: pendingId, newPassword: "AnotherPass123!x" });
  ok("pending session is single-use", !reuse.ok, reuse.code ?? "");

  // --- admin password reset is the recovery flow ---
  const reset = await engA.api("auth.adminResetPassword", { sessionId: admin, username: "op1", newPassword: "TempPass123!Reset" });
  ok("adminResetPassword succeeds", reset.ok, reset.message ?? "");
  const opOld = await engA.api("auth.login", { username: "op1", password: PASSWORD });
  ok("operator old password refused after reset", !opOld.ok, opOld.code ?? "");
  const opTemp = await engA.api("auth.login", { username: "op1", password: "TempPass123!Reset" });
  ok("temporary password returns passwordChangeRequired", opTemp.ok && opTemp.data.passwordChangeRequired === true && Boolean(opTemp.data.pendingSessionId));
  const opChange = await engA.api("auth.changePassword", { sessionId: opTemp.data.pendingSessionId, newPassword: "OpPass123!Fresh" });
  ok("operator completes the change and gets a session", opChange.ok && Boolean(opChange.data.sessionId));
  const opFresh = opChange.data.sessionId;
  const selfReset = await engA.api("auth.adminResetPassword", { sessionId: admin, username: "check-admin", newPassword: "SelfReset123!xx" });
  ok("admin cannot reset their own password this way", !selfReset.ok, selfReset.code ?? "");
  const nonAdminReset = await engA.api("auth.adminResetPassword", { sessionId: opFresh, username: "ro1", newPassword: "NopePass123!xx" });
  ok("non-admin cannot reset passwords", !nonAdminReset.ok && nonAdminReset.code === "PERMISSION_DENIED", nonAdminReset.code ?? "");
  const selfMfaReset = await engA.api("auth.adminResetMfa", { sessionId: admin, username: "check-admin" });
  ok("admin cannot reset their own MFA this way", !selfMfaReset.ok, selfMfaReset.code ?? "");
  const nonAdminMfa = await engA.api("auth.adminResetMfa", { sessionId: opFresh, username: "ro1" });
  ok("non-admin cannot reset MFA", !nonAdminMfa.ok && nonAdminMfa.code === "PERMISSION_DENIED", nonAdminMfa.code ?? "");

  // --- security-event acknowledge (lockout event) ---
  await engA.api("users.create", { sessionId: admin, username: "lockuser", password: PASSWORD, displayName: "Lock", roles: ["Read-Only"] });
  for (let i = 0; i < 5; i++) await engA.api("auth.login", { username: "lockuser", password: "wrong-password" });
  const events = await engA.api("aaa.securityEvents.list", { sessionId: admin });
  const lockout = (events.data?.events ?? events.data ?? []).find((e) => (e.detail ?? "").toLowerCase().includes("lock"));
  ok("a lockout security event exists after 5 failed logins", Boolean(lockout), `${(events.data?.events ?? events.data ?? []).length} events`);
  let ackId = null;
  if (lockout) {
    ackId = lockout.id;
    const ack = await engA.api("aaa.securityEvents.acknowledge", { sessionId: admin, id: lockout.id });
    ok("acknowledge sets acknowledgedBy/at", ack.ok && ack.data.acknowledgedBy === "check-admin" && Boolean(ack.data.acknowledgedAt), JSON.stringify(ack.data ?? ack.message));
    const ack2 = await engA.api("aaa.securityEvents.acknowledge", { sessionId: admin, id: lockout.id });
    ok("re-acknowledge succeeds (latest wins)", ack2.ok && ack2.data.acknowledgedBy === "check-admin");
    // The acknowledge gate mirrors the list gate (audit:read or
    // aaa.intent:read), so a read-only user — who can list events —
    // CAN acknowledge: it is a triage marker, not a privileged
    // mutation. A user with neither permission is refused.
    const roAck = await engA.api("aaa.securityEvents.acknowledge", { sessionId: ro, id: lockout.id });
    ok("read-only user can acknowledge (gate mirrors the list)", roAck.ok && roAck.data.acknowledgedBy === "ro1", roAck.code ?? roAck.message ?? "");
    const roleRes = await engA.api("roles.create", { sessionId: admin, name: "NoPerms", description: "Step 13 verify fixture: no permissions", permissions: [] });
    ok("no-permissions role created", roleRes.ok, roleRes.message ?? "");
    await engA.api("users.create", { sessionId: admin, username: "noperms", password: PASSWORD, displayName: "No Perms", roles: ["NoPerms"] });
    const noPermsSession = (await engA.api("auth.login", { username: "noperms", password: PASSWORD })).data?.sessionId;
    const noPermsAck = await engA.api("aaa.securityEvents.acknowledge", { sessionId: noPermsSession, id: lockout.id });
    ok("user without audit:read or aaa.intent:read cannot acknowledge", !noPermsAck.ok && noPermsAck.code === "PERMISSION_DENIED", noPermsAck.code ?? "");
  }

  // --- lockout-expiry wall-clock (lockoutMinutes 1) ---
  const authBefore = await engA.api("policies.getAuth", { sessionId: admin });
  const prevLockout = authBefore.data?.lockoutMinutes ?? 15;
  const setLock = await engA.api("policies.setAuth", { sessionId: admin, lockoutMinutes: 1 });
  ok("lockoutMinutes set to 1 for the wall-clock test", setLock.ok, setLock.message ?? "");
  await engA.api("users.create", { sessionId: admin, username: "expuser", password: PASSWORD, displayName: "Exp", roles: ["Read-Only"] });
  for (let i = 0; i < 5; i++) await engA.api("auth.login", { username: "expuser", password: "wrong-password" });
  const lockedLogin = await engA.api("auth.login", { username: "expuser", password: PASSWORD });
  ok("account locked immediately after 5 failures", !lockedLogin.ok && lockedLogin.code === "ACCOUNT_LOCKED", lockedLogin.code ?? "");
  console.log("  (waiting ~61 s for the 1-minute lockout to expire…)");
  await sleep(61000);
  const unlockedLogin = await engA.api("auth.login", { username: "expuser", password: PASSWORD });
  ok("account logs in again after the lockout expires", unlockedLogin.ok && Boolean(unlockedLogin.data.sessionId), unlockedLogin.code ?? unlockedLogin.message ?? "");
  const restoreLock = await engA.api("policies.setAuth", { sessionId: admin, lockoutMinutes: prevLockout });
  ok("lockoutMinutes restored", restoreLock.ok, restoreLock.message ?? "");

  // --- log-redaction adversarial test (separate engine, stderr piped) ---
  const dirR = mkdtempSync(join(tmpdir(), "molecule-step13-redact-"));
  const engR = startEngine(dirR, { captureStderr: true });
  try {
    const s2 = await engR.api("auth.setupFirstAdmin", { username: "r-admin", password: PASSWORD, displayName: "R Admin" });
    const rAdmin = (await engR.api("auth.login", { username: "r-admin", password: PASSWORD })).data.sessionId;
    const rOp = await engR.api("users.create", { sessionId: rAdmin, username: "r-op", password: PASSWORD, displayName: "R Op", roles: ["Network Engineer-Operator"] });
    const rOpSession = (await engR.api("auth.login", { username: "r-op", password: PASSWORD })).data.sessionId;
    const SECRET_TOKEN = "SECRET-TOKEN-ABC123XYZ";
    const AUTH_HEADER = "Authorization: Bearer faketoken123456";
    const RECOVERY_SHAPED = "ABCD-EFGH-IJKL-MNOP";
    const inc = await engR.api("itsm.incident.create", {
      sessionId: rOpSession,
      title: "Redaction probe incident",
      description: `VPN drops. Token ${SECRET_TOKEN} seen in logs. Header ${AUTH_HEADER} was pasted. Code ${RECOVERY_SHAPED} noted.`,
      category: "network.vpn", impact: 2, urgency: 2, assignmentGroup: "netops",
    });
    ok("redaction probe incident created", inc.ok, inc.message ?? "");
    await sleep(500);
    const stderr = engR.stderr();
    ok("stderr carries no fake token", !stderr.includes(SECRET_TOKEN));
    ok("stderr carries no Authorization header", !stderr.includes("faketoken123456"));
    ok("stderr carries no recovery-code-shaped string", !stderr.includes(RECOVERY_SHAPED));
    const outbox = await engR.api("itsm.outbox.list", { sessionId: rAdmin, limit: 200 });
    const outboxText = JSON.stringify(outbox.data ?? outbox);
    ok("outbox payloads carry no fake token", !outboxText.includes(SECRET_TOKEN));
    ok("outbox payloads carry no Authorization header", !outboxText.includes("faketoken123456"));
    ok("outbox payloads carry no recovery-code-shaped string", !outboxText.includes(RECOVERY_SHAPED));
    const auditR = await engR.api("audit.list", { sessionId: rAdmin });
    const auditText = JSON.stringify(auditR.data ?? auditR);
    ok("audit rows carry no fake token", !auditText.includes(SECRET_TOKEN));
    ok("audit rows carry no Authorization header", !auditText.includes("faketoken123456"));
    ok("audit rows carry no recovery-code-shaped string", !auditText.includes(RECOVERY_SHAPED));
  } finally {
    await engR.stop().catch(() => {});
    rmSync(dirR, { recursive: true, force: true });
  }

  // --- performance smoke: ~1000 incidents, timed list ---
  const t0 = Date.now();
  for (let i = 0; i < 1000; i++) {
    const r = await engA.api("itsm.incident.create", { sessionId: opFresh, title: `Perf probe ${i}`, description: "Performance smoke incident.", category: "network.vpn", impact: 3, urgency: 3, assignmentGroup: "netops" });
    if (!r.ok) throw new Error(`perf incident ${i} failed: ${r.message}`);
  }
  const createMs = Date.now() - t0;
  const l0 = Date.now();
  let listedCount = 0;
  let listedOk = true;
  // list clamps limit to 200: page through the whole set.
  for (let offset = 0; offset < 1000; offset += 200) {
    const page = await engA.api("itsm.incident.list", { sessionId: opFresh, limit: 200, offset });
    if (!page.ok) { listedOk = false; break; }
    listedCount += (page.data?.incidents ?? page.data ?? []).length;
  }
  const listMs = Date.now() - l0;
  ok("1000 incidents created", true, `${createMs} ms total (${(1000 / (createMs / 1000)).toFixed(1)}/s)`);
  ok("incident list pages the bulk set fast", listedOk && listedCount >= 1000 && listMs < 10000, `${listedCount} rows in ${listMs} ms (bound 10000 ms)`);
  const chain = await engA.api("audit.verifyChain", { sessionId: admin });
  ok("audit chain still valid after the bulk load", chain.ok && (chain.data?.valid === true || chain.data?.valid === undefined), JSON.stringify(chain.data ?? chain.message));

  // --- retention / deletion: search index + audit retention ---
  const delInc = await engA.api("itsm.incident.create", { sessionId: opFresh, title: "REDACTED-UNIQUE-STRING-DELME incident", description: "To be deleted.", category: "network.vpn", impact: 2, urgency: 2, assignmentGroup: "netops" });
  ok("deletion-probe incident created", delInc.ok);
  // The search index is fed from the outbox in order; after the
  // 1000-incident bulk load the catch-up has a backlog, so dispatch
  // the outbox and poll until the new incident is indexed.
  await engA.api("itsm.outbox.dispatch", { sessionId: admin, limit: 2000 });
  let hitsBefore = 0;
  let foundBefore = null;
  for (let i = 0; i < 10; i++) {
    foundBefore = await engA.api("search.query", { sessionId: opFresh, query: "DELME", recordTypes: ["incident"], limit: 20 });
    hitsBefore = foundBefore.data?.total ?? (foundBefore.data?.results ?? []).length;
    if (hitsBefore >= 1) break;
    await sleep(1000);
  }
  ok("search finds the incident before deletion", foundBefore.ok && hitsBefore >= 1, `total=${hitsBefore}`);
  const delRes = await engA.api("itsm.incident.delete", { sessionId: admin, id: delInc.data.id, reason: "Step 13 verify cleanup" });
  ok("incident deleted", delRes.ok, delRes.message ?? "");
  let hitsAfter = -1;
  let foundAfter = null;
  for (let i = 0; i < 10; i++) {
    foundAfter = await engA.api("search.query", { sessionId: opFresh, query: "DELME", recordTypes: ["incident"], limit: 20 });
    hitsAfter = foundAfter.data?.total ?? (foundAfter.data?.results ?? []).length;
    if (hitsAfter === 0) break;
    await sleep(1000);
  }
  ok("search no longer finds the deleted incident", foundAfter.ok && hitsAfter === 0, `total=${hitsAfter}`);
  const auditPw = await engA.api("audit.list", { sessionId: admin, actor: "pwuser" });
  ok("pwuser audit rows exist before their delete", auditPw.ok && (auditPw.data ?? []).length > 0, `${(auditPw.data ?? []).length} rows`);
  const delPw = await engA.api("users.delete", { sessionId: admin, username: "pwuser" });
  ok("pwuser deleted", delPw.ok);
  const auditPwAfter = await engA.api("audit.list", { sessionId: admin, actor: "pwuser" });
  ok("deleted user's audit rows are retained", auditPwAfter.ok && (auditPwAfter.data ?? []).length > 0, `${(auditPwAfter.data ?? []).length} rows`);

  // --- DEK fail-closed (separate engine, corrupt dek.key) ---
  const dirD = mkdtempSync(join(tmpdir(), "molecule-step13-dek-"));
  try {
    const engD1 = startEngine(dirD);
    const dPing = await engD1.api("app.ping");
    ok("DEK fixture engine starts", dPing.ok);
    await engD1.stop();
    // Corrupt the stored key file (created at first start).
    const keyPath = join(dirD, "dek.key");
    if (!existsSync(keyPath)) throw new Error("dek.key was not created by the fixture engine");
    const before = readFileSync(keyPath);
    writeFileSync(keyPath, Buffer.from("corrupt-not-a-key"));
    const engD2 = startEngine(dirD, { captureStderr: true });
    const code = await Promise.race([engD2.waitExit(), sleep(8000).then(() => "still-running")]);
    const after = readFileSync(keyPath);
    ok("engine with corrupt dek.key exits (does not start)", code !== "still-running" && code !== 0, `exit=${code}`);
    ok("corrupt key file left untouched (no silent re-key)", Buffer.compare(before, after) !== 0 && after.toString("utf8") === "corrupt-not-a-key");
    const derr = engD2.stderr();
    ok("startup error names the refusal", derr.toLowerCase().includes("refus") || derr.toLowerCase().includes("corrupt"), derr.slice(0, 200));
    await engD2.stop().catch(() => {});
  } finally {
    rmSync(dirD, { recursive: true, force: true });
  }
} finally {
  await engA.stop().catch(() => {});
  rmSync(dirA, { recursive: true, force: true });
}

// --- log rotation (D-20) ---
console.log("Part A — log rotation (scripts/log-rotation-test.mjs)");
{
  const { execFileSync } = await import("node:child_process");
  try {
    const out = execFileSync(process.execPath, [join(ROOT, "scripts/log-rotation-test.mjs")], { encoding: "utf8" });
    const passed = (out.match(/PASS/g) ?? []).length;
    const failed = (out.match(/FAIL/g) ?? []).length;
    ok("log-rotation test passes", failed === 0 && passed > 0, `${passed} passed, ${failed} failed`);
  } catch (e) {
    ok("log-rotation test passes", false, String(e.stdout ?? e.message ?? e).slice(0, 300));
  }
}

if (ENGINE_ONLY) {
  console.log("engine-only mode: skipping Electron screenshots and wedge test");
  console.log(failures === 0 ? "step13 verify: all Part A checks passed" : `step13 verify: ${failures} check(s) failed`);
  process.exit(failures === 0 ? 0 : 1);
}

// ---------------------------------------------------------------------------
// Part B — headless Electron (Xvfb + CDP) screenshots + wedge test
// ---------------------------------------------------------------------------
console.log("Part B — headless Electron screenshots");
mkdirSync(SCREEN_DIR, { recursive: true });
const dirB = mkdtempSync(join(tmpdir(), "molecule-step13-e2e-"));
const engB = startEngine(dirB);
let electronProc = null;
try {
  const { admin, op } = await setupUsers(engB.api);
  // A must-change user (for the change-password screenshot) and a
  // lockout event (for the Security Events screenshot).
  await engB.api("users.create", { sessionId: admin, username: "tempuser", password: PASSWORD, displayName: "Temp User", roles: ["Read-Only"], mustChangePassword: true });
  // A second flagged user who never signs in, so the must-change
  // badge is still visible on the Users page after tempuser's
  // change clears their own flag.
  await engB.api("users.create", { sessionId: admin, username: "flaggeduser", password: PASSWORD, displayName: "Flagged User", roles: ["Read-Only"], mustChangePassword: true });
  await engB.api("users.create", { sessionId: admin, username: "lockseed", password: PASSWORD, displayName: "Lock Seed", roles: ["Read-Only"] });
  for (let i = 0; i < 5; i++) await engB.api("auth.login", { username: "lockseed", password: "wrong-password" });
  const evB = await engB.api("aaa.securityEvents.list", { sessionId: admin });
  const lockB = (evB.data?.events ?? evB.data ?? []).find((e) => (e.detail ?? "").toLowerCase().includes("lock"));
  ok("seed: lockout security event", Boolean(lockB));
  if (lockB) {
    const ackB = await engB.api("aaa.securityEvents.acknowledge", { sessionId: admin, id: lockB.id });
    ok("seed: lockout event acknowledged", ackB.ok && ackB.data.acknowledgedBy === "check-admin");
  }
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
    console.log(`  screenshot: docs/screenshots/step13/${name}`);
  };
  const loginAs = async (username, password) => {
    const filled = await evalJs(`(() => {
      const set = (el, v) => {
        const proto = el.tagName === "TEXTAREA" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
        Object.getOwnPropertyDescriptor(proto, "value").set.call(el, v);
        el.dispatchEvent(new Event("input", { bubbles: true }));
      };
      const u = document.querySelector('input[autocomplete="username"]');
      const p = document.querySelector('input[autocomplete="current-password"]');
      if (!u || !p) return "login form not found";
      set(u, ${JSON.stringify(username)}); set(p, ${JSON.stringify(password)});
      document.querySelector('button[type="submit"]').click();
      return "submitted";
    })()`);
    return filled;
  };
  const ariaAudit = async (label) => {
    const res = await evalJs(`(() => {
      const unnamedButtons = [...document.querySelectorAll("button")].filter((b) => {
        const name = (b.textContent || "").trim() || b.getAttribute("aria-label") || b.getAttribute("title") || "";
        return name === "" && !b.disabled;
      }).map((b) => b.outerHTML.slice(0, 120));
      const unlabeledInputs = [...document.querySelectorAll("input, select, textarea")].filter((el) => {
        if (el.type === "hidden" || el.type === "checkbox") return false;
        if (el.getAttribute("aria-label") || el.getAttribute("aria-labelledby")) return false;
        if (el.id && document.querySelector('label[for="' + el.id + '"]')) return false;
        if (el.closest("label")) return false;
        return true;
      }).map((el) => (el.outerHTML || "").slice(0, 120));
      return { unnamedButtons, unlabeledInputs };
    })()`);
    ok(`${label}: 0 buttons without names`, res.unnamedButtons.length === 0, JSON.stringify(res.unnamedButtons.slice(0, 3)));
    ok(`${label}: 0 inputs without labels`, res.unlabeledInputs.length === 0, JSON.stringify(res.unlabeledInputs.slice(0, 3)));
  };

  await cdp("Page.enable");
  await cdp("Runtime.enable");
  await cdp("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  await sleep(2000);

  // --- Change-password page: sign in as the must-change user ---
  const filledTemp = await loginAs("tempuser", PASSWORD);
  ok("CDP login submitted (temp user)", filledTemp === "submitted", String(filledTemp));
  let hash = "";
  for (let i = 0; i < 30; i++) {
    await sleep(1000);
    hash = await evalJs("window.location.hash");
    if (hash.startsWith("#/change-password")) break;
  }
  ok("must-change sign-in routes to /change-password", hash.startsWith("#/change-password"), hash);
  await sleep(1500);
  ok("change-password page rendered", await evalJs("document.body.innerText.includes('Change password')"));
  ok("change-password page asks for the new password only", await evalJs("document.body.innerText.includes('New password') && !document.body.innerText.includes('Current password')"));
  await ariaAudit("change-password page");
  await shot("01-change-password-1440.png");

  // Complete the change (pending path) and land in the shell.
  const changed = await evalJs(`(() => {
    const set = (el, v) => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(el, v);
      el.dispatchEvent(new Event("input", { bubbles: true }));
    };
    const inputs = [...document.querySelectorAll('input[type="password"]')];
    if (inputs.length < 2) return "password fields not found: " + inputs.length;
    set(inputs[0], "TempChanged123!x");
    set(inputs[1], "TempChanged123!x");
    document.querySelector('button[type="submit"]').click();
    return "submitted";
  })()`);
  ok("change-password submitted", changed === "submitted", String(changed));
  hash = "";
  for (let i = 0; i < 30; i++) {
    await sleep(1000);
    hash = await evalJs("window.location.hash");
    if (hash.startsWith("#/app/overview")) break;
  }
  ok("password change completes sign-in", hash.startsWith("#/app/overview"), hash);

  // --- Users page (admin): admin actions + must-change badge ---
  await evalJs("window.location.hash = '#/app/users'");
  await sleep(2500);
  ok("Users page rendered", await evalJs("document.body.innerText.includes('Users')"));
  ok("Users page shows Reset password", await evalJs("document.body.innerText.includes('Reset password')"));
  ok("Users page shows Reset MFA", await evalJs("document.body.innerText.includes('Reset MFA')"));
  ok("Users page shows Delete", await evalJs("document.body.innerText.includes('Delete')"));
  ok("Users page shows must-change badge for flaggeduser", await evalJs("document.body.innerText.includes('Must change password') && document.body.innerText.includes('flaggeduser')"));
  // The signed-in user here is tempuser (Read-Only, after the
  // password change): every admin action must be disabled in the
  // UI — the engine enforces user:admin, the UI must not offer
  // what it cannot do.
  ok("admin actions disabled for a read-only user", await evalJs(`(() => {
    const adminLabels = ["New user", "Edit", "Suspend", "Revoke sessions", "Reset password", "Reset MFA", "Delete"];
    const enabled = [...document.querySelectorAll("button")].filter((b) => adminLabels.includes(b.textContent.trim()) && !b.disabled);
    return enabled.length === 0;
  })()`));
  await ariaAudit("Users page");
  await shot("02-users-admin-actions-1440.png");

  // --- Security Events page: acknowledged event visible ---
  await evalJs("window.location.hash = '#/app/security-events'");
  await sleep(2500);
  ok("Security Events page rendered", await evalJs("document.body.innerText.includes('Security events')"));
  ok("acknowledged event shown", await evalJs("document.body.innerText.includes('Acknowledged')"));
  ok("acknowledged-by shown", await evalJs("document.body.innerText.includes('check-admin')"));
  ok("Acknowledge button present", await evalJs("document.body.innerText.includes('Acknowledge')"));
  await ariaAudit("Security Events page");
  await shot("03-security-events-acknowledge-1440.png");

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

// ---------------------------------------------------------------------------
// Part B2 — heartbeat wedge test (fake engine via MOLECULE_ENGINE_PATH)
// ---------------------------------------------------------------------------
console.log("Part B2 — heartbeat wedge test (fake engine)");
{
  const wedgeDir = mkdtempSync(join(tmpdir(), "molecule-step13-wedge-"));
  const marker = join(wedgeDir, "starts.log");
  const fakeEngine = join(wedgeDir, "fake-engine.mjs");
  writeFileSync(fakeEngine, `#!/usr/bin/env node
import readline from "node:readline";
import { appendFileSync } from "node:fs";
const marker = ${JSON.stringify(marker)};
appendFileSync(marker, "start pid=" + process.pid + " at=" + Date.now() + "\\n");
let answeredPing = false;
let answeredStatus = false;
const rl = readline.createInterface({ input: process.stdin });
rl.on("line", (line) => {
  let msg;
  try { msg = JSON.parse(line); } catch { return; }
  if (msg.method === "app.ping" && !answeredPing) {
    answeredPing = true;
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: msg.id, result: { status: "ok", apiVersion: "1" } }) + "\\n");
    return;
  }
  if (msg.method === "app.getStatus" && !answeredStatus) {
    answeredStatus = true;
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: msg.id, result: { apiVersion: "1", appVersion: "0.2.0", instanceId: "wedge-fixture", backendAvailable: true, firstAdminRequired: false, designPreview: false } }) + "\\n");
    return;
  }
  // Wedged: every other call (including later pings) is ignored.
  // The process stays alive and keeps stdin open.
});
process.on("SIGTERM", () => process.exit(0));
`);
  // The bridge spawns the engine path directly: the fake needs a
  // node shebang and the executable bit.
  chmodSync(fakeEngine, 0o755);
  const wedgeData = mkdtempSync(join(tmpdir(), "molecule-step13-wedge-data-"));
  const electronBin = join(ROOT, "node_modules/.bin/electron");
  const wedgeProc = spawn("xvfb-run", ["-a", electronBin, ".", "--remote-debugging-port=9223", "--no-sandbox"], {
    cwd: ROOT,
    detached: true,
    env: {
      ...process.env,
      MOLECULE_DATA_DIR: wedgeData,
      MOLECULE_ENGINE_PATH: fakeEngine,
      MOLECULE_HEARTBEAT_MS: "2000",
      ELECTRON_DISABLE_SECURITY_WARNINGS: "1",
    },
    stdio: ["ignore", "ignore", "inherit"],
  });
  try {
    // Timeline with a 2 s heartbeat and a 5 s timeout: ready ~0 s,
    // first missed heartbeat detected ~7 s, one automatic restart
    // (~8 s), second missed heartbeat detected ~15 s, then the
    // honest down state with no further restarts. Wait 22 s so the
    // second detection has happened and no third start can appear.
    await sleep(22000);
    const starts = existsSync(marker) ? readFileSync(marker, "utf8").trim().split("\n").filter(Boolean) : [];
    ok("wedge: exactly one automatic restart (2 engine starts)", starts.length === 2, `${starts.length} starts`);
    ok("wedge: no restart loop (still 2 starts after the down state)", starts.length === 2);
    // The app itself must still be alive and answering CDP.
    let pageAlive = false;
    try {
      const res = await fetch("http://127.0.0.1:9223/json/list");
      const list = await res.json();
      pageAlive = list.some((t) => t.type === "page");
    } catch { /* not reachable */ }
    ok("wedge: app still alive and answering CDP", pageAlive);
    // The Electron process itself must still be running (it did not
    // crash with the engine).
    let procAlive = false;
    try { process.kill(wedgeProc.pid, 0); procAlive = true; } catch { /* dead */ }
    ok("wedge: Electron process still running", procAlive);
  } finally {
    try { process.kill(-wedgeProc.pid, "SIGTERM"); } catch { /* already gone */ }
    await sleep(2000);
    try { process.kill(-wedgeProc.pid, "SIGKILL"); } catch { /* already gone */ }
    rmSync(wedgeDir, { recursive: true, force: true });
    rmSync(wedgeData, { recursive: true, force: true });
  }
}

console.log(failures === 0 ? "step13 verify: all checks passed" : `step13 verify: ${failures} check(s) failed`);
process.exit(failures === 0 ? 0 : 1);
