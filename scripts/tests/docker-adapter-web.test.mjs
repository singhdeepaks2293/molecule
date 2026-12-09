/**
 * Docker adapter #35 — web-server interception + entrypoint tests.
 *
 * Fake engine on a Unix socket (NDJSON JSON-RPC, ApiResult envelope)
 * and a fake updater sidecar (HTTP) exercise scripts/web-server.mjs
 * in Docker mode: health via app.ping, verbatim RPC passthrough,
 * app.updaterStatus probe, and app.updateRun witnessed-approval →
 * run ordering with auth.me update:admin verification.
 *
 * The entrypoint test runs scripts/entrypoint.mjs with fake
 * children and checks known-paths-only preparation, unknown-file
 * reporting (untouched), UID/GID separation when run as root,
 * crash restart, health file, and SIGTERM forwarding.
 *
 * Run: npm run test:docker-adapter
 */
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { createServer as createHttpServer } from "node:http";
import { createServer as createNetServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const REPO_ROOT = resolve(fileURLToPath(new URL("../..", import.meta.url)));
const ADMIN = "admin-session-token";
const NON_ADMIN = "user-session-token";
const CANDIDATE = "a".repeat(40);

function tmp(prefix) {
  return mkdtempSync(join(tmpdir(), prefix));
}

async function waitFor(fn, timeoutMs = 8000) {
  const deadline = Date.now() + timeoutMs;
  let lastErr;
  while (Date.now() < deadline) {
    try {
      const value = await fn();
      if (value) return value;
    } catch (err) {
      lastErr = err;
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw lastErr ?? new Error("waitFor timed out");
}

function freePort() {
  return new Promise((resolvePort) => {
    const srv = createHttpServer();
    srv.listen(0, "127.0.0.1", () => {
      const { port } = srv.address();
      srv.close(() => resolvePort(port));
    });
  });
}

// ------------------------------------------------------------- fake engine

function startFakeEngine(socketPath, calls) {
  const server = createNetServer((conn) => {
    let buffer = "";
    conn.on("data", (chunk) => {
      buffer += chunk.toString("utf-8");
      let idx;
      while ((idx = buffer.indexOf("\n")) >= 0) {
        const line = buffer.slice(0, idx);
        buffer = buffer.slice(idx + 1);
        if (!line.trim()) continue;
        const msg = JSON.parse(line);
        calls.push(msg);
        let result;
        if (msg.method === "app.ping") {
          result = { ok: true, data: { status: "ok", apiVersion: "1" } };
        } else if (msg.method === "auth.me") {
          const permissions =
            msg.params?.sessionId === ADMIN ? ["update:admin"] : ["workflow:read"];
          result = {
            ok: true,
            data: { username: "admin", permissions, roles: ["Admin"] },
          };
        } else if (msg.method === "update.status") {
          result = {
            ok: true,
            data: { operation: { operationId: msg.params.operationId, candidateCommit: CANDIDATE, state: "verifying" } },
          };
        } else {
          result = { ok: true, data: { echoed: msg.method } };
        }
        conn.write(`${JSON.stringify({ jsonrpc: "2.0", id: msg.id, result })}\n`);
      }
    });
  });
  return new Promise((resolveServer) => server.listen(socketPath, () => resolveServer(server)));
}

// ------------------------------------------------------------ fake sidecar

function startFakeSidecar(calls, behaviour = {}) {
  const server = createHttpServer((req, res) => {
    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", () => {
      const body = raw ? JSON.parse(raw) : null;
      calls.push({ method: req.method, url: req.url, body });
      const send = (status, payload) => {
        res.writeHead(status, { "content-type": "application/json" });
        res.end(JSON.stringify(payload));
      };
      if (req.url === "/status") {
        return send(200, {
          available: true,
          publicKeyFingerprint: "SHA256:testfingerprint",
          baselineUnverified: true,
          approval: null,
          stage: "building",
        });
      }
      if (req.url === "/selfswap") {
        return send(202, { accepted: true, skipped: true, selfswap: { phase: "skipped" } });
      }
      if (req.url === "/approval") {
        if (behaviour.refuseApproval) {
          return send(409, { code: "APPROVAL_EXPIRED", reason: "Approval expired; re-confirm." });
        }
        return send(200, {
          approval: {
            approvedBy: "admin",
            expiresAt: new Date(Date.now() + 30 * 60_000).toISOString(),
            operationId: body.operationId,
            candidateCommit: body.candidateCommit,
          },
        });
      }
      if (req.url === "/run") {
        return send(200, { accepted: true, alreadyRunning: false, operationId: body.operationId });
      }
      return send(404, { reason: "unknown" });
    });
  });
  return new Promise((resolveServer) =>
    server.listen(0, "127.0.0.1", () =>
      resolveServer({ server, url: `http://127.0.0.1:${server.address().port}` }),
    ),
  );
}

async function startWebServer({ socketPath, updaterUrl }) {
  const renderer = tmp("mol-renderer-");
  writeFileSync(join(renderer, "index.html"), "<html>molecule</html>");
  const port = await freePort();
  const child = spawn(process.execPath, [join(REPO_ROOT, "scripts", "web-server.mjs")], {
    env: {
      ...process.env,
      MOLECULE_DEPLOYMENT_MODE: "docker-web",
      MOLECULE_APP_RPC_SOCKET: socketPath,
      MOLECULE_UPDATER_URL: updaterUrl,
      MOLECULE_COMMIT: "b".repeat(40),
      MOLECULE_WEB_PORT: String(port),
      MOLECULE_RENDERER_ROOT: renderer,
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stderr = "";
  child.stderr.on("data", (c) => (stderr += c));
  const base = `http://127.0.0.1:${port}`;
  await waitFor(async () => {
    const res = await fetch(`${base}/health`).catch(() => null);
    return res && res.status === 200;
  }).catch((err) => {
    throw new Error(`web-server did not become healthy: ${err.message}\n${stderr}`);
  });
  return { child, base };
}

async function rpc(base, method, params, id = 7) {
  const res = await fetch(`${base}/api/rpc`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id, method, params }),
  });
  return { status: res.status, body: await res.json() };
}

test("web-server Docker mode: health, passthrough, updater probe, approval→run", async (t) => {
  const dir = tmp("mol-web-");
  const socketPath = join(dir, "app.sock");
  const engineCalls = [];
  const sidecarCalls = [];
  const engine = await startFakeEngine(socketPath, engineCalls);
  const sidecar = await startFakeSidecar(sidecarCalls);
  const { child, base } = await startWebServer({ socketPath, updaterUrl: sidecar.url });
  t.after(() => {
    child.kill("SIGKILL");
    engine.close();
    sidecar.server.close();
  });

  // Health is a real app.ping over the socket.
  const health = await fetch(`${base}/health`);
  assert.equal(health.status, 200);
  assert.deepEqual(await health.json(), { ok: true, engine: "up" });
  assert.ok(engineCalls.some((c) => c.method === "app.ping"));

  // Ordinary RPC passes through verbatim, browser id restored.
  const echo = await rpc(base, "users.list", { sessionId: ADMIN }, 42);
  assert.equal(echo.body.id, 42);
  assert.deepEqual(echo.body.result, { ok: true, data: { echoed: "users.list" } });

  // updaterStatus: non-admin refused, sidecar not consulted.
  const denied = await rpc(base, "app.updaterStatus", { sessionId: NON_ADMIN });
  assert.equal(denied.body.result.ok, false);
  assert.equal(denied.body.result.error.code, "PERMISSION_DENIED");
  assert.equal(sidecarCalls.length, 0);

  // updaterStatus: admin gets sidecar status + image commit merged.
  const probe = await rpc(base, "app.updaterStatus", { sessionId: ADMIN });
  assert.equal(probe.body.result.ok, true);
  assert.equal(probe.body.result.data.available, true);
  assert.equal(probe.body.result.data.currentCommit, "b".repeat(40));
  assert.equal(probe.body.result.data.publicKeyFingerprint, "SHA256:testfingerprint");
  assert.equal(probe.body.result.data.baselineUnverified, true);

  // updateRun: non-admin refused before any sidecar call.
  sidecarCalls.length = 0;
  const runDenied = await rpc(base, "app.updateRun", {
    sessionId: NON_ADMIN,
    operationId: "op-1",
    candidateCommit: CANDIDATE,
  });
  assert.equal(runDenied.body.result.ok, false);
  assert.equal(sidecarCalls.length, 0);
  // ...and never forwarded to the engine.
  assert.ok(!engineCalls.some((c) => c.method === "app.updateRun"));

  // updateRun: approval (with session token) strictly before run
  // ({operationId} only), accepted result carries approval state.
  const run = await rpc(base, "app.updateRun", {
    sessionId: ADMIN,
    operationId: "op-1",
    candidateCommit: CANDIDATE,
  });
  assert.equal(run.body.result.ok, true);
  assert.equal(run.body.result.data.accepted, true);
  assert.equal(run.body.result.data.approval.approvedBy, "admin");
  assert.deepEqual(
    sidecarCalls.map((c) => c.url),
    ["/status", "/selfswap", "/approval", "/run"],
  );
  assert.deepEqual(sidecarCalls[2].body, {
    operationId: "op-1",
    candidateCommit: CANDIDATE,
    sessionToken: ADMIN,
  });
  assert.deepEqual(sidecarCalls[3].body, { operationId: "op-1" });
});

test("web-server: structured unavailable when sidecar is down; refused approval surfaced", async (t) => {
  const dir = tmp("mol-web-down-");
  const socketPath = join(dir, "app.sock");
  const engine = await startFakeEngine(socketPath, []);
  const deadPort = await freePort();
  const down = await startWebServer({
    socketPath,
    updaterUrl: `http://127.0.0.1:${deadPort}`,
  });
  t.after(() => {
    down.child.kill("SIGKILL");
    engine.close();
  });

  const probe = await rpc(down.base, "app.updaterStatus", { sessionId: ADMIN });
  assert.equal(probe.body.result.ok, true);
  assert.equal(probe.body.result.data.available, false);
  assert.equal(probe.body.result.data.code, "UPDATER_UNAVAILABLE");
  assert.match(probe.body.result.data.reason, /updater.*Compose profile/);
  assert.equal(probe.body.result.data.currentCommit, "b".repeat(40));

  const run = await rpc(down.base, "app.updateRun", {
    sessionId: ADMIN,
    operationId: "op-2",
    candidateCommit: CANDIDATE,
  });
  assert.equal(run.body.result.data.accepted, false);
  assert.equal(run.body.result.data.unavailable, true);

  // Refused (expired) approval: surfaced with its code, run not sent.
  const sidecarCalls = [];
  const sidecar = await startFakeSidecar(sidecarCalls, { refuseApproval: true });
  const refusing = await startWebServer({ socketPath, updaterUrl: sidecar.url });
  t.after(() => {
    refusing.child.kill("SIGKILL");
    sidecar.server.close();
  });
  const refused = await rpc(refusing.base, "app.updateRun", {
    sessionId: ADMIN,
    operationId: "op-3",
    candidateCommit: CANDIDATE,
  });
  assert.equal(refused.body.result.data.accepted, false);
  assert.equal(refused.body.result.data.code, "APPROVAL_EXPIRED");
  assert.deepEqual(
    sidecarCalls.map((c) => c.url),
    ["/status", "/selfswap", "/approval", "/status"],
  );
});

// --------------------------------------------------------------- entrypoint

test("entrypoint: known paths, identity separation, restart, signal forwarding", async (t) => {
  const dir = tmp("mol-entry-");
  chmodSync(dir, 0o777); // children run as other UIDs when root
  const dataDir = join(dir, "data");
  const rpcDir = join(dir, "rpc");
  const runtimeDir = join(dir, "runtime");
  const appSocketDir = join(dir, "app-sock");
  mkdirSync(dataDir, { recursive: true });
  writeFileSync(join(dataDir, "molecule.db"), "db");
  writeFileSync(join(dataDir, "dek.key"), "key");
  writeFileSync(join(dataDir, "unknown-operator-file.txt"), "keep me");
  const unknownBefore = statSync(join(dataDir, "unknown-operator-file.txt"));

  // Fake children record identity + SIGTERM, beside their own file.
  const fakeChild = (name, crashOnce) => {
    const path = join(dir, `${name}.mjs`);
    writeFileSync(
      path,
      `import { writeFileSync, existsSync } from "node:fs";
       import { dirname, join } from "node:path";
       import { fileURLToPath } from "node:url";
       const here = dirname(fileURLToPath(import.meta.url));
       const record = (suffix) => writeFileSync(join(here, "${name}." + suffix), JSON.stringify({
         uid: process.getuid(), gid: process.getgid(), groups: process.getgroups(),
       }));
       record("identity");
       process.on("SIGTERM", () => { record("sigterm"); process.exit(0); });
       ${crashOnce ? `if (!existsSync(join(here, "${name}.crashed"))) { writeFileSync(join(here, "${name}.crashed"), "1"); process.exit(3); }` : ""}
       record("ready"); // SIGTERM handler is registered by now
       setInterval(() => {}, 1000);
      `,
    );
    chmodSync(path, 0o644); // readable by the dropped-UID children
    return path;
  };
  const engineBin = join(dir, "fake-engine");
  writeFileSync(engineBin, `#!/usr/bin/env node\n${readFileSync(fakeChild("engine", true), "utf-8")}`);
  chmodSync(engineBin, 0o755);
  const webServer = fakeChild("web", false);

  const child = spawn(process.execPath, [join(REPO_ROOT, "scripts", "entrypoint.mjs")], {
    env: {
      ...process.env,
      MOLECULE_DATA_DIR: dataDir,
      MOLECULE_RPC_DIR: rpcDir,
      MOLECULE_APP_RPC_SOCKET: join(appSocketDir, "app.sock"),
      MOLECULE_INTERNAL_RPC_SOCKET: join(rpcDir, "engine.sock"),
      MOLECULE_REPO_DIR: join(dir, "repo"),
      MOLECULE_RUNTIME_DIR: runtimeDir,
      MOLECULE_ENGINE_BIN: engineBin,
      MOLECULE_WEB_SERVER: webServer,
      MOLECULE_ENTRYPOINT_GRACE_MS: "3000",
    },
    stdio: ["ignore", "pipe", "pipe"],
    detached: true, // own process group so cleanup kills grandchildren too
  });
  let output = "";
  child.stdout.on("data", (c) => (output += c));
  child.stderr.on("data", (c) => (output += c));
  t.after(() => {
    try { process.kill(-child.pid, "SIGKILL"); } catch { child.kill("SIGKILL"); }
  });

  // Engine crashes once, is restarted with backoff, then both run.
  await waitFor(() => existsSync(join(dir, "engine.crashed")));
  await waitFor(() => {
    const health = JSON.parse(readFileSync(join(runtimeDir, "entrypoint-health.json"), "utf-8"));
    return (
      health.healthy &&
      health.children.engine.restarts >= 1 &&
      existsSync(join(dir, "engine.ready")) &&
      existsSync(join(dir, "web.ready"))
    );
  });
  assert.match(output, /unknown-operator-file\.txt/);

  const isRoot = typeof process.getuid === "function" && process.getuid() === 0;
  if (isRoot) {
    const engineId = JSON.parse(readFileSync(join(dir, "engine.identity"), "utf-8"));
    const webId = JSON.parse(readFileSync(join(dir, "web.identity"), "utf-8"));
    assert.equal(engineId.uid, 10002);
    assert.equal(engineId.gid, 10002);
    assert.ok(engineId.groups.includes(10003), `engine groups ${engineId.groups}`);
    assert.equal(webId.uid, 10001);
    assert.equal(webId.gid, 10001);
    assert.ok(!webId.groups.includes(10003), `web groups ${webId.groups}`);

    const mode = (p) => statSync(p).mode & 0o7777;
    assert.equal(mode(rpcDir), 0o2710);
    assert.equal(statSync(rpcDir).uid, 10002);
    assert.equal(statSync(rpcDir).gid, 10003);
    assert.equal(mode(appSocketDir), 0o2710);
    assert.equal(statSync(appSocketDir).gid, 10001);
    assert.equal(mode(dataDir), 0o700);
    assert.equal(mode(join(dataDir, "molecule.db")), 0o600);
    assert.equal(statSync(join(dataDir, "dek.key")).uid, 10002);
    // Unknown file: reported, never chowned or modified.
    const unknownAfter = statSync(join(dataDir, "unknown-operator-file.txt"));
    assert.equal(unknownAfter.uid, unknownBefore.uid);
    assert.equal(readFileSync(join(dataDir, "unknown-operator-file.txt"), "utf-8"), "keep me");
  }

  // SIGTERM is forwarded to both children; entrypoint exits 0.
  const exited = new Promise((r) => child.once("exit", (code) => r(code)));
  child.kill("SIGTERM");
  assert.equal(await exited, 0);
  assert.ok(existsSync(join(dir, "engine.sigterm")));
  assert.ok(existsSync(join(dir, "web.sigterm")));
});
