/**
 * Self-update supervisor (GitHub issue #35).
 *
 * Staged self-update with exclusive engine handover and rollback —
 * NOT true blue-green (agreed design,
 * ~/workspace/mol-update-button-design-agreement.md).
 *
 * The supervisor runs in the Electron main process and drives the
 * whole update:
 *   prepare (engine RPC, Admin or maintenance token) → clone the
 *   candidate into `releases/staged` (never touch the running
 *   release) → build it (`npm ci` → `npm run build` → `cargo build
 *   --release`) → preflight (disk space, backup readiness) →
 *   maintenance handover (maintenance mode → drain → release the W4
 *   lease → stop the old engine, confirm exit) → verified SQLite
 *   backup (`--verify-db`) → swap the release dirs
 *   (`staged` → `current`, old `current` → `previous`) → start the
 *   new engine with `MOLECULE_START_MAINTENANCE=1` → poll
 *   `update.health` to the 60 s / 120 s deadline → promote (exit
 *   maintenance mode, resume work, relaunch the app from `current`)
 *   or roll back via `update.rollback_decision`.
 *
 * Design constraints honoured here:
 * - Q1: native first (Fedora `npm start`). A managed install
 *   (packaged app, no source checkout) is refused — the updater
 *   only runs from a source checkout (`app.getAppPath()` with a
 *   `.git` dir + `package.json`). Docker Compose is Phase 2 (a
 *   separate adapter, not built here).
 * - Q2: explicit cooperative handover. Lease expiry is crash
 *   recovery only, never the planned handover path. The maintenance
 *   tick is stopped before the handover so it cannot interfere
 *   with the drain.
 * - Q3: migrate only after the old engine has shut down + a
 *   verified SQLite backup. A backup is NOT a general rollback
 *   mechanism — it is restored only when the candidate never
 *   accepted writes AND the previous release cannot open the
 *   migrated schema (the `update.rollback_decision` rule).
 * - Q4: supervisor-controlled process replacement, NO reverse
 *   proxy. The engine process is replaced; the Electron shell is
 *   relaunched from the new `current` release after promotion
 *   (the renderer re-reads `update.status` on reload and shows
 *   the promoted outcome).
 * - Q5: component-aware classification comes from the release
 *   manifest (`update.prepare`); the supervisor uses
 *   `longStartup` for the health deadline.
 * - Q6: layered health checks (`update.health`), 60 s ordinary /
 *   120 s declared-longer deadline, versioned release dirs, the
 *   previous release retained (grace period: it is kept, not
 *   deleted, so a rollback stays possible).
 * - Q7: Admin-only (the `app.updateRun` entry point verifies the
 *   caller's session is Admin before starting; the engine RPCs
 *   additionally enforce `update:admin` or the per-launch
 *   maintenance token). Fixed remote + main branch + fast-forward
 *   validation + tag pinning are enforced by `update.prepare`.
 *   Signed releases are NOT mandatory for Phase 1 — the updater
 *   must NOT claim verification it does not perform.
 *
 * The supervisor is deliberately NOT verified end to end here:
 * the clone → build → handover → restart → health → promote flow
 * needs a live Fedora host run. `npm run typecheck` + `npm run
 * build` verify it compiles; the engine RPCs it drives are covered
 * by `rust/tests/update_tests.rs`.
 */

import { app } from "electron";
import { execFile } from "node:child_process";
import { cp, mkdir, rename, rm, symlink } from "node:fs/promises";
import { existsSync } from "node:fs";
import path from "node:path";
import {
  fail,
  ok,
  type ApiResult,
  type ReleaseManifest,
  type UpdateOperation,
  type UpdateRunResult,
} from "../shared/ipc";

/** Health-check deadline for an ordinary engine startup (Q6). */
export const HEALTH_TIMEOUT_SECS = 60;
/** Health-check deadline where the release declares longer
 *  migration/startup work (Q6, manifest `longStartup`). */
