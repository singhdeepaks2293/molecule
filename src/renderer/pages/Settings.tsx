import { useCallback, useEffect, useRef, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  Tabs,
  TextField,
  ValidationSummary,
} from "../components/primitives";
import { ConfirmDialog, ErrorState, LoadingState } from "../components/feedback";
import {
  getApi,
  hasPermission,
  isDesignPreview,
  type DockerUpdateRunResult,
  type UpdaterStatus,
} from "../lib/api";
import { useToast } from "../lib/toast";
import { ApiTokensPanel } from "./ApiTokens";
import {
  combineValidators,
  matchesPattern,
  required,
  useForm,
  useNavGuard,
  useUnsavedChanges,
  type UseFormResult,
} from "../lib/forms";
import {
  SettingsSecondary,
  SettingsStaleBanner,
  SettingsWorkspace,
  safeSettingsError,
} from "./SettingsWorkspace";
import type {
  ApiError,
  ApiResult,
  AppSettings,
  AppStatus,
  ReleaseManifest,
  UpdateCheckResult,
  UpdateOperation,
  UpdateRunResult,
} from "../../shared/ipc";

const TABS = [
  { id: "application", label: "Application" },
  { id: "operational", label: "Operational" },
  { id: "updates", label: "Updates" },
  { id: "api-tokens", label: "API Tokens" },
] as const;

type TabId = (typeof TABS)[number]["id"];

const wholeNumber = (label: string) =>
  combineValidators(
    required(`${label} is required.`),
    matchesPattern(/^\d+$/, "Enter a whole number."),
  );

interface FieldConfig {
  key: string;
  label: string;
  hint: string;
  kind: "text" | "select";
  options?: { value: string; label: string }[];
  placeholder?: string;
}

const TAB_FIELDS: Record<TabId, FieldConfig[]> = {
  application: [
    { key: "instanceName", label: "Instance name", hint: "Name shown for this Molecule instance. Stored by the engine.", kind: "text", placeholder: "Molecule" },
    { key: "language", label: "Language", hint: "Language used by the console interface. Not stored by the engine in this phase.", kind: "select", options: [
      { value: "en", label: "English" },
    ] },
    { key: "startupScreen", label: "Startup screen", hint: "Which screen opens after sign-in. Not stored by the engine in this phase.", kind: "select", options: [
      { value: "overview", label: "Overview" },
      { value: "tacacs", label: "TACACS+ dashboard" },
      { value: "radius", label: "RADIUS dashboard" },
    ] },
    { key: "confirmDestructive", label: "Confirm destructive actions", hint: "Always ask before a destructive action, even for administrators. Not stored by the engine in this phase.", kind: "select", options: [
      { value: "always", label: "Always confirm" },
      { value: "typed", label: "Require typing to confirm" },
    ] },
  ],
  operational: [
    { key: "logLevel", label: "Log level", hint: "Verbosity of the engine and application logs.", kind: "select", options: [
      { value: "info", label: "Info" },
      { value: "warning", label: "Warning" },
      { value: "error", label: "Error" },
      { value: "debug", label: "Debug" },
    ] },
    { key: "auditRetentionDays", label: "Audit retention (days)", hint: "How long audit events are kept before they are pruned.", kind: "text", placeholder: "365" },
    { key: "healthCheckIntervalSeconds", label: "Health check interval (seconds)", hint: "How often service health is re-checked.", kind: "text", placeholder: "30" },
    { key: "sessionWarningMinutes", label: "Session expiry warning (minutes)", hint: "Warn before a session expires, this many minutes ahead.", kind: "text", placeholder: "5" },
  ],
  // The Updates tab has no settings form fields (see TAB_INITIAL).
  updates: [],
  "api-tokens": [],
};

const TAB_INITIAL: Record<TabId, Record<string, string>> = {
  application: { instanceName: "Molecule", language: "en", startupScreen: "overview", confirmDestructive: "always" },
  operational: { logLevel: "info", auditRetentionDays: "365", healthCheckIntervalSeconds: "30", sessionWarningMinutes: "5" },
  // The Updates tab has no settings form fields; it renders its own
  // panel (self-update #35) instead of the form.
  updates: {},
  "api-tokens": {},
};

const TAB_VALIDATORS: Record<TabId, Record<string, ReturnType<typeof wholeNumber>>> = {
  application: {},
  operational: {
    auditRetentionDays: wholeNumber("Audit retention"),
    healthCheckIntervalSeconds: wholeNumber("Health check interval"),
    sessionWarningMinutes: wholeNumber("Session expiry warning"),
  },
  updates: {},
  "api-tokens": {},
};

function useSettingsTabForm(
  tab: TabId,
  onSubmit: (values: Record<string, string>) => void,
) {
  return useForm({
    initialValues: TAB_INITIAL[tab],
    fields: Object.fromEntries(
      TAB_FIELDS[tab].map((f) => [f.key, { label: f.label, id: `settings-${tab}-${f.key}` }]),
    ),
    validators: TAB_VALIDATORS[tab],
    onSubmit,
  });
}

/**
 * Only these settings exist on the engine (`settings.get`/`set`):
 * instance name, log level, audit retention. The other fields on
 * these tabs are proposals the engine does not store yet; they are
 * labelled as such and are never sent.
 */
function settingsFromForms(
  application: Record<string, string>,
  operational: Record<string, string>,
): AppSettings {
  return {
    instanceName: application.instanceName?.trim() || "Molecule",
    auditRetentionDays: Number(operational.auditRetentionDays) || 365,
    logLevel: operational.logLevel || "info",
  };
}

/**
 * Per-source last-good state (#75): instance status and
 * engine settings load independently. A failed refresh
 * keeps last-good data labelled stale (and saving pauses
 * on stale settings); a failed first load is unavailable,
 * never the built-in defaults presented as engine values.
 */
interface Source<T> {
  data: T | null;
  error: ApiError | null;
  staleSince: string | null;
  hasLoaded: boolean;
  loadedAt: string | null;
}

const emptySource = <T,>(): Source<T> => ({
  data: null,
  error: null,
  staleSince: null,
  hasLoaded: false,
  loadedAt: null,
});

const INVALID: ApiError = { code: "UNKNOWN", message: "Invalid settings response" };

function applySource<T>(
  prev: Source<T>,
  res: ApiResult<any> | null,
  valid: (data: any) => data is T,
): Source<T> {
  if (res?.ok && valid(res.data)) {
    return {
      data: res.data,
      error: null,
      staleSince: null,
      hasLoaded: true,
      loadedAt: new Date().toLocaleString(),
    };
  }
  const error = res && !res.ok ? res.error : INVALID;
  if (prev.hasLoaded) {
    return { ...prev, error, staleSince: prev.loadedAt };
  }
  return { ...prev, error };
}

const isRecord = <T,>(d: any): d is T =>
  typeof d === "object" && d !== null && !Array.isArray(d);

