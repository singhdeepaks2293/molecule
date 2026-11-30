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
  getCurrentSession,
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
  Change,
  ChangeActivity,
  ChangeConflict,
  ChangeLifecycleState,
  ChangeRiskLevel,
  ChangeTemplate,
  CustomFieldDefinition,
  Role,
  UserSummary,
} from "../../shared/ipc";
import {
  CHANGE_RISK_LEVELS,
  DIRECT_TRANSITIONS,
  MATERIAL_FIELDS,
  PERM_CHANGE_APPROVE,
  PERM_CHANGE_EXECUTE,
  PERM_CHANGE_READ,
  PERM_CHANGE_VERIFY,
  PERM_CHANGE_WRITE,
  PERM_RECORD_DELETE,
  approvalBlockReason,
  assignableChangeUsers,
  changeApprovalLabel,
  changeExecutionLabel,
  changeLifecycleLabel,
  changeOriginLabel,
  changeRiskLabel,
  changeTypeLabel,
  changeVerificationLabel,
  executionBlockReason,
  formatDateTime,
  rollbackLabel,
  verificationBlockReason,
} from "../lib/itsm";
import { CustomFieldRow } from "./IncidentDetail";

function riskTone(r: string): "danger" | "warning" | "info" | "muted" {
  if (r === "critical") return "danger";
  if (r === "high") return "warning";
  if (r === "medium") return "info";
  return "muted";
}

function lifecycleTone(s: string): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (s) {
    case "draft":
      return "info";
    case "pending-approval":
    case "approved":
    case "scheduled":
    case "in-execution":
      return "warning";
    case "executed":
    case "verified":
      return "ok";
    case "closed":
      return "muted";
    case "rejected":
    case "failed":
    case "cancelled":
      return "danger";
    default:
      return "muted";
  }
}

function approvalTone(s: string): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (s) {
    case "pending":
    case "revalidation-required":
      return "warning";
    case "approved":
      return "ok";
    case "rejected":
    case "expired":
    case "revoked":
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
    case "approval":
      return "ok";
    case "execution":
    case "verification":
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
    case "approval":
      return "Approval";
    case "execution":
      return "Execution";
    case "verification":
      return "Verification";
    case "system":
      return "System";
    default:
      return kind;
  }
}

