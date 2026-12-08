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
import { setPendingVerifyContext } from "../lib/step17";
import {
  combineValidators,
  maxLength,
  required,
  useForm,
} from "../lib/forms";
import { navigate } from "../lib/router";
import type {
  ApiError,
  Change,
  ChangeActivity,
  ChangeApprovalPolicy,
  ChangeAttachment,
  ChangeConflict,
  ChangeFailureKind,
  ChangeLifecycleState,
  ChangeLinkType,
  ChangeRiskLevel,
  ChangeTemplate,
  UpdateChangeRequest,
  CustomFieldDefinition,
  Role,
  UserSummary,
} from "../../shared/ipc";
import {
  CHANGE_FAILURE_KINDS,
  CHANGE_LINK_TYPES,
  CHANGE_RISK_LEVELS,
  MATERIAL_FIELDS,
  PERM_APPLY_REQUEST,
  PERM_CHANGE_APPROVE,
  PERM_CHANGE_EXECUTE,
  PERM_CHANGE_READ,
  PERM_CHANGE_VERIFY,
  PERM_CHANGE_WRITE,
  PERM_RECORD_DELETE,
  approvalBlockReason,
  buildChangePolicy,
  changeActivityKindLabel,
  changeApprovalLabel,
  changeApproverUsers,
  changeCheckResultLabel,
  changeConflictKindLabel,
  changeExecutionLabel,
  changeFailureKindLabel,
  changeLifecycleLabel,
  changeLinkTypeLabel,
  changeOriginLabel,
  changePolicyTypeLabel,
  changeRiskLabel,
  changeStepStateLabel,
  changeTypeLabel,
  changeVerificationLabel,
  executionBlockReason,
  executionGateChecklist,
  formatBytes,
  formatDateTime,
  isChangeDecider,
  parseIds,
  policyStepDeciders,
  recordExecutionBlockReason,
  rollbackBlockReason,
  rollbackLabel,
  verificationBlockReason,
} from "../lib/itsm";
import { CustomFieldRow } from "./IncidentDetail";
import {
  ChangesSecondary,
  ChangesStaleBanner,
  ChangesWorkspace,
  safeChangeError,
  useChangesLoad,
} from "./ChangesWorkspace";

function riskTone(r: string | null): "danger" | "warning" | "info" | "muted" {
  if (r === "critical") return "danger";
  if (r === "high") return "warning";
  if (r === "medium") return "info";
  if (r === "low" || r === null) return "muted";
  return "warning"; // unknown risk never looks low/benign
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
      return "warning"; // unknown state never looks benign
  }
}

function approvalTone(s: string): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (s) {
    case "pending":
    case "revalidation-required":
    case "retrospective-pending":
      return "warning";
    case "approved":
      return "ok";
    case "rejected":
    case "expired":
    case "revoked":
      return "danger";
    default:
      return "warning"; // unknown approval never looks benign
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
    case "approval-decision":
    case "approval-requested":
    case "approval-revoked":
    case "approval-delegated":
      return "ok";
    case "execution-started":
    case "verification":
      return "info";
    case "cancelled":
    case "revalidation-required":
      return "danger";
    default:
      return "muted";
  }
}

