/**
 * Molecule app-container entrypoint — Docker adapter #35 (plan D2/D9-3a).
 *
 * Minimal root PID 1. It is an initializer/supervisor, never a second
 * update authority: no network listener, no RPC/IPC surface, and no
 * command channel from either child, so a compromised web-server
 * cannot request privileged actions — there is nothing to request
 * them through. It NEVER touches the control volume or the gate file
 * (those are the sidecar's; the app mounts control read-only), and it
 * never clears maintenance state. Its own failure stops the
 * container with the gate exactly as it was.
 *
 * Identity model (D2 peer authentication): the engine and the
 * web-server run as different UIDs so the web-server cannot connect
 * to, unlink, or replace the engine's internal RPC socket:
 *   molecule-web     UID/GID 10001 (no supplementary groups)
 *   molecule-engine  UID/GID 10002, supplementary group molecule-rpc
 *   molecule-rpc     GID 10003 (engine + updater sidecar only)
 *
 * Known paths only. The entrypoint creates/chowns exactly:
 *   $MOLECULE_RPC_DIR           engine:molecule-rpc 2710 (internal socket dir;
 *                               setgid so the 0660 socket inherits the group)
 *   app-socket directory        engine:molecule-web 2710 (browser RPC socket;
 *                               web group traverse-only, sidecar has no access)
 *   $MOLECULE_DATA_DIR          engine 0700, plus known files
 *                               molecule.db{,-wal,-shm} + dek.key (0600)
 *                               and known dirs evidence/ + evidence-buffer/ (0700)
 *   $MOLECULE_REPO_DIR          engine:molecule-rpc 2770 (dir itself only;
 *                               setgid so engine/sidecar checkout files stay
 *                               group molecule-rpc — contents are never recursed)
 *   runtime dir + child homes   under $MOLECULE_RUNTIME_DIR
 * It never recursive-chowns a mounted tree. Unknown entries in the
 * data directory are reported by name and left untouched (adoption's
 * one-time ownership migration, D10, is what resolves them).
 * Application files in the image stay root-owned, read-only to both
 * children.
 *
 * Privilege drop: Node cannot prctl()/setgroups() for a child, so
 * each child is exec'd through util-linux `setpriv` (installed in
 * Dockerfile.web) with --reuid/--regid/--groups (or --clear-groups),
 * --no-new-privs, and empty inheritable/ambient/bounding capability
 * sets. The entrypoint itself runs with cap_drop: [ALL] except
 * SETUID/SETGID/CHOWN/FOWNER/KILL (docker-compose.web.yml); those
 * capabilities are NOT inherited by the children — setpriv drops the
 * bounding set before exec, so a child cannot regain them.
 *
 * Supervision: SIGTERM/SIGINT are forwarded to both children, with a
 * bounded grace then SIGKILL. A crashed child is restarted with
 * bounded exponential backoff (1s doubling, 30s cap); a child that
 * crash-loops past the restart budget is left down, the health file
 * reports it unhealthy, and the other child keeps running so the
 * failure stays diagnosable (container health fails via /health).
 * If both children are permanently down the entrypoint exits 1 —
 * the container stops gated; Docker's restart policy re-runs this
 * same initialization idempotently.
 *
 * Known limitation: Node reaps its direct children; orphaned
 * grandchildren (e.g. a relay worker whose engine died first)
 * reparent to PID 1 and Node stdlib has no waitpid(-1), so such a
 * grandchild can linger as a zombie until container stop. It holds
 * no resources beyond a PID-table entry.
 *
 * Env (defaults are the Docker layout; overrides exist for tests):
 *   MOLECULE_DATA_DIR, MOLECULE_RPC_DIR (/rpc),
 *   MOLECULE_APP_RPC_SOCKET (/run/molecule-app/app.sock),
 *   MOLECULE_GIT_RPC_SOCKET (/run/molecule-app/git.sock, #34 T2
 *   dedicated git-transport socket beside the app socket),
 *   MOLECULE_TRUSTED_PROXIES (passed through to the web-server),
 *   MOLECULE_INTERNAL_RPC_SOCKET (/rpc/engine.sock),
 *   MOLECULE_REPO_DIR (/repo), MOLECULE_RUNTIME_DIR (/run/molecule),
 *   MOLECULE_ENGINE_BIN, MOLECULE_WEB_SERVER,
 *   MOLECULE_ENTRYPOINT_GRACE_MS (10000),
 *   MOLECULE_ENTRYPOINT_MAX_RESTARTS (10 per window),
 *   MOLECULE_ENTRYPOINT_RESTART_WINDOW_MS (600000)
 */
