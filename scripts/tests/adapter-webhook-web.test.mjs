/**
 * #103 — inbound adapter webhook web route tests.
 *
 * Fake app engine on a Unix socket exercises
 * scripts/web-server.mjs in Docker mode: POST
 * /webhooks/adapters/<slug> forwards raw body + signature /
 * timestamp / event headers to adapter.webhook.receive, maps
 * accepted -> 202, engine rejection -> generic 401, oversize
 * body -> 413 without consulting the engine, non-POST -> 405,
 * and adapter.webhook.receive is refused on browser /api/rpc.
 * Body and signature must never appear in the server log.
 *
 * Run: node --test scripts/tests/adapter-webhook-web.test.mjs
 */
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { createServer as createHttpServer } from "node:http";
import { createServer as createNetServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const REPO_ROOT = resolve(fileURLToPath(new URL("../..", import.meta.url)));
const SIG = "sha256=deadbeefcafe";
const BODY = JSON.stringify({ event: "created", model: "device", secretish: "do-not-log-me" });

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
    } catch (err) { lastErr = err; }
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
function ndjsonServer(socketPath, calls, handler) {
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
        conn.write(`${JSON.stringify({
          jsonrpc: "2.0", id: msg.id, result: handler(msg),
        })}\n`);
      }
    });
  });
  return new Promise((resolveServer) =>
    server.listen(socketPath, () => resolveServer(server)));
}

test("adapter webhook route: forward, 202/401/405/413, rpc separation", async (t) => {
  const dir = tmp("mol-webhook-web-");
  const calls = [];
  const engine = await ndjsonServer(join(dir, "app.sock"), calls, (msg) => {
    if (msg.method === "app.ping") {
      return { ok: true, data: { status: "ok", apiVersion: "1" } };
    }
    if (msg.method === "adapter.webhook.receive") {
      if (msg.params.adapterId === "netbox1") {
        return { ok: true, data: {
          accepted: true, duplicate: false,
          pendingDueAt: "2026-12-17T00:00:10Z", debounceSeconds: 10 } };
      }
      return { ok: false, error: { code: "VALIDATION_FAILED", message: "webhook rejected" } };
    }
    return { ok: true, data: { echoed: msg.method } };
  });
  const renderer = tmp("mol-renderer-");
  writeFileSync(join(renderer, "index.html"), "<html>molecule</html>");
  const port = await freePort();
  const child = spawn(process.execPath,
    [join(REPO_ROOT, "scripts", "web-server.mjs")], {
      env: {
        ...process.env,
        MOLECULE_DEPLOYMENT_MODE: "docker-web",
        MOLECULE_APP_RPC_SOCKET: join(dir, "app.sock"),
        MOLECULE_GIT_RPC_SOCKET: join(dir, "git.sock"),
        MOLECULE_WEB_PORT: String(port),
        MOLECULE_RENDERER_ROOT: renderer,
      },
      stdio: ["ignore", "pipe", "pipe"],
    });
  let output = "";
  child.stdout.on("data", (c) => (output += c));
  child.stderr.on("data", (c) => (output += c));
  t.after(() => { child.kill("SIGKILL"); engine.close(); });
  const base = `http://127.0.0.1:${port}`;
  await waitFor(async () => {
    const res = await fetch(`${base}/health`).catch(() => null);
    return res && res.status === 200;
  });

  // Accepted: raw body + headers forwarded verbatim to the engine.
  const ok = await fetch(`${base}/webhooks/adapters/netbox1`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      "x-molecule-signature": SIG,
      "x-molecule-timestamp": "1800000000",
      "x-molecule-event-id": "evt-1",
    },
    body: BODY,
  });
  assert.equal(ok.status, 202);
  const okBody = await ok.json();
  assert.equal(okBody.accepted, true);
  assert.equal(okBody.duplicate, false);
  const receive = calls.find((c) => c.method === "adapter.webhook.receive");
  assert.equal(receive.params.adapterId, "netbox1");
  assert.equal(receive.params.body, BODY);
  assert.equal(receive.params.signature, SIG);
  assert.equal(receive.params.timestamp, "1800000000");
  assert.equal(receive.params.eventId, "evt-1");

  // Engine rejection -> generic 401 (unknown/disabled/bad sig alike).
  const rejected = await fetch(`${base}/webhooks/adapters/unknown1`, {
    method: "POST", headers: { "x-hook-signature": "abcd" }, body: BODY,
  });
  assert.equal(rejected.status, 401);
  assert.deepEqual(await rejected.json(),
    { accepted: false, error: "webhook rejected" });

  // Non-POST -> 405, engine not consulted for it.
  const before = calls.length;
  const get = await fetch(`${base}/webhooks/adapters/netbox1`);
  assert.equal(get.status, 405);
  assert.equal(calls.length, before);

  // Oversize body -> 413, engine not consulted.
  const big = await fetch(`${base}/webhooks/adapters/netbox1`, {
    method: "POST", body: "x".repeat(1024 * 1024 + 1),
  });
  assert.equal(big.status, 413);
  assert.equal(calls.filter((c) => c.method === "adapter.webhook.receive").length, 2);

  // receive is refused on the browser RPC route.
  const rpc = await fetch(`${base}/api/rpc`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1,
      method: "adapter.webhook.receive", params: {} }),
  });
  assert.equal(rpc.status, 403);

  assert.ok(!output.includes(SIG), "signature leaked into web-server log");
  assert.ok(!output.includes("do-not-log-me"), "body leaked into web-server log");
});
