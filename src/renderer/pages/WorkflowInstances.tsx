import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  TextField,
  Textarea,
} from "../components/primitives";
import {
  Dialog,
  EmptyState,
  ErrorState,
  LoadingState,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import { navigate, useHashRoute } from "../lib/router";
import { formatDateTime } from "../lib/itsm";
import {
  CHECK_STEP_OUTCOMES,
  PERM_WORKFLOW_MANAGE,
  PERM_WORKFLOW_READ,
  PERM_WORKFLOW_SIGNAL,
  actionCapabilityNote,
  actionTypeLabel,
  checkStepOutcomeLabel,
  delegationOf,
  instanceStatusLabel,
  isExpired,
  stepStatusLabel,
  workflowEventLabel,
  type CheckStepOutcome,
} from "../lib/step14";
import type {
  ApiError,
  WorkflowCatalog,
  WorkflowInstance,
  WorkflowInstanceDetail,
} from "../../shared/ipc";
import type { Step5Event } from "../lib/step5";

/**
 * Workflow Instances (ITSM Step 14) — instances list + detail.
 *
 * What this page shows, honestly:
 * - Instances come from the engine (`workflow.listInstances`);
 *   the timeline is built from `molecule.workflow.*` events for
 *   that instance (`events.list` filtered by aggregate id). If the
 *   event stream cannot be read, the timeline says so — it is
 *   never invented.
 * - Signal needs `workflow:signal` (Admin/Operator); cancel,
 *   advance, processTimers and checkStep need `workflow:manage`
 *   (Admin only). Read-Only sees the lists, detail and timeline.
 *   Approver holds no workflow permission, so the page shows the
 *   honest "no permission" state, not an empty list.
 * - `workflow.checkStep` is the only way past `state-check`, and
 *   its outcomes are `completed` / `failed` / `retry` — the engine
 *   has no "skip", so the UI offers none. `workflow.advance`
 *   refuses while a step is in `state-check`: never a blind
 *   re-execute. The operator must inspect the uncertain step and
 *   record what actually happened.
 * - A `relay.job.submit` step runs for real against the Relay
 *   (Step 16) under a human delegation; an instance that failed on
 *   one shows the job's failure code, not a success. Action labels
 *   and capability notes come from the Rust-owned catalogue
 *   (`workflow.catalog.get`, migration v24).
 * - Delegation is shown wherever a relay step exists, with the
 *   fail-closed meaning: absent, mismatched, expired, or
 *   suspended/revoked executor refuses the step.
 */

function statusTone(status: string): "ok" | "warning" | "danger" | "info" | "muted" {
  switch (status) {
    case "completed":
      return "ok";
    case "waiting":
      return "warning";
    case "failed":
      return "danger";
    case "running":
      return "info";
    default:
      return "muted";
  }
}

function stepTone(status: string): "ok" | "warning" | "danger" | "info" | "muted" {
  switch (status) {
    case "completed":
      return "ok";
    case "state-check":
      return "warning";
    case "failed":
      return "danger";
    case "waiting":
    case "running":
      return "info";
    default:
      return "muted";
  }
}

function isTerminal(status: string): boolean {
  return status === "completed" || status === "failed" || status === "cancelled";
}

function routeQuery(route: string): URLSearchParams {
  try {
    return new URLSearchParams(route.split("?")[1] ?? "");
  } catch {
    return new URLSearchParams();
  }
}

function parseJsonObject(text: string): { ok: true; value: Record<string, unknown> } | { ok: false; error: string } {
  const trimmed = text.trim();
  if (trimmed === "") return { ok: true, value: {} };
  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return { ok: false, error: "must be a JSON object (not an array or a bare value)" };
    }
    return { ok: true, value: parsed as Record<string, unknown> };
  } catch (e) {
    return { ok: false, error: e instanceof Error ? e.message : "invalid JSON" };
  }
}

