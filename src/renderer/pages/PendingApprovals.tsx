import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Badge,
  Button,
  PageHeader,
  Select,
  Textarea,
  ValidationSummary,
} from "../components/primitives";
import {
  Dialog,
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import {
  getApi,
  getCurrentSession,
  hasPermission,
  isDesignPreview,
} from "../lib/api";
import { useToast } from "../lib/toast";
import { required, useForm } from "../lib/forms";
import { navigate } from "../lib/router";
import type { ApiError, Change } from "../../shared/ipc";
import type { Role, UserSummary } from "../../shared/ipc";
import {
  PERM_CHANGE_APPROVE,
  PERM_CHANGE_READ,
  PREVIEW_CHANGES,
  approvalBlockReason,
  changeApproverUsers,
  changePolicyTypeLabel,
  changeRiskLabel,
  formatDateTime,
} from "../lib/itsm";

/**
 * ITSM pending-approvals queue (Step 3). This is the ITSM list and
 * stays separate from the AAA Approvals screen (D-02): different
 * records, different separation-of-duties rules, never merged.
 * The queue is derived from changes whose approvalState is pending;
 * a change is "awaiting my decision" only when I am a decider, have
 * not decided yet, and am not the requester (R1).
 */
export function PendingApprovalsPage() {
  const { notify } = useToast();
  const [realRows, setRealRows] = useState<Change[]>([]);
  const [previewRows] = useState<Change[]>(
    isDesignPreview ? PREVIEW_CHANGES : [],
  );
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [onlyMine, setOnlyMine] = useState(true);
  const [decideTarget, setDecideTarget] = useState<{
    change: Change;
    decision: "approve" | "reject";
  } | null>(null);
  const [delegateTarget, setDelegateTarget] = useState<Change | null>(null);
  const [users, setUsers] = useState<UserSummary[]>([]);
  const [roles, setRoles] = useState<Role[]>([]);
  const [busy, setBusy] = useState(false);

  const username = getCurrentSession()?.username ?? "";
  const canRead = isDesignPreview || hasPermission(PERM_CHANGE_READ);
  const canApprove = isDesignPreview || hasPermission(PERM_CHANGE_APPROVE);
  const rows = isDesignPreview ? previewRows : realRows;

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    // Server-side filter: the engine lists only changes whose
    // approvalState is pending — no client-side scan of every
    // change, and no stale pre-Step-3 records leaking in.
    const res = await getApi().listChanges({ approvalState: "pending", limit: 100 });
    if (!res.ok) {
      setError(res.error);
      setLoading(false);
      return;
    }
    setRealRows(res.data.changes);
    setLoading(false);
  }, []);

  // Approvers are derived from the user/role lists (same as the
  //  Changes page): active users holding itsm.change:approve.
  //  A failure here must not fail the queue.
  const loadApprovers = useCallback(async () => {
    const api = getApi();
    const [usersRes, rolesRes] = await Promise.all([
      api.listUsers(),
      api.listRoles(),
    ]);
    if (usersRes.ok) setUsers(usersRes.data);
    if (rolesRes.ok) setRoles(rolesRes.data);
  }, []);

  useEffect(() => {
    void loadApprovers();
  }, [loadApprovers]);

  const approvers = useMemo(
    () => changeApproverUsers(users, roles),
    [users, roles],
  );

  useEffect(() => {
    void load();
  }, [load]);

  const pending = useMemo(
    // Rows arrive already filtered by the server
    // (approvalState = pending); filter defensively anyway.
    () => rows.filter((c) => c.approvalState === "pending"),
    [rows],
  );

  const visible = useMemo(() => {
    if (!onlyMine) return pending;
    return pending.filter(
      (c) => approvalBlockReason(c, username, canApprove) === null,
    );
  }, [pending, onlyMine, username, canApprove]);

  const decide = async (reason: string) => {
    if (!decideTarget) return;
    const { change, decision } = decideTarget;
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      setDecideTarget(null);
      return;
    }
    setBusy(true);
    const res = await getApi().decideChangeApproval({
      number: change.number,
      approvalId: change.approval?.id ?? undefined,
      decision,
      reason,
    });
    setBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify(
      "success",
      `Change ${change.number} ${decision === "approve" ? "approved" : "rejected"}.`,
    );
    setDecideTarget(null);
    await load();
  };

  const delegate = async (delegateTo: string) => {
    if (!delegateTarget) return;
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      setDelegateTarget(null);
      return;
    }
    setBusy(true);
    const res = await getApi().decideChangeApproval({
      number: delegateTarget.number,
      approvalId: delegateTarget.approval?.id ?? undefined,
      delegateTo,
    });
    setBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify("success", `Approval decision on ${delegateTarget.number} delegated to ${delegateTo}.`);
    setDelegateTarget(null);
    await load();
  };

  const columns: Column<Change>[] = [
    {
      key: "number",
      header: "Change",
      sortable: true,
      sortValue: (r) => r.number,
      render: (r) => (
        <button
          type="button"
          className="link-button mono"
          onClick={() => navigate(`/app/changes/${r.number}`)}
        >
          {r.number}
        </button>
      ),
    },
    {
      key: "title",
      header: "Title",
      sortable: true,
      sortValue: (r) => r.title,
      render: (r) => r.title,
    },
    {
      key: "risk",
      header: "Risk",
      sortable: true,
      sortValue: (r) => r.riskLevel ?? "",
      render: (r) => (
        <Badge
          tone={
            r.riskLevel === "critical"
              ? "danger"
              : r.riskLevel === "high"
                ? "warning"
                : r.riskLevel === "medium"
                  ? "info"
                  : "muted"
          }
        >
          {changeRiskLabel(r.riskLevel)}
        </Badge>
      ),
    },
    {
      key: "policy",
      header: "Policy",
      sortable: true,
      sortValue: (r) => r.approval?.policyType ?? "",
      render: (r) =>
        r.approval ? changePolicyTypeLabel(r.approval.policyType) : "—",
    },
    {
      key: "requested-by",
      header: "Requested by",
      sortable: true,
      sortValue: (r) => r.approval?.requestedBy ?? r.requesterId,
      render: (r) => r.approval?.requestedBy ?? r.requesterId,
    },
    {
      key: "deciders",
      header: "Deciders",
      hideable: true,
      render: (r) =>
        r.approval && r.approval.deciders.length > 0
          ? r.approval.deciders.join(", ")
          : "None recorded",
    },
    {
      key: "decided",
      header: "Decisions",
      hideable: true,
      render: (r) => {
        const decisions = r.approval?.decisions ?? [];
        return decisions.length === 0
          ? "None yet"
          : decisions
              .map(
                (d) =>
                  `${d.decider}: ${d.decision}${d.delegatedFrom ? ` (delegated from ${d.delegatedFrom})` : ""}`,
              )
              .join("; ");
      },
    },
    {
      key: "expires",
      header: "Expires / deadline",
      sortable: true,
      sortValue: (r) => r.approval?.expiresAt ?? "",
      render: (r) => formatDateTime(r.approval?.expiresAt),
    },
    {
      key: "your-decision",
      header: "Your decision",
      render: (r) => {
        const block = approvalBlockReason(r, username, canApprove);
        if (block === null) return <Badge tone="warning">Awaiting you</Badge>;
        if (
          r.approval?.decisions.some((d) => d.decider === username)
        )
          return <Badge tone="info">Already decided</Badge>;
        if (r.requesterId === username || r.createdBy === username)
          return <Badge tone="muted">You requested this</Badge>;
        return <Badge tone="muted">Not a decider</Badge>;
      },
    },
    {
      key: "actions",
      header: "Decide",
      render: (r) => {
        const block = approvalBlockReason(r, username, canApprove);
        return (
          <span style={{ display: "flex", gap: 8 }}>
            <Button
              variant="primary"
              disabled={block !== null || busy}
              title={block ?? undefined}
              onClick={() =>
                setDecideTarget({ change: r, decision: "approve" })
              }
            >
              Approve
            </Button>
            <Button
              variant="danger"
              disabled={block !== null || busy}
              title={block ?? undefined}
              onClick={() =>
                setDecideTarget({ change: r, decision: "reject" })
              }
            >
              Reject
            </Button>
            <Button
              disabled={block !== null || busy}
              title={block ?? "Delegate your decider slot to another approver (SoD R5)"}
              onClick={() => setDelegateTarget(r)}
            >
              Delegate
            </Button>
          </span>
        );
      },
    },
  ];

  return (
    <div>
      <PageHeader drawingNo="MOL-PA-001"
        title="Pending approvals"
        description="Changes awaiting an approval decision. This is the ITSM approvals queue — it stays separate from the AAA Approvals screen (different records, different separation-of-duties rules). Self-approval is disabled: the requester cannot approve their own change (R1)."
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      {!canRead && !isDesignPreview ? (
        <ErrorState
          title="You don't have permission to view changes"
          description="Your account does not have the itsm.change:read permission."
          details="Missing permission: itsm.change:read"
        />
      ) : loading ? (
        <>
          <LoadingState label="Loading pending approvals…" />
          <Skeleton lines={4} label="Loading pending approvals" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view changes"
              : "Could not load pending approvals"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account does not have the itsm.change:read permission."
              : "The pending-approvals queue could not be loaded."
          }
          details={error.message}
          onRetry={() => void load()}
        />
      ) : (
        <>
          <p style={{ display: "flex", gap: 16, alignItems: "center" }}>
            <label>
              <input
                type="checkbox"
                checked={onlyMine}
                onChange={(e) => setOnlyMine(e.target.checked)}
              />{" "}
              Only changes awaiting my decision
            </label>
            <span className="form-note">
              {pending.length} change{pending.length === 1 ? "" : "s"} with a
              pending approval
              {onlyMine
                ? ` · ${visible.length} awaiting your decision`
                : ""}
            </span>
          </p>
          <DataTable<Change>
            columns={columns}
            rows={visible}
            rowKey={(r) => r.number}
            searchPlaceholder="Search pending approvals"
            searchText={(r) =>
              `${r.number} ${r.title} ${r.requesterId} ${r.approval?.policyType ?? ""}`
            }
            emptyTitle={
              onlyMine
                ? "Nothing awaiting your decision"
                : "No pending approvals"
            }
            emptyDescription={
              onlyMine
                ? "No change with a pending approval is waiting on you right now — either you are not a decider on any pending change, or you have already decided."
                : "No change has a pending approval right now."
            }
          />
        </>
      )}
      {decideTarget ? (
        <DecideDialog
          change={decideTarget.change}
          decision={decideTarget.decision}
          onClose={() => setDecideTarget(null)}
          onSubmit={decide}
        />
      ) : null}
      {delegateTarget ? (
        <DelegateDialog
          change={delegateTarget}
          approvers={approvers}
          onClose={() => setDelegateTarget(null)}
          onSubmit={delegate}
        />
      ) : null}
    </div>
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
          hint="Required for both approve and reject. A rejection is terminal for this change — rework means a new change (except a retrospective rejection, which leaves the executed change pending a follow-up)."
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
