/**
 * #34 T2 — Git smart HTTP web proxy tests.
 *
 * Fake app engine + fake git engine on separate Unix sockets
 * exercise scripts/web-server.mjs in Docker mode: Basic-auth 401,
 * slug 404, info/refs pkt-line advertisement, chunked POST
 * (<=512 KiB writes) with streamed read-back, gzip bodies, engine
 * error mapping, and channel separation (git.transport.* only on
 * the git socket, never via /api/rpc).
 *
 * Run: node --test scripts/tests/git-transport-web.test.mjs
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
import { gzipSync } from "node:zlib";

const REPO_ROOT = resolve(fileURLToPath(new URL("../..", import.meta.url)));
const TOKEN = "mol_ab_cd_ef_secret"; // underscores must survive Basic parsing
const ADVERTISEMENT = Buffer.from("001e# fake advertisement\n0000", "utf-8");
const RESULT = Buffer.from("0008NAK\n".repeat(1000), "utf-8");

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
        const result = handler(msg);
        conn.write(`${JSON.stringify({ jsonrpc: "2.0", id: msg.id, result })}\n`);
      }
    });
  });
  return new Promise((resolveServer) =>
    server.listen(socketPath, () => resolveServer(server)),
  );
}

function startFakeAppEngine(socketPath, calls) {
  return ndjsonServer(socketPath, calls, (msg) => {
    if (msg.method === "app.ping") {
      return { ok: true, data: { status: "ok", apiVersion: "1" } };
    }
    return { ok: true, data: { echoed: msg.method } };
  });
}

function startFakeGitEngine(socketPath, calls, writes) {
  let opSeq = 0;
  const finishPolls = new Map();
  return ndjsonServer(socketPath, calls, (msg) => {
    const p = msg.params ?? {};
    switch (msg.method) {
      case "git.transport.begin": {
        if (p.token !== TOKEN) {
          return { ok: false, error: { code: "INVALID_CREDENTIALS", message: "invalid token" } };
        }
        if (p.slug === "missing-repo") {
          return { ok: false, error: { code: "VALIDATION_FAILED", message: "repository not found" } };
        }
        if (p.slug === "disabled-repo") {
          return { ok: false, error: { code: "VALIDATION_FAILED", message: "transport disabled: git surface is off" } };
        }
        const operationId = `op-${++opSeq}`;
        writes.set(operationId, []);
        // Async contract: advertise begin is pending; the
        // advertisement arrives via git.transport.finish poll.
        return { ok: true, data: { operationId, pending: p.mode === "advertise" } };
      }
      case "git.transport.write": {
        const buf = Buffer.from(p.dataBase64, "base64");
        writes.get(p.operationId)?.push(buf);
        return { ok: true, data: { accepted: buf.length } };
      }
      case "git.transport.finish": {
        // Pending once, then terminal (advertisement for the
        // info/refs op, result otherwise) — proves web polling.
        const n = (finishPolls.get(p.operationId) ?? 0) + 1;
        finishPolls.set(p.operationId, n);
        if (n === 1) return { ok: true, data: { pending: true, operationId: p.operationId } };
        const beginCall = calls.filter((c) => c.method === "git.transport.begin").at(-1);
        if (beginCall?.params?.mode === "advertise") {
          return { ok: true, data: { advertisementBase64: ADVERTISEMENT.toString("base64") } };
        }
        return {
          ok: true,
          data: { resultBytes: RESULT.length, contentType: "application/x-git-upload-pack-result" },
        };
      }
      case "git.transport.read": {
        const slice = RESULT.subarray(p.offset, p.offset + Math.min(p.maxBytes, 1000));
        return {
          ok: true,
          data: {
            dataBase64: slice.toString("base64"),
            nextOffset: p.offset + slice.length,
            eof: p.offset + slice.length >= RESULT.length,
          },
        };
      }
      case "git.transport.abort":
        return { ok: true, data: { aborted: true } };
      default:
        return { ok: false, error: { code: "UNSUPPORTED_CAPABILITY", message: "unknown" } };
    }
  });
}

async function startWebServer({ appSocket, gitSocket }) {
  const renderer = tmp("mol-renderer-");
  writeFileSync(join(renderer, "index.html"), "<html>molecule</html>");
  const port = await freePort();
  const child = spawn(process.execPath, [join(REPO_ROOT, "scripts", "web-server.mjs")], {
    env: {
      ...process.env,
      MOLECULE_DEPLOYMENT_MODE: "docker-web",
      MOLECULE_APP_RPC_SOCKET: appSocket,
      MOLECULE_GIT_RPC_SOCKET: gitSocket,
      MOLECULE_TRUSTED_PROXIES: "127.0.0.1/32,::1/128",
      MOLECULE_WEB_PORT: String(port),
      MOLECULE_RENDERER_ROOT: renderer,
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let output = "";
  child.stdout.on("data", (c) => (output += c));
  child.stderr.on("data", (c) => (output += c));
  const base = `http://127.0.0.1:${port}`;
  await waitFor(async () => {
    const res = await fetch(`${base}/health`).catch(() => null);
    return res && res.status === 200;
  }).catch((err) => {
    throw new Error(`web-server did not become healthy: ${err.message}\n${output}`);
  });
  return { child, base, output: () => output };
}

function basic(username, token) {
  return `Basic ${Buffer.from(`${username}:${token}`).toString("base64")}`;
}

test("git smart HTTP: auth, advertisement, chunked post/read, separation", async (t) => {
  const dir = tmp("mol-git-web-");
  const appCalls = [];
  const gitCalls = [];
  const writes = new Map();
  const appEngine = await startFakeAppEngine(join(dir, "app.sock"), appCalls);
  const gitEngine = await startFakeGitEngine(join(dir, "git.sock"), gitCalls, writes);
  const { child, base, output } = await startWebServer({
    appSocket: join(dir, "app.sock"),
    gitSocket: join(dir, "git.sock"),
  });
  t.after(() => {
    child.kill("SIGKILL");
    appEngine.close();
    gitEngine.close();
  });

  // Missing auth -> 401 + challenge, engine never consulted.
  const noAuth = await fetch(`${base}/git/demo-repo/info/refs?service=git-upload-pack`);
  assert.equal(noAuth.status, 401);
  assert.equal(noAuth.headers.get("www-authenticate"), 'Basic realm="Molecule Git"');
  assert.equal(gitCalls.length, 0);

  // Malformed auth -> 401.
  const badAuth = await fetch(`${base}/git/demo-repo/info/refs?service=git-upload-pack`, {
    headers: { authorization: "Basic !!!not-base64!!!" },
  });
  assert.equal(badAuth.status, 401);
  assert.equal(gitCalls.length, 0);

  // Invalid slug -> 404 before auth/engine.
  const badSlug = await fetch(`${base}/git/Bad_Slug/info/refs?service=git-upload-pack`, {
    headers: { authorization: basic("alice", TOKEN) },
  });
  assert.equal(badSlug.status, 404);
  assert.equal(gitCalls.length, 0);

  // info/refs: pkt-line service header + flush + advertisement.
  const info = await fetch(`${base}/git/demo-repo/info/refs?service=git-upload-pack`, {
    headers: {
      authorization: basic("alice", TOKEN),
      "x-forwarded-proto": "https",
      "git-protocol": "version=2",
    },
  });
  assert.equal(info.status, 200);
  assert.equal(info.headers.get("content-type"), "application/x-git-upload-pack-advertisement");
  assert.equal(info.headers.get("cache-control"), "no-cache");
  const infoBody = Buffer.from(await info.arrayBuffer());
  const serviceLine = "# service=git-upload-pack\n";
  const expectedPrefix = Buffer.from(
    `${(serviceLine.length + 4).toString(16).padStart(4, "0")}${serviceLine}0000`,
  );
  assert.deepEqual(infoBody, Buffer.concat([expectedPrefix, ADVERTISEMENT]));

  const begin = gitCalls.find((c) => c.method === "git.transport.begin");
  assert.equal(begin.params.slug, "demo-repo");
  assert.equal(begin.params.service, "git-upload-pack");
  assert.equal(begin.params.username, "alice");
  assert.equal(begin.params.token, TOKEN);
  assert.equal(begin.params.sourceIp, "127.0.0.1");
  assert.equal(begin.params.forwardedProto, "https");
  assert.equal(begin.params.proxyTrusted, true);
  assert.ok(begin.params.host.startsWith("127.0.0.1:"));

  // Engine error mapping: bad token 401, missing repo 404, disabled 403.
  const wrongToken = await fetch(`${base}/git/demo-repo/info/refs?service=git-upload-pack`, {
    headers: { authorization: basic("alice", "mol_wrong") },
  });
  assert.equal(wrongToken.status, 401);
  assert.equal(wrongToken.headers.get("www-authenticate"), 'Basic realm="Molecule Git"');

  const missing = await fetch(`${base}/git/missing-repo/info/refs?service=git-receive-pack`, {
    headers: { authorization: basic("alice", TOKEN) },
  });
  assert.equal(missing.status, 404);

  const disabled = await fetch(`${base}/git/disabled-repo/info/refs?service=git-upload-pack`, {
    headers: { authorization: basic("alice", TOKEN) },
  });
  assert.equal(disabled.status, 403);

  // POST >512 KiB: writes are chunked, reassemble exactly, and
  // the result streams back through read calls.
  const pack = Buffer.alloc(600 * 1024, 0x61);
  pack[pack.length - 1] = 0x62;
  const post = await fetch(`${base}/git/demo-repo/git-upload-pack`, {
    method: "POST",
    headers: {
      authorization: basic("alice", TOKEN),
      "content-type": "application/x-git-upload-pack-request",
    },
    body: pack,
  });
  assert.equal(post.status, 200);
  assert.equal(post.headers.get("content-type"), "application/x-git-upload-pack-result");
  assert.deepEqual(Buffer.from(await post.arrayBuffer()), RESULT);

  const postBegin = gitCalls.filter((c) => c.method === "git.transport.begin").at(-1);
  assert.equal(postBegin.params.contentLength, pack.length);
  const opWrites = [...writes.values()].at(-1);
  assert.ok(opWrites.length >= 2, `expected chunked writes, got ${opWrites.length}`);
  for (const chunk of opWrites) assert.ok(chunk.length <= 512 * 1024);
  assert.deepEqual(Buffer.concat(opWrites), pack);
  assert.ok(gitCalls.some((c) => c.method === "git.transport.finish"));
  assert.ok(gitCalls.filter((c) => c.method === "git.transport.read").length >= 2);

  // Gzip POST bodies are decompressed before write.
  const gz = gzipSync(pack);
  const gzPost = await fetch(`${base}/git/demo-repo/git-receive-pack`, {
    method: "POST",
    headers: {
      authorization: basic("alice", TOKEN),
      "content-type": "application/x-git-receive-pack-request",
      "content-encoding": "gzip",
    },
    body: gz,
  });
  assert.equal(gzPost.status, 200);
  await gzPost.arrayBuffer();
  assert.deepEqual(Buffer.concat([...writes.values()].at(-1)), pack);

  // Channel separation: no git.transport.* on the app socket, and
  // /api/rpc refuses it outright.
  assert.ok(!appCalls.some((c) => c.method.startsWith("git.transport.")));
  const rpcGit = await fetch(`${base}/api/rpc`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      method: "git.transport.begin",
      params: { slug: "demo-repo", token: TOKEN },
    }),
  });
  assert.equal(rpcGit.status, 403);
  assert.ok(!appCalls.some((c) => c.method.startsWith("git.transport.")));

  // The token never appears in server output.
  assert.ok(!output().includes(TOKEN), "token leaked into web-server log");
});
