/**
 * Main-process bridge (Phase C).
 *
 * The Electron main process spawns the Rust AAA engine (`molecule-engine`)
 * as a sidecar child process and speaks JSON-RPC 2.0 over stdio, one
 * request/response per line (NDJSON), as frozen in
 * docs/phase-c-contract.md.
 *
 * Lifecycle:
 * - Engine binary resolution: `MOLECULE_ENGINE_PATH` env override, then
 *   `dist/engine/molecule-engine` (production, copied by the build),
 *   then `rust/target/release/molecule-engine` (dev).
 * - Started on app ready with `MOLECULE_DATA_DIR=<app userData>` in its
 *   environment; health-checked via `app.ping` with a 5 s startup
 *   budget; stopped cleanly on quit (stdin EOF / SIGTERM).
 * - If the engine exits unexpectedly, the bridge reports
 *   `AUTH_SERVICE_UNAVAILABLE` and offers a restart (one automatic
 *   restart attempt, then a manual restart via `app.restartEngine`).
 *   It never fakes a successful auth or any data.
 * - Step 13 (A-D5): a heartbeat watchdog pings the engine every 30 s
 *   while it is ready; a missed heartbeat is treated like a crash
 *   (the wedged child is killed before the one automatic restart).
 * - Design-preview mode (`VITE_DESIGN_PREVIEW=1`) does NOT spawn the
 *   engine: the bridge answers with the old honest stub behaviour so
 *   the screens can be visually reviewed without a backend.
 */
import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { randomBytes, randomUUID } from "node:crypto";
import { existsSync } from "node:fs";
import path from "node:path";
import { app } from "electron";
import {
  fail,
  ok,
  type ApiError,
  type ApiResult,
  type AppStatus,
  type EngineStatusEvent,
  type HealthEntry,
  type MoleculeMethod,
  type SessionInfo,
  type UserSummary,
} from "../shared/ipc";
import { RotatingLog } from "./log-rotation";
import { releaseDirs, runUpdate } from "./update-supervisor";

export const INSTANCE_ID = `local-${randomUUID().slice(0, 8)}`;
export const APP_VERSION = "0.2.0-phase-c";

export const DESIGN_PREVIEW = process.env.VITE_DESIGN_PREVIEW === "1";

const ENGINE_START_TIMEOUT_MS = 5000;
const REQUEST_TIMEOUT_MS = 15000;

const ENGINE_DOWN_MESSAGE =
  "The AAA engine is unavailable. It may have stopped or failed to start — use Restart engine on the Service Health page and try again.";
const ENGINE_MISSING_MESSAGE =
  "The AAA engine is not installed. Build the Rust engine (cargo build --release in rust/) and rebuild the app so it is copied to dist/engine/.";

function unavailableError(): ApiError {
  return {
    code: "AUTH_SERVICE_UNAVAILABLE",
    message: engineState.detail,
  };
}

interface PendingCall {
  resolve: (value: ApiResult<unknown>) => void;
  timer: NodeJS.Timeout;
}

interface EngineState {
  status: "not-started" | "starting" | "ready" | "down" | "missing";
  detail: string;
}

const engineState: EngineState = {
  status: "not-started",
  detail: "Engine not started yet.",
};

let child: ChildProcessWithoutNullStreams | null = null;
let nextId = 1;
let stdoutBuffer = "";
const pending = new Map<number, PendingCall>();
let autoRestartAttempted = false;
let statusListener: ((event: EngineStatusEvent) => void) | null = null;
let stopping = false;

/**
 * D-OBS-1: the engine's stderr pipe must be drained — an unread pipe
 * blocks the writer once its ~64 KiB buffer fills, and the logs were
 * silently discarded. Lines are appended to
 * `<userData>/logs/engine.log` (created on first use); a failure to
 * open the log never breaks the engine.
 *
 * Step 13 (D-20): the log rotates at 10 MiB and keeps 5 files
 * (`engine.log.1` … `engine.log.5`) via RotatingLog. Rotation never
 * touches the audit chain — audit lives in SQLite, not in this log.
 */
let engineLog: RotatingLog | null = null;

function engineLogLine(line: string): void {
  try {
    if (!engineLog) {
      engineLog = new RotatingLog(path.join(dataDir(), "logs"), "engine.log");
    }
    engineLog.write(line);
  } catch {
    // Logging must never break the engine.
  }
}

/**
 * Step 13 — A-D5 heartbeat/watchdog. Track A observed the engine
 * alive but not answering exactly once, never reproduced; the decided
 * mechanism is a main-process heartbeat: while the engine is ready,
 * `app.ping` is sent every HEARTBEAT_MS (default 30 s; the
 * `MOLECULE_HEARTBEAT_MS` env override exists for tests) with a 5 s
 * timeout. A missed heartbeat is treated exactly like a crash — one
 * automatic restart (which kills the wedged child first), then the
 * honest down state with a manual restart. A single wedged engine
 * can therefore never leave the UI showing stale "ready" state for
 * longer than one heartbeat interval plus the timeout.
 */