export const HEALTH_TIMEOUT_LONG_SECS = 120;
/** Health polling interval for the supervisor (Q6). */
export const HEALTH_POLL_INTERVAL_SECS = 2;
/** Grace period after a successful takeover (Q6, adopted from
 *  Qwen): the previous release is retained this long (in practice
 *  Phase 1 retains it until the next update, which is more
 *  conservative than deleting it after the grace period). */
export const GRACE_SECS = 300;
/** Timeout for a single `git` / build invocation. A build that
 *  takes longer than this is treated as failed (the candidate is
 *  discarded, the old engine untouched). */
export const COMMAND_TIMEOUT_MS = 10 * 60 * 1000;
/** How long to wait for workflows to drain before deferring the
 *  update (never terminate a workflow mid-operation). */
export const DRAIN_TIMEOUT_MS = 5 * 60 * 1000;
/** How long to wait for the old engine process to exit after it
 *  is stopped (before SIGKILL). */
export const ENGINE_STOP_TIMEOUT_MS = 10 * 1000;

export interface UpdateSupervisorDeps {
  /** The current per-launch maintenance token (hex), or null when
   *  no engine is running. Never logged or returned. */
  getMaintenanceTokenHex(): string | null;
  stopMaintenanceTick(): void;
  startMaintenanceTick(): void;
  stopEngine(): Promise<void>;
  /** Start the engine, optionally with extra env vars (the
   *  supervisor passes `MOLECULE_START_MAINTENANCE=1` for a
   *  candidate / rollback-restarted engine). */
  startEngine(extraEnv?: Record<string, string>): Promise<boolean>;
  /** Send one RPC to the current engine child, bypassing the
   *  bridge's ready-state gate (the supervisor manages the
   *  lifecycle explicitly). */
  callEngineDirect(
    method: string,
    params: Record<string, unknown> | undefined,
    timeoutMs: number,
  ): Promise<ApiResult<unknown>>;
  /** The app data dir (`MOLECULE_DATA_DIR` or `userData`). */
  dataDir(): string;
}

let updateRunning = false;

/** The release dirs under the data dir (Q6). */
export function releaseDirs(dataDir: string): {
  root: string;
  current: string;
  previous: string;
  staged: string;
} {
  const root = path.join(dataDir, "releases");
  return {
    root,
    current: path.join(root, "current"),
    previous: path.join(root, "previous"),
    staged: path.join(root, "staged"),
  };
}

/** Managed-install detection (Q1): the updater only runs from a
 *  source checkout (native `npm start`). A packaged app has no
 *  `.git` dir and no repo `package.json` at its app path, so there
 *  is no candidate to clone into and no release to swap — refuse
 *  with a clear message instead of guessing. */
export function resolveRepoDir(): { ok: true; dir: string } | { ok: false; reason: string } {
  const dir = app.getAppPath();
  if (!existsSync(path.join(dir, ".git"))) {
    return {
      ok: false,
      reason:
        "Self-update is only supported from a source checkout (native `npm start`); this looks like a managed install (no .git directory at the app path). Run the app from the Molecule repository to update it.",
    };
  }
  if (!existsSync(path.join(dir, "package.json"))) {
    return {
      ok: false,
      reason:
        "Self-update is only supported from a source checkout (native `npm start`); no package.json at the app path.",
    };
  }
  return { ok: true, dir };
}

function runCommand(
  command: string,
  args: string[],
  cwd: string,
  timeoutMs: number,
): Promise<{ stdout: string; stderr: string }> {
  return new Promise((resolve, reject) => {
    execFile(command, args, { cwd, timeout: timeoutMs }, (error, stdout, stderr) => {
      if (error) {
        const err = error as NodeJS.ErrnoException & { code?: unknown };
        reject(
          new Error(
            `${command} ${args.join(" ")} failed in ${cwd}: ${String(err.message ?? err)}${stderr ? `\n${stderr}` : ""}`,
          ),
        );
        return;
      }
      resolve({ stdout: String(stdout), stderr: String(stderr) });
    });
  });
}

