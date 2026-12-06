import { useCallback, useEffect, useState } from "react";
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
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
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
 * requirements show before anything is applied; "Update now" runs
 * the supervisor (`app.updateRun`, reusing the prepared operation)
 * — it clones + builds the candidate in `staged`, hands the engine
 * over, restarts it, health-checks it, and promotes or rolls back.
 * There is no background auto-check and no push notification. The
 * supervisor's end-to-end flow is not verified in this build (it
 * needs a live Fedora host run); `update.check` / `update.prepare`
 * / `update.status` are the safe on-demand entry points.
 */
function UpdatesPanel({ appVersion }: { appVersion: string | null }) {
  const { notify } = useToast();
  const [lastOp, setLastOp] = useState<UpdateOperation | null>(null);
  const [check, setCheck] = useState<UpdateCheckResult | null>(null);
  const [manifest, setManifest] = useState<ReleaseManifest | null>(null);
  const [preparedOpId, setPreparedOpId] = useState<string | null>(null);
  const [runResult, setRunResult] = useState<UpdateRunResult | null>(null);
  const [checking, setChecking] = useState(false);
  const [updating, setUpdating] = useState(false);
  const [error, setError] = useState<string | null>(null);

  /** Backend-driven permission: the engine enforces `update:admin`
   *  for every `update.*` method and for `app.updateRun`. */
  const canUpdate = !isDesignPreview && hasPermission("update:admin");

  const loadStatus = useCallback(() => {
    getApi()
      .updateStatus()
      .then((res) => {
        if (res.ok) setLastOp(res.data.operation);
      })
      .catch(() => undefined);
  }, []);

  useEffect(() => {
    loadStatus();
  }, [loadStatus]);

  const handleCheck = async () => {
    setChecking(true);
    setError(null);
    setCheck(null);
    setManifest(null);
    setPreparedOpId(null);
    setRunResult(null);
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
  };

  const handleUpdateNow = async () => {
    setUpdating(true);
    setError(null);
    setRunResult(null);
    const res = await getApi().updateRun(preparedOpId ? { operationId: preparedOpId } : {});
    if (!res.ok) {
      setError(res.error.message);
      setUpdating(false);
      return;
    }
    setRunResult(res.data);
    setLastOp(res.data.operation);
    setUpdating(false);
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
        repository (main branch only), rebuilds it in an isolated
        `staged` release, hands the engine over, and promotes it only
        after health checks pass — or rolls back. There is no
        background auto-check: press “Check for updates” when you
        want to look. Signed releases are not verified in Phase 1.
      </p>
      {!canUpdate && (
        <p className="form-note">
          {isDesignPreview
            ? "Self-update is unavailable in design preview mode (no backend)."
            : "Only an Admin (update:admin) can check for or run updates."}
        </p>
      )}
      <dl className="kv-list">
        <dt>Current version</dt>
        <dd className="mono">{appVersion ?? "—"}</dd>
        <dt>Current commit</dt>
        <dd className="mono">{lastOp?.previousCommit ?? check?.currentCommit ?? "—"}</dd>
      </dl>
      <div className="login-actions" style={{ marginTop: 12 }}>
        <Button variant="primary" type="button" loading={checking} disabled={!canUpdate || checking || updating} onClick={() => void handleCheck()}>
          Check for updates
        </Button>
        <Button variant="ghost" type="button" disabled={checking || updating} onClick={loadStatus}>
          Refresh status
        </Button>
      </div>
      {error && <ErrorState title="Update check failed" description={error} onRetry={() => void handleCheck()} />}
      {check && check.checked && !check.available && (
        <p className="form-note" style={{ marginTop: 12 }}>
          You are up to date{check.currentCommit ? ` (commit ${check.currentCommit.slice(0, 12)})` : ""}.
        </p>
      )}
      {check && !check.checked && (
        <p className="form-note" style={{ marginTop: 12 }}>
          Couldn’t check for updates{check.reason ? `: ${check.reason}` : "."} Try again.
        </p>
      )}
      {check?.available && manifest && (
        <Card title="Update available" >
          <dl className="kv-list">
            <dt>Candidate commit</dt>
            <dd className="mono">{manifest.commit.slice(0, 12)} ({manifest.version})</dd>
            <dt>Changed components</dt>
            <dd className="mono">{manifest.components.join(", ") || "none"}</dd>
            <dt>Restart required</dt>
            <dd>{restartSummary}</dd>
            <dt>Longer startup</dt>
            <dd>{manifest.longStartup ? "Yes (120 s health deadline)" : "No (60 s health deadline)"}</dd>
          </dl>
          <div className="login-actions" style={{ marginTop: 12 }}>
            <Button variant="primary" type="button" loading={updating} disabled={!canUpdate || updating} onClick={() => void handleUpdateNow()}>
              Update now
            </Button>
          </div>
          <p className="form-note">
            The app will enter maintenance mode (new workflow executions
            are refused while it drains), hand the engine over, and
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
              <Badge tone={runResult.outcome === "promoted" ? "ok" : runResult.outcome === "rolled_back" ? "muted" : "muted"}>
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
              <Badge tone={lastOp.state === "promoted" ? "ok" : lastOp.state === "failed" ? "muted" : "muted"}>
                {lastOp.state}
              </Badge>
            </dd>
            <dt>Requested by</dt>
            <dd className="mono">{lastOp.requestedBy}</dd>
            <dt>Requested at</dt>
            <dd className="mono">{lastOp.requestedAt}</dd>
            <dt>Previous commit</dt>
            <dd className="mono">{lastOp.previousCommit?.slice(0, 12) ?? "—"}</dd>
            <dt>Candidate commit</dt>
            <dd className="mono">{lastOp.candidateCommit?.slice(0, 12) ?? "—"}</dd>
            {lastOp.failureReason && (
              <>
                <dt>Failure reason</dt>
                <dd>{lastOp.failureReason}</dd>
              </>
            )}
          </dl>
        </Card>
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
