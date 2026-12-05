import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Tabs,
  Textarea,
  TextField,
  ValidationSummary,
} from "../components/primitives";
import {
  Dialog,
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, getCurrentSession, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import { required, useForm } from "../lib/forms";
import type { ApiError, Approval } from "../../shared/ipc";

const WORKFLOW_STATES = [
  "Draft",
  "Validation pending",
  "Validation passed",
  "Pending approval",
  "Approved",
  "Rejected",
  "Ready for execution",
  "Executing",
  "Verification",
  "Completed",
  "Failed",
  "Recovery required",
];

type ApprovalState = "pending" | "approved" | "rejected";

interface PendingApproval {
  id: string;
  change: string;
  requestedBy: string;
  requestedAt: string;
  state: ApprovalState;
  approver: string;
}

const PREVIEW_APPROVALS: PendingApproval[] = [
  {
    id: "appr-pv-0001",
    change: "Apply TACACS+ command authorization to preview-switch-01",
    requestedBy: "preview-neteng-1",
    requestedAt: "2026-11-30T08:30:00Z",
    state: "pending",
    approver: "preview-approver-1",
  },
  {
    id: "appr-pv-0002",
    change: "Rotate the RADIUS shared secret for preview-vpn-gateway-01",
    requestedBy: "preview-neteng-2",
    requestedAt: "2026-11-29T15:10:00Z",
    state: "pending",
    approver: "preview-approver-1",
  },
  {
    id: "appr-pv-0003",
    change: "Add preview-readonly-1 to the Read-Only role",
    requestedBy: "preview-admin",
    requestedAt: "2026-11-28T11:00:00Z",
    state: "pending",
    approver: "preview-approver-1",
  },
  {
    id: "appr-pv-0004",
    change: "Enable MFA requirement for Network Engineer/Operator role",
    requestedBy: "preview-admin",
    requestedAt: "2026-11-27T10:00:00Z",
    state: "approved",
    approver: "preview-approver-1",
  },
  {
    id: "appr-pv-0005",
    change: "Suspend preview-suspended-1 after failed logins",
    requestedBy: "preview-admin",
    requestedAt: "2026-11-25T13:20:00Z",
    state: "approved",
    approver: "preview-approver-1",
  },
  {
    id: "appr-pv-0006",
    change: "Open configure-terminal access for preview-neteng-2",
    requestedBy: "preview-neteng-2",
    requestedAt: "2026-11-26T09:45:00Z",
    state: "rejected",
    approver: "preview-approver-1",
  },
];

/** Row rendered by the table. Engine approvals map onto it: the engine
 *  `title` is the change, `decidedBy` is the approver (once decided),
 *  `createdAt` is when it was requested. */
function approvalToRow(a: Approval): PendingApproval {
  return {
    id: a.id,
    change: a.title,
    requestedBy: a.requestedBy,
    requestedAt: a.createdAt ?? "",
    state: a.status,
    approver: a.decidedBy ?? "—",
  };
}

const STATE_TONE: Record<ApprovalState, "warning" | "ok" | "danger"> = {
  pending: "warning",
  approved: "ok",
  rejected: "danger",
};

const TABS = [
  { id: "all", label: "All" },
  { id: "pending", label: "Pending" },
  { id: "approved", label: "Approved" },
  { id: "rejected", label: "Rejected" },
];

function formatDate(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
}

export function ApprovalsPage() {
  const { notify } = useToast();
  const [previewRows, setPreviewRows] = useState<PendingApproval[]>(
    isDesignPreview ? PREVIEW_APPROVALS : [],
  );
  const [realRows, setRealRows] = useState<PendingApproval[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [backendAvailable, setBackendAvailable] = useState(true);
  const [tab, setTab] = useState("all");
  const [requestOpen, setRequestOpen] = useState(false);
  const [decision, setDecision] = useState<
    { approval: PendingApproval; kind: "approve" | "reject" } | null
  >(null);

  /** Backend-driven permissions: the engine enforces both. */
  const canApprove = isDesignPreview || hasPermission("change:approve");
  const canRequest = isDesignPreview || hasPermission("aaa.apply:request");
  const ownUsername = getCurrentSession()?.username ?? "";

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, approvalsRes] = await Promise.all([
      api.getStatus(),
      api.listApprovals(),
    ]);
    if (!statusRes.ok) {
      setError(statusRes.error);
    } else {
      setBackendAvailable(statusRes.data.backendAvailable);
      if (!approvalsRes.ok) setError(approvalsRes.error);
      else setRealRows(approvalsRes.data.map(approvalToRow));
    }
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const rows = useMemo(() => {
    const source = isDesignPreview ? previewRows : realRows;
    if (tab === "all") return source;
    return source.filter((r) => r.state === tab);
  }, [previewRows, realRows, tab]);

  const requestForm = useForm({
    initialValues: { title: "", description: "" },
    fields: {
      title: { label: "Change title", id: "approval-title" },
      description: { label: "Description", id: "approval-description" },
    },
    validators: {
      title: required("A title is required."),
      description: required("A description is required."),
    },
    onSubmit: async (values) => {
      if (isDesignPreview) {
        setPreviewRows((prev) => [
          ...prev,
          {
            id: `appr-preview-${Date.now()}`,
            change: values.title,
            requestedBy: "design-preview",
            requestedAt: new Date().toISOString(),
            state: "pending",
            approver: "—",
          },
        ]);
        notify("success", "Preview only — no backend change was made");
        setRequestOpen(false);
        requestForm.resetForm();
        return;
      }
      const res = await getApi().requestApproval({
        title: values.title,
        description: values.description,
      });
      if (!res.ok) {
        notify("error", res.error.message);
        return;
      }
      notify("success", "Approval requested.");
      setRequestOpen(false);
      requestForm.resetForm();
      await load();
    },
  });

  const form = useForm({
    initialValues: { reason: "" },
    fields: { reason: { label: "Reason", id: "approval-reason" } },
    validators: { reason: required("A reason is required for the decision.") },
    onSubmit: async (values) => {
      if (!decision) return;
      if (isDesignPreview) {
        setPreviewRows((prev) =>
          prev.map((r) =>
            r.id === decision.approval.id
              ? {
                  ...r,
                  state: decision.kind === "approve" ? "approved" : "rejected",
                }
              : r,
          ),
        );
        notify(
          "success",
          `Preview only — ${decision.kind === "approve" ? "approval" : "rejection"} recorded for “${values.reason}” with no backend change`,
        );
        setDecision(null);
        form.resetForm();
        return;
      }
      const api = getApi();
      const res =
        decision.kind === "approve"
          ? await api.approveApproval({ id: decision.approval.id, reason: values.reason })
          : await api.rejectApproval({ id: decision.approval.id, reason: values.reason });
      if (!res.ok) {
        // Self-approval is refused by the engine; surface its message.
        notify("error", res.error.message);
        return;
      }
      notify(
        "success",
        `Change ${decision.kind === "approve" ? "approved" : "rejected"} by ${res.data.decidedBy ?? "you"}.`,
      );
      setDecision(null);
      form.resetForm();
      await load();
    },
  });

  const columns: Column<PendingApproval>[] = [
    { key: "change", header: "Change", className: "col-id", render: (r) => r.change },
    {
      key: "requestedBy",
      header: "Requested by",
      sortable: true,
      sortValue: (r) => r.requestedBy,
      render: (r) => <span className="mono">{r.requestedBy}</span>,
    },
    {
      key: "requestedAt",
      header: "Requested",
      sortable: true,
      sortValue: (r) => r.requestedAt,
      render: (r) => formatDate(r.requestedAt),
    },
    {
      key: "state",
      header: "State",
      render: (r) => <Badge tone={STATE_TONE[r.state]}>{r.state}</Badge>,
    },
    { key: "approver", header: "Approver", render: (r) => r.approver },
    {
      key: "actions",
      header: "Actions",
      render: (r) =>
        r.state === "pending" ? (
          <>
            <Button
              variant="primary"
              disabled={!canApprove || r.requestedBy === ownUsername}
              title={
                r.requestedBy === ownUsername
                  ? "You cannot approve your own request — the engine refuses self-approval."
                  : canApprove
                    ? undefined
                    : "Requires the change:approve permission."
              }
              onClick={() => {
                form.resetForm();
                setDecision({ approval: r, kind: "approve" });
              }}
            >
              Approve
            </Button>{" "}
            <Button
              variant="danger"
              disabled={!canApprove}
              title={canApprove ? undefined : "Requires the change:approve permission."}
              onClick={() => {
                form.resetForm();
                setDecision({ approval: r, kind: "reject" });
              }}
            >
              Reject
            </Button>
          </>
        ) : (
          <span className="form-note">Decided</span>
        ),
    },
  ];

  return (
    <div>
      <PageHeader
        drawingNo="MOL-AP-001"
        title="Approvals"
        description="Approval workflow for high-risk changes. Approval is a gate — it never executes a change by itself."
        meta={
          <span>
            {rows.length} in this view
          </span>
        }
        actions={
          <Button
            variant="primary"
            disabled={!canRequest}
            title={canRequest ? undefined : "Requires the aaa.apply:request permission."}
            onClick={() => {
              requestForm.resetForm();
              setRequestOpen(true);
            }}
          >
            Request approval
          </Button>
        }
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <p className="form-note" style={{ marginTop: 0, marginBottom: 16 }}>
        Approval never auto-executes a change: an approved change still waits
        for explicit execution. Self-approval is blocked by the engine — a
        requester can never approve their own change. Every decision needs a
        reason, recorded in the audit log with the approver and the time.
      </p>
      <div className="card-grid" style={{ marginBottom: 20 }}>
        <section className="card" aria-label="Workflow states">
          <div className="card-body">
            <h2 className="card-title" style={{ marginTop: 0 }}>Workflow states</h2>
            <ol className="timeline">
              {WORKFLOW_STATES.map((s) => (
                <li key={s}>{s}</li>
              ))}
            </ol>
          </div>
        </section>
        <Card title="Who can approve">
          <p style={{ marginTop: 0, lineHeight: 1.6 }}>
            Only users with the Approver role can approve a change, and a
            requester can never approve their own change — the backend blocks
            self-approval. Approval is recorded with the approver, the time,
            and the exact change that was approved.
          </p>
          <dl className="kv-list kv-list-stacked">
            <dt>Execution</dt>
            <dd>Separate from approval. An approved change waits for explicit execution.</dd>
            <dt>Verification</dt>
            <dd>After execution, the change is verified before the workflow completes.</dd>
            <dt>Recovery</dt>
            <dd>Failed verification moves the change to recovery, never to silent completion.</dd>
          </dl>
        </Card>
      </div>
      {loading ? (
        <>
          <LoadingState label="Loading approvals…" />
          <Skeleton lines={4} label="Loading approvals" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view approvals"
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "Approvals are unavailable"
                : "Could not load approvals"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account is not allowed to list approvals. Ask an administrator for access."
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "Approvals could not be loaded because the AAA engine is unavailable. It may have stopped — use Restart engine on the Service Health page and try again."
                : "Approvals could not be loaded."
          }
          details={error.message}
          onRetry={() => void load()}
        />
      ) : (
        <>
          {!isDesignPreview && !backendAvailable ? (
            <p className="form-note" role="note">
              The Rust AAA engine is unavailable, so no changes are waiting
              for approval. Install and configure the engine to run the
              approval workflow; you can check service status on the Health
              page.
            </p>
          ) : null}
          <Tabs tabs={TABS} active={tab} onChange={setTab} />
          <DataTable<PendingApproval>
            columns={columns}
            rows={rows}
            rowKey={(r) => r.id}
            searchPlaceholder="Search approvals"
            searchText={(r) => `${r.change} ${r.requestedBy} ${r.state} ${r.approver}`}
            emptyTitle={
              tab === "pending"
                ? "No changes pending approval"
                : tab === "all"
                  ? "No changes pending approval"
                  : `No ${tab} changes`
            }
            emptyDescription="No changes are waiting for approval. Approval requests are created by the Rust AAA engine workflow."
            filters={[
              {
                key: "requestedBy",
                label: "Requested by",
                options: [...new Set(rows.map((r) => r.requestedBy))].sort(),
                getValue: (r) => r.requestedBy,
              },
            ]}
            loading={false}
          />
        </>
      )}
      {requestOpen ? (
        <Dialog
          title="Request approval"
          onClose={() => {
            requestForm.resetForm();
            setRequestOpen(false);
          }}
        >
          <form onSubmit={requestForm.handleSubmit} noValidate>
            <ValidationSummary errors={requestForm.errorList} />
            <TextField
              label="Change title"
              required
              hint="A short title for the change needing approval."
              {...requestForm.fieldProps("title")}
            />
            <Textarea
              label="Description"
              required
              hint="What the change does and why it is needed."
              rows={4}
              {...requestForm.fieldProps("description")}
            />
            <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
              <Button
                type="button"
                onClick={() => {
                  requestForm.resetForm();
                  setRequestOpen(false);
                }}
              >
                Cancel
              </Button>
              <Button
                variant="primary"
                type="submit"
                loading={requestForm.isSubmitting}
              >
                Request approval
              </Button>
            </div>
          </form>
        </Dialog>
      ) : null}
      {decision ? (
        <Dialog
          title={
            decision.kind === "approve"
              ? "Approve change?"
              : "Reject change?"
          }
          onClose={() => {
            form.resetForm();
            setDecision(null);
          }}
        >
          <form onSubmit={form.handleSubmit} noValidate>
            <ValidationSummary errors={form.errorList} />
            <p style={{ marginTop: 0, lineHeight: 1.6 }}>
              {decision.approval.change}
              <br />
              Requested by {decision.approval.requestedBy} ·{" "}
              {formatDate(decision.approval.requestedAt)}
            </p>
            <p className="form-note">
              You cannot approve your own request — the Rust AAA engine
              enforces this.{" "}
              {isDesignPreview
                ? "Design preview: this records the decision on the preview rows only."
                : "The decision and its reason are recorded in the audit log."}
            </p>
            <Textarea
              label="Reason"
              required
              hint="Recorded with the decision in the audit log."
              {...form.fieldProps("reason")}
            />
            <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
              <Button
                type="button"
                onClick={() => {
                  form.resetForm();
                  setDecision(null);
                }}
              >
                Cancel
              </Button>
              <Button
                variant={decision.kind === "approve" ? "primary" : "danger"}
                type="submit"
                loading={form.isSubmitting}
              >
                {decision.kind === "approve" ? "Approve" : "Reject"}
              </Button>
            </div>
          </form>
        </Dialog>
      ) : null}
    </div>
  );
}