/**
 * Self-update #35 — the Updates tab (Admin-only, `update:admin`).
 * On-demand only: the Admin presses "Check for updates"
 * (`update.check`); when an update is available the candidate is
 * prepared (`update.prepare`) so the classification + restart
 * requirements show before anything is applied; "Update now"
 * confirms the exact candidate hash.
 *
 * Docker/web mode (adapter #35, plan D8): confirming sends the
 * sidecar-witnessed approval + run request (`app.updateRun`,
 * intercepted by the web-server) and returns immediately; this
 * panel then polls `update.status` through the stages, showing
 * "restarting — reconnecting" while the container swaps and the
 * provisional-promotion state as its own step, instead of erroring.
 * Availability is probed on load (`app.updaterStatus`): with the
 * sidecar down, check/prepare still work and "Update now" is
 * disabled with the specific reason. Electron mode keeps the
 * blocking supervisor run and its terminal outcome.
 *
 * Self-swap (#80): `updaterStatus.selfswap` (pull → build-updater
 * → handover → health → prune → promote, or rolled-back /
 * operator-recovery) can be active with no running operation;
 * the panel polls on it alone, shows its phase + merged logTail,
 * and keeps that log visible after a refresh / once finished.
 */

const TERMINAL_STATES = new Set(["promoted", "rolled_back", "recovery", "failed", "cancelled"]);

const STAGE_LABELS: Record<string, string> = {
  fetching: "Fetching candidate",
  verifying: "Verifying provenance",
  building: "Building candidate image",
  preflight: "Preflight checks",
  maintenance: "Maintenance — draining and handing over",
  migrating: "Migrating database",
  validating: "Validating candidate health",
  provisional: "Candidate healthy — restarting to finish",
  rolling_back: "Rolling back",
  promoted: "Promoted — running the new release",
  rolled_back: "Rolled back to the previous release",
  recovery: "Recovery — manual intervention required",
  failed: "Failed",
  cancelled: "Cancelled",
  // Updater self-swap phases (#80), reported as
  // `updaterStatus.selfswap.phase`.
  pull: "Pulling latest code",
  "build-updater": "Building new updater",
  handover: "Handing over to new updater",
  health: "Verifying new updater health",
  prune: "Pruning old images",
  promote: "Promoting update",
  "rolled-back": "Rolled back to the previous updater",
  "operator-recovery": "Operator recovery required",
};

function stageLabel(state: string | null | undefined): string {
  if (!state) return "—";
  return STAGE_LABELS[state] ?? state;
}

/** A lost/timed-out response (as opposed to a structured refusal):
 *  the server-side effect may still have happened, so recovery is
 *  to re-read status and adopt what exists, never to blindly retry
 *  a prepare/witness. */
function isTimeoutish(error: { code?: string; message?: string }): boolean {
  return (
    error.code === "AUTH_SERVICE_UNAVAILABLE" ||
    /timed? ?out|timeout|fetch failed|unavailable|HTTP 50[234]/i.test(error.message ?? "")
  );
}