function conflictKindLabel(kind: ChangeConflict["kind"]): string {
  switch (kind) {
    case "ci-overlap":
      return "CI overlap";
    case "freeze":
      return "Freeze period";
    case "blackout":
      return "Blackout period";
    case "maintenance-window":
      return "Maintenance window";
  }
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

export function ChangeDetailPage({ number }: { number: string }) {
  const { notify } = useToast();
  const [change, setChange] = useState<Change | null>(null);
  const [activities, setActivities] = useState<ChangeActivity[]>([]);
  const [definitions, setDefinitions] = useState<CustomFieldDefinition[]>([]);
  const [users, setUsers] = useState<UserSummary[]>([]);
  const [roles, setRoles] = useState<Role[]>([]);
  const [templates, setTemplates] = useState<ChangeTemplate[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [action, setAction] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [busy, setBusy] = useState(false);

  const username = getCurrentSession()?.username ?? "";
  const canRead = isDesignPreview || hasPermission(PERM_CHANGE_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_CHANGE_WRITE);
  const canApprove = isDesignPreview || hasPermission(PERM_CHANGE_APPROVE);
  const canExecute = isDesignPreview || hasPermission(PERM_CHANGE_EXECUTE);
  const canVerify = isDesignPreview || hasPermission(PERM_CHANGE_VERIFY);
  const canDelete = isDesignPreview || hasPermission(PERM_RECORD_DELETE);

  const assignable = useMemo(
    () => assignableChangeUsers(users, roles),
    [users, roles],
  );

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const api = getApi();
    const res = await api.getChange(number);
    if (!res.ok) {
      setError(res.error);
      setLoading(false);
      return;
    }
    setChange(res.data);
    const [actRes, defRes, usersRes, rolesRes, templatesRes] = await Promise.all([
      api.listChangeActivities(number),
      api.listCustomFieldDefinitions(true),
      api.listUsers(),
      api.listRoles(),
      api.listChangeTemplates(),
    ]);
    if (actRes.ok) setActivities(actRes.data);
    if (defRes.ok) setDefinitions(defRes.data.filter((d) => d.recordType === "change"));
    if (usersRes.ok) setUsers(usersRes.data);
    if (rolesRes.ok) setRoles(rolesRes.data);
    if (templatesRes.ok) setTemplates(templatesRes.data);
    setLoading(false);
  }, [number]);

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
          "This change was modified since it was loaded. Reloading with the latest version — please retry.",
        );
        await load();
      } else {
        notify("error", res.error?.message ?? "The action could not be completed.");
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
      <div>
        <PageHeader title={`Change ${number}`} description="Change detail." />
        <ErrorState
          title="You don't have permission to view changes"
          description="Your account does not have the itsm.change:read permission."
          details="Missing permission: itsm.change:read"
        />
      </div>
    );
  }

  if (loading || !change) {
    return (
      <div>
        <PageHeader title={`Change ${number}`} description="Loading change detail…" />
        {loading ? (
          <>
            <LoadingState label="Loading change…" />
            <Skeleton lines={6} label="Loading change" />
          </>
        ) : error ? (
          <ErrorState
            title={
              error.code === "PERMISSION_DENIED"
                ? "You don't have permission to view this change"
                : "Could not load change"
            }
            description={
              error.code === "PERMISSION_DENIED"
                ? "Your account does not have the itsm.change:read permission."
                : `Change ${number} could not be loaded. It may have been deleted, or the number may be wrong.`
            }
            details={error.message}
            onRetry={() => void load()}
          />
        ) : (
          <ErrorState
            title="Could not load change"
            description={`Change ${number} could not be loaded.`}
            onRetry={() => void load()}
          />
        )}
      </div>
    );
  }

  const ch = change;
  const state = ch.lifecycleState;
  const isTerminal = state === "closed" || state === "cancelled" || state === "rejected";
  const approveBlock = approvalBlockReason(ch, username, canApprove);
  const executeBlock = executionBlockReason(ch, username, canExecute);
  const verifyBlock = verificationBlockReason(ch, username, canVerify);
  const rollbackSupported = ch.rollbackState !== "not-supported";
  const canRollback =
    (state === "failed" || state === "executed") &&
    rollbackSupported &&
    ch.rollbackState !== "completed" &&
    ch.rollbackState !== "in-progress";

  const doTransition = (to: ChangeLifecycleState, reason?: string) =>
    runMutation(`Change ${ch.number} moved to ${changeLifecycleLabel(to)}.`, () =>
      getApi().transitionChange({
        number: ch.number,
        version: ch.version,
        toState: to,
        reason,
      }),
    );

  const directNext = DIRECT_TRANSITIONS[state] ?? [];

  return (
    <div>
      <PageHeader
        title={`${ch.number} — ${ch.title}`}
        description={`${changeTypeLabel(ch.changeType)} · ${changeLifecycleLabel(state)} · Risk ${changeRiskLabel(ch.riskLevel)} · ${changeOriginLabel(ch.origin)}`}
        actions={
          <Button onClick={() => navigate("/app/changes")}>
            Back to changes
          </Button>
        }
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}

      {/* Four states, shown separately — never collapsed into one "status". */}
      <p style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
        <Badge tone={lifecycleTone(state)}>Lifecycle: {changeLifecycleLabel(state)}</Badge>
        <Badge tone={approvalTone(ch.approvalState)}>Approval: {changeApprovalLabel(ch.approvalState)}</Badge>
        <Badge tone={ch.executionState === "executed" ? "ok" : ch.executionState === "failed" ? "danger" : "muted"}>
          Execution: {changeExecutionLabel(ch.executionState)}
        </Badge>
        <Badge tone={ch.verificationState === "verified" ? "ok" : ch.verificationState === "verification-failed" ? "danger" : "muted"}>
          Verification: {changeVerificationLabel(ch.verificationState)}
        </Badge>
        <Badge tone={riskTone(ch.riskLevel)}>Risk: {changeRiskLabel(ch.riskLevel)}</Badge>
        <Badge tone={ch.rollbackState === "not-supported" ? "warning" : "muted"}>
          Rollback: {rollbackLabel(ch.rollbackState)}
        </Badge>
      </p>

      <Card title="Lifecycle actions">
        {!canWrite && !canApprove && !canExecute && !canVerify ? (
          <p className="form-note">
            You have read-only access to this change. Actions below are
            disabled — write needs itsm.change:write, approval needs
            itsm.change:approve, execution needs itsm.change:execute,
            verification needs itsm.change:verify.
          </p>
        ) : null}
        {isTerminal ? (
          <p className="form-note">
            This change is {changeLifecycleLabel(state)} (terminal). No
            further lifecycle actions are available.
          </p>
        ) : null}
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          {state === "draft" ? (
            <Button
              variant="primary"
              disabled={!canWrite || busy}
              title={!canWrite ? "Requires the itsm.change:write permission." : undefined}
              onClick={() => setAction("request-approval")}
            >
              Request approval…
            </Button>
          ) : null}
          {state === "pending-approval" ? (
            <>
              <Button
                variant="primary"
                disabled={approveBlock !== null || busy}
                title={approveBlock ?? undefined}
                onClick={() => setAction("decide-approve")}
              >
                Approve…
              </Button>
              <Button
                variant="danger"
                disabled={approveBlock !== null || busy}
                title={approveBlock ?? undefined}
                onClick={() => setAction("decide-reject")}
              >
                Reject…
              </Button>
            </>
          ) : null}
          {state === "approved" || state === "scheduled" ? (
            <>
              {state === "approved" ? (
                <Button
                  disabled={!canWrite || busy}
                  title={!canWrite ? "Requires the itsm.change:write permission." : undefined}
                  onClick={() => setAction("schedule")}
                >
                  Schedule…
                </Button>
              ) : null}
              <Button
                variant="primary"
                disabled={executeBlock !== null || busy}
                title={executeBlock ?? undefined}
                onClick={() => setAction("execute")}
              >
                Execute…
              </Button>
              {ch.approvalState === "approved" ? (
                <Button
                  disabled={!canApprove || busy}
                  title={!canApprove ? "Requires the itsm.change:approve permission." : undefined}
                  onClick={() => setAction("revoke-approval")}
                >
                  Revoke approval…
                </Button>
              ) : null}
            </>
          ) : null}
          {state === "in-execution" ? (
            <>
              <Button
                disabled={!canWrite || busy}
                title={!canWrite ? "Requires the itsm.change:write permission." : undefined}
                onClick={() => void doTransition("executed")}
              >
                Mark executed
              </Button>
              <Button
                variant="danger"
                disabled={!canWrite || busy}
                title={!canWrite ? "Requires the itsm.change:write permission." : undefined}
                onClick={() => setAction("mark-failed")}
              >
                Mark failed…
              </Button>
            </>
          ) : null}
          {state === "executed" ? (
            <>
              <Button
                variant="primary"
                disabled={verifyBlock !== null || busy}
                title={verifyBlock ?? undefined}
                onClick={() => setAction("verify")}
              >
                Verify…
              </Button>
              <Button
                disabled={!canWrite || busy}
                title={!canWrite ? "Requires the itsm.change:write permission." : undefined}
                onClick={() => setAction("rework")}
              >
                Return to execution…
              </Button>
            </>
          ) : null}
          {state === "verified" ? (
            <>
              <Button
                variant="primary"
                disabled={!canWrite || busy}
                title={!canWrite ? "Requires the itsm.change:write permission." : undefined}
                onClick={() => setAction("close")}
              >
                Close…
              </Button>
              <Button
                disabled={!canWrite || busy}
                title={!canWrite ? "Requires the itsm.change:write permission." : undefined}
                onClick={() => setAction("rework")}
              >
                Return to execution…
              </Button>
            </>
          ) : null}
          {state === "failed" ? (
            <Button
              disabled={!canWrite || busy}
              title={!canWrite ? "Requires the itsm.change:write permission." : undefined}
              onClick={() => setAction("rework")}
            >
              Re-plan (return to execution)…
            </Button>
          ) : null}
          {!isTerminal ? (
            <Button
              variant="danger"
              disabled={!canWrite || busy}
              title={!canWrite ? "Requires the itsm.change:write permission." : undefined}
              onClick={() => setAction("cancel")}
            >
              Cancel…
            </Button>
          ) : null}
          {!isTerminal ? (
            <Button
              disabled={!canWrite || busy}
              title={!canWrite ? "Requires the itsm.change:write permission." : undefined}
              onClick={() => setAction("edit")}
            >
              Edit details…
            </Button>
          ) : null}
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
          Only the legal next steps from {changeLifecycleLabel(state)} are
          offered
          {directNext.length > 0
            ? ` (direct: ${directNext.map((s) => changeLifecycleLabel(s)).join(", ")}).`
            : "."}{" "}
          Approval, execution and verification are separate operations
          with separate permissions — the engine is the authority and a
          refused action surfaces the engine&apos;s error honestly.
          Separation of duties: the requester cannot approve (R1); an
          approver cannot execute a high-risk change (R2); the executor
          cannot verify (R3).
        </p>
      </Card>

      <div className="card-grid" style={{ marginTop: 20 }}>
        <Card title="Approval">
          {ch.approvalInstance ? (
            <dl className="kv-list">
              <dt>Instance</dt>
              <dd className="mono">{ch.approvalInstance.id}</dd>
              <dt>Kind</dt>
              <dd>
                {ch.approvalInstance.kind === "pre-approved-template"
                  ? "Pre-approved template"
                  : "Policy"}
              </dd>
              <dt>Policy</dt>
              <dd>
                {ch.approvalInstance.policyName ??
                  ch.approvalInstance.policyId ??
                  "—"}
              </dd>
              <dt>State</dt>
              <dd>{changeApprovalLabel(ch.approvalState)}</dd>
              <dt>Requested by</dt>
              <dd>
                {ch.approvalInstance.requestedBy} ·{" "}
                {formatDateTime(ch.approvalInstance.requestedAt)}
              </dd>
              <dt>Expires</dt>
              <dd>{formatDateTime(ch.approvalInstance.expiresAt)}</dd>
              <dt>Deciders</dt>
              <dd>
                {ch.approvalInstance.deciders.length > 0
                  ? ch.approvalInstance.deciders.join(", ")
                  : "None recorded"}
              </dd>
              <dt>Decisions</dt>
              <dd>
                {ch.approvalInstance.decisions.length === 0 ? (
                  "No decisions recorded yet."
                ) : (
                  <ul style={{ margin: 0, paddingLeft: 18 }}>
                    {ch.approvalInstance.decisions.map((d) => (
                      <li key={d.id}>
                        {d.deciderId} — {d.decision} ·{" "}
                        {formatDateTime(d.decidedAt)}
                        {d.delegatedFrom ? ` (delegated from ${d.delegatedFrom})` : ""}
                        <br />
                        <span className="form-note">{d.reason}</span>
                      </li>
                    ))}
                  </ul>
                )}
              </dd>
              {ch.approvalInstance.kind === "pre-approved-template" &&
              ch.approvalInstance.preApprovedTemplate ? (
                <>
                  <dt>Pre-approval provenance</dt>
                  <dd>
                    Template {ch.approvalInstance.preApprovedTemplate.templateId}{" "}
                    v{ch.approvalInstance.preApprovedTemplate.templateVersion} —
                    approved once at the template level, not per instance.
                  </dd>
                </>
              ) : null}
              {ch.approvalInstance.delegations.length > 0 ? (
                <>
                  <dt>Delegations</dt>
                  <dd>
                    <ul style={{ margin: 0, paddingLeft: 18 }}>
                      {ch.approvalInstance.delegations.map((g, i) => (
                        <li key={i}>
                          {g.from} → {g.to} · {formatDateTime(g.at)}
                        </li>
                      ))}
                    </ul>
                  </dd>
                </>
              ) : null}
              {ch.approvalInstance.revokedBy ? (
                <>
                  <dt>Revoked</dt>
                  <dd>
                    by {ch.approvalInstance.revokedBy} ·{" "}
                    {formatDateTime(ch.approvalInstance.revokedAt)}
                    {ch.approvalInstance.revokeReason
                      ? ` — ${ch.approvalInstance.revokeReason}`
                      : ""}
                  </dd>
                </>
              ) : null}
            </dl>
          ) : (
            <p className="form-note">
              No approval has been requested for this change. Approval
              state is {changeApprovalLabel(ch.approvalState)}.
              {ch.changeType === "emergency" ? (
                <>
                  {" "}Emergency changes are approved by ECAB before
                  execution by default; retrospective approval is only
                  available where a policy explicitly allows it for a
                  named class — this change has no such policy recorded.
                </>
              ) : null}
            </p>
          )}
          <p className="form-note">
            Requester ≠ approver, always (R1). A pending approval that
            expires returns the change to Draft with an audit note — it
            is not a rejection, and expiry never approves.
          </p>
        </Card>

        <Card title="Execution">
          <dl className="kv-list">
            <dt>Execution state</dt>
            <dd>{changeExecutionLabel(ch.executionState)}</dd>
            <dt>Executed</dt>
            <dd>
              {ch.executedAt
                ? `${formatDateTime(ch.executedAt)} by ${ch.executedBy ?? "—"}`
                : "Not executed"}
            </dd>
            <dt>Precheck</dt>
            <dd>
              {ch.precheck
                ? `${ch.precheck.status}${ch.precheck.completedAt ? ` · completed ${formatDateTime(ch.precheck.completedAt)}` : ""}`
                : "Not started"}
            </dd>
            <dt>Dry-run</dt>
            <dd>
              {ch.dryRunResult
                ? ch.dryRunResult.passed
                  ? `Passed · ${formatDateTime(ch.dryRunResult.runAt)} by ${ch.dryRunResult.runBy}`
                  : `FAILED · ${formatDateTime(ch.dryRunResult.runAt)} by ${ch.dryRunResult.runBy} — execution is blocked until it passes`
                : "No dry-run recorded yet"}
            </dd>
            <dt>Backup</dt>
            <dd>{ch.backupRef ?? "No backup recorded yet"}</dd>
            <dt>Rollback</dt>
            <dd>
              {rollbackLabel(ch.rollbackState)}
              {!rollbackSupported
                ? " — no rollback exists for this change; the risk assessment must address it, and no Roll back button is shown."
                : ""}
            </dd>
          </dl>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <Button
              disabled={!canExecute || busy || ch.precheck?.status === "in-progress"}
              title={
                !canExecute
                  ? "Requires the itsm.change:execute permission."
                  : ch.precheck?.status === "in-progress"
                    ? "A precheck is already in progress."
                    : undefined
              }
              onClick={() =>
                void runMutation("Precheck started.", () =>
                  getApi().startChangePrecheck({
                    number: ch.number,
                    version: ch.version,
                  }),
                )
              }
            >
              Start precheck
            </Button>
            <Button
              disabled={
                !canExecute || busy || ch.precheck?.status !== "in-progress"
              }
              title={
                !canExecute
                  ? "Requires the itsm.change:execute permission."
                  : ch.precheck?.status !== "in-progress"
                    ? "Start a precheck first."
                    : undefined
              }
              onClick={() => setAction("complete-precheck")}
            >
              Complete precheck…
            </Button>
            <Button
              disabled={!canExecute || busy}
              title={
                !canExecute
                  ? "Requires the itsm.change:execute permission."
                  : undefined
              }
              onClick={() =>
                void runMutation("Dry-run recorded.", () =>
                  getApi().dryRunChange({
                    number: ch.number,
                    version: ch.version,
                  }),
                )
              }
            >
              Dry-run
            </Button>
            <Button
              disabled={!canExecute || busy}
              title={
                !canExecute
                  ? "Requires the itsm.change:execute permission."
                  : undefined
              }
              onClick={() => setAction("record-backup")}
            >
              Record backup…
            </Button>
            <Button
              disabled={!canWrite || busy || state !== "in-execution"}
              title={
                !canWrite
                  ? "Requires the itsm.change:write permission."
                  : state !== "in-execution"
                    ? "Execution steps are recorded while the change is in execution."
                    : undefined
              }
              onClick={() => setAction("record-step")}
            >
              Record execution step…
            </Button>
            {canRollback ? (
              <Button
                variant="danger"
                disabled={!canExecute || busy}
                title={
                  !canExecute
                    ? "Requires the itsm.change:execute permission."
                    : undefined
                }
                onClick={() => setAction("rollback")}
              >
                Roll back…
              </Button>
            ) : null}
          </div>
          <p className="form-note">
            Execution is a distinct, gated operation: approval still
            valid, window open, conflict re-check passed, dry-run passed
            where it applies, backup taken where it applies, executor
            holds itsm.change:execute and is not the approver. A refused
            execution is not a failed execution — the change stays{" "}
            {changeLifecycleLabel(state)}. Nothing here is shown as done
            until the engine says so.
          </p>
          {ch.dryRunResult?.diff ? (
            <p className="form-note" style={{ whiteSpace: "pre-wrap" }}>
              Dry-run diff: {ch.dryRunResult.diff}
            </p>
          ) : null}
          {ch.executionLog.length > 0 ? (
            <ol style={{ margin: "12px 0 0", paddingLeft: 20 }}>
              {ch.executionLog.map((e, i) => (
                <li key={i} style={{ marginBottom: 8 }}>
                  <strong>{e.step}</strong> — {e.outcome} · {e.actor} ·{" "}
                  {formatDateTime(e.startedAt)}
                  {e.finishedAt ? ` → ${formatDateTime(e.finishedAt)}` : ""}
                  <br />
                  <span className="form-note">{e.detail}</span>
                </li>
              ))}
            </ol>
          ) : (
            <p className="form-note">No execution steps recorded yet.</p>
          )}
        </Card>

        <Card title="Verification">
          <dl className="kv-list">
            <dt>Verification state</dt>
            <dd>{changeVerificationLabel(ch.verificationState)}</dd>
            <dt>Verified</dt>
            <dd>
              {ch.verifiedAt
                ? `${formatDateTime(ch.verifiedAt)} by ${ch.verifiedBy ?? "—"}`
                : "Not verified"}
            </dd>
            <dt>Evidence</dt>
            <dd>{ch.verificationEvidence ?? "None recorded"}</dd>
          </dl>
          {ch.verificationChecks.length > 0 ? (
            <ul style={{ margin: "0 0 12px", paddingLeft: 18 }}>
              {ch.verificationChecks.map((c, i) => (
                <li key={i}>
                  {c.name} — {c.outcome}
                  {c.evidence ? (
                    <>
                      <br />
                      <span className="form-note">{c.evidence}</span>
                    </>
                  ) : null}
                </li>
              ))}
            </ul>
          ) : (
            <p className="form-note">
              No verification checks recorded yet. Verification is a
              separate step from execution, performed by someone other
              than the executor, against the verification plan.
            </p>
          )}
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <Button
              variant="primary"
              disabled={verifyBlock !== null || busy}
              title={verifyBlock ?? undefined}
              onClick={() => setAction("verify")}
            >
              Verify…
            </Button>
          </div>
          <p className="form-note">
            The verifier must be distinct from the executor (R3). A
            failed check cannot be marked not-applicable after the fact;
            a failed verification returns the change to execution or to
            failed — it is never closed anyway.
          </p>
        </Card>

        <Card title="Schedule & conflicts">
          <dl className="kv-list">
            <dt>Scheduled window</dt>
            <dd>
              {ch.scheduledStart
                ? `${formatDateTime(ch.scheduledStart)} → ${formatDateTime(ch.scheduledEnd)}`
                : "Unscheduled"}
            </dd>
            <dt>Window timezone</dt>
            <dd>{ch.windowTimezone ?? "—"}</dd>
            <dt>Last conflict check</dt>
            <dd>{formatDateTime(ch.conflictCheckedAt)}</dd>
          </dl>
          {ch.conflicts.length === 0 ? (
            <p className="form-note">
              No conflicts reported by the last check. Conflicts are
              records, not transient warnings: an overlap in time that
              shares a CI, or an overlap with a freeze/blackout period.
            </p>
          ) : (
            <ul style={{ margin: "0 0 12px", paddingLeft: 18 }}>
              {ch.conflicts.map((c) => (
                <li key={c.id}>
                  <Badge tone={c.state === "open" ? "danger" : "muted"}>
                    {conflictKindLabel(c.kind)}
                  </Badge>{" "}
                  {c.otherChangeNumber ? (
                    <>
                      overlaps{" "}
                      <button
                        type="button"
                        className="link-button mono"
                        onClick={() => navigate(`/app/changes/${c.otherChangeNumber}`)}
                      >
                        {c.otherChangeNumber}
                      </button>{" "}
                    </>
                  ) : null}
                  {formatDateTime(c.overlapStart)} →{" "}
                  {formatDateTime(c.overlapEnd)} · {c.state}
                  <br />
                  <span className="form-note">{c.detail}</span>
                </li>
              ))}
            </ul>
          )}
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <Button
              disabled={!canWrite || busy || !ch.scheduledStart}
              title={
                !canWrite
                  ? "Requires the itsm.change:write permission."
                  : !ch.scheduledStart
                    ? "Set a scheduled window first."
                    : undefined
              }
              onClick={() => setAction("check-conflicts")}
            >
              Re-check conflicts…
            </Button>
          </div>
        </Card>
      </div>

      <div className="card-grid" style={{ marginTop: 20 }}>
        <Card title="Details">
          <dl className="kv-list">
            <dt>Number</dt>
            <dd className="mono">{ch.number}</dd>
            <dt>Title</dt>
            <dd>{ch.title}</dd>
            <dt>Description</dt>
            <dd>{ch.description || "—"}</dd>
            <dt>Type</dt>
            <dd>{changeTypeLabel(ch.changeType)}</dd>
            <dt>Origin</dt>
            <dd>{changeOriginLabel(ch.origin)}</dd>
            <dt>Template</dt>
            <dd>
              {ch.templateId
                ? `${ch.templateId} v${ch.templateVersion ?? "?"}`
                : "None"}
            </dd>
            <dt>Risk level</dt>
            <dd>{changeRiskLabel(ch.riskLevel)}</dd>
            <dt>Risk assessment</dt>
            <dd>{ch.riskAssessment || "—"}</dd>
            <dt>Impact assessment</dt>
            <dd>{ch.impactAssessment || "—"}</dd>
            <dt>Implementation plan</dt>
            <dd style={{ whiteSpace: "pre-wrap" }}>{ch.implementationPlan || "—"}</dd>
            <dt>Verification plan</dt>
            <dd style={{ whiteSpace: "pre-wrap" }}>{ch.verificationPlan || "—"}</dd>
            <dt>Backout plan</dt>
            <dd>
              {ch.backoutNotApplicable
                ? `Not applicable — ${ch.backoutNotApplicableReason ?? "no reason recorded"}`
                : ch.backoutPlan || "—"}
            </dd>
            <dt>Affected CIs</dt>
            <dd>
              {ch.noCi
                ? `None — ${ch.noCiReason ?? "no reason recorded"}`
                : ch.configurationItemIds.length > 0
                  ? ch.configurationItemIds.join(", ")
                  : "None listed"}
            </dd>
            <dt>Approval policy</dt>
            <dd>{ch.approvalPolicyId ?? "—"}</dd>
            <dt>Requester</dt>
            <dd>{ch.requesterId}</dd>
            <dt>Assignee</dt>
            <dd>{ch.assigneeId ?? "Unassigned"}</dd>
            <dt>Assignment group</dt>
            <dd>{ch.assignmentGroup ?? "—"}</dd>
            <dt>Failure note</dt>
            <dd>{ch.failureNote ?? "—"}</dd>
            <dt>Closure notes</dt>
            <dd>{ch.closureNotes ?? "—"}</dd>
            <dt>Cancelled reason</dt>
            <dd>{ch.cancelledReason ?? "—"}</dd>
            <dt>Rejected reason</dt>
            <dd>{ch.rejectedReason ?? "—"}</dd>
            <dt>Created</dt>
            <dd>{formatDateTime(ch.createdAt)} by {ch.createdBy}</dd>
            <dt>Updated</dt>
            <dd>{formatDateTime(ch.updatedAt)} by {ch.updatedBy}</dd>
          </dl>
        </Card>

        <Card title="Linked records">
          {ch.links.length === 0 &&
          ch.linkedIncidentIds.length === 0 &&
          ch.linkedProblemIds.length === 0 ? (
            <p className="form-note">
              No linked records. Links to incidents, other changes and
              (as stored references) problems appear here.
            </p>
          ) : (
            <ul style={{ margin: 0, paddingLeft: 18 }}>
              {ch.linkedIncidentIds.map((id) => (
                <li key={`inc-${id}`}>
                  <button
                    type="button"
                    className="link-button mono"
                    onClick={() => navigate(`/app/incidents/${id}`)}
                  >
                    {id}
                  </button>{" "}
                  (incident — origin link)
                </li>
              ))}
              {ch.linkedProblemIds.map((id) => (
                <li key={`prb-${id}`}>
                  <span className="mono">{id}</span> (problem reference —
                  stored unresolved; problems are Step 4)
                </li>
              ))}
              {ch.links.map((l) => (
                <li key={l.id}>
                  {l.targetType === "change" && l.targetNumber ? (
                    <button
                      type="button"
                      className="link-button mono"
                      onClick={() => navigate(`/app/changes/${l.targetNumber}`)}
                    >
                      {l.targetNumber}
                    </button>
                  ) : l.targetType === "incident" && l.targetNumber ? (
                    <button
                      type="button"
                      className="link-button mono"
                      onClick={() => navigate(`/app/incidents/${l.targetNumber}`)}
                    >
                      {l.targetNumber}
                    </button>
                  ) : (
                    <span className="mono">{l.targetNumber ?? l.targetId}</span>
                  )}{" "}
                  ({l.linkType}
                  {l.targetType === "problem" ? " · problem reference, stored unresolved" : ""})
                  · by {l.createdBy} · {formatDateTime(l.createdAt)}{" "}
                  <Button
                    variant="ghost"
                    disabled={!canWrite || busy}
                    title={
                      canWrite
                        ? undefined
                        : "Requires the itsm.change:write permission."
                    }
                    onClick={() =>
                      void runMutation("Link removed.", () =>
                        getApi().removeChangeLink({
                          number: ch.number,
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
                  : "Requires the itsm.change:write permission."
              }
              onClick={() => setAction("add-link")}
            >
              Add link…
            </Button>
          </p>
        </Card>

        <Card title="Attachments (references only)">
          <p className="form-note">
            Attachments are remote references only — no file is ever
            uploaded to Molecule.
          </p>
          <AttachmentList changeNumber={ch.number} />
          <p style={{ marginTop: 12 }}>
            <Button
              disabled={!canWrite || busy}
              title={
                canWrite
                  ? undefined
                  : "Requires the itsm.change:write permission."
              }
              onClick={() => setAction("add-attachment")}
            >
              Add attachment reference…
            </Button>
          </p>
        </Card>

        <Card title="Custom fields">
          {definitions.length === 0 ? (
            <p className="form-note">
              No custom-field definitions exist yet. An administrator can
              create them from the Custom Fields page.
            </p>
          ) : (
            <dl className="kv-list">
              {definitions.map((d) => {
                const stored = ch.customFields[d.key];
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
                          getApi().setChangeCustomFieldValue({
                            number: ch.number,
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
        </Card>
      </div>

      <div style={{ marginTop: 20 }}>
        <Card title="Activity timeline">
          <div style={{ display: "flex", gap: 8, marginBottom: 12 }}>
            <Button
              disabled={!canWrite || busy}
              title={
                canWrite
                  ? undefined
                  : "Requires the itsm.change:write permission."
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
                  : "Requires the itsm.change:write permission."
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

      {/* ---- Action dialogs ---- */}
      {action === "request-approval" ? (
        <RequestApprovalDialog
          change={ch}
          onClose={() => setAction(null)}
          onSubmit={(policyId) =>
            runMutation(`Approval requested for ${ch.number}.`, () =>
              getApi().requestChangeApproval({
                number: ch.number,
                version: ch.version,
                approvalPolicyId: policyId || undefined,
              }),
            )
          }
        />
      ) : null}
      {action === "decide-approve" || action === "decide-reject" ? (
        <DecideDialog
          change={ch}
          decision={action === "decide-approve" ? "approve" : "reject"}
          onClose={() => setAction(null)}
          onSubmit={(reason) =>
            runMutation(
              `Change ${ch.number} ${action === "decide-approve" ? "approved" : "rejected"}.`,
              () =>
                getApi().decideChangeApproval({
                  number: ch.number,
                  approvalInstanceId:
                    ch.approvalInstance?.id ?? undefined,
                  decision: action === "decide-approve" ? "approve" : "reject",
                  reason,
                }),
            )
          }
        />
      ) : null}
      {action === "revoke-approval" ? (
        <ReasonDialog
          title="Revoke approval"
          description={`Revoke the approved approval on ${ch.number}? The change returns to pending approval (fresh approval needed) or to draft — the engine records the revocation and the reason.`}
          confirmLabel="Revoke approval"
          onClose={() => setAction(null)}
          onSubmit={(reason) =>
            runMutation(`Approval revoked on ${ch.number}.`, () =>
              getApi().revokeChangeApproval({
                number: ch.number,
                version: ch.version,
                reason,
              }),
            )
          }
        />
      ) : null}
      {action === "schedule" ? (
        <ScheduleDialog
          change={ch}
          onClose={() => setAction(null)}
          onSubmit={(start, end, tz, override, overrideReason) =>
            runMutation(`Change ${ch.number} scheduled.`, () =>
              getApi().scheduleChange({
                number: ch.number,
                version: ch.version,
                scheduledStart: start,
                scheduledEnd: end,
                windowTimezone: tz,
                overrideConflicts: override,
                overrideReason: overrideReason || undefined,
              }),
            )
          }
        />
      ) : null}
      {action === "check-conflicts" ? (
        <CheckConflictsDialog
          change={ch}
          onClose={() => setAction(null)}
        />
      ) : null}
      {action === "complete-precheck" ? (
        <CompletePrecheckDialog
          change={ch}
          onClose={() => setAction(null)}
          onSubmit={(outcome, detail) =>
            runMutation(`Precheck ${outcome} for ${ch.number}.`, () =>
              getApi().completeChangePrecheck({
                number: ch.number,
                version: ch.version,
                outcome,
                detail: detail || undefined,
              }),
            )
          }
        />
      ) : null}
      {action === "record-backup" ? (
        <RecordBackupDialog
          onClose={() => setAction(null)}
          onSubmit={(backupRef) =>
            runMutation("Backup recorded.", () =>
              getApi().recordChangeBackup({
                number: ch.number,
                version: ch.version,
                backupRef,
              }),
            )
          }
        />
      ) : null}
      {action === "execute" ? (
        <ExecuteDialog
          change={ch}
          onClose={() => setAction(null)}
          onSubmit={(reason) =>
            runMutation(`Execution started for ${ch.number}.`, () =>
              getApi().executeChange({
                number: ch.number,
                version: ch.version,
                reason: reason || undefined,
              }),
            )
          }
        />
      ) : null}
      {action === "record-step" ? (
        <RecordStepDialog
          onClose={() => setAction(null)}
          onSubmit={(step, outcome, detail) =>
            runMutation("Execution step recorded.", () =>
              getApi().recordChangeExecution({
                number: ch.number,
                step,
                outcome,
                detail: detail || undefined,
              }),
            )
          }
        />
      ) : null}
      {action === "rollback" ? (
        <ReasonDialog
          title="Roll back change"
          description={`Run the backout plan for ${ch.number}? Rollback runs the backout plan and records its outcome honestly — a failed rollback is escalated, never retried blindly.`}
          confirmLabel="Roll back change"
          onClose={() => setAction(null)}
          onSubmit={(reason) =>
            runMutation(`Rollback started for ${ch.number}.`, () =>
              getApi().rollbackChange({
                number: ch.number,
                version: ch.version,
                reason,
              }),
            )
          }
        />
      ) : null}
      {action === "verify" ? (
        <VerifyDialog
          change={ch}
          onClose={() => setAction(null)}
          onSubmit={(checks, evidence) =>
            runMutation(`Change ${ch.number} verified.`, () =>
              getApi().verifyChange({
                number: ch.number,
                version: ch.version,
                checks,
                evidence: evidence || undefined,
              }),
            )
          }
        />
      ) : null}
      {action === "mark-failed" ? (
        <ReasonDialog
          title="Mark execution failed"
          description={`Mark the execution of ${ch.number} as failed? A failed change is never auto-closed and never auto-retried — it needs a backout/rollback decision next.`}
          confirmLabel="Mark failed"
          reasonLabel="Failure note"
          reasonHint="What failed, and what state the change is in now."
          onClose={() => setAction(null)}
          onSubmit={(reason) => void doTransition("failed", reason)}
        />
      ) : null}
      {action === "rework" ? (
        <ReasonDialog
          title="Return to execution"
          description={`Return ${ch.number} to execution for rework? If the rework changes material fields (${MATERIAL_FIELDS.join(", ")}), re-approval is required — the engine enforces it.`}
          confirmLabel="Return to execution"
          onClose={() => setAction(null)}
          onSubmit={(reason) => void doTransition("in-execution", reason)}
        />
      ) : null}
      {action === "close" ? (
        <CloseDialog
          change={ch}
          onClose={() => setAction(null)}
          onSubmit={(reason, notes) =>
            runMutation(`Change ${ch.number} closed.`, () =>
              getApi().closeChange({
                number: ch.number,
                version: ch.version,
                reason,
                notes: notes || undefined,
              }),
            )
          }
        />
      ) : null}
      {action === "cancel" ? (
        <ReasonDialog
          title="Cancel change"
          description={`Cancel ${ch.number}? Cancelled changes are terminal. Cancelling an approved or scheduled change revokes its approval automatically.`}
          confirmLabel="Cancel change"
          onClose={() => setAction(null)}
          onSubmit={(reason) =>
            runMutation(`Change ${ch.number} cancelled.`, () =>
              getApi().cancelChange({
                number: ch.number,
                version: ch.version,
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
              getApi().addChangeComment({
                number: ch.number,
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
              getApi().addChangeWorkNote({ number: ch.number, body }),
            )
          }
        />
      ) : null}
      {action === "add-link" ? (
        <AddLinkDialog
          onClose={() => setAction(null)}
          onSubmit={(targetType, target, linkType) =>
            runMutation("Link added.", () =>
              getApi().addChangeLink({
                number: ch.number,
                targetType,
                toChangeNumber: targetType === "change" ? target : undefined,
                toIncidentNumber: targetType === "incident" ? target : undefined,
                toProblemRef: targetType === "problem" ? target : undefined,
                toRequestId: targetType === "request" ? target : undefined,
                linkType,
              }),
            )
          }
        />
      ) : null}
      {action === "add-attachment" ? (
        <AttachmentDialog
          onClose={() => setAction(null)}
          onSubmit={(fileName, externalRef, sizeBytes, contentHash) =>
            runMutation("Attachment reference added.", () =>
              getApi().addChangeAttachment({
                number: ch.number,
                fileName,
                externalRef,
                sizeBytes: sizeBytes || undefined,
                contentHash: contentHash || undefined,
              }),
            )
          }
        />
      ) : null}
      {action === "edit" ? (
        <EditDialog
          change={ch}
          assignable={assignable}
          templates={templates}
          onClose={() => setAction(null)}
          onSaved={() => {
            setAction(null);
            void load();
          }}
        />
      ) : null}
      {confirmDelete ? (
        <DeleteDialog
          change={ch}
          onClose={() => setConfirmDelete(false)}
          onConfirm={(reason) => {
            setConfirmDelete(false);
            void runMutation(`Change ${ch.number} deleted.`, () =>
              getApi()
                .deleteChange({ number: ch.number, reason })
                .then((res) => {
                  if (res.ok) navigate("/app/changes");
                  return res;
                }),
            );
          }}
        />
      ) : null}
    </div>
  );
}

/** Attachments have no list method in the Step 3 contract, so the
 *  detail page shows the honest state: references are recorded via
 *  addAttachment and surfaced in the activity timeline; there is no
 *  separate attachment list to render yet. */
function AttachmentList({ changeNumber }: { changeNumber: string }) {
  void changeNumber;
  return (
    <p className="form-note">
      No attachment list is available: the Step 3 contract records
      attachment references (file name, size, hash, external
      reference) and shows them in the activity timeline, but has no
      listAttachments method yet.
    </p>
  );
}

/* ---------- Per-action dialogs ---------- */

function RequestApprovalDialog({
  change,
  onClose,
  onSubmit,
}: {
  change: Change;
  onClose: () => void;
  onSubmit: (policyId: string) => void;
}) {
  const [policyId, setPolicyId] = useState(change.approvalPolicyId ?? "");
  const [localError, setLocalError] = useState<string | null>(null);
  const submit = () => {
    if (
      (change.changeType === "normal" || change.changeType === "emergency") &&
      !policyId.trim()
    ) {
      setLocalError(
        "Normal and Emergency changes need an approval policy selected.",
      );
      return;
    }
    onSubmit(policyId.trim());
  };
  return (
    <Dialog title="Request approval" onClose={onClose}>
      <p>
        Requesting approval moves {change.number} from Draft to Pending
        approval. The approval policy names the deciders; the requester
        cannot approve their own change (R1). Drafts may be edited
        freely — after approval, edits to material fields (
        {MATERIAL_FIELDS.join(", ")}) void the approval.
      </p>
      {localError ? (
        <p className="field-error" role="alert">
          {localError}
        </p>
      ) : null}
      <TextField
        id="approval-policy"
        label="Approval policy"
        hint="Policy id or name. Standard changes use the template default; Normal and Emergency changes must name one."
        placeholder="e.g. sequential-two-approvers"
        value={policyId}
        onChange={(e) => setPolicyId(e.target.value)}
      />
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button variant="primary" onClick={submit}>
          Request approval
        </Button>
      </div>
    </Dialog>
  );
}

function DecideDialog({
  change,
  decision,
  onClose,
  onSubmit,
}: {
  change: Change;
  decision: "approve" | "reject";
  onClose: () => void;
  onSubmit: (reason: string) => void;
}) {
  const form = useForm<{ reason: string }>({
    initialValues: { reason: "" },
    fields: { reason: { label: "Reason", id: "decide-reason" } },
    validators: {
      reason: required(
        "A reason is required for both approve and reject decisions.",
      ),
    },
    onSubmit: (v) => onSubmit(v.reason.trim()),
  });
  const instance = change.approvalInstance;
  return (
    <Dialog
      title={`${decision === "approve" ? "Approve" : "Reject"} change`}
      onClose={onClose}
    >
      <p>
        {decision === "approve" ? "Approve" : "Reject"} {change.number} (
        {change.title})? The decision, your name and the reason are
        recorded on the approval instance and audited.
      </p>
      {instance ? (
        <p className="form-note">
          Policy: {instance.policyName ?? instance.policyId ?? "—"} ·{" "}
          {instance.decisions.length} decision
          {instance.decisions.length === 1 ? "" : "s"} recorded ·{" "}
          {instance.expiresAt
            ? `expires ${formatDateTime(instance.expiresAt)}`
            : "no expiry recorded"}
        </p>
      ) : null}
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Textarea
          label="Reason"
          required
          hint="Required for both approve and reject. A rejection is terminal for this change — rework means a new change."
          rows={3}
          {...form.fieldProps("reason")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button
            variant={decision === "approve" ? "primary" : "danger"}
            type="submit"
            loading={form.isSubmitting}
          >
            {decision === "approve" ? "Approve change" : "Reject change"}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function ScheduleDialog({
  change,
  onClose,
  onSubmit,
}: {
  change: Change;
  onClose: () => void;
  onSubmit: (
    start: string,
    end: string,
    tz: string,
    override: boolean,
    overrideReason: string,
  ) => void;
}) {
  const { notify } = useToast();
  const [conflicts, setConflicts] = useState<ChangeConflict[] | null>(null);
  const [checking, setChecking] = useState(false);
  const [override, setOverride] = useState(false);
  const [overrideReason, setOverrideReason] = useState("");
  const [localError, setLocalError] = useState<string | null>(null);
  const form = useForm<{
    start: string;
    end: string;
    tz: string;
  }>({
    initialValues: {
      start: change.scheduledStart
        ? change.scheduledStart.slice(0, 16)
        : "",
      end: change.scheduledEnd ? change.scheduledEnd.slice(0, 16) : "",
      tz: change.windowTimezone ?? "UTC",
    },
    fields: {
      start: { label: "Scheduled start", id: "schedule-start" },
      end: { label: "Scheduled end", id: "schedule-end" },
      tz: { label: "Window timezone", id: "schedule-tz" },
    },
    validators: {
      start: required("A scheduled start is required."),
      end: required("A scheduled end is required."),
      tz: required("A window timezone is required."),
    },
    onSubmit: (v) => {
      const start = new Date(v.start);
      const end = new Date(v.end);
      if (!Number.isNaN(start.getTime()) && !Number.isNaN(end.getTime()) && end <= start) {
        setLocalError("The scheduled window end must be after its start.");
        return;
      }
      const hard = (conflicts ?? []).some(
        (c) => c.kind === "freeze" || c.kind === "blackout",
      );
      if (hard) {
        setLocalError(
          "This window overlaps a freeze or blackout period — scheduling is refused, not overridable.",
        );
        return;
      }
      if ((conflicts ?? []).length > 0 && override && !overrideReason.trim()) {
        setLocalError("Overriding a conflict needs a reason (audited).");
        return;
      }
      onSubmit(
        start.toISOString(),
        end.toISOString(),
        v.tz.trim(),
        override,
        overrideReason.trim(),
      );
    },
  });
  const checkConflicts = async () => {
    if (!form.values.start || !form.values.end) {
      setLocalError("Enter a start and end before checking conflicts.");
      return;
    }
    setChecking(true);
    setLocalError(null);
    const res = await getApi().checkChangeConflicts({
      number: change.number,
      scheduledStart: new Date(form.values.start).toISOString(),
      scheduledEnd: new Date(form.values.end).toISOString(),
      windowTimezone: form.values.tz.trim() || undefined,
      configurationItemIds:
        change.configurationItemIds.length > 0
          ? change.configurationItemIds
          : undefined,
    });
    setChecking(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    setConflicts(res.data.conflicts);
  };
  const hardConflict = (conflicts ?? []).some(
    (c) => c.kind === "freeze" || c.kind === "blackout",
  );
  return (
    <Dialog title="Schedule change" onClose={onClose}>
      <p>
        Scheduling requires a window that does not conflict. A CI
        overlap is a warning that can be overridden with a reason; a
        freeze/blackout overlap is a hard refusal.
      </p>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        {localError ? (
          <p className="field-error" role="alert">
            {localError}
          </p>
        ) : null}
        <TextField
          label="Scheduled start"
          required
          type="datetime-local"
          {...form.fieldProps("start")}
        />
        <TextField
          label="Scheduled end"
          required
          type="datetime-local"
          {...form.fieldProps("end")}
        />
        <TextField
          label="Window timezone"
          required
          hint="IANA timezone name, e.g. UTC or Asia/Kolkata."
          {...form.fieldProps("tz")}
        />
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          <Button type="button" disabled={checking} onClick={() => void checkConflicts()}>
            {checking ? "Checking…" : "Check conflicts"}
          </Button>
        </div>
        {conflicts !== null ? (
          conflicts.length === 0 ? (
            <p className="form-note" role="note">
              No conflicts for this window.
            </p>
          ) : (
            <div>
              <p className="field-error" role="alert">
                {conflicts.length} conflict
                {conflicts.length === 1 ? "" : "s"} found:
              </p>
              <ul style={{ margin: "0 0 12px", paddingLeft: 18 }}>
                {conflicts.map((c) => (
                  <li key={c.id}>
                    {conflictKindLabel(c.kind)}
                    {c.otherChangeNumber ? ` with ${c.otherChangeNumber}` : ""} ·{" "}
                    {formatDateTime(c.overlapStart)} →{" "}
                    {formatDateTime(c.overlapEnd)}
                    <br />
                    <span className="form-note">{c.detail}</span>
                  </li>
                ))}
              </ul>
              {!hardConflict ? (
                <>
                  <label style={{ display: "block", margin: "4px 0 12px" }}>
                    <input
                      type="checkbox"
                      checked={override}
                      onChange={(e) => setOverride(e.target.checked)}
                    />{" "}
                    Override these conflicts (audited)
                  </label>
                  {override ? (
                    <TextField
                      id="override-reason"
                      label="Override reason"
                      required
                      hint="Why these overlapping changes are judged compatible."
                      value={overrideReason}
                      onChange={(e) => setOverrideReason(e.target.value)}
                    />
                  ) : null}
                </>
              ) : (
                <p className="form-note">
                  Freeze/blackout overlaps cannot be overridden. Pick a
                  different window.
                </p>
              )}
            </div>
          )
        ) : null}
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Schedule change
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function CheckConflictsDialog({
  change,
  onClose,
}: {
  change: Change;
  onClose: () => void;
}) {
  const { notify } = useToast();
  const [conflicts, setConflicts] = useState<ChangeConflict[] | null>(null);
  const [checking, setChecking] = useState(true);
  useEffect(() => {
    let cancelled = false;
    void getApi()
      .checkChangeConflicts({
        number: change.number,
        scheduledStart: change.scheduledStart ?? new Date().toISOString(),
        scheduledEnd:
          change.scheduledEnd ?? new Date(Date.now() + 3600_000).toISOString(),
        windowTimezone: change.windowTimezone ?? undefined,
        configurationItemIds:
          change.configurationItemIds.length > 0
            ? change.configurationItemIds
            : undefined,
      })
      .then((res) => {
        if (cancelled) return;
        setChecking(false);
        if (!res.ok) {
          notify("error", res.error.message);
          onClose();
          return;
        }
        setConflicts(res.data.conflicts);
      });
    return () => {
      cancelled = true;
    };
  }, [change, notify, onClose]);
  return (
    <Dialog title="Conflict check" onClose={onClose}>
      {checking ? (
        <LoadingState label="Checking conflicts…" />
      ) : conflicts !== null ? (
        conflicts.length === 0 ? (
          <p>No conflicts for the scheduled window.</p>
        ) : (
          <ul style={{ margin: 0, paddingLeft: 18 }}>
            {conflicts.map((c) => (
              <li key={c.id} style={{ marginBottom: 8 }}>
                <Badge tone={c.state === "open" ? "danger" : "muted"}>
                  {conflictKindLabel(c.kind)}
                </Badge>{" "}
                {c.otherChangeNumber ? `with ${c.otherChangeNumber} · ` : ""}
                {formatDateTime(c.overlapStart)} →{" "}
                {formatDateTime(c.overlapEnd)} · {c.state}
                <br />
                <span className="form-note">{c.detail}</span>
              </li>
            ))}
          </ul>
        )
      ) : (
        <p>Could not check conflicts.</p>
      )}
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button onClick={onClose}>Close</Button>
      </div>
    </Dialog>
  );
}

function CompletePrecheckDialog({
  change,
  onClose,
  onSubmit,
}: {
  change: Change;
  onClose: () => void;
  onSubmit: (outcome: "passed" | "failed", detail: string) => void;
}) {
  const form = useForm<{ outcome: string; detail: string }>({
    initialValues: { outcome: "passed", detail: "" },
    fields: {
      outcome: { label: "Outcome", id: "precheck-outcome" },
      detail: { label: "Detail", id: "precheck-detail" },
    },
    validators: {
      outcome: required("An outcome is required."),
    },
    onSubmit: (v) =>
      onSubmit(v.outcome as "passed" | "failed", v.detail.trim()),
  });
  return (
    <Dialog title="Complete precheck" onClose={onClose}>
      <p>
        Record the outcome of the execution-gate precheck for{" "}
        {change.number}: approval still valid, window open, conflicts
        re-checked, dry-run passed, backup taken, targets reachable. A
        failed precheck blocks execution.
      </p>
      {change.precheck?.checks.length ? (
        <ul style={{ margin: "0 0 12px", paddingLeft: 18 }}>
          {change.precheck.checks.map((c, i) => (
            <li key={i}>
              {c.name} — {c.outcome}
              <br />
              <span className="form-note">{c.detail}</span>
            </li>
          ))}
        </ul>
      ) : null}
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Select
          label="Outcome"
          required
          options={[
            { value: "passed", label: "Passed" },
            { value: "failed", label: "Failed" },
          ]}
          {...form.fieldProps("outcome")}
        />
        <Textarea
          label="Detail"
          hint="What was checked and what the result was."
          rows={3}
          {...form.fieldProps("detail")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Record precheck outcome
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function RecordBackupDialog({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (backupRef: string) => void;
}) {
  const form = useForm<{ backupRef: string }>({
    initialValues: { backupRef: "" },
    fields: { backupRef: { label: "Backup reference", id: "backup-ref" } },
    validators: {
      backupRef: combineValidators(
        required("A backup reference is required."),
        maxLength(500, "Backup reference must be at most 500 characters."),
      ),
    },
    onSubmit: (v) => onSubmit(v.backupRef.trim()),
  });
  return (
    <Dialog title="Record backup" onClose={onClose}>
      <p className="form-note">
        Backup before apply: the reference (backup id or path) names a
        backup created for this change. Backup content is never stored
        in the change record.
      </p>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <TextField
          label="Backup reference"
          required
          hint="e.g. backup id or path, such as bk-2026-12-01-001."
          {...form.fieldProps("backupRef")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Record backup
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function ExecuteDialog({
  change,
  onClose,
  onSubmit,
}: {
  change: Change;
  onClose: () => void;
  onSubmit: (reason: string) => void;
}) {
  const form = useForm<{ reason: string }>({
    initialValues: { reason: "" },
    fields: { reason: { label: "Reason", id: "execute-reason" } },
    validators: {},
    onSubmit: (v) => onSubmit(v.reason.trim()),
  });
  const gate: Array<[string, boolean, string]> = [
    [
      "Approval",
      change.approvalState === "approved",
      changeApprovalLabel(change.approvalState),
    ],
    [
      "Dry-run",
      !change.dryRunResult || change.dryRunResult.passed,
      change.dryRunResult
        ? change.dryRunResult.passed
          ? "passed"
          : "FAILED — blocks execution"
        : "not recorded (required where dry-run applies)",
    ],
    [
      "Backup",
      change.backupRef !== null && change.backupRef !== undefined,
      change.backupRef ?? "not recorded (required where backup applies)",
    ],
    [
      "Precheck",
      !change.precheck || change.precheck.status === "passed",
      change.precheck?.status ?? "not started",
    ],
    [
      "Window",
      change.scheduledStart !== null && change.scheduledStart !== undefined,
      change.scheduledStart
        ? `${formatDateTime(change.scheduledStart)} → ${formatDateTime(change.scheduledEnd)}`
        : "unscheduled — Standard on-demand only",
    ],
  ];
  const blocked = gate.some(([, ok]) => !ok);
  return (
    <Dialog title="Execute change" onClose={onClose}>
      <p>
        Executing {change.number} runs the execution gate first: the
        gate re-evaluates approval, window, conflicts, dry-run, backup
        and executor eligibility at execution time. A gate failure is a
        refusal with a named reason — the change stays{" "}
        {changeLifecycleLabel(change.lifecycleState)} and is not marked
        failed.
      </p>
      <dl className="kv-list">
        {gate.map(([label, ok, detail]) => (
          <span key={label} style={{ display: "contents" }}>
            <dt>{label}</dt>
            <dd>
              <Badge tone={ok ? "ok" : "danger"}>{ok ? "Ready" : "Not ready"}</Badge>{" "}
              {detail}
            </dd>
          </span>
        ))}
      </dl>
      {blocked ? (
        <p className="field-error" role="alert">
          One or more gate items are not ready. The engine will refuse
          execution until they are — fix them first rather than
          submitting and relying on the refusal.
        </p>
      ) : null}
      <form onSubmit={form.handleSubmit} noValidate>
        <Textarea
          label="Reason (optional)"
          hint="Why this change is being executed now."
          rows={2}
          {...form.fieldProps("reason")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Execute change
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function RecordStepDialog({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (
    step: string,
    outcome: "success" | "failed" | "skipped-with-reason",
    detail: string,
  ) => void;
}) {
  const form = useForm<{ step: string; outcome: string; detail: string }>({
    initialValues: { step: "", outcome: "success", detail: "" },
    fields: {
      step: { label: "Step", id: "exec-step" },
      outcome: { label: "Outcome", id: "exec-outcome" },
      detail: { label: "Detail", id: "exec-detail" },
    },
    validators: {
      step: required("A step name is required."),
      outcome: required("An outcome is required."),
    },
    onSubmit: (v) =>
      onSubmit(
        v.step.trim(),
        v.outcome as "success" | "failed" | "skipped-with-reason",
        v.detail.trim(),
      ),
  });
  return (
    <Dialog title="Record execution step" onClose={onClose}>
      <p className="form-note">
        Each step is appended to the execution log with its outcome.
        Record what actually happened — a step is never marked
        successful unless it was.
      </p>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <TextField
          label="Step"
          required
          hint="The implementation-plan step this records, e.g. 'Apply the authorization set on core-sw-01'."
          {...form.fieldProps("step")}
        />
        <Select
          label="Outcome"
          required
          options={[
            { value: "success", label: "Success" },
            { value: "failed", label: "Failed" },
            { value: "skipped-with-reason", label: "Skipped (with reason)" },
          ]}
          {...form.fieldProps("outcome")}
        />
        <Textarea
          label="Detail"
          hint="What happened, including any output or error."
          rows={3}
          {...form.fieldProps("detail")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Record step
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function VerifyDialog({
  change,
  onClose,
  onSubmit,
}: {
  change: Change;
  onClose: () => void;
  onSubmit: (
    checks: Array<{ name: string; outcome: "passed" | "failed" | "not-applicable"; evidence?: string }>,
    evidence: string,
  ) => void;
}) {
  const { notify } = useToast();
  const [checks, setChecks] = useState<
    Array<{ name: string; outcome: "passed" | "failed" | "not-applicable"; evidence: string }>
  >(
    change.verificationChecks.length > 0
      ? change.verificationChecks.map((c) => ({
          name: c.name,
          outcome: c.outcome,
          evidence: c.evidence ?? "",
        }))
      : [{ name: "", outcome: "passed", evidence: "" }],
  );
  const [evidence, setEvidence] = useState(change.verificationEvidence ?? "");
  const [localError, setLocalError] = useState<string | null>(null);
  const submit = () => {
    if (checks.length === 0) {
      setLocalError("At least one verification check is required.");
      return;
    }
    if (checks.some((c) => !c.name.trim())) {
      setLocalError("Every check needs a name.");
      return;
    }
    if (checks.some((c) => c.outcome === "failed")) {
      notify(
        "error",
        "A check failed — verification cannot pass. Record the failure and return the change to execution, or mark it failed.",
      );
      return;
    }
    onSubmit(
      checks.map((c) => ({
        name: c.name.trim(),
        outcome: c.outcome,
        evidence: c.evidence.trim() || undefined,
      })),
      evidence.trim(),
    );
  };
  return (
    <Dialog title="Verify change" onClose={onClose}>
      <p>
        Verify {change.number} against its verification plan. Each
        check names the expected evidence. The change becomes verified
        only when every check passes (or is marked not-applicable with
        a reason — a failed check cannot be marked not-applicable after
        the fact).
      </p>
      <p className="form-note">
        Verification plan: {change.verificationPlan || "—"}
      </p>
      {localError ? (
        <p className="field-error" role="alert">
          {localError}
        </p>
      ) : null}
      {checks.map((c, i) => (
        <div key={i} style={{ borderTop: "1px solid var(--hatch-widget-border)", paddingTop: 12, marginTop: 12 }}>
          <TextField
            id={`verify-check-${i}-name`}
            label={`Check ${i + 1} name`}
            required
            value={c.name}
            onChange={(e) =>
              setChecks((prev) =>
                prev.map((row, j) => (j === i ? { ...row, name: e.target.value } : row)),
              )
            }
          />
          <Select
            id={`verify-check-${i}-outcome`}
            label="Outcome"
            options={[
              { value: "passed", label: "Passed" },
              { value: "failed", label: "Failed" },
              { value: "not-applicable", label: "Not applicable" },
            ]}
            value={c.outcome}
            onChange={(e) =>
              setChecks((prev) =>
                prev.map((row, j) =>
                  j === i
                    ? {
                        ...row,
                        outcome: e.target.value as
                          | "passed"
                          | "failed"
                          | "not-applicable",
                      }
                    : row,
                ),
              )
            }
          />
          <TextField
            id={`verify-check-${i}-evidence`}
            label="Evidence"
            hint="Command output, state query, or test result that proves the check."
            value={c.evidence}
            onChange={(e) =>
              setChecks((prev) =>
                prev.map((row, j) => (j === i ? { ...row, evidence: e.target.value } : row)),
              )
            }
          />
          <Button
            variant="ghost"
            disabled={checks.length <= 1}
            onClick={() => setChecks((prev) => prev.filter((_, j) => j !== i))}
          >
            Remove check
          </Button>
        </div>
      ))}
      <p style={{ marginTop: 12 }}>
        <Button
          onClick={() =>
            setChecks((prev) => [
              ...prev,
              { name: "", outcome: "passed", evidence: "" },
            ])
          }
        >
          Add check
        </Button>
      </p>
      <Textarea
        id="verify-evidence"
        label="Verification evidence (overall)"
        hint="Overall evidence for the verification, e.g. a link to the test run."
        rows={2}
        value={evidence}
        onChange={(e) => setEvidence(e.target.value)}
      />
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button variant="primary" onClick={submit}>
          Record verification
        </Button>
      </div>
    </Dialog>
  );
}

function CloseDialog({
  change,
  onClose,
  onSubmit,
}: {
  change: Change;
  onClose: () => void;
  onSubmit: (reason: string, notes: string) => void;
}) {
  const form = useForm<{ reason: string; notes: string }>({
    initialValues: { reason: "", notes: "" },
    fields: {
      reason: { label: "Reason", id: "close-reason" },
      notes: { label: "Closure notes", id: "close-notes" },
    },
    validators: {
      reason: required("A reason is required."),
    },
    onSubmit: (v) => onSubmit(v.reason.trim(), v.notes.trim()),
  });
  return (
    <Dialog title="Close change" onClose={onClose}>
      <p>
        Close {change.number}? Closure requires verification passed,
        backout/rollback state resolved, and the linked records
        notified. Closure is a separate step from verification.
      </p>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Textarea
          label="Reason"
          required
          rows={2}
          {...form.fieldProps("reason")}
        />
        <Textarea
          label="Closure notes"
          hint="What was delivered, and anything the linked incident or problem needs to know."
          rows={3}
          {...form.fieldProps("notes")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Close change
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

function AddLinkDialog({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (
    targetType: "change" | "incident" | "problem" | "request",
    target: string,
    linkType: "related-to" | "caused-by" | "fixes" | "duplicate-of",
  ) => void;
}) {
  const form = useForm<{ targetType: string; target: string; linkType: string }>({
    initialValues: { targetType: "incident", target: "", linkType: "related-to" },
    fields: {
      targetType: { label: "Target type", id: "link-target-type" },
      target: { label: "Target", id: "link-target" },
      linkType: { label: "Link type", id: "link-type" },
    },
    validators: {
      target: required("A target is required."),
    },
    onSubmit: (v) =>
      onSubmit(
        v.targetType as "change" | "incident" | "problem" | "request",
        v.target.trim(),
        v.linkType as "related-to" | "caused-by" | "fixes" | "duplicate-of",
      ),
  });
  const targetType = form.values.targetType;
  return (
    <Dialog title="Add link" onClose={onClose}>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Select
          label="Target type"
          options={[
            { value: "incident", label: "Incident" },
            { value: "change", label: "Change" },
            { value: "problem", label: "Problem (reference only — problems are Step 4)" },
            { value: "request", label: "Service request" },
          ]}
          {...form.fieldProps("targetType")}
        />
        <TextField
          label={
            targetType === "incident"
              ? "Target incident number"
              : targetType === "change"
                ? "Target change number"
                : targetType === "problem"
                  ? "Problem reference"
                  : "Request id"
          }
          required
          hint={
            targetType === "problem"
              ? "Stored unresolved — problems are Step 4, so this is kept as text and never shown as a real problem record."
              : targetType === "incident"
                ? "e.g. INC-000002."
                : targetType === "change"
                  ? "e.g. CHG-000002."
                  : "The request record id."
          }
          placeholder={
            targetType === "incident"
              ? "INC-000002"
              : targetType === "change"
                ? "CHG-000002"
                : targetType === "problem"
                  ? "PRB-000001"
                  : ""
          }
          {...form.fieldProps("target")}
        />
        <Select
          label="Link type"
          options={[
            { value: "related-to", label: "Related to" },
            { value: "caused-by", label: "Caused by" },
            { value: "fixes", label: "Fixes" },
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

function EditDialog({
  change,
  assignable,
  templates,
  onClose,
  onSaved,
}: {
  change: Change;
  assignable: UserSummary[];
  templates: ChangeTemplate[];
  onClose: () => void;
  onSaved: () => void;
}) {
  const { notify } = useToast();
  const [localError, setLocalError] = useState<string | null>(null);
  const form = useForm<{
    title: string;
    description: string;
    riskLevel: string;
    riskAssessment: string;
    impactAssessment: string;
    implementationPlan: string;
    verificationPlan: string;
    backoutPlan: string;
    backoutNotApplicable: string;
    backoutReason: string;
    ciIds: string;
    noCi: string;
    noCiReason: string;
    scheduledStart: string;
    scheduledEnd: string;
    windowTimezone: string;
    approvalPolicyId: string;
    assigneeId: string;
    assignmentGroup: string;
  }>({
    initialValues: {
      title: change.title,
      description: change.description,
      riskLevel: change.riskLevel,
      riskAssessment: change.riskAssessment,
      impactAssessment: change.impactAssessment,
      implementationPlan: change.implementationPlan,
      verificationPlan: change.verificationPlan,
      backoutPlan: change.backoutPlan ?? "",
      backoutNotApplicable: change.backoutNotApplicable ? "yes" : "no",
      backoutReason: change.backoutNotApplicableReason ?? "",
      ciIds: change.configurationItemIds.join(", "),
      noCi: change.noCi ? "yes" : "no",
      noCiReason: change.noCiReason ?? "",
      scheduledStart: change.scheduledStart ? change.scheduledStart.slice(0, 16) : "",
      scheduledEnd: change.scheduledEnd ? change.scheduledEnd.slice(0, 16) : "",
      windowTimezone: change.windowTimezone ?? "UTC",
      approvalPolicyId: change.approvalPolicyId ?? "",
      assigneeId: change.assigneeId ?? "",
      assignmentGroup: change.assignmentGroup ?? "",
    },
    fields: {
      title: { label: "Title", id: "edit-title" },
      description: { label: "Description", id: "edit-description" },
      riskLevel: { label: "Risk level", id: "edit-risk" },
      riskAssessment: { label: "Risk assessment", id: "edit-risk-assessment" },
      impactAssessment: { label: "Impact assessment", id: "edit-impact-assessment" },
      implementationPlan: { label: "Implementation plan", id: "edit-implementation-plan" },
      verificationPlan: { label: "Verification plan", id: "edit-verification-plan" },
      backoutPlan: { label: "Backout plan", id: "edit-backout-plan" },
      backoutNotApplicable: { label: "Backout not applicable", id: "edit-backout-na" },
      backoutReason: { label: "Backout not-applicable reason", id: "edit-backout-reason" },
      ciIds: { label: "Affected CIs", id: "edit-cis" },
      noCi: { label: "No CI touched", id: "edit-no-ci" },
      noCiReason: { label: "No-CI reason", id: "edit-no-ci-reason" },
      scheduledStart: { label: "Scheduled start", id: "edit-window-start" },
      scheduledEnd: { label: "Scheduled end", id: "edit-window-end" },
      windowTimezone: { label: "Window timezone", id: "edit-window-tz" },
      approvalPolicyId: { label: "Approval policy", id: "edit-policy" },
      assigneeId: { label: "Assignee", id: "edit-assignee" },
      assignmentGroup: { label: "Assignment group", id: "edit-group" },
    },
    validators: {
      title: combineValidators(
        required("A title is required."),
        maxLength(200, "Title must be at most 200 characters."),
      ),
      description: required("A description is required."),
      riskLevel: required("A risk level is required."),
    },
    onSubmit: async (v) => {
      const ciIds = v.ciIds.split(",").map((c) => c.trim()).filter(Boolean);
      if (v.backoutNotApplicable === "yes" && !v.backoutReason.trim()) {
        setLocalError("A backout plan marked not-applicable needs a reason.");
        return;
      }
      if (v.backoutNotApplicable === "no" && !v.backoutPlan.trim()) {
        setLocalError("A backout plan is required unless explicitly not-applicable with a reason.");
        return;
      }
      if (v.noCi === "yes" && !v.noCiReason.trim()) {
        setLocalError("A change that touches no CI needs a reason.");
        return;
      }
      if (v.noCi === "no" && ciIds.length === 0) {
        setLocalError("List at least one affected CI reference, or mark the change as touching no CI with a reason.");
        return;
      }
      if (v.scheduledStart && v.scheduledEnd) {
        const start = new Date(v.scheduledStart);
        const end = new Date(v.scheduledEnd);
        if (!Number.isNaN(start.getTime()) && !Number.isNaN(end.getTime()) && end <= start) {
          setLocalError("The scheduled window end must be after its start.");
          return;
        }
      }
      if (isDesignPreview) {
        notify("success", "Preview only — no backend change was made");
        onSaved();
        return;
      }
      const res = await getApi().updateChange({
        number: change.number,
        version: change.version,
        title: v.title.trim(),
        description: v.description.trim(),
        riskLevel: v.riskLevel as ChangeRiskLevel,
        riskAssessment: v.riskAssessment.trim(),
        impactAssessment: v.impactAssessment.trim(),
        implementationPlan: v.implementationPlan.trim(),
        verificationPlan: v.verificationPlan.trim(),
        backoutPlan:
          v.backoutNotApplicable === "yes" ? null : v.backoutPlan.trim() || null,
        backoutNotApplicable: v.backoutNotApplicable === "yes",
        backoutNotApplicableReason:
          v.backoutNotApplicable === "yes" ? v.backoutReason.trim() : null,
        configurationItemIds: ciIds,
        noCi: v.noCi === "yes",
        noCiReason: v.noCi === "yes" ? v.noCiReason.trim() : null,
        scheduledStart: v.scheduledStart
          ? new Date(v.scheduledStart).toISOString()
          : null,
        scheduledEnd: v.scheduledEnd
          ? new Date(v.scheduledEnd).toISOString()
          : null,
        windowTimezone: v.windowTimezone.trim() || null,
        approvalPolicyId: v.approvalPolicyId.trim() || null,
        assigneeId: v.assigneeId || null,
        assignmentGroup: v.assignmentGroup.trim() || null,
      });
      if (!res.ok) {
        notify("error", res.error.message);
        return;
      }
      notify("success", `Change ${res.data.number} updated.`);
      onSaved();
    },
  });
  const unsaved = useUnsavedChanges(form.dirty);
  const pastDraft = change.lifecycleState !== "draft";
  const template = templates.find((t) => t.id === change.templateId) ?? null;
  return (
    <Dialog title={`Edit ${change.number}`} onClose={() => unsaved.requestLeave(onClose)} size="large">
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        {localError ? (
          <p className="field-error" role="alert">
            {localError}
          </p>
        ) : null}
        {pastDraft ? (
          <p className="form-note" role="note">
            This change is past Draft. Editing a material field (
            {MATERIAL_FIELDS.join(", ")}) voids the approval — the
            approval becomes revalidation-required and the execution gate
            refuses until it is re-approved. The engine enforces this.
          </p>
        ) : null}
        {template ? (
          <p className="form-note" role="note">
            Standard change from template {template.name} v
            {change.templateVersion}. Editing the implementation plan,
            CI set or window away from the template voids the
            pre-approval and routes the instance as Normal.
          </p>
        ) : null}
        <TextField label="Title" required {...form.fieldProps("title")} />
        <Textarea
          label="Description"
          required
          rows={4}
          {...form.fieldProps("description")}
        />
        <Select
          label="Risk level"
          required
          options={CHANGE_RISK_LEVELS.map((r) => ({
            value: r,
            label: r,
          }))}
          {...form.fieldProps("riskLevel")}
        />
        <Textarea label="Risk assessment" rows={3} {...form.fieldProps("riskAssessment")} />
        <Textarea label="Impact assessment" rows={3} {...form.fieldProps("impactAssessment")} />
        <Textarea label="Implementation plan" rows={5} {...form.fieldProps("implementationPlan")} />
        <Textarea label="Verification plan" rows={3} {...form.fieldProps("verificationPlan")} />
        <Textarea label="Backout plan" rows={3} {...form.fieldProps("backoutPlan")} />
        <Select
          label="Backout plan not applicable?"
          options={[
            { value: "no", label: "No — a backout plan is provided above" },
            { value: "yes", label: "Yes — no backout exists (reason required)" },
          ]}
          {...form.fieldProps("backoutNotApplicable")}
        />
        {form.values.backoutNotApplicable === "yes" ? (
          <TextField
            label="Backout not-applicable reason"
            required
            {...form.fieldProps("backoutReason")}
          />
        ) : null}
        <TextField label="Affected CIs" hint="Comma-separated CI references." {...form.fieldProps("ciIds")} />
        <Select
          label="This change touches no CI"
          options={[
            { value: "no", label: "No — it touches the CIs above" },
            { value: "yes", label: "Yes — no CI is touched (reason required)" },
          ]}
          {...form.fieldProps("noCi")}
        />
        {form.values.noCi === "yes" ? (
          <TextField label="No-CI reason" required {...form.fieldProps("noCiReason")} />
        ) : null}
        <TextField label="Scheduled start" type="datetime-local" {...form.fieldProps("scheduledStart")} />
        <TextField label="Scheduled end" type="datetime-local" {...form.fieldProps("scheduledEnd")} />
        <TextField label="Window timezone" {...form.fieldProps("windowTimezone")} />
        <TextField label="Approval policy" {...form.fieldProps("approvalPolicyId")} />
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
 *  disabled until the change number is typed exactly AND a reason
 *  is entered. */
function DeleteDialog({
  change,
  onClose,
  onConfirm,
}: {
  change: Change;
  onClose: () => void;
  onConfirm: (reason: string) => void;
}) {
  const [typed, setTyped] = useState("");
  const [reason, setReason] = useState("");
  const [error, setError] = useState<string | null>(null);
  const canConfirm = typed === change.number && reason.trim() !== "";
  return (
    <Dialog title="Delete change?" onClose={onClose}>
      <p>
        Soft-delete {change.number}? The record is kept with a deletion
        marker and excluded from lists unless deleted records are
        explicitly requested. This cannot be undone from the UI.
      </p>
      <TextField
        id="delete-confirm-text"
        label={`Type “${change.number}” to confirm`}
        hint="This must match exactly, including capitalisation."
        value={typed}
        onChange={(e) => setTyped(e.target.value)}
        autoComplete="off"
      />
      <Textarea
        id="delete-reason"
        label="Reason"
        required
        hint="Why this change is being deleted."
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
              setError("A reason is required to delete a change.");
              return;
            }
            onConfirm(reason.trim());
          }}
        >
          Delete change
        </Button>
      </div>
    </Dialog>
  );
}
