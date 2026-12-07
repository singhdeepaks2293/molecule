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
import {
  combineValidators,
  matchesPattern,
  required,
  useForm,
  useNavGuard,
  useUnsavedChanges,
  type UseFormResult,
} from "../lib/forms";
import type {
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
};

const TAB_INITIAL: Record<TabId, Record<string, string>> = {
  application: { instanceName: "Molecule", language: "en", startupScreen: "overview", confirmDestructive: "always" },
  operational: { logLevel: "info", auditRetentionDays: "365", healthCheckIntervalSeconds: "30", sessionWarningMinutes: "5" },
  // The Updates tab has no settings form fields; it renders its own
  // panel (self-update #35) instead of the form.
  updates: {},
};

const TAB_VALIDATORS: Record<TabId, Record<string, ReturnType<typeof wholeNumber>>> = {
  application: {},
  operational: {
    auditRetentionDays: wholeNumber("Audit retention"),
    healthCheckIntervalSeconds: wholeNumber("Health check interval"),
    sessionWarningMinutes: wholeNumber("Session expiry warning"),
  },
  updates: {},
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
};

function stageLabel(state: string | null | undefined): string {
  if (!state) return "—";
  return STAGE_LABELS[state] ?? state;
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
  const [updating, setUpdating] = useState(false);
  const [running, setRunning] = useState(false);
  const [reconnecting, setReconnecting] = useState(false);
  const [needsReconfirm, setNeedsReconfirm] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const runningRef = useRef(false);
  runningRef.current = running;
  const logPaneRef = useRef<HTMLPreElement | null>(null);
  const logLines = updater?.logTail ?? [];
  // Keep the live log pinned to the newest line while it streams.
  useEffect(() => {
    const el = logPaneRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [logLines.length, running]);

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
  const currentCommit =
    updater?.currentCommit ?? check?.currentCommit ?? lastOp?.previousCommit ?? null;
  const liveStage = updater?.stage ?? updater?.state ?? lastOp?.state ?? null;
  const provisional =
    liveStage === "provisional" || updater?.provisional === true;

  const loadStatus = useCallback(async () => {
    const [statusRes, updaterRes] = await Promise.allSettled([
      getApi().updateStatus(),
      getApi().updaterStatus(),
    ]);
    let reachable = false;
    if (statusRes.status === "fulfilled" && statusRes.value.ok) {
      reachable = true;
      const op = statusRes.value.data.operation;
      setLastOp(op);
      if (op && TERMINAL_STATES.has(op.state)) {
        if (runningRef.current) {
          setRunning(false);
          if (op.state === "failed" || op.state === "cancelled") {
            // The prepared operation is terminal: retrying must
            // re-prepare a fresh operation, never re-approve this
            // one (live 2026-12-07: witness bound expectedState
            // 'verifying' against the failed row).
            setNeedsReconfirm(true);
            setError(op.failureReason ?? "The update attempt failed before it ran.");
          }
          if (op.state === "promoted") notify("success", "Update promoted — running the new release.");
          else if (op.state === "rolled_back")
            notify("error", "The candidate failed health and was rolled back to the previous release.");
          else if (op.state === "recovery")
            notify("error", "Manual recovery is required — the deployment remains gated.");
        } else if ((op.state === "failed" || op.state === "cancelled") && op.failureReason) {
          // Page load after a failed attempt: show the execute
          // failure reason, not just a witness/refusal error from
          // a later retry click (live 2026-12-07).
          setNeedsReconfirm(true);
          setError((prev) => prev ?? op.failureReason);
        }
      } else if (op && !TERMINAL_STATES.has(op.state) && op.state !== "verifying") {
        // A run is in flight (possibly started before this page load).
        setRunning(true);
      }
    }
    if (updaterRes.status === "fulfilled" && updaterRes.value.ok) {
      setUpdater(updaterRes.value.data);
      const execFail = (updaterRes.value.data as { lastExecuteFailure?: { error?: string } })
        .lastExecuteFailure;
      if (execFail?.error) setError((prev) => prev ?? execFail.error!);
    }
    // During the container swap the API is briefly unreachable:
    // that is an expected stage, not an error.
    setReconnecting(runningRef.current && !reachable);
  }, [notify]);

  useEffect(() => {
    void loadStatus();
  }, [loadStatus]);

  useEffect(() => {
    if (!running) return;
    const timer = setInterval(() => void loadStatus(), 2000);
    return () => clearInterval(timer);
  }, [running, loadStatus]);

  const handleCheck = async () => {
    setChecking(true);
    setError(null);
    setCheck(null);
    setManifest(null);
    setPreparedOpId(null);
    setRunResult(null);
    setDockerRun(null);
    setNeedsReconfirm(false);
    const res = await getApi().updateCheck();
    if (!res.ok) {
      setError(res.error.message);
      setChecking(false);
      return;
    }
    setCheck(res.data);
    if (res.data.available) {
      // Prepare the candidate so the classification + restart
      // requirements show before the user confirms the update.
      const prep = await getApi().updatePrepare();
      if (!prep.ok) {
        setError(prep.error.message);
      } else if (prep.data.available) {
        setManifest(prep.data.manifest);
        setPreparedOpId(prep.data.operation.operationId);
        setLastOp(prep.data.operation);
      } else {
        setCheck({ checked: true, available: false, currentCommit: prep.data.currentCommit, candidateCommit: prep.data.candidateCommit });
      }
    }
    setChecking(false);
    void loadStatus();
  };

  const handleUpdateNow = async () => {
    setUpdating(true);
    setError(null);
    setRunResult(null);
    setDockerRun(null);
    let operationId = preparedOpId;
    let candidateCommit = manifest?.commit ?? null;
    if (needsReconfirm || (lastOp && TERMINAL_STATES.has(lastOp.state) && lastOp.operationId === preparedOpId)) {
      // Retry after a refused/failed attempt: the old operation is
      // terminal (or its approval consumed), so prepare a FRESH
      // operation first. Only proceed when the fresh candidate is
      // exactly the one the Admin just re-confirmed; a moved
      // candidate is shown for a new confirmation, never run.
      const prep = await getApi().updatePrepare();
      if (!prep.ok) {
        setUpdating(false);
        setError(prep.error.message);
        return;
      }
      if (!prep.data.available) {
        setUpdating(false);
        setNeedsReconfirm(false);
        setManifest(null);
        setPreparedOpId(null);
        setCheck({ checked: true, available: false, currentCommit: prep.data.currentCommit, candidateCommit: prep.data.candidateCommit });
        return;
      }
      setManifest(prep.data.manifest);
      setPreparedOpId(prep.data.operation.operationId);
      setLastOp(prep.data.operation);
      if (candidateCommit && prep.data.manifest.commit !== candidateCommit) {
        setUpdating(false);
        setNeedsReconfirm(true);
        setError(
          `The candidate changed to ${prep.data.manifest.commit} since the last attempt. ` +
          "Review the new candidate below and confirm again — it was not approved or run.",
        );
        return;
      }
      operationId = prep.data.operation.operationId;
      candidateCommit = prep.data.manifest.commit;
    }
    const res = await getApi().updateRun({
      ...(operationId ? { operationId } : {}),
      ...(candidateCommit ? { candidateCommit } : {}),
    });
    setUpdating(false);
    if (!res.ok) {
      setError(res.error.message);
      setNeedsReconfirm(true);
      return;
    }
    if ("accepted" in res.data) {
      // Docker/web: asynchronous acceptance; poll the operation.
      setDockerRun(res.data);
      if (res.data.accepted) {
        setNeedsReconfirm(false);
        setRunning(true);
        notify(
          "success",
          res.data.alreadyRunning
            ? "That update is already running — showing its live stage."
            : "Update accepted — approval recorded; the updater is running it.",
        );
        void loadStatus();
      } else {
        // Refused/unavailable/expired approval: retrying always
        // means re-confirming — approval is single-use and is
        // never silently re-issued.
        setNeedsReconfirm(true);
        setError(res.data.reason ?? "The updater refused the run request.");
        void loadStatus();
      }
      return;
    }
    // Electron: blocking terminal outcome.
    setRunResult(res.data);
    setLastOp(res.data.operation);
    if (res.data.outcome === "promoted") {
      notify("success", "Update installed — the app is restarting from the new release.");
    } else if (res.data.outcome === "rolled_back") {
      notify("error", "The candidate failed health and was rolled back to the previous release.");
    } else if (res.data.outcome === "recovery") {
      notify("error", "The update could not be rolled back safely — manual recovery is required.");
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
        <dd className="mono">{appVersion ?? "—"}</dd>
        <dt>Current commit</dt>
        <dd className="mono" style={{ wordBreak: "break-all" }}>{currentCommit ?? "—"}</dd>
        <dt>Trusted updater key</dt>
        <dd className="mono" style={{ wordBreak: "break-all" }}>
          {updater?.publicKeyFingerprint ?? "— (not adopted / sidecar unavailable)"}
        </dd>
        {approval && (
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
        <Button variant="primary" type="button" loading={checking} disabled={!canUpdate || checking || updating || running} onClick={() => void handleCheck()}>
          Check for updates
        </Button>
        <Button variant="ghost" type="button" disabled={checking || updating} onClick={() => void loadStatus()}>
          Refresh status
        </Button>
      </div>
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
      {(running || reconnecting) && (
        <Card title="Update running">
          <dl className="kv-list">
            <dt>Stage</dt>
            <dd>
              {reconnecting
                ? "Restarting — reconnecting…"
                : provisional
                  ? "Candidate healthy — restarting to finish"
                  : stageLabel(liveStage)}
            </dd>
            <dt>Operation</dt>
            <dd className="mono">{lastOp?.operationId ?? dockerRun?.operationId ?? "—"}</dd>
          </dl>
          <pre
            ref={logPaneRef}
            className="mono"
            aria-live="polite"
            aria-label="Live update log"
            style={{
              marginTop: 12,
              maxHeight: 260,
              overflowY: "auto",
              overflowX: "auto",
              whiteSpace: "pre-wrap",
              wordBreak: "break-all",
              fontSize: 12,
              lineHeight: 1.5,
              padding: "10px 12px",
              border: "1px solid var(--border, #d8d2c4)",
              borderRadius: 6,
              background: "var(--surface-muted, #f3f0e8)",
            }}
          >
            {logLines.length
              ? logLines.join("\n")
              : reconnecting
                ? "Restarting — reconnecting…"
                : "Waiting for updater output…"}
          </pre>
          <p className="form-note">
            The container restarts twice during an update (candidate
            start, then final promotion), so this page will briefly
            lose contact each time and reconnect on its own. Ordinary
            writes are refused while the deployment is gated for the
            update.
          </p>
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
              {manifest.previousCommit || currentCommit || "—"}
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
          {needsReconfirm && (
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
              disabled={!canUpdate || updating || running || updaterUnavailable}
              onClick={() => void handleUpdateNow()}
            >
              {needsReconfirm ? "Re-confirm and retry update" : "Update now"}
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
      {updater?.gated && (!lastOp || TERMINAL_STATES.has(lastOp.state)) && !running && (
        <p className="form-note" role="alert">
          The deployment is gated but no update operation is running.
          That is an operator error state: ordinary writes stay refused
          until the gate is reconciled through the documented recovery
          procedure — never by deleting the gate file.
        </p>
      )}
    </div>
  );
}

export function SettingsPage() {
  const { notify } = useToast();
  const [active, setActive] = useState<TabId>("application");
  const [pendingTab, setPendingTab] = useState<TabId | null>(null);
  const [status, setStatus] = useState<AppStatus | null>(null);
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  /** Backend-driven permission: the engine enforces `policy:admin`
   *  for `settings.set`. */
  const canManage = isDesignPreview || hasPermission("policy:admin");

  const load = useCallback(() => {
    setLoading(true);
    setError(null);
    const api = getApi();
    Promise.all([api.getStatus(), api.getSettings()])
      .then(([statusRes, settingsRes]) => {
        if (!statusRes.ok) setError(statusRes.error.message);
        else setStatus(statusRes.data);
        if (!settingsRes.ok) {
          if (!statusRes.ok) setError(settingsRes.error.message);
        } else {
          setSettings(settingsRes.data);
        }
        setLoading(false);
      })
      .catch(() => {
        setError("Could not load instance information.");
        setLoading(false);
      });
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  const saveSettings = async () => {
    const next = settingsFromForms(applicationForm.values, operationalForm.values);
    const res = await getApi().setSettings(next);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    setSettings(res.data);
    notify("success", "Settings saved.");
  };

  const applicationForm = useSettingsTabForm("application", () => void saveSettings());
  const operationalForm = useSettingsTabForm("operational", () => void saveSettings());
  // The Updates tab has no settings form; its panel renders instead
  // of a form, but the tab machinery expects a form per tab.
  const updatesForm = useSettingsTabForm("updates", () => undefined);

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
    <div>
      <PageHeader drawingNo="MOL-ST-001" title="Settings" description="Application and operational settings, instance information, and about Molecule." />
      <p className="form-note" style={{ marginTop: 0, marginBottom: 16 }}>
        Theme is controlled from the shell, not here. The engine stores
        the instance name, log level, and audit retention; the other
        fields on these tabs are proposals the engine does not store yet
        and are not sent when saving.
      </p>
      <Tabs tabs={[...TABS]} active={active} onChange={(id) => requestTab(id as TabId)} />
      {active === "updates" ? (
        <Card title="Updates">
          <UpdatesPanel appVersion={status?.appVersion ?? null} />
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
              disabled={!canManage}
              title={canManage ? undefined : "Requires the policy:admin permission."}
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

      <div className="card-grid" style={{ marginTop: 20 }}>
        <Card title="Instance info">
          {loading ? (
            <LoadingState label="Loading instance info…" />
          ) : error ? (
            <ErrorState title="Could not load instance info" description={error} onRetry={load} />
          ) : status ? (
            <dl className="kv-list">
              <dt>App version</dt>
              <dd className="mono">{status.appVersion}</dd>
              <dt>Instance ID</dt>
              <dd className="mono">{status.instanceId}</dd>
              <dt>API version</dt>
              <dd className="mono">{status.apiVersion}</dd>
              <dt>Backend status</dt>
              <dd>
                <Badge tone={status.backendAvailable ? "ok" : "muted"}>
                  {status.backendAvailable ? "Available" : "Unavailable"}
                </Badge>
              </dd>
              <dt>First admin required</dt>
              <dd>{status.firstAdminRequired ? "Yes" : "No"}</dd>
            </dl>
          ) : (
            <p className="form-note">No instance information available.</p>
          )}
        </Card>
        <Card title="About Molecule">
          <dl className="kv-list">
            <dt>Version</dt>
            <dd className="mono">0.2.0-phase-c</dd>
            <dt>Architecture</dt>
            <dd>Local-first, offline-capable</dd>
            <dt>Stack</dt>
            <dd>Electron + React + TypeScript + Rust AAA engine</dd>
          </dl>
          <p className="form-note">
            Molecule runs entirely on this machine. No data leaves the device, and no cloud account is required.
            The Rust AAA engine runs as a local sidecar process.
          </p>
        </Card>
      </div>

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
    </div>
  );
}