/** One step title per line of a steps textarea. */
function parseUsernames(text: string): string[] {
  return text
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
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
  const [attachments, setAttachments] = useState<ChangeAttachment[]>([]);
  /** Incident link targets are stored as UUIDs; resolved here to
   *  INC numbers for display (via itsm.incident.get). Missing entries
   *  fall back to the raw id. */
  const [incidentNumbers, setIncidentNumbers] = useState<Record<string, string>>({});
  const [definitions, setDefinitions] = useState<CustomFieldDefinition[]>([]);
  const [users, setUsers] = useState<UserSummary[]>([]);
  const [roles, setRoles] = useState<Role[]>([]);
  const [templates, setTemplates] = useState<ChangeTemplate[]>([]);
  const [conflicts, setConflicts] = useState<ChangeConflict[] | null>(null);
  const [conflictsCheckedAt, setConflictsCheckedAt] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [unavailable, setUnavailable] = useState<string[]>([]);
  const loadGuard = useChangesLoad();
  const [action, setAction] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [busy, setBusy] = useState(false);

  const username = getCurrentSession()?.username ?? "";
  const canRead = isDesignPreview || hasPermission(PERM_CHANGE_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_CHANGE_WRITE);
  const canApprove = isDesignPreview || hasPermission(PERM_CHANGE_APPROVE);
  const canExecute = isDesignPreview || hasPermission(PERM_CHANGE_EXECUTE);
  const canApply = isDesignPreview || hasPermission(PERM_APPLY_REQUEST);
  const canVerify = isDesignPreview || hasPermission(PERM_CHANGE_VERIFY);
  const canDelete = isDesignPreview || hasPermission(PERM_RECORD_DELETE);

  const approvers = useMemo(
    () => changeApproverUsers(users, roles),
    [users, roles],
  );

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const api = getApi();
    const res = await api.getChange(number);
    if (!res.ok) {
      // Failed refresh keeps the last-good change labelled stale;
      // first-load failure is unavailable, never empty.
      if (!loadGuard.fail(ticket)) setError(res.error);
      setLoading(false);
      return;
    }
    if (!loadGuard.succeed(ticket)) return;
    setError(null);
    setChange(res.data);
    const [actRes, defRes, usersRes, rolesRes, templatesRes, attRes] = await Promise.all([
      api.listChangeActivities(number),
      api.listCustomFieldDefinitions(true),
      api.listUsers(),
      api.listRoles(),
      api.listChangeTemplates(),
      api.listChangeAttachments(number),
    ]);
    if (actRes.ok) setActivities(actRes.data);
    if (attRes.ok) setAttachments(attRes.data);
    if (defRes.ok) setDefinitions(defRes.data.filter((d) => d.recordType === "change"));
    if (usersRes.ok) setUsers(usersRes.data);
    if (rolesRes.ok) setRoles(rolesRes.data);
    if (templatesRes.ok) setTemplates(templatesRes.data.templates);
    // Failed secondary sources are named unavailable, never
    // silently presented as empty sections.
    setUnavailable(
      [
        !actRes.ok && "activity timeline",
        !attRes.ok && "attachments",
        !defRes.ok && "custom fields",
        !usersRes.ok && "users",
        !rolesRes.ok && "roles",
        !templatesRes.ok && "templates",
      ].filter((x): x is string => Boolean(x)),
    );
    // Resolve incident link targets (stored UUIDs) to INC numbers.
    // A failed lookup (e.g. no itsm.incident:read) falls back to the
    // raw id — the stored value is never changed.
    const incidentLinks = res.data.links.filter((l) => l.targetType === "incident");
    if (incidentLinks.length > 0) {
      const resolved: Record<string, string> = {};
      await Promise.all(
        incidentLinks.map(async (l) => {
          const r = await api.getIncident(l.targetId);
          if (r.ok) resolved[l.targetId] = r.data.number;
        }),
      );
      setIncidentNumbers(resolved);
    }
    setLoading(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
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
        notify("error", safeChangeError(res.error));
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
      <ChangesWorkspace view="detail">
        <PageHeader drawingNo={number} title={`Change ${number}`} description="Change detail." />
        <ErrorState
          title="You don't have permission to view changes"
          description="Your account does not have the itsm.change:read permission."
          details="Missing permission: itsm.change:read"
        />
      </ChangesWorkspace>
    );
  }

  if ((loading && !change) || (!change && error)) {
    return (
      <ChangesWorkspace view="detail">
        <PageHeader drawingNo={number} title={`Change ${number}`} description="Loading change detail…" />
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
            details={safeChangeError(error)}
            onRetry={() => void load()}
          />
        ) : (
          <ErrorState
            title="Could not load change"
            description={`Change ${number} could not be loaded.`}
            onRetry={() => void load()}
          />
        )}
      </ChangesWorkspace>
    );
  }
  if (!change) return null;

  const ch = change;
  const state = ch.lifecycleState;
  const isTerminal = state === "closed" || state === "cancelled" || state === "rejected";
  const isExternalOwned = ch.ownership !== "molecule";
  const approveBlock = approvalBlockReason(ch, username, canApprove);
  const executeBlock = executionBlockReason(ch, username, canExecute, canApply);
  const verifyBlock = verificationBlockReason(ch, username, canVerify);
  const recordBlock = recordExecutionBlockReason(ch, username, canExecute);
  const rollbackBlock = rollbackBlockReason(ch, username, canExecute);
  const canRollback = rollbackBlock === null;
  const gateItems = executionGateChecklist(ch);
  const precheckChecks = ch.checks.filter((c) => c.kind === "precheck");
  const verificationChecks = ch.checks.filter((c) => c.kind === "verification");
  const canEdit =
    !isTerminal &&
    (state === "draft" ||
      state === "pending-approval" ||
      state === "approved" ||
      state === "scheduled");

  const doTransition = (to: ChangeLifecycleState, reason?: string) =>
    runMutation(`Change ${ch.number} moved to ${changeLifecycleLabel(to)}.`, () =>
      getApi().transitionChange({
        number: ch.number,
        version: ch.version,
        toState: to,
        reason,
      }),
    );

  return (
    <ChangesWorkspace view="detail">
      <PageHeader drawingNo={number}
        title={`${ch.number} — ${ch.title}`}
        description={`${changeTypeLabel(ch.changeType)} · ${changeLifecycleLabel(state)} · Risk ${changeRiskLabel(ch.riskLevel)} · ${changeOriginLabel(ch.origin)}`}
        actions={
          <>
            <Button onClick={() => { setPendingVerifyContext({ mode: "change-linked", changeId: ch.id, ciId: ch.configurationItemIds[0] }); navigate("/app/checks"); }}>
              Verify device (change-linked)
            </Button>
            <Button onClick={() => navigate("/app/changes")}>
              Back to changes
            </Button>
          </>
        }
      />
      <ChangesStaleBanner staleSince={loadGuard.staleSince} />
      {unavailable.length > 0 ? (
        <p className="form-note" role="alert">
          Unavailable from the engine: {unavailable.join(", ")}. Those
          sections are not empty — they could not be loaded.
        </p>
      ) : null}
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      {isExternalOwned ? (
        <p className="field-error" role="alert">
          This change is owned by external system &lsquo;{ch.originSystem}&rsquo;
          (instance &lsquo;{ch.originInstance}&rsquo;) and is a read-only
          mirror — Molecule edits are disabled until ownership is declared.
        </p>
      ) : null}
      {ch.policyViolation ? (
        <p className="field-error" role="alert">
          Policy violation recorded: {ch.policyViolation.kind} (
          {ch.policyViolation.reasonCode}) — executed without approval and
          without a covering retrospective policy, recorded{" "}
          {formatDateTime(ch.policyViolation.recordedAt)} by{" "}
          {ch.policyViolation.recordedBy}. This is never presented as an
          approved execution.
        </p>
      ) : null}
      {ch.deviationFromTemplate ? (
        <p className="field-error" role="alert">
          Deviation from the standard template: {ch.deviationFromTemplate}.
          The template pre-approval is void and this instance routes as a
          Normal change.
        </p>
      ) : null}
      {ch.approvalState === "revalidation-required" && ch.approval?.revalidationReason ? (
        <p className="field-error" role="alert">
          Revalidation required: {ch.approval.revalidationReason}. Request
          a fresh approval before scheduling or executing.
        </p>
      ) : null}

      {/* Four states, shown separately — never collapsed into one "status". */}
      <p style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
        <Badge tone={lifecycleTone(state)}>Lifecycle: {changeLifecycleLabel(state)}</Badge>
        <Badge tone={approvalTone(ch.approvalState)}>Approval: {changeApprovalLabel(ch.approvalState)}</Badge>
        <Badge tone={ch.executionState === "executed" || ch.executionState === "precheck-passed" ? "ok" : ch.executionState === "failed" || ch.executionState === "precheck-failed" ? "danger" : "muted"}>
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
            itsm.change:approve, execution needs itsm.change:execute
            (plus aaa.apply:request), verification needs
            itsm.change:verify.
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
              <Button
                disabled={
                  !canApprove ||
                  busy ||
                  !isChangeDecider(ch, username)
                }
                title={
                  !canApprove
                    ? "Requires the itsm.change:approve permission."
                    : !isChangeDecider(ch, username)
                      ? "Only a decider of the current approval step may delegate."
                      : undefined
                }
                onClick={() => setAction("delegate")}
              >
                Delegate decision…
              </Button>
            </>
          ) : null}
          {state === "approved" || state === "scheduled" ? (
            <>
              {state === "approved" && !ch.unscheduled ? (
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
            <Button
              variant="primary"
              disabled={recordBlock !== null || busy}
              title={recordBlock ?? undefined}
              onClick={() => setAction("record-execution")}
            >
              Record execution…
            </Button>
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
                Rework (return to execution)…
              </Button>
            </>
          ) : null}
          {state === "verified" ? (
            <Button
              variant="primary"
              disabled={!canWrite || busy}
              title={!canWrite ? "Requires the itsm.change:write permission." : undefined}
              onClick={() => setAction("close")}
            >
              Close…
            </Button>
          ) : null}
          {state === "failed" ? (
            <Button
              disabled={!canWrite || busy}
              title={!canWrite ? "Requires the itsm.change:write permission." : undefined}
              onClick={() => setAction("replan")}
            >
              Re-plan (return to draft)…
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
          {canEdit ? (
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
          offered. Approval, execution and verification are separate
          operations with separate permissions — the engine is the
          authority and a refused action surfaces the engine&apos;s error
          honestly. Separation of duties: the requester cannot approve
          (R1); an approver cannot execute a high-risk change (R2); the
          executor cannot verify (R3). Execution also needs
          aaa.apply:request alongside itsm.change:execute.
        </p>
      </Card>

      <div className="card-grid" style={{ marginTop: 20 }}>
        <Card title="Approval">
          {ch.approval ? (
            <dl className="kv-list">
              <dt>Instance</dt>
              <dd className="mono">{ch.approval.id}</dd>
              <dt>Policy type</dt>
              <dd>{changePolicyTypeLabel(ch.approval.policyType)}</dd>
              <dt>Policy</dt>
              <dd>
                {ch.approval.policyType === "sequential"
                  ? `Steps: ${ch.approval.policy.steps?.map((s) => s.join(", ")).join(" → ") ?? "—"}`
                  : ch.approval.policy.deciders?.join(", ") ?? "—"}
                {ch.approval.policy.expiryMinutes
                  ? ` · expires after ${ch.approval.policy.expiryMinutes} min`
                  : ""}
                {ch.approval.policy.allowsRetrospective
                  ? " · allows retrospective execution"
                  : ""}
              </dd>
              <dt>Instance state</dt>
              <dd>
                {ch.approval.state}
                {ch.approval.state === "approved" ? " — approved" : ""}
                {ch.approval.state === "rejected" ? " — rejected" : ""}
              </dd>
              <dt>Current step</dt>
              <dd>
                {ch.approval.policyType === "sequential"
                  ? `Step ${ch.approval.currentStep + 1} of ${policyStepDeciders(ch.approval.policy, ch.approval.currentStep).length > 0 ? (ch.approval.policy.steps?.length ?? 1) : 1}`
                  : "Single step"}
              </dd>
              <dt>Requested by</dt>
              <dd>
                {ch.approval.requestedBy} ·{" "}
                {formatDateTime(ch.approval.requestedAt)}
              </dd>
              <dt>Expires</dt>
              <dd>{formatDateTime(ch.approval.expiresAt)}</dd>
              <dt>Deciders (current step)</dt>
              <dd>
                {ch.approval.deciders.length > 0
                  ? ch.approval.deciders.join(", ")
                  : "None recorded"}
              </dd>
              <dt>Decisions</dt>
              <dd>
                {ch.approval.decisions.length === 0 ? (
                  "No decisions recorded yet."
                ) : (
                  <ul style={{ margin: 0, paddingLeft: 18 }}>
                    {ch.approval.decisions.map((d) => (
                      <li key={d.id}>
                        {d.decider} — {d.decision} (step {d.stepIndex + 1}) ·{" "}
                        {formatDateTime(d.decidedAt)}
                        {d.delegatedFrom ? ` (delegated from ${d.delegatedFrom})` : ""}
                        <br />
                        <span className="form-note">{d.reason}</span>
                      </li>
                    ))}
                  </ul>
                )}
              </dd>
              {ch.approval.preApprovedTemplate ? (
                <>
                  <dt>Pre-approval provenance</dt>
                  <dd>
                    Template {ch.approval.templateId ?? "—"} v
                    {ch.approval.templateVersion ?? "?"} — approved once at
                    the template level, not per instance.
                  </dd>
                </>
              ) : null}
              {ch.approval.decidedBy ? (
                <>
                  <dt>Decided</dt>
                  <dd>
                    by {ch.approval.decidedBy} ·{" "}
                    {formatDateTime(ch.approval.decidedAt)}
                  </dd>
                </>
              ) : null}
              {ch.approval.delegations.length > 0 ? (
                <>
                  <dt>Delegations</dt>
                  <dd>
                    <ul style={{ margin: 0, paddingLeft: 18 }}>
                      {ch.approval.delegations.map((g, i) => (
                        <li key={i}>
                          {g.from} → {g.to} · {formatDateTime(g.at)}
                        </li>
                      ))}
                    </ul>
                  </dd>
                </>
              ) : null}
              {ch.approval.revokedBy ? (
                <>
                  <dt>Revoked</dt>
                  <dd>
                    by {ch.approval.revokedBy}
                    {ch.approval.revokedReason
                      ? ` — ${ch.approval.revokedReason}`
                      : ""}
                  </dd>
                </>
              ) : null}
              {ch.approval.revalidationReason ? (
                <>
                  <dt>Revalidation reason</dt>
                  <dd>{ch.approval.revalidationReason}</dd>
                </>
              ) : null}
            </dl>
          ) : (
            <p className="form-note">
              No approval has been requested for this change. Approval
              state is {changeApprovalLabel(ch.approvalState)}.
              {ch.changeType === "emergency" ? (
                <>
                  {" "}Emergency changes execute after approval by
                  default; retrospective execution is only available
                  where the stored policy explicitly allows it
                  (allowsRetrospective).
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
            <dt>Dry-run</dt>
            <dd>
              {ch.dryRunResult
                ? ch.dryRunResult.notSupported
                  ? `Not supported — ${ch.dryRunResult.reason ?? "no reason recorded"} · ${formatDateTime(ch.dryRunResult.runAt)} by ${ch.dryRunResult.runBy}`
                  : ch.dryRunResult.passed
                    ? `Passed · ${formatDateTime(ch.dryRunResult.runAt)} by ${ch.dryRunResult.runBy}`
                    : `FAILED · ${formatDateTime(ch.dryRunResult.runAt)} by ${ch.dryRunResult.runBy} — execution is blocked until it passes`
                : "No dry-run recorded yet"}
            </dd>
            <dt>Backup</dt>
            <dd>{ch.backupRef ?? "No backup recorded yet"}</dd>
            <dt>Rollback</dt>
            <dd>
              {rollbackLabel(ch.rollbackState)}
              {ch.rollbackState === "not-supported"
                ? " — no rollback exists for this change; the backout plan declared none and the approval accepted that, so no Roll back button is shown."
                : ""}
            </dd>
          </dl>
          <p className="form-note">Execution gate (checked by the engine at execute time):</p>
          <dl className="kv-list">
            {gateItems.map((item) => (
              <span key={item.key} style={{ display: "contents" }}>
                <dt>{item.label}</dt>
                <dd>
                  <Badge tone={item.ok ? "ok" : "danger"}>{item.ok ? "Ready" : "Not ready"}</Badge>{" "}
                  {item.detail}
                </dd>
              </span>
            ))}
          </dl>
          {ch.steps.length > 0 ? (
            <>
              <p className="form-note">Implementation steps:</p>
              <ol style={{ margin: "0 0 12px", paddingLeft: 20 }}>
                {ch.steps.map((s) => (
                  <li key={s.id} style={{ marginBottom: 8 }}>
                    <strong>{s.title}</strong> — {changeStepStateLabel(s.state)}
                    {s.ciId ? ` · CI ${s.ciId}` : ""}
                    {s.lockoutRisk ? " · lockout risk" : ""}
                    <br />
                    <span className="form-note">
                      {s.action ? `Action: ${s.action}. ` : ""}
                      {s.expectedOutcome ? `Expected: ${s.expectedOutcome}. ` : ""}
                      Dry-run {s.dryRunSupported ? "supported" : "not supported"} · backup{" "}
                      {s.backupSupported ? "supported" : "not supported"}
                      {s.detail ? ` · ${s.detail}` : ""}
                    </span>
                  </li>
                ))}
              </ol>
            </>
          ) : (
            <p className="form-note">No implementation steps recorded — only the implementation plan text.</p>
          )}
          {precheckChecks.length > 0 ? (
            <>
              <p className="form-note">Precheck checks:</p>
              <ul style={{ margin: "0 0 12px", paddingLeft: 18 }}>
                {precheckChecks.map((c) => (
                  <li key={c.id}>
                    {c.name} — {changeCheckResultLabel(c.result)}
                    {c.required ? "" : " (optional)"}
                    {c.evidence ? (
                      <>
                        <br />
                        <span className="form-note">{c.evidence}</span>
                      </>
                    ) : null}
                    {c.checkedBy ? (
                      <>
                        <br />
                        <span className="form-note">
                          by {c.checkedBy} · {formatDateTime(c.checkedAt)}
                        </span>
                      </>
                    ) : null}
                  </li>
                ))}
              </ul>
            </>
          ) : null}
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <Button
              disabled={
                !canExecute ||
                busy ||
                (state !== "approved" && state !== "scheduled")
              }
              title={
                !canExecute
                  ? "Requires the itsm.change:execute permission."
                  : state !== "approved" && state !== "scheduled"
                    ? "Precheck can only start from approved/scheduled."
                    : undefined
              }
              onClick={() => setAction("start-precheck")}
            >
              Start precheck…
            </Button>
            <Button
              disabled={
                !canExecute || busy || ch.executionState !== "precheck-in-progress"
              }
              title={
                !canExecute
                  ? "Requires the itsm.change:execute permission."
                  : ch.executionState !== "precheck-in-progress"
                    ? "No precheck is in progress — start one first."
                    : undefined
              }
              onClick={() => setAction("complete-precheck")}
            >
              Complete precheck…
            </Button>
            <Button
              disabled={
                !canExecute ||
                busy ||
                (state !== "draft" && state !== "approved" && state !== "scheduled")
              }
              title={
                !canExecute
                  ? "Requires the itsm.change:execute permission."
                  : state !== "draft" && state !== "approved" && state !== "scheduled"
                    ? "Dry-run can only run from draft/approved/scheduled."
                    : undefined
              }
              onClick={() => setAction("dry-run")}
            >
              Dry-run…
            </Button>
            <Button
              disabled={!canExecute || busy || isTerminal}
              title={
                !canExecute
                  ? "Requires the itsm.change:execute permission."
                  : isTerminal
                    ? "The change is terminal."
                    : undefined
              }
              onClick={() => setAction("record-backup")}
            >
              Record backup…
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
            holds itsm.change:execute plus aaa.apply:request and is not
            the approver of a high-risk change. A refused execution is
            not a failed execution — the change stays{" "}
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
              {ch.executionLog.map((e) => (
                <li key={e.id} style={{ marginBottom: 8 }}>
                  <strong>
                    {e.stepPosition !== null && e.stepPosition !== undefined
                      ? `Step ${e.stepPosition}: `
                      : ""}
                    {e.stepTitle ?? "Execution"}
                  </strong>{" "}
                  — {e.outcome} · {e.actor} ·{" "}
                  {formatDateTime(e.startedAt)}
                  {e.finishedAt ? ` → ${formatDateTime(e.finishedAt)}` : ""}
                  {e.failureKind ? ` · failure: ${changeFailureKindLabel(e.failureKind as ChangeFailureKind)}` : ""}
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
          </dl>
          {verificationChecks.length > 0 ? (
            <ul style={{ margin: "0 0 12px", paddingLeft: 18 }}>
              {verificationChecks.map((c) => (
                <li key={c.id}>
                  {c.name} — {changeCheckResultLabel(c.result)}
                  {c.evidence ? (
                    <>
                      <br />
                      <span className="form-note">{c.evidence}</span>
                    </>
                  ) : null}
                  {c.checkedBy ? (
                    <>
                      <br />
                      <span className="form-note">
                        by {c.checkedBy} · {formatDateTime(c.checkedAt)}
                      </span>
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
            a failed verification returns the change to in-execution
            with verification-failed — it is never closed anyway.
          </p>
        </Card>

        <Card title="Schedule & conflicts">
          <dl className="kv-list">
            <dt>Scheduled window</dt>
            <dd>
              {ch.scheduledStart
                ? `${formatDateTime(ch.scheduledStart)} → ${formatDateTime(ch.scheduledEnd)}`
                : ch.unscheduled
                  ? "Unscheduled (standard on-demand)"
                  : "Unscheduled"}
            </dd>
            <dt>Window timezone</dt>
            <dd>{ch.windowTimezone ?? "—"}</dd>
            <dt>Last conflict check</dt>
            <dd>{formatDateTime(conflictsCheckedAt ?? ch.conflictCheckedAt)}</dd>
          </dl>
          {conflicts === null ? (
            <p className="form-note">
              No conflict check has run in this session. Conflicts are
              records, not transient warnings: an overlap in time that
              shares a CI, an overlap with a maintenance window, a
              freeze/blackout overlap, or an approval expiring before
              the window starts.
            </p>
          ) : conflicts.length === 0 ? (
            <p className="form-note">
              No conflicts reported by the last check.
            </p>
          ) : (
            <ul style={{ margin: "0 0 12px", paddingLeft: 18 }}>
              {conflicts.map((c) => (
                <li key={c.id}>
                  <Badge tone={c.state === "open" ? "danger" : "muted"}>
                    {changeConflictKindLabel(c.kind)}
                  </Badge>{" "}
                  {c.otherType === "change" && c.otherNumber ? (
                    <>
                      overlaps{" "}
                      <button
                        type="button"
                        className="link-button mono"
                        onClick={() => navigate(`/app/changes/${c.otherNumber}`)}
                      >
                        {c.otherNumber}
                      </button>{" "}
                    </>
                  ) : c.otherNumber ? (
                    <>with {c.otherNumber} · </>
                  ) : null}
                  {formatDateTime(c.overlapStart)} →{" "}
                  {formatDateTime(c.overlapEnd)} · {c.state}
                  {c.sharedCiIds.length > 0 ? (
                    <>
                      <br />
                      <span className="form-note">
                        Shared CIs: {c.sharedCiIds.join(", ")}
                      </span>
                    </>
                  ) : null}
                </li>
              ))}
            </ul>
          )}
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <Button
              disabled={!canRead || busy || (!ch.scheduledStart && !ch.scheduledEnd)}
              title={
                !canRead
                  ? "Requires the itsm.change:read permission."
                  : !ch.scheduledStart
                    ? "Set a scheduled window first."
                    : undefined
              }
              onClick={() => setAction("check-conflicts")}
            >
              Check conflicts…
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
            <dt>Unscheduled</dt>
            <dd>{ch.unscheduled ? "Yes — standard on-demand" : "No"}</dd>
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
            <dd>
              {ch.approvalPolicy && ch.approvalPolicy.type
                ? `${changePolicyTypeLabel(ch.approvalPolicy.type)}${ch.approvalPolicy.type === "sequential" ? `: ${(ch.approvalPolicy.steps ?? []).map((s) => s.join(", ")).join(" → ")}` : `: ${(ch.approvalPolicy.deciders ?? []).join(", ")}`}${ch.approvalPolicy.expiryMinutes ? ` · ${ch.approvalPolicy.expiryMinutes} min expiry` : ""}${ch.approvalPolicy.allowsRetrospective ? " · allows retrospective" : ""}`
                : "None stored"}
            </dd>
            <dt>Requester</dt>
            <dd>{ch.requesterId}</dd>
            <dt>Deviation from template</dt>
            <dd>{ch.deviationFromTemplate ?? "None"}</dd>
            <dt>Failure kind</dt>
            <dd>{ch.failureKind ? changeFailureKindLabel(ch.failureKind as ChangeFailureKind) : "—"}</dd>
            <dt>Failure note</dt>
            <dd>{ch.failureNote ?? "—"}</dd>
            <dt>Closure reason</dt>
            <dd>{ch.closedReason ?? "—"}</dd>
            <dt>Closure notes</dt>
            <dd>{ch.closureNotes ?? "—"}</dd>
            <dt>Cancelled reason</dt>
            <dd>{ch.cancelledReason ?? "—"}</dd>
            <dt>Ownership</dt>
            <dd>
              {ch.ownership} · {ch.originSystem} / {ch.originInstance}
            </dd>
            <dt>Created</dt>
            <dd>{formatDateTime(ch.createdAt)} by {ch.createdBy}</dd>
            <dt>Updated</dt>
            <dd>{formatDateTime(ch.updatedAt)} by {ch.updatedBy}</dd>
          </dl>
        </Card>

        <Card title="Linked records">
          {ch.links.length === 0 ? (
            <p className="form-note">
              No linked records. Links to incidents, problems (as stored
              references) and requests appear here. The link created by
              createFromIncident (fixed-by-change) is provenance and
              cannot be removed.
            </p>
          ) : (
            <ul style={{ margin: 0, paddingLeft: 18 }}>
              {ch.links.map((l) => (
                <li key={l.id}>
                  {l.targetType === "incident" ? (
                    <button
                      type="button"
                      className="link-button mono"
                      onClick={() => navigate(`/app/incidents/${incidentNumbers[l.targetId] ?? l.targetId}`)}
                    >
                      {incidentNumbers[l.targetId] ?? l.targetId}
                    </button>
                  ) : (
                    <span className="mono">{l.targetId}</span>
                  )}{" "}
                  ({changeLinkTypeLabel(l.linkType)} · {l.targetType}
                  {l.targetType === "problem" || l.targetType === "request"
                    ? " — stored unresolved"
                    : ""}
                  )
                  · by {l.createdBy} · {formatDateTime(l.createdAt)}{" "}
                  <Button
                    variant="ghost"
                    disabled={
                      !canWrite ||
                      busy ||
                      (l.linkType === "fixed-by-change" && ch.origin === "incident")
                    }
                    title={
                      !canWrite
                        ? "Requires the itsm.change:write permission."
                        : l.linkType === "fixed-by-change" && ch.origin === "incident"
                          ? "The incident link created by createFromIncident is provenance and cannot be removed."
                          : undefined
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

        <ChangesSecondary title="Attachments (references only)">
        <Card title="Attachments (references only)">
          <p className="form-note">
            Attachments are remote references only — no file is ever
            uploaded to Molecule.
          </p>
          <AttachmentList attachments={attachments} />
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

        </ChangesSecondary>
        <ChangesSecondary title="Custom fields">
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
        </ChangesSecondary>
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
                      {changeActivityKindLabel(a.kind)}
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
          approvers={approvers}
          onClose={() => setAction(null)}
          onSubmit={(policy) =>
            runMutation(`Approval requested for ${ch.number}.`, () =>
              getApi().requestChangeApproval({
                number: ch.number,
                version: ch.version,
                policy,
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
                  approvalId: ch.approval?.id,
                  decision: action === "decide-approve" ? "approve" : "reject",
                  reason,
                  expectedVersion: ch.approval?.version ?? 0,
                }),
            )
          }
        />
      ) : null}
      {action === "delegate" ? (
        <DelegateDialog
          change={ch}
          approvers={approvers}
          onClose={() => setAction(null)}
          onSubmit={(delegateTo) =>
            runMutation(`Approval decision delegated to ${delegateTo}.`, () =>
              getApi().decideChangeApproval({
                number: ch.number,
                approvalId: ch.approval?.id,
                delegateTo,
                expectedVersion: ch.approval?.version ?? 0,
              }),
            )
          }
        />
      ) : null}
      {action === "revoke-approval" ? (
        <RevokeApprovalDialog
          change={ch}
          onClose={() => setAction(null)}
          onSubmit={(reason, returnTo) =>
            runMutation(`Approval revoked on ${ch.number}.`, () =>
              getApi().revokeChangeApproval({
                number: ch.number,
                approvalId: ch.approval?.id,
                expectedVersion: ch.approval?.version ?? 0,
                reason,
                returnTo,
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
          onChecked={(found, checkedAt) => {
            setConflicts(found);
            setConflictsCheckedAt(checkedAt);
          }}
        />
      ) : null}
      {action === "start-precheck" ? (
        <StartPrecheckDialog
          change={ch}
          onClose={() => setAction(null)}
          onSubmit={(checks) =>
            runMutation("Precheck started.", () =>
              getApi().startChangePrecheck({
                number: ch.number,
                checks,
              }),
            )
          }
        />
      ) : null}
      {action === "complete-precheck" ? (
        <CompletePrecheckDialog
          change={ch}
          onClose={() => setAction(null)}
          onSubmit={(results) =>
            runMutation(`Precheck recorded for ${ch.number}.`, () =>
              getApi().completeChangePrecheck({
                number: ch.number,
                results,
              }),
            )
          }
        />
      ) : null}
      {action === "dry-run" ? (
        <DryRunDialog
          change={ch}
          onClose={() => setAction(null)}
          onSubmit={(passed, notSupported, reason, diff) =>
            runMutation("Dry-run recorded.", () =>
              getApi().dryRunChange({
                number: ch.number,
                passed,
                notSupported,
                reason: reason || undefined,
                diff: diff || undefined,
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
          onSubmit={(retrospectiveReason) =>
            runMutation(`Execution started for ${ch.number}.`, () =>
              getApi().executeChange({
                number: ch.number,
                retrospectiveReason: retrospectiveReason || undefined,
              }),
            )
          }
        />
      ) : null}
      {action === "record-execution" ? (
        <RecordExecutionDialog
          change={ch}
          onClose={() => setAction(null)}
          onSubmit={(steps) =>
            runMutation("Execution recorded.", () =>
              getApi().recordChangeExecution({
                number: ch.number,
                steps,
              }),
            )
          }
        />
      ) : null}
      {action === "rollback" ? (
        <RollbackDialog
          change={ch}
          onClose={() => setAction(null)}
          onSubmit={(reason, outcome) =>
            runMutation(`Rollback ${outcome} for ${ch.number}.`, () =>
              getApi().rollbackChange({
                number: ch.number,
                reason,
                outcome,
              }),
            )
          }
        />
      ) : null}
      {action === "verify" ? (
        <VerifyDialog
          change={ch}
          onClose={() => setAction(null)}
          onSubmit={(checks) =>
            runMutation(`Verification recorded for ${ch.number}.`, () =>
              getApi().verifyChange({
                number: ch.number,
                checks,
              }),
            )
          }
        />
      ) : null}
      {action === "rework" ? (
        <ReasonDialog
          title="Return to execution"
          description={`Return ${ch.number} to execution for rework? The verification failure is recorded; rework continues from the executed state. If the rework changes material fields (${MATERIAL_FIELDS.join(", ")}), re-approval is required — the engine enforces it.`}
          confirmLabel="Return to execution"
          onClose={() => setAction(null)}
          onSubmit={(reason) => void doTransition("in-execution", reason)}
        />
      ) : null}
      {action === "replan" ? (
        <ReasonDialog
          title="Re-plan failed change"
          description={`Return ${ch.number} to draft as a new planning round? The failed execution stays in the record; the change needs a fresh approval (the approval state resets).`}
          confirmLabel="Re-plan change"
          onClose={() => setAction(null)}
          onSubmit={(reason) => void doTransition("draft", reason)}
        />
      ) : null}
      {action === "close" ? (
        <CloseDialog
          change={ch}
          onClose={() => setAction(null)}
          onSubmit={(reason, closureNotes) =>
            runMutation(`Change ${ch.number} closed.`, () =>
              getApi().closeChange({
                number: ch.number,
                version: ch.version,
                reason,
                closureNotes: closureNotes || undefined,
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
                targetId: target,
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
          approvers={approvers}
          templates={templates}
          onClose={() => setAction(null)}
          onSubmit={(patch) =>
            runMutation(`Change ${ch.number} updated.`, () =>
              getApi().updateChange({
                number: ch.number,
                version: ch.version,
                ...patch,
              }),
            )
          }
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
                .deleteChange({ number: ch.number, version: ch.version, reason })
                .then((res) => {
                  if (res.ok) navigate("/app/changes");
                  return res;
                }),
            );
          }}
        />
      ) : null}
    </ChangesWorkspace>
  );
}

/** Attachment references as listed by `itsm.change.listAttachments`
 *  (metadata only — file name, size, hash, external reference). */
function AttachmentList({ attachments }: { attachments: ChangeAttachment[] }) {
  if (attachments.length === 0) {
    return (
      <p className="form-note">
        No attachment references recorded for this change yet.
      </p>
    );
  }
  return (
    <ul style={{ margin: 0, paddingLeft: 18 }}>
      {attachments.map((a) => (
        <li key={a.id}>
          <span className="mono">{a.fileName}</span> ·{" "}
          {formatBytes(a.sizeBytes)}
          {a.contentHash
            ? ` · sha256 ${a.contentHash.slice(0, 12)}…`
            : ""}
          <br />
          <span className="form-note">
            {a.externalRef} · by {a.uploadedBy} ·{" "}
            {formatDateTime(a.uploadedAt)}
          </span>
        </li>
      ))}
    </ul>
  );
}

/* ---------- Per-action dialogs ---------- */

/** Shared validation for the inline approval-policy fields used by
 *  the request-approval and edit dialogs. Returns an error string,
 *  or null when the fields are valid. */
function validatePolicyFields(
  policyType: string,
  decidersText: string,
  stepsText: string,
  expiryText: string,
  approvers: UserSummary[],
): string | null {
  if (policyType === "none") return null;
  if (policyType === "sequential") {
    const steps = stepsText
      .split("\n")
      .map((line) => parseUsernames(line))
      .filter((d) => d.length > 0);
    if (steps.length === 0 || steps.length > 10)
      return "A sequential policy needs 1–10 steps, each with at least one decider.";
  } else if (policyType === "single" || policyType === "parallel") {
    const deciders = parseUsernames(decidersText);
    if (deciders.length === 0 || deciders.length > 50)
      return "A single or parallel policy needs 1–50 deciders.";
  } else {
    return "Unknown policy type.";
  }
  const expiry = Number(expiryText);
  if (expiryText.trim() !== "" && (!Number.isInteger(expiry) || expiry < 1 || expiry > 43200))
    return "Approval expiry must be a whole number of minutes between 1 and 43200.";
  const named =
    policyType === "sequential"
      ? stepsText.split("\n").flatMap((line) => parseUsernames(line))
      : parseUsernames(decidersText);
  const unknown = named.filter((d) => !approvers.some((u) => u.username === d));
  if (unknown.length > 0)
    return `Deciders must be active users holding itsm.change:approve — unknown or ineligible: ${unknown.join(", ")}.`;
  return null;
}

function buildPolicyFromFields(
  policyType: string,
  decidersText: string,
  stepsText: string,
  expiryText: string,
  allowsRetrospective: string,
): ChangeApprovalPolicy | undefined {
  if (policyType === "none") return undefined;
  const type = policyType as "single" | "sequential" | "parallel";
  const steps =
    type === "sequential"
      ? stepsText
          .split("\n")
          .map((line) => parseUsernames(line))
          .filter((d) => d.length > 0)
      : [];
  return buildChangePolicy(
    type,
    parseUsernames(decidersText),
    steps,
    Number(expiryText) || 1440,
    allowsRetrospective === "yes",
  );
}

/** Fields the engine requires before approval can be requested
 *  (pending_approval_requirements). Shown so the operator knows why
 *  the engine would refuse. */
function missingApprovalRequirements(change: Change): string[] {
  const missing: string[] = [];
  if (!change.riskLevel) missing.push("riskLevel");
  if (!change.riskAssessment?.trim()) missing.push("riskAssessment");
  if (!change.impactAssessment?.trim()) missing.push("impactAssessment");
  if (!change.implementationPlan?.trim()) missing.push("implementationPlan");
  if (!change.verificationPlan?.trim()) missing.push("verificationPlan");
  if (!change.backoutPlan?.trim() && !change.backoutNotApplicable)
    missing.push("backoutPlan (or backoutNotApplicable with a reason)");
  if (change.configurationItemIds.length === 0 && !change.noCi)
    missing.push("configurationItemIds (or noCi with a reason)");
  return missing;
}

function RequestApprovalDialog({
  change,
  approvers,
  onClose,
  onSubmit,
}: {
  change: Change;
  approvers: UserSummary[];
  onClose: () => void;
  onSubmit: (policy: ChangeApprovalPolicy | undefined) => void;
}) {
  const stored = change.approvalPolicy;
  const storedType =
    stored.type === "single" || stored.type === "sequential" || stored.type === "parallel"
      ? stored.type
      : "none";
  const [policyType, setPolicyType] = useState<string>(storedType);
  const [deciders, setDeciders] = useState(
    storedType === "sequential"
      ? ""
      : (stored.deciders ?? []).join(", "),
  );
  const [steps, setSteps] = useState(
    storedType === "sequential"
      ? (stored.steps ?? []).map((s) => s.join(", ")).join("\n")
      : "",
  );
  const [expiry, setExpiry] = useState(
    stored.expiryMinutes ? String(stored.expiryMinutes) : "1440",
  );
  const [allowsRetro, setAllowsRetro] = useState(
    stored.allowsRetrospective === true ? "yes" : "no",
  );
  const [localError, setLocalError] = useState<string | null>(null);
  const missing = missingApprovalRequirements(change);
  const preApproved =
    change.changeType === "standard" &&
    change.approvalState === "approved" &&
    change.approval?.preApprovedTemplate === true;
  const approverHint =
    approvers.length > 0
      ? `Eligible deciders: ${approvers.map((u) => u.username).join(", ")}.`
      : "No active users holding itsm.change:approve were found.";
  const submit = () => {
    if (preApproved) {
      setLocalError("This change is already pre-approved by its standard template; no per-instance approval is needed.");
      return;
    }
    if (missing.length > 0) {
      setLocalError(
        `Cannot request approval yet — missing required fields: ${missing.join(", ")}.`,
      );
      return;
    }
    if (
      policyType === "none" &&
      storedType === "none" &&
      (change.changeType === "normal" || change.changeType === "emergency")
    ) {
      setLocalError("Normal and Emergency changes need an approval policy — the engine refuses to request approval without one.");
      return;
    }
    const err = validatePolicyFields(policyType, deciders, steps, expiry, approvers);
    if (err) {
      setLocalError(err);
      return;
    }
    onSubmit(buildPolicyFromFields(policyType, deciders, steps, expiry, allowsRetro));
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
      {preApproved ? (
        <p className="form-note" role="note">
          This Standard change is already pre-approved by its template —
          no per-instance approval is needed (unless the instance
          deviates, in which case it routes as Normal).
        </p>
      ) : null}
      {missing.length > 0 ? (
        <p className="field-error" role="alert">
          Missing before approval can be requested: {missing.join(", ")}.
        </p>
      ) : null}
      {localError ? (
        <p className="field-error" role="alert">
          {localError}
        </p>
      ) : null}
      <Select
        id="approval-policy-type"
        label="Approval policy"
        hint="The policy is an inline rule, not a stored policy id. Choosing “None” reuses the policy stored on the change, if any. Quorum policies are not available (deferred by the engine)."
        value={policyType}
        onChange={(e) => setPolicyType(e.target.value)}
        options={[
          { value: "none", label: "None — use the stored policy" },
          { value: "single", label: changePolicyTypeLabel("single") },
          { value: "sequential", label: changePolicyTypeLabel("sequential") },
          { value: "parallel", label: changePolicyTypeLabel("parallel") },
        ]}
      />
      {policyType === "single" || policyType === "parallel" ? (
        <TextField
          id="approval-policy-deciders"
          label="Deciders"
          required
          hint={`Comma-separated usernames. ${approverHint}`}
          placeholder="approver-1, approver-2"
          value={deciders}
          onChange={(e) => setDeciders(e.target.value)}
        />
      ) : null}
      {policyType === "sequential" ? (
        <Textarea
          id="approval-policy-steps"
          label="Approval steps"
          required
          hint={`One step per line; each line is a comma-separated list of usernames for that step. ${approverHint}`}
          rows={3}
          value={steps}
          onChange={(e) => setSteps(e.target.value)}
        />
      ) : null}
      {policyType !== "none" ? (
        <>
          <TextField
            id="approval-policy-expiry"
            label="Approval expiry (minutes)"
            hint="How long the approval stays pending before it expires (1–43200). Default 1440 (24 hours)."
            value={expiry}
            onChange={(e) => setExpiry(e.target.value)}
          />
          {change.changeType === "emergency" ? (
            <Select
              id="approval-policy-retro"
              label="Allows retrospective execution?"
              hint="Emergency only. Without this, executing before approval is recorded as a policy violation."
              value={allowsRetro}
              onChange={(e) => setAllowsRetro(e.target.value)}
              options={[
                { value: "no", label: "No — execute only after approval" },
                { value: "yes", label: "Yes — may execute before approval, then seek retrospective approval" },
              ]}
            />
          ) : null}
        </>
      ) : null}
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button variant="primary" onClick={submit} disabled={preApproved}>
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
  const instance = change.approval;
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
          Policy: {changePolicyTypeLabel(instance.policyType)} · step{" "}
          {instance.currentStep + 1} · deciders:{" "}
          {instance.deciders.join(", ") || "none"} ·{" "}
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
          hint={
            decision === "reject"
              ? "Required. A rejection is terminal for this change — rework means a new change (except a retrospective rejection, which leaves the executed change pending a follow-up)."
              : "Required for both approve and reject."
          }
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

function DelegateDialog({
  change,
  approvers,
  onClose,
  onSubmit,
}: {
  change: Change;
  approvers: UserSummary[];
  onClose: () => void;
  onSubmit: (delegateTo: string) => void;
}) {
  const username = getCurrentSession()?.username ?? "";
  const candidates = approvers.filter(
    (u) => u.username !== username && u.username !== change.requesterId,
  );
  const [delegateTo, setDelegateTo] = useState(candidates[0]?.username ?? "");
  const [localError, setLocalError] = useState<string | null>(null);
  return (
    <Dialog title="Delegate approval decision" onClose={onClose}>
      <p>
        Delegate your decider slot on {change.number} to another
        approver (SoD R5). Delegation decides nothing — the delegate
        records the decision in your place. Delegation to the requester
        is refused, and a delegate must hold itsm.change:approve.
      </p>
      {candidates.length === 0 ? (
        <p className="field-error" role="alert">
          No eligible delegate is available (active users holding
          itsm.change:approve, other than you and the requester).
        </p>
      ) : null}
      {localError ? (
        <p className="field-error" role="alert">
          {localError}
        </p>
      ) : null}
      <Select
        id="delegate-to"
        label="Delegate to"
        value={delegateTo}
        onChange={(e) => setDelegateTo(e.target.value)}
        options={candidates.map((u) => ({
          value: u.username,
          label: `${u.displayName} (${u.username})`,
        }))}
      />
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button
          variant="primary"
          disabled={candidates.length === 0}
          onClick={() => {
            if (!delegateTo) {
              setLocalError("Choose a delegate.");
              return;
            }
            onSubmit(delegateTo);
          }}
        >
          Delegate decision
        </Button>
      </div>
    </Dialog>
  );
}

function RevokeApprovalDialog({
  change,
  onClose,
  onSubmit,
}: {
  change: Change;
  onClose: () => void;
  onSubmit: (reason: string, returnTo: "draft" | "pending-approval") => void;
}) {
  const form = useForm<{ reason: string; returnTo: string }>({
    initialValues: { reason: "", returnTo: "draft" },
    fields: {
      reason: { label: "Reason", id: "revoke-reason" },
      returnTo: { label: "Return to", id: "revoke-return-to" },
    },
    validators: { reason: required("A reason is required.") },
    onSubmit: (v) =>
      onSubmit(v.reason.trim(), v.returnTo as "draft" | "pending-approval"),
  });
  return (
    <Dialog title="Revoke approval" onClose={onClose}>
      <p>
        Revoke the approved approval on {change.number}? The engine
        records the revocation and the reason. The change returns to
        draft (approval not required) or to pending approval (a fresh
        approval is requested).
      </p>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Textarea
          label="Reason"
          required
          rows={3}
          {...form.fieldProps("reason")}
        />
        <Select
          label="Return to"
          options={[
            { value: "draft", label: "Draft — approval not required" },
            { value: "pending-approval", label: "Pending approval — fresh approval needed" },
          ]}
          {...form.fieldProps("returnTo")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Revoke approval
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
      const hard = (conflicts ?? []).some((c) => c.kind === "freeze-overlap");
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
    });
    setChecking(false);
    if (!res.ok) {
      notify("error", safeChangeError(res.error));
      return;
    }
    setConflicts(res.data.conflicts);
  };
  const hardConflict = (conflicts ?? []).some(
    (c) => c.kind === "freeze-overlap",
  );
  return (
    <Dialog title="Schedule change" onClose={onClose}>
      <p>
        Scheduling requires a window that does not conflict. A CI,
        maintenance or approval-deadline conflict can be overridden
        with a reason (audited); a freeze/blackout overlap is a hard
        refusal.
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
                    {changeConflictKindLabel(c.kind)}
                    {c.otherNumber ? ` with ${c.otherNumber}` : ""} ·{" "}
                    {formatDateTime(c.overlapStart)} →{" "}
                    {formatDateTime(c.overlapEnd)}
                    {c.sharedCiIds.length > 0 ? (
                      <>
                        <br />
                        <span className="form-note">
                          Shared CIs: {c.sharedCiIds.join(", ")}
                        </span>
                      </>
                    ) : null}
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
  onChecked,
}: {
  change: Change;
  onClose: () => void;
  onChecked: (conflicts: ChangeConflict[], checkedAt: string) => void;
}) {
  const { notify } = useToast();
  const [conflicts, setConflicts] = useState<ChangeConflict[] | null>(null);
  const [checking, setChecking] = useState(true);
  useEffect(() => {
    let cancelled = false;
    const start = change.scheduledStart ?? new Date().toISOString();
    const end =
      change.scheduledEnd ?? new Date(Date.now() + 3600_000).toISOString();
    void getApi()
      .checkChangeConflicts({
        number: change.number,
        scheduledStart: start,
        scheduledEnd: end,
      })
      .then((res) => {
        if (cancelled) return;
        setChecking(false);
        if (!res.ok) {
          notify("error", safeChangeError(res.error));
          onClose();
          return;
        }
        setConflicts(res.data.conflicts);
        onChecked(res.data.conflicts, res.data.checkedAt);
      });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [change.number]);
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
                  {changeConflictKindLabel(c.kind)}
                </Badge>{" "}
                {c.otherNumber ? `with ${c.otherNumber} · ` : ""}
                {formatDateTime(c.overlapStart)} →{" "}
                {formatDateTime(c.overlapEnd)} · {c.state}
                {c.sharedCiIds.length > 0 ? (
                  <>
                    <br />
                    <span className="form-note">
                      Shared CIs: {c.sharedCiIds.join(", ")}
                    </span>
                  </>
                ) : null}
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

function StartPrecheckDialog({
  change,
  onClose,
  onSubmit,
}: {
  change: Change;
  onClose: () => void;
  onSubmit: (checks: Array<{ name: string; required: boolean }>) => void;
}) {
  const [names, setNames] = useState("");
  const [localError, setLocalError] = useState<string | null>(null);
  const submit = () => {
    const list = names
      .split("\n")
      .map((s) => s.trim())
      .filter(Boolean);
    if (list.length === 0 || list.length > 100) {
      setLocalError("A precheck needs 1–100 named checks.");
      return;
    }
    onSubmit(list.map((name) => ({ name, required: true })));
  };
  return (
    <Dialog title="Start precheck" onClose={onClose}>
      <p>
        Start the execution-gate precheck for {change.number}. Each
        check names something that must be true before execution (a
        target reachable, a backup verified, a window confirmed). The
        precheck runs from approved/scheduled; completing it records a
        result per check.
      </p>
      {localError ? (
        <p className="field-error" role="alert">
          {localError}
        </p>
      ) : null}
      <Textarea
        id="precheck-checks"
        label="Precheck checks"
        required
        hint="One check name per line. All checks are required by default."
        rows={5}
        value={names}
        onChange={(e) => setNames(e.target.value)}
      />
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button variant="primary" onClick={submit}>
          Start precheck
        </Button>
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
  onSubmit: (
    results: Array<{
      name: string;
      result: "passed" | "failed" | "not-applicable";
      evidence?: string;
    }>,
  ) => void;
}) {
  const started = change.checks.filter(
    (c) => c.kind === "precheck" && c.result === "pending",
  );
  const [results, setResults] = useState(
    started.map((c) => ({
      name: c.name,
      result: "passed" as "passed" | "failed" | "not-applicable",
      evidence: "",
      required: c.required,
    })),
  );
  const [localError, setLocalError] = useState<string | null>(null);
  const submit = () => {
    if (results.length === 0) {
      setLocalError("No precheck checks are pending — start a precheck first.");
      return;
    }
    const failedRequired = results.filter(
      (r) => r.result === "failed" && r.required,
    );
    if (failedRequired.length > 0) {
      // A failed required check is a legitimate outcome (the
      // precheck fails and blocks execution); confirm by submitting.
    }
    onSubmit(
      results.map((r) => ({
        name: r.name,
        result: r.result,
        evidence: r.evidence.trim() || undefined,
      })),
    );
  };
  return (
    <Dialog title="Complete precheck" onClose={onClose}>
      <p>
        Record a result for each started precheck check on{" "}
        {change.number}. A failed required check fails the precheck and
        blocks execution until it is resolved.
      </p>
      {localError ? (
        <p className="field-error" role="alert">
          {localError}
        </p>
      ) : null}
      {results.length === 0 ? (
        <p className="form-note">
          No precheck checks are pending for this change.
        </p>
      ) : (
        results.map((r, i) => (
          <div key={r.name} style={{ borderTop: "1px solid var(--rule)", paddingTop: 12, marginTop: 12 }}>
            <p style={{ margin: "0 0 8px" }}>
              <strong>{r.name}</strong>
              {r.required ? "" : " (optional)"}
            </p>
            <Select
              id={`precheck-${i}-result`}
              label="Result"
              value={r.result}
              onChange={(e) =>
                setResults((prev) =>
                  prev.map((row, j) =>
                    j === i
                      ? {
                          ...row,
                          result: e.target.value as
                            | "passed"
                            | "failed"
                            | "not-applicable",
                        }
                      : row,
                  ),
                )
              }
              options={[
                { value: "passed", label: "Passed" },
                { value: "failed", label: "Failed" },
                { value: "not-applicable", label: "Not applicable" },
              ]}
            />
            <TextField
              id={`precheck-${i}-evidence`}
              label="Evidence"
              hint="What was observed."
              value={r.evidence}
              onChange={(e) =>
                setResults((prev) =>
                  prev.map((row, j) =>
                    j === i ? { ...row, evidence: e.target.value } : row,
                  ),
                )
              }
            />
          </div>
        ))
      )}
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button variant="primary" onClick={submit} disabled={results.length === 0}>
          Record precheck results
        </Button>
      </div>
    </Dialog>
  );
}

function DryRunDialog({
  change,
  onClose,
  onSubmit,
}: {
  change: Change;
  onClose: () => void;
  onSubmit: (
    passed: boolean | undefined,
    notSupported: boolean,
    reason: string,
    diff: string,
  ) => void;
}) {
  const [mode, setMode] = useState<"passed" | "failed" | "not-supported">("passed");
  const [reason, setReason] = useState("");
  const [diff, setDiff] = useState("");
  const [localError, setLocalError] = useState<string | null>(null);
  const submit = () => {
    if (mode === "not-supported" && !reason.trim()) {
      setLocalError("A dry-run recorded as not-supported needs a reason.");
      return;
    }
    onSubmit(
      mode === "not-supported" ? undefined : mode === "passed",
      mode === "not-supported",
      reason.trim(),
      diff.trim(),
    );
  };
  return (
    <Dialog title="Dry-run change" onClose={onClose}>
      <p>
        Record a dry-run for {change.number}. A dry-run is a report of
        what would change — it executes nothing. A failed dry-run blocks
        execution; recording it as not-supported (with a reason) lets
        the gate pass where dry-run genuinely does not apply.
      </p>
      {localError ? (
        <p className="field-error" role="alert">
          {localError}
        </p>
      ) : null}
      <Select
        id="dryrun-mode"
        label="Dry-run outcome"
        value={mode}
        onChange={(e) =>
          setMode(e.target.value as "passed" | "failed" | "not-supported")
        }
        options={[
          { value: "passed", label: "Passed" },
          { value: "failed", label: "Failed" },
          { value: "not-supported", label: "Not supported (with a reason)" },
        ]}
      />
      {mode === "not-supported" ? (
        <Textarea
          id="dryrun-reason"
          label="Reason dry-run is not supported"
          required
          rows={2}
          value={reason}
          onChange={(e) => setReason(e.target.value)}
        />
      ) : (
        <Textarea
          id="dryrun-diff"
          label="Diff / preview (optional)"
          hint="What the dry-run showed would change."
          rows={3}
          value={diff}
          onChange={(e) => setDiff(e.target.value)}
        />
      )}
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button variant="primary" onClick={submit}>
          Record dry-run
        </Button>
      </div>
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
  onSubmit: (retrospectiveReason: string) => void;
}) {
  const gateItems = executionGateChecklist(change);
  const isEmergency = change.changeType === "emergency";
  const needsRetroReason =
    isEmergency && change.approvalState !== "approved";
  const allowsRetro = change.approvalPolicy.allowsRetrospective === true;
  const [retroReason, setRetroReason] = useState("");
  const [localError, setLocalError] = useState<string | null>(null);
  const blocked = gateItems.some((item) => !item.ok);
  const submit = () => {
    if (needsRetroReason && allowsRetro && !retroReason.trim()) {
      setLocalError("A retrospective reason is required for an emergency execution before approval.");
      return;
    }
    onSubmit(retroReason.trim());
  };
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
        {gateItems.map((item) => (
          <span key={item.key} style={{ display: "contents" }}>
            <dt>{item.label}</dt>
            <dd>
              <Badge tone={item.ok ? "ok" : "danger"}>{item.ok ? "Ready" : "Not ready"}</Badge>{" "}
              {item.detail}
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
      {isEmergency && change.approvalState !== "approved" ? (
        allowsRetro ? (
          <p className="form-note" role="note">
            Emergency retrospective path: this policy allows execution
            before approval. A fresh approval instance is requested
            immediately after execution and must be decided before the
            deadline.
          </p>
        ) : (
          <p className="field-error" role="alert">
            This emergency change has no covering retrospective policy.
            Executing now proceeds, but the engine records it as a
            policy violation — it is never presented as approved.
          </p>
        )
      ) : null}
      {needsRetroReason ? (
        <Textarea
          id="execute-retro-reason"
          label="Retrospective reason"
          required={allowsRetro}
          hint={
            allowsRetro
              ? "Why this emergency change is executing before approval."
              : "Recorded with the policy violation."
          }
          rows={2}
          value={retroReason}
          onChange={(e) => setRetroReason(e.target.value)}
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
        <Button variant="primary" onClick={submit}>
          Execute change
        </Button>
      </div>
    </Dialog>
  );
}

function RecordExecutionDialog({
  change,
  onClose,
  onSubmit,
}: {
  change: Change;
  onClose: () => void;
  onSubmit: (
    steps: Array<{
      position?: number;
      outcome: "success" | "failed" | "skipped-with-reason";
      detail?: string;
      failureKind?: ChangeFailureKind;
    }>,
  ) => void;
}) {
  const [rows, setRows] = useState(
    change.steps.length > 0
      ? change.steps.map((s) => ({
          position: s.position,
          title: s.title,
          outcome: "success" as "success" | "failed" | "skipped-with-reason",
          detail: "",
          failureKind: "" as "" | ChangeFailureKind,
        }))
      : [
          {
            position: undefined as number | undefined,
            title: "Execution",
            outcome: "success" as "success" | "failed" | "skipped-with-reason",
            detail: "",
            failureKind: "" as "" | ChangeFailureKind,
          },
        ],
  );
  const [localError, setLocalError] = useState<string | null>(null);
  const submit = () => {
    for (const r of rows) {
      if (r.outcome === "failed" && !r.failureKind) {
        setLocalError(`Step “${r.title}” failed — a failure kind is required.`);
        return;
      }
      if (r.outcome === "skipped-with-reason" && !r.detail.trim()) {
        setLocalError(`Step “${r.title}” was skipped — a reason is required.`);
        return;
      }
    }
    const anyFailed = rows.some((r) => r.outcome === "failed");
    if (anyFailed) {
      // A failed step is a legitimate outcome: the change moves to
      // failed and needs a rollback / re-plan decision next.
    }
    onSubmit(
      rows.map((r) => ({
        position: r.position,
        outcome: r.outcome,
        detail: r.detail.trim() || undefined,
        failureKind: r.outcome === "failed" ? (r.failureKind as ChangeFailureKind) : undefined,
      })),
    );
  };
  return (
    <Dialog title="Record execution" onClose={onClose}>
      <p>
        Record what actually happened for each step of {change.number}.
        Recording completes the execution: all steps successful moves
        the change to executed; any failed step moves it to failed. Only
        the executor who started the execution may record outcomes.
      </p>
      {localError ? (
        <p className="field-error" role="alert">
          {localError}
        </p>
      ) : null}
      {rows.map((r, i) => (
        <div key={r.position ?? `generic-${i}`} style={{ borderTop: "1px solid var(--rule)", paddingTop: 12, marginTop: 12 }}>
          <p style={{ margin: "0 0 8px" }}>
            <strong>
              {r.position !== undefined ? `Step ${r.position}: ` : ""}
              {r.title}
            </strong>
          </p>
          <Select
            id={`exec-${i}-outcome`}
            label="Outcome"
            value={r.outcome}
            onChange={(e) =>
              setRows((prev) =>
                prev.map((row, j) =>
                  j === i
                    ? {
                        ...row,
                        outcome: e.target.value as
                          | "success"
                          | "failed"
                          | "skipped-with-reason",
                      }
                    : row,
                ),
              )
            }
            options={[
              { value: "success", label: "Success" },
              { value: "failed", label: "Failed" },
              { value: "skipped-with-reason", label: "Skipped (with reason)" },
            ]}
          />
          {r.outcome === "failed" ? (
            <Select
              id={`exec-${i}-failure-kind`}
              label="Failure kind"
              required
              value={r.failureKind}
              onChange={(e) =>
                setRows((prev) =>
                  prev.map((row, j) =>
                    j === i
                      ? { ...row, failureKind: e.target.value as ChangeFailureKind }
                      : row,
                  ),
                )
              }
              options={[
                { value: "", label: "Select a failure kind" },
                ...CHANGE_FAILURE_KINDS.map((k) => ({
                  value: k,
                  label: changeFailureKindLabel(k),
                })),
              ]}
            />
          ) : null}
          <TextField
            id={`exec-${i}-detail`}
            label={r.outcome === "skipped-with-reason" ? "Reason" : "Detail"}
            required={r.outcome === "skipped-with-reason"}
            hint="What happened, including any output or error."
            value={r.detail}
            onChange={(e) =>
              setRows((prev) =>
                prev.map((row, j) =>
                  j === i ? { ...row, detail: e.target.value } : row,
                ),
              )
            }
          />
        </div>
      ))}
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button variant="primary" onClick={submit}>
          Record execution
        </Button>
      </div>
    </Dialog>
  );
}

function RollbackDialog({
  change,
  onClose,
  onSubmit,
}: {
  change: Change;
  onClose: () => void;
  onSubmit: (reason: string, outcome: "completed" | "failed") => void;
}) {
  const form = useForm<{ reason: string; outcome: string }>({
    initialValues: { reason: "", outcome: "completed" },
    fields: {
      reason: { label: "Reason", id: "rollback-reason" },
      outcome: { label: "Outcome", id: "rollback-outcome" },
    },
    validators: { reason: required("A reason is required.") },
    onSubmit: (v) =>
      onSubmit(v.reason.trim(), v.outcome as "completed" | "failed"),
  });
  return (
    <Dialog title="Roll back change" onClose={onClose}>
      <p>
        Run the backout plan for {change.number} and record its outcome
        honestly — a failed rollback is escalated, never retried
        blindly. The change must be failed or executed to roll back.
      </p>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Textarea
          label="Reason"
          required
          rows={3}
          {...form.fieldProps("reason")}
        />
        <Select
          label="Rollback outcome"
          required
          options={[
            { value: "completed", label: "Completed — the change was rolled back" },
            { value: "failed", label: "Failed — the rollback did not complete" },
          ]}
          {...form.fieldProps("outcome")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="danger" type="submit" loading={form.isSubmitting}>
            Roll back change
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
    checks: Array<{
      name: string;
      result: "passed" | "failed" | "not-applicable";
      evidence?: string;
      reason?: string;
    }>,
  ) => void;
}) {
  const [checks, setChecks] = useState<
    Array<{
      name: string;
      result: "passed" | "failed" | "not-applicable";
      evidence: string;
      reason: string;
    }>
  >(
    change.checks.filter((c) => c.kind === "verification").length > 0
      ? change.checks
          .filter((c) => c.kind === "verification")
          .map((c) => ({
            name: c.name,
            result: c.result === "pending" ? "passed" : c.result,
            evidence: c.evidence ?? "",
            reason: "",
          }))
      : [{ name: "", result: "passed", evidence: "", reason: "" }],
  );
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
    if (
      checks.some((c) => c.result === "not-applicable" && !c.reason.trim())
    ) {
      setLocalError("A check marked not-applicable requires a reason.");
      return;
    }
    onSubmit(
      checks.map((c) => ({
        name: c.name.trim(),
        result: c.result,
        evidence: c.evidence.trim() || undefined,
        reason:
          c.result === "not-applicable" ? c.reason.trim() : undefined,
      })),
    );
  };
  const anyFailed = checks.some((c) => c.result === "failed");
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
      {anyFailed ? (
        <p className="field-error" role="alert">
          A check failed — submitting records a failed verification and
          returns the change to in-execution for rework.
        </p>
      ) : null}
      {localError ? (
        <p className="field-error" role="alert">
          {localError}
        </p>
      ) : null}
      {checks.map((c, i) => (
        <div key={i} style={{ borderTop: "1px solid var(--rule)", paddingTop: 12, marginTop: 12 }}>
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
            value={c.result}
            onChange={(e) =>
              setChecks((prev) =>
                prev.map((row, j) =>
                  j === i
                    ? {
                        ...row,
                        result: e.target.value as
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
          {c.result === "not-applicable" ? (
            <TextField
              id={`verify-check-${i}-reason`}
              label="Not-applicable reason"
              required
              hint="Why this check does not apply. A failed check cannot be marked not-applicable after the fact."
              value={c.reason}
              onChange={(e) =>
                setChecks((prev) =>
                  prev.map((row, j) => (j === i ? { ...row, reason: e.target.value } : row)),
                )
              }
            />
          ) : null}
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
              { name: "", result: "passed", evidence: "", reason: "" },
            ])
          }
        >
          Add check
        </Button>
      </p>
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
  onSubmit: (reason: string, closureNotes: string) => void;
}) {
  const form = useForm<{ reason: string; closureNotes: string }>({
    initialValues: { reason: "", closureNotes: "" },
    fields: {
      reason: { label: "Reason", id: "close-reason" },
      closureNotes: { label: "Closure notes", id: "close-notes" },
    },
    validators: {
      reason: required("A reason is required."),
    },
    onSubmit: (v) => onSubmit(v.reason.trim(), v.closureNotes.trim()),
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
          {...form.fieldProps("closureNotes")}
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
    targetType: "incident" | "problem" | "request" | "ci",
    target: string,
    linkType: ChangeLinkType,
  ) => void;
}) {
  const form = useForm<{ targetType: string; target: string; linkType: string }>({
    initialValues: { targetType: "incident", target: "", linkType: "relates-to" },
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
        v.targetType as "incident" | "problem" | "request" | "ci",
        v.target.trim(),
        v.linkType as ChangeLinkType,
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
            { value: "problem", label: "Problem (reference only — problems are Step 4)" },
            { value: "request", label: "Service request" },
            { value: "ci", label: "Configuration item" },
          ]}
          {...form.fieldProps("targetType")}
        />
        <TextField
          label={
            targetType === "incident"
              ? "Target incident number"
              : targetType === "problem"
                ? "Problem reference"
                : targetType === "request"
                  ? "Request reference"
                  : "CI reference"
          }
          required
          hint={
            targetType === "problem"
              ? "Stored unresolved — problems are Step 4, so this is kept as text and never shown as a real problem record."
              : targetType === "incident"
                ? "e.g. INC-000002 (id or number)."
                : targetType === "request"
                  ? "e.g. REQ-000001 (stored unresolved — requests are Step 4)."
                  : "Free-text CI reference — there is no CMDB yet."
          }
          placeholder={
            targetType === "incident"
              ? "INC-000002"
              : targetType === "problem"
                ? "PRB-000001"
                : targetType === "request"
                  ? "REQ-000001"
                  : "core-sw-01"
          }
          {...form.fieldProps("target")}
        />
        <Select
          label="Link type"
          options={CHANGE_LINK_TYPES.map((t) => ({
            value: t,
            label: changeLinkTypeLabel(t),
          }))}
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
  const [localError, setLocalError] = useState<string | null>(null);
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
    onSubmit: (v) => {
      const size = Number(v.sizeBytes) || 0;
      if (size < 0 || size > 25 * 1024 * 1024) {
        setLocalError("Size must be between 0 and 25 MiB.");
        return;
      }
      onSubmit(
        v.fileName.trim(),
        v.externalRef.trim(),
        size,
        v.contentHash.trim(),
      );
    },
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
        {localError ? (
          <p className="field-error" role="alert">
            {localError}
          </p>
        ) : null}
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

/* ---------- Edit + delete dialogs ---------- */

function EditDialog({
  change,
  approvers,
  templates,
  onClose,
  onSubmit,
}: {
  change: Change;
  approvers: UserSummary[];
  templates: ChangeTemplate[];
  onClose: () => void;
  onSubmit: (patch: Partial<UpdateChangeRequest>) => void;
}) {
  const { notify } = useToast();
  const isDraft = change.lifecycleState === "draft";
  const stored = change.approvalPolicy;
  const storedType =
    stored.type === "single" || stored.type === "sequential" || stored.type === "parallel"
      ? stored.type
      : "none";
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
    start: string;
    end: string;
    tz: string;
    unscheduled: string;
    steps: string;
    replacePolicy: string;
    policyType: string;
    policyDeciders: string;
    policySteps: string;
    policyExpiry: string;
    policyRetro: string;
  }>({
    initialValues: {
      title: change.title,
      description: change.description,
      riskLevel: change.riskLevel ?? "",
      riskAssessment: change.riskAssessment ?? "",
      impactAssessment: change.impactAssessment ?? "",
      implementationPlan: change.implementationPlan ?? "",
      verificationPlan: change.verificationPlan ?? "",
      backoutPlan: change.backoutPlan ?? "",
      backoutNotApplicable: change.backoutNotApplicable ? "yes" : "no",
      backoutReason: change.backoutNotApplicableReason ?? "",
      ciIds: change.configurationItemIds.join(", "),
      noCi: change.noCi ? "yes" : "no",
      noCiReason: change.noCiReason ?? "",
      start: change.scheduledStart ? change.scheduledStart.slice(0, 16) : "",
      end: change.scheduledEnd ? change.scheduledEnd.slice(0, 16) : "",
      tz: change.windowTimezone ?? "UTC",
      unscheduled: change.unscheduled ? "yes" : "no",
      steps: change.steps.map((s) => s.title).join("\n"),
      replacePolicy: "no",
      policyType: storedType,
      policyDeciders:
        storedType === "sequential" ? "" : (stored.deciders ?? []).join(", "),
      policySteps:
        storedType === "sequential"
          ? (stored.steps ?? []).map((s) => s.join(", ")).join("\n")
          : "",
      policyExpiry: stored.expiryMinutes ? String(stored.expiryMinutes) : "1440",
      policyRetro: stored.allowsRetrospective === true ? "yes" : "no",
    },
    fields: {
      title: { label: "Title", id: "edit-title" },
      description: { label: "Description", id: "edit-description" },
      riskLevel: { label: "Risk level", id: "edit-risk" },
      riskAssessment: { label: "Risk assessment", id: "edit-risk-assessment" },
      impactAssessment: { label: "Impact assessment", id: "edit-impact" },
      implementationPlan: { label: "Implementation plan", id: "edit-impl" },
      verificationPlan: { label: "Verification plan", id: "edit-verify" },
      backoutPlan: { label: "Backout plan", id: "edit-backout" },
      backoutNotApplicable: { label: "Backout not applicable", id: "edit-backout-na" },
      backoutReason: { label: "Backout not-applicable reason", id: "edit-backout-reason" },
      ciIds: { label: "Configuration item references", id: "edit-ci" },
      noCi: { label: "No CIs affected", id: "edit-no-ci" },
      noCiReason: { label: "No-CI reason", id: "edit-no-ci-reason" },
      start: { label: "Scheduled start", id: "edit-start" },
      end: { label: "Scheduled end", id: "edit-end" },
      tz: { label: "Window timezone", id: "edit-tz" },
      unscheduled: { label: "Unscheduled", id: "edit-unscheduled" },
      steps: { label: "Steps (one title per line)", id: "edit-steps" },
      replacePolicy: { label: "Replace approval policy", id: "edit-replace-policy" },
      policyType: { label: "Approval policy", id: "edit-policy-type" },
      policyDeciders: { label: "Deciders", id: "edit-policy-deciders" },
      policySteps: { label: "Approval steps", id: "edit-policy-steps" },
      policyExpiry: { label: "Approval expiry (minutes)", id: "edit-policy-expiry" },
      policyRetro: { label: "Allows retrospective execution?", id: "edit-policy-retro" },
    },
    validators: {
      title: combineValidators(
        required("A title is required."),
        maxLength(500, "Title must be at most 500 characters."),
      ),
    },
    onSubmit: async (v) => {
      const patch: Partial<UpdateChangeRequest> = {};
      const set = <K extends keyof Partial<UpdateChangeRequest>>(
        key: K,
        value: Partial<UpdateChangeRequest>[K],
      ) => {
        patch[key] = value;
      };
      if (v.title.trim() !== change.title) set("title", v.title.trim());
      if (v.description.trim() !== change.description)
        set("description", v.description.trim());
      // The engine treats a null/absent value as "unchanged"
      // (p_opt_str) — a set field cannot be cleared through update,
      // so refuse the clear honestly instead of silently doing nothing.
      if (v.riskLevel === "" && change.riskLevel !== null) {
        notify(
          "error",
          "Risk level cannot be cleared once set — choose a level or leave it unchanged.",
        );
        return;
      }
      const newRisk =
        v.riskLevel === "" ? undefined : (v.riskLevel as ChangeRiskLevel);
      if (newRisk !== undefined && newRisk !== change.riskLevel)
        set("riskLevel", newRisk);
      if (v.riskAssessment.trim() !== (change.riskAssessment ?? ""))
        set("riskAssessment", v.riskAssessment.trim());
      if (v.impactAssessment.trim() !== (change.impactAssessment ?? ""))
        set("impactAssessment", v.impactAssessment.trim());
      if (v.implementationPlan.trim() !== (change.implementationPlan ?? ""))
        set("implementationPlan", v.implementationPlan.trim());
      if (v.verificationPlan.trim() !== (change.verificationPlan ?? ""))
        set("verificationPlan", v.verificationPlan.trim());
      const na = v.backoutNotApplicable === "yes";
      if (v.backoutPlan.trim() !== (change.backoutPlan ?? "") || na !== change.backoutNotApplicable)
        set("backoutPlan", v.backoutPlan.trim());
      if (na !== change.backoutNotApplicable)
        set("backoutNotApplicable", na);
      if (na && v.backoutReason.trim() !== (change.backoutNotApplicableReason ?? ""))
        set("backoutNotApplicableReason", v.backoutReason.trim());
      const ciIds = parseIds(v.ciIds);
      if (ciIds.join(",") !== change.configurationItemIds.join(","))
        set("configurationItemIds", ciIds);
      const noCi = v.noCi === "yes";
      if (noCi !== change.noCi) set("noCi", noCi);
      if (noCi && v.noCiReason.trim() !== (change.noCiReason ?? ""))
        set("noCiReason", v.noCiReason.trim());
      // Same rule as risk: a cleared window is "unchanged" to the
      // engine, so refuse the clear honestly.
      if (
        (v.start.trim() === "" ||
          v.end.trim() === "" ||
          v.tz.trim() === "") &&
        (change.scheduledStart !== null ||
          change.scheduledEnd !== null ||
          change.windowTimezone !== null)
      ) {
        notify(
          "error",
          "The scheduled window cannot be cleared once set — pick a new window or leave it unchanged.",
        );
        return;
      }
      const start =
        v.start.trim() === "" ? undefined : new Date(v.start).toISOString();
      const end =
        v.end.trim() === "" ? undefined : new Date(v.end).toISOString();
      const tz = v.tz.trim() === "" ? undefined : v.tz.trim();
      if (start !== undefined && start !== change.scheduledStart)
        set("scheduledStart", start);
      if (end !== undefined && end !== change.scheduledEnd)
        set("scheduledEnd", end);
      if (tz !== undefined && tz !== change.windowTimezone)
        set("windowTimezone", tz);
      const newUnscheduled = v.unscheduled === "yes";
      if (newUnscheduled !== change.unscheduled)
        set("unscheduled", newUnscheduled);
      if (isDraft) {
        const newSteps = v.steps
          .split("\n")
          .map((s) => s.trim())
          .filter(Boolean)
          .map((title, i) => ({ title, position: i + 1 }));
        const oldSteps = change.steps.map((s) => s.title).join("\n");
        if (v.steps.trim() !== oldSteps)
          set("steps", newSteps);
      }
      if (v.replacePolicy === "yes") {
        if (v.policyType === "none") {
          notify("error", "A replacement policy needs a type — single, sequential or parallel.");
          return;
        }
        const err = validatePolicyFields(
          v.policyType,
          v.policyDeciders,
          v.policySteps,
          v.policyExpiry,
          approvers,
        );
        if (err) {
          notify("error", err);
          return;
        }
        set(
          "policy",
          buildPolicyFromFields(
            v.policyType,
            v.policyDeciders,
            v.policySteps,
            v.policyExpiry,
            v.policyRetro,
          ),
        );
      }
      if (Object.keys(patch).length === 0) {
        notify("error", "No changes to save.");
        return;
      }
      onSubmit(patch);
    },
  });
  const isPendingApproval = change.lifecycleState === "pending-approval";
  const approverHint =
    approvers.length > 0
      ? `Eligible deciders: ${approvers.map((u) => u.username).join(", ")}.`
      : "No active users holding itsm.change:approve were found.";
  return (
    <Dialog title={`Edit ${change.number}`} onClose={onClose}>
      <p>
        Edit {change.number}. Only fields you change are sent. State,
        approval, execution, verification and rollback state, origin,
        template and requester cannot be edited. Drafts may be edited
        freely — after approval, edits to material fields (
        {MATERIAL_FIELDS.join(", ")}) void the approval.
      </p>
      {isPendingApproval ? (
        <p className="field-error" role="alert">
          Material edits are refused while approval is pending — revoke
          the approval first, or edit only non-material fields.
        </p>
      ) : null}
      {change.changeType === "standard" && change.templateId ? (
        <p className="form-note" role="note">
          Standard change from template{" "}
          {templates.find((t) => t.id === change.templateId)?.name ??
            change.templateId}{" "}
          (v{change.templateVersion ?? "—"}). Editing CI set, window or
          steps away from the template may void pre-approval.
        </p>
      ) : null}
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <TextField label="Title" required {...form.fieldProps("title")} />
        <Textarea label="Description" rows={3} {...form.fieldProps("description")} />
        <Select
          label="Risk level"
          hint="A change cannot be created without a risk level; the engine enforces this when approval is requested."
          options={[
            { value: "", label: "Not assessed" },
            ...CHANGE_RISK_LEVELS.map((level) => ({
              value: level,
              label: changeRiskLabel(level),
            })),
          ]}
          {...form.fieldProps("riskLevel")}
        />
        <Textarea label="Risk assessment" rows={2} {...form.fieldProps("riskAssessment")} />
        <Textarea label="Impact assessment" rows={2} {...form.fieldProps("impactAssessment")} />
        <Textarea label="Implementation plan" rows={3} {...form.fieldProps("implementationPlan")} />
        <Textarea label="Verification plan" rows={2} {...form.fieldProps("verificationPlan")} />
        <Textarea label="Backout plan" rows={3} {...form.fieldProps("backoutPlan")} />
        <Select
          label="Backout not applicable"
          options={[
            { value: "no", label: "No — a backout plan applies" },
            { value: "yes", label: "Yes — no backout plan applies (reason required)" },
          ]}
          {...form.fieldProps("backoutNotApplicable")}
        />
        {form.values.backoutNotApplicable === "yes" ? (
          <TextField label="Backout not-applicable reason" required {...form.fieldProps("backoutReason")} />
        ) : null}
        <TextField
          label="Configuration item references"
          hint="Comma-separated free-text references (e.g. core-sw-01). No CMDB yet."
          {...form.fieldProps("ciIds")}
        />
        <Select
          label="No CIs affected"
          options={[
            { value: "no", label: "No — this change affects CIs" },
            { value: "yes", label: "Yes — no CIs affected (reason required)" },
          ]}
          {...form.fieldProps("noCi")}
        />
        {form.values.noCi === "yes" ? (
          <TextField label="No-CI reason" required {...form.fieldProps("noCiReason")} />
        ) : null}
        <TextField label="Scheduled start" type="datetime-local" {...form.fieldProps("start")} />
        <TextField label="Scheduled end" type="datetime-local" {...form.fieldProps("end")} />
        <TextField label="Window timezone" hint="IANA timezone name, e.g. UTC or Asia/Kolkata." {...form.fieldProps("tz")} />
        <Select
          label="Unscheduled"
          hint="An unscheduled change executes directly from approved with no window. Flipping this keeps any stored window (ignored while unscheduled; re-used if flipped back)."
          options={[
            { value: "no", label: "No — scheduled, uses the window above" },
            { value: "yes", label: "Yes — unscheduled, executes directly when approved" },
          ]}
          {...form.fieldProps("unscheduled")}
        />
        {isDraft ? (
          <Textarea
            label="Steps (one title per line)"
            hint="Steps may only be edited while the change is a draft; the engine replaces the whole list."
            rows={4}
            {...form.fieldProps("steps")}
          />
        ) : (
          <p className="form-note">
            Steps can only be edited while the change is a draft.
          </p>
        )}
        <Select
          label="Replace approval policy"
          options={[
            { value: "no", label: "No — keep the stored policy" },
            { value: "yes", label: "Yes — replace it" },
          ]}
          {...form.fieldProps("replacePolicy")}
        />
        {form.values.replacePolicy === "yes" ? (
          <>
            <Select
              label="Approval policy"
              options={[
                { value: "none", label: "Select a policy type" },
                { value: "single", label: changePolicyTypeLabel("single") },
                { value: "sequential", label: changePolicyTypeLabel("sequential") },
                { value: "parallel", label: changePolicyTypeLabel("parallel") },
              ]}
              {...form.fieldProps("policyType")}
            />
            {form.values.policyType === "single" ||
            form.values.policyType === "parallel" ? (
              <TextField
                label="Deciders"
                required
                hint={`Comma-separated usernames. ${approverHint}`}
                {...form.fieldProps("policyDeciders")}
              />
            ) : null}
            {form.values.policyType === "sequential" ? (
              <Textarea
                label="Approval steps"
                required
                hint={`One step per line; each line is a comma-separated list of usernames. ${approverHint}`}
                rows={3}
                {...form.fieldProps("policySteps")}
              />
            ) : null}
            {form.values.policyType !== "none" ? (
              <>
                <TextField
                  label="Approval expiry (minutes)"
                  hint="1–43200. Default 1440 (24 hours)."
                  {...form.fieldProps("policyExpiry")}
                />
                {change.changeType === "emergency" ? (
                  <Select
                    label="Allows retrospective execution?"
                    options={[
                      { value: "no", label: "No — execute only after approval" },
                      { value: "yes", label: "Yes — may execute before approval, then seek retrospective approval" },
                    ]}
                    {...form.fieldProps("policyRetro")}
                  />
                ) : null}
              </>
            ) : null}
          </>
        ) : null}
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Save changes
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function DeleteDialog({
  change,
  onClose,
  onConfirm,
}: {
  change: Change;
  onClose: () => void;
  onConfirm: (reason: string) => void;
}) {
  const form = useForm<{ reason: string; confirmation: string }>({
    initialValues: { reason: "", confirmation: "" },
    fields: {
      reason: { label: "Reason", id: "delete-reason" },
      confirmation: { label: "Type DELETE to confirm", id: "delete-confirm" },
    },
    validators: {
      reason: required("A reason is required."),
      confirmation: (value) =>
        value.trim() === "DELETE"
          ? undefined
          : "Type DELETE to confirm.",
    },
    onSubmit: (v) => onConfirm(v.reason.trim()),
  });
  return (
    <Dialog title={`Delete ${change.number}`} onClose={onClose}>
      <p>
        Soft-delete {change.number} ({change.title})? The record is
        retained as deleted and stops appearing in lists; it can be
        restored by the engine later. Deletion is Admin-only and is
        audited.
      </p>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Textarea
          label="Reason"
          required
          rows={2}
          {...form.fieldProps("reason")}
        />
        <TextField
          label="Type DELETE to confirm"
          required
          autoComplete="off"
          {...form.fieldProps("confirmation")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="danger" type="submit" loading={form.isSubmitting}>
            Delete change
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