import { spawn } from "node:child_process";
import {
  chmodSync,
  chownSync,
  existsSync,
  mkdirSync,
  readdirSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = resolve(fileURLToPath(new URL("..", import.meta.url)));

const WEB_UID = 10001;
const WEB_GID = 10001;
const ENGINE_UID = 10002;
const ENGINE_GID = 10002;
const RPC_GID = 10003;

const DATA_DIR = process.env.MOLECULE_DATA_DIR ?? "/app/data";
const RPC_DIR = process.env.MOLECULE_RPC_DIR ?? "/rpc";
const APP_SOCKET = process.env.MOLECULE_APP_RPC_SOCKET ?? "/run/molecule-app/app.sock";
const GIT_SOCKET = process.env.MOLECULE_GIT_RPC_SOCKET ?? "/run/molecule-app/git.sock";
const API_SOCKET = process.env.MOLECULE_API_RPC_SOCKET ?? "/run/molecule-app/api.sock";
const INTERNAL_SOCKET = process.env.MOLECULE_INTERNAL_RPC_SOCKET ?? join(RPC_DIR, "engine.sock");
const REPO_DIR = process.env.MOLECULE_REPO_DIR ?? "/repo";
const RUNTIME_DIR = process.env.MOLECULE_RUNTIME_DIR ?? "/run/molecule";
const ENGINE_BIN = process.env.MOLECULE_ENGINE_BIN ?? join(REPO_ROOT, "dist", "engine", "molecule-engine");
const WEB_SERVER = process.env.MOLECULE_WEB_SERVER ?? join(REPO_ROOT, "scripts", "web-server.mjs");
const GRACE_MS = Number(process.env.MOLECULE_ENTRYPOINT_GRACE_MS ?? "10000");
const MAX_RESTARTS = Number(process.env.MOLECULE_ENTRYPOINT_MAX_RESTARTS ?? "10");
const RESTART_WINDOW_MS = Number(process.env.MOLECULE_ENTRYPOINT_RESTART_WINDOW_MS ?? "600000");
const SETPRIV = "/usr/bin/setpriv";

const IS_ROOT = typeof process.getuid === "function" && process.getuid() === 0;

function log(msg) {
  console.log(`molecule-entrypoint: ${msg}`);
}
function warn(msg) {
  console.error(`molecule-entrypoint: ${msg}`);
}

/**
 * Set exact owner/mode on one known path, verifying the result.
 *
 * Live failure (#35 bootstrap): compose drops ALL caps except
 * SETUID/SETGID/CHOWN/KILL. chmod(2) needs ownership or CAP_FOWNER,
 * so chown-then-chmod on /rpc (owner becomes engine 10002) died with
 * EPERM and the candidate restart-looped — while the same image ran
 * fine isolated under Docker's default caps (which include FOWNER).
 * Compose now also grants FOWNER to this entrypoint (children drop
 * the bounding set), but path prep must not depend on it:
 *  - already exact owner/mode: touch nothing (a pre-chowned volume
 *    from bootstrap/orchestrator needs no chmod at all);
 *  - otherwise chmod best-effort, chown, chmod again — tolerating
 *    EPERM at each step — then verify the final stat is exact.
 *    (chmod before chown alone is insufficient: chown clears the
 *    setgid bit without CAP_FSETID, so 2710 must be re-applied or
 *    already present after the chown.)
 *  - fail only when the final owner/mode is actually wrong, i.e.
 *    the socket/data dir would be unusable or over-permissive.
 */
function ensureOwnerMode(path, uid, gid, mode) {
  const exact = () => {
    const st = statSync(path);
    return st.uid === uid && st.gid === gid && (st.mode & 0o7777) === mode;
  };
  if (exact()) return;
  const attempt = (fn) => {
    try {
      fn();
    } catch (err) {
      if (err.code !== "EPERM" && err.code !== "EACCES") throw err;
    }
  };
  attempt(() => chmodSync(path, mode));
  if (!exact()) attempt(() => chownSync(path, uid, gid));
  if (!exact()) attempt(() => chmodSync(path, mode));
  if (!exact()) {
    const st = statSync(path);
    throw new Error(
      `${path} owner/mode ${st.uid}:${st.gid} ${(st.mode & 0o7777).toString(8)} ` +
        `!= required ${uid}:${gid} ${mode.toString(8)} (entrypoint needs CAP_FOWNER ` +
        `or a pre-chowned volume)`,
    );
  }
}

/** Create dir if absent; when root, set exact owner/mode. Never recurses. */
function prepareDir(path, uid, gid, mode) {
  mkdirSync(path, { recursive: true, mode });
  if (IS_ROOT) ensureOwnerMode(path, uid, gid, mode);
}

/** Chown/chmod one known file if it exists. Never follows into trees. */
function prepareKnownFile(path, uid, gid, mode) {
  let st;
  try {
    st = statSync(path);
  } catch {
    return false;
  }
  if (!st.isFile()) {
    warn(`known path ${path} exists but is not a regular file; leaving it untouched.`);
    return true;
  }
  if (IS_ROOT) ensureOwnerMode(path, uid, gid, mode);
  return true;
}

const KNOWN_DATA_FILES = ["molecule.db", "molecule.db-wal", "molecule.db-shm", "dek.key"];
const KNOWN_DATA_DIRS = ["evidence", "evidence-buffer"];

function preparePaths() {
  // Internal RPC socket directory: engine owns it, molecule-rpc may
  // traverse. Setgid (2710) so the engine-created 0660 socket
  // inherits group molecule-rpc and the sidecar can connect; the
  // web UID is not in molecule-rpc and cannot traverse, connect,
  // unlink, or replace the socket inside.
  prepareDir(RPC_DIR, ENGINE_UID, RPC_GID, 0o2710);
  // App (browser) socket directory: engine-owned, web group
  // traverse-only, setgid so the 0660 app socket inherits the web
  // group. A different directory from /rpc, which the sidecar never
  // mounts — the two channels never share a directory.
  prepareDir(dirname(APP_SOCKET), ENGINE_UID, WEB_GID, 0o2710);
  // Git-transport socket directory (#34 T2): same identity model
  // as the app socket (engine-owned, web group traverse-only). It
  // normally IS the app-socket directory; prepare it explicitly so
  // a relocated git socket still gets the exact owner/mode.
  if (dirname(GIT_SOCKET) !== dirname(APP_SOCKET)) {
    prepareDir(dirname(GIT_SOCKET), ENGINE_UID, WEB_GID, 0o2710);
  }
  // Data directory + known files only.
  prepareDir(DATA_DIR, ENGINE_UID, ENGINE_GID, 0o700);
  for (const name of KNOWN_DATA_FILES) {
    prepareKnownFile(join(DATA_DIR, name), ENGINE_UID, ENGINE_GID, 0o600);
  }
  for (const name of KNOWN_DATA_DIRS) {
    const p = join(DATA_DIR, name);
    if (existsSync(p)) prepareDir(p, ENGINE_UID, ENGINE_GID, 0o700);
  }
  // Unknown data entries: report, never touch, never recurse.
  try {
    const known = new Set([...KNOWN_DATA_FILES, ...KNOWN_DATA_DIRS]);
    const unknown = readdirSync(DATA_DIR).filter((n) => !known.has(n));
    if (unknown.length > 0) {
      warn(
        `data directory contains ${unknown.length} unknown entr${unknown.length === 1 ? "y" : "ies"} ` +
          `left untouched (no recursive chown): ${unknown.join(", ")}`,
      );
    }
  } catch (err) {
    warn(`could not list data directory ${DATA_DIR}: ${err.message}`);
  }
  // Repo checkout dir itself (contents never recursed): engine-owned,
  // molecule-rpc group, setgid so new checkout files inherit the
  // group the sidecar shares. Absent is fine (pre-adoption).
  if (existsSync(REPO_DIR)) {
    prepareDir(REPO_DIR, ENGINE_UID, RPC_GID, 0o2770);
  }
  // Runtime: health file dir (world-readable state, no secrets) and
  // per-child homes so neither child needs a writable image layer.
  prepareDir(RUNTIME_DIR, 0, 0, 0o755);
  prepareDir(join(RUNTIME_DIR, "engine-home"), ENGINE_UID, ENGINE_GID, 0o700);
  prepareDir(join(RUNTIME_DIR, "web-home"), WEB_UID, WEB_GID, 0o700);
}

// ------------------------------------------------------------------ health

const childState = {
  engine: { state: "starting", pid: null, restarts: 0, lastExit: null },
  web: { state: "starting", pid: null, restarts: 0, lastExit: null },
};

function writeHealth() {
  const healthy = childState.engine.state === "running" && childState.web.state === "running";
  const body = JSON.stringify(
    { healthy, updatedAt: new Date().toISOString(), children: childState },
    null,
    2,
  );
  try {
    writeFileSync(join(RUNTIME_DIR, "entrypoint-health.json"), `${body}\n`, { mode: 0o644 });
  } catch (err) {
    warn(`could not write health file: ${err.message}`);
  }
}

// ---------------------------------------------------------------- children

function baseEnv(home) {
  const env = {};
  for (const key of ["PATH", "LANG", "LC_ALL", "TZ", "TERM"]) {
    if (process.env[key]) env[key] = process.env[key];
  }
  env.HOME = home;
  env.TMPDIR = "/tmp";
  return env;
}

function engineEnv() {
  const env = baseEnv(join(RUNTIME_DIR, "engine-home"));
  // The engine is the application: it receives the deployment's
  // MOLECULE_* configuration except the updater endpoint, which only
  // the web-server may talk to.
  for (const [key, value] of Object.entries(process.env)) {
    if (key.startsWith("MOLECULE_") && key !== "MOLECULE_UPDATER_URL") env[key] = value;
  }
  env.MOLECULE_DATA_DIR = DATA_DIR;
  env.MOLECULE_APP_RPC_SOCKET = APP_SOCKET;
  // Explicit, not just copied: the engine must listen for git
  // transport exactly where the web-server connects.
  env.MOLECULE_GIT_RPC_SOCKET = GIT_SOCKET;
  env.MOLECULE_API_RPC_SOCKET = API_SOCKET;
  env.MOLECULE_INTERNAL_RPC_SOCKET = INTERNAL_SOCKET;
  env.MOLECULE_REPO_DIR = REPO_DIR;
  return env;
}

function webEnv() {
  const env = baseEnv(join(RUNTIME_DIR, "web-home"));
  // Least privilege: only what the web-server needs. No data-dir,
  // control, repo, or maintenance configuration reaches it.
  for (const key of [
    "MOLECULE_WEB_PORT",
    "MOLECULE_UPDATER_URL",
    "MOLECULE_COMMIT",
    "MOLECULE_DEPLOYMENT_MODE",
    "MOLECULE_GIT_RPC_SOCKET",
    "MOLECULE_TRUSTED_PROXIES",
  ]) {
    if (process.env[key]) env[key] = process.env[key];
  }
  env.MOLECULE_APP_RPC_SOCKET = APP_SOCKET;
  env.MOLECULE_GIT_RPC_SOCKET = GIT_SOCKET;
  env.MOLECULE_API_RPC_SOCKET = API_SOCKET;
  return env;
}

const CHILDREN = {
  engine: {
    uid: ENGINE_UID,
    gid: ENGINE_GID,
    groups: [RPC_GID],
    command: [ENGINE_BIN],
    env: engineEnv,
  },
  web: {
    uid: WEB_UID,
    gid: WEB_GID,
    groups: [],
    command: [process.execPath, WEB_SERVER],
    env: webEnv,
  },
};

let shuttingDown = false;
const running = new Map(); // name -> ChildProcess
const restartTimes = { engine: [], web: [] };
const restartTimers = new Map();

function spawnChild(name) {
  const spec = CHILDREN[name];
  let argv;
  let options = { env: spec.env(), stdio: "inherit" };
  if (IS_ROOT) {
    if (!existsSync(SETPRIV)) {
      // Fail closed: without setpriv we cannot guarantee no_new_privs
      // + empty capability sets, so we do not spawn children as root
      // or with inherited capabilities.
      warn(`${SETPRIV} not found; refusing to spawn ${name} without privilege drop.`);
      childState[name].state = "failed";
      writeHealth();
      maybeExitAllDown();
      return;
    }
    argv = [
      SETPRIV,
      `--reuid=${spec.uid}`,
      `--regid=${spec.gid}`,
      ...(spec.groups.length > 0
        ? [`--groups=${spec.groups.join(",")}`]
        : ["--clear-groups"]),
      "--no-new-privs",
      "--inh-caps=-all",
      "--ambient-caps=-all",
      "--bounding-set=-all",
      "--",
      ...spec.command,
    ];
  } else {
    // Non-root (local test/dev only — the Docker image runs this as
    // root): spawn directly and say so; no identity separation is
    // claimed in this mode.
    warn(`not running as root; spawning ${name} without UID separation (dev/test only).`);
    argv = spec.command;
  }
  const child = spawn(argv[0], argv.slice(1), options);
  running.set(name, child);
  childState[name].state = "running";
  childState[name].pid = child.pid ?? null;
  writeHealth();
  log(`${name} started (pid ${child.pid}, uid ${IS_ROOT ? spec.uid : process.getuid?.()}).`);

  child.on("error", (err) => {
    warn(`${name} spawn failed: ${err.message}`);
    handleChildExit(name, null, null);
  });
  child.on("exit", (code, signal) => handleChildExit(name, code, signal));
}

function handleChildExit(name, code, signal) {
  if (!running.has(name) && childState[name].state !== "running") return;
  running.delete(name);
  childState[name].pid = null;
  childState[name].lastExit = { code, signal, at: new Date().toISOString() };
  if (shuttingDown) {
    childState[name].state = "stopped";
    writeHealth();
    return;
  }
  warn(`${name} exited (code=${code} signal=${signal}).`);
  const now = Date.now();
  restartTimes[name] = restartTimes[name].filter((t) => now - t < RESTART_WINDOW_MS);
  if (restartTimes[name].length >= MAX_RESTARTS) {
    childState[name].state = "failed";
    warn(
      `${name} exceeded restart budget (${MAX_RESTARTS} in ${RESTART_WINDOW_MS}ms); ` +
        `leaving it down — container is unhealthy, gate/control untouched.`,
    );
    writeHealth();
    maybeExitAllDown();
    return;
  }
  restartTimes[name].push(now);
  childState[name].restarts += 1;
  childState[name].state = "restarting";
  const backoff = Math.min(1000 * 2 ** (restartTimes[name].length - 1), 30_000);
  warn(`restarting ${name} in ${backoff}ms (attempt ${restartTimes[name].length}/${MAX_RESTARTS}).`);
  writeHealth();
  restartTimers.set(
    name,
    setTimeout(() => {
      restartTimers.delete(name);
      if (!shuttingDown) spawnChild(name);
    }, backoff),
  );
}

function maybeExitAllDown() {
  if (shuttingDown) return;
  if (childState.engine.state === "failed" && childState.web.state === "failed") {
    warn("both children permanently down; exiting 1 (container stops gated).");
    process.exit(1);
  }
}

// ---------------------------------------------------------------- shutdown

async function shutdown(signal) {
  if (shuttingDown) return;
  shuttingDown = true;
  log(`${signal} received; forwarding SIGTERM to children (grace ${GRACE_MS}ms).`);
  for (const timer of restartTimers.values()) clearTimeout(timer);
  const exits = [...running.entries()].map(
    ([name, child]) =>
      new Promise((resolveExit) => {
        child.once("exit", () => resolveExit(name));
        try {
          child.kill("SIGTERM");
        } catch {
          resolveExit(name);
        }
      }),
  );
  const graceful = await Promise.race([
    Promise.all(exits).then(() => true),
    new Promise((r) => setTimeout(() => r(false), GRACE_MS)),
  ]);
  if (!graceful) {
    warn("grace expired; SIGKILL to surviving children.");
    for (const child of running.values()) {
      try {
        child.kill("SIGKILL");
      } catch {
        // already gone
      }
    }
    await Promise.race([
      Promise.all(exits),
      new Promise((r) => setTimeout(r, 5000)),
    ]);
  }
  childState.engine.state = "stopped";
  childState.web.state = "stopped";
  writeHealth();
  log("shutdown complete.");
  process.exit(0);
}

process.on("SIGTERM", () => void shutdown("SIGTERM"));
process.on("SIGINT", () => void shutdown("SIGINT"));

// ------------------------------------------------------------------- main

try {
  preparePaths();
} catch (err) {
  // Initialization failure stops the container gated: exit non-zero
  // without spawning children and without touching gate/control.
  warn(`path preparation failed: ${err.message}; exiting without starting children.`);
  process.exit(1);
}
writeHealth();
spawnChild("engine");
spawnChild("web");
