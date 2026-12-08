import { useCallback, useEffect, useMemo, useState } from "react";
import { Badge, Button, PageHeader, Select, Textarea, ValidationSummary } from "../components/primitives";
import { Dialog, ErrorState, LoadingState, Skeleton } from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, getCurrentSession, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import { required, useForm } from "../lib/forms";
import { navigate } from "../lib/router";
import type { ApiError, Change, GenericApproval, Role, UserSummary } from "../../shared/ipc";
import { PERM_CHANGE_APPROVE, PERM_CHANGE_READ, PREVIEW_CHANGES, approvalBlockReason, changeApproverUsers, changePolicyTypeLabel, changeRiskLabel, formatDateTime } from "../lib/itsm";
import { PendingApprovalsSecondary, PendingApprovalsStaleBanner, PendingApprovalsWorkspace, safePendingApprovalError, usePendingApprovalsLoad } from "./PendingApprovalsWorkspace";

export const PERM_APPROVAL_READ = "itsm.approval:read";
export const PERM_APPROVAL_DECIDE = "itsm.approval:decide";

/** Aggregate pending-approvals queue (#60 P0): change approvals and
 * generic (problem/request/knowledge) approvals in ONE queue,
 * each labelled by kind and decided through its own engine path.
 * Eligibility, expiry reconciliation and CAS version are
 * Rust-authoritative; the renderer only falls back to local
 * eligibility for labelled design-preview rows. AAA approvals and
 * waiting workflow runs are different records and are not merged. */
type Row =
  | { kind: "change"; key: string; change: Change }
  | { kind: "generic"; key: string; approval: GenericApproval };