const HEARTBEAT_TIMEOUT_MS = 5000;
const HEARTBEAT_INTERVAL_MS = (() => {
  const raw = Number(process.env.MOLECULE_HEARTBEAT_MS);
  if (Number.isFinite(raw) && raw >= 1000) return Math.floor(raw);
  return 30000;
})();

let heartbeatTimer: NodeJS.Timeout | null = null;
let heartbeatInFlight = false;

/**
 * Automation Studio Phase 2 W6 (OD-18): the per-launch maintenance
 * token — 32 CSPRNG bytes minted fresh at every engine spawn (one
 * per engine lifetime; rotation = revocation). Passed to the engine
 * over an extra stdio pipe (fd 3 in the child); held in memory only
 * on both sides, never logged, persisted, or returned. The
 * maintenance tick presents it (hex) on every `workflow.recover`
 * call; the engine verifies it with a constant-time comparison
 * before any permission check. `null` when no engine is running
 * (or the token write failed — the tick path is then unavailable
 * and only the Admin session path can recover).
 */
let maintenanceToken: Buffer | null = null;

/** The current per-launch maintenance token (hex) for the
 *  self-update supervisor's engine RPCs (actor `system:update`).
 *  Never logged, persisted, or returned to the renderer. */
export function getMaintenanceTokenHex(): string | null {
  return maintenanceToken ? maintenanceToken.toString("hex") : null;
}

function startHeartbeat(): void {
  stopHeartbeat();
  heartbeatTimer = setInterval(() => {
    if (heartbeatInFlight || engineState.status !== "ready" || !child) return;
    heartbeatInFlight = true;
    void callEngineRaw("app.ping", undefined, HEARTBEAT_TIMEOUT_MS).then((res) => {
      heartbeatInFlight = false;
      if (!res.ok) {
        void handleCrash(
          "The AAA engine stopped answering its health check (heartbeat timeout).",
        );
      }
    });
  }, HEARTBEAT_INTERVAL_MS);
  // The interval must not keep the app alive on its own.
  heartbeatTimer.unref?.();
}

function stopHeartbeat(): void {
  if (heartbeatTimer !== null) {
    clearInterval(heartbeatTimer);
    heartbeatTimer = null;
  }
  heartbeatInFlight = false;
}

/**
 * Automation Studio Phase 2 W6 (OD-11/OD-16): maintenance tick.
 * While the engine is ready, `workflow.recover` is called every
 * MAINTENANCE_INTERVAL_MS (default 60 s; the
 * `MOLECULE_MAINTENANCE_MS` env override exists for tests) so
 * crashed/stale workflow instances are recovered while the app
 * runs, not only at startup. The tick classifies/quarantines only
 * — it never advances, never fires timers, never dispatches the
 * outbox (the W4 recovery path guarantees that); the one addition
 * is the checks engine's due-soak sweep (verify loop D-V7, leased
 * and idempotent) run by the engine after the recovery pass. It
 * authenticates
 * with the per-launch maintenance token (OD-18), actor
 * `system:maintenance`; no Admin needs to be logged in. A failure
 * is logged and retried on the next tick; a tick already in flight
 * is never overlapped (in-flight guard, OD-11). Stopped on
 * before-quit (via stopEngine) and on crash.
 */
const MAINTENANCE_TIMEOUT_MS = 30000;
const MAINTENANCE_INTERVAL_MS = (() => {
  const raw = Number(process.env.MOLECULE_MAINTENANCE_MS);
  if (Number.isFinite(raw) && raw >= 1000) return Math.floor(raw);
  return 60000;
})();

let maintenanceTimer: NodeJS.Timeout | null = null;
let maintenanceInFlight = false;

function maintenanceLogLine(line: string): void {
  // Same rotating log as the engine stderr lines, with a
  // [maintenance] prefix so tick failures are findable. Logging
  // must never break the engine (engineLogLine already swallows).
  engineLogLine(`[maintenance] ${line}`);
}

export function startMaintenanceTick(): void {
  stopMaintenanceTick();
  maintenanceTimer = setInterval(() => {
    if (maintenanceInFlight || engineState.status !== "ready" || !child || !maintenanceToken) return;
    maintenanceInFlight = true;
    const tokenHex = maintenanceToken.toString("hex");
    void callEngineRaw("workflow.recover", { maintenanceToken: tokenHex }, MAINTENANCE_TIMEOUT_MS).then((res) => {
      maintenanceInFlight = false;
      if (!res.ok) {
        // Failure is logged and retried on the next tick (OD-11).
        // The token is never logged.
        maintenanceLogLine(
          `maintenance tick failed: ${res.error?.code ?? "UNKNOWN"} — ${res.error?.message ?? "no detail"}`,
        );
      }
    });
  }, MAINTENANCE_INTERVAL_MS);
  // The interval must not keep the app alive on its own.
  maintenanceTimer.unref?.();
}

