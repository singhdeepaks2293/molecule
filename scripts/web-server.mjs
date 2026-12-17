/**
 * Molecule web server — Docker browser access.
 *
 * One process serves the built Electron renderer (dist/renderer) over
 * HTTP and proxies JSON-RPC to the real Rust engine. The engine
 * remains the sole authority — this server adds no auth of its own,
 * never strips or forges session ids, and returns the engine's
 * responses verbatim, with exactly two intercepted methods (below).
 *
 * Two engine transports:
 *  - Docker mode (MOLECULE_DEPLOYMENT_MODE=docker-web, or
 *    MOLECULE_APP_RPC_SOCKET set): the entrypoint (scripts/
 *    entrypoint.mjs, root PID 1) spawns the engine as UID 10002 and
 *    this server as UID 10001; browser RPC reaches the engine over
 *    the app Unix socket (NDJSON JSON-RPC, one persistent
 *    connection, responses matched by id). This server never spawns
 *    the engine in Docker mode and has no access to the internal
 *    RPC socket (/rpc, molecule-rpc group) the updater sidecar uses
 *    for approval verification and signed maintenance RPCs (plan D2).
 *  - Dev mode (no socket configured): spawns the engine as a stdio
 *    child, as before, for local non-Docker runs.
 *
 * Intercepted methods (never forwarded to the engine; the engine
 * keeps returning Method not found for them):
 *  - app.updateRun — Docker adapter #35 run bridge (plan D2),
 *    mirroring the Electron bridge: verify the caller's session
 *    holds `update:admin` via engine auth.me, forward the witnessed
 *    approval {operationId, candidateCommit, sessionToken} to the
 *    updater sidecar, then the run request {operationId} only.
 *    Returns immediately (accepted / alreadyRunning / structured
 *    unavailable); the UI polls update.status. The session token is
 *    forwarded for the sidecar's own auth.me verification over the
 *    internal channel (and held memory-only by the #80 continuation
 *    backup loop until it settles); it is never persisted or
 *    logged here. The sidecar's persisted signed continuation
 *    authorization is what completes approval+run across the
 *    updater self-swap if this process does not survive it.
 *  - app.operatorRecover — evidence-bound operator recovery,
 *    update:admin verified, explicit acknowledgement required.
 *  - app.updaterStatus — availability probe: auth.me-verified, then
 *    forwards the sidecar's GET /status (current commit, public-key
 *    fingerprint, baseline-unverified flag, approval state, stage).
 *    Sidecar unreachable → structured unavailable with the reason,
 *    never a raw Method-not-found.
 *
 * Same-origin only: the frontend and POST /api/rpc share one origin,
 * no CORS headers are ever sent. Request bodies and engine
 * responses are never logged (they may contain passwords/tokens);
 * only the RPC method name and outcome are logged.
 *
 * Env:
 *   MOLECULE_APP_RPC_SOCKET  engine app socket (Docker mode)
 *   MOLECULE_GIT_RPC_SOCKET  dedicated engine git-transport socket
 *                            (#34 T2; Docker /run/molecule-app/git.sock,
 *                            dev <DATA_DIR>/git.sock). ONLY
 *                            git.transport.* calls go there; browser
 *                            /api/rpc stays on the app socket.
 *   MOLECULE_TRUSTED_PROXIES comma-separated CIDRs whose
 *                            x-forwarded-proto may be trusted
 *                            (passed to the engine as proxyTrusted)
 *   MOLECULE_UPDATER_URL     updater sidecar base URL, internal
 *                            network only (e.g. http://molecule-updater:8791)
 *   MOLECULE_COMMIT          deployed commit baked into the image
 *   MOLECULE_DATA_DIR        dev-mode engine data dir
 *   MOLECULE_WEB_PORT        listen port (default 8080; bound 0.0.0.0
 *                            so Docker port mapping works — compose
 *                            maps it to 127.0.0.1 on the host only)
 *
 * Endpoints:
 *   GET  /            built index.html (+ static files under /assets/ etc.)
 *   GET  /health      real app.ping via the engine transport;
 *                     200 {"ok":true,"engine":"up"} or
 *                     503 {"ok":false,"engine":"down"}
 *   POST /api/rpc     JSON-RPC 2.0 forwarded to the engine, verbatim
 *                     (except the two intercepted methods above)
 *   POST /webhooks/adapters/<slug-or-id>
 *                     #103 inbound adapter webhook: raw body (1 MiB
 *                     cap) + signature/timestamp/event headers
 *                     forwarded to engine adapter.webhook.receive,
 *                     which verifies HMAC and queues a debounced
 *                     sync. 202 accepted/duplicate, 401 generic
 *                     rejection (unknown/disabled/bad signature are
 *                     indistinguishable). Body/secret never logged.
 *                     adapter.webhook.receive is refused on
 *                     /api/rpc — this route is its only entry.
 *   GET  /git/<slug>/info/refs?service=git-upload-pack|git-receive-pack
 *   POST /git/<slug>/git-upload-pack | git-receive-pack
 *                     Git smart HTTP (#34 T2): Basic auth with an
 *                     API token as password, proxied chunk-wise to
 *                     the engine over the dedicated git socket.
 *                     The token, auth header and bodies are never
 *                     logged — method, path and status only.
 *
 * Node stdlib only — zero new dependencies.
 */
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { connect } from "node:net";
import { existsSync, mkdirSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { extname, join, normalize, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import readline from "node:readline";
import { createGunzip } from "node:zlib";

const REPO_ROOT = resolve(fileURLToPath(new URL("..", import.meta.url)));
const ENGINE = join(REPO_ROOT, "dist", "engine", "molecule-engine");
const RENDERER_ROOT = process.env.MOLECULE_RENDERER_ROOT ?? join(REPO_ROOT, "dist", "renderer");

const PORT = Number(process.env.MOLECULE_WEB_PORT ?? "8080");
const APP_SOCKET = process.env.MOLECULE_APP_RPC_SOCKET || null;
const DOCKER_MODE = process.env.MOLECULE_DEPLOYMENT_MODE === "docker-web" || APP_SOCKET !== null;
const UPDATER_URL = (process.env.MOLECULE_UPDATER_URL ?? "").replace(/\/+$/, "");
const DEPLOYED_COMMIT = process.env.MOLECULE_COMMIT || null;
const RPC_TIMEOUT_MS = 20_000;
// Long-running engine methods: dispatch is serialised in the
// engine, and gitops.execute chains Relay jobs (600s wall clock
// each: pre-fetch, apply, post-fetch, optional rollback) plus Git
// snapshot commits. The generic 20s budget fired first live
// (twice): web returned 502 "Engine unavailable" while execute
// completed server-side ~25s later. These methods get a budget
// covering their real work; everything else stays 20s.
const LONG_RPC_TIMEOUTS_MS = {
  // #101: adapter.sync paginates + batch-upserts a whole mirror;
  // the generic 20s budget masked successful syncs as 502s.
  "adapter.sync": 600_000,
  // #102: Run now on a cron task runs the same sync inline.
  "adapter.cron.runNow": 600_000,
  "discovery.subnet.scan": 600_000,
  "discovery.subnet.import": 600_000,
  "discovery.csv.import": 600_000,
  "gitops.execute": 1_800_000,
  "gitops.reconcile": 300_000,
  "gitops.finalize": 300_000,
};
function rpcTimeoutMs(method) {
  return LONG_RPC_TIMEOUTS_MS[method] ?? RPC_TIMEOUT_MS;
}
const HEALTH_TIMEOUT_MS = 5_000;
const CONNECT_TIMEOUT_MS = 3_000;
const SIDECAR_TIMEOUT_MS = 15_000;
// Operator recovery runs evidence proofs incl. a 180s health poll
// in the sidecar (#80: bootstrap-promoted applied but the proxy
// timed out first and reported failure). Recovery calls get a
// budget that covers the proof, never the 15s status budget.
const SIDECAR_OPERATOR_TIMEOUT_MS = 600_000;
const MAX_BODY_BYTES = 10 * 1024 * 1024;

const UPDATER_UNAVAILABLE_REASON =
  "Docker updater sidecar is not running — enable the `updater` Compose profile.";

function dataDir() {
  if (process.env.MOLECULE_DATA_DIR) return process.env.MOLECULE_DATA_DIR;
  if (existsSync("/app")) return "/app/data";
  return join(REPO_ROOT, ".molecule-web-data");
}

const DATA_DIR = dataDir();
// Dedicated git-transport socket (#34 T2). Docker: beside app.sock.
// Dev (no app socket): inside the data dir, and the engine child is
// told the same path (see startEngineChild).
const GIT_SOCKET =
  process.env.MOLECULE_GIT_RPC_SOCKET ||
  (DOCKER_MODE ? "/run/molecule-app/git.sock" : join(DATA_DIR, "git.sock"));
const API_SOCKET =
  process.env.MOLECULE_API_RPC_SOCKET ||
  (DOCKER_MODE ? "/run/molecule-app/api.sock" : join(DATA_DIR, "api.sock"));
const TRUSTED_PROXIES = (process.env.MOLECULE_TRUSTED_PROXIES ?? "")
  .split(",")
  .map((s) => s.trim())
  .filter(Boolean);
const GIT_CHUNK_BYTES = 512 * 1024;
const GIT_MAX_BODY_BYTES = 101 * 1024 * 1024; // 100 MiB pack cap + 1 MiB slack
const GIT_RPC_TIMEOUT_MS = 120_000;

if (!existsSync(join(RENDERER_ROOT, "index.html"))) {
  console.error(`molecule-web: built renderer not found at ${RENDERER_ROOT} — run "npm run build" first.`);
  process.exit(1);
}
if (DOCKER_MODE && !APP_SOCKET) {
  console.error("molecule-web: MOLECULE_DEPLOYMENT_MODE=docker-web requires MOLECULE_APP_RPC_SOCKET.");
  process.exit(1);
}
if (!DOCKER_MODE) {
  mkdirSync(DATA_DIR, { recursive: true, mode: 0o700 });
  if (!existsSync(ENGINE)) {
    console.error(`molecule-web: engine binary not found at ${ENGINE} — run "npm run build" first.`);
    process.exit(1);
  }
}

// ---------------------------------------------------------------- engine
//
// Two NDJSON channels to the same engine process: the app channel
// (browser /api/rpc; stdio child in dev, app socket in Docker) and
// the dedicated git channel (#34 T2, always a Unix socket). They
// never share a connection or pending map, so a git transport call
// can never ride the browser channel and vice versa. Ids are ours;
// the browser's id is restored on the response by the caller.

function makeChannel(label) {
  return {
    label,
    nextId: 1,
    /** id -> { resolve, reject, timer } */
    pending: new Map(),
    /** Send one NDJSON line over the active transport, or null. */
    sendLine: null,
    socket: null,
    connecting: null,
  };
}
const appChannel = makeChannel("engine");
const gitChannel = makeChannel("git engine");
const apiChannel = makeChannel("api engine");

function failPending(channel, reason) {
  for (const [id, entry] of channel.pending) {
    clearTimeout(entry.timer);
    entry.reject(new Error(reason));
    channel.pending.delete(id);
  }
}

function handleEngineLine(channel, line) {
  let msg;
  try {
    msg = JSON.parse(line);
  } catch {
    // Engine stdout/socket is the NDJSON protocol channel; a
    // non-JSON line is a protocol violation. Never log the line
    // (a git-channel line could echo request data).
    console.error(`molecule-web: ${channel.label} sent a non-JSON line; ignoring.`);
    return;
  }
  if (msg.id !== undefined && channel.pending.has(msg.id)) {
    const entry = channel.pending.get(msg.id);
    channel.pending.delete(msg.id);
    clearTimeout(entry.timer);
    entry.resolve(msg);
  }
}

/**
 * One JSON-RPC call over a channel. Resolves with the engine's
 * response object verbatim (our id). Rejects when the engine is
 * unreachable or the call times out — the caller turns that into a
 * 502, never the engine's stderr.
 */
async function channelCall(channel, socketPath, method, params, timeoutMs = RPC_TIMEOUT_MS) {
  // The app channel in dev mode is the stdio child (no socket);
  // every other case connects (or reconnects) its Unix socket.
  if (socketPath) await ensureSocketConnected(channel, socketPath, timeoutMs);
  return new Promise((resolve, reject) => {
    if (!channel.sendLine) {
      reject(new Error("Engine unavailable"));
      return;
    }
    const id = channel.nextId++;
    const timer = setTimeout(() => {
      channel.pending.delete(id);
      reject(new Error(`Engine call timed out: ${method}`));
    }, timeoutMs);
    channel.pending.set(id, { resolve, reject, timer });
    try {
      channel.sendLine(
        `${JSON.stringify({ jsonrpc: "2.0", id, method, params: params ?? {} })}\n`,
      );
    } catch (err) {
      channel.pending.delete(id);
      clearTimeout(timer);
      reject(err);
    }
  });
}

function engineCall(method, params, timeoutMs = RPC_TIMEOUT_MS) {
  return channelCall(appChannel, DOCKER_MODE ? APP_SOCKET : null, method, params, timeoutMs);
}

/** Git transport calls ONLY ever go over the dedicated git socket. */
function gitCall(method, params, timeoutMs = GIT_RPC_TIMEOUT_MS) {
  return channelCall(gitChannel, GIT_SOCKET, method, params, timeoutMs);
}
function apiCall(method, params, timeoutMs = RPC_TIMEOUT_MS) {
  return channelCall(apiChannel, API_SOCKET, method, params, timeoutMs);
}
// Public REST API (#34 T3): dumb forwarder, Rust decides routes.
// Bearer token forwarded over dedicated api socket only, never logged.
async function handlePublicApi(req,res,url,path){
  const rid=String(req.headers["x-request-id"]||"").slice(0,128)||undefined;
  let raw=""; let size=0; let tooLarge=false;
  for await (const chunk of req){ size+=chunk.length; if(size>1024*1024){tooLarge=true;} else raw+=chunk; }
  if(tooLarge){res.writeHead(413,{"content-type":"application/json"});res.end(JSON.stringify({error:{code:"PAYLOAD_TOO_LARGE",message:"body cap 1 MiB",requestId:rid??null}}));return;}
  let body=null;
  if(raw){ try{body=JSON.parse(raw);}catch{res.writeHead(422,{"content-type":"application/json"});res.end(JSON.stringify({error:{code:"VALIDATION_FAILED",message:"invalid JSON",requestId:rid??null}}));return;} }
  const auth=String(req.headers.authorization||"");
  const token=auth.startsWith("Bearer ")?auth.slice(7).trim():null;
  const sourceIp=String(req.socket.remoteAddress??"").replace(/^::ffff:/i,"");
  try{
    const msg=await apiCall("api.http.request",{method:req.method,path,query:Object.fromEntries(url.searchParams),body,token,sourceIp,forwardedProto:req.headers["x-forwarded-proto"]?.split(",")[0]?.trim()||null,proxyTrusted:isTrustedProxy(sourceIp),requestId:rid,ifMatch:req.headers["if-match"]||null,idempotencyKey:req.headers["idempotency-key"]||null});
    const data=msg?.result?.data;
    if(!data||typeof data.status!=="number") throw new Error("bad api reply");
    const headers={"content-type":data.headers?.["content-type"]||"application/json","x-request-id":data.headers?.["x-request-id"]||rid||""};
    for(const k of ["www-authenticate","retry-after","allow","etag","idempotency-replayed"]) if(data.headers?.[k]) headers[k]=data.headers[k];
    console.log(`${req.method} ${path} -> ${data.status}`);
    res.writeHead(data.status,headers);
    res.end(data.bodyText!==undefined?data.bodyText:JSON.stringify(data.body??{}));
  }catch{res.writeHead(502,{"content-type":"application/json"});res.end(JSON.stringify({error:{code:"ENGINE_UNAVAILABLE",message:"API engine unavailable",requestId:rid??null}}));}
}


// #103 inbound adapter webhook. Dumb forwarder like the public
// API: the engine verifies the HMAC signature (the auth), the
// timestamp window and replay dedupe, then queues a debounced
// adapter.sync. This server only caps the body and maps the
// engine outcome to HTTP; it never logs body or headers.
const WEBHOOK_BODY_CAP = 1024 * 1024;
async function handleAdapterWebhook(req, res, path) {
  const adapterId = decodeURIComponent(path.slice("/webhooks/adapters/".length));
  if (!adapterId || adapterId.includes("/")) {
    res.writeHead(401, { "content-type": "application/json" });
    res.end(JSON.stringify({ accepted: false, error: "webhook rejected" }));
    return;
  }
  if (req.method !== "POST") {
    res.writeHead(405, { "content-type": "application/json", allow: "POST" });
    res.end(JSON.stringify({ accepted: false, error: "method not allowed" }));
    return;
  }
  const chunks = [];
  let size = 0;
  let tooLarge = false;
  for await (const chunk of req) {
    size += chunk.length;
    if (size > WEBHOOK_BODY_CAP) { tooLarge = true; continue; }
    chunks.push(chunk);
  }
  if (tooLarge) {
    console.log(`POST /webhooks/adapters/${adapterId} -> 413`);
    res.writeHead(413, { "content-type": "application/json" });
    res.end(JSON.stringify({ accepted: false, error: "body cap 1 MiB" }));
    return;
  }
  const raw = Buffer.concat(chunks);
  let body;
  try {
    body = new TextDecoder("utf-8", { fatal: true }).decode(raw);
  } catch {
    res.writeHead(400, { "content-type": "application/json" });
    res.end(JSON.stringify({ accepted: false, error: "body must be UTF-8" }));
    return;
  }
  const header = (name) => {
    const v = req.headers[name];
    return typeof v === "string" && v.trim() ? v.trim().slice(0, 512) : undefined;
  };
  try {
    const msg = await engineCall("adapter.webhook.receive", {
      adapterId,
      body,
      signature: header("x-molecule-signature"),
      netboxSignature: header("x-hook-signature"),
      timestamp: header("x-molecule-timestamp"),
      eventId: header("x-molecule-event-id"),
      eventType: header("x-molecule-event") ?? header("x-netbox-event"),
    });
    const result = msg?.result;
    if (result?.ok) {
      console.log(`POST /webhooks/adapters/${adapterId} -> 202` +
        (result.data?.duplicate ? " (duplicate)" : ""));
      res.writeHead(202, { "content-type": "application/json" });
      res.end(JSON.stringify({
        accepted: true,
        duplicate: result.data?.duplicate === true,
        pendingDueAt: result.data?.pendingDueAt ?? null,
        debounceSeconds: result.data?.debounceSeconds ?? null,
      }));
      return;
    }
    const message = String(result?.error?.message ?? "");
    const gated = /gated|maintenance/i.test(message);
    console.log(`POST /webhooks/adapters/${adapterId} -> ${gated ? 503 : 401}`);
    res.writeHead(gated ? 503 : 401, { "content-type": "application/json" });
    res.end(JSON.stringify({
      accepted: false,
      error: gated ? "engine gated for self-update; retry later"
                   : "webhook rejected",
    }));
  } catch {
    console.log(`POST /webhooks/adapters/${adapterId} -> 502`);
    res.writeHead(502, { "content-type": "application/json" });
    res.end(JSON.stringify({ accepted: false, error: "engine unavailable" }));
  }
}

// ---- dev transport: stdio child (non-Docker only) ----

let engineChild = null;

function startEngineChild() {
  engineChild = spawn(ENGINE, [], {
    env: {
      ...process.env,
      MOLECULE_DATA_DIR: DATA_DIR,
      // Dev mode: the engine listens for git transport on
      // <DATA_DIR>/git.sock (or the operator's explicit path) and
      // this server connects there — never over stdio.
      MOLECULE_GIT_RPC_SOCKET: GIT_SOCKET,
      MOLECULE_API_RPC_SOCKET: API_SOCKET,
    },
    stdio: ["pipe", "pipe", "inherit"], // engine logs go to our stderr
  });
  const lines = readline.createInterface({ input: engineChild.stdout });
  lines.on("line", (line) => handleEngineLine(appChannel, line));
  appChannel.sendLine = (line) => engineChild.stdin.write(line);
  const onDown = (what) => {
    console.error(`molecule-web: engine ${what}; marking engine down.`);
    engineChild = null;
    appChannel.sendLine = null;
    failPending(appChannel, "Engine unavailable");
    // The git socket dies with the engine process too.
    if (gitChannel.socket) gitChannel.socket.destroy();
    gitChannel.sendLine = null;
    failPending(gitChannel, "Engine unavailable");
    if (apiChannel.socket) apiChannel.socket.destroy();
    apiChannel.sendLine = null;
    failPending(apiChannel, "Engine unavailable");
  };
  engineChild.on("exit", (code, signal) => onDown(`exited (code=${code} signal=${signal})`));
  engineChild.on("error", (err) => onDown(`spawn failed: ${err.message}`));
}

// ---- Unix-socket transport (app socket in Docker, git socket
// always), reconnecting per channel ----

function ensureSocketConnected(channel, socketPath, timeoutMs) {
  if (channel.socket && !channel.socket.destroyed) return Promise.resolve();
  if (channel.connecting) return channel.connecting;
  channel.connecting = new Promise((resolve, reject) => {
    const candidate = connect(socketPath);
    const timer = setTimeout(() => {
      candidate.destroy();
      reject(new Error("Engine unavailable"));
    }, Math.min(CONNECT_TIMEOUT_MS, timeoutMs));
    candidate.once("connect", () => {
      clearTimeout(timer);
      channel.socket = candidate;
      const lines = readline.createInterface({ input: candidate });
      lines.on("line", (line) => handleEngineLine(channel, line));
      channel.sendLine = (line) => candidate.write(line);
      resolve();
    });
    candidate.once("error", () => {
      clearTimeout(timer);
      reject(new Error("Engine unavailable"));
    });
    candidate.once("close", () => {
      if (channel.socket === candidate) {
        channel.socket = null;
        channel.sendLine = null;
        failPending(channel, "Engine unavailable");
      }
    });
  }).finally(() => {
    channel.connecting = null;
  });
  return channel.connecting;
}

// ------------------------------------------------------- updater sidecar

/** ApiResult envelope helpers, matching the engine/bridge shape. */
function apiOk(data) {
  return { ok: true, data };
}
function apiFail(code, message) {
  return { ok: false, error: { code, message } };
}

/**
 * Verify the caller's session holds update:admin via engine
 * auth.me, exactly as the Electron bridge does. Returns the
 * username, or null when refused. The session token itself is
 * never logged.
 */
async function verifyUpdateAdmin(sessionId) {
  if (!sessionId) return null;
  let me;
  try {
    me = await engineCall("auth.me", { sessionId });
  } catch {
    return null;
  }
  const data = me?.result?.ok === true ? me.result.data : null;
  if (!data || typeof data !== "object") return null;
  const permissions = data.permissions;
  if (!Array.isArray(permissions) || !permissions.includes("update:admin")) return null;
  return typeof data.username === "string" ? data.username : "";
}

/**
 * One sidecar HTTP call. Returns { status, body } or null when the
 * sidecar is unreachable (not running / profile disabled / network
 * error / timeout) — the caller renders structured unavailable.
 */
async function sidecarCall(method, path, payload, timeoutMs = SIDECAR_TIMEOUT_MS) {
  if (!UPDATER_URL) return null;
  let res;
  try {
    res = await fetch(`${UPDATER_URL}${path}`, {
      method,
      headers: payload ? { "content-type": "application/json" } : undefined,
      body: payload ? JSON.stringify(payload) : undefined,
      signal: AbortSignal.timeout(timeoutMs),
    });
  } catch {
    return null;
  }
  let body = null;
  try {
    body = await res.json();
  } catch {
    body = null;
  }
  return { status: res.status, body };
}

function sidecarReason(body, fallback) {
  if (body && typeof body === "object") {
    if (typeof body.reason === "string" && body.reason) return body.reason;
    if (typeof body.message === "string" && body.message) return body.message;
    if (typeof body.error?.message === "string" && body.error.message) return body.error.message;
    if (typeof body.error === "string" && body.error) return body.error;
  }
  return fallback;
}

function unavailableData(extra = {}) {
  return {
    available: false,
    unavailable: true,
    code: "UPDATER_UNAVAILABLE",
    reason: UPDATER_UNAVAILABLE_REASON,
    currentCommit: DEPLOYED_COMMIT,
    publicKeyFingerprint: null,
    baselineUnverified: false,
    approval: null,
    runningOperationId: null,
    ...extra,
  };
}

/**
 * app.updaterStatus — availability probe for the Updates panel.
 * Auth required (update:admin); forwards sidecar GET /status and
 * merges the deployed commit from the image env so a fresh
 * deployment shows truthfully even before any operation exists.
 */
async function handleUpdaterStatus(params) {
  const sessionId = typeof params.sessionId === "string" ? params.sessionId : "";
  const username = await verifyUpdateAdmin(sessionId);
  if (username === null) {
    return apiFail("PERMISSION_DENIED", "Only an Admin (update:admin) can view updater status.");
  }
  const res = await sidecarCall("GET", "/status");
  if (!res || res.status >= 500 || !res.body || typeof res.body !== "object") {
    return apiOk(unavailableData());
  }
  if (res.status >= 400) {
    return apiOk(
      unavailableData({
        code: typeof res.body.code === "string" ? res.body.code : "UPDATER_UNAVAILABLE",
        reason: sidecarReason(res.body, UPDATER_UNAVAILABLE_REASON),
      }),
    );
  }
  if (res.body.adopted === false) {
    return apiOk(
      unavailableData({
        reason:
          "Docker updater sidecar is running but this deployment has not been adopted yet — " +
          "complete the adoption procedure before running updates.",
        publicKeyFingerprint: res.body.publicKeyFingerprint ?? null,
      }),
    );
  }
  // Deployed truth is the sidecar's journal-derived commit
  // (currentCommit/deployedCommit): after a bootstrap/manual
  // promotion it is NEWER than the image-baked MOLECULE_COMMIT,
  // which would otherwise display a stale current commit and make
  // a correct manifest previousCommit look mismatched (live
  // 2026-12-07). The image commit is only a fallback.
  const deployedCommit =
    (typeof res.body.currentCommit === "string" && res.body.currentCommit) ||
    (typeof res.body.deployedCommit === "string" && res.body.deployedCommit) ||
    DEPLOYED_COMMIT;
  const runningOperationId =
    typeof res.body.runningOperationId === "string" && res.body.runningOperationId
      ? res.body.runningOperationId
      : null;
  return apiOk({
    available: true,
    unavailable: false,
    publicKeyFingerprint: null,
    baselineUnverified: false,
    approval: null,
    ...res.body,
    // Normalised aliases for the panel (sidecar field names kept too).
    gated: res.body.gated ?? res.body.gatePresent ?? false,
    runningOperationId,
    operationId: runningOperationId ?? res.body.operationId ?? null,
    currentCommit: deployedCommit,
    deployedCommit,
  });
}


/**
 * app.operatorRecover — GUI operator recovery (DeepSeek E2E audit
 * C5: recovery was shell-only while the UI showed the gated state).
 * update:admin verified here via auth.me; the session token is
 * forwarded so the sidecar witnesses it again. Explicit Admin
 * acknowledgement is required in the request; the sidecar path is
 * evidence-bound (terminalize crash-interrupted / finalize healthy
 * candidate / terminal-gate reconcile when the gate is present,
 * bootstrap re-attest when absent) and refuses on any proof
 * mismatch — this proxy never deletes a gate or forces a state.
 */
async function handleOperatorRecover(params) {
  const sessionId = typeof params.sessionId === "string" ? params.sessionId : "";
  const username = await verifyUpdateAdmin(sessionId);
  if (username === null) {
    return apiFail("PERMISSION_DENIED", "Only an Admin (update:admin) can run operator recovery.");
  }
  if (params.acknowledge !== true) {
    return apiFail("VALIDATION_ERROR", "Operator recovery requires explicit acknowledgement.");
  }
  const statusRes = await sidecarCall("GET", "/status");
  if (!statusRes || statusRes.status >= 400 || !statusRes.body) {
    return apiOk({ recovered: false, ...unavailableData() });
  }
  if (statusRes.body.runningOperationId) {
    return apiOk({
      recovered: false, code: "ALREADY_RUNNING",
      runningOperationId: statusRes.body.runningOperationId,
      reason: `Update operation ${statusRes.body.runningOperationId} is still running; recovery refuses while a run executes.`,
    });
  }
  // Stuck operation first: self-swap failed/rolled-back/
  // operator-recovery (or caller
  // names a stuck row) with nothing executing -> cancel-stuck
  // terminalizes it and reconciles the gate if present.
  const stuckId = typeof params.operationId === "string" && params.operationId
    ? params.operationId
    : (["failed", "rolled-back", "operator-recovery"].includes(statusRes.body.selfswap?.phase)
        ? statusRes.body.selfswap.operationId : null);
  let cancelBody = null;
  if (stuckId) {
    const cancel = await sidecarCall("POST", "/operator/cancel-stuck",
      { operationId: stuckId, sessionToken: sessionId }, SIDECAR_OPERATOR_TIMEOUT_MS);
    if (cancel && cancel.status < 400 && (cancel.body?.cancelled || cancel.body?.alreadyTerminal)) {
      cancelBody = cancel.body;
      // No early return on gate-absent cancel alone (#80 round 2
      // P1, Qwen): terminalizing the row does not re-bind the
      // attestation, so the engine can stay gated-inconsistent
      // while the GUI claims recovered. Only a cancel that also
      // re-attested (sidecar reattested=true) completes recovery
      // here; otherwise fall through to bootstrap-promoted below.
      if (!cancel.body.gatePresent && cancel.body.reattested === true) {
        return apiOk({ recovered: true, ...cancel.body });
      }
    } else if (cancel && cancel.status >= 400 && params.operationId) {
      return apiOk({ recovered: false, code: "RECOVERY_REFUSED",
        reason: sidecarReason(cancel.body, "Cancel of stuck operation was refused.") });
    }
  }
  const gatePresent = cancelBody && typeof cancelBody.gatePresent === "boolean"
    ? cancelBody.gatePresent
    : statusRes.body.gatePresent === true || statusRes.body.gated === true;
  const payload = { acknowledge: true, sessionToken: sessionId };
  let res = gatePresent
    ? await sidecarCall("POST", "/operator/reconcile-terminal-gate", payload, SIDECAR_OPERATOR_TIMEOUT_MS)
    : await sidecarCall("POST", "/operator/bootstrap-promoted", payload, SIDECAR_OPERATOR_TIMEOUT_MS);
  // Gate-absent stale duplicate prepare needs the reattestOnly
  // supersede path; retry once with it when the first refusal
  // names that state. Any other refusal stands.
  if (!gatePresent && res && res.status >= 400 &&
      /reattestOnly|stale|supersede/i.test(sidecarReason(res.body, ""))) {
    res = await sidecarCall("POST", "/operator/bootstrap-promoted",
      { ...payload, reattestOnly: true }, SIDECAR_OPERATOR_TIMEOUT_MS);
  }
  if (!res) return apiOk({ recovered: false, ...unavailableData() });
  if (res.status >= 400) {
    return apiOk({
      recovered: false,
      code: "RECOVERY_REFUSED",
      ...(cancelBody ? { cancelled: !!cancelBody.cancelled,
        alreadyTerminal: !!cancelBody.alreadyTerminal,
        operationState: cancelBody.operationState ?? null,
        reattested: cancelBody.reattested === true } : {}),
      reason: sidecarReason(res.body, "Operator recovery was refused; see updater journal."),
    });
  }
  return apiOk({ recovered: true, ...(cancelBody ? {
    cancelled: !!cancelBody.cancelled,
    alreadyTerminal: !!cancelBody.alreadyTerminal,
  } : {}), ...res.body });
}

// #80 continuation: the sidecar persists a signed continuation
// authorization before replacing itself and periodically completes
// approval+run from it, so completion no longer depends on this
// process surviving. The loop below is only a same-process backup
// while the web server that took the click is still alive. The
// session token lives solely in this closure — never persisted,
// never logged — and is dropped when the loop settles.
const SELFSWAP_ACTIVE_PHASES = [
  "pull", "build-updater", "intent-prepared", "helper-started",
  "stop-old", "rename-old", "create-new", "start-new", "health",
  "retag", "remove-old", "rollback",
];
const SELFSWAP_TERMINAL_FAILURE_PHASES = ["failed", "rolled-back", "operator-recovery"];
// Matches the sidecar continuation authorization TTL (90m covers
// pull+build+swap); the loop never outlives the authorization it
// backs up.
const CONTINUATION_DEADLINE_MS = 90 * 60 * 1000;
const CONTINUATION_POLL_MS = 5_000;
const CONTINUATION_MAX_BACKOFF_MS = 60_000;
// After a run request is accepted, give /status this long to show
// the operation running before treating acceptance as unverified
// and retrying approval+run.
const CONTINUATION_VERIFY_GRACE_MS = 30_000;

function selfswapActive(swap) {
  return swap?.active === true || SELFSWAP_ACTIVE_PHASES.includes(swap?.phase);
}

/**
 * Is a persisted continuation authorization for this operation
 * still pending, per sidecar /status? Accepts the explicit
 * pending/continuation shapes and the selfswap state's
 * continuationId/continuationExpiresAt. An explicit
 * consumed/not-pending marker or a past expiry always wins over a
 * stale continuationId left in the state file.
 */
function continuationPending(statusBody, operationId) {
  if (!statusBody || typeof statusBody !== "object") return false;
  const swap =
    statusBody.selfswap && typeof statusBody.selfswap === "object"
      ? statusBody.selfswap
      : null;
  if (
    statusBody.continuationPending === false ||
    swap?.continuationPending === false ||
    statusBody.continuationConsumed === true ||
    swap?.continuationConsumed === true
  ) {
    return false;
  }
  const unexpired = (expiresAt) => {
    const expiry = Date.parse(expiresAt);
    return !Number.isFinite(expiry) || expiry > Date.now();
  };
  for (const rec of [statusBody.continuation, swap?.continuation]) {
    if (!rec || typeof rec !== "object") continue;
    if (rec.operationId && rec.operationId !== operationId) continue;
    const state = rec.state ?? rec.phase;
    if (
      rec.consumed === true ||
      rec.pending === false ||
      ["consumed", "completed", "complete", "expired", "failed"].includes(state)
    ) {
      return false;
    }
    if (rec.pending === true || state === "pending") {
      return unexpired(rec.expiresAt ?? rec.continuationExpiresAt);
    }
    if (rec.authorizationId || rec.continuationId) {
      return unexpired(rec.expiresAt ?? rec.continuationExpiresAt);
    }
  }
  if (statusBody.continuationPending === true || swap?.continuationPending === true) {
    return unexpired(swap?.continuationExpiresAt);
  }
  if (
    swap?.operationId === operationId &&
    typeof swap.continuationId === "string" &&
    swap.continuationId
  ) {
    return unexpired(swap.continuationExpiresAt);
  }
  return false;
}

const selfSwapContinuations = new Map();
function continueAfterSelfSwap({ operationId, candidateCommit, sessionId }) {
  if (selfSwapContinuations.has(operationId)) return;
  const task = (async () => {
    // Memory-only; cleared on settle. Never persisted or logged.
    let sessionToken = sessionId;
    try {
      const deadline = Date.now() + CONTINUATION_DEADLINE_MS;
      let failures = 0;
      let nextAttemptAt = 0;
      let cancelFailures = 0;
      let nextCancelAt = 0;
      // A witnessed approval is reused for /run retries until it
      // nears expiry; only then (or when /run says it is gone) is
      // a fresh one witnessed.
      let approvalReadyUntil = 0;
      const backoff = (count) =>
        Math.min(CONTINUATION_MAX_BACKOFF_MS, CONTINUATION_POLL_MS * 2 ** Math.min(count - 1, 4));
      while (Date.now() < deadline) {
        await new Promise((r) =>
          setTimeout(r, Math.min(CONTINUATION_POLL_MS, Math.max(0, deadline - Date.now()))),
        );
        if (Date.now() >= deadline) break;
        const st = await sidecarCall("GET", "/status");
        // Unreachable / erroring sidecar is expected mid-swap:
        // transient, keep polling until the deadline.
        if (!st || st.status >= 400 || !st.body || typeof st.body !== "object") continue;
        // Verified running (by this loop or by the sidecar's own
        // persisted-continuation completion): done. lastResult
        // covers a run that finished between polls.
        if (st.body.runningOperationId === operationId) return;
        if (st.body.lastResult?.operationId === operationId) return;
        const swap = st.body.selfswap;
        if (!swap || swap.operationId !== operationId) continue;
        if (SELFSWAP_TERMINAL_FAILURE_PHASES.includes(swap.phase)) {
          // Terminal swap failure: cancel-stuck so the operation
          // cannot stick verifying, retrying transient failures
          // (sidecar restarting, another run finishing) with
          // backoff until it lands or the deadline passes. The
          // sidecar also terminalizes this itself; this is backup.
          if (Date.now() < nextCancelAt) continue;
          const cancel = await sidecarCall("POST", "/operator/cancel-stuck", {
            operationId,
            sessionToken,
          });
          if (
            cancel &&
            cancel.status < 400 &&
            (cancel.body?.cancelled || cancel.body?.alreadyTerminal)
          ) {
            return;
          }
          cancelFailures += 1;
          nextCancelAt = Date.now() + backoff(cancelFailures);
          continue;
        }
        if (selfswapActive(swap)) continue;
        if (swap.phase !== "complete" && swap.phase !== "skipped") continue;
        // Another operation is executing; approval/run for this
        // one would only conflict. Wait for it to clear.
        if (st.body.runningOperationId) continue;
        if (Date.now() < nextAttemptAt) continue;
        if (Date.now() >= approvalReadyUntil) {
          const approvalRes = await sidecarCall("POST", "/approval", {
            operationId,
            candidateCommit,
            sessionToken,
          });
          if (!approvalRes || approvalRes.status >= 400) {
            // Transient or not, never give up on one refusal: the
            // sidecar may still complete from its persisted
            // authorization, which the next /status poll verifies.
            failures += 1;
            nextAttemptAt = Date.now() + backoff(failures);
            continue;
          }
          const expiresAt = Date.parse(
            approvalRes.body?.approval?.expiresAt ?? approvalRes.body?.expiresAt,
          );
          approvalReadyUntil = Number.isFinite(expiresAt)
            ? expiresAt - 60_000
            : Date.now() + 25 * 60 * 1000;
        }
        const runRes = await sidecarCall("POST", "/run", { operationId });
        const runAccepted =
          runRes &&
          runRes.status < 400 &&
          runRes.body?.accepted !== false;
        const runAlreadyOurs =
          runRes?.body?.runningOperationId === operationId ||
          (runRes?.body?.alreadyRunning === true &&
            runRes?.body?.operationId === operationId);
        if (runAccepted || runAlreadyOurs) {
          // Acceptance alone is not proof: keep polling /status
          // until runningOperationId (or lastResult) verifies it.
          // If that never appears within the grace window, retry
          // approval+run — the consumed approval must be
          // re-witnessed first.
          failures = 0;
          approvalReadyUntil = 0;
          nextAttemptAt = Date.now() + CONTINUATION_VERIFY_GRACE_MS;
          continue;
        }
        // /run failed (unreachable, 5xx, conflict, refused): if it
        // says the approval is gone, re-witness next attempt;
        // otherwise retry /run against the same approval.
        if (
          runRes &&
          /approval[^.]*\b(expired|consumed|invalid|missing|not found)\b/i.test(
            sidecarReason(runRes.body, ""),
          )
        ) {
          approvalReadyUntil = 0;
        }
        failures += 1;
        nextAttemptAt = Date.now() + backoff(failures);
      }
    } finally {
      sessionToken = "";
    }
  })()
    .catch(() => {})
    .finally(() => selfSwapContinuations.delete(operationId));
  selfSwapContinuations.set(operationId, task);
}

/**
 * app.updateRun — witnessed approval + run request (plan D2).
 * Approval is forwarded first with the Admin's session token (the
 * sidecar verifies it itself via auth.me over the internal socket
 * and journals a signed, single-use, 30-minute approval bound to
 * operation + candidate); only then is {operationId} sent to run.
 * An expired/consumed/refused approval is surfaced as-is — never
 * silently re-approved.
 */
async function handleUpdateRun(params) {
  const sessionId = typeof params.sessionId === "string" ? params.sessionId : "";
  const operationId = typeof params.operationId === "string" ? params.operationId : "";
  let candidateCommit = typeof params.candidateCommit === "string" ? params.candidateCommit : "";
  const username = await verifyUpdateAdmin(sessionId);
  if (username === null) {
    return apiFail("PERMISSION_DENIED", "Only an Admin (update:admin) can run a self-update.");
  }
  if (!operationId) {
    return apiFail(
      "VALIDATION_ERROR",
      "Check for updates and prepare a candidate before running an update.",
    );
  }
  if (!candidateCommit) {
    // The UI normally passes the prepared candidate; fall back to
    // the operation row (engine enforces update:admin on status).
    try {
      const status = await engineCall("update.status", { sessionId, operationId });
      const op = status?.result?.ok === true ? status.result.data?.operation : null;
      if (op && typeof op.candidateCommit === "string") candidateCommit = op.candidateCommit;
    } catch {
      // handled below as missing candidate
    }
  }
  if (!candidateCommit) {
    return apiFail(
      "VALIDATION_ERROR",
      "The prepared candidate commit could not be determined; check for updates again.",
    );
  }

  // Already-running check BEFORE witnessing a new approval: a
  // second click / retry while a run executes must never witness
  // (the operation is no longer `verifying`, so witnessing refuses
  // and the UI used to loop into re-prepare/re-confirm, live
  // 2026-12-07 "operation ... already running"). Same operation:
  // idempotent acceptance, show its live stage. Different
  // operation: structured 409 conflict naming the running
  // operation; nothing is witnessed or run.
  const preStatus = await sidecarCall("GET", "/status");
  if (!preStatus) {
    return apiOk({ accepted: false, ...unavailableData(), operationId, candidateCommit });
  }
  const runningOperationId =
    preStatus.status < 400 &&
    typeof preStatus.body?.runningOperationId === "string" &&
    preStatus.body.runningOperationId
      ? preStatus.body.runningOperationId
      : null;
  if (runningOperationId) {
    const stage =
      typeof preStatus.body?.stage === "string" ? preStatus.body.stage : undefined;
    const approval =
      preStatus.body?.approval && typeof preStatus.body.approval === "object"
        ? preStatus.body.approval
        : null;
    if (runningOperationId === operationId) {
      return apiOk({
        accepted: true,
        alreadyRunning: true,
        code: "ALREADY_RUNNING",
        operationId,
        runningOperationId,
        candidateCommit:
          approval?.operationId === operationId && typeof approval.candidateCommit === "string"
            ? approval.candidateCommit
            : candidateCommit,
        approval: approval?.operationId === operationId ? approval : null,
        ...(stage ? { stage, state: stage } : {}),
      });
    }
    return apiOk({
      accepted: false,
      alreadyRunning: true,
      code: "ALREADY_RUNNING",
      status: 409,
      operationId,
      runningOperationId,
      candidateCommit,
      reason:
        `Update operation ${runningOperationId} is already running; ` +
        "this candidate was not approved or run. Wait for the running update to finish.",
      ...(stage ? { stage, state: stage } : {}),
    });
  }

  // #80 retry idempotence: this operation's self-swap is already
  // active, or finished (complete/skipped) with the sidecar's
  // persisted continuation authorization still pending, and no run
  // is executing yet. The sidecar completes approval+run itself
  // from that authorization, so accept as already-running with the
  // selfswap stage — never re-witness an approval, never re-post
  // /selfswap. (Active/complete without a pending continuation
  // falls through: /selfswap re-persists the authorization with
  // this live session, recovering a swap started before it
  // existed.) Ensure the in-process backup loop is running too.
  const preSwap =
    preStatus.status < 400 &&
    preStatus.body?.selfswap &&
    typeof preStatus.body.selfswap === "object"
      ? preStatus.body.selfswap
      : null;
  if (
    preSwap?.operationId === operationId &&
    (!preSwap.candidateCommit || preSwap.candidateCommit === candidateCommit) &&
    (selfswapActive(preSwap) || ["complete", "skipped"].includes(preSwap.phase)) &&
    continuationPending(preStatus.body, operationId)
  ) {
    continueAfterSelfSwap({ operationId, candidateCommit, sessionId });
    const stage = typeof preSwap.phase === "string" ? preSwap.phase : "pull";
    return apiOk({
      accepted: true,
      alreadyRunning: true,
      code: "ALREADY_RUNNING",
      operationId,
      candidateCommit,
      stage,
      state: stage,
      selfswap: preSwap,
      continuationPending: true,
    });
  }

  // #80: one GUI Update also pulls, rebuilds and recreates the
  // updater itself. Ask the sidecar to self-swap first (it persists
  // a signed continuation authorization before replacing itself and
  // completes approval+run from it afterwards); when a swap starts,
  // acceptance returns immediately with the phase and a background
  // continuation (single-flight per operation) backs that up while
  // this process lives. Skipped (already at candidate) falls
  // through to approval/run in this request.
  const swapRes = await sidecarCall("POST", "/selfswap", {
    operationId, candidateCommit, sessionToken: sessionId,
  });
  if (swapRes && swapRes.status < 400 && swapRes.body?.accepted && !swapRes.body?.skipped) {
    continueAfterSelfSwap({ operationId, candidateCommit, sessionId });
    const stage = swapRes.body.selfswap?.phase || "pull";
    return apiOk({
      accepted: true, operationId, candidateCommit,
      ...(swapRes.body.alreadyRunning === true
        ? { alreadyRunning: true, code: "ALREADY_RUNNING" }
        : {}),
      stage,
      state: stage,
      selfswap: swapRes.body.selfswap || null,
      continuationPending: true,
    });
  }
  if (swapRes && swapRes.status >= 400) {
    return apiOk({
      accepted: false, code: "SELFSWAP_REFUSED",
      reason: sidecarReason(swapRes.body, "Updater self-swap was refused; see updater journal."),
      operationId, candidateCommit,
    });
  }

  const approvalRes = await sidecarCall("POST", "/approval", {
    operationId,
    candidateCommit,
    sessionToken: sessionId,
  });
  if (!approvalRes) {
    return apiOk({ accepted: false, ...unavailableData() });
  }
  if (approvalRes.status >= 400) {
    const reason = sidecarReason(
      approvalRes.body,
      "The updater refused the approval; re-confirm the update to try again.",
    );
    // Race: the run started between the pre-witness status check
    // and witnessing, so the operation left `verifying`. Re-check
    // status once and map to structured already-running instead
    // of a witness refusal that would trigger re-prepare.
    const recheck = await sidecarCall("GET", "/status");
    const racedId =
      typeof recheck?.body?.runningOperationId === "string" && recheck.body.runningOperationId
        ? recheck.body.runningOperationId
        : null;
    if (racedId === operationId) {
      return apiOk({
        accepted: true,
        alreadyRunning: true,
        code: "ALREADY_RUNNING",
        operationId,
        runningOperationId: operationId,
        candidateCommit,
      });
    }
    if (racedId) {
      return apiOk({
        accepted: false,
        alreadyRunning: true,
        code: "ALREADY_RUNNING",
        status: 409,
        operationId,
        runningOperationId: racedId,
        candidateCommit,
        reason: `Update operation ${racedId} is already running; this candidate was not approved or run.`,
      });
    }
    return apiOk({
      accepted: false,
      unavailable: approvalRes.status >= 500,
      code:
        typeof approvalRes.body?.code === "string" ? approvalRes.body.code : "APPROVAL_REFUSED",
      reason,
      operationId,
      candidateCommit,
    });
  }
  const approval =
    approvalRes.body && typeof approvalRes.body === "object"
      ? (approvalRes.body.approval ?? approvalRes.body)
      : null;

  const runRes = await sidecarCall("POST", "/run", { operationId });
  if (!runRes) {
    return apiOk({
      accepted: false,
      ...unavailableData(),
      reason:
        "Approval was recorded but the updater sidecar became unreachable before the run " +
        "request; re-confirm to retry — an expired or consumed approval is never reused silently.",
      approval,
      operationId,
      candidateCommit,
    });
  }
  if (runRes.status >= 400) {
    const reason = sidecarReason(runRes.body, "The updater refused the run request.");
    // Race: another run started between the pre-witness status
    // check and /run. Map it to the same structured conflict so
    // the UI adopts the running operation instead of re-confirming.
    const racedRunningId =
      typeof runRes.body?.runningOperationId === "string" && runRes.body.runningOperationId
        ? runRes.body.runningOperationId
        : /operation (\S+) already running/.exec(reason)?.[1] ?? null;
    if (racedRunningId || /already running/i.test(reason)) {
      if (racedRunningId === operationId) {
        return apiOk({
          accepted: true,
          alreadyRunning: true,
          code: "ALREADY_RUNNING",
          operationId,
          runningOperationId: operationId,
          candidateCommit,
          approval,
        });
      }
      return apiOk({
        accepted: false,
        alreadyRunning: true,
        code: "ALREADY_RUNNING",
        status: 409,
        operationId,
        runningOperationId: racedRunningId,
        candidateCommit,
        approval,
        reason,
      });
    }
    return apiOk({
      accepted: false,
      unavailable: runRes.status >= 500,
      code: typeof runRes.body?.code === "string" ? runRes.body.code : "RUN_REFUSED",
      reason,
      approval,
      operationId,
      candidateCommit,
    });
  }
  const run = runRes.body && typeof runRes.body === "object" ? runRes.body : {};
  return apiOk({
    accepted: run.accepted !== false,
    alreadyRunning: run.alreadyRunning === true,
    runningOperationId: operationId,
    operationId,
    candidateCommit,
    approval,
    ...(typeof run.stage === "string" ? { stage: run.stage } : {}),
    ...(typeof run.state === "string" ? { state: run.state } : {}),
  });
}

// ------------------------------------------------- git smart HTTP (#34 T2)
//
// GET  /git/<slug>/info/refs?service=git-upload-pack|git-receive-pack
// POST /git/<slug>/git-upload-pack | git-receive-pack
//
// This server is a dumb, honest proxy: Basic auth (username + API
// token as password) is forwarded to the engine over the dedicated
// git socket (git.transport.*), which owns posture (enabled /
// plaintext ack / CIDR), token verification, scopes, rate limits
// and the git subprocess. Nothing here decides access. The token,
// the Authorization header and request/response bodies are NEVER
// logged — method, path and status only. Git-Protocol version=2 is
// not forwarded (engine is stateless v0/v1) and never advertised.

const GIT_SLUG_RE = /^[a-z0-9][a-z0-9._-]{1,63}$/;
const GIT_SERVICES = new Set(["git-upload-pack", "git-receive-pack"]);

/** Parse an IPv4/IPv6 address to { value: BigInt, bits } or null. */
function parseIp(raw) {
  if (typeof raw !== "string") return null;
  let ip = raw.trim().replace(/^\[|\]$/g, "").split("%")[0];
  if (ip.toLowerCase().startsWith("::ffff:") && ip.includes(".")) {
    ip = ip.slice("::ffff:".length);
  }
  if (/^\d+\.\d+\.\d+\.\d+$/.test(ip)) {
    let value = 0n;
    for (const part of ip.split(".")) {
      const n = Number(part);
      if (!Number.isInteger(n) || n < 0 || n > 255) return null;
      value = (value << 8n) | BigInt(n);
    }
    return { value, bits: 32 };
  }
  if (!ip.includes(":")) return null;
  // Embedded IPv4 tail (::ffff:192.0.2.1, 64:ff9b::192.0.2.1, …).
  if (ip.includes(".")) {
    const lastColon = ip.lastIndexOf(":");
    const v4 = parseIp(ip.slice(lastColon + 1));
    if (!v4 || v4.bits !== 32) return null;
    const hi = Number(v4.value >> 16n).toString(16);
    const lo = Number(v4.value & 0xffffn).toString(16);
    ip = `${ip.slice(0, lastColon)}:${hi}:${lo}`;
  }
  const halves = ip.split("::");
  if (halves.length > 2) return null;
  const head = halves[0] ? halves[0].split(":") : [];
  const tail = halves.length === 2 && halves[1] ? halves[1].split(":") : [];
  if (halves.length === 1 && head.length !== 8) return null;
  if (head.length + tail.length > 8) return null;
  const groups = [
    ...head,
    ...Array(8 - head.length - tail.length).fill("0"),
    ...tail,
  ];
  let value = 0n;
  for (const group of groups) {
    if (!/^[0-9a-fA-F]{1,4}$/.test(group)) return null;
    value = (value << 16n) | BigInt(parseInt(group, 16));
  }
  return { value, bits: 128 };
}

function cidrContains(cidr, ipRaw) {
  const [baseRaw, prefixRaw, ...rest] = String(cidr).split("/");
  if (rest.length > 0) return false;
  const base = parseIp(baseRaw);
  const ip = parseIp(ipRaw);
  if (!base || !ip || base.bits !== ip.bits) return false;
  const prefix = prefixRaw === undefined ? base.bits : Number(prefixRaw);
  if (!Number.isInteger(prefix) || prefix < 0 || prefix > base.bits) return false;
  if (prefix === 0) return true;
  const shift = BigInt(base.bits - prefix);
  return base.value >> shift === ip.value >> shift;
}

function isTrustedProxy(sourceIp) {
  return TRUSTED_PROXIES.some((cidr) => cidrContains(cidr, sourceIp));
}

/** Basic credentials, or null when missing/malformed. Split on the
 *  FIRST colon: tokens may contain underscores (and anything else
 *  after the colon is the token, verbatim). Never logged. */
function parseBasicAuth(req) {
  const header = req.headers.authorization;
  if (typeof header !== "string") return null;
  const match = /^Basic[ \t]+([A-Za-z0-9+/]+={0,2})$/i.exec(header.trim());
  if (!match) return null;
  let decoded;
  try {
    decoded = Buffer.from(match[1], "base64").toString("utf-8");
  } catch {
    return null;
  }
  const colon = decoded.indexOf(":");
  if (colon <= 0 || colon === decoded.length - 1) return null;
  return { username: decoded.slice(0, colon), token: decoded.slice(colon + 1) };
}

/** Unwrap an engine ApiResult envelope from a git-channel reply. */
function gitResult(msg) {
  const result = msg?.result;
  if (result && typeof result === "object" && result.ok === true) {
    return { data: result.data ?? {} };
  }
  if (result && typeof result === "object" && result.ok === false) {
    return {
      error: {
        code: typeof result.error?.code === "string" ? result.error.code : "UNKNOWN",
        message:
          typeof result.error?.message === "string" ? result.error.message : "",
      },
    };
  }
  return { error: { code: "UNKNOWN", message: "" } };
}

/** Map an engine git error to an HTTP status (contract #34 T2). */
function gitErrorStatus({ code, message }) {
  const msg = (message ?? "").toLowerCase();
  if (code === "INVALID_CREDENTIALS") return 401;
  if (msg.startsWith("repository not found")) return 404;
  if (msg.startsWith("transport disabled") || msg.startsWith("plaintext")) return 403;
  switch (code) {
    case "PERMISSION_DENIED": return 403;
    case "VALIDATION_FAILED":
    case "VALIDATION_ERROR": return 403;
    case "RATE_LIMITED": return 429;
    case "MAINTENANCE_MODE": return 503;
    case "CONFLICT": return 409;
    case "UNSUPPORTED_CAPABILITY": return 503;
    default: return 502;
  }
}

/**
 * Poll git.transport.finish until the engine's bounded worker
 * job completes (async finish, T2 enable gate: the git child
 * runs off the engine dispatch loop). Each poll is a fast RPC;
 * overall deadline exceeds the engine's 300 s transport timeout.
 * Returns the gitResult of the terminal finish call.
 */
async function gitFinishPoll(operationId) {
  const deadline = Date.now() + 330_000;
  for (;;) {
    const finish = gitResult(
      await gitCall("git.transport.finish", { operationId }, 30_000),
    );
    if (finish.error || finish.data.pending !== true) return finish;
    if (Date.now() >= deadline) {
      return { error: { code: "UNKNOWN", message: "git transport timed out" } };
    }
    await new Promise((r) => setTimeout(r, 250));
  }
}

async function handleGit(req, res, url, path) {
  let logged = false;
  const logStatus = (status) => {
    if (logged) return;
    logged = true;
    console.log(`${req.method} ${path} -> ${status}`);
  };
  const sendText = (status, body, extraHeaders = {}) => {
    logStatus(status);
    if (res.headersSent || res.writableEnded) return;
    res.writeHead(status, {
      "content-type": "text/plain; charset=utf-8",
      "cache-control": "no-cache",
      ...extraHeaders,
    });
    res.end(body);
  };
  const sendUnauthorized = () =>
    sendText(401, "Authentication required.\n", {
      "www-authenticate": 'Basic realm="Molecule Git"',
    });
  const sendEngineError = (error, token) => {
    const status = gitErrorStatus(error);
    // Engine messages are user-safe by contract; still strip the
    // token verbatim if it ever appeared, and cap the length.
    let message = (error.message || "Git transport request failed.").slice(0, 300);
    if (token) message = message.split(token).join("[redacted]");
    if (status === 401) return sendUnauthorized();
    const extra = status === 429 ? { "retry-after": "60" } : {};
    return sendText(status, `${message}\n`, extra);
  };

  const match = /^\/git\/([^/]+)\/(info\/refs|git-upload-pack|git-receive-pack)$/.exec(path);
  if (!match) {
    sendText(404, "Not found.\n");
    return;
  }
  const [, slug, tail] = match;
  if (!GIT_SLUG_RE.test(slug)) {
    sendText(404, "Not found.\n");
    return;
  }
  const isInfoRefs = tail === "info/refs";
  if (isInfoRefs && req.method !== "GET") {
    sendText(405, "Method not allowed.\n", { allow: "GET" });
    return;
  }
  if (!isInfoRefs && req.method !== "POST") {
    sendText(405, "Method not allowed.\n", { allow: "POST" });
    return;
  }
  const service = isInfoRefs ? url.searchParams.get("service") : tail;
  if (!GIT_SERVICES.has(service)) {
    // Dumb HTTP is not supported; smart HTTP names its service.
    sendText(400, "A valid ?service=git-upload-pack|git-receive-pack is required.\n");
    return;
  }
  const auth = parseBasicAuth(req);
  if (!auth) {
    sendUnauthorized();
    return;
  }
  const encoding = String(req.headers["content-encoding"] ?? "identity").toLowerCase();
  if (!isInfoRefs && encoding !== "identity" && encoding !== "gzip") {
    sendText(415, "Unsupported Content-Encoding.\n");
    return;
  }

  const sourceIp = String(req.socket.remoteAddress ?? "").replace(/^::ffff:/i, "");
  const forwardedProtoRaw = req.headers["x-forwarded-proto"];
  const contentLengthRaw = req.headers["content-length"];
  const contentLength =
    typeof contentLengthRaw === "string" && /^\d+$/.test(contentLengthRaw)
      ? Number(contentLengthRaw)
      : null;

  let begin;
  try {
    begin = gitResult(
      await gitCall("git.transport.begin", {
        slug,
        service,
        username: auth.username,
        token: auth.token,
        sourceIp,
        host: typeof req.headers.host === "string" ? req.headers.host : null,
        forwardedProto:
          typeof forwardedProtoRaw === "string"
            ? forwardedProtoRaw.split(",")[0].trim() || null
            : null,
        proxyTrusted: isTrustedProxy(sourceIp),
        contentLength,
        mode: isInfoRefs ? "advertise" : "rpc",
      }),
    );
  } catch {
    sendText(502, "Git transport unavailable.\n");
    return;
  }
  if (begin.error) {
    req.resume(); // drain any pack body so the client sees the status
    sendEngineError(begin.error, auth.token);
    return;
  }
  const operationId =
    typeof begin.data.operationId === "string" ? begin.data.operationId : null;
  if (!operationId) {
    sendText(502, "Git transport unavailable.\n");
    return;
  }

  if (isInfoRefs) {
    let advData = begin.data;
    if (typeof advData.advertisementBase64 !== "string") {
      // Async advertisement: poll finish on the worker job.
      let polled;
      try {
        polled = await gitFinishPoll(operationId);
      } catch {
        sendText(502, "Git transport unavailable.\n");
        return;
      }
      if (polled.error) {
        sendEngineError(polled.error, auth.token);
        return;
      }
      advData = polled.data;
    }
    void gitCall("git.transport.abort", { operationId }, 10_000).catch(() => {});
    if (typeof advData.advertisementBase64 !== "string") {
      sendText(502, "Git transport unavailable.\n");
      return;
    }
    const advertisement = Buffer.from(advData.advertisementBase64, "base64");
    const serviceLine = `# service=${service}\n`;
    const pktLine = Buffer.from(
      `${(serviceLine.length + 4).toString(16).padStart(4, "0")}${serviceLine}0000`,
      "utf-8",
    );
    const body = Buffer.concat([pktLine, advertisement]);
    logStatus(200);
    res.writeHead(200, {
      "content-type": `application/x-${service}-advertisement`,
      "cache-control": "no-cache",
      "content-length": body.length,
    });
    res.end(body);
    return;
  }

  // POST pack: stream in, finish, stream the result out.
  let aborted = false;
  let completed = false;
  let clientGone = false;
  const abortOnce = async () => {
    if (aborted || completed) return;
    aborted = true;
    try {
      await gitCall("git.transport.abort", { operationId }, 10_000);
    } catch {
      // Best effort: the engine expires abandoned operations.
    }
  };
  res.on("close", () => {
    if (!completed) {
      clientGone = true;
      void abortOnce();
    }
  });

  if (contentLength !== null && encoding !== "gzip" && contentLength > GIT_MAX_BODY_BYTES) {
    await abortOnce();
    req.resume();
    sendText(413, "Request body too large.\n");
    return;
  }

  const source = encoding === "gzip" ? req.pipe(createGunzip()) : req;
  let total = 0;
  try {
    for await (const chunk of source) {
      const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
      for (let offset = 0; offset < buf.length; offset += GIT_CHUNK_BYTES) {
        if (clientGone) return;
        const piece = buf.subarray(offset, offset + GIT_CHUNK_BYTES);
        total += piece.length;
        if (total > GIT_MAX_BODY_BYTES) {
          await abortOnce();
          req.resume();
          sendText(413, "Request body too large.\n");
          return;
        }
        // Backpressure: pause the socket while the engine takes
        // this chunk (the async iterator already paces a plain
        // req; the gunzip pipe needs the explicit pause).
        if (source !== req) req.pause();
        let write;
        try {
          write = gitResult(
            await gitCall("git.transport.write", {
              operationId,
              dataBase64: piece.toString("base64"),
            }),
          );
        } finally {
          if (source !== req && !clientGone) req.resume();
        }
        if (clientGone) return;
        if (write.error) {
          await abortOnce();
          req.resume();
          sendEngineError(write.error, auth.token);
          return;
        }
      }
    }
  } catch {
    if (clientGone) return;
    await abortOnce();
    if (encoding === "gzip") sendText(400, "Invalid gzip request body.\n");
    else sendText(502, "Git transport unavailable.\n");
    return;
  }
  if (clientGone) return;

  let finish;
  try {
    finish = await gitFinishPoll(operationId);
  } catch {
    await abortOnce();
    sendText(502, "Git transport unavailable.\n");
    return;
  }
  if (finish.error) {
    await abortOnce();
    sendEngineError(finish.error, auth.token);
    return;
  }
  if (clientGone) return;

  const resultBytes =
    Number.isInteger(finish.data.resultBytes) && finish.data.resultBytes >= 0
      ? finish.data.resultBytes
      : null;
  logStatus(200);
  res.writeHead(200, {
    "content-type":
      typeof finish.data.contentType === "string" && finish.data.contentType
        ? finish.data.contentType
        : `application/x-${service}-result`,
    "cache-control": "no-cache",
    ...(resultBytes !== null ? { "content-length": resultBytes } : {}),
  });

  let offset = 0;
  for (;;) {
    if (clientGone) return;
    let read;
    try {
      read = gitResult(
        await gitCall("git.transport.read", {
          operationId,
          offset,
          maxBytes: GIT_CHUNK_BYTES,
        }),
      );
    } catch {
      res.destroy();
      return;
    }
    if (read.error || typeof read.data.dataBase64 !== "string") {
      res.destroy();
      return;
    }
    const piece = Buffer.from(read.data.dataBase64, "base64");
    if (piece.length > 0 && !res.write(piece)) {
      await new Promise((resolveDrain) => {
        res.once("drain", resolveDrain);
        res.once("close", resolveDrain);
      });
    }
    const nextOffset =
      Number.isInteger(read.data.nextOffset) ? read.data.nextOffset : offset + piece.length;
    if (read.data.eof === true) break;
    if (nextOffset <= offset && piece.length === 0) {
      // No progress and not EOF: a broken engine reply must not spin.
      res.destroy();
      return;
    }
    offset = nextOffset;
  }
  completed = true;
  res.end();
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
    res.writeHead(404, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: { code: "NOT_FOUND", message: "File not found." } }));
    return;
  }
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

    if (path === "/api/v1" || path.startsWith("/api/v1/")) { await handlePublicApi(req,res,url,path); return; }
    if (path.startsWith("/webhooks/adapters/")) { await handleAdapterWebhook(req, res, path); return; }
    if (path === "/git" || path.startsWith("/git/")) {
      await handleGit(req, res, url, path);
      return;
    }

    if (req.method === "GET" && path === "/health") {
      let engineState = "down";
      try {
        const ping = await engineCall("app.ping", {}, HEALTH_TIMEOUT_MS);
        if (ping?.result?.ok === true) engineState = "up";
      } catch {
        engineState = "down";
      }
      // 503 when the engine is down so the Docker HEALTHCHECK (and
      // the sidecar's health layer) fails honestly instead of
      // reporting a web process with no engine as healthy.
      res.writeHead(engineState === "up" ? 200 : 503, { "content-type": "application/json" });
      res.end(JSON.stringify({ ok: engineState === "up", engine: engineState }));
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
      // Git transport is reachable ONLY via /git/* over the
      // dedicated git socket — never via browser RPC on the app
      // socket, whatever token a caller presents here.
      if (body.method.startsWith("git.transport.") || body.method === "api.http.request" ||
          body.method === "adapter.webhook.receive") {
        console.log(`POST /api/rpc ${body.method} -> 403`);
        res.writeHead(403, { "content-type": "application/json" });
        res.end(JSON.stringify(jsonRpcError(id, -32000, "Not available over /api/rpc")));
        return;
      }
      // Intercepted update methods: handled here, never forwarded
      // to the engine (plan D2). Result is the ApiResult envelope,
      // same shape the Electron bridge returns.
      if (body.method === "app.updateRun" || body.method === "app.updaterStatus" ||
          body.method === "app.operatorRecover") {
        const result =
          body.method === "app.updateRun"
            ? await handleUpdateRun(params)
            : body.method === "app.operatorRecover"
              ? await handleOperatorRecover(params)
              : await handleUpdaterStatus(params);
        const outcome = result.ok
          ? result.data?.accepted === false || result.data?.unavailable
            ? (result.data.code ?? "unavailable")
            : "ok"
          : result.error.code;
        console.log(`POST /api/rpc ${body.method} -> 200 (${outcome})`);
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ jsonrpc: "2.0", id, result }));
        return;
      }
      try {
        const response = await engineCall(body.method, params, rpcTimeoutMs(body.method));
        console.log(`POST /api/rpc ${body.method} -> 200`);
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ ...response, id }));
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
  failPending(appChannel, "Server shutting down");
  failPending(gitChannel, "Server shutting down");
  if (appChannel.socket) appChannel.socket.destroy();
  if (gitChannel.socket) gitChannel.socket.destroy();
  if (engineChild) {
    // Dev mode only: stdin EOF is the engine's clean shutdown path.
    const child = engineChild;
    try {
      child.stdin.end();
    } catch {
      // already gone
    }
    const exited = await Promise.race([
      new Promise((resolve) => child.once("exit", () => resolve(true))),
      new Promise((resolve) => setTimeout(() => resolve(false), 5000)),
    ]);
    if (!exited) {
      child.kill("SIGTERM");
      await new Promise((resolve) => setTimeout(resolve, 2000));
      child.kill("SIGKILL");
    }
  }
  process.exit(0);
}

process.on("SIGTERM", () => void shutdown("SIGTERM"));
process.on("SIGINT", () => void shutdown("SIGINT"));

if (!DOCKER_MODE) startEngineChild();
server.listen(PORT, "0.0.0.0", () => {
  console.log(
    `molecule-web: listening on 0.0.0.0:${PORT} ` +
      (DOCKER_MODE
        ? `(engine socket ${APP_SOCKET}, git socket ${GIT_SOCKET})`
        : `(dev stdio engine, data dir ${DATA_DIR}, git socket ${GIT_SOCKET})`),
  );
});