export function PendingApprovalsPage() {
  const { notify } = useToast();
  const [changes, setChanges] = useState<Change[]>(isDesignPreview ? PREVIEW_CHANGES : []);
  const [generic, setGeneric] = useState<GenericApproval[]>([]);
  const [loading, setLoading] = useState(true);
  const [changeError, setChangeError] = useState<ApiError | null>(null);
  const [genericError, setGenericError] = useState<ApiError | null>(null);
  const [total, setTotal] = useState<number | null>(null);
  const [loaded, setLoaded] = useState(isDesignPreview);
  const [genericLoaded, setGenericLoaded] = useState(isDesignPreview);
  const [approversUnavailable, setApproversUnavailable] = useState(false);
  const loadGuard = usePendingApprovalsLoad();
  const genericGuard = usePendingApprovalsLoad();
  const [onlyMine, setOnlyMine] = useState(true);
  const [decideTarget, setDecideTarget] = useState<{ row: Row; decision: "approve" | "reject" } | null>(null);
  const [delegateTarget, setDelegateTarget] = useState<Row | null>(null);
  const [users, setUsers] = useState<UserSummary[]>([]);
  const [roles, setRoles] = useState<Role[]>([]);
  const [busy, setBusy] = useState(false);

  const username = getCurrentSession()?.username ?? "";
  const canReadChanges = isDesignPreview || hasPermission(PERM_CHANGE_READ);
  const canReadGeneric = isDesignPreview || hasPermission(PERM_APPROVAL_READ) || hasPermission(PERM_APPROVAL_DECIDE);
  const canApproveChange = isDesignPreview || hasPermission(PERM_CHANGE_APPROVE);
  const canDecideGeneric = isDesignPreview || hasPermission(PERM_APPROVAL_DECIDE);

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    const gticket = genericGuard.begin();
    setLoading(true);
    const [changeRes, genericRes] = await Promise.all([
      canReadChanges ? getApi().listChanges({ approvalState: "pending", limit: 100 }) : Promise.resolve(null),
      canReadGeneric && !isDesignPreview ? getApi().listGenericApprovals({ state: "pending" }) : Promise.resolve(null),
    ]);
    if (changeRes) {
      if (!changeRes.ok) { if (!loadGuard.fail(ticket)) setChangeError(changeRes.error); }
      else if (loadGuard.succeed(ticket)) { setChangeError(null); setChanges(changeRes.data.changes); setTotal(changeRes.data.total); setLoaded(true); }
    }
    if (genericRes) {
      if (!genericRes.ok) { if (!genericGuard.fail(gticket)) setGenericError(genericRes.error); }
      else if (genericGuard.succeed(gticket)) { setGenericError(null); setGeneric(genericRes.data.filter((a) => a.state === "pending")); setGenericLoaded(true); }
    }
    setLoading(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [canReadChanges, canReadGeneric]);

  const loadApprovers = useCallback(async () => {
    const api = getApi();
    const [usersRes, rolesRes] = await Promise.all([api.listUsers(), api.listRoles()]);
    if (usersRes.ok) setUsers(usersRes.data);
    if (rolesRes.ok) setRoles(rolesRes.data);
    setApproversUnavailable(!usersRes.ok || !rolesRes.ok);
  }, []);
  useEffect(() => { void loadApprovers(); }, [loadApprovers]);
  useEffect(() => { void load(); }, [load]);

  const approvers = useMemo(() => changeApproverUsers(users, roles), [users, roles]);
  const genericApprovers = useMemo(() => {
    const decideRoles = new Set(roles.filter((r) => r.permissions.includes(PERM_APPROVAL_DECIDE)).map((r) => r.name));
    return users.filter((u) => u.status === "active" && u.roles.some((r) => decideRoles.has(r)));
  }, [users, roles]);

  const blockReason = useCallback((row: Row): string | null => {
    if (row.kind === "change") {
      // Rust eligibility when present; local fallback only for preview.
      if (row.change.approval && typeof row.change.approval.eligible === "boolean") {
        return row.change.approval.eligible ? null : (row.change.approval.blockReason ?? "Not eligible to decide this approval.");
      }
      return approvalBlockReason(row.change, username, canApproveChange);
    }
    if (typeof row.approval.eligible === "boolean") {
      return row.approval.eligible ? null : (row.approval.blockReason ?? "Not eligible to decide this approval.");
    }
    if (!canDecideGeneric) return `Requires the ${PERM_APPROVAL_DECIDE} permission.`;
    return "Eligibility unknown — reload before deciding.";
  }, [username, canApproveChange, canDecideGeneric]);

  const rows: Row[] = useMemo(() => [
    ...changes.filter((c) => c.approvalState === "pending").map((change): Row => ({ kind: "change", key: `change:${change.number}`, change })),
    ...generic.map((approval): Row => ({ kind: "generic", key: `generic:${approval.id}`, approval })),
  ], [changes, generic]);
  const visible = useMemo(() => onlyMine ? rows.filter((r) => blockReason(r) === null) : rows, [rows, onlyMine, blockReason]);

  const decide = async (reason: string) => {
    if (!decideTarget) return;
    const { row, decision } = decideTarget;
    if (isDesignPreview) { notify("success", "Preview only — no backend change was made"); setDecideTarget(null); return; }
    setBusy(true);
    const res = row.kind === "change"
      ? await getApi().decideChangeApproval({ number: row.change.number, approvalId: row.change.approval?.id, decision, reason, expectedVersion: row.change.approval?.version ?? 0 })
      : await getApi().decideGenericApproval({ approvalId: row.approval.id, decision, reason, stepIndex: row.approval.eligibleStepIndex ?? undefined, expectedVersion: row.approval.version });
    setBusy(false);
    if (!res.ok) { notify("error", safePendingApprovalError(res.error)); await load(); return; }
    notify("success", `${row.kind === "change" ? `Change ${row.change.number}` : `${row.approval.recordType} ${row.approval.recordNumber ?? ""}`} ${decision === "approve" ? "approved" : "rejected"}.`);
    setDecideTarget(null);
    await load();
  };

  const delegate = async (delegateTo: string) => {
    if (!delegateTarget) return;
    const row = delegateTarget;
    if (isDesignPreview) { notify("success", "Preview only — no backend change was made"); setDelegateTarget(null); return; }
    setBusy(true);
    const res = row.kind === "change"
      ? await getApi().decideChangeApproval({ number: row.change.number, approvalId: row.change.approval?.id, delegateTo, expectedVersion: row.change.approval?.version ?? 0 })
      : await getApi().decideGenericApproval({ approvalId: row.approval.id, delegateTo, expectedVersion: row.approval.version });
    setBusy(false);
    if (!res.ok) { notify("error", safePendingApprovalError(res.error)); await load(); return; }
    notify("success", `Approval decision delegated to ${delegateTo}.`);
    setDelegateTarget(null);
    await load();
  };

  const label = (r: Row) => r.kind === "change" ? r.change.number : (r.approval.recordNumber ?? r.approval.recordId);
  const kindLabel = (r: Row) => r.kind === "change" ? "Change" : r.approval.recordType === "problem" ? "Problem" : r.approval.recordType === "request" ? "Request" : "Knowledge";
  const recordPath = (r: Row) => r.kind === "change" ? `/app/changes/${r.change.number}`
    : r.approval.recordType === "problem" ? `/app/problems/${r.approval.recordNumber ?? r.approval.recordId}`
    : r.approval.recordType === "request" ? `/app/requests/${r.approval.recordNumber ?? r.approval.recordId}`
    : `/app/knowledge/${r.approval.recordNumber ?? r.approval.recordId}`;

  const columns: Column<Row>[] = [
    { key: "kind", header: "Kind", sortable: true, sortValue: (r) => kindLabel(r), render: (r) => <Badge tone="info">{kindLabel(r)}</Badge> },
    { key: "record", header: "Record", sortable: true, sortValue: label, render: (r) => (
      <button type="button" className="link-button mono" onClick={() => navigate(recordPath(r))}>{label(r)}</button>) },
    { key: "title", header: "Title / policy", sortable: true,
      sortValue: (r) => r.kind === "change" ? r.change.title : r.approval.policyType,
      render: (r) => r.kind === "change" ? r.change.title : `${changePolicyTypeLabel(r.approval.policyType as never)} approval` },
    { key: "risk", header: "Risk", hideable: true, render: (r) => r.kind === "change"
      ? <Badge tone={r.change.riskLevel === "critical" ? "danger" : r.change.riskLevel === "high" ? "warning" : r.change.riskLevel === "medium" ? "info" : r.change.riskLevel === "low" || r.change.riskLevel === null ? "muted" : "warning" /* unknown risk never looks low/benign */}>{changeRiskLabel(r.change.riskLevel)}</Badge>
      : "—" },
    { key: "requested-by", header: "Requested by", sortable: true,
      sortValue: (r) => r.kind === "change" ? (r.change.approval?.requestedBy ?? r.change.requesterId) : r.approval.requestedBy,
      render: (r) => r.kind === "change" ? (r.change.approval?.requestedBy ?? r.change.requesterId) : r.approval.requestedBy },
    { key: "expires", header: "Expires / deadline", sortable: true,
      sortValue: (r) => (r.kind === "change" ? r.change.approval?.expiresAt : r.approval.expiresAt) ?? "",
      render: (r) => formatDateTime(r.kind === "change" ? r.change.approval?.expiresAt : r.approval.expiresAt) },
    { key: "your-decision", header: "Your decision", render: (r) => blockReason(r) === null
      ? <Badge tone="warning">Awaiting you</Badge> : <Badge tone="muted">{blockReason(r)}</Badge> },
    { key: "actions", header: "Decide", render: (r) => {
      const block = blockReason(r);
      return (<span style={{ display: "flex", gap: 8 }}>
        <Button variant="primary" disabled={block !== null || busy} title={block ?? undefined} onClick={() => setDecideTarget({ row: r, decision: "approve" })}>Approve</Button>
        <Button variant="danger" disabled={block !== null || busy} title={block ?? undefined} onClick={() => setDecideTarget({ row: r, decision: "reject" })}>Reject</Button>
        <Button disabled={block !== null || busy} title={block ?? "Delegate your decider slot to another approver"} onClick={() => setDelegateTarget(r)}>Delegate</Button>
      </span>); } },
  ];

  const anyLoaded = loaded || genericLoaded;
  return (
    <PendingApprovalsWorkspace>
      <PageHeader drawingNo="MOL-PA-001" title="Pending approvals"
        description="One aggregate queue: change approvals plus generic problem, request and knowledge approvals, each labelled by kind. Eligibility and expiry are engine-computed; expired approvals are reconciled on load and never shown as pending. Self-approval is disabled (R1)."
        meta={<span>{anyLoaded
          ? `Showing ${rows.length} loaded pending approvals (${changes.filter((c) => c.approvalState === "pending").length} changes of ${total ?? "unknown"} engine total, latest 100 loaded; ${generic.length} generic, latest 200 loaded; search and filters cover loaded rows only)`
          : "Pending-approval total unknown until the queue loads"}</span>}
        actions={<Button onClick={() => void load()} disabled={loading}>Refresh</Button>} />
      <PendingApprovalsStaleBanner staleSince={loadGuard.staleSince} />
      <PendingApprovalsStaleBanner staleSince={genericGuard.staleSince} />
      <PendingApprovalsSecondary title="Queue scope — change + generic, loaded rows only">
        <p className="form-note" style={{ margin: 0 }}>
          Change approvals load the latest 100 with an engine total; generic approvals load the latest 200 with no engine total, so the generic total is unknown. A source that fails to load is shown unavailable below — never as an empty queue. Reading generic approvals needs {PERM_APPROVAL_READ} (or {PERM_APPROVAL_DECIDE}); deciding needs {PERM_APPROVAL_DECIDE} for generic and {PERM_CHANGE_APPROVE} for changes.
        </p>
      </PendingApprovalsSecondary>
      {approversUnavailable ? <p className="form-note" role="alert">Approver list unavailable — delegation candidates may be incomplete. This does not mean no approvers exist.</p> : null}
      {isDesignPreview ? <p className="form-note" role="note"><Badge tone="info">Design preview data — not real operational data</Badge></p> : null}
      {!canReadChanges && !canReadGeneric ? (
        <ErrorState title="You don't have permission to view approvals" description={`Your account has neither ${PERM_CHANGE_READ} nor ${PERM_APPROVAL_READ}.`} details={`Missing permission: ${PERM_APPROVAL_READ}`} />
      ) : loading && !anyLoaded ? (<><LoadingState label="Loading pending approvals…" /><Skeleton lines={4} label="Loading pending approvals" /></>) : (
        <>
          {changeError ? <ErrorState title="Change approvals unavailable" description="The change-approval source could not be loaded; generic approvals below are unaffected." details={safePendingApprovalError(changeError)} onRetry={() => void load()} /> : null}
          {genericError ? <ErrorState title="Generic approvals unavailable" description="The generic-approval source could not be loaded; change approvals below are unaffected." details={safePendingApprovalError(genericError)} onRetry={() => void load()} /> : null}
          {!canReadChanges ? <p className="form-note" role="alert">Change approvals hidden — your account lacks {PERM_CHANGE_READ}.</p> : null}
          {!canReadGeneric ? <p className="form-note" role="alert">Generic approvals hidden — your account lacks {PERM_APPROVAL_READ}.</p> : null}
          <p style={{ display: "flex", gap: 16, alignItems: "center" }}>
            <label><input type="checkbox" checked={onlyMine} onChange={(e) => setOnlyMine(e.target.checked)} /> Only approvals awaiting my decision</label>
            <span className="form-note">{rows.length} loaded pending approval{rows.length === 1 ? "" : "s"}{onlyMine ? ` · ${visible.length} of loaded awaiting your decision` : ""}</span>
          </p>
          <DataTable<Row> columns={columns} rows={visible} rowKey={(r) => r.key}
            searchPlaceholder="Search pending approvals"
            searchText={(r) => `${kindLabel(r)} ${label(r)} ${r.kind === "change" ? `${r.change.title} ${r.change.requesterId}` : r.approval.requestedBy}`}
            emptyTitle={onlyMine ? "Nothing awaiting your decision" : "No pending approvals"}
            emptyDescription={onlyMine ? "No loaded pending approval is waiting on you right now." : "No loaded approval is pending right now."} />
        </>
      )}
      {decideTarget ? <DecideDialog row={decideTarget.row} decision={decideTarget.decision} label={label(decideTarget.row)} kind={kindLabel(decideTarget.row)} onClose={() => setDecideTarget(null)} onSubmit={decide} /> : null}
      {delegateTarget ? <DelegateDialog row={delegateTarget} label={label(delegateTarget)} approvers={delegateTarget.kind === "change" ? approvers : genericApprovers} onClose={() => setDelegateTarget(null)} onSubmit={delegate} /> : null}
    </PendingApprovalsWorkspace>
  );
}

