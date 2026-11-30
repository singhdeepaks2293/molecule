/**
 * Engine smoke test for the Molecule MVP check (scripts/docker-check.sh).
 * Spawns the built engine binary (dist/engine/molecule-engine) over
 * stdio NDJSON JSON-RPC with a fresh throwaway data dir and exercises
 * one real path: ping -> first-admin -> login -> health -> logout.
 * Exits 0 only when every step returns ok; prints PASS/FAIL per step.
 * No credentials here are real: the admin is created in a temp dir
 * that is deleted with it.
 */
import { spawn } from "node:child_process";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import readline from "node:readline";

const ENGINE = new URL("../dist/engine/molecule-engine", import.meta.url).pathname;
const DATA_DIR = mkdtempSync(join(tmpdir(), "molecule-smoke-"));
const PASSWORD = "CheckPass123!Smoke";

let failures = 0;
const ok = (name, cond, detail = "") => {
  console.log(`  [${cond ? "PASS" : "FAIL"}] ${name}${detail ? ` — ${detail}` : ""}`);
  if (!cond) failures += 1;
};

const engine = spawn(ENGINE, [], {
  env: { ...process.env, MOLECULE_DATA_DIR: DATA_DIR },
  stdio: ["pipe", "pipe", "inherit"],
});

const lines = readline.createInterface({ input: engine.stdout });
const pending = new Map();
let nextId = 1;
const queue = [];
lines.on("line", (line) => {
  let msg;
  try {
    msg = JSON.parse(line);
  } catch {
    return;
  }
  if (msg.id !== undefined && pending.has(msg.id)) {
    pending.get(msg.id)(msg);
    pending.delete(msg.id);
  } else {
    queue.push(msg);
  }
});

const call = (method, params = {}) =>
  new Promise((resolve, reject) => {
    const id = nextId++;
    const timer = setTimeout(() => reject(new Error(`timeout waiting for ${method}`)), 15000);
    pending.set(id, (msg) => {
      clearTimeout(timer);
      resolve(msg);
    });
    engine.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
  });

const exit = new Promise((resolve) => engine.on("exit", (code) => resolve(code)));
const watchdog = setTimeout(() => {
  console.log("  [FAIL] engine did not exit in time");
  engine.kill("SIGKILL");
  process.exit(1);
}, 60000);

try {
  const ping = await call("app.ping");
  ok("app.ping", ping.result?.ok === true);

  const setup = await call("auth.setupFirstAdmin", {
    username: "check-admin",
    password: PASSWORD,
    displayName: "Check Admin",
  });
  ok(
    "auth.setupFirstAdmin",
    setup.result?.ok === true &&
      Array.isArray(setup.result?.data?.recoveryCodes) &&
      setup.result.data.recoveryCodes.length === 10,
    setup.result?.ok ? "10 recovery codes issued" : JSON.stringify(setup.result?.error),
  );

  const login = await call("auth.login", { username: "check-admin", password: PASSWORD });
  const sessionId = login.result?.data?.sessionId;
  ok("auth.login", login.result?.ok === true && typeof sessionId === "string" && sessionId.length > 0);

  const badLogin = await call("auth.login", { username: "check-admin", password: "wrong-password" });
  ok(
    "auth.login wrong password refused",
    badLogin.result?.ok === false && badLogin.result?.error?.code === "INVALID_CREDENTIALS",
  );

  const health = await call("health.list", { sessionId });
  ok(
    "health.list",
    health.result?.ok === true && Array.isArray(health.result?.data),
    health.result?.ok ? `${health.result.data.length} entries` : JSON.stringify(health.result?.error),
  );

  const logout = await call("auth.logout", { sessionId });
  ok("auth.logout", logout.result?.ok === true);
} catch (err) {
  ok(`smoke step threw: ${err.message}`, false);
  failures += 1;
}

engine.stdin.end();
const code = await exit;
clearTimeout(watchdog);
ok("engine exits cleanly", code === 0, `exit code ${code}`);

console.log(failures === 0 ? "ENGINE SMOKE: ALL PASS" : `ENGINE SMOKE: ${failures} FAILURE(S)`);
process.exit(failures === 0 ? 0 : 1);