function SignalDialog({
  instance,
  expectedNames,
  onClose,
  onDone,
}: {
  instance: WorkflowInstanceDetail;
  expectedNames: string[];
  onClose: () => void;
  onDone: (next: WorkflowInstance) => void;
}) {
  const { notify } = useToast();
  const [name, setName] = useState(expectedNames.length === 1 ? expectedNames[0] : "");
  const [payloadText, setPayloadText] = useState("{}");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const submit = async () => {
    if (!name.trim()) {
      setError("A signal name is required.");
      return;
    }
    const payload = parseJsonObject(payloadText);
    if (!payload.ok) {
      setError(`Payload: ${payload.error}.`);
      return;
    }
    setBusy(true);
    const res = await getApi().signalWorkflow({
      instanceId: instance.id,
      name: name.trim(),
      payload: payload.value,
    });
    setBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      setError(res.error.message);
      return;
    }
    notify("success", `Signal "${name.trim()}" delivered — instance is now ${res.data.status}.`);
    onDone(res.data);
  };

  return (
    <Dialog
      title={`Send signal — ${instance.id.slice(0, 8)}…`}
      onClose={onClose}
      actions={
        <>
          <Button variant="ghost" onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          <Button onClick={() => void submit()} disabled={busy}>
            {busy ? "Sending…" : "Send signal"}
          </Button>
        </>
      }
    >
      <p className="form-note">
        The signal completes the waiting <code>wait.signal</code> step with
        this name and the instance advances. A wrong name is refused and
        nothing is consumed.
      </p>
      {expectedNames.length > 0 ? (
        <Select
          id="wf-signal-name"
          label="Signal name"
          hint="The instance is waiting on these signal(s)."
          value={name}
          options={expectedNames}
          onChange={(e) => setName(e.target.value)}
          required
        />
      ) : (
        <TextField
          id="wf-signal-name"
          label="Signal name"
          value={name}
          onChange={(e) => setName(e.target.value)}
          autoComplete="off"
          required
        />
      )}
      <Textarea
        id="wf-signal-payload"
        label="Payload (JSON object, optional)"
        hint="Recorded on the signal row; the step's output notes the signal was received."
        rows={3}
        value={payloadText}
        onChange={(e) => setPayloadText(e.target.value)}
      />
      {error ? <p className="form-error">{error}</p> : null}
    </Dialog>
  );
}

function CancelDialog({
  instance,
  onClose,
  onDone,
}: {
  instance: WorkflowInstanceDetail;
  onClose: () => void;
  onDone: (next: WorkflowInstance) => void;
}) {
  const { notify } = useToast();
  const [reason, setReason] = useState("");
  const [confirm, setConfirm] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const submit = async () => {
    if (!reason.trim() || reason.trim().length > 500) {
      setError("A reason of 1–500 characters is required.");
      return;
    }
    if (confirm.trim() !== instance.id) {
      setError("Type the full instance id to confirm the cancellation.");
      return;
    }
    setBusy(true);
    const res = await getApi().cancelWorkflow({ instanceId: instance.id, reason: reason.trim() });
    setBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      setError(res.error.message);
      return;
    }
    notify("success", `Instance ${instance.id} cancelled.`);
    onDone(res.data);
  };

  return (
    <Dialog
      title="Cancel workflow instance"
      onClose={onClose}
      actions={
        <>
          <Button variant="ghost" onClick={onClose} disabled={busy}>
            Keep instance
          </Button>
          <Button variant="danger" onClick={() => void submit()} disabled={busy}>
            {busy ? "Cancelling…" : "Cancel instance"}
          </Button>
        </>
      }
    >
      <p className="form-note">
        Cancelling is terminal: in-flight steps stop and the instance can
        never resume. This is a destructive action, so type the full
        instance id to confirm.
      </p>
      <Textarea
        id="wf-cancel-reason"
        label="Reason"
        hint="1–500 characters; recorded in the audit row."
        rows={3}
        value={reason}
        onChange={(e) => setReason(e.target.value)}
        required
      />
      <TextField
        id="wf-cancel-confirm"
        label={`Type the instance id to confirm: ${instance.id}`}
        value={confirm}
        onChange={(e) => setConfirm(e.target.value)}
        autoComplete="off"
        required
      />
      {error ? <p className="form-error">{error}</p> : null}
    </Dialog>
  );
}