async function diskFreeBytes(dir: string): Promise<number> {
  try {
    // `statfs` is not in Node's stdlib; use `df` (Linux-only, and
    // this app is Linux-only) as the preflight disk check.
    const { stdout } = await runCommand("df", ["--output=avail", "-B1", dir], dir, 10_000);
    const lines = stdout.trim().split("\n");
    const avail = Number(lines[lines.length - 1]?.trim());
    return Number.isFinite(avail) ? avail : 0;
  } catch {
    return 0;
  }
}

/** The engine RPCs the supervisor drives, all with the per-launch
 *  maintenance token (actor `system:update`). The token is never
 *  logged, persisted, or returned. */
async function engineCall(
  deps: UpdateSupervisorDeps,
  method: string,
  params: Record<string, unknown>,
  timeoutMs = 30_000,
): Promise<Record<string, unknown>> {
  const token = deps.getMaintenanceTokenHex();
  if (!token) {
    throw new Error(`Cannot call ${method}: no maintenance token (no engine running)`);
  }
  const res = await deps.callEngineDirect(method, { ...params, maintenanceToken: token }, timeoutMs);
  if (!res.ok) {
    throw new Error(`${method} failed: ${res.error.code} — ${res.error.message}`);
  }
  return res.data as Record<string, unknown>;
}

function opOf(data: Record<string, unknown>): UpdateOperation {
  return data.operation as UpdateOperation;
}

/** Relaunch the Electron shell from the new `current` release
 *  after promotion. Deferred by a short delay so the `app.updateRun`
 *  IPC response reaches the renderer first (it shows "Update
 *  installed — restarting…"); on reload the renderer re-reads
 *  `update.status` and shows the promoted outcome. If the relaunch
 *  cannot happen, the update is still promoted — the user restarts
 *  the app manually from the `current` release dir. */
function scheduleRelaunchFrom(currentDir: string): void {
  setTimeout(() => {
    try {
      // `npm start` is `electron .` — relaunching Electron with
      // the new release dir as its app path loads the new shell.
      app.relaunch({ args: [currentDir] });
      app.quit();
    } catch {
      // The update is already promoted; the user restarts manually.
    }
  }, 1500);
}

/**
 * Run one self-update. Returns the terminal outcome. Only one
 * update may run at a time (a second call while one is in flight
 * is refused). Every stage records its result on the update
 * operation row via the engine RPCs, so a crash leaves an honest,
 * recoverable record.
 */
export async function runUpdate(
  deps: UpdateSupervisorDeps,
  opts: { tag?: string; operationId?: string } = {},
): Promise<ApiResult<UpdateRunResult>> {
  if (updateRunning) {
    return fail("CONFLICT", "A self-update is already running. Wait for it to finish before starting another.");
  }
  updateRunning = true;
  try {
    return await runUpdateInner(deps, opts);
  } finally {
    updateRunning = false;
  }
}