export function stopMaintenanceTick(): void {
  if (maintenanceTimer !== null) {
    clearInterval(maintenanceTimer);
    maintenanceTimer = null;
  }
  maintenanceInFlight = false;
}

/**
 * Forcibly stop the current engine child (SIGTERM, then SIGKILL
 * after a grace period). Used by the crash path, where the child may
 * be wedged rather than dead — a clean stdin-EOF shutdown cannot be
 * relied on there. `stopEngine` keeps its own gentler shutdown.
 */
async function terminateChild(): Promise<void> {
  const proc = child;
  child = null;
  failPendingCalls();
  if (!proc) return;
  await new Promise<void>((resolve) => {
    const done = () => resolve();
    proc.once("exit", done);
    try {
      proc.kill("SIGTERM");
    } catch {
      // Already gone.
    }
    setTimeout(() => {
      try {
        proc.kill("SIGKILL");
      } catch {
        // Already gone.
      }
      // Give SIGKILL a moment, then resolve regardless.
      setTimeout(done, 500);
    }, 1000);
  });
}

export function onEngineStatusChange(
  cb: (event: EngineStatusEvent) => void,
): void {
  statusListener = cb;
}

function emitStatus(): void {
  statusListener?.({
    available: engineState.status === "ready",
    detail: engineState.detail,
  });
}

function setState(status: EngineState["status"], detail: string): void {
  engineState.status = status;
  engineState.detail = detail;
  emitStatus();
}

function resolveEnginePath(): string | null {
  const override = process.env.MOLECULE_ENGINE_PATH;
  if (override && existsSync(override)) return override;
  // Self-update #35 (Q6): after a self-update promotes a release,
  // the active release lives in `<dataDir>/releases/current` — its
  // engine binary wins over the repo/packaged one, so the next
  // start runs the promoted release. (On the first update there is
  // no `current` yet and the repo/packaged binary is used.)
  const currentEngine = path.join(
    releaseDirs(dataDir()).current,
    "rust",
    "target",
    "release",
    "molecule-engine",
  );
  if (existsSync(currentEngine)) return currentEngine;
  const candidates = [
    // Production: copied next to the built main process (dist/engine/).
    path.join(__dirname, "..", "engine", "molecule-engine"),
    // Dev: built Rust binary in the repo.
    path.join(app.getAppPath(), "rust", "target", "release", "molecule-engine"),
    // Production fallback if the app path is the repo root.
    path.join(app.getAppPath(), "dist", "engine", "molecule-engine"),
  ];
  for (const candidate of candidates) {
    if (existsSync(candidate)) return candidate;
  }
  return null;
}

export function dataDir(): string {
  return (
    process.env.MOLECULE_DATA_DIR || app.getPath("userData")
  );
}

function failPendingCalls(): void {
  for (const [, call] of pending) {
    clearTimeout(call.timer);
    call.resolve(fail("AUTH_SERVICE_UNAVAILABLE", engineState.detail));
  }
  pending.clear();
}

function handleEngineLine(line: string): void {
  if (!line.trim()) return;
  let parsed: unknown;
  try {
    parsed = JSON.parse(line);
  } catch {
    // A non-JSON line from the engine is ignored; it must never be
    // treated as a response. (Engine stdout is a protocol channel.)
    return;
  }
  if (
    typeof parsed !== "object" ||
    parsed === null ||
    (parsed as { jsonrpc?: unknown }).jsonrpc !== "2.0"
  ) {
    return;
  }
  const id = (parsed as { id?: unknown }).id;
  if (typeof id !== "number") return;
  const call = pending.get(id);
  if (!call) return;
  pending.delete(id);
  clearTimeout(call.timer);
  const response = parsed as {
    result?: unknown;
    error?: { code?: unknown; message?: unknown };
  };
  if (response.error !== undefined) {
    const message =
      typeof response.error.message === "string"
        ? response.error.message
        : "Engine request failed.";
    call.resolve(fail("UNKNOWN", message));
    return;
  }
  const result = response.result as ApiResult<unknown> | undefined;
  if (
    result &&
    typeof result === "object" &&
    "ok" in result &&
    "apiVersion" in result
  ) {
    call.resolve(result);
    return;
  }
  // Tolerate a bare payload (no ApiResult envelope): wrap it as ok.
  // This keeps the bridge working if the engine returns raw data.
  call.resolve(ok(result ?? null));
}

