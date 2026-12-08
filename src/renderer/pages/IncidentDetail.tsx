import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  TextField,
  Textarea,
  ValidationSummary,
} from "../components/primitives";
import {
  ConfirmDialog,
  Dialog,
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import {
  getApi,
  hasPermission,
  isDesignPreview,
} from "../lib/api";
import { useToast } from "../lib/toast";
import {
  combineValidators,
  maxLength,
  required,
  useForm,
  useUnsavedChanges,
} from "../lib/forms";
import { navigate } from "../lib/router";
import type {
  ApiError,
  CustomFieldDefinition,
  Incident,
  IntelDecision,
  IncidentActivity,
  IncidentAttachment,
  IncidentLifecycleState,
  IncidentPriority,
  IncidentResolutionCode,
  Role,
  UserSummary,
} from "../../shared/ipc";
import { decisionStateLabel } from "../lib/step9";
import {
  ALLOWED_NEXT,
  INCIDENT_CATEGORIES,
  PERM_CHANGE_WRITE,
  PERM_INCIDENT_READ,
  PERM_INCIDENT_WRITE,
  PERM_RECORD_DELETE,
  UNAVAILABLE_RESOLUTION_CODES,
  assignableUsers,
  derivePriority,
  formatBytes,
  formatDateTime,
  isReopen,
  pendingReasonLabel,
  resolutionCodeLabel,
  resolutionCodesForState,
  setPendingChangePrefill,
  stateLabel,
} from "../lib/itsm";
import { SlaStatusCard } from "../components/SlaStatus";
import {
  IncidentsSecondary,
  IncidentsStaleBanner,
  IncidentsWorkspace,
  safeIncidentError,
  useIncidentsLoad,
} from "./IncidentsWorkspace";
import { step4Problems } from "../lib/step4Api";
import {
  PERM_PROBLEM_WRITE,
  setPendingProblemPrefill,
} from "../lib/itsmStep4";

function priorityTone(p: string): "danger" | "warning" | "info" | "muted" {
  if (p === "P1") return "danger";
  if (p === "P2") return "warning";
  if (p === "P3") return "info";
  return "muted";
}

function stateTone(s: string): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (s) {
    case "new":
    case "triaged":
      return "info";
    case "in-progress":
      return "warning";
    case "pending":
      return "muted";
    case "resolved":
      return "ok";
    case "closed":
      return "muted";
    case "cancelled":
      return "danger";
    default:
      return "muted";
  }
}

function activityTone(
  kind: string,
): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (kind) {
    case "comment":
      return "info";
    case "work-note":
      return "warning";
    case "state-change":
      return "ok";
    case "assignment":
      return "info";
    default:
      return "muted";
  }
}

function activityLabel(kind: string): string {
  switch (kind) {
    case "comment":
      return "Comment";
    case "work-note":
      return "Work note (private)";
    case "state-change":
      return "State change";
    case "assignment":
      return "Assignment";
    case "system":
      return "System";
    default:
      return kind;
  }
}

function customFieldDisplay(value: unknown): string {
  if (value === null || value === undefined) return "—";
  if (typeof value === "boolean") return value ? "Yes" : "No";
  return String(value);
}

/* ---------- Small one-field dialogs (reason / note / text) ---------- */

