/**
 * Molecule web server — Docker browser access.
 *
 * One process serves the built Electron renderer (dist/renderer) over
 * HTTP and proxies JSON-RPC to the real Rust engine
 * (dist/engine/molecule-engine), which it spawns as a stdio child.
 * The browser path is an addition alongside the Electron app: the
 * Electron app is untouched, and the engine remains the sole
 * authority — this server adds no auth of its own, never strips or
 * forges session ids, and returns the engine's responses verbatim.
 *
 * Same-origin only: the frontend and POST /api/rpc share one origin,
 * no CORS headers are ever sent, and nothing here is cross-origin.
 * Request bodies and engine responses are never logged (they may
 * contain passwords); only the RPC method name and the HTTP status
 * are logged, matching what the engine itself logs.
 *
 * Env:
 *   MOLECULE_DATA_DIR  engine data dir (default: /app/data when /app
 *                      exists, otherwise <repo>/.molecule-web-data)
 *   MOLECULE_WEB_PORT  listen port (default 8080; bound 0.0.0.0 so
 *                      Docker port mapping works — the compose file
 *                      maps it to 127.0.0.1 on the host only)
 *
 * Endpoints:
 *   GET  /            built index.html (+ static files under /assets/ etc.)
 *   GET  /health      {"ok": true, "engine": "up"|"down"} from a real app.ping
 *   POST /api/rpc     JSON-RPC 2.0 forwarded to the engine, verbatim
 *
 * Node stdlib only — zero new dependencies.
 */
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { existsSync, mkdirSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { extname, join, normalize, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import readline from "node:readline";

const REPO_ROOT = resolve(fileURLToPath(new URL("..", import.meta.url)));
const ENGINE = join(REPO_ROOT, "dist", "engine", "molecule-engine");
const RENDERER_ROOT = join(REPO_ROOT, "dist", "renderer");

const PORT = Number(process.env.MOLECULE_WEB_PORT ?? "8080");
const RPC_TIMEOUT_MS = 20_000;
const HEALTH_TIMEOUT_MS = 5_000;
const MAX_BODY_BYTES = 10 * 1024 * 1024;

function dataDir() {
  if (process.env.MOLECULE_DATA_DIR) return process.env.MOLECULE_DATA_DIR;
  if (existsSync("/app")) return "/app/data";
  return join(REPO_ROOT, ".molecule-web-data");
}

const DATA_DIR = dataDir();
mkdirSync(DATA_DIR, { recursive: true, mode: 0o700 });

if (!existsSync(ENGINE)) {
  console.error(`molecule-web: engine binary not found at ${ENGINE} — run "npm run build" first.`);
  process.exit(1);
}
if (!existsSync(join(RENDERER_ROOT, "index.html"))) {
  console.error(`molecule-web: built renderer not found at ${RENDERER_ROOT} — run "npm run build" first.`);
  process.exit(1);
}

// ---------------------------------------------------------------- engine

/** The engine child, or null once it has exited. */
let engine = null;
let engineDown = false;
let nextId = 1;
/** id -> { resolve, timer } for requests awaiting an engine reply. */
const pending = new Map();

function failPending(reason) {
  for (const [id, entry] of pending) {
    clearTimeout(entry.timer);
    entry.reject(new Error(reason));
    pending.delete(id);
  }
}

function startEngine() {
  engineDown = false;
  engine = spawn(ENGINE, [], {
    env: { ...process.env, MOLECULE_DATA_DIR: DATA_DIR },
    stdio: ["pipe", "pipe", "inherit"], // engine logs go to our stderr
  });

  const lines = readline.createInterface({ input: engine.stdout });
  lines.on("line", (line) => {
    let msg;
    try {
      msg = JSON.parse(line);
    } catch {
      // Engine stdout is the NDJSON protocol channel; a non-JSON line
      // is a protocol violation. Never log the line itself.
      console.error("molecule-web: engine sent a non-JSON stdout line; ignoring.");
      return;
    }
    if (msg.id !== undefined && pending.has(msg.id)) {
      const entry = pending.get(msg.id);
      pending.delete(msg.id);
      clearTimeout(entry.timer);
      entry.resolve(msg);
    }
  });

  engine.on("exit", (code, signal) => {
    console.error(`molecule-web: engine exited (code=${code} signal=${signal}); marking engine down.`);
    engine = null;
    engineDown = true;
    failPending("Engine unavailable");
  });
  engine.on("error", (err) => {
    console.error(`molecule-web: engine spawn failed: ${err.message}`);
    engine = null;
    engineDown = true;
    failPending("Engine unavailable");
  });
}

/**
 * One JSON-RPC call to the engine. Resolves with the engine's response
 * object, verbatim. Rejects when the engine is down or the call times
 * out — the caller turns that into a 502, never the engine's stderr.
 */
function engineCall(method, params, timeoutMs = RPC_TIMEOUT_MS) {
  return new Promise((resolve, reject) => {
    if (!engine || engineDown) {
      reject(new Error("Engine unavailable"));
      return;
    }
    const id = nextId++;
    const timer = setTimeout(() => {
      pending.delete(id);
      reject(new Error(`Engine call timed out: ${method}`));
    }, timeoutMs);
    pending.set(id, { resolve, reject, timer });
    try {
      engine.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params: params ?? {} })}\n`);
    } catch (err) {
      pending.delete(id);
      clearTimeout(timer);
      reject(err);
    }
  });
}

// ---------------------------------------------------------------- static

const CONTENT_TYPES = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".map": "application/json; charset=utf-8",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".svg": "image/svg+xml",
  ".ico": "image/x-icon",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
  ".ttf": "font/ttf",
};

async function serveFile(res, filePath) {
  try {
    const body = await readFile(filePath);
    res.writeHead(200, {
      "content-type": CONTENT_TYPES[extname(filePath).toLowerCase()] ?? "application/octet-stream",
      "content-length": body.length,
      "cache-control": "no-cache",
    });
    res.end(body);
    return true;
  } catch {
    return false;
  }
}

/** Serve a renderer file, or the SPA fallback (index.html) for app routes. */
async function serveStatic(req, res, urlPath) {
  const decoded = decodeURIComponent(urlPath);
  const rel = normalize(decoded).replace(/^(\.\.(\/|\\|$))+/, "").replace(/^\/+/, "");
  const candidate = resolve(RENDERER_ROOT, rel);
  if (!candidate.startsWith(RENDERER_ROOT + sep) && candidate !== RENDERER_ROOT) {
    res.writeHead(400, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: { code: "BAD_REQUEST", message: "Invalid path." } }));
    return;
  }
  if (rel !== "" && existsSync(candidate) && (await serveFile(res, candidate))) return;
  if (rel !== "" && extname(rel) !== "") {
    // A missing file with an extension (e.g. /assets/app.js) is a
    // 404 — serving index.html as JavaScript would only confuse the
    // browser. The SPA fallback is for extension-less app routes.
    res.writeHead(404, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: { code: "NOT_FOUND", message: "File not found." } }));
    return;
  }
  // Unknown app route (not /api/*): the SPA entry point.
  await serveFile(res, join(RENDERER_ROOT, "index.html"));
}

// ---------------------------------------------------------------- http

function readBody(req, res) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    let tooLarge = false;
    req.on("data", (chunk) => {
      size += chunk.length;
      if (size > MAX_BODY_BYTES) {
        tooLarge = true;
        return;
      }
      chunks.push(chunk);
    });
    req.on("end", () => {
      if (tooLarge) {
        res.writeHead(413, { "content-type": "application/json" });
        res.end(JSON.stringify({ error: { code: "PAYLOAD_TOO_LARGE", message: "Request body too large." } }));
        reject(new Error("body too large"));
        return;
      }
      resolve(Buffer.concat(chunks).toString("utf-8"));
    });
    req.on("error", reject);
  });
}

function jsonRpcError(id, code, message) {
  return { jsonrpc: "2.0", id: id ?? null, error: { code, message } };
}

const server = createServer(async (req, res) => {
  try {
    const url = new URL(req.url ?? "/", `http://${req.headers.host ?? "localhost"}`);
    const path = url.pathname;

    if (req.method === "GET" && path === "/health") {
      let engineState = "down";
      try {
        const ping = await engineCall("app.ping", {}, HEALTH_TIMEOUT_MS);
        if (ping?.result?.ok === true) engineState = "up";
      } catch {
        engineState = "down";
      }
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ ok: true, engine: engineState }));
      return;
    }

    if (req.method === "POST" && path === "/api/rpc") {
      let raw;
      try {
        raw = await readBody(req, res);
      } catch {
        return; // response already sent (413) or connection failed
      }
      let body;
      try {
        body = JSON.parse(raw);
      } catch {
        res.writeHead(400, { "content-type": "application/json" });
        res.end(JSON.stringify(jsonRpcError(null, -32700, "Parse error")));
        return;
      }
      if (!body || typeof body !== "object" || Array.isArray(body) || typeof body.method !== "string" || body.method === "") {
        res.writeHead(400, { "content-type": "application/json" });
        res.end(JSON.stringify(jsonRpcError(body?.id ?? null, -32600, "Invalid Request: missing method")));
        return;
      }
      const id = body.id ?? null;
      const params = body.params === undefined ? {} : body.params;
      if (params === null || typeof params !== "object" || Array.isArray(params)) {
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify(jsonRpcError(id, -32602, "Invalid params: params must be an object")));
        return;
      }
      try {
        const response = await engineCall(body.method, params);
        console.log(`POST /api/rpc ${body.method} -> 200`);
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify(response));
      } catch (err) {
        console.log(`POST /api/rpc ${body.method} -> 502 (${err.message})`);
        res.writeHead(502, { "content-type": "application/json" });
        res.end(JSON.stringify(jsonRpcError(id, -32000, "Engine unavailable")));
      }
      return;
    }

    if (path.startsWith("/api/")) {
      res.writeHead(404, { "content-type": "application/json" });
      res.end(JSON.stringify({ error: { code: "NOT_FOUND", message: "Unknown API path." } }));
      return;
    }

    if (req.method === "GET" || req.method === "HEAD") {
      await serveStatic(req, res, path);
      return;
    }

    res.writeHead(405, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: { code: "METHOD_NOT_ALLOWED", message: "Method not allowed." } }));
  } catch (err) {
    console.error(`molecule-web: request failed: ${err.message}`);
    if (!res.headersSent) {
      res.writeHead(500, { "content-type": "application/json" });
      res.end(JSON.stringify({ error: { code: "INTERNAL", message: "Internal error." } }));
    }
  }
});

// ---------------------------------------------------------------- shutdown

let shuttingDown = false;
async function shutdown(signal) {
  if (shuttingDown) return;
  shuttingDown = true;
  console.log(`molecule-web: ${signal} received, shutting down.`);
  server.close();
  failPending("Server shutting down");
  if (engine) {
    // stdin EOF is the engine's clean shutdown path.
    try {
      engine.stdin.end();
    } catch {
      // already gone
    }
    const exited = await Promise.race([
      new Promise((resolve) => engine?.on("exit", () => resolve(true))),
      new Promise((resolve) => setTimeout(() => resolve(false), 5000)),
    ]);
    if (!exited && engine) {
      engine.kill("SIGTERM");
      await new Promise((resolve) => setTimeout(resolve, 2000));
      if (engine) engine.kill("SIGKILL");
    }
  }
  process.exit(0);
}

process.on("SIGTERM", () => void shutdown("SIGTERM"));
process.on("SIGINT", () => void shutdown("SIGINT"));

startEngine();
server.listen(PORT, "0.0.0.0", () => {
  console.log(`molecule-web: listening on 0.0.0.0:${PORT} (data dir ${DATA_DIR})`);
});