function spawnEngine(extraEnv: Record<string, string> = {}): ChildProcessWithoutNullStreams | null {
  const binary = resolveEnginePath();
  if (!binary) {
    setState("missing", ENGINE_MISSING_MESSAGE);
    return null;
  }
  // Automation Studio Phase 2 W6 (OD-18): mint a fresh per-launch
  // maintenance token (32 CSPRNG bytes) for this engine lifetime.
  // It is passed to the child over an extra stdio pipe (fd 3) and
  // is never logged, persisted, or returned.
  maintenanceToken = randomBytes(32);
  const proc = spawn(binary, [], {
    stdio: ["pipe", "pipe", "pipe", "pipe"],
    env: {
      ...process.env,
      MOLECULE_DATA_DIR: dataDir(),
      // Self-update #35 (Q2): the supervisor passes
      // `MOLECULE_START_MAINTENANCE=1` when it spawns a candidate
      // (or rollback-restarted) engine that must not accept work
      // until it is promoted.
      ...extraEnv,
    },
  });
  // Hand the token to the child over fd 3, then close the write end
  // (the child reads exactly 32 bytes, then sees EOF). If the write
  // fails the tick path is unavailable — clear the token so it is
  // never presented to a different engine lifetime.
  const tokenPipe = proc.stdio[3];
  if (tokenPipe && "write" in tokenPipe && "end" in tokenPipe) {
    try {
      (tokenPipe as NodeJS.WritableStream).write(maintenanceToken);
      (tokenPipe as NodeJS.WritableStream).end();
    } catch {
      maintenanceToken = null;
    }
  } else {
    maintenanceToken = null;
  }
  proc.stdout.setEncoding("utf8");
  proc.stdout.on("data", (chunk: string) => {
    stdoutBuffer += chunk;
    let newline = stdoutBuffer.indexOf("\n");
    while (newline >= 0) {
      const line = stdoutBuffer.slice(0, newline);
      stdoutBuffer = stdoutBuffer.slice(newline + 1);
      handleEngineLine(line);
      newline = stdoutBuffer.indexOf("\n");
    }
  });
  // D-OBS-1: drain stderr to the engine log (never let the pipe fill).
  proc.stderr.setEncoding("utf8");
  proc.stderr.on("data", (chunk: string) => {
    engineLogLine(chunk);
  });
  proc.on("error", () => {
    if (child !== proc) return;
    child = null;
    failPendingCalls();
    void handleCrash("The AAA engine failed to start.");
  });
  proc.on("exit", (code) => {
    if (child !== proc) return;
    child = null;
    failPendingCalls();
    if (stopping) {
      setState("down", "Engine stopped.");
      return;
    }
    void handleCrash(
      `The AAA engine stopped unexpectedly${typeof code === "number" ? ` (exit code ${code})` : ""}.`,
    );
  });
  return proc;
}

async function handleCrash(detail: string): Promise<void> {
  // A crash (or a wedged engine found by the heartbeat) stops the
  // heartbeat first: the restart below re-arms it on success.
  // The maintenance tick stops with it (W6/OD-11) and is re-armed
  // by startEngine on a successful restart.
  stopHeartbeat();
  stopMaintenanceTick();
  if (!autoRestartAttempted) {
    autoRestartAttempted = true;
    setState("down", `${detail} Restarting the engine…`);
    // The child may be wedged rather than dead — kill it before
    // spawning a replacement, or the new engine can never start.
    await terminateChild();
    const started = await startEngine();
    if (!started) {
      setState(
        "down",
        `${detail} Automatic restart failed. ${ENGINE_DOWN_MESSAGE}`,
      );
    }
    return;
  }
  await terminateChild();
  setState("down", `${detail} ${ENGINE_DOWN_MESSAGE}`);
}

/** Start the engine (no-op in design preview, where no engine exists). */
export async function startEngine(extraEnv: Record<string, string> = {}): Promise<boolean> {
  if (DESIGN_PREVIEW) return false;
  if (child) return engineState.status === "ready";
  if (engineState.status === "starting") return false;
  setState("starting", "Starting the AAA engine…");
  child = spawnEngine(extraEnv);
  if (!child) return false;
  // Health check: app.ping within the 5 s startup budget.
  const ping = await callEngineRaw("app.ping", undefined, ENGINE_START_TIMEOUT_MS);
  if (!ping.ok) {
    // The child may be wedged rather than dead — terminate it
    // before reporting down, so no stray process is left behind.
    await terminateChild();
    setState("down", `The AAA engine did not answer its health check. ${ENGINE_DOWN_MESSAGE}`);
    return false;
  }
  setState("ready", "Engine running.");
  startHeartbeat();
  // Automation Studio Phase 2 W6 (OD-11): the maintenance tick
  // runs while the engine is ready; stopped on before-quit (via
  // stopEngine) and on crash (via handleCrash).
  startMaintenanceTick();
  return true;
}