function DecideDialog({ row, decision, label, kind, onClose, onSubmit }: { row: Row; decision: "approve" | "reject"; label: string; kind: string; onClose: () => void; onSubmit: (reason: string) => void }) {
  const form = useForm<{ reason: string }>({
    initialValues: { reason: "" },
    fields: { reason: { label: "Reason", id: "decide-reason" } },
    validators: { reason: required("A reason is required for both approve and reject decisions.") },
    onSubmit: (v) => onSubmit(v.reason.trim()),
  });
  const expiresAt = row.kind === "change" ? row.change.approval?.expiresAt : row.approval.expiresAt;
  const version = row.kind === "change" ? row.change.approval?.version : row.approval.version;
  return (
    <Dialog title={`${decision === "approve" ? "Approve" : "Reject"} ${kind.toLowerCase()} approval`} onClose={onClose}>
      <p>{decision === "approve" ? "Approve" : "Reject"} {kind} {label}? The decision, your name and the reason are recorded and audited. If the approval changed since it was loaded, the engine refuses and you must reload.</p>
      <p className="form-note">{expiresAt ? `Expires ${formatDateTime(expiresAt)}` : "No expiry recorded"}{version ? ` · version ${version}` : ""}</p>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Textarea label="Reason" required hint="Required for both approve and reject." rows={3} {...form.fieldProps("reason")} />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>Cancel</Button>
          <Button variant={decision === "approve" ? "primary" : "danger"} type="submit" loading={form.isSubmitting}>{decision === "approve" ? "Approve" : "Reject"}</Button>
        </div>
      </form>
    </Dialog>
  );
}

