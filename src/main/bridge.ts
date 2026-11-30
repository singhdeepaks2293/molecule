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
 * - Design-preview mode (`VITE_DESIGN_PREVIEW=1`) does NOT spawn the
 *   engine: the bridge answers with the old honest stub behaviour so
 *   the screens can be visually reviewed without a backend.
 */
import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { randomUUID } from "node:crypto";
import {
  createWriteStream,
  existsSync,
  mkdirSync,
  type WriteStream,
} from "node:fs";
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
 */
let engineLogStream: WriteStream | null = null;
let engineLogFailed = false;

function engineLogLine(line: string): void {
  if (engineLogFailed) return;
  try {
    if (!engineLogStream) {
      const dir = path.join(dataDir(), "logs");
      mkdirSync(dir, { recursive: true });
      engineLogStream = createWriteStream(path.join(dir, "engine.log"), {
        flags: "a",
      });
      engineLogStream.on("error", () => {
        engineLogFailed = true;
      });
    }
    engineLogStream.write(line.endsWith("\n") ? line : `${line}\n`);
  } catch {
    engineLogFailed = true;
  }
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

function dataDir(): string {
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

function spawnEngine(): ChildProcessWithoutNullStreams | null {
  const binary = resolveEnginePath();
  if (!binary) {
    setState("missing", ENGINE_MISSING_MESSAGE);
    return null;
  }
  const proc = spawn(binary, [], {
    stdio: ["pipe", "pipe", "pipe"],
    env: {
      ...process.env,
      MOLECULE_DATA_DIR: dataDir(),
    },
  });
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
    handleCrash("The AAA engine failed to start.");
  });
  proc.on("exit", (code) => {
    if (child !== proc) return;
    child = null;
    failPendingCalls();
    if (stopping) {
      setState("down", "Engine stopped.");
      return;
    }
    handleCrash(
      `The AAA engine stopped unexpectedly${typeof code === "number" ? ` (exit code ${code})` : ""}.`,
    );
  });
  return proc;
}

function handleCrash(detail: string): void {
  if (!autoRestartAttempted) {
    autoRestartAttempted = true;
    setState("down", `${detail} Restarting the engine…`);
    void startEngine().then((started) => {
      if (!started) {
        setState(
          "down",
          `${detail} Automatic restart failed. ${ENGINE_DOWN_MESSAGE}`,
        );
      }
    });
    return;
  }
  setState("down", `${detail} ${ENGINE_DOWN_MESSAGE}`);
}

/** Start the engine (no-op in design preview, where no engine exists). */
export async function startEngine(): Promise<boolean> {
  if (DESIGN_PREVIEW) return false;
  if (child) return engineState.status === "ready";
  if (engineState.status === "starting") return false;
  setState("starting", "Starting the AAA engine…");
  child = spawnEngine();
  if (!child) return false;
  // Health check: app.ping within the 5 s startup budget.
  const ping = await callEngineRaw("app.ping", undefined, ENGINE_START_TIMEOUT_MS);
  if (!ping.ok) {
    try {
      child.kill("SIGTERM");
    } catch {
      // Already gone; the exit handler reports it.
    }
    child = null;
    setState("down", `The AAA engine did not answer its health check. ${ENGINE_DOWN_MESSAGE}`);
    return false;
  }
  setState("ready", "Engine running.");
  return true;
}

/** Stop the engine cleanly (stdin EOF, then SIGTERM). */
export async function stopEngine(): Promise<void> {
  stopping = true;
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
      return fail(
        "AUTH_SERVICE_UNAVAILABLE",
        "Authentication service unavailable — design preview has no backend.",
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
  "auth.changePassword",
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