export function WorkflowInstancesPage() {
  const route = useHashRoute();
  const query = routeQuery(route);
  const definitionFilter = query.get("definitionId") ?? "";
  const instanceParam = query.get("instanceId") ?? "";
  const { notify } = useToast();
  const canRead = isDesignPreview || hasPermission(PERM_WORKFLOW_READ);
  const canManage = isDesignPreview || hasPermission(PERM_WORKFLOW_MANAGE);
  const canSignal = isDesignPreview || hasPermission(PERM_WORKFLOW_SIGNAL);
  const [instances, setInstances] = useState<WorkflowInstance[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [catalogue, setCatalogue] = useState<WorkflowCatalog | null>(null);
  const [detail, setDetail] = useState<WorkflowInstanceDetail | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [timeline, setTimeline] = useState<Step5Event[]>([]);
  const [timelineError, setTimelineError] = useState<string | null>(null);
  const [timelineLoading, setTimelineLoading] = useState(false);
  const [showSignal, setShowSignal] = useState(false);
  const [showCancel, setShowCancel] = useState(false);
  const [actionBusy, setActionBusy] = useState(false);
  const [checkOutcome, setCheckOutcome] = useState<Record<string, CheckStepOutcome>>({});
  const [checkNote, setCheckNote] = useState<Record<string, string>>({});
  const [checkBusy, setCheckBusy] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const res = await getApi().listWorkflowInstances({
      ...(definitionFilter ? { definitionId: definitionFilter } : {}),
      limit: 200,
    });
    setLoading(false);
    if (!res.ok) {
      setError(res.error);
      return;
    }
    setInstances(res.data);
  }, [definitionFilter]);

  const loadDetail = useCallback(async (instanceId: string) => {
    setDetail(null);
    setDetailError(null);
    setTimeline([]);
    setTimelineError(null);
    setDetailLoading(true);
    const res = await getApi().describeWorkflow(instanceId);
    setDetailLoading(false);
    if (!res.ok) {
      setDetailError(res.error.message);
      return;
    }
    setDetail(res.data);
    setTimelineLoading(true);
    const events = await getApi().listEvents({ aggregateId: instanceId, limit: 200 });
    setTimelineLoading(false);
    if (!events.ok) {
      setTimelineError(events.error.message);
      return;
    }
    const wfEvents = events.data.events
      .filter((e) => e.eventType.startsWith("molecule.workflow."))
      .sort((a, b) => {
        const at = a.occurredAt.localeCompare(b.occurredAt);
        if (at !== 0) return at;
        return (a.aggregateSequence ?? 0) - (b.aggregateSequence ?? 0);
      });
    setTimeline(wfEvents);
  }, []);

  useEffect(() => {
    if (!canRead) return;
    void load();
    void getApi()
      .getWorkflowCatalog()
      .then((res) => {
        if (res.ok) setCatalogue(res.data);
      })
      .catch(() => {
        // Labels/notes fall back to the raw type string; the engine
        // remains authoritative.
      });
  }, [canRead, load]);

  // Deep link: ?instanceId= opens the detail on mount / navigation.
  useEffect(() => {
    if (!canRead || !instanceParam) return;
    void loadDetail(instanceParam);
  }, [canRead, instanceParam, loadDetail]);

  const refreshDetail = useCallback(async () => {
    if (!detail) return;
    const res = await getApi().describeWorkflow(detail.id);
    if (res.ok) setDetail(res.data);
    const events = await getApi().listEvents({ aggregateId: detail.id, limit: 200 });
    if (events.ok) {
      setTimeline(
        events.data.events
          .filter((e) => e.eventType.startsWith("molecule.workflow."))
          .sort((a, b) => {
            const at = a.occurredAt.localeCompare(b.occurredAt);
            if (at !== 0) return at;
            return (a.aggregateSequence ?? 0) - (b.aggregateSequence ?? 0);
          }),
      );
    }
    void load();
  }, [detail, load]);

  const doAdvance = async () => {
    if (!detail) return;
    setActionBusy(true);
    const res = await getApi().advanceWorkflow(detail.id);
    setActionBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify("success", `Instance advanced — now ${res.data.status}.`);
    await refreshDetail();
  };

  const doProcessTimers = async () => {
    setActionBusy(true);
    const res = await getApi().processWorkflowTimers();
    setActionBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify(
      "success",
      res.data.firedCount === 0
        ? "No timers were due — nothing fired."
        : `${res.data.firedCount} timer${res.data.firedCount === 1 ? "" : "s"} fired.`,
    );
    await refreshDetail();
  };

  const doCheckStep = async (stepKey: string) => {
    if (!detail) return;
    const outcome = checkOutcome[stepKey] ?? "retry";
    setCheckBusy(true);
    const res = await getApi().checkWorkflowStep({
      instanceId: detail.id,
      stepKey,
      outcome,
      note: checkNote[stepKey]?.trim() || undefined,
    });
    setCheckBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify("success", `Step "${stepKey}" checked as ${outcome} — instance is now ${res.data.status}.`);
    await refreshDetail();
  };

  if (!canRead) {
    return (
      <>
        <PageHeader
          drawingNo="MOL-WI-001"
          title="Workflow Instances"
          description="Running, waiting, completed, failed and cancelled workflow instances, with their event timeline."
        />
        <EmptyState
          title="No workflow permission"
          description="Your role holds no workflow permission. Reading instances needs workflow:read (Admin, Operator, Read-Only). The Approver role has no workflow permissions, so there is nothing to show here — this is a permission state, not an empty list."
        />
      </>
    );
  }

  if (loading) return <LoadingState label="Loading workflow instances…" />;
  if (error) {
    return (
      <ErrorState
        title="Could not load workflow instances"
        description={error.message}
        onRetry={() => void load()}
      />
    );
  }

  const columns: Column<WorkflowInstance>[] = [
    {
      key: "id",
      header: "Instance",
      className: "col-id",
      render: (i) => (
        <button type="button" className="link-button" onClick={() => void loadDetail(i.id)}>
          <code>{i.id.slice(0, 8)}…</code>
        </button>
      ),
      sortable: true,
      sortValue: (i) => i.id,
    },
    {
      key: "definition",
      header: "Definition",
      className: "col-id",
      render: (i) => (
        <>
          <code>{i.definitionId}</code> v{i.definitionVersion}
        </>
      ),
      sortable: true,
      sortValue: (i) => i.definitionId,
    },
    {
      key: "status",
      header: "Status",
      render: (i) => <Badge tone={statusTone(i.status)}>{instanceStatusLabel(i.status)}</Badge>,
    },
    { key: "currentStep", header: "Current step", render: (i) => i.currentStep ?? "—" },
    { key: "triggerEvent", header: "Trigger event", className: "col-id", render: (i) => <code>{i.triggerEventId}</code> },
    { key: "startedBy", header: "Started by", render: (i) => i.startedBy },
    { key: "authorizedBy", header: "Authorized by", render: (i) => i.authorizedBy ?? "—" },
    { key: "createdAt", header: "Created", render: (i) => formatDateTime(i.createdAt), sortable: true, sortValue: (i) => i.createdAt },
    { key: "updatedAt", header: "Updated", render: (i) => formatDateTime(i.updatedAt) },
    { key: "completedAt", header: "Completed", render: (i) => (i.completedAt ? formatDateTime(i.completedAt) : "—") },
  ];

  const filters = [
    {
      key: "status",
      label: "Status",
      options: ["running", "waiting", "completed", "failed", "cancelled"],
      getValue: (i: WorkflowInstance) => i.status,
      allLabel: "All statuses",
    },
  ];

  // Detail-derived values (only when a detail is open).
  const stepTypeByKey = new Map(
    (detail?.definition.steps ?? []).map((s) => [s.key, s.type] as const),
  );
  const waitingSignalNames = (detail?.definition.steps ?? [])
    .filter((s) => s.type === "wait.signal")
    .filter((s) => detail?.steps.some((r) => r.stepKey === s.key && r.status === "waiting"))
    .map((s) => String((s.params as Record<string, unknown>).signalName ?? s.key))
    .filter((n) => n !== "");
  const hasStateCheck = (detail?.steps ?? []).some((r) => r.status === "state-check");
  const relayStep = detail?.definition.steps.find((s) => s.type === "relay.job.submit");
  const relayFailedRow = detail?.steps.find(
    (r) => stepTypeByKey.get(r.stepKey) === "relay.job.submit" && r.status === "failed",
  );
  const delegation = delegationOf(detail?.state ?? {});
  const terminal = detail ? isTerminal(detail.status) : false;

  return (
    <>
      <PageHeader
        drawingNo="MOL-WI-001"
        title="Workflow Instances"
        description={
          definitionFilter
            ? `Instances of definition ${definitionFilter}. Running, waiting, completed, failed and cancelled — with the event timeline for each instance.`
            : "Running, waiting, completed, failed and cancelled workflow instances, with the event timeline for each instance."
        }
        meta={
          <span>
            {instances.length} instance{instances.length === 1 ? "" : "s"}
            {definitionFilter ? ` · definition ${definitionFilter}` : ""}
          </span>
        }
        actions={
          <>
            {definitionFilter ? (
              <Button variant="ghost" onClick={() => navigate("/app/workflow-instances")}>
                Clear definition filter
              </Button>
            ) : null}
            {canManage ? (
              <Button variant="primary" onClick={() => void doProcessTimers()} disabled={actionBusy}>
                Process timers
              </Button>
            ) : null}
          </>
        }
      />
      <DataTable
        columns={columns}
        rows={instances}
        rowKey={(i) => i.id}
        searchPlaceholder="Search instances"
        searchText={(i) =>
          `${i.id} ${i.definitionId} ${i.status} ${i.triggerEventId} ${i.startedBy} ${i.authorizedBy ?? ""} ${i.currentStep ?? ""}`
        }
        filters={filters}
        emptyTitle={definitionFilter ? `No instances of ${definitionFilter}` : "No workflow instances"}
        emptyDescription={
          definitionFilter
            ? "This definition has not started any instances yet."
            : "No workflow has started an instance yet. Instances appear here when a definition fires on its trigger event, or when an Admin starts one manually from the Workflows page."
        }
      />
      {detailLoading ? (
        <LoadingState label="Loading instance…" />
      ) : detailError ? (
        <ErrorState
          title="Could not load instance"
          description={detailError}
          onRetry={() => void loadDetail(instanceParam || detail?.id || "")}
        />
      ) : detail ? (
        <div style={{ marginTop: 24 }}>
          <Card title={`Instance ${detail.id}`}>
            {relayFailedRow ? (
              <p className="form-error" role="alert" style={{ marginTop: 0 }}>
                This instance failed on a relay step with{" "}
                <code>RELAY_NOT_IMPLEMENTED</code> — no real Relay exists yet
                (Step 15+). The step refused honestly and wrote no execution
                evidence into any change record. This is a failure, not a
                success.
              </p>
            ) : null}
            <dl className="kv-list">
              <dt>Definition</dt>
              <dd>
                <code>{detail.definitionId}</code> v{detail.definitionVersion} —{" "}
                {detail.definition.name}
              </dd>
              <dt>Status</dt>
              <dd>
                <Badge tone={statusTone(detail.status)}>{instanceStatusLabel(detail.status)}</Badge>
                {detail.duplicate ? " (duplicate re-start — the existing instance was returned, no second instance was created)" : ""}
              </dd>
              <dt>Current step</dt>
              <dd>{detail.currentStep ?? "—"}</dd>
              <dt>Trigger event</dt>
              <dd>
                <code>{detail.triggerEventId}</code>
              </dd>
              <dt>Started by</dt>
              <dd>{detail.startedBy}</dd>
              <dt>Authorized by</dt>
              <dd>{detail.authorizedBy ?? "—"}</dd>
              <dt>Created</dt>
              <dd>{formatDateTime(detail.createdAt)}</dd>
              <dt>Updated</dt>
              <dd>{formatDateTime(detail.updatedAt)}</dd>
              <dt>Completed</dt>
              <dd>{detail.completedAt ? formatDateTime(detail.completedAt) : "—"}</dd>
            </dl>
            <div style={{ display: "flex", gap: 8, flexWrap: "wrap", marginTop: 12 }}>
              {canSignal && !terminal && detail.status === "waiting" ? (
                <Button onClick={() => setShowSignal(true)}>Send signal</Button>
              ) : null}
              {canManage && !terminal ? (
                <>
                  <Button
                    onClick={() => void doAdvance()}
                    disabled={actionBusy || hasStateCheck}
                    title={
                      hasStateCheck
                        ? "A step is in state-check: check it with workflow.checkStep before any advance — never a blind re-execute."
                        : undefined
                    }
                  >
                    Advance
                  </Button>
                  <Button variant="ghost" onClick={() => setShowCancel(true)} disabled={actionBusy}>
                    Cancel instance
                  </Button>
                </>
              ) : null}
              {!canManage && !canSignal ? (
                <p className="form-note">
                  Instance actions need <code>workflow:signal</code> (signal)
                  or <code>workflow:manage</code> (advance, cancel, timers,
                  checkStep). Read-Only sees the instance, timeline and steps.
                </p>
              ) : null}
              <Button variant="ghost" onClick={() => void refreshDetail()}>
                Refresh
              </Button>
              <Button variant="ghost" onClick={() => { setDetail(null); navigate("/app/workflow-instances"); }}>
                Close detail
              </Button>
            </div>
            {hasStateCheck ? (
              <p className="form-note" role="note">
                Advance is disabled while a step is in state-check: the engine
                refuses to re-execute an uncertain step blindly. Inspect the
                step below and record what actually happened with
                workflow.checkStep — that is the only way past state-check.
              </p>
            ) : null}

            {relayStep || delegation ? (
              <>
                <h3 style={{ marginTop: 20 }}>Delegated execution</h3>
                {delegation ? (
                  <dl className="kv-list">
                    <dt>Executor</dt>
                    <dd>{delegation.executor}</dd>
                    <dt>Change</dt>
                    <dd>
                      <code>{delegation.changeId}</code>
                    </dd>
                    <dt>Expires</dt>
                    <dd>
                      {formatDateTime(delegation.expiresAt)}{" "}
                      {isExpired(delegation.expiresAt) ? (
                        <Badge tone="danger">Expired — a relay step will refuse (fail-closed)</Badge>
                      ) : (
                        <Badge tone="ok">Active</Badge>
                      )}
                    </dd>
                    <dt>Authorized by</dt>
                    <dd>{detail.authorizedBy ?? "—"}</dd>
                  </dl>
                ) : (
                  <p className="form-note">
                    No delegation is recorded on this instance. A relay step
                    fails closed without one — it refuses the step and audits{" "}
                    <code>workflow.delegation.refused</code>. Delegation is
                    supplied at start time only (OPEN-14-2: no
                    delegate/rotate method yet).
                  </p>
                )}
                <p className="form-note">
                  Fail-closed: the relay step re-validates the delegation at
                  dispatch and refuses if it is absent, mismatched to the
                  change, expired, or the executor is suspended, revoked, or
                  lacks <code>itsm.change:execute</code> or{" "}
                  <code>aaa.apply:request</code>. And even with a valid
                  delegation there is no real Relay in Step 14 — the step
                  refuses with <code>RELAY_NOT_IMPLEMENTED</code> and never
                  writes execution evidence.
                </p>
              </>
            ) : null}

            <h3 style={{ marginTop: 20 }}>Steps</h3>
            {detail.steps.length === 0 ? (
              <p className="form-note">No step rows recorded yet for this instance.</p>
            ) : (
              <ol>
                {detail.steps.map((row) => {
                  const type = stepTypeByKey.get(row.stepKey) ?? "";
                  const note = type ? actionCapabilityNote(type, catalogue) : null;
                  return (
                    <li key={row.id} style={{ marginBottom: 12 }}>
                      <code>{row.stepKey}</code>
                      {type ? ` — ${actionTypeLabel(type, catalogue)} ` : ""}—{" "}
                      <Badge tone={stepTone(row.status)}>{stepStatusLabel(row.status)}</Badge>{" "}
                      (attempt {row.attempt}/{row.maxAttempts})
                      {row.errorCode ? (
                        <>
                          {" "}— error <code>{row.errorCode}</code>
                        </>
                      ) : null}
                      {row.outputRef ? (
                        <p className="form-note" style={{ margin: "2px 0 0" }}>
                          Output recorded (not shown — it can contain workflow data).
                        </p>
                      ) : null}
                      {note ? (
                        <p className="form-note" style={{ margin: "2px 0 0" }}>{note}</p>
                      ) : null}
                      {row.status === "state-check" ? (
                        <div
                          style={{
                            border: "1px solid var(--surface-border)",
                            borderRadius: 6,
                            padding: 8,
                            marginTop: 6,
                          }}
                        >
                          <p className="form-note" style={{ marginTop: 0 }}>
                            <strong>Uncertain step after a restart.</strong>{" "}
                            The engine expired a stale lease for this step and
                            marked it state-check instead of re-running it.
                            Check what actually happened before anything
                            advances — never a blind re-execute.
                          </p>
                          {canManage ? (
                            <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "flex-end" }}>
                              <div style={{ minWidth: 320, flex: "1 1 320px" }}>
                                <Select
                                  id={`wf-check-outcome-${row.stepKey}`}
                                  label="Outcome"
                                  value={checkOutcome[row.stepKey] ?? "retry"}
                                  options={CHECK_STEP_OUTCOMES.map((o) => ({
                                    value: o,
                                    label: checkStepOutcomeLabel(o),
                                  }))}
                                  onChange={(e) =>
                                    setCheckOutcome((prev) => ({
                                      ...prev,
                                      [row.stepKey]: e.target.value as CheckStepOutcome,
                                    }))
                                  }
                                />
                              </div>
                              <div style={{ minWidth: 220, flex: "1 1 220px" }}>
                                <TextField
                                  id={`wf-check-note-${row.stepKey}`}
                                  label="Note (optional)"
                                  hint="Recorded in the audit row."
                                  value={checkNote[row.stepKey] ?? ""}
                                  onChange={(e) =>
                                    setCheckNote((prev) => ({ ...prev, [row.stepKey]: e.target.value }))
                                  }
                                  autoComplete="off"
                                />
                              </div>
                              <Button onClick={() => void doCheckStep(row.stepKey)} disabled={checkBusy}>
                                Record check
                              </Button>
                            </div>
                          ) : (
                            <p className="form-note">
                              Recording a check needs <code>workflow:manage</code> (Admin only).
                            </p>
                          )}
                        </div>
                      ) : null}
                    </li>
                  );
                })}
              </ol>
            )}

            {detail.timers.length > 0 ? (
              <>
                <h3>Timers</h3>
                <ul>
                  {detail.timers.map((t) => (
                    <li key={t.id}>
                      <code>{t.purpose}</code> — fires {formatDateTime(t.fireAt)} —{" "}
                      {t.fired ? "fired" : "pending"}
                    </li>
                  ))}
                </ul>
              </>
            ) : null}
            {detail.signals.length > 0 ? (
              <>
                <h3>Signals received</h3>
                <ul>
                  {detail.signals.map((s) => (
                    <li key={s.id}>
                      <code>{s.name}</code> — {s.consumed ? "consumed" : "recorded"} ·{" "}
                      {formatDateTime(s.createdAt)}
                    </li>
                  ))}
                </ul>
              </>
            ) : null}

            <h3 style={{ marginTop: 20 }}>Timeline</h3>
            {timelineLoading ? (
              <LoadingState label="Loading timeline…" />
            ) : timelineError ? (
              <p className="form-error">
                Timeline unavailable: {timelineError} — the instance and steps
                above are still the engine&apos;s own records.
              </p>
            ) : timeline.length === 0 ? (
              <p className="form-note">
                No <code>molecule.workflow.*</code> events were found for this
                instance in the event stream.
              </p>
            ) : (
              <ol>
                {timeline.map((event) => {
                  const payload = event.payload as Record<string, unknown>;
                  const stepKey = typeof payload.stepKey === "string" ? payload.stepKey : null;
                  const signalName = typeof payload.signalName === "string" ? payload.signalName : null;
                  const errorCode = typeof payload.errorCode === "string" ? payload.errorCode : null;
                  return (
                    <li key={event.eventId} style={{ marginBottom: 6 }}>
                      <strong>{workflowEventLabel(event.eventType)}</strong>{" "}
                      <code>{event.eventType}</code> · {formatDateTime(event.occurredAt)}
                      {stepKey ? (
                        <>
                          {" "}— step <code>{stepKey}</code>
                        </>
                      ) : null}
                      {signalName ? (
                        <>
                          {" "}— signal <code>{signalName}</code>
                        </>
                      ) : null}
                      {errorCode ? (
                        <>
                          {" "}— <code>{errorCode}</code>
                        </>
                      ) : null}
                    </li>
                  );
                })}
              </ol>
            )}
          </Card>
        </div>
      ) : null}
      {showSignal && detail ? (
        <SignalDialog
          instance={detail}
          expectedNames={waitingSignalNames}
          onClose={() => setShowSignal(false)}
          onDone={() => {
            setShowSignal(false);
            void refreshDetail();
          }}
        />
      ) : null}
      {showCancel && detail ? (
        <CancelDialog
          instance={detail}
          onClose={() => setShowCancel(false)}
          onDone={() => {
            setShowCancel(false);
            void refreshDetail();
          }}
        />
      ) : null}
    </>
  );
}