function DelegateDialog({ row, label, approvers, onClose, onSubmit }: { row: Row; label: string; approvers: UserSummary[]; onClose: () => void; onSubmit: (delegateTo: string) => void }) {
  const username = getCurrentSession()?.username ?? "";
  const requester = row.kind === "change" ? row.change.requesterId : row.approval.requestedBy;
  const candidates = approvers.filter((u) => u.username !== username && u.username !== requester);
  const [delegateTo, setDelegateTo] = useState(candidates[0]?.username ?? "");
  const [localError, setLocalError] = useState<string | null>(null);
  return (
    <Dialog title="Delegate approval decision" onClose={onClose}>
      <p>Delegate your decider slot on {label} to another approver. Delegation decides nothing; delegation to the requester is refused by the engine, and a delegate must hold the decide permission.</p>
      {candidates.length === 0 ? <p className="field-error" role="alert">No eligible delegate is available.</p> : null}
      {localError ? <p className="field-error" role="alert">{localError}</p> : null}
      <Select id="delegate-to" label="Delegate to" value={delegateTo} onChange={(e) => setDelegateTo(e.target.value)}
        options={candidates.map((u) => ({ value: u.username, label: `${u.displayName} (${u.username})` }))} />
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>Cancel</Button>
        <Button variant="primary" disabled={candidates.length === 0} onClick={() => { if (!delegateTo) { setLocalError("Choose a delegate."); return; } onSubmit(delegateTo); }}>Delegate decision</Button>
      </div>
    </Dialog>
  );
}