async function runUpdateInner(
  deps: UpdateSupervisorDeps,
  opts: { tag?: string; operationId?: string },
): Promise<ApiResult<UpdateRunResult>> {
  const repo = resolveRepoDir();
  if (!repo.ok) return fail("VALIDATION_FAILED", repo.reason);
  const dirs = releaseDirs(deps.dataDir());
  await mkdir(dirs.root, { recursive: true });

  // 1. Check + prepare (engine RPCs). `prepare` verifies the fixed
  //    remote, fast-forward, clean tree, and classifies the
  //    candidate into a release manifest (Q5/Q7). When the renderer
  //    already prepared (to show the classification before the user
  //    confirms), reuse that operation instead of preparing twice
  //    (a second prepare would leave an abandoned `verifying` row).
  let prepared: Record<string, unknown>;
  if (opts.operationId) {
    try {
      const st = await engineCall(deps, "update.status", { operationId: opts.operationId });
      const op = opOf(st);
      if (op.state !== "verifying") {
        return fail("VALIDATION_FAILED", `Cannot run update for operation ${opts.operationId}: it is in state '${op.state}', not 'verifying' (prepare it first, or start a fresh run).`);
      }
      if (!op.manifest) {
        return fail("VALIDATION_FAILED", `Cannot run update for operation ${opts.operationId}: it has no release manifest (prepare it first).`);
      }
      prepared = {
        available: true,
        operation: op,
        manifest: op.manifest,
        changedPaths: [],
      };
    } catch (e) {
      return fail("UNKNOWN", `Could not load update operation ${opts.operationId}: ${e instanceof Error ? e.message : String(e)}`);
    }
  } else {
    try {
      prepared = await engineCall(deps, "update.prepare", {
        repoDir: repo.dir,
        ...(opts.tag ? { tag: opts.tag } : {}),
      });
    } catch (e) {
      return fail("UNKNOWN", `Update preparation failed: ${e instanceof Error ? e.message : String(e)}`);
    }
  }
  if (prepared.available !== true) {
    const op = opOf(prepared);
    return ok({
      outcome: "cancelled",
      operation: op,
      detail: `Already up to date (current ${String(prepared.currentCommit ?? "")}).`,
    });
  }
  const operation = opOf(prepared);
  const operationId = operation.operationId;
  const manifest = prepared.manifest as ReleaseManifest;
  const candidate = manifest.commit;

  const failOutcome = async (
    reason: string,
  ): Promise<ApiResult<UpdateRunResult>> => {
    try {
      const out = await engineCall(deps, "update.record_outcome", {
        operationId,
        outcome: "failed",
        failureReason: reason,
      });
      return ok({ outcome: "failed", operation: opOf(out), detail: reason });
    } catch {
      return fail("UNKNOWN", `Update failed: ${reason} (and the failure could not be recorded on the operation — the engine may be down)`);
    }
  };

  // 2. Clone the candidate into `staged` (a fresh clone at the
  //    exact verified commit — never `git pull` in place, never a
  //    tarball; the running checkout is never touched).
  await rm(dirs.staged, { recursive: true, force: true });
  try {
    await engineCall(deps, "update.set_stage", {
      operationId,
      stage: "building",
      result: { ok: true, detail: "cloning candidate into staged" },
    });
    await runCommand(
      "git",
      ["clone", "--quiet", "https://github.com/singhdeepaks2293/molecule.git", dirs.staged],
      dirs.root,
      COMMAND_TIMEOUT_MS,
    );
    await runCommand("git", ["checkout", "--quiet", candidate], dirs.staged, COMMAND_TIMEOUT_MS);
  } catch (e) {
    await rm(dirs.staged, { recursive: true, force: true });
    return failOutcome(`Cloning the candidate failed: ${e instanceof Error ? e.message : String(e)}`);
  }

  // 3. Build the candidate in `staged`, in order. Any failure
  //    aborts at the build stage: the candidate is discarded and
  //    the old engine is untouched.
  const buildSteps: [string, string[]][] = [
    ["npm", ["ci", "--no-audit", "--no-fund"]],
    ["npm", ["run", "build"]],
    ["cargo", ["build", "--release"]],
  ];
  for (const [command, args] of buildSteps) {
    try {
      await runCommand(command, args, dirs.staged, COMMAND_TIMEOUT_MS);
    } catch (e) {
      await engineCall(deps, "update.set_stage", {
        operationId,
        stage: "building",
        result: { ok: false, detail: `${command} ${args.join(" ")} failed` },
      }).catch(() => undefined);
      await rm(dirs.staged, { recursive: true, force: true });
      return failOutcome(`Building the candidate failed at \`${command} ${args.join(" ")}\`: ${e instanceof Error ? e.message : String(e)}`);
    }
  }
  await engineCall(deps, "update.set_stage", {
    operationId,
    stage: "building",
    result: { ok: true, detail: "candidate built (npm ci, npm run build, cargo build --release)" },
  }).catch(() => undefined);

  // 4. Preflight: disk space + backup readiness (the DB file must
  //    exist and be readable; the backup is taken after the old
  //    engine stops).
  const dbPath = path.join(deps.dataDir(), "molecule.db");
  const freeBytes = await diskFreeBytes(dirs.root);
  // Rough budget: the staged release + a full DB backup + headroom.
  const needBytes = 2 * 1024 * 1024 * 1024;
  const preflightOk = existsSync(dbPath) && (freeBytes === 0 || freeBytes >= needBytes);
  await engineCall(deps, "update.set_stage", {
    operationId,
    stage: "preflight",
    result: {
      ok: preflightOk,
      detail: preflightOk
        ? `disk free ${freeBytes} bytes, database present`
        : existsSync(dbPath)
          ? `not enough free disk (${freeBytes} bytes; need ~${needBytes})`
          : "database file not found — cannot back up",
    },
  }).catch(() => undefined);
  if (!preflightOk) {
    await rm(dirs.staged, { recursive: true, force: true });
    return failOutcome("Preflight failed (see the preflight result on the operation).");
  }

  // 5. Maintenance handover (Q2): enter maintenance mode, stop the
  //    tick (it must not interfere with the drain), then drain +
  //    release the W4 lease. The drain never terminates a workflow
  //    mid-operation — if it never completes, the update is
  //    deferred (cancelled, maintenance mode exits).
  await engineCall(deps, "update.begin_maintenance", { operationId });
  deps.stopMaintenanceTick();
  let handover: Record<string, unknown> | null = null;
  const drainDeadline = Date.now() + DRAIN_TIMEOUT_MS;
  while (Date.now() < drainDeadline) {
    const res = await engineCall(deps, "update.handover", { operationId });
    if (res.released === true) {
      handover = res;
      break;
    }
    await new Promise((r) => setTimeout(r, HEALTH_POLL_INTERVAL_SECS * 1000));
  }
  if (!handover) {
    deps.startMaintenanceTick();
    return failOutcome("The drain never completed (workflows still executing after 5 minutes) — the update was deferred, not forced.");
  }

  // 6. Stop the old engine and confirm it exited. Only then may
  //    anything touch the database (non-negotiable 2).
  await deps.stopEngine();
  // `stopEngine` waits for the child to exit (stdin EOF / SIGTERM);
  // give it a bounded moment to settle before proceeding.
  await new Promise((r) => setTimeout(r, 500));

  // 7. Verified SQLite backup (Q3). Copy the DB, then verify the
  //    COPY with `--verify-db` (the staged engine binary). The
  //    backup is verified BEFORE the new engine is allowed to
  //    migrate — and it is restored only on the
  //    `update.rollback_decision` rule, never as a general rollback.
  const backupPath = path.join(dirs.root, `backup-${operationId}.db`);
  let backupVerified = false;
  try {
    await cp(dbPath, backupPath);
    const stagedEngine = path.join(dirs.staged, "rust", "target", "release", "molecule-engine");
    const { stdout } = await runCommand(stagedEngine, ["--verify-db", backupPath], dirs.root, 60_000);
    backupVerified = stdout.trim() === "ok";
  } catch {
    backupVerified = false;
  }
  if (!backupVerified) {
    // The old engine is already stopped and no verified backup
    // exists: restart the old engine (the release has not been
    // swapped yet) and fail honestly.
    await deps.startEngine();
    deps.startMaintenanceTick();
    return failOutcome("The pre-migration SQLite backup could not be verified — refusing to let the new engine migrate without one.");
  }

  // 8. Swap the release dirs. `staged` → `current`; the old
  //    `current` → `previous`. On the first update there is no
  //    `current` yet (the app runs from the repo checkout), so
  //    `previous` is a symlink to the checkout — the known-good
  //    release, runnable for a rollback without copying gigabytes.
  try {
    if (existsSync(dirs.current)) {
      await rm(dirs.previous, { recursive: true, force: true });
      await rename(dirs.current, dirs.previous);
    } else {
      await rm(dirs.previous, { recursive: true, force: true });
      await symlink(repo.dir, dirs.previous, "dir");
    }
    await rename(dirs.staged, dirs.current);
  } catch (e) {
    // The swap failed before the new engine started: restart the
    // old engine (the release has not changed) and fail.
    await deps.startEngine();
    deps.startMaintenanceTick();
    return failOutcome(`Swapping the release directories failed: ${e instanceof Error ? e.message : String(e)}`);
  }

  // 9. Start the new engine from `current`, in maintenance mode
  //    (it must not accept work until it is promoted). Migrations
  //    run on startup (Q3: only after the old engine shut down +
  //    a verified backup exists). The operation moves to
  //    `migrating` once the new engine is up (it cannot be called
  //    while no engine is running).
  const started = await deps.startEngine({ MOLECULE_START_MAINTENANCE: "1" });
  const healthDeadlineSecs = manifest.longStartup ? HEALTH_TIMEOUT_LONG_SECS : HEALTH_TIMEOUT_SECS;
  let lastHealth: Record<string, unknown> | null = null;
  let healthPassed = false;
  let migrationFailed = false;
  if (!started) {
    // The candidate engine never started (a migration failure is
    // the usual cause): the migration transaction rolled back, so
    // the schema is unchanged and the previous release can open it.
    migrationFailed = true;
  } else {
    await engineCall(deps, "update.set_stage", {
      operationId,
      stage: "migrating",
    }).catch(() => undefined);
    const deadline = Date.now() + healthDeadlineSecs * 1000;
    while (Date.now() < deadline) {
      try {
        const health = await engineCall(
          deps,
          "update.health",
          { operationId, expectedCommit: candidate, repoDir: dirs.current },
          15_000,
        );
        lastHealth = health;
        if (health.passed === true) {
          healthPassed = true;
          break;
        }
      } catch {
        // The new engine is not answering yet — keep polling to
        // the deadline (a migration may still be running).
      }
      await new Promise((r) => setTimeout(r, HEALTH_POLL_INTERVAL_SECS * 1000));
    }
  }

  if (healthPassed && lastHealth) {
    // 10a. Promote: record the outcome on the NEW engine (it exits
    //      maintenance mode and resumes work), restart the tick,
    //      and relaunch the Electron shell from `current`.
    const out = await engineCall(deps, "update.record_outcome", {
      operationId,
      outcome: "promoted",
    });
    deps.startMaintenanceTick();
    scheduleRelaunchFrom(dirs.current);
    return ok({
      outcome: "promoted",
      operation: opOf(out),
      detail: `Update promoted to ${candidate} (${manifest.version}). The app is restarting from the new release; the previous release is retained at ${dirs.previous}.`,
    });
  }

  // 10b. Roll back: stop the candidate, swap back to `previous`,
  //      restart the previous engine (in maintenance mode), ask
  //      `update.rollback_decision` what is safe, and follow it.
  await deps.stopEngine();
  await new Promise((r) => setTimeout(r, 500));
  try {
    await rm(dirs.staged, { recursive: true, force: true });
    await rename(dirs.current, dirs.staged);
    await rename(dirs.previous, dirs.current);
  } catch (e) {
    // The swap-back failed: the candidate engine is stopped and no
    // engine is running. Leave the operation in `validating` (not
    // terminal) and report recovery — an operator must intervene;
    // never force an incompatible downgrade or a blind restore.
    return ok({
      outcome: "recovery",
      operation,
      detail: `The candidate failed health and the release swap-back failed (${e instanceof Error ? e.message : String(e)}). No engine is running; manual recovery is required. The verified backup is at ${backupPath}.`,
    });
  }
  const prevStarted = await deps.startEngine({ MOLECULE_START_MAINTENANCE: "1" });
  if (!prevStarted) {
    return ok({
      outcome: "recovery",
      operation,
      detail: "The candidate failed health and the previous engine could not be restarted. No engine is running; manual recovery is required.",
    });
  }
  // The candidate's schema: from the last health report, or the
  // pre-update schema when the candidate never started (its
  // migration rolled back, so the schema is unchanged).
  const candidateSchema =
    typeof lastHealth?.schemaVersion === "number"
      ? (lastHealth.schemaVersion as number)
      : manifest.maxRollbackSchema;
  let decision: string;
  try {
    const dec = await engineCall(deps, "update.rollback_decision", {
      candidateSchema,
      maxRollbackSchema: manifest.maxRollbackSchema,
      candidateAcceptedWrites: false,
      migrationFailed,
      verifiedBackupAvailable: backupVerified,
    });
    decision = String(dec.decision);
  } catch {
    // The decision RPC is unavailable: fall back to the safe side
    // (recovery) rather than guessing a rollback.
    decision = "recovery";
  }
  if (decision === "restore_backup_then_restart_previous") {
    // The candidate migrated beyond what the previous release can
    // open and never accepted writes: restore the verified backup,
    // then restart the previous engine on it.
    await deps.stopEngine();
    await new Promise((r) => setTimeout(r, 500));
    try {
      // Re-verify the backup with `--verify-db`. Any engine binary
      // works for the standalone check; the candidate's (at
      // `staged`, just built) is the one guaranteed to exist.
      const { stdout } = await runCommand(
        path.join(dirs.staged, "rust", "target", "release", "molecule-engine"),
        ["--verify-db", backupPath],
        dirs.root,
        60_000,
      );
      if (stdout.trim() !== "ok") throw new Error("backup re-verification failed");
      await cp(backupPath, dbPath);
    } catch (e) {
      return ok({
        outcome: "recovery",
        operation,
        detail: `The rollback decision was to restore the backup, but the backup could not be re-verified/restored (${e instanceof Error ? e.message : String(e)}). No engine is running; manual recovery is required.`,
      });
    }
    const restarted = await deps.startEngine({ MOLECULE_START_MAINTENANCE: "1" });
    if (!restarted) {
      return ok({
        outcome: "recovery",
        operation,
        detail: "The backup was restored but the previous engine could not be restarted. Manual recovery is required.",
      });
    }
  }
  if (decision === "recovery") {
    // Do NOT roll back: keep the DB intact. Restart the candidate
    // engine (it can open the migrated schema) in maintenance mode
    // so an operator can inspect, record `recovery`, and stop.
    // Swap the candidate (at `staged`) back to `current` and the
    // previous release (at `current`) back to `previous` — a
    // rename, never a delete (the previous release must survive).
    await deps.stopEngine();
    await new Promise((r) => setTimeout(r, 500));
    await rename(dirs.current, dirs.previous);
    await rename(dirs.staged, dirs.current);
    const candStarted = await deps.startEngine({ MOLECULE_START_MAINTENANCE: "1" });
    if (candStarted) {
      try {
        const out = await engineCall(deps, "update.record_outcome", {
          operationId,
          outcome: "recovery",
          failureReason: "The candidate failed health and the rollback decision was recovery (the previous release cannot safely open the database).",
        });
        return ok({
          outcome: "recovery",
          operation: opOf(out),
          detail: "The candidate failed health and the previous release cannot safely open the database. The candidate engine is running in maintenance mode for inspection; manual recovery is required.",
        });
      } catch {
        // Fall through to the plain recovery report below.
      }
    }
    return ok({
      outcome: "recovery",
      operation,
      detail: "The candidate failed health and the rollback decision was recovery. No engine is running; manual recovery is required.",
    });
  }
  // `restart_previous` (or the restored-backup path above): the
  // previous engine is running in maintenance mode. Health-check it,
  // then record the rollback.
  let prevHealthPassed = false;
  const prevDeadline = Date.now() + HEALTH_TIMEOUT_SECS * 1000;
  while (Date.now() < prevDeadline) {
    try {
      const health = await engineCall(
        deps,
        "update.health",
        { operationId, expectedCommit: operation.previousCommit ?? undefined },
        15_000,
      );
      if (health.passed === true) {
        prevHealthPassed = true;
        break;
      }
    } catch {
      // Not answering yet — keep polling to the deadline.
    }
    await new Promise((r) => setTimeout(r, HEALTH_POLL_INTERVAL_SECS * 1000));
  }
  if (!prevHealthPassed) {
    return ok({
      outcome: "recovery",
      operation,
      detail: "The candidate failed health and the previous engine (after rollback) also failed health. The previous engine is running in maintenance mode; manual recovery is required.",
    });
  }
  const out = await engineCall(deps, "update.record_outcome", {
    operationId,
    outcome: "rolled_back",
  });
  deps.startMaintenanceTick();
  return ok({
    outcome: "rolled_back",
    operation: opOf(out),
    detail: `The candidate ${candidate} failed health and was rolled back to ${operation.previousCommit ?? "the previous release"}. The failed candidate is retained at ${dirs.staged} for inspection.`,
  });
}
