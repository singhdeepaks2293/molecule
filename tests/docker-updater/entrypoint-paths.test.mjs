// Regression (#35 bootstrap live): candidate under compose cap_drop
// ALL + [SETUID,SETGID,CHOWN,KILL] restart-looped with
// "path preparation failed: EPERM: operation not permitted, chmod
// '/rpc'" — chmod needs ownership or CAP_FOWNER, and the entrypoint
// had just chowned /rpc to engine 10002. The same image was healthy
// isolated (Docker default caps include FOWNER). Fixes under test:
// entrypoint skips already-exact owner/mode and tolerates EPERM when
// the final state is exact; compose grants FOWNER; bootstrap
// pre-chowns the rpc volume 10002:10003 mode 2710.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { chmodSync, chownSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const ROOT = new URL("../../", import.meta.url);
const isRoot = typeof process.getuid === "function" && process.getuid() === 0;

function fixture(t, { rpcMode = 0o2710 } = {}) {
  const base = mkdtempSync(join(tmpdir(), "mol-entry-"));
  t.after(() => rmSync(base, { recursive: true, force: true }));
  const dirs = {
    data: join(base, "data"), rpc: join(base, "rpc"),
    repo: join(base, "repo"), runtime: join(base, "run"),
    appSockDir: join(base, "app"),
  };
  for (const d of Object.values(dirs)) mkdirSync(d, { recursive: true });
  // Pre-chowned exactly as bootstrap/orchestrator now leaves them.
  chownSync(dirs.rpc, 10002, 10003); chmodSync(dirs.rpc, rpcMode);
  chownSync(dirs.data, 10002, 10002); chmodSync(dirs.data, 0o700);
  chownSync(dirs.repo, 10002, 10003); chmodSync(dirs.repo, 0o2770);
  chownSync(dirs.appSockDir, 10002, 10001); chmodSync(dirs.appSockDir, 0o2710);
  const sleeper = join(base, "sleeper.mjs");
  writeFileSync(sleeper, "setInterval(()=>{},1000);\n");
  const engine = join(base, "engine.sh");
  writeFileSync(engine, `#!/bin/sh\nexec ${process.execPath} ${sleeper}\n`, { mode: 0o755 });
  return { base, dirs, sleeper, engine };
}

function runEntrypoint({ dirs, sleeper, engine }, { dropCaps = true } = {}) {
  const env = {
    ...process.env,
    MOLECULE_DATA_DIR: dirs.data,
    MOLECULE_RPC_DIR: dirs.rpc,
    MOLECULE_INTERNAL_RPC_SOCKET: join(dirs.rpc, "engine.sock"),
    MOLECULE_APP_RPC_SOCKET: join(dirs.appSockDir, "app.sock"),
    MOLECULE_REPO_DIR: dirs.repo,
    MOLECULE_RUNTIME_DIR: dirs.runtime,
    MOLECULE_ENGINE_BIN: engine,
    MOLECULE_WEB_SERVER: sleeper,
    MOLECULE_ENTRYPOINT_GRACE_MS: "2000",
  };
  const entry = new URL("scripts/entrypoint.mjs", ROOT).pathname;
  // Simulate compose cap_drop: no FOWNER/FSETID/DAC_OVERRIDE.
  const argv = dropCaps
    ? ["--drop=cap_fowner,cap_fsetid,cap_dac_override,cap_dac_read_search", "--", "-c",
       `exec ${process.execPath} ${entry}`]
    : [entry];
  const cmd = dropCaps ? "capsh" : process.execPath;
  return spawn(cmd, argv, { env, stdio: ["ignore", "pipe", "pipe"] });
}

async function collect(child, ms) {
  let out = "";
  child.stdout.on("data", (d) => { out += d; });
  child.stderr.on("data", (d) => { out += d; });
  const exited = new Promise((r) => child.once("exit", (code) => r(code)));
  const timeout = new Promise((r) => setTimeout(() => r(null), ms));
  const code = await Promise.race([exited, timeout]);
  return { code, out: () => out };
}

test("entrypoint starts children without CAP_FOWNER when paths pre-chowned exact", { skip: !isRoot && "needs root to chown fixture" }, async (t) => {
  const fx = fixture(t);
  const child = runEntrypoint(fx);
  const { code, out } = await collect(child, 4000);
  assert.equal(code, null, `entrypoint exited early:\n${out()}`);
  assert.match(out(), /engine started/);
  assert.match(out(), /web started/);
  assert.doesNotMatch(out(), /path preparation failed/);
  child.kill("SIGTERM");
  await collect(child, 5000);
});

test("entrypoint fails closed when rpc mode wrong and cannot chmod", { skip: !isRoot && "needs root to chown fixture" }, async (t) => {
  const fx = fixture(t, { rpcMode: 0o755 });
  const child = runEntrypoint(fx);
  const { code, out } = await collect(child, 4000);
  if (code === null) child.kill("SIGKILL");
  assert.equal(code, 1, out());
  assert.match(out(), /path preparation failed: .*rpc.*!= required 10002:10003 2710/);
});

test("compose grants FOWNER and bootstrap pre-chowns rpc volume", () => {
  const compose = readFileSync(new URL("docker-compose.web.yml", ROOT), "utf8");
  assert.match(compose, /cap_add: \[SETUID, SETGID, CHOWN, FOWNER, KILL\]/);
  const adopt = readFileSync(new URL("scripts/adopt/adopt.mjs", ROOT), "utf8");
  assert.ok(adopt.includes("molecule-updater-rpc:/rpc"), "bootstrap mounts rpc volume");
  assert.ok(adopt.includes("chown 10002:10003 /rpc && chmod 2710 /rpc"));
});