function ReasonDialog({
  title,
  description,
  confirmLabel,
  reasonLabel = "Reason",
  reasonHint,
  onClose,
  onSubmit,
}: {
  title: string;
  description: string;
  confirmLabel: string;
  reasonLabel?: string;
  reasonHint?: string;
  onClose: () => void;
  onSubmit: (reason: string) => void;
}) {
  const form = useForm<{ reason: string }>({
    initialValues: { reason: "" },
    fields: { reason: { label: reasonLabel, id: "action-reason" } },
    validators: { reason: required("A reason is required.") },
    onSubmit: (v) => onSubmit(v.reason.trim()),
  });
  return (
    <Dialog title={title} onClose={onClose}>
      <p>{description}</p>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Textarea
          label={reasonLabel}
          required
          hint={reasonHint}
          rows={3}
          {...form.fieldProps("reason")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            {confirmLabel}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

/* ---------- Detail page ---------- */

export function IncidentDetailPage({ number }: { number: string }) {
  const { notify } = useToast();
  const [incident, setIncident] = useState<Incident | null>(null);
  const [intelDecisions, setIntelDecisions] = useState<IntelDecision[]>([]);
  const [activities, setActivities] = useState<IncidentActivity[]>([]);
  const [attachments, setAttachments] = useState<IncidentAttachment[]>([]);
  const [definitions, setDefinitions] = useState<CustomFieldDefinition[]>([]);
  const [users, setUsers] = useState<UserSummary[]>([]);
  const [roles, setRoles] = useState<Role[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [action, setAction] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [busy, setBusy] = useState(false);
  const [unavailableSources, setUnavailableSources] = useState<string[]>([]);
  const loadGuard = useIncidentsLoad();

  const canRead = isDesignPreview || hasPermission(PERM_INCIDENT_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_INCIDENT_WRITE);
  const canDelete = isDesignPreview || hasPermission(PERM_RECORD_DELETE);
  const canCreateChange =
    isDesignPreview || hasPermission(PERM_CHANGE_WRITE);
  const canCreateProblem =
    isDesignPreview || hasPermission(PERM_PROBLEM_WRITE);

  const assignable = useMemo(
    () => assignableUsers(users, roles),
    [users, roles],
  );

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const api = getApi();
    const res = await api.getIncident(number);
    if (!res.ok) {
      // Failed refresh keeps the last-good incident labelled stale;
      // only a first-load failure is unavailable.
      if (!loadGuard.fail(ticket)) setError(res.error);
      setLoading(false);
      return;
    }
    setError(null);
    setIncident(res.data);
    const [actRes, attRes, defRes, usersRes, rolesRes, intelRes] = await Promise.all([
      api.listIncidentActivities(number),
      api.listIncidentAttachments(number),
      api.listCustomFieldDefinitions(true),
      api.listUsers(),
      api.listRoles(),
      api.listIntelDecisions({ sourceRecordId: res.data.id, limit: 50 }),
    ]);
    if (intelRes.ok) setIntelDecisions(intelRes.data);
    if (actRes.ok) setActivities(actRes.data);
    if (attRes.ok) setAttachments(attRes.data);
    if (defRes.ok) setDefinitions(defRes.data);
    if (usersRes.ok) setUsers(usersRes.data);
    if (rolesRes.ok) setRoles(rolesRes.data);
    // A failed secondary source is unavailable/stale, never silently
    // empty: name it, and keep the stale label if we had good data.
    const failed = [
      ["activity timeline", actRes],
      ["attachments", attRes],
      ["custom-field definitions", defRes],
      ["users", usersRes],
      ["roles", rolesRes],
      ["intelligence decisions", intelRes],
    ].filter(([, r]) => !(r as { ok: boolean }).ok).map(([name]) => name as string);
    setUnavailableSources(failed);
    if (failed.length === 0) loadGuard.succeed(ticket);
    else loadGuard.fail(ticket);
    setLoading(false);
  }, [number, loadGuard]);

  useEffect(() => {
    void load();
  }, [load]);

  /** Runs a mutation, surfaces engine errors honestly, reloads on success. */
  const runMutation = async (
    label: string,
    call: () => Promise<{ ok: boolean; error?: ApiError }>,
  ): Promise<boolean> => {
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      setAction(null);
      return true;
    }
    setBusy(true);
    const res = await call();
    setBusy(false);
    if (!res.ok) {
      if (res.error?.code === "CONFLICT") {
        notify(
          "error",
          "This incident changed since it was loaded. Reloading with the latest version — please retry.",
        );
        await load();
      } else {
        notify("error", safeIncidentError(res.error));
      }
      return false;
    }
    notify("success", label);
    setAction(null);
    await load();
    return true;
  };

  if (!canRead && !isDesignPreview) {
    return (
      <IncidentsWorkspace view="detail">
        <PageHeader drawingNo={number}
          title={`Incident ${number}`}
          description="Incident detail."
        />
        <ErrorState
          title="You don't have permission to view incidents"
          description="Your account does not have the itsm.incident:read permission. In Step 2, Approvers hold no ITSM permission, so they cannot read incidents yet."
          details="Missing permission: itsm.incident:read"
        />
      </IncidentsWorkspace>
    );
  }

  if (!incident) {
    return (
      <IncidentsWorkspace view="detail">
        <PageHeader drawingNo={number}
          title={`Incident ${number}`}
          description="Loading incident detail…"
        />
        {loading ? (
          <>
            <LoadingState label="Loading incident…" />
            <Skeleton lines={6} label="Loading incident" />
          </>
        ) : error ? (
          <ErrorState
            title={
              error.code === "PERMISSION_DENIED"
                ? "You don't have permission to view this incident"
                : "Could not load incident"
            }
            description={
              error.code === "PERMISSION_DENIED"
                ? "Your account does not have the itsm.incident:read permission."
                : `Incident ${number} could not be loaded. It may have been deleted, or the number may be wrong.`
            }
            details={safeIncidentError(error)}
            onRetry={() => void load()}
          />
        ) : (
          <ErrorState
            title="Could not load incident"
            description={`Incident ${number} could not be loaded.`}
            onRetry={() => void load()}
          />
        )}
      </IncidentsWorkspace>
    );
  }

  const inc = incident;
  const state = inc.lifecycleState;
  const nextStates = ALLOWED_NEXT[state];
  const isTerminal = state === "closed" || state === "cancelled";
  const higherPriorities = (["P1", "P2", "P3", "P4"] as IncidentPriority[]).filter(
    (p) => Number(p.slice(1)) < Number(inc.effectivePriority.slice(1)),
  );
  const canEscalate = higherPriorities.length > 0;

  const doTransition = (to: IncidentLifecycleState, extra?: Record<string, unknown>) =>
    runMutation(`Incident ${inc.number} moved to ${stateLabel(to)}.`, () =>
      getApi().transitionIncident({
        number: inc.number,
        version: inc.version,
        toState: to,
        ...extra,
      }),
    );

  const actionButtons: { label: string; action: string; disabled?: boolean; title?: string; danger?: boolean }[] = [];
  if (nextStates.includes("triaged"))
    actionButtons.push({ label: "Triage…", action: "triage" });
  if (nextStates.includes("in-progress") && !isReopen(state, "in-progress"))
    actionButtons.push({
      label: state === "pending" ? "Resume work" : "Start work",
      action: "start",
    });
  if (nextStates.includes("pending"))
    actionButtons.push({ label: "Move to pending…", action: "pending" });
  if (nextStates.includes("in-progress") && isReopen(state, "in-progress"))
    actionButtons.push({ label: "Reopen…", action: "reopen" });
  if (nextStates.includes("new"))
    actionButtons.push({ label: "Reopen…", action: "reopen" });
  if (nextStates.includes("resolved"))
    actionButtons.push({ label: "Resolve…", action: "resolve" });
  if (nextStates.includes("closed"))
    actionButtons.push({ label: "Close…", action: "close" });
  if (nextStates.includes("cancelled"))
    actionButtons.push({ label: "Cancel…", action: "cancel", danger: true });

  return (
    <IncidentsWorkspace view="detail">
      <PageHeader drawingNo={number}
        title={`${inc.number} — ${inc.title}`}
        description={`${stateLabel(state)} · Priority ${inc.effectivePriority}${inc.priorityOverride ? " (override)" : ""} · ${inc.category}`}
        actions={
          <>
            <Button onClick={() => void load()} loading={loading}>
              Refresh
            </Button>
            <Button onClick={() => navigate("/app/incidents")}>
              Back to incidents
            </Button>
          </>
        }
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <IncidentsStaleBanner staleSince={loadGuard.staleSince} />
      {unavailableSources.length > 0 ? (
        <p className="form-note" role="alert">
          Unavailable from the engine: {unavailableSources.join(", ")}. Those
          sections are not empty — they could not be loaded.
        </p>
      ) : null}

      <p style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
        <Badge tone={stateTone(state)}>{stateLabel(state)}</Badge>
        <Badge tone={priorityTone(inc.effectivePriority)}>
          {inc.effectivePriority}
          {inc.priorityOverride ? " (override)" : ""}
        </Badge>
        {inc.majorIncident ? <Badge tone="danger">Major incident</Badge> : null}
        {inc.reopenCount > 0 ? (
          <Badge tone="warning">Reopened {inc.reopenCount} time{inc.reopenCount === 1 ? "" : "s"}</Badge>
        ) : null}
        {inc.ownership !== "molecule" ? (
          <Badge tone="warning">
            Read-only mirror — owned by {inc.originSystem} ({inc.originInstance})
          </Badge>
        ) : null}
      </p>

      <Card title="Lifecycle actions">
        {!canWrite ? (
          <p className="form-note">
            You have read-only access to this incident (missing
            permission: itsm.incident:write). Actions below are disabled.
          </p>
        ) : null}
        {isTerminal ? (
          <p className="form-note">
            This incident is {stateLabel(state)} (terminal).
            {state === "closed"
              ? " It can still be reopened."
              : " No further lifecycle actions are available."}
          </p>
        ) : null}
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          {actionButtons.map((b) => (
            <Button
              key={b.action}
              variant={b.danger ? "danger" : "secondary"}
              disabled={!canWrite || busy}
              title={
                !canWrite
                  ? "Requires the itsm.incident:write permission."
                  : undefined
              }
              onClick={() => {
                if (b.action === "start") {
                  void doTransition("in-progress");
                } else {
                  setAction(b.action);
                }
              }}
            >
              {b.label}
            </Button>
          ))}
          {!isTerminal ? (
            <>
              <Button
                disabled={!canWrite || busy}
                title={
                  !canWrite
                    ? "Requires the itsm.incident:write permission."
                    : undefined
                }
                onClick={() => setAction("assign")}
              >
                Assign…
              </Button>
              <Button
                disabled={!canWrite || busy || !canEscalate}
                title={
                  !canWrite
                    ? "Requires the itsm.incident:write permission."
                    : !canEscalate
                      ? "Already at the highest priority P1 — escalation cannot raise it further."
                      : undefined
                }
                onClick={() => setAction("escalate")}
              >
                Escalate…
              </Button>
              {inc.majorIncident ? (
                <Button
                  disabled={!canWrite || busy}
                  title={
                    !canWrite
                      ? "Requires the itsm.incident:write permission."
                      : undefined
                  }
                  onClick={() => setAction("clear-major")}
                >
                  Clear major…
                </Button>
              ) : (
                <Button
                  disabled={!canWrite || busy}
                  title={
                    !canWrite
                      ? "Requires the itsm.incident:write permission."
                      : undefined
                  }
                  onClick={() => setAction("declare-major")}
                >
                  Declare major…
                </Button>
              )}
            </>
          ) : null}
          <Button
            disabled={!canWrite || busy}
            title={
              !canWrite
                ? "Requires the itsm.incident:write permission."
                : undefined
            }
            onClick={() => setAction("edit")}
          >
            Edit details…
          </Button>
          <Button
            variant="primary"
            disabled={!canCreateChange || busy}
            title={
              !canCreateChange
                ? "Requires the itsm.change:write permission."
                : "Open the change form pre-filled from this incident. The change still needs its own approval — the incident link is evidence, not approval."
            }
            onClick={() => {
              setPendingChangePrefill({
                origin: "incident",
                incidentNumber: inc.number,
                incidentId: inc.id,
                title: `Fix: ${inc.title}`,
                description: inc.description,
                configurationItemIds: inc.configurationItemId
                  ? [inc.configurationItemId]
                  : [],
              });
              navigate("/app/changes");
            }}
          >
            Create change…
          </Button>
          <Button
            disabled={!canCreateProblem || busy}
            title={
              !canCreateProblem
                ? "Requires the itsm.problem:write permission."
                : "Open the problem form pre-filled from this incident. The incident is linked as evidence; resolving the problem never auto-closes the incident."
            }
            onClick={() => {
              setPendingProblemPrefill({
                origin: "incident",
                incidentNumber: inc.number,
                incidentId: inc.id,
                title: inc.title,
                description: inc.description,
              });
              navigate("/app/problems");
            }}
          >
            Create problem…
          </Button>
          <Button
            variant="danger"
            disabled={!canDelete || busy}
            title={
              !canDelete
                ? "Requires the itsm.record:delete permission (Admin only)."
                : undefined
            }
            onClick={() => setConfirmDelete(true)}
          >
            Delete…
          </Button>
        </div>
        <p className="form-note" style={{ marginBottom: 0 }}>
          Only the legal next states from {stateLabel(state)} are offered
          as actions
          {nextStates.length > 0
            ? `: ${nextStates.map((s) => stateLabel(s)).join(", ")}.`
            : "."}{" "}
          Execution and verification stay not-applicable in Step 2 — no
          action can advance them.
        </p>
      </Card>

      <div className="card-grid" style={{ marginTop: 20 }}>
        <Card title="Details">
          <dl className="kv-list">
            <dt>Number</dt>
            <dd className="mono">{inc.number}</dd>
            <dt>Title</dt>
            <dd>{inc.title}</dd>
            <dt>Description</dt>
            <dd>{inc.description || "—"}</dd>
            <dt>Category</dt>
            <dd className="mono">{inc.category}</dd>
            <dt>Subcategory</dt>
            <dd>{inc.subcategory ?? "—"}</dd>
            <dt>Affected service</dt>
            <dd>{inc.service ?? "—"}</dd>
            <dt>Impact</dt>
            <dd>{inc.impact}</dd>
            <dt>Urgency</dt>
            <dd>{inc.urgency}</dd>
            <dt>Priority (derived)</dt>
            <dd>
              {inc.priority}
              {inc.priorityOverride ? (
                <>
                  {" "}· Override: {inc.priorityOverride}
                  {inc.priorityOverrideBy ? ` by ${inc.priorityOverrideBy}` : ""}
                  {inc.priorityOverrideReason ? ` — ${inc.priorityOverrideReason}` : ""}
                </>
              ) : null}
            </dd>
            <dt>Tags</dt>
            <dd>{inc.tags.length > 0 ? inc.tags.join(", ") : "—"}</dd>
          </dl>
        </Card>

        <Card title="People & assignment">
          <dl className="kv-list">
            <dt>Reporter</dt>
            <dd>{inc.reporterId}</dd>
            <dt>Reported for</dt>
            <dd>{inc.reportedForId ?? "—"}</dd>
            <dt>Assignee</dt>
            <dd>{inc.assigneeId ?? "Unassigned"}</dd>
            <dt>Assignment group</dt>
            <dd>{inc.assignmentGroup ?? "—"}</dd>
            <dt>Major incident manager</dt>
            <dd>{inc.majorIncidentManagerId ?? "—"}</dd>
            <dt>Watchers</dt>
            <dd>
              {inc.watchers.length === 0 ? (
                "None"
              ) : (
                <ul style={{ margin: 0, paddingLeft: 18 }}>
                  {inc.watchers.map((w) => (
                    <li key={w}>
                      {w}{" "}
                      <Button
                        variant="ghost"
                        disabled={!canWrite || busy}
                        title={
                          canWrite
                            ? `Remove watcher ${w}`
                            : "Requires the itsm.incident:write permission."
                        }
                        onClick={() =>
                          void runMutation(`Watcher ${w} removed.`, () =>
                            getApi().removeIncidentWatcher({
                              number: inc.number,
                              userId: w,
                            }),
                          )
                        }
                      >
                        Remove
                      </Button>
                    </li>
                  ))}
                </ul>
              )}
              <span style={{ display: "inline-block", marginTop: 8 }}>
                <Button
                  disabled={!canWrite || busy}
                  title={
                    canWrite
                      ? undefined
                      : "Requires the itsm.incident:write permission."
                  }
                  onClick={() => setAction("add-watcher")}
                >
                  Add watcher…
                </Button>
              </span>
            </dd>
          </dl>
        </Card>

        <Card title="Lifecycle & timing">
          <dl className="kv-list">
            <dt>State</dt>
            <dd>{stateLabel(state)}</dd>
            <dt>Pending reason</dt>
            <dd>{inc.pendingReason ? pendingReasonLabel(inc.pendingReason) : "—"}</dd>
            <dt>Resolution code</dt>
            <dd>{inc.resolutionCode ? resolutionCodeLabel(inc.resolutionCode) : "—"}</dd>
            <dt>Resolution notes</dt>
            <dd>{inc.resolutionNotes ?? "—"}</dd>
            <dt>Duplicate of</dt>
            <dd>{inc.duplicateOfId ?? "—"}</dd>
            <dt>Parent incident</dt>
            <dd>{inc.parentIncidentId ?? "—"}</dd>
            <dt>Work started</dt>
            <dd>{formatDateTime(inc.workStartedAt)}</dd>
            <dt>First response</dt>
            <dd>{formatDateTime(inc.firstResponseAt)}</dd>
            <dt>Resolved</dt>
            <dd>{formatDateTime(inc.resolvedAt)}</dd>
            <dt>Closed</dt>
            <dd>{formatDateTime(inc.closedAt)}</dd>
            <dt>Cancelled reason</dt>
            <dd>{inc.cancelledReason ?? "—"}</dd>
            <dt>Reopen count</dt>
            <dd>{inc.reopenCount}</dd>
            <dt>Created</dt>
            <dd>{formatDateTime(inc.createdAt)} by {inc.createdBy}</dd>
            <dt>Updated</dt>
            <dd>{formatDateTime(inc.updatedAt)} by {inc.updatedBy}</dd>
          </dl>
        </Card>

        <Card title="Approval, execution & verification">
          <dl className="kv-list">
            <dt>Approval</dt>
            <dd>{inc.approvalState} (not required in Step 2)</dd>
            <dt>Execution</dt>
            <dd>{inc.executionState}</dd>
            <dt>Verification</dt>
            <dd>{inc.verificationState}</dd>
          </dl>
          <p className="form-note">
            Execution and verification stay not-applicable in Step 2: there
            is no execution step yet, and no action in this UI can advance
            them.
          </p>
        </Card>

        <SlaStatusCard
          recordKind="incident"
          status={{
            slaStatus: inc.slaStatus ?? null,
            slaEvaluatedAt: inc.slaEvaluatedAt ?? null,
            policyId: inc.slaPolicyId ?? null,
            policyName: inc.slaPolicyId ?? null,
            responseDueAt: inc.responseDueAt ?? null,
            resolutionDueAt: inc.resolutionDueAt ?? null,
            responseBreached: inc.responseBreached,
            resolutionBreached: inc.resolutionBreached,
            fulfilmentBreached: false,
            paused: inc.slaPaused,
            totalPausedMinutes: inc.totalPausedMinutes,
          }}
        />

        <IncidentsSecondary title="Provenance"><Card title="Provenance">
          <dl className="kv-list">
            <dt>Source</dt>
            <dd>{inc.source}</dd>
            <dt>Origin system</dt>
            <dd>{inc.originSystem}</dd>
            <dt>Origin instance</dt>
            <dd>{inc.originInstance}</dd>
            <dt>Ownership</dt>
            <dd>{inc.ownership}</dd>
            <dt>External ID</dt>
            <dd>{inc.externalId ?? "—"}</dd>
            <dt>Linked problem</dt>
            <dd>
              {inc.linkedProblemId ? (
                <button
                  type="button"
                  className="link-button mono"
                  onClick={() => navigate(`/app/problems/${inc.linkedProblemId}`)}
                >
                  {inc.linkedProblemId}
                </button>
              ) : (
                "None"
              )}
            </dd>
            <dt>Configuration item</dt>
            <dd>
              {inc.configurationItemId ? (
                <button
                  type="button"
                  className="link-button mono"
                  onClick={() => navigate(`/app/cmdb/${inc.configurationItemId}`)}
                >
                  {inc.configurationItemId}
                </button>
              ) : (
                "None"
              )}
            </dd>
          </dl>
        </Card></IncidentsSecondary>
      </div>

      <div style={{ marginTop: 20 }}>
        <Card title="Activity timeline">
          <div style={{ display: "flex", gap: 8, marginBottom: 12 }}>
            <Button
              disabled={!canWrite || busy}
              title={
                canWrite
                  ? undefined
                  : "Requires the itsm.incident:write permission."
              }
              onClick={() => setAction("comment")}
            >
              Add comment…
            </Button>
            <Button
              disabled={!canWrite || busy}
              title={
                canWrite
                  ? undefined
                  : "Requires the itsm.incident:write permission."
              }
              onClick={() => setAction("work-note")}
            >
              Add work note…
            </Button>
          </div>
          {activities.length === 0 ? (
            <p className="form-note">No activity recorded yet.</p>
          ) : (
            <ol style={{ margin: 0, paddingLeft: 20 }}>
              {activities.map((a) => (
                <li key={a.id} style={{ marginBottom: 12 }}>
                  <p style={{ margin: "0 0 4px" }}>
                    <Badge tone={activityTone(a.kind)}>
                      {activityLabel(a.kind)}
                    </Badge>{" "}
                    <Badge tone={a.visibility === "internal" ? "muted" : "info"}>
                      {a.visibility === "internal"
                        ? "Internal only"
                        : "Requester-visible"}
                    </Badge>{" "}
                    <span className="form-note">
                      {a.actor} · {formatDateTime(a.createdAt)}
                    </span>
                  </p>
                  <p style={{ margin: 0, whiteSpace: "pre-wrap" }}>{a.body}</p>
                </li>
              ))}
            </ol>
          )}
          <p className="form-note">
            Comments can be requester-visible; work notes are always
            internal and never shown to the requester.
          </p>
        </Card>
      </div>

      <div className="card-grid" style={{ marginTop: 20 }}>
        <Card title="Linked incidents">
          {inc.links.length === 0 ? (
            <p className="form-note">
              No linked incidents. Duplicates and related incidents appear here.
            </p>
          ) : (
            <ul style={{ margin: 0, paddingLeft: 18 }}>
              {inc.links.map((l) => (
                <li key={l.id}>
                  <button
                    type="button"
                    className="link-button mono"
                    onClick={() =>
                      navigate(`/app/incidents/${l.toIncidentNumber ?? l.toIncidentId}`)
                    }
                  >
                    {l.toIncidentNumber ?? l.toIncidentId}
                  </button>{" "}
                  ({l.linkType}) · by {l.createdBy} · {formatDateTime(l.createdAt)}{" "}
                  <Button
                    variant="ghost"
                    disabled={!canWrite || busy}
                    title={
                      canWrite
                        ? undefined
                        : "Requires the itsm.incident:write permission."
                    }
                    onClick={() =>
                      void runMutation("Link removed.", () =>
                        getApi().removeIncidentLink({
                          number: inc.number,
                          linkId: l.id,
                        }),
                      )
                    }
                  >
                    Remove
                  </Button>
                </li>
              ))}
            </ul>
          )}
          <p style={{ marginTop: 12 }}>
            <Button
              disabled={!canWrite || busy}
              title={
                canWrite
                  ? undefined
                  : "Requires the itsm.incident:write permission."
              }
              onClick={() => setAction("add-link")}
            >
              Add link…
            </Button>
          </p>
        </Card>

        <Card title="Intelligence — suggestions for this incident">
          <p className="form-note" style={{ marginTop: 0 }}>
            Recommendations for this record only (UI/UX spec §4
            contextual panel). Suggestions are read-only: review and
            record feedback on the Decision Intelligence page — nothing
            here applies a classification or merges a duplicate on its
            own. A stale record version forces a recompute or abstain
            notice on the next request.
          </p>
          {intelDecisions.length === 0 ? (
            <p className="form-note">
              No suggestions for this incident yet. New incidents get a
              duplicate suggestion automatically when a similar incident
              exists, and a triage classification when the rules match;
              anything else can be requested from Decision Intelligence.
            </p>
          ) : (
            <ul style={{ margin: 0, paddingLeft: 18 }}>
              {intelDecisions.map((d) => (
                <li key={d.decisionId}>
                  <strong>{d.useCase}</strong> —{" "}
                  <Badge tone={d.state === "proposed" ? "info" : "muted"}>
                    {decisionStateLabel(d.state)}
                  </Badge>{" "}
                  {d.useCase === "incident.duplicate_detection"
                    ? Array.isArray(d.result.candidates) && d.result.candidates.length > 0
                      ? `${d.result.candidates.length} similar incident${d.result.candidates.length === 1 ? "" : "s"} — top match ${String((d.result.candidates[0] as { recordNumber?: string }).recordNumber ?? "")}`
                      : "No similar incidents found"
                    : d.useCase === "incident.classification" && typeof d.result.choice === "string"
                      ? `Suggested category: ${d.result.choice}`
                      : d.state === "abstained"
                        ? "Abstained — no suggestion made"
                        : "Proposed"}
                  {d.humanDecision ? ` · reviewed: ${d.humanDecision}` : ""}{" "}
                  <span className="form-note">
                    {d.providerId ?? "rules"} {d.modelId ? `${d.modelId} v${d.modelVersion ?? ""}` : ""} · {d.requestedAt}
                  </span>
                </li>
              ))}
            </ul>
          )}
          <p style={{ marginTop: 12 }}>
            <Button variant="ghost" onClick={() => navigate("/app/intelligence")}>
              Open Decision Intelligence
            </Button>
          </p>
        </Card>

        <IncidentsSecondary title="Attachments (references only)"><Card title="Attachments (references only)">
          {attachments.length === 0 ? (
            <p className="form-note">
              No attachments. Attachments are remote references only — no
              file is ever uploaded to Molecule.
            </p>
          ) : (
            <ul style={{ margin: 0, paddingLeft: 18 }}>
              {attachments.map((a) => (
                <li key={a.id}>
                  <span className="mono">{a.fileName}</span> ·{" "}
                  {formatBytes(a.sizeBytes)} · {a.uploadedBy} ·{" "}
                  {formatDateTime(a.uploadedAt)}
                  <br />
                  <span className="form-note mono">{a.externalRef}</span>
                </li>
              ))}
            </ul>
          )}
          <p style={{ marginTop: 12 }}>
            <Button
              disabled={!canWrite || busy}
              title={
                canWrite
                  ? undefined
                  : "Requires the itsm.incident:write permission."
              }
              onClick={() => setAction("add-attachment")}
            >
              Add attachment reference…
            </Button>
          </p>
        </Card></IncidentsSecondary>

        <IncidentsSecondary title="Custom fields"><Card title="Custom fields">
          {definitions.length === 0 ? (
            <p className="form-note">
              No custom-field definitions exist yet. An administrator can
              create them from the Custom Fields page.
            </p>
          ) : (
            <dl className="kv-list">
              {definitions.map((d) => {
                const stored = inc.customFields[d.key];
                return (
                  <CustomFieldRow
                    key={d.id}
                    definition={d}
                    currentValue={stored?.value}
                    optionRetired={stored?.optionRetired ?? false}
                    canWrite={canWrite}
                    busy={busy}
                    onSet={(value) =>
                      runMutation(
                        `Custom field ${d.key} set.`,
                        () =>
                          getApi().setIncidentCustomFieldValue({
                            number: inc.number,
                            key: d.key,
                            value,
                          }),
                      )
                    }
                  />
                );
              })}
            </dl>
          )}
          <p className="form-note">
            Deprecated definitions keep their stored values but accept no
            new ones.
          </p>
        </Card></IncidentsSecondary>
      </div>

      {/* ---- Action dialogs ---- */}
      {action === "triage" ? (
        <TriageDialog
          incident={inc}
          assignable={assignable}
          onClose={() => setAction(null)}
          onSubmit={(assigneeId, group) =>
            doTransition("triaged", {
              assigneeId: assigneeId || undefined,
              assignmentGroup: group || undefined,
            })
          }
        />
      ) : null}
      {action === "pending" ? (
        <PendingDialog
          onClose={() => setAction(null)}
          onSubmit={(reason, changeNumber) =>
            doTransition("pending", {
              pendingReason: reason,
              changeNumber: changeNumber || undefined,
            })
          }
        />
      ) : null}
      {action === "resolve" ? (
        <ResolveDialog
          incident={inc}
          onClose={() => setAction(null)}
          onSubmit={async (code, notes, duplicateOf, changeNumber, problemNumber) => {
            /* Known error: link first, then resolve. The engine reads
             *  the STORED linked problem on resolve and refuses unless
             *  it is itself a known error — so the problem is checked
             *  here first for a clear error, the incident is linked
             *  (idempotent; linking does not bump the incident
             *  version), and only then is the incident resolved. */
            if (code === "known-error") {
              const target = problemNumber || inc.linkedProblemId;
              if (target) {
                const prob = await step4Problems.get(target);
                if (!prob.ok) {
                  notify("error", safeIncidentError(prob.error));
                  return;
                }
                if (!prob.data.knownError) {
                  notify(
                    "error",
                    `Problem ${prob.data.number} is not a known error yet — mark it as one (with a workaround) before resolving this incident against it.`,
                  );
                  return;
                }
                if (inc.linkedProblemId !== prob.data.id) {
                  const link = await step4Problems.linkIncident({
                    number: prob.data.number,
                    version: prob.data.version,
                    incidentId: inc.number,
                  });
                  if (!link.ok) {
                    notify("error", safeIncidentError(link.error));
                    return;
                  }
                }
              }
            }
            await runMutation(`Incident ${inc.number} resolved.`, () =>
              getApi().resolveIncident({
                number: inc.number,
                version: inc.version,
                resolutionCode: code,
                resolutionNotes: notes || undefined,
                duplicateOfId: duplicateOf || undefined,
                changeNumber: changeNumber || undefined,
              }),
            );
          }}
        />
      ) : null}
      {action === "close" ? (
        <ReasonDialog
          title="Close incident"
          description={`Close ${inc.number}? Closure is a separate step from resolution: resolving was the fix, closing is the confirmation.`}
          confirmLabel="Close incident"
          onClose={() => setAction(null)}
          onSubmit={(reason) =>
            runMutation(`Incident ${inc.number} closed.`, () =>
              getApi().closeIncident({
                number: inc.number,
                version: inc.version,
                reason,
              }),
            )
          }
        />
      ) : null}
      {action === "cancel" ? (
        <ReasonDialog
          title="Cancel incident"
          description={`Cancel ${inc.number}? Cancelled incidents are terminal and cannot be reopened.`}
          confirmLabel="Cancel incident"
          onClose={() => setAction(null)}
          onSubmit={(reason) =>
            runMutation(`Incident ${inc.number} cancelled.`, () =>
              getApi().cancelIncident({
                number: inc.number,
                version: inc.version,
                reason,
              }),
            )
          }
        />
      ) : null}
      {action === "reopen" ? (
        <ReasonDialog
          title="Reopen incident"
          description={
            state === "resolved"
              ? `Reopen ${inc.number}? It returns to In Progress and the reopen count increases.`
              : `Reopen ${inc.number}? It returns to New and the reopen count increases.`
          }
          confirmLabel="Reopen incident"
          onClose={() => setAction(null)}
          onSubmit={(reason) =>
            runMutation(`Incident ${inc.number} reopened.`, () =>
              getApi().reopenIncident({
                number: inc.number,
                version: inc.version,
                reason,
              }),
            )
          }
        />
      ) : null}
      {action === "assign" ? (
        <AssignDialog
          incident={inc}
          assignable={assignable}
          onClose={() => setAction(null)}
          onSubmit={(assigneeId, group) =>
            runMutation(`Incident ${inc.number} assigned.`, () =>
              getApi().assignIncident({
                number: inc.number,
                version: inc.version,
                assigneeId: assigneeId === undefined ? undefined : assigneeId,
                assignmentGroup: group,
              }),
            )
          }
        />
      ) : null}
      {action === "escalate" ? (
        <EscalateDialog
          incident={inc}
          assignable={assignable}
          higherPriorities={higherPriorities}
          onClose={() => setAction(null)}
          onSubmit={(reason, toPriority, assigneeId, group) =>
            runMutation(`Incident ${inc.number} escalated to ${toPriority}.`, () =>
              getApi().escalateIncident({
                number: inc.number,
                version: inc.version,
                reason,
                toPriority,
                assigneeId: assigneeId ?? undefined,
                assignmentGroup: group ?? undefined,
              }),
            )
          }
        />
      ) : null}
      {action === "declare-major" ? (
        <DeclareMajorDialog
          assignable={assignable}
          onClose={() => setAction(null)}
          onSubmit={(managerId, reason) =>
            runMutation(`Incident ${inc.number} declared a major incident.`, () =>
              getApi().declareMajorIncident({
                number: inc.number,
                version: inc.version,
                managerId,
                reason,
              }),
            )
          }
        />
      ) : null}
      {action === "clear-major" ? (
        <ReasonDialog
          title="Clear major incident"
          description={`Clear the major-incident flag on ${inc.number}?`}
          confirmLabel="Clear major incident"
          onClose={() => setAction(null)}
          onSubmit={(reason) =>
            runMutation(`Major-incident flag cleared on ${inc.number}.`, () =>
              getApi().clearMajorIncident({
                number: inc.number,
                version: inc.version,
                reason,
              }),
            )
          }
        />
      ) : null}
      {action === "comment" ? (
        <CommentDialog
          onClose={() => setAction(null)}
          onSubmit={(body, visibility) =>
            runMutation("Comment added.", () =>
              getApi().addIncidentComment({
                number: inc.number,
                body,
                visibility,
              }),
            )
          }
        />
      ) : null}
      {action === "work-note" ? (
        <WorkNoteDialog
          onClose={() => setAction(null)}
          onSubmit={(body) =>
            runMutation("Work note added.", () =>
              getApi().addIncidentWorkNote({ number: inc.number, body }),
            )
          }
        />
      ) : null}
      {action === "add-watcher" ? (
        <AddWatcherDialog
          users={users.filter(
            (u) => u.status === "active" && !inc.watchers.includes(u.username),
          )}
          onClose={() => setAction(null)}
          onSubmit={(userId) =>
            runMutation(`Watcher ${userId} added.`, () =>
              getApi().addIncidentWatcher({ number: inc.number, userId }),
            )
          }
        />
      ) : null}
      {action === "add-attachment" ? (
        <AttachmentDialog
          onClose={() => setAction(null)}
          onSubmit={(fileName, externalRef, sizeBytes, contentHash) =>
            runMutation("Attachment reference added.", () =>
              getApi().addIncidentAttachment({
                number: inc.number,
                fileName,
                externalRef,
                sizeBytes: sizeBytes || undefined,
                contentHash: contentHash || undefined,
              }),
            )
          }
        />
      ) : null}
      {action === "add-link" ? (
        <AddLinkDialog
          onClose={() => setAction(null)}
          onSubmit={(target, linkType) =>
            runMutation("Link added.", () =>
              getApi().addIncidentLink({
                number: inc.number,
                toIncidentNumber: target,
                linkType,
              }),
            )
          }
        />
      ) : null}
      {action === "edit" ? (
        <EditDialog
          incident={inc}
          assignable={assignable}
          onClose={() => setAction(null)}
          onSaved={() => {
            setAction(null);
            void load();
          }}
        />
      ) : null}
      {confirmDelete ? (
        <DeleteDialog
          incident={inc}
          onClose={() => setConfirmDelete(false)}
          onConfirm={(reason) => {
            setConfirmDelete(false);
            void runMutation(`Incident ${inc.number} deleted.`, () =>
              getApi()
                .deleteIncident({ number: inc.number, reason })
                .then((res) => {
                  if (res.ok) navigate("/app/incidents");
                  return res;
                }),
            );
          }}
        />
      ) : null}
    </IncidentsWorkspace>
  );
}

/* ---------- Per-action dialogs ---------- */

function TriageDialog({
  incident,
  assignable,
  onClose,
  onSubmit,
}: {
  incident: Incident;
  assignable: UserSummary[];
  onClose: () => void;
  onSubmit: (assigneeId: string, group: string) => void;
}) {
  const [assigneeId, setAssigneeId] = useState(incident.assigneeId ?? "");
  const [group, setGroup] = useState(incident.assignmentGroup ?? "");
  const [localError, setLocalError] = useState<string | null>(null);
  const submit = () => {
    if (!assigneeId.trim() && !group.trim()) {
      setLocalError("Triaging requires an assignee or an assignment group.");
      return;
    }
    onSubmit(assigneeId.trim(), group.trim());
  };
  return (
    <Dialog title="Triage incident" onClose={onClose}>
      <p>
        Triaging moves the incident to Triaged. An assignee or an
        assignment group is required.
      </p>
      {localError ? (
        <p className="field-error" role="alert">
          {localError}
        </p>
      ) : null}
      <Select
        id="triage-assignee"
        label="Assignee"
        placeholder="Select an assignee"
        options={assignable.map((u) => ({
          value: u.username,
          label: `${u.displayName} (${u.username})`,
        }))}
        value={assigneeId}
        onChange={(e) => setAssigneeId(e.target.value)}
      />
      <TextField
        id="triage-group"
        label="Assignment group"
        hint="Optional group name (at most 100 characters)."
        value={group}
        onChange={(e) => setGroup(e.target.value)}
      />
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button variant="primary" onClick={submit}>
          Triage
        </Button>
      </div>
    </Dialog>
  );
}

function PendingDialog({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (reason: string, changeNumber?: string) => void;
}) {
  const [reason, setReason] = useState("awaiting-requester");
  const [changeNumber, setChangeNumber] = useState("");
  const [localError, setLocalError] = useState<string | null>(null);
  return (
    <Dialog title="Move to pending" onClose={onClose}>
      <p>
        Moving to Pending pauses active work. A pending reason is
        required.
      </p>
      <Select
        id="pending-reason"
        label="Pending reason"
        options={[
          { value: "awaiting-requester", label: "Awaiting requester" },
          { value: "awaiting-vendor", label: "Awaiting vendor" },
          { value: "awaiting-maintenance", label: "Awaiting maintenance" },
          {
            value: "awaiting-change",
            label: "Awaiting change",
          },
        ]}
        value={reason}
        onChange={(e) => setReason(e.target.value)}
      />
      {reason === "awaiting-change" ? (
        <TextField
          label="Change (CHG number)"
          required
          hint="The change this incident waits on, e.g. CHG-000001. The engine refuses a terminal change."
          placeholder="CHG-000001"
          value={changeNumber}
          onChange={(e) => setChangeNumber(e.target.value)}
        />
      ) : null}
      {localError ? (
        <p className="field-error" role="alert">
          {localError}
        </p>
      ) : null}
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button
          variant="primary"
          onClick={() => {
            if (reason === "awaiting-change" && !changeNumber.trim()) {
              setLocalError(
                "Awaiting change needs the change this incident waits on (e.g. CHG-000001).",
              );
              return;
            }
            onSubmit(reason, changeNumber.trim() || undefined);
          }}
        >
          Move to pending
        </Button>
      </div>
    </Dialog>
  );
}

function ResolveDialog({
  incident,
  onClose,
  onSubmit,
}: {
  incident: Incident;
  onClose: () => void;
  onSubmit: (
    code: IncidentResolutionCode,
    notes: string,
    duplicateOf: string,
    changeNumber: string,
    problemNumber: string,
  ) => void;
}) {
  const allowed = resolutionCodesForState(incident.lifecycleState);
  const [localError, setLocalError] = useState<string | null>(null);
  const form = useForm<{ code: string; notes: string; duplicateOf: string; changeNumber: string; problemNumber: string }>({
    initialValues: { code: allowed[0], notes: "", duplicateOf: "", changeNumber: "", problemNumber: "" },
    fields: {
      code: { label: "Resolution code", id: "resolve-code" },
      notes: { label: "Resolution notes", id: "resolve-notes" },
      duplicateOf: { label: "Duplicate of", id: "resolve-duplicate-of" },
      changeNumber: { label: "Change", id: "resolve-change-number" },
      problemNumber: { label: "Problem", id: "resolve-problem-number" },
    },
    validators: {
      code: required("A resolution code is required."),
    },
    onSubmit: (v) => {
      const code = v.code as IncidentResolutionCode;
      if (code !== "duplicate" && !v.notes.trim()) {
        setLocalError("Resolution notes are required for this code.");
        return;
      }
      if (code === "duplicate" && !v.duplicateOf.trim()) {
        setLocalError("A duplicate resolution needs the incident this duplicates (e.g. INC-000002).");
        return;
      }
      if (code === "fixed-by-change" && !v.changeNumber.trim()) {
        setLocalError("A fixed-by-change resolution needs the change that fixed this incident (e.g. CHG-000001).");
        return;
      }
      if (code === "known-error" && !v.problemNumber.trim() && !incident.linkedProblemId) {
        setLocalError("A known-error resolution needs the problem this incident is caused by (e.g. PRB-000001) — create the problem from this incident first if none exists.");
        return;
      }
      onSubmit(code, v.notes.trim(), v.duplicateOf.trim(), v.changeNumber.trim(), v.problemNumber.trim());
    },
  });
  const code = form.values.code as IncidentResolutionCode;
  const options = (
    [
      "fixed",
      "fixed-by-change",
      "workaround-applied",
      "duplicate",
      "not-an-incident",
      "resolved-by-requester",
      "vendor-fix",
      "no-fault-found",
      "known-error",
    ] as IncidentResolutionCode[]
  ).map((c) => {
    const unavailable = UNAVAILABLE_RESOLUTION_CODES[c];
    const earlyBlocked =
      !allowed.includes(c) && !unavailable;
    return {
      value: c,
      label:
        resolutionCodeLabel(c) +
        (unavailable
          ? " (not available yet)"
          : earlyBlocked
            ? " (not allowed from this state)"
            : ""),
      disabled: Boolean(unavailable || earlyBlocked),
    };
  });
  return (
    <Dialog title="Resolve incident" onClose={onClose}>
      <p>
        Resolving records how the incident was fixed. Resolution notes are
        required except when the code is Duplicate.
      </p>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        {localError ? (
          <p className="field-error" role="alert">
            {localError}
          </p>
        ) : null}
        <Select
          label="Resolution code"
          required
          options={options}
          {...form.fieldProps("code")}
        />
        {code === "duplicate" ? (
          <TextField
            label="Duplicate of (incident number)"
            required
            hint="The incident this one duplicates, e.g. INC-000002."
            placeholder="INC-000002"
            {...form.fieldProps("duplicateOf")}
          />
        ) : null}
        {code === "fixed-by-change" ? (
          <TextField
            label="Change (CHG number)"
            required
            hint="The change that fixed this incident, e.g. CHG-000001. The engine refuses a change that has not run yet."
            placeholder="CHG-000001"
            {...form.fieldProps("changeNumber")}
          />
        ) : null}
        {code === "known-error" ? (
          <TextField
            label="Problem (PRB number)"
            required={!incident.linkedProblemId}
            hint={
              incident.linkedProblemId
                ? `Already linked to problem ${incident.linkedProblemId} — leave blank to use it, or enter another problem number to re-link first.`
                : "The problem that is itself a known error, e.g. PRB-000001. The incident is linked to it first; the engine refuses unless the problem is a known error."
            }
            placeholder="PRB-000001"
            {...form.fieldProps("problemNumber")}
          />
        ) : null}
        <Textarea
          label="Resolution notes"
          required={code !== "duplicate"}
          hint="What was done to resolve the incident."
          rows={3}
          {...form.fieldProps("notes")}
        />
        {UNAVAILABLE_RESOLUTION_CODES[code] ? (
          <p className="form-note">{UNAVAILABLE_RESOLUTION_CODES[code]}</p>
        ) : null}
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Resolve incident
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function AssignDialog({
  incident,
  assignable,
  onClose,
  onSubmit,
}: {
  incident: Incident;
  assignable: UserSummary[];
  onClose: () => void;
  onSubmit: (assigneeId: string | null | undefined, group: string | null | undefined) => void;
}) {
  const [assigneeId, setAssigneeId] = useState(incident.assigneeId ?? "");
  const [clearAssignee, setClearAssignee] = useState(false);
  const [group, setGroup] = useState(incident.assignmentGroup ?? "");
  const [clearGroup, setClearGroup] = useState(false);
  return (
    <Dialog title="Assign incident" onClose={onClose}>
      <p>
        Assign to an active user holding itsm.incident:write, or set an
        assignment group. The engine validates the assignee.
      </p>
      <Select
        id="assign-assignee"
        label="Assignee"
        placeholder="No change"
        options={assignable.map((u) => ({
          value: u.username,
          label: `${u.displayName} (${u.username})`,
        }))}
        value={clearAssignee ? "" : assigneeId}
        disabled={clearAssignee}
        onChange={(e) => setAssigneeId(e.target.value)}
      />
      <label style={{ display: "block", margin: "4px 0 12px" }}>
        <input
          type="checkbox"
          checked={clearAssignee}
          onChange={(e) => setClearAssignee(e.target.checked)}
        />{" "}
        Clear assignee
      </label>
      <TextField
        id="assign-group"
        label="Assignment group"
        hint="Leave as shown to keep the current group."
        value={clearGroup ? "" : group}
        disabled={clearGroup}
        onChange={(e) => setGroup(e.target.value)}
      />
      <label style={{ display: "block", margin: "4px 0 12px" }}>
        <input
          type="checkbox"
          checked={clearGroup}
          onChange={(e) => setClearGroup(e.target.checked)}
        />{" "}
        Clear assignment group
      </label>
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button
          variant="primary"
          onClick={() =>
            onSubmit(
              clearAssignee
                ? null
                : assigneeId === (incident.assigneeId ?? "")
                  ? undefined
                  : assigneeId || undefined,
              clearGroup
                ? null
                : group === (incident.assignmentGroup ?? "")
                  ? undefined
                  : group || undefined,
            )
          }
        >
          Save assignment
        </Button>
      </div>
    </Dialog>
  );
}

function EscalateDialog({
  incident,
  assignable,
  higherPriorities,
  onClose,
  onSubmit,
}: {
  incident: Incident;
  assignable: UserSummary[];
  higherPriorities: IncidentPriority[];
  onClose: () => void;
  onSubmit: (
    reason: string,
    toPriority: IncidentPriority,
    assigneeId: string | null,
    group: string | null,
  ) => void;
}) {
  const form = useForm<{ reason: string; toPriority: string; assigneeId: string; group: string }>({
    initialValues: {
      reason: "",
      toPriority: higherPriorities[0] ?? "",
      assigneeId: "",
      group: "",
    },
    fields: {
      reason: { label: "Reason", id: "escalate-reason" },
      toPriority: { label: "Escalate to priority", id: "escalate-priority" },
      assigneeId: { label: "Reassign to", id: "escalate-assignee" },
      group: { label: "Reassign to group", id: "escalate-group" },
    },
    validators: {
      reason: required("A reason is required."),
      toPriority: required("Choose the priority to escalate to."),
    },
    onSubmit: (v) =>
      onSubmit(
        v.reason.trim(),
        v.toPriority as IncidentPriority,
        v.assigneeId || null,
        v.group.trim() || null,
      ),
  });
  return (
    <Dialog title="Escalate incident" onClose={onClose}>
      <p>
        Escalation raises the priority (currently {incident.effectivePriority})
        and optionally reassigns. It does not change the lifecycle state.
      </p>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Select
          label="Escalate to priority"
          required
          options={higherPriorities}
          {...form.fieldProps("toPriority")}
        />
        <Textarea
          label="Reason"
          required
          hint="Why this incident is being escalated."
          rows={3}
          {...form.fieldProps("reason")}
        />
        <Select
          label="Reassign to (optional)"
          placeholder="Keep current assignee"
          options={assignable.map((u) => ({
            value: u.username,
            label: `${u.displayName} (${u.username})`,
          }))}
          {...form.fieldProps("assigneeId")}
        />
        <TextField
          label="Reassign to group (optional)"
          {...form.fieldProps("group")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Escalate
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function DeclareMajorDialog({
  assignable,
  onClose,
  onSubmit,
}: {
  assignable: UserSummary[];
  onClose: () => void;
  onSubmit: (managerId: string, reason: string) => void;
}) {
  const form = useForm<{ managerId: string; reason: string }>({
    initialValues: { managerId: "", reason: "" },
    fields: {
      managerId: { label: "Major incident manager", id: "major-manager" },
      reason: { label: "Reason", id: "major-reason" },
    },
    validators: {
      managerId: required("A major incident manager is required."),
      reason: required("A reason is required."),
    },
    onSubmit: (v) => onSubmit(v.managerId, v.reason.trim()),
  });
  return (
    <Dialog title="Declare major incident" onClose={onClose}>
      <p>
        Declaring a major incident flags the incident for major-incident
        handling and names a manager (an active user holding
        itsm.incident:write).
      </p>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Select
          label="Major incident manager"
          required
          placeholder="Select a manager"
          options={assignable.map((u) => ({
            value: u.username,
            label: `${u.displayName} (${u.username})`,
          }))}
          {...form.fieldProps("managerId")}
        />
        <Textarea
          label="Reason"
          required
          rows={3}
          {...form.fieldProps("reason")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Declare major incident
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function CommentDialog({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (body: string, visibility: "internal" | "requester-visible") => void;
}) {
  const form = useForm<{ body: string; visibility: string }>({
    initialValues: { body: "", visibility: "internal" },
    fields: {
      body: { label: "Comment", id: "comment-body" },
      visibility: { label: "Visibility", id: "comment-visibility" },
    },
    validators: { body: required("A comment is required.") },
    onSubmit: (v) =>
      onSubmit(v.body.trim(), v.visibility as "internal" | "requester-visible"),
  });
  return (
    <Dialog title="Add comment" onClose={onClose}>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Textarea
          label="Comment"
          required
          rows={4}
          {...form.fieldProps("body")}
        />
        <Select
          label="Visibility"
          options={[
            { value: "internal", label: "Internal only" },
            { value: "requester-visible", label: "Requester-visible" },
          ]}
          hint="Internal comments are never shown to the requester."
          {...form.fieldProps("visibility")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Add comment
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function WorkNoteDialog({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (body: string) => void;
}) {
  const form = useForm<{ body: string }>({
    initialValues: { body: "" },
    fields: { body: { label: "Work note", id: "worknote-body" } },
    validators: { body: required("A work note is required.") },
    onSubmit: (v) => onSubmit(v.body.trim()),
  });
  return (
    <Dialog title="Add work note" onClose={onClose}>
      <p className="form-note">
        Work notes are private: always internal, never shown to the requester.
      </p>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Textarea
          label="Work note"
          required
          rows={4}
          {...form.fieldProps("body")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Add work note
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function AddWatcherDialog({
  users,
  onClose,
  onSubmit,
}: {
  users: UserSummary[];
  onClose: () => void;
  onSubmit: (userId: string) => void;
}) {
  const [userId, setUserId] = useState("");
  return (
    <Dialog title="Add watcher" onClose={onClose}>
      <Select
        id="watcher-user"
        label="User"
        placeholder="Select a user"
        options={users.map((u) => ({
          value: u.username,
          label: `${u.displayName} (${u.username})`,
        }))}
        value={userId}
        onChange={(e) => setUserId(e.target.value)}
      />
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button
          variant="primary"
          disabled={!userId}
          onClick={() => onSubmit(userId)}
        >
          Add watcher
        </Button>
      </div>
    </Dialog>
  );
}

function AttachmentDialog({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (
    fileName: string,
    externalRef: string,
    sizeBytes: number,
    contentHash: string,
  ) => void;
}) {
  const form = useForm<{
    fileName: string;
    externalRef: string;
    sizeBytes: string;
    contentHash: string;
  }>({
    initialValues: { fileName: "", externalRef: "", sizeBytes: "", contentHash: "" },
    fields: {
      fileName: { label: "File name", id: "attachment-name" },
      externalRef: { label: "External reference", id: "attachment-ref" },
      sizeBytes: { label: "Size (bytes)", id: "attachment-size" },
      contentHash: { label: "SHA-256 hash", id: "attachment-hash" },
    },
    validators: {
      fileName: combineValidators(
        required("A file name is required."),
        maxLength(255, "File name must be at most 255 characters."),
      ),
      externalRef: required("An external reference is required."),
      contentHash: (v) =>
        v.trim() === "" || /^[0-9a-fA-F]{64}$/.test(v.trim())
          ? undefined
          : "Content hash must be a 64-character SHA-256 hex string, or empty.",
    },
    onSubmit: (v) =>
      onSubmit(
        v.fileName.trim(),
        v.externalRef.trim(),
        Number(v.sizeBytes) || 0,
        v.contentHash.trim(),
      ),
  });
  return (
    <Dialog title="Add attachment reference" onClose={onClose}>
      <p className="form-note">
        Attachments are references only: a file name plus a remote
        reference (https URL or opaque external reference). No file is
        uploaded, and Molecule never fetches the content.
      </p>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <TextField
          label="File name"
          required
          hint="Must not contain path separators."
          {...form.fieldProps("fileName")}
        />
        <TextField
          label="External reference"
          required
          hint="https URL, or an opaque reference without a scheme."
          {...form.fieldProps("externalRef")}
        />
        <TextField
          label="Size (bytes)"
          hint="Optional. At most 25 MiB per file."
          inputMode="numeric"
          {...form.fieldProps("sizeBytes")}
        />
        <TextField
          label="SHA-256 hash"
          hint="Optional 64-character hex string."
          {...form.fieldProps("contentHash")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Add reference
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function AddLinkDialog({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (target: string, linkType: "duplicate-of" | "related-to") => void;
}) {
  const form = useForm<{ target: string; linkType: string }>({
    initialValues: { target: "", linkType: "related-to" },
    fields: {
      target: { label: "Target incident", id: "link-target" },
      linkType: { label: "Link type", id: "link-type" },
    },
    validators: {
      target: required("A target incident number is required."),
    },
    onSubmit: (v) =>
      onSubmit(v.target.trim(), v.linkType as "duplicate-of" | "related-to"),
  });
  return (
    <Dialog title="Add link" onClose={onClose}>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <TextField
          label="Target incident number"
          required
          hint="e.g. INC-000002. An incident cannot link to itself, and duplicate-of links cannot form a cycle."
          placeholder="INC-000002"
          {...form.fieldProps("target")}
        />
        <Select
          label="Link type"
          options={[
            { value: "related-to", label: "Related to" },
            { value: "duplicate-of", label: "Duplicate of" },
          ]}
          {...form.fieldProps("linkType")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Add link
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

export function CustomFieldRow({
  definition,
  currentValue,
  optionRetired,
  canWrite,
  busy,
  onSet,
}: {
  definition: CustomFieldDefinition;
  currentValue: unknown;
  optionRetired: boolean;
  canWrite: boolean;
  busy: boolean;
  onSet: (value: unknown) => Promise<boolean>;
}) {
  const [draft, setDraft] = useState(() =>
    currentValue === undefined || currentValue === null
      ? ""
      : typeof currentValue === "boolean"
        ? currentValue
          ? "true"
          : "false"
        : String(currentValue),
  );
  const [saving, setSaving] = useState(false);
  const isDeprecated = definition.status === "deprecated";
  const input =
    definition.fieldType === "enum" ? (
      <select
        id={`cf-${definition.key}`}
        className="field-input"
        value={draft}
        disabled={!canWrite || busy || saving || isDeprecated}
        onChange={(e) => setDraft(e.target.value)}
        aria-label={definition.label}
      >
        <option value="">—</option>
        {definition.options.map((o) => (
          <option key={o} value={o}>
            {o}
          </option>
        ))}
      </select>
    ) : definition.fieldType === "boolean" ? (
      <select
        id={`cf-${definition.key}`}
        className="field-input"
        value={draft}
        disabled={!canWrite || busy || saving || isDeprecated}
        onChange={(e) => setDraft(e.target.value)}
        aria-label={definition.label}
      >
        <option value="">—</option>
        <option value="true">Yes</option>
        <option value="false">No</option>
      </select>
    ) : (
      <input
        id={`cf-${definition.key}`}
        className="field-input"
        type={
          definition.fieldType === "number"
            ? "number"
            : definition.fieldType === "date"
              ? "date"
              : "text"
        }
        value={draft}
        disabled={!canWrite || busy || saving || isDeprecated}
        onChange={(e) => setDraft(e.target.value)}
        aria-label={definition.label}
      />
    );
  const parseValue = (): unknown => {
    if (definition.fieldType === "boolean") return draft === "true";
    if (definition.fieldType === "number") return Number(draft);
    return draft;
  };
  return (
    <>
      <dt>
        {definition.label}{" "}
        <span className="form-note">
          ({definition.key} · {definition.fieldType}
          {definition.required ? " · required" : ""}
          {isDeprecated ? " · deprecated" : ""})
        </span>
      </dt>
      <dd>
        <span>Current: {customFieldDisplay(currentValue)}</span>
        {optionRetired ? (
          <span className="form-note">
            {" "}
            (stored option has since been retired — value kept, never coerced)
          </span>
        ) : null}
        {isDeprecated ? (
          <span className="form-note">
            {" "}
            Deprecated — values are preserved, no new values accepted.
          </span>
        ) : (
          <span
            style={{
              display: "flex",
              gap: 8,
              marginTop: 6,
              alignItems: "center",
            }}
          >
            {input}
            <Button
              disabled={!canWrite || busy || saving || draft === ""}
              onClick={() => {
                setSaving(true);
                void onSet(parseValue()).finally(() => setSaving(false));
              }}
            >
              {saving ? "Saving…" : "Set"}
            </Button>
          </span>
        )}
      </dd>
    </>
  );
}

function EditDialog({
  incident,
  assignable,
  onClose,
  onSaved,
}: {
  incident: Incident;
  assignable: UserSummary[];
  onClose: () => void;
  onSaved: () => void;
}) {
  const { notify } = useToast();
  const form = useForm<{
    title: string;
    description: string;
    category: string;
    impact: string;
    urgency: string;
    subcategory: string;
    service: string;
    assigneeId: string;
    assignmentGroup: string;
    tags: string;
    priorityOverride: string;
    priorityOverrideReason: string;
  }>({
    initialValues: {
      title: incident.title,
      description: incident.description,
      category: incident.category,
      impact: String(incident.impact),
      urgency: String(incident.urgency),
      subcategory: incident.subcategory ?? "",
      service: incident.service ?? "",
      assigneeId: incident.assigneeId ?? "",
      assignmentGroup: incident.assignmentGroup ?? "",
      tags: incident.tags.join(", "),
      priorityOverride: incident.priorityOverride ?? "",
      priorityOverrideReason: incident.priorityOverrideReason ?? "",
    },
    fields: {
      title: { label: "Title", id: "edit-title" },
      description: { label: "Description", id: "edit-description" },
      category: { label: "Category", id: "edit-category" },
      impact: { label: "Impact", id: "edit-impact" },
      urgency: { label: "Urgency", id: "edit-urgency" },
      subcategory: { label: "Subcategory", id: "edit-subcategory" },
      service: { label: "Affected service", id: "edit-service" },
      assigneeId: { label: "Assignee", id: "edit-assignee" },
      assignmentGroup: { label: "Assignment group", id: "edit-group" },
      tags: { label: "Tags", id: "edit-tags" },
      priorityOverride: { label: "Priority override", id: "edit-override" },
      priorityOverrideReason: { label: "Override reason", id: "edit-override-reason" },
    },
    validators: {
      title: combineValidators(
        required("A title is required."),
        maxLength(200, "Title must be at most 200 characters."),
      ),
      description: required("A description is required."),
      category: required("A category is required."),
    },
    onSubmit: async (v) => {
      if (v.priorityOverride && !v.priorityOverrideReason.trim()) {
        notify("error", "A priority override requires a reason (it is audited).");
        return;
      }
      if (isDesignPreview) {
        notify("success", "Preview only — no backend change was made");
        onSaved();
        return;
      }
      const overrideChanged =
        v.priorityOverride !== (incident.priorityOverride ?? "");
      const res = await getApi().updateIncident({
        number: incident.number,
        version: incident.version,
        title: v.title.trim(),
        description: v.description.trim(),
        category: v.category as Incident["category"],
        impact: Number(v.impact),
        urgency: Number(v.urgency),
        subcategory: v.subcategory.trim() || null,
        service: v.service.trim() || null,
        assigneeId: v.assigneeId || null,
        assignmentGroup: v.assignmentGroup.trim() || null,
        tags: v.tags
          .split(",")
          .map((t) => t.trim())
          .filter(Boolean),
        ...(overrideChanged
          ? {
              priorityOverride: (v.priorityOverride || null) as IncidentPriority | null,
              priorityOverrideReason: v.priorityOverrideReason.trim() || undefined,
            }
          : {}),
      });
      if (!res.ok) {
        notify("error", safeIncidentError(res.error));
        return;
      }
      notify("success", `Incident ${res.data.number} updated.`);
      onSaved();
    },
  });
  const unsaved = useUnsavedChanges(form.dirty);
  const derived = derivePriority(
    Number(form.values.impact) || 2,
    Number(form.values.urgency) || 2,
  );
  return (
    <Dialog title={`Edit ${incident.number}`} onClose={() => unsaved.requestLeave(onClose)} size="large">
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <TextField label="Title" required {...form.fieldProps("title")} />
        <Textarea
          label="Description"
          required
          rows={4}
          {...form.fieldProps("description")}
        />
        <Select
          label="Category"
          required
          options={INCIDENT_CATEGORIES}
          {...form.fieldProps("category")}
        />
        <Select
          label="Impact"
          required
          options={[
            { value: "1", label: "1 — Enterprise-wide" },
            { value: "2", label: "2 — Multiple teams/sites" },
            { value: "3", label: "3 — Single team/site" },
            { value: "4", label: "4 — Single user/device" },
          ]}
          {...form.fieldProps("impact")}
        />
        <Select
          label="Urgency"
          required
          options={[
            { value: "1", label: "1 — Critical" },
            { value: "2", label: "2 — High" },
            { value: "3", label: "3 — Medium" },
            { value: "4", label: "4 — Low" },
          ]}
          {...form.fieldProps("urgency")}
        />
        <p className="form-note" role="note">
          Priority is derived by the engine — with this impact and urgency
          the derived priority is <strong>{derived}</strong> (currently{" "}
          {incident.priority}).
        </p>
        <TextField label="Subcategory" {...form.fieldProps("subcategory")} />
        <TextField label="Affected service" {...form.fieldProps("service")} />
        <Select
          label="Assignee"
          placeholder="Unassigned"
          options={assignable.map((u) => ({
            value: u.username,
            label: `${u.displayName} (${u.username})`,
          }))}
          {...form.fieldProps("assigneeId")}
        />
        <TextField label="Assignment group" {...form.fieldProps("assignmentGroup")} />
        <TextField
          label="Tags"
          hint="Comma-separated."
          {...form.fieldProps("tags")}
        />
        <Select
          label="Priority override"
          placeholder="No override (use derived priority)"
          options={["P1", "P2", "P3", "P4", "P5"]}
          hint="An override is audited and needs a reason."
          {...form.fieldProps("priorityOverride")}
        />
        {form.values.priorityOverride ? (
          <TextField
            label="Override reason"
            required
            {...form.fieldProps("priorityOverrideReason")}
          />
        ) : null}
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Save changes
          </Button>
        </div>
      </form>
      <ConfirmDialog
        open={unsaved.hasPendingNavigation}
        title="Discard changes?"
        description="You have unsaved changes. Closing will discard them."
        confirmLabel="Discard changes"
        onConfirm={unsaved.confirmLeave}
        onCancel={unsaved.cancelLeave}
      />
    </Dialog>
  );
}

/** Delete is soft-delete (reason required) with type-to-confirm, per
 *  the existing destructive-action pattern. The confirm button stays
 *  disabled until the incident number is typed exactly AND a reason
 *  is entered. */
function DeleteDialog({
  incident,
  onClose,
  onConfirm,
}: {
  incident: Incident;
  onClose: () => void;
  onConfirm: (reason: string) => void;
}) {
  const [typed, setTyped] = useState("");
  const [reason, setReason] = useState("");
  const [error, setError] = useState<string | null>(null);
  const canConfirm = typed === incident.number && reason.trim() !== "";
  return (
    <Dialog title="Delete incident?" onClose={onClose}>
      <p>
        Soft-delete {incident.number}? The record is kept with a deletion
        marker and excluded from lists unless deleted records are
        explicitly requested. This cannot be undone from the UI.
      </p>
      <TextField
        id="delete-confirm-text"
        label={`Type “${incident.number}” to confirm`}
        hint="This must match exactly, including capitalisation."
        value={typed}
        onChange={(e) => setTyped(e.target.value)}
        autoComplete="off"
      />
      <Textarea
        id="delete-reason"
        label="Reason"
        required
        hint="Why this incident is being deleted."
        rows={3}
        value={reason}
        onChange={(e) => setReason(e.target.value)}
      />
      {error ? (
        <p className="field-error" role="alert">
          {error}
        </p>
      ) : null}
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button
          variant="danger"
          disabled={!canConfirm}
          onClick={() => {
            if (!reason.trim()) {
              setError("A reason is required to delete an incident.");
              return;
            }
            onConfirm(reason.trim());
          }}
        >
          Delete incident
        </Button>
      </div>
    </Dialog>
  );
}