/** Stop the engine cleanly (stdin EOF, then SIGTERM). */
export async function stopEngine(): Promise<void> {
  stopping = true;
  stopHeartbeat();
  stopMaintenanceTick();
  // The token dies with this engine lifetime (OD-18: rotation =
  // revocation) — never present it to a later engine.
  maintenanceToken = null;
  const proc = child;
  child = null;
  failPendingCalls();
  if (!proc) return;
  await new Promise<void>((resolve) => {
    const done = () => resolve();
    proc.once("exit", done);
    try {
      proc.stdin.end();
    } catch {
      // stdin already closed.
    }
    setTimeout(() => {
      try {
        proc.kill("SIGTERM");
      } catch {
        // Already gone.
      }
      // Give SIGTERM a moment, then resolve regardless of the exit event.
      setTimeout(done, 500);
    }, 1000);
  });
  setState("down", "Engine stopped.");
  stopping = false;
}

function callEngineRaw(
  method: string,
  params: Record<string, unknown> | undefined,
  timeoutMs: number,
): Promise<ApiResult<unknown>> {
  return new Promise((resolve) => {
    if (!child || engineState.status !== "ready") {
      // During startup the ping call is allowed while state is "starting".
      if (!(method === "app.ping" && child)) {
        resolve(fail("AUTH_SERVICE_UNAVAILABLE", engineState.detail));
        return;
      }
    }
    const proc = child;
    if (!proc) {
      resolve(fail("AUTH_SERVICE_UNAVAILABLE", engineState.detail));
      return;
    }
    const id = nextId++;
    const timer = setTimeout(() => {
      pending.delete(id);
      resolve(
        fail(
          "UNKNOWN",
          "The AAA engine did not answer in time. Try again; if the problem persists, restart the engine from the Service Health page.",
        ),
      );
    }, timeoutMs);
    pending.set(id, { resolve, timer });
    try {
      proc.stdin.write(
        JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n",
      );
    } catch {
      pending.delete(id);
      clearTimeout(timer);
      resolve(fail("AUTH_SERVICE_UNAVAILABLE", engineState.detail));
    }
  });
}

async function callEngine(
  method: string,
  params: Record<string, unknown> | undefined,
): Promise<ApiResult<unknown>> {
  if (DESIGN_PREVIEW) return previewResult(method);
  if (engineState.status !== "ready" || !child) {
    return fail("AUTH_SERVICE_UNAVAILABLE", engineState.detail);
  }
  return callEngineRaw(method, params, REQUEST_TIMEOUT_MS);
}

/** Self-update #35: the supervisor's RPC channel. Unlike
 *  `callEngine` it does not require the engine state to be
 *  `ready` — the supervisor manages the lifecycle explicitly
 *  (it calls `update.prepare` on the old engine, `update.health`
 *  on the new engine while it is starting, and
 *  `update.record_outcome` on whichever engine is current). It
 *  still requires a live child process; with none, it fails
 *  honestly instead of hanging. */
export async function callEngineDirect(
  method: string,
  params: Record<string, unknown> | undefined,
  timeoutMs: number,
): Promise<ApiResult<unknown>> {
  if (DESIGN_PREVIEW) return previewResult(method);
  if (!child) {
    return fail("AUTH_SERVICE_UNAVAILABLE", engineState.detail);
  }
  return callEngineRaw(method, params, timeoutMs);
}

/** Honest stub answers for design-preview mode only: no engine is
 *  spawned, so auth is unavailable and every collection is empty /
 *  not-configured. Nothing fakes a login, session, or service. */