function UpdatesPanel({ appVersion }: { appVersion: string | null }) {
  const { notify } = useToast();
  const [lastOp, setLastOp] = useState<UpdateOperation | null>(null);
  const [check, setCheck] = useState<UpdateCheckResult | null>(null);
  const [manifest, setManifest] = useState<ReleaseManifest | null>(null);
  const [preparedOpId, setPreparedOpId] = useState<string | null>(null);
  const [runResult, setRunResult] = useState<UpdateRunResult | null>(null);
  const [dockerRun, setDockerRun] = useState<DockerUpdateRunResult | null>(null);
  const [updater, setUpdater] = useState<UpdaterStatus | null>(null);
  const [checking, setChecking] = useState(false);
  const [recovering, setRecovering] = useState(false);
  const [updating, setUpdating] = useState(false);
  // Until the first status load lands, `running` is unknown —
  // a page refresh during a build must not offer Check/Update
  // (a check+prepare then creates a duplicate operation beside
  // the running one; live 2026-12-07).
  const [statusLoaded, setStatusLoaded] = useState(false);
  const [trackedOpId, setTrackedOpId] = useState<string | null>(null);
  const [reconnecting, setReconnecting] = useState(false);
  const [needsReconfirm, setNeedsReconfirm] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // Synchronous click guards: React state (checking/updating/
  // running) only disables the buttons after a re-render, so a
  // fast double-click could otherwise start two check/prepare/
  // witness flows (live 2026-12-07). Refs flip before any await.
  const checkingRef = useRef(false);
  const updatingRef = useRef(false);
  const trackedRef = useRef<string | null>(null);
  const preparedRef = useRef<string | null>(null);
  const runningRef = useRef(false);
  const loadInFlightRef = useRef<Promise<{
    op: UpdateOperation | null;
    updater: UpdaterStatus | null;
  }> | null>(null);
  const loadGenRef = useRef(0);
  const notifiedTerminalRef = useRef<Set<string>>(new Set());
  const hasCheckedRef = useRef(false);
  const logPaneRef = useRef<HTMLPreElement | null>(null);
  // Updater self-swap (#80): may be active with no engine
  // operation running, so it drives polling/running on its own.
  const selfswap = updater?.selfswap ?? null;
  const selfswapActive = selfswap?.active === true;
  const selfswapPhase = selfswap?.phase ?? null;
  const selfswapNeedsOperator =
    selfswap?.needsOperator === true || selfswapPhase === "operator-recovery";
  const selfswapError = selfswap?.error ?? null;
  // Phase logs arrive merged into the top-level logTail
  // server-side; fall back to the selfswap tail if that merge
  // is absent, so the log pane never hides a reported phase log.
  const logLines = updater?.logTail?.length
    ? updater.logTail
    : (selfswap?.logTail ?? []);

  /** Backend-driven permission: the engine enforces `update:admin`
   *  for every `update.*` method and for `app.updateRun`. */
  const canUpdate = !isDesignPreview && hasPermission("update:admin");
  // Web mode with the sidecar unreachable: disable only the run,
  // with the reason. NOT_WEB_MODE (Electron) never disables it.
  const updaterUnavailable =
    updater !== null && !updater.available && updater.code === "UPDATER_UNAVAILABLE";
  const approval = dockerRun?.approval ?? updater?.approval ?? null;
  const approvalExpired =
    approval?.expiresAt !== undefined && Date.parse(approval.expiresAt) <= Date.now();
  // Current commit is deployed truth (sidecar journal, else the
  // check result) — never lastOp.previousCommit, which is the
  // pre-update commit and masks both a promotion and a manifest
  // previousCommit mismatch.
  const currentCommit =
    updater?.currentCommit ?? updater?.deployedCommit ?? check?.currentCommit ?? null;
  const previousMismatch =
    !!manifest?.previousCommit &&
    !!currentCommit &&
    manifest.previousCommit !== currentCommit;
  const runningOperationId = updater?.runningOperationId ?? null;
  // "Running" is derived, not a latch: the sidecar executing an
  // operation, an accepted operation still in `verifying` whose
  // approval is already consumed, the tracked operation not yet
  // terminal, or an engine row past `verifying`. The old latch
  // stayed false throughout `verifying`, leaving "Update now"
  // clickable during provenance verification.
  const verifyingConsumed =
    lastOp?.state === "verifying" &&
    approval?.consumed === true &&
    approval.operationId === lastOp.operationId;
  const trackedOp =
    lastOp && trackedOpId && lastOp.operationId === trackedOpId ? lastOp : null;
  const running =
    !!runningOperationId ||
    selfswapActive ||
    verifyingConsumed ||
    (!!trackedOp && !TERMINAL_STATES.has(trackedOp.state)) ||
    (!!lastOp && !TERMINAL_STATES.has(lastOp.state) && lastOp.state !== "verifying");
  runningRef.current = running;
  trackedRef.current = trackedOpId;
  preparedRef.current = preparedOpId;
  // Terminal engine state wins over a stale sidecar stage (the
  // live stage must settle on promoted/failed/…, not stick at
  // "Verifying provenance") — but an active (or operator-blocked)
  // self-swap phase wins over both: the swap can still be
  // pruning/promoting after the engine row is terminal, and its
  // phase is the honest live stage then.
  const stuckOp =
    !!lastOp && !TERMINAL_STATES.has(lastOp.state) && !runningOperationId &&
    !selfswapActive &&
    ((selfswap?.operationId === lastOp.operationId &&
      (selfswapPhase === "failed" || selfswapPhase === "rolled-back" ||
        selfswapPhase === "operator-recovery")) ||
      (!!trackedOp && trackedOp.operationId === lastOp.operationId && !!selfswapError));
  const liveStage =
    (selfswapPhase === "failed" || selfswapPhase === "rolled-back") &&
      selfswap?.operationId === lastOp?.operationId
      ? "failed"
      : (selfswapActive || selfswapNeedsOperator) && selfswapPhase
      ? selfswapPhase
      : lastOp && TERMINAL_STATES.has(lastOp.state) && !runningOperationId
        ? lastOp.state
        : (updater?.stage ?? updater?.state ?? selfswapPhase ?? lastOp?.state ?? null);
  const provisional =
    liveStage === "provisional" || updater?.provisional === true;
  // A reported log tail keeps the card (and its phase logs)
  // visible after a refresh even when nothing is running any
  // more — the log must not vanish with the running state.
  const showLiveCard =
    running ||
    reconnecting ||
    selfswapNeedsOperator ||
    logLines.length > 0 ||
    (!!trackedOp && TERMINAL_STATES.has(trackedOp.state));
  const approvalRelevant =
    !!approval &&
    (!approval.operationId ||
      approval.operationId === preparedOpId ||
      approval.operationId === trackedOpId ||
      approval.operationId === runningOperationId ||
      approval.operationId === lastOp?.operationId);

  // Keep the live log pinned to the newest line while it streams.
  useEffect(() => {
    const el = logPaneRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [logLines.length, running]);

  const loadStatus = useCallback(
    (opts?: { operationId?: string; force?: boolean }) => {
      if (loadInFlightRef.current && !opts?.force) return loadInFlightRef.current;
      const gen = ++loadGenRef.current;
      const promise = (async (): Promise<{
        op: UpdateOperation | null;
        updater: UpdaterStatus | null;
      }> => {
        // Poll the specific operation we are tracking/running,
        // not whichever row happens to be latest (a retry's fresh
        // prepare must not hijack the live stage).
        const specificId = opts?.operationId ?? trackedRef.current ?? undefined;
        const [statusRes, updaterRes] = await Promise.allSettled([
          getApi().updateStatus(specificId ? { operationId: specificId } : undefined),
          getApi().updaterStatus(),
        ]);
        const updaterData =
          updaterRes.status === "fulfilled" && updaterRes.value.ok
            ? updaterRes.value.data
            : null;
        let op =
          statusRes.status === "fulfilled" && statusRes.value.ok
            ? statusRes.value.data.operation
            : null;
        const reachable =
          statusRes.status === "fulfilled" && statusRes.value.ok;
        const sidecarRunningId = updaterData?.runningOperationId ?? null;
        if (sidecarRunningId && op?.operationId !== sidecarRunningId) {
          // Adopt the actually-running operation and fetch ITS row.
          const specific = await getApi()
            .updateStatus({ operationId: sidecarRunningId })
            .catch(() => null);
          if (specific?.ok && specific.data.operation) op = specific.data.operation;
        }
        if (gen !== loadGenRef.current) return { op, updater: updaterData };
        if (updaterData) setUpdater(updaterData);
        if (sidecarRunningId && trackedRef.current !== sidecarRunningId) {
          trackedRef.current = sidecarRunningId;
          setTrackedOpId(sidecarRunningId);
        }
        if (op) {
          setLastOp(op);
          if (TERMINAL_STATES.has(op.state)) {
            const isOurs =
              op.operationId === trackedRef.current ||
              op.operationId === preparedRef.current ||
              runningRef.current;
            const key = `${op.operationId}:${op.state}`;
            if (isOurs && !notifiedTerminalRef.current.has(key)) {
              notifiedTerminalRef.current.add(key);
              if (op.state === "promoted")
                notify("success", "Update promoted — running the new release.");
              else if (op.state === "rolled_back")
                notify("error", "The candidate failed health and was rolled back to the previous release.");
              else if (op.state === "recovery")
                notify("error", "Manual recovery is required — the deployment remains gated.");
            }
            if (op.state === "failed" || op.state === "cancelled") {
              // Page load after a failed attempt shows its reason;
              // after a fresh check an old terminal row must not
              // resurface as a new error/re-confirm demand.
              if (isOurs || !hasCheckedRef.current) {
                // Retry must re-prepare a fresh operation, never
                // re-approve this terminal one.
                setNeedsReconfirm(true);
                if (op.failureReason) setError((prev) => prev ?? op.failureReason);
              }
            } else if (op.state === "promoted" && isOurs) {
              setNeedsReconfirm(false);
              setManifest(null);
              setPreparedOpId(null);
              setCheck(null);
            }
          }
        }
        const execFail = updaterData?.lastExecuteFailure;
        if (
          execFail?.error &&
          (!execFail.operationId || execFail.operationId === op?.operationId) &&
          (op?.operationId === trackedRef.current ||
            op?.operationId === preparedRef.current ||
            !hasCheckedRef.current)
        ) {
          setError((prev) => prev ?? execFail.error!);
        }
        // During the container swap the API is briefly unreachable:
        // that is an expected stage, not an error.
        setReconnecting(runningRef.current && !reachable);
        setStatusLoaded(true);
        return { op, updater: updaterData };
      })();
      loadInFlightRef.current = promise;
      void promise.catch(() => undefined).finally(() => {
        if (loadInFlightRef.current === promise) loadInFlightRef.current = null;
      });
      return promise;
    },
    [notify],
  );

  useEffect(() => {
    void loadStatus();
  }, [loadStatus]);

  useEffect(() => {
    // Poll while anything runs — including a self-swap with no
    // runningOperationId (pull/build/handover happen outside an
    // engine operation), or its phases/logs would freeze.
    if (!running && !selfswapActive) return;
    const timer = setInterval(() => void loadStatus(), 2000);
    return () => clearInterval(timer);
  }, [running, selfswapActive, loadStatus]);

  const onOperatorRecover = useCallback(async () => {
    if (recovering) return;
    setRecovering(true);
    setError(null);
    try {
      const res = await getApi().operatorRecover(lastOp?.operationId);
      if (res.ok && res.data.recovered) {
        notify("success", "Operator recovery complete — deployment ungated.");
        setNotice(
          `Recovery complete${res.data.operationState ? ` (${res.data.operationState})` : ""}` +
            `${res.data.finalizedHealthyCandidate ? " — healthy candidate finalized as promoted" : ""}` +
            `${res.data.terminalizedCrashInterrupted ? " — crash-interrupted operation terminalized" : ""}.`,
        );
      } else {
        const reason = res.ok
          ? (res.data.reason ?? "Operator recovery was refused.")
          : res.error.message;
        setError(reason);
        notify("error", "Operator recovery refused — see the reason shown.");
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : "Operator recovery failed.");
    } finally {
      setRecovering(false);
      await loadStatus({ force: true });
    }
  }, [recovering, loadStatus, notify, lastOp?.operationId]);

  const adoptRunning = useCallback(
    async (runningId: string | null, sameOperation: boolean) => {
      // Already running is not a failure and never needs
      // re-confirm/re-prepare: adopt the running operation and
      // show its live stage.
      if (runningId) {
        trackedRef.current = runningId;
        setTrackedOpId(runningId);
      }
      setNeedsReconfirm(false);
      setError(null);
      setNotice(
        sameOperation
          ? "That update is already running — showing its live stage. It was not approved or run again."
          : `Update operation ${runningId ?? ""} is already running — showing its live stage. This candidate was not approved or run; wait for the running update to finish.`,
      );
      await loadStatus({
        operationId: runningId ?? undefined,
        force: true,
      });
    },
    [loadStatus],
  );

  /**
   * Timeout recovery for check/prepare: the request may have
   * completed server-side (a prepared `verifying` operation
   * exists) while the response was lost. Adopt the latest
   * verifying operation for review — never auto-run it.
   */
  const adoptLatestVerifying = useCallback(async (): Promise<boolean> => {
    const [statusRes, updaterRes] = await Promise.allSettled([
      getApi().updateStatus(),
      getApi().updaterStatus(),
    ]);
    const updaterData =
      updaterRes.status === "fulfilled" && updaterRes.value.ok
        ? updaterRes.value.data
        : null;
    if (updaterData) setUpdater(updaterData);
    if (updaterData?.runningOperationId) {
      await adoptRunning(updaterData.runningOperationId, false);
      return true;
    }
    const op =
      statusRes.status === "fulfilled" && statusRes.value.ok
        ? statusRes.value.data.operation
        : null;
    if (!op || op.state !== "verifying" || !op.manifest) return false;
    setLastOp(op);
    setManifest(op.manifest);
    setPreparedOpId(op.operationId);
    preparedRef.current = op.operationId;
    setCheck({
      checked: true,
      available: true,
      currentCommit: updaterData?.currentCommit ?? updaterData?.deployedCommit ?? undefined,
      candidateCommit: op.manifest.commit,
    });
    setNeedsReconfirm(false);
    setError(null);
    setNotice(
      "The check/prepare response timed out, but a prepared operation exists — " +
        "recovered it below for review. Nothing was approved or run.",
    );
    return true;
  }, [adoptRunning]);

  const handleCheck = async () => {
    if (checkingRef.current || updatingRef.current) return;
    if (runningRef.current || runningOperationId) {
      await adoptRunning(runningOperationId ?? trackedRef.current, true);
      return;
    }
    checkingRef.current = true;
    // Re-read status before check+prepare: an update may have
    // started in another tab (or this page was refreshed during
    // a build and `running` has not caught up). Preparing beside
    // a running operation creates a duplicate that breaks the
    // attestation binding — adopt the running operation instead.
    // A fresh non-terminal operation past `verifying`, or a
    // sidecar runningOperationId, means running; a plain
    // `verifying` row is a prepared candidate check+prepare
    // reuses exactly, so it does not block.
    const fresh = await loadStatus({ force: true });
    const freshRunningId =
      fresh.updater?.runningOperationId ??
      (fresh.op && !TERMINAL_STATES.has(fresh.op.state) && fresh.op.state !== "verifying"
        ? fresh.op.operationId
        : null);
    if (freshRunningId) {
      checkingRef.current = false;
      await adoptRunning(freshRunningId, freshRunningId === preparedRef.current);
      return;
    }
    if (fresh.updater?.selfswap?.active) {
      // A self-swap started in another tab (no operation id to
      // adopt): preparing beside it would race the handover.
      // loadStatus already stored it, so polling + the live
      // phase/log card take over from here.
      checkingRef.current = false;
      setNotice(
        "An updater self-swap is already running — showing its live phase. " +
          "Nothing was checked or prepared beside it.",
      );
      return;
    }
    if (
      fresh.updater?.selfswap?.needsOperator ||
      fresh.updater?.selfswap?.phase === "operator-recovery"
    ) {
      checkingRef.current = false;
      setError(
        "The updater self-swap needs operator recovery before another " +
          "update can be checked or run" +
          (fresh.updater.selfswap.error ? `: ${fresh.updater.selfswap.error}` : "."),
      );
      return;
    }
    hasCheckedRef.current = true;
    setChecking(true);
    setError(null);
    setNotice(null);
    setCheck(null);
    setManifest(null);
    setPreparedOpId(null);
    setRunResult(null);
    setDockerRun(null);
    setTrackedOpId(null);
    trackedRef.current = null;
    setNeedsReconfirm(false);
    try {
      const res = await getApi().updateCheck();
      if (!res.ok) {
        if (isTimeoutish(res.error) && (await adoptLatestVerifying())) return;
        setError(res.error.message);
        return;
      }
      setCheck(res.data);
      if (res.data.available) {
        // Prepare the candidate so the classification + restart
        // requirements show before the user confirms the update.
        const prep = await getApi().updatePrepare();
        if (!prep.ok) {
          if (isTimeoutish(prep.error) && (await adoptLatestVerifying())) return;
          if (prep.error.code === "CONFLICT") {
            // A prepared/running operation already exists (the
            // engine refused a duplicate): adopt it, never retry
            // prepare beside it.
            const freshStatus = await loadStatus({ force: true });
            const runningId =
              freshStatus.updater?.runningOperationId ??
              (freshStatus.op && !TERMINAL_STATES.has(freshStatus.op.state)
                ? freshStatus.op.operationId
                : null);
            if (runningId) {
              await adoptRunning(runningId, runningId === preparedRef.current);
              return;
            }
          }
          setError(prep.error.message);
        } else if (prep.data.available) {
          setManifest(prep.data.manifest);
          setPreparedOpId(prep.data.operation.operationId);
          preparedRef.current = prep.data.operation.operationId;
          setLastOp(prep.data.operation);
        } else {
          setCheck({ checked: true, available: false, currentCommit: prep.data.currentCommit, candidateCommit: prep.data.candidateCommit });
        }
      }
    } finally {
      checkingRef.current = false;
      setChecking(false);
      void loadStatus({ force: true });
    }
  };

  const handleUpdateNow = async () => {
    if (updatingRef.current || checkingRef.current) return;
    updatingRef.current = true;
    setUpdating(true);
    try {
      // Already running (known state): adopt it — no witness, no
      // re-prepare, no re-confirm.
      if (runningRef.current || runningOperationId) {
        await adoptRunning(
          runningOperationId ?? trackedRef.current ?? lastOp?.operationId ?? preparedOpId,
          (runningOperationId ?? trackedRef.current ?? lastOp?.operationId) === preparedOpId,
        );
        return;
      }
      if (previousMismatch) {
        setError(
          `Candidate previous commit ${manifest?.previousCommit} does not match the ` +
            `current deployed commit ${currentCommit}. The update is blocked — ` +
            "check for updates again to prepare a candidate against the current deployment.",
        );
        return;
      }
      setError(null);
      setNotice(null);
      setRunResult(null);
      setDockerRun(null);
      let operationId = preparedOpId;
      let candidateCommit = manifest?.commit ?? null;
      if (
        needsReconfirm ||
        (lastOp && TERMINAL_STATES.has(lastOp.state) && lastOp.operationId === preparedOpId)
      ) {
        // Before re-preparing, make sure a run did not start in
        // the meantime (another click/tab): re-preparing then
        // would abandon/duplicate operations.
        const fresh = await loadStatus({ force: true });
        const freshRunningId = fresh.updater?.runningOperationId ?? null;
        if (freshRunningId) {
          await adoptRunning(freshRunningId, freshRunningId === operationId);
          return;
        }
        setError(null);
        // Retry after a refused/failed attempt: the old operation
        // is terminal (or its approval consumed), so prepare a
        // FRESH operation first. Only proceed when the fresh
        // candidate is exactly the one the Admin just
        // re-confirmed; a moved candidate is shown for a new
        // confirmation, never run.
        const prep = await getApi().updatePrepare();
        if (!prep.ok) {
          if (isTimeoutish(prep.error) && (await adoptLatestVerifying())) {
            // Recovered prepared operation is shown for review;
            // the next click runs it directly (no re-prepare).
            return;
          }
          setError(prep.error.message);
          return;
        }
        if (!prep.data.available) {
          setNeedsReconfirm(false);
          setManifest(null);
          setPreparedOpId(null);
          setCheck({ checked: true, available: false, currentCommit: prep.data.currentCommit, candidateCommit: prep.data.candidateCommit });
          return;
        }
        setManifest(prep.data.manifest);
        setPreparedOpId(prep.data.operation.operationId);
        preparedRef.current = prep.data.operation.operationId;
        setLastOp(prep.data.operation);
        setError(null);
        if (candidateCommit && prep.data.manifest.commit !== candidateCommit) {
          setNeedsReconfirm(true);
          setError(
            `The candidate changed to ${prep.data.manifest.commit} since the last attempt. ` +
            "Review the new candidate below and confirm again — it was not approved or run.",
          );
          return;
        }
        const knownCurrent =
          fresh.updater?.currentCommit ?? fresh.updater?.deployedCommit ?? currentCommit;
        if (
          prep.data.manifest.previousCommit &&
          knownCurrent &&
          prep.data.manifest.previousCommit !== knownCurrent
        ) {
          setNeedsReconfirm(false);
          setError(
            `Candidate previous commit ${prep.data.manifest.previousCommit} does not match the ` +
            `current deployed commit ${knownCurrent}. The update is blocked — ` +
            "check for updates again to prepare a candidate against the current deployment.",
          );
          return;
        }
        operationId = prep.data.operation.operationId;
        candidateCommit = prep.data.manifest.commit;
      }
      if (!operationId || !candidateCommit) {
        setError("Check for updates and prepare a candidate before running an update.");
        return;
      }
      const res = await getApi().updateRun({ operationId, candidateCommit });
      if (!res.ok) {
        if (res.error.code === "CONFLICT" || /already running/i.test(res.error.message)) {
          // Electron supervisor conflict: no operation id is
          // reported, so adopt whatever status shows as latest.
          await adoptRunning(null, true);
          return;
        }
        if (isTimeoutish(res.error)) {
          // The approval/run may have been accepted while the
          // response was lost: recover from status instead of
          // demanding a re-confirm that would re-witness.
          const fresh = await loadStatus({ operationId, force: true });
          const freshRunningId = fresh.updater?.runningOperationId ?? null;
          if (freshRunningId) {
            await adoptRunning(freshRunningId, freshRunningId === operationId);
            return;
          }
          if (
            fresh.op?.operationId === operationId &&
            fresh.op.state === "verifying" &&
            fresh.updater?.approval?.consumed &&
            fresh.updater.approval.operationId === operationId
          ) {
            trackedRef.current = operationId;
            setTrackedOpId(operationId);
            setNeedsReconfirm(false);
            setNotice("The run request timed out, but the approval was consumed — the update is running; showing its live stage.");
            return;
          }
        }
        setError(res.error.message);
        setNeedsReconfirm(true);
        return;
      }
      if ("accepted" in res.data) {
        // Docker/web: asynchronous acceptance; poll the operation.
        setDockerRun(res.data);
        if (res.data.alreadyRunning || res.data.code === "ALREADY_RUNNING") {
          const runningId = res.data.runningOperationId ?? res.data.operationId ?? null;
          await adoptRunning(runningId, res.data.accepted && runningId === operationId);
          if (res.data.accepted)
            notify("success", "That update is already running — showing its live stage.");
          return;
        }
        if (res.data.accepted) {
          trackedRef.current = operationId;
          setTrackedOpId(operationId);
          setNeedsReconfirm(false);
          notify("success", "Update accepted — approval recorded; the updater is running it.");
          void loadStatus({ operationId, force: true });
        } else {
          // Refused/unavailable/expired approval: retrying always
          // means re-confirming — approval is single-use and is
          // never silently re-issued.
          setNeedsReconfirm(true);
          setError(res.data.reason ?? "The updater refused the run request.");
          void loadStatus({ force: true });
        }
        return;
      }
      // Electron: blocking terminal outcome.
      setRunResult(res.data);
      setLastOp(res.data.operation);
      trackedRef.current = res.data.operation.operationId;
      setTrackedOpId(res.data.operation.operationId);
      setNeedsReconfirm(
        res.data.outcome === "failed" || res.data.outcome === "cancelled",
      );
      if (res.data.outcome === "promoted") {
        notify("success", "Update installed — the app is restarting from the new release.");
      } else if (res.data.outcome === "rolled_back") {
        notify("error", "The candidate failed health and was rolled back to the previous release.");
      } else if (res.data.outcome === "recovery") {
        notify("error", "The update could not be rolled back safely — manual recovery is required.");
      }
    } finally {
      updatingRef.current = false;
      setUpdating(false);
    }
  };

  const restartSummary = manifest
    ? [
        manifest.engineRestart ? "Engine restart" : null,
        manifest.electronRestart ? "Full app restart" : null,
        manifest.rendererReload ? "Renderer reload" : null,
        manifest.migrationRequired ? "Database migration" : null,
      ]
        .filter(Boolean)
        .join(" · ") || "No restart"
    : null;

  return (
    <div>
      <p className="form-note" style={{ marginTop: 0, marginBottom: 16 }}>
        Self-update fetches the latest code from the Molecule GitHub
        repository (main branch only), builds the exact candidate,
        hands the engine over under maintenance, and promotes it only
        after health checks pass — or rolls back. There is no
        background auto-check: press “Check for updates” when you
        want to look. Signed releases are not verified yet; provenance
        and your approval of the exact commit below are the trust
        decision.
      </p>
      {!canUpdate && (
        <p className="form-note">
          {isDesignPreview
            ? "Self-update is unavailable in design preview mode (no backend)."
            : "Only an Admin (update:admin) can check for or run updates."}
        </p>
      )}
      {updater?.baselineUnverified && (
        <p className="form-note" role="alert">
          <strong>baseline-unverified:</strong> this deployment was adopted
          from a declared commit whose provenance could not be proven
          (adoption Tier 3). Fast-forward checks anchor on that declared
          commit; verify the full declared → candidate range below
          before approving.
        </p>
      )}
      {updaterUnavailable && (
        <p className="form-note" role="alert">
          Updates cannot run right now: {updater?.reason ?? "the Docker updater sidecar is not running."}{" "}
          Checking and preparing still work; the manual path
          (`git pull` + `docker compose up --build`) remains available.
        </p>
      )}
      <dl className="kv-list">
        <dt>Current version</dt>
        <dd className="mono update-log-pane">{appVersion ?? "—"}</dd>
        <dt>Current commit</dt>
        <dd className="mono" style={{ wordBreak: "break-all" }}>{currentCommit ?? "—"}</dd>
        <dt>Trusted updater key</dt>
        <dd className="mono" style={{ wordBreak: "break-all" }}>
          {updater?.publicKeyFingerprint ?? "— (not adopted / sidecar unavailable)"}
        </dd>
        {approvalRelevant && approval && (
          <>
            <dt>Approval</dt>
            <dd>
              Approved by {approval.approvedBy ?? approval.approver ?? "an Admin"}
              {approval.expiresAt ? ` · expires ${approval.expiresAt}` : ""}
              {approvalExpired ? " · EXPIRED — re-confirm to approve again" : ""}
              {approval.consumed ? " · consumed" : ""}
            </dd>
          </>
        )}
      </dl>
      <div className="login-actions" style={{ marginTop: 12 }}>
        <Button variant="primary" type="button" loading={checking} disabled={!canUpdate || !statusLoaded || checking || updating || running || selfswapNeedsOperator} onClick={() => void handleCheck()}>
          Check for updates
        </Button>
        <Button variant="ghost" type="button" disabled={checking || updating} onClick={() => void loadStatus({ force: true })}>
          Refresh status
        </Button>
      </div>
      {notice && (
        <p className="form-note" role="status" style={{ marginTop: 12 }}>
          {notice}
        </p>
      )}
      {error && <ErrorState title="Update failed" description={error} onRetry={() => void handleCheck()} />}
      {check && check.checked && !check.available && (
        <p className="form-note" style={{ marginTop: 12 }}>
          You are up to date{check.currentCommit ? ` (commit ${check.currentCommit})` : ""}.
        </p>
      )}
      {check && !check.checked && (
        <p className="form-note" style={{ marginTop: 12 }}>
          Couldn’t check for updates{check.reason ? `: ${check.reason}` : "."} Try again.
        </p>
      )}
      {showLiveCard && (
        <Card
          title={
            running || reconnecting
              ? "Update running"
              : selfswapNeedsOperator
                ? "Operator recovery required"
                : "Update finished"
          }
        >
          <dl className="kv-list">
            <dt>Stage</dt>
            <dd>
              {selfswapActive && selfswapPhase
                ? `${stageLabel(selfswapPhase)}${reconnecting ? " — reconnecting…" : ""}`
                : reconnecting && running
                  ? "Restarting — reconnecting…"
                  : provisional && running
                    ? "Candidate healthy — restarting to finish"
                    : stageLabel(liveStage)}
            </dd>
            <dt>Operation</dt>
            <dd className="mono">{runningOperationId ?? selfswap?.operationId ?? trackedOpId ?? lastOp?.operationId ?? dockerRun?.operationId ?? "—"}</dd>
            {selfswap?.candidateCommit && (
              <>
                <dt>Candidate commit</dt>
                <dd className="mono" style={{ wordBreak: "break-all" }}>{selfswap.candidateCommit}</dd>
              </>
            )}
          </dl>
          {selfswapNeedsOperator && (
            <p className="form-note" role="alert">
              <strong>Operator recovery required.</strong> The updater
              self-swap did not finish cleanly
              {selfswapError ? <>: {selfswapError}</> : "."} Checking or
              running another update is blocked until an operator reconciles
              it — do not delete the gate or control volume, and use
              the phase log below plus the documented recovery
              procedure.
            </p>
          )}
          {!selfswapNeedsOperator && selfswapError && !selfswapActive && (
            <p className="form-note" role="alert">
              {selfswapPhase === "rolled-back"
                ? "The updater self-swap was rolled back"
                : "The updater self-swap reported an error"}
              : {selfswapError}
            </p>
          )}
          <pre
            ref={logPaneRef}
            className="mono update-log-pane"
            aria-live="polite"
            aria-label="Live update log"
          >
            {logLines.length
              ? logLines.join("\n")
              : reconnecting
                ? "Restarting — reconnecting…"
                : "Waiting for updater output…"}
          </pre>
          {running && (
            <p className="form-note">
              {selfswapActive &&
                "The updater is replacing itself first (pull, build, " +
                  "handover, health check, prune, promote); its phase " +
                  "log streams above and this page keeps polling even " +
                  "while no update operation is running. "}
              The container restarts twice during an update (candidate
              start, then final promotion), so this page will briefly
              lose contact each time and reconnect on its own. Ordinary
              writes are refused while the deployment is gated for the
              update.
            </p>
          )}
        </Card>
      )}
      {check?.available && manifest && (
        <Card title="Update available" >
          <dl className="kv-list">
            <dt>Candidate commit</dt>
            <dd className="mono" style={{ wordBreak: "break-all", fontWeight: 600 }}>
              {manifest.commit}
            </dd>
            <dt>Previous commit</dt>
            <dd className="mono" style={{ wordBreak: "break-all" }}>
              {manifest.previousCommit || "—"}
            </dd>
            <dt>Current commit</dt>
            <dd className="mono" style={{ wordBreak: "break-all" }}>
              {currentCommit ?? "—"}
            </dd>
            <dt>Version</dt>
            <dd className="mono">{manifest.version}</dd>
            <dt>Changed components</dt>
            <dd className="mono">{manifest.components.join(", ") || "none"}</dd>
            <dt>Restart required</dt>
            <dd>{restartSummary}</dd>
            <dt>Longer startup</dt>
            <dd>{manifest.longStartup ? "Yes (120 s health deadline)" : "No (60 s health deadline)"}</dd>
          </dl>
          {previousMismatch && (
            <p className="form-note" role="alert">
              <strong>Previous-commit mismatch — update blocked.</strong>{" "}
              The candidate was prepared against previous commit{" "}
              <span className="mono">{manifest.previousCommit}</span>, but the
              current deployed commit is{" "}
              <span className="mono">{currentCommit}</span>. Approving it would
              not be the fast-forward shown here. Check for updates again to
              prepare a candidate against the current deployment.
            </p>
          )}
          <p className="form-note">
            This manifest comes from the local checkout; execution
            re-verifies the candidate independently before anything
            runs. Verify the full candidate hash above against the
            canonical repository before confirming.
          </p>
          <p className="form-note" role="alert">
            <strong>
              Approving installs this code as Molecule itself, with full
              access to your data including encryption keys. Only
              approve a commit you trust.
            </strong>
          </p>
          {needsReconfirm && !running && (
            <p className="form-note">
              The previous attempt did not run (refused, expired, or
              the updater was unreachable). Approval is single-use and
              expires after 30 minutes, so retrying requires
              re-confirming this exact candidate — it is never
              re-approved silently.
            </p>
          )}
          <div className="login-actions" style={{ marginTop: 12 }}>
            <Button
              variant="primary"
              type="button"
              loading={updating}
              disabled={!canUpdate || !statusLoaded || updating || checking || running || selfswapNeedsOperator || updaterUnavailable || previousMismatch}
              onClick={() => void handleUpdateNow()}
            >
              {running
                ? "Update running…"
                : needsReconfirm
                  ? "Re-confirm and retry update"
                  : "Update now"}
            </Button>
          </div>
          {updaterUnavailable && (
            <p className="form-note">
              “Update now” is disabled: {updater?.reason}
            </p>
          )}
          <p className="form-note">
            Molecule will enter maintenance mode (ordinary writes are
            refused while it drains), hand the engine over, and
            restart from the new release. If the new release fails
            health, it rolls back to the previous release.
          </p>
        </Card>
      )}
      {runResult && (
        <Card title="Last update run">
          <dl className="kv-list">
            <dt>Outcome</dt>
            <dd>
              <Badge tone={runResult.outcome === "promoted" ? "ok" : "muted"}>
                {runResult.outcome}
              </Badge>
            </dd>
            <dt>Detail</dt>
            <dd>{runResult.detail ?? "—"}</dd>
          </dl>
        </Card>
      )}
      {lastOp && (
        <Card title="Last update operation">
          <dl className="kv-list">
            <dt>State</dt>
            <dd>
              <Badge tone={lastOp.state === "promoted" ? "ok" : "muted"}>
                {stageLabel(lastOp.state)}
              </Badge>
            </dd>
            <dt>Operation</dt>
            <dd className="mono">{lastOp.operationId}</dd>
            <dt>Requested by</dt>
            <dd className="mono">{lastOp.requestedBy}</dd>
            <dt>Requested at</dt>
            <dd className="mono">{lastOp.requestedAt}</dd>
            <dt>Previous commit</dt>
            <dd className="mono" style={{ wordBreak: "break-all" }}>{lastOp.previousCommit ?? "—"}</dd>
            <dt>Candidate commit</dt>
            <dd className="mono" style={{ wordBreak: "break-all" }}>{lastOp.candidateCommit ?? "—"}</dd>
            {lastOp.failureReason && (
              <>
                <dt>Failure reason</dt>
                <dd>{lastOp.failureReason}</dd>
              </>
            )}
          </dl>
          {lastOp.state === "recovery" && (
            <p className="form-note" role="alert">
              <strong>Manual intervention is required.</strong> The
              database is intact, but the deployment remains gated —
              ordinary writes are refused — until an operator resolves
              the recovery state. Do not delete the gate or control
              volume; follow the documented recovery procedure.
            </p>
          )}
        </Card>
      )}
      {((updater?.gated || updater?.needsOperator || selfswapNeedsOperator) && !running || stuckOp) && canUpdate && (
        <Card title="Operator recovery required">
          <p className="form-note" role="alert">
            {updater?.gated
              ? "The deployment is gated but no update operation is running. Ordinary writes stay refused until the gate is reconciled — never by deleting the gate file."
              : selfswapNeedsOperator
                ? "The updater self-swap needs operator reconciliation before new updates can run."
                : "The updater needs operator reconciliation before new updates can run."}
            {updater?.needsOperatorCause ? <> Cause: {updater.needsOperatorCause}</> : null}
            {selfswapError ? <> Self-swap error: {selfswapError}</> : null}
          </p>
          <p className="form-note">
            Recovery is evidence-bound: it terminalizes a crash-interrupted
            operation, finalizes a healthy running candidate, or reconciles
            the terminal gate — only when container, environment, journal
            and health proof all agree. It refuses otherwise.
          </p>
          <button
            type="button"
            className="btn btn-primary"
            disabled={recovering}
            onClick={() => void onOperatorRecover()}
          >
            {recovering ? "Recovering…" : stuckOp ? "Cancel stuck operation" : "Recover deployment"}
          </button>
        </Card>
      )}
    </div>
  );
}

export function SettingsPage() {
  const { notify } = useToast();
  // Deep link: #/app/settings?tab=api-tokens (e.g. from Profile).
  const [active, setActive] = useState<TabId>(() => {
    try {
      const tab = new URLSearchParams(
        window.location.hash.split("?")[1] ?? "",
      ).get("tab");
      return TABS.some((t) => t.id === tab) ? (tab as TabId) : "application";
    } catch {
      return "application";
    }
  });
  const [pendingTab, setPendingTab] = useState<TabId | null>(null);
  const [statusSource, setStatusSource] = useState<Source<AppStatus>>(emptySource);
  const [settingsSource, setSettingsSource] = useState<Source<AppSettings>>(emptySource);
  const [loading, setLoading] = useState(true);
  const ticketRef = useRef(0);
  const status = statusSource.data;
  const settings = settingsSource.data;
  const stale = [
    ...(statusSource.staleSince
      ? [{ label: "instance status", since: statusSource.staleSince }]
      : []),
    ...(settingsSource.staleSince
      ? [{ label: "engine settings", since: settingsSource.staleSince }]
      : []),
  ];
  /** Never save from a stale or never-loaded form: it could
   *  overwrite newer engine values with old ones. */
  const savePaused =
    !isDesignPreview &&
    (loading || !settingsSource.hasLoaded || settingsSource.staleSince !== null);

  /** Backend-driven permission: the engine enforces `policy:admin`
   *  for `settings.set`. */
  const canManage = isDesignPreview || hasPermission("policy:admin");

  const load = useCallback(async () => {
    const ticket = ++ticketRef.current;
    setLoading(true);
    const api = getApi();
    const [statusRes, settingsRes] = await Promise.all([
      api.getStatus(),
      api.getSettings(),
    ]);
    if (ticket !== ticketRef.current) return;
    setStatusSource((prev) => applySource<AppStatus>(prev, statusRes, isRecord));
    setSettingsSource((prev) => applySource<AppSettings>(prev, settingsRes, isRecord));
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const saveSettings = async () => {
    if (savePaused) {
      notify("error", "Saving is paused until the engine settings refresh succeeds.");
      return;
    }
    const next = settingsFromForms(applicationForm.values, operationalForm.values);
    const res = await getApi().setSettings(next);
    if (!res.ok) {
      notify("error", safeSettingsError(res.error));
      return;
    }
    setSettingsSource({
      data: res.data,
      error: null,
      staleSince: null,
      hasLoaded: true,
      loadedAt: new Date().toLocaleString(),
    });
    notify("success", "Settings saved.");
  };

  const applicationForm = useSettingsTabForm("application", () => void saveSettings());
  const operationalForm = useSettingsTabForm("operational", () => void saveSettings());
  // The Updates tab has no settings form; its panel renders instead
  // of a form, but the tab machinery expects a form per tab.
  const updatesForm = useSettingsTabForm("updates", () => undefined);
  const apiTokensForm = useSettingsTabForm("api-tokens", () => undefined);

  // Seed the engine-stored fields from the loaded settings. A-D3:
  // re-baseline to the seeded values (same fix as AuthPolicies), so
  // a changed engine value (e.g. a renamed instance) does not mark
  // the form dirty on load, and Reset restores engine values.
  useEffect(() => {
    if (!settings) return;
    applicationForm.resetBaseline({
      ...TAB_INITIAL.application,
      instanceName: settings.instanceName,
    });
    operationalForm.resetBaseline({
      ...TAB_INITIAL.operational,
      logLevel: settings.logLevel,
      auditRetentionDays: String(settings.auditRetentionDays),
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [settings]);

  const forms: Record<TabId, UseFormResult<Record<string, string>>> = {
    application: applicationForm,
    operational: operationalForm,
    updates: updatesForm,
    "api-tokens": apiTokensForm,
  };
  const form = forms[active];

  const anyDirty = Object.values(forms).some((f) => f.dirty);
  // A-D2: sidebar navigation away from a dirty tab prompts first.
  useNavGuard(anyDirty);
  const unsaved = useUnsavedChanges(anyDirty);

  const requestTab = (next: TabId) => {
    if (next === active) return;
    if (form.dirty) {
      setPendingTab(next);
      return;
    }
    setActive(next);
  };

  const renderField = (field: FieldConfig) => {
    if (field.kind === "select") {
      return (
        <Select
          key={field.key}
          label={field.label}
          hint={field.hint}
          options={field.options ?? []}
          disabled={form.isSubmitting}
          {...form.fieldProps(field.key)}
        />
      );
    }
    return (
      <TextField
        key={field.key}
        label={field.label}
        inputMode="numeric"
        hint={field.hint}
        placeholder={field.placeholder}
        disabled={form.isSubmitting}
        {...form.fieldProps(field.key)}
      />
    );
  };

  return (
    <SettingsWorkspace>
      <PageHeader
        drawingNo="MOL-ST-001"
        title="Settings"
        description="Application and operational settings, instance information, and about Molecule."
        actions={
          <Button disabled={loading} onClick={() => void load()}>
            {loading ? "Refreshing…" : "Refresh"}
          </Button>
        }
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <SettingsStaleBanner stale={stale} />
      {!isDesignPreview && !canManage ? (
        <p className="form-note" role="note">
          Saving settings requires the policy:admin permission; the
          Updates subtab requires update:admin. The engine enforces
          both.
        </p>
      ) : null}
      <Tabs tabs={[...TABS]} active={active} onChange={(id) => requestTab(id as TabId)} />
      {active === "api-tokens" ? (
        <Card title="API Tokens">
          <ApiTokensPanel />
        </Card>
      ) : active === "updates" ? (
        <Card title="Updates">
          <UpdatesPanel appVersion={status?.appVersion ?? null} />
        </Card>
      ) : loading && !settingsSource.hasLoaded && !isDesignPreview ? (
        <Card title={TABS.find((t) => t.id === active)?.label}>
          <LoadingState label="Loading engine settings…" />
        </Card>
      ) : settingsSource.error && !settingsSource.hasLoaded && !isDesignPreview ? (
        <Card title={TABS.find((t) => t.id === active)?.label}>
          <ErrorState
            title={
              settingsSource.error.code === "PERMISSION_DENIED"
                ? "You don't have permission to view settings"
                : "Settings unavailable"
            }
            description="Engine settings could not be loaded — unavailable, not the built-in defaults presented as engine values. Saving stays paused until a load succeeds."
            details={safeSettingsError(settingsSource.error)}
            onRetry={() => void load()}
          />
        </Card>
      ) : (
        <Card title={TABS.find((t) => t.id === active)?.label}>
          <form onSubmit={form.handleSubmit} noValidate>
            <ValidationSummary errors={form.errorList} />
            {TAB_FIELDS[active].map(renderField)}
          <div className="login-actions">
            <Button
              variant="primary"
              type="submit"
              loading={form.isSubmitting}
              disabled={!canManage || savePaused}
              title={
                !canManage
                  ? "Requires the policy:admin permission."
                  : savePaused
                    ? "Paused until the engine settings refresh succeeds."
                    : undefined
              }
            >
              Save {TABS.find((t) => t.id === active)?.label.toLowerCase()} settings
            </Button>
            <Button
              variant="ghost"
              type="button"
              disabled={!form.dirty || form.isSubmitting}
              onClick={() => unsaved.requestLeave(() => form.resetForm())}
            >
              Reset changes
            </Button>
          </div>
          </form>
        </Card>
      )}

      <SettingsSecondary title="What the engine stores — and what it does not">
        <p className="form-note">
          Theme is controlled from the shell, not here. The engine
          stores the instance name, log level, and audit retention;
          the other fields on these tabs are proposals the engine
          does not store yet and are not sent when saving. Changing
          a proposal field changes nothing until the engine learns
          to store it.
        </p>
      </SettingsSecondary>

      <Card title="Instance info">
        {loading && !statusSource.hasLoaded && !isDesignPreview ? (
          <LoadingState label="Loading instance info…" />
        ) : statusSource.error && !statusSource.hasLoaded && !isDesignPreview ? (
          <ErrorState
            title="Instance status unavailable"
            description="Instance status could not be loaded — unavailable, not proof the backend is healthy or unhealthy."
            details={safeSettingsError(statusSource.error)}
            onRetry={() => void load()}
          />
        ) : status ? (
          <dl className="kv-list">
            <dt>App version</dt>
            <dd className="mono">{status.appVersion || "Unknown"}</dd>
            <dt>Instance ID</dt>
            <dd className="mono">{status.instanceId || "Unknown"}</dd>
            <dt>API version</dt>
            <dd className="mono">{status.apiVersion || "Unknown"}</dd>
            <dt>Backend status</dt>
            <dd>
              {typeof status.backendAvailable === "boolean" ? (
                <Badge tone={status.backendAvailable ? "ok" : "muted"}>
                  {status.backendAvailable ? "Available" : "Unavailable"}
                </Badge>
              ) : (
                <Badge tone="warning">Unknown</Badge>
              )}
            </dd>
            <dt>First admin required</dt>
            <dd>
              {typeof status.firstAdminRequired === "boolean"
                ? status.firstAdminRequired
                  ? "Yes"
                  : "No"
                : "Unknown"}
            </dd>
          </dl>
        ) : (
          <p className="form-note">
            Instance status unknown — not loaded yet, not proof the
            backend is healthy or unhealthy.
          </p>
        )}
      </Card>

      <SettingsSecondary title="About Molecule">
        <dl className="kv-list">
          <dt>Version</dt>
          <dd className="mono">
            {status?.appVersion || "Unknown — instance status unavailable"}
          </dd>
          <dt>Architecture</dt>
          <dd>Local-first, offline-capable</dd>
          <dt>Stack</dt>
          <dd>Electron + React + TypeScript + Rust AAA engine</dd>
        </dl>
        <p className="form-note">
          Molecule runs entirely on this machine. No data leaves the device, and no cloud account is required.
          The Rust AAA engine runs as a local sidecar process.
        </p>
      </SettingsSecondary>

      <ConfirmDialog
        open={pendingTab !== null}
        title="Discard settings changes?"
        description="You have unsaved changes on this tab. Switching tabs will discard them."
        confirmLabel="Discard changes"
        onConfirm={() => {
          if (pendingTab) {
            form.resetForm();
            setActive(pendingTab);
            setPendingTab(null);
          }
        }}
        onCancel={() => setPendingTab(null)}
      />
      <ConfirmDialog
        open={unsaved.hasPendingNavigation}
        title="Discard settings changes?"
        description="You have unsaved changes. Resetting will discard them."
        confirmLabel="Discard changes"
        onConfirm={unsaved.confirmLeave}
        onCancel={unsaved.cancelLeave}
      />
    </SettingsWorkspace>
  );
}