function previewResult(method: string): ApiResult<unknown> {
  switch (method) {
    case "app.getStatus": {
      const status: AppStatus = {
        apiVersion: "1",
        appVersion: APP_VERSION,
        instanceId: INSTANCE_ID,
        backendAvailable: false,
        firstAdminRequired: false,
        designPreview: true,
      };
      return ok(status);
    }
    case "auth.login":
    case "auth.mfaChallenge":
    case "auth.setupFirstAdmin":
    case "auth.changePassword":
    case "auth.setupMfa":
    case "auth.verifyMfaSetup":
    case "auth.regenerateRecoveryCodes":
    case "auth.me":
    case "auth.adminResetPassword":
    case "auth.adminResetMfa":
      return fail(
        "AUTH_SERVICE_UNAVAILABLE",
        "Authentication service unavailable — design preview has no backend.",
      );
    case "users.delete":
    case "aaa.securityEvents.acknowledge":
      return fail(
        "AUTH_SERVICE_UNAVAILABLE",
        "Service unavailable — design preview has no backend.",
      );
    case "auth.logout":
      return ok(null);
    case "app.restartEngine":
      return fail(
        "AUTH_SERVICE_UNAVAILABLE",
        "No engine is running in design preview mode.",
      );
    case "health.list": {
      const now = new Date().toISOString();
      const entries: HealthEntry[] = [
        { service: "Rust AAA engine", state: "not-configured", detail: "Design preview — no backend", lastCheckedAt: now },
        { service: "TACACS+ service", state: "not-configured", detail: "Not configured", lastCheckedAt: now },
        { service: "RADIUS service", state: "not-configured", detail: "Not configured", lastCheckedAt: now },
        { service: "Local database (SQLite)", state: "not-configured", detail: "No database created yet", lastCheckedAt: now },
        { service: "Secret storage (OS credential store)", state: "unavailable", detail: "No backend to check", lastCheckedAt: now },
      ];
      return ok(entries);
    }
    case "users.list":
    case "sessions.list":
    case "audit.list":
    case "roles.list":
    case "aaa.policies.list":
    case "aaa.approvals.list":
    case "aaa.tacacs.listClients":
    case "aaa.tacacs.listAccounting":
    case "aaa.radius.listClients":
    case "aaa.radius.listAccounting":
    case "aaa.groups.list":
    case "aaa.accounting.list":
    case "aaa.accessDecisions.list":
    case "aaa.securityEvents.list":
    case "aaa.secrets.list":
      return ok([]);
    case "audit.verifyChain":
      return ok({
        valid: false,
        checked: 0,
        brokenAt: null,
        detail: "No audit records: design preview has no backend.",
      });
    case "policies.getAuth":
      return fail("NOT_CONFIGURED", "No authentication policy is configured — design preview has no backend.");
    case "aaa.tacacs.getConfig":
    case "aaa.radius.getConfig":
    case "settings.get":
      return fail("NOT_CONFIGURED", "Not configured — design preview has no backend.");
    default:
      return fail("UNKNOWN", "Unknown method");
  }
}

/** Status is answered by main, merging engine state with local facts. */
async function getStatus(): Promise<ApiResult<AppStatus>> {
  if (DESIGN_PREVIEW) return previewResult("app.getStatus") as ApiResult<AppStatus>;
  if (engineState.status !== "ready" || !child) {
    return ok<AppStatus>({
      apiVersion: "1",
      appVersion: APP_VERSION,
      instanceId: INSTANCE_ID,
      backendAvailable: false,
      firstAdminRequired: false,
      designPreview: false,
    });
  }
  const res = await callEngineRaw("app.getStatus", undefined, REQUEST_TIMEOUT_MS);
  if (res.ok) {
    const data = res.data as Partial<AppStatus>;
    return ok<AppStatus>({
      apiVersion: "1",
      appVersion: APP_VERSION,
      // Prefer the engine's instance id (stable per data dir) over the
      // per-launch local fallback.
      instanceId:
        typeof data.instanceId === "string" && data.instanceId
          ? data.instanceId
          : INSTANCE_ID,
      backendAvailable: true,
      firstAdminRequired: data.firstAdminRequired === true,
      designPreview: false,
    });
  }
  // The engine answered ping but does not implement app.getStatus:
  // report it as available and let login surface FIRST_ADMIN_REQUIRED.
  return ok<AppStatus>({
    apiVersion: "1",
    appVersion: APP_VERSION,
    instanceId: INSTANCE_ID,
    backendAvailable: true,
    firstAdminRequired: false,
    designPreview: false,
  });
}

async function restartEngine(): Promise<ApiResult<null>> {
  if (DESIGN_PREVIEW) {
    return fail(
      "AUTH_SERVICE_UNAVAILABLE",
      "No engine is running in design preview mode.",
    );
  }
  autoRestartAttempted = false;
  await stopEngine();
  const started = await startEngine();
  if (!started) {
    return fail("AUTH_SERVICE_UNAVAILABLE", engineState.detail);
  }
  return ok(null);
}

/** The engine's AuthPolicy wire shape is snake_case on read
 *  (`policies.getAuth` returns the serde struct); the renderer uses
 *  camelCase. Translate on read. On write the engine reads camelCase
 *  fields, so `policies.setAuth` is sent as-is (see ipc.ts). */
function authPolicyFromWire(wire: Record<string, unknown>): Record<string, unknown> {
  return {
    minPasswordLength: wire.min_password_length ?? wire.minPasswordLength,
    lockoutThreshold: wire.lockout_threshold ?? wire.lockoutThreshold,
    lockoutMinutes: wire.lockout_minutes ?? wire.lockoutMinutes,
    sessionIdleMinutes: wire.session_idle_minutes ?? wire.sessionIdleMinutes,
    sessionAbsoluteHours: wire.session_absolute_hours ?? wire.sessionAbsoluteHours,
    mfaRequiredRoles: wire.mfa_required_roles ?? wire.mfaRequiredRoles,
    recoveryCodesCount: wire.recovery_codes_count ?? wire.recoveryCodesCount,
  };
}

/** The engine stores settings as free-form `key → JSON value` rows;
 *  the renderer works with one `AppSettings` object. Translate both
 *  ways. Only the three keys below are mapped; anything else the
 *  engine stores (e.g. `auth_policy`) is left alone. */
const SETTING_KEYS: [string, string][] = [
  ["instance_name", "instanceName"],
  ["audit_retention_days", "auditRetentionDays"],
  ["log_level", "logLevel"],
];

function appSettingsFromWire(wire: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {
    instanceName: "Molecule",
    auditRetentionDays: 365,
    logLevel: "info",
  };
  for (const [wireKey, camelKey] of SETTING_KEYS) {
    if (wire[wireKey] !== undefined) out[camelKey] = wire[wireKey];
  }
  return out;
}

async function setAppSettings(
  params: Record<string, unknown>,
): Promise<ApiResult<unknown>> {
  let last: ApiResult<unknown> = ok(null);
  for (const [wireKey, camelKey] of SETTING_KEYS) {
    if (params[camelKey] === undefined) continue;
    last = await callEngine("settings.set", {
      sessionId: params.sessionId,
      key: wireKey,
      value: params[camelKey],
    });
    if (!last.ok) return last;
  }
  const getRes = await callEngine("settings.get", {
    sessionId: params.sessionId,
  });
  if (getRes.ok && getRes.data && typeof getRes.data === "object") {
    return ok(appSettingsFromWire(getRes.data as Record<string, unknown>));
  }
  return getRes;
}

/** Methods whose engine payload is a bare `{<verb>: true}` object
 *  that the renderer contract models as `null`. Normalised here so
 *  the preload/api `null` types are truthful. */
const NULL_RESULT_METHODS = new Set([
  "auth.adminResetPassword",
  "auth.adminResetMfa",
  "users.delete",
  "users.revokeSessions",
  "roles.delete",
  "sessions.revoke",
  "sessions.revokeAll",
  "aaa.groups.delete",
  "aaa.secrets.rotate",
  "aaa.secrets.delete",
  "aaa.tacacs.disableClient",
  "aaa.radius.disableClient",
]);

export function engineUnavailableError(): ApiError {
  return unavailableError();
}

export async function handleMethod(
  method: MoleculeMethod,
  params: Record<string, unknown> | undefined,
): Promise<ApiResult<unknown>> {
  switch (method) {
    case "app.getStatus":
      return getStatus();
    case "app.restartEngine":
      return restartEngine();
    case "app.updateRun": {
      // Self-update #35 (Q7): the supervisor run. Admin-only —
      // verify the caller's session holds `update:admin` before
      // starting (the engine RPCs the supervisor drives enforce
      // it again, via the per-launch maintenance token). The
      // supervisor itself is not verified end to end here (its
      // clone → build → handover → restart → health → promote flow
      // needs a live Fedora host run); `update.check` /
      // `update.prepare` / `update.status` are the safe on-demand
      // entry points and work without starting a run.
      if (DESIGN_PREVIEW) {
        return fail(
          "AUTH_SERVICE_UNAVAILABLE",
          "Self-update is unavailable in design preview mode (no backend).",
        );
      }
      const sessionId = typeof params?.sessionId === "string" ? params.sessionId : "";
      if (!sessionId) {
        return fail("PERMISSION_DENIED", "A signed-in Admin session is required to run a self-update.");
      }
      const me = await callEngine("auth.me", { sessionId });
      if (!me.ok || !me.data || typeof me.data !== "object") {
        return fail("PERMISSION_DENIED", "A signed-in Admin session is required to run a self-update.");
      }
      const permissions = (me.data as { permissions?: unknown }).permissions;
      if (!Array.isArray(permissions) || !permissions.includes("update:admin")) {
        return fail("PERMISSION_DENIED", "Only an Admin (update:admin) can run a self-update.");
      }
      return runUpdate(
        {
          getMaintenanceTokenHex,
          stopMaintenanceTick,
          startMaintenanceTick,
          stopEngine,
          startEngine,
          callEngineDirect,
          dataDir,
        },
        {
          tag: typeof params?.tag === "string" ? params.tag : undefined,
          operationId: typeof params?.operationId === "string" ? params.operationId : undefined,
        },
      );
    }
    case "policies.getAuth": {
      if (DESIGN_PREVIEW) return previewResult(method);
      const res = await callEngine(method, params);
      if (res.ok && res.data && typeof res.data === "object") {
        return ok(authPolicyFromWire(res.data as Record<string, unknown>));
      }
      return res;
    }
    case "policies.setAuth": {
      if (DESIGN_PREVIEW) return previewResult(method);
      // The engine reads camelCase fields on set — send as-is.
      const res = await callEngine(method, params);
      if (res.ok && res.data && typeof res.data === "object") {
        return ok(authPolicyFromWire(res.data as Record<string, unknown>));
      }
      return res;
    }
    case "sessions.revoke": {
      if (DESIGN_PREVIEW) return previewResult(method);
      // The engine takes the target as `id` (session id or token hash).
      const { targetSessionId, ...rest } = params ?? {};
      return callEngine(method, { ...rest, id: targetSessionId });
    }
    case "settings.get": {
      if (DESIGN_PREVIEW) return previewResult(method);
      const res = await callEngine(method, params);
      if (res.ok && res.data && typeof res.data === "object") {
        return ok(appSettingsFromWire(res.data as Record<string, unknown>));
      }
      return res;
    }
    case "settings.set": {
      if (DESIGN_PREVIEW) return previewResult(method);
      return setAppSettings(params ?? {});
    }
    case "audit.verifyChain": {
      if (DESIGN_PREVIEW) return previewResult(method);
      const res = await callEngine(method, params);
      if (res.ok && res.data && typeof res.data === "object") {
        const wire = res.data as {
          valid?: boolean;
          checked?: number;
          firstBadId?: string | null;
        };
        return ok({
          valid: wire.valid === true,
          checked: typeof wire.checked === "number" ? wire.checked : 0,
          brokenAt: wire.firstBadId ?? null,
          detail:
            wire.valid === true
              ? "Audit chain verified: no breaks found."
              : wire.firstBadId
                ? `Audit chain broken at record ${wire.firstBadId}.`
                : "Audit chain verification failed.",
        });
      }
      return res;
    }
    case "aaa.tacacs.addClient":
    case "aaa.radius.addClient": {
      if (DESIGN_PREVIEW) return previewResult(method);
      // The engine takes the client secret as `secret`.
      const { sharedSecret, ...rest } = params ?? {};
      return callEngine(method, {
        ...rest,
        ...(sharedSecret !== undefined ? { secret: sharedSecret } : {}),
      });
    }
    case "auth.changePassword": {
      if (DESIGN_PREVIEW) return previewResult(method);
      // Step 13: two shapes — `{"changed": true}` on the full-session
      // path (normalised to null, as the renderer contract models
      // it), and a LoginResponse on the pending password-change path
      // (new session or fresh MFA pending session), which must pass
      // through untouched so the login flow can complete.
      const res = await callEngine(method, params);
      if (res.ok && res.data && typeof res.data === "object") {
        const data = res.data as Record<string, unknown>;
        if (data.changed === true) return ok(null);
      }
      return res;
    }
    case "auth.logout": {
      // Logout must succeed locally even if the engine is down: the
      // renderer clears its in-memory session regardless.
      if (!DESIGN_PREVIEW && child && engineState.status === "ready") {
        const res = await callEngineRaw("auth.logout", params, REQUEST_TIMEOUT_MS);
        if (res.ok) return ok(null);
        return ok(null);
      }
      return ok(null);
    }
    case "health.list": {
      if (DESIGN_PREVIEW) return previewResult(method);
      if (engineState.status !== "ready" || !child) {
        const now = new Date().toISOString();
        const entries: HealthEntry[] = [
          { service: "Rust AAA engine", state: "unavailable", detail: engineState.detail, lastCheckedAt: now },
          { service: "TACACS+ service", state: "unavailable", detail: "Unavailable — the AAA engine is down", lastCheckedAt: now },
          { service: "RADIUS service", state: "unavailable", detail: "Unavailable — the AAA engine is down", lastCheckedAt: now },
          { service: "Local database (SQLite)", state: "unavailable", detail: "Unavailable — the AAA engine is down", lastCheckedAt: now },
          { service: "Secret storage (OS credential store)", state: "unavailable", detail: "Unavailable — the AAA engine is down", lastCheckedAt: now },
        ];
        return ok(entries);
      }
      return callEngine("health.list", params);
    }
    default: {
      if (DESIGN_PREVIEW) return previewResult(method);
      const res = await callEngine(method, params);
      if (res.ok && NULL_RESULT_METHODS.has(method)) return ok(null);
      return res;
    }
  }
}

// Re-exported for tests / diagnostics; keeps the unused-import check honest.
export type { SessionInfo, UserSummary };
