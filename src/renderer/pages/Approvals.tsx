import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Badge,
  Button,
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
import type { ApiError, ApiResult, Approval } from "../../shared/ipc";
import {
  ApprovalsSecondary,
  ApprovalsStaleBanner,
  ApprovalsWorkspace,
  safeApprovalError,
} from "./ApprovalsWorkspace";

/**
 * Administration Approvals (#74). The engine stores AAA
 * approval gate records only — pending / approved /
 * rejected, with requester, decider, times, and reason.
 * There is no linked execution in this record: approving
 * never executes a change, and an approved record is not
 * proof anything was applied or verified. Distinct from
 * ITSM Pending Approvals and Studio approvals.
 *
 * Permissions (engine-enforced): listing needs
 * aaa.intent:read, requesting aaa.apply:request, deciding
 * change:approve; the requester can never decide their
 * own request (approve or reject).
 *
 * Each source (instance status, approvals) loads
 * independently: a failed refresh keeps last-good data
 * labelled stale and pauses requesting/deciding; a failed
 * first load is unavailable — never an empty queue or a
 * zero count. Unknown states stay unknown. Raw engine
 * error messages are never rendered.
 */

interface ApprovalRow {
  id: string;
  change: string;
  description: string;
  requestedBy: string;
  requestedAt: string | null;
  /** Engine status verbatim; anything outside
   *  pending/approved/rejected renders as unknown. */
  state: string;
  decidedBy: string | null;
  decidedAt: string | null;
  reason: string | null;
}

const PREVIEW_APPROVALS: ApprovalRow[] = [
  {
    id: "appr-pv-0001",
    change: "Apply TACACS+ command authorization to preview-switch-01",
    description: "Preview record.",
    requestedBy: "preview-neteng-1",
    requestedAt: "2026-11-30T08:30:00Z",
    state: "pending",
    decidedBy: null,
    decidedAt: null,
    reason: null,
  },
  {
    id: "appr-pv-0002",
    change: "Rotate the RADIUS shared secret for preview-vpn-gateway-01",
    description: "Preview record.",
    requestedBy: "preview-neteng-2",
    requestedAt: "2026-11-29T15:10:00Z",
    state: "pending",
    decidedBy: null,
    decidedAt: null,
    reason: null,
  },
  {
    id: "appr-pv-0004",
    change: "Enable MFA requirement for Network Engineer/Operator role",
    description: "Preview record.",
    requestedBy: "preview-admin",
    requestedAt: "2026-11-27T10:00:00Z",
    state: "approved",
    decidedBy: "preview-approver-1",
    decidedAt: "2026-11-27T12:00:00Z",
    reason: "Preview decision.",
  },
  {
    id: "appr-pv-0006",
    change: "Open configure-terminal access for preview-neteng-2",
    description: "Preview record.",
    requestedBy: "preview-neteng-2",
    requestedAt: "2026-11-26T09:45:00Z",
    state: "rejected",
    decidedBy: "preview-approver-1",
    decidedAt: "2026-11-26T11:00:00Z",
    reason: "Preview decision.",
  },
];

function approvalToRow(a: Approval): ApprovalRow {
  return {
    id: a.id,
    change: a.title,
    description: a.description ?? "",
    requestedBy: a.requestedBy,
    requestedAt: a.createdAt ?? null,
    state: a.status,
    decidedBy: a.decidedBy ?? null,
    decidedAt: a.decidedAt ?? null,
    reason: a.reason ?? null,
  };
}

const KNOWN_STATES = new Set(["pending", "approved", "rejected"]);

export function approvalStateLabel(state: string): string {
  if (!KNOWN_STATES.has(state)) return "Unknown state";
  return state.charAt(0).toUpperCase() + state.slice(1);
}

function StateBadge({ state }: { state: string }) {
  const tone =
    state === "approved"
      ? "ok"
      : state === "rejected"
        ? "danger"
        : "warning";
  return <Badge tone={tone}>{approvalStateLabel(state)}</Badge>;
}

const TABS = [
  { id: "all", label: "All" },
  { id: "pending", label: "Pending" },
  { id: "approved", label: "Approved" },
  { id: "rejected", label: "Rejected" },
];

function formatDate(value: string | null): string {
  if (!value) return "Not recorded";
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? "Unknown date" : date.toLocaleString();
}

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

const INVALID: ApiError = { code: "UNKNOWN", message: "Invalid approvals response" };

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

const isRecord = (d: any): d is Record<string, any> =>
  typeof d === "object" && d !== null && !Array.isArray(d);
const isArray = (d: any): d is any[] => Array.isArray(d);

export function ApprovalsPage() {
  const { notify } = useToast();
  const [previewRows, setPreviewRows] = useState<ApprovalRow[]>(
    isDesignPreview ? PREVIEW_APPROVALS : [],
  );
  const [status, setStatus] = useState<Source<Record<string, any>>>(emptySource);
  const [approvals, setApprovals] = useState<Source<Approval[]>>(emptySource);
  const [loading, setLoading] = useState(true);
  const [tab, setTab] = useState("all");
  const [requestOpen, setRequestOpen] = useState(false);
  const [decision, setDecision] = useState<
    { approval: ApprovalRow; kind: "approve" | "reject" } | null
  >(null);
  const ticketRef = useRef(0);

  /** Backend-driven permissions: the engine enforces all three. */
  const canRead = isDesignPreview || hasPermission("aaa.intent:read");
  const canApprove = isDesignPreview || hasPermission("change:approve");
  const canRequest = isDesignPreview || hasPermission("aaa.apply:request");
  const ownUsername = getCurrentSession()?.username ?? "";

  const load = useCallback(async () => {
    const ticket = ++ticketRef.current;
    setLoading(true);
    const api = getApi();
    const [statusRes, approvalsRes] = await Promise.all([
      api.getStatus(),
      api.listApprovals(),
    ]);
    if (ticket !== ticketRef.current) return;
    setStatus((prev) => applySource(prev, statusRes, isRecord));
    setApprovals((prev) => applySource(prev, approvalsRes, isArray));
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const backendAvailable = status.data?.backendAvailable === true;
  const stale = [
    ...(status.staleSince
      ? [{ label: "instance status", since: status.staleSince }]
      : []),
    ...(approvals.staleSince
      ? [{ label: "approvals", since: approvals.staleSince }]
      : []),
  ];
  const anyStale = stale.length > 0;
  /** Never request or decide on data that may no longer be
   *  current — a stale pending row may already be decided. */
  const mutationsPaused = !isDesignPreview && (anyStale || loading);

  const allRows = useMemo(
    () =>
      isDesignPreview
        ? previewRows
        : (approvals.data ?? []).map(approvalToRow),
    [previewRows, approvals.data],
  );
  const rows = useMemo(() => {
    if (tab === "all") return allRows;
    return allRows.filter((r) => r.state === tab);
  }, [allRows, tab]);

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
            description: values.description,
            requestedBy: "design-preview",
            requestedAt: new Date().toISOString(),
            state: "pending",
            decidedBy: null,
            decidedAt: null,
            reason: null,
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
        notify("error", safeApprovalError(res.error));
        return;
      }
      notify("success", "Approval requested — a pending gate record was created; nothing was executed.");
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
                  decidedBy: "design-preview",
                  decidedAt: new Date().toISOString(),
                  reason: values.reason,
                }
              : r,
          ),
        );
        notify(
          "success",
          `Preview only — ${decision.kind === "approve" ? "approval" : "rejection"} recorded on the preview rows with no backend change`,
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
        notify("error", safeApprovalError(res.error));
        return;
      }
      notify(
        "success",
        `Decision recorded: ${decision.kind === "approve" ? "approved" : "rejected"}${res.data.decidedBy ? ` by ${res.data.decidedBy}` : ""}. Approval alone executes nothing.`,
      );
      setDecision(null);
      form.resetForm();
      await load();
    },
  });

  const columns: Column<ApprovalRow>[] = [
    {
      key: "change",
      header: "Change",
      className: "col-id",
      render: (r) => (
        <>
          {r.change}
          {r.description ? (
            <div className="form-note">{r.description}</div>
          ) : null}
        </>
      ),
    },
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
      sortValue: (r) => r.requestedAt ?? "",
      render: (r) => formatDate(r.requestedAt),
    },
    {
      key: "state",
      header: "State",
      render: (r) => <StateBadge state={r.state} />,
    },
    {
      key: "decidedBy",
      header: "Decided by",
      render: (r) =>
        r.state === "pending"
          ? "Not decided"
          : (r.decidedBy ?? "Not recorded"),
    },
    {
      key: "decidedAt",
      header: "Decided",
      sortable: true,
      sortValue: (r) => r.decidedAt ?? "",
      render: (r) =>
        r.state === "pending" ? "Not decided" : formatDate(r.decidedAt),
    },
    {
      key: "reason",
      header: "Decision reason",
      render: (r) =>
        r.state === "pending"
          ? "Not decided"
          : r.reason
            ? r.reason
            : "Not recorded",
    },
    {
      key: "actions",
      header: "Actions",
      render: (r) => {
        if (!KNOWN_STATES.has(r.state)) {
          return (
            <span className="form-note">
              No decision offered — unknown state
            </span>
          );
        }
        if (r.state !== "pending") {
          return <span className="form-note">Decided</span>;
        }
        const own = r.requestedBy === ownUsername && ownUsername !== "";
        const disabled = !canApprove || own || mutationsPaused;
        const title = own
          ? "You cannot decide your own request — the engine refuses self-approval and self-rejection."
          : !canApprove
            ? "Requires the change:approve permission."
            : mutationsPaused
              ? "Paused until a refresh succeeds — this row may already be decided."
              : undefined;
        return (
          <>
            <Button
              variant="primary"
              disabled={disabled}
              title={title}
              onClick={() => {
                form.resetForm();
                setDecision({ approval: r, kind: "approve" });
              }}
            >
              Approve
            </Button>{" "}
            <Button
              variant="danger"
              disabled={disabled}
              title={title}
              onClick={() => {
                form.resetForm();
                setDecision({ approval: r, kind: "reject" });
              }}
            >
              Reject
            </Button>
          </>
        );
      },
    },
  ];

  const countMeta = isDesignPreview
    ? `${rows.length} preview rows in this view`
    : approvals.hasLoaded
      ? `${rows.length} in this view · ${allRows.length} loaded`
      : "Count unknown — approvals not loaded";

  return (
    <ApprovalsWorkspace>
      <PageHeader
        drawingNo="MOL-AP-001"
        title="Approvals"
        description="AAA approval gate records for high-risk changes. Approval is a gate — it never executes a change by itself."
        meta={<span>{countMeta}</span>}
        actions={
          <>
            <Button disabled={loading} onClick={() => void load()}>
              {loading ? "Refreshing…" : "Refresh"}
            </Button>{" "}
            <Button
              variant="primary"
              disabled={!canRequest || mutationsPaused}
              title={
                !canRequest
                  ? "Requires the aaa.apply:request permission."
                  : mutationsPaused
                    ? "Paused until a refresh succeeds."
                    : undefined
              }
              onClick={() => {
                requestForm.resetForm();
                setRequestOpen(true);
              }}
            >
              Request approval
            </Button>
          </>
        }
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <ApprovalsStaleBanner stale={stale} />
      {!isDesignPreview && !canRead ? (
        <p className="form-note" role="note">
          Listing approvals requires the aaa.intent:read permission;
          requesting requires aaa.apply:request and deciding requires
          change:approve. The engine enforces all three.
        </p>
      ) : null}
      {status.error && !status.hasLoaded && !isDesignPreview ? (
        <ErrorState
          title="Instance status unavailable"
          description="Instance status could not be loaded — that is unavailable, not proof the queue is empty or the backend is healthy."
          details={safeApprovalError(status.error)}
          onRetry={() => void load()}
        />
      ) : status.hasLoaded && !backendAvailable && !isDesignPreview ? (
        <p className="form-note" role="alert">
          The Rust AAA engine is reported unavailable, so the records
          below cannot be assumed current — that is not proof that no
          changes are waiting for approval. Check Service Health, then
          refresh.
        </p>
      ) : null}

      {loading && !approvals.hasLoaded && !isDesignPreview ? (
        <>
          <LoadingState label="Loading approvals…" />
          <Skeleton lines={4} label="Loading approvals" />
        </>
      ) : approvals.error && !approvals.hasLoaded && !isDesignPreview ? (
        <ErrorState
          title={
            approvals.error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view approvals"
              : "Approvals unavailable"
          }
          description={
            approvals.error.code === "PERMISSION_DENIED"
              ? "Listing approvals requires the aaa.intent:read permission. Ask an administrator for access. This is unavailable — not an empty queue."
              : "Approvals could not be loaded — unavailable, not an empty queue or a zero count."
          }
          details={safeApprovalError(approvals.error)}
          onRetry={() => void load()}
        />
      ) : (
        <>
          <Tabs tabs={TABS} active={tab} onChange={setTab} />
          <DataTable<ApprovalRow>
            columns={columns}
            rows={rows}
            rowKey={(r) => r.id}
            searchPlaceholder="Search approvals"
            searchText={(r) =>
              `${r.change} ${r.description} ${r.requestedBy} ${r.state} ${r.decidedBy ?? ""} ${r.reason ?? ""}`
            }
            emptyTitle={
              tab === "pending"
                ? "No pending approval records loaded"
                : tab === "all"
                  ? "No approval records loaded"
                  : `No ${tab} approval records loaded`
            }
            emptyDescription="The engine returned no records for this view. An empty view after a successful load is the only empty reading — a failed load shows unavailable instead."
            filters={[
              {
                key: "requestedBy",
                label: "Requested by",
                options: [...new Set(allRows.map((r) => r.requestedBy))].sort(),
                getValue: (r) => r.requestedBy,
              },
            ]}
            loading={false}
          />
        </>
      )}

      <ApprovalsSecondary title="What approval does and does not do">
        <p style={{ marginTop: 0, lineHeight: 1.6 }}>
          A record here has exactly three states — pending, approved,
          rejected. Approving records who decided, when, and why; it
          does not execute, apply, verify, or recover any change, and
          this record carries no linked execution to check. An
          approved record is evidence of a decision, never proof a
          change happened. Execution, where it exists, is a separate
          explicit act in its own workflow.
        </p>
        <p style={{ lineHeight: 1.6 }}>
          This AAA gate is distinct from ITSM Pending Approvals and
          Automation Studio approvals: deciding a record here decides
          nothing in those queues, and vice versa.
        </p>
      </ApprovalsSecondary>

      <ApprovalsSecondary title="Who can request and decide">
        <dl className="kv-list kv-list-stacked">
          <dt>List</dt>
          <dd>Requires aaa.intent:read.</dd>
          <dt>Request</dt>
          <dd>
            Requires aaa.apply:request. Requesting creates a pending
            gate record only — nothing is executed.
          </dd>
          <dt>Decide</dt>
          <dd>
            Requires change:approve, plus a reason recorded with the
            decision. The requester can never decide their own
            request — the engine refuses self-approval and
            self-rejection alike, and an already-decided record
            cannot be decided again.
          </dd>
        </dl>
      </ApprovalsSecondary>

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
            <p className="form-note" style={{ marginTop: 0 }}>
              This creates a pending gate record only. It does not
              execute the change, and approval later will not execute
              it either.
            </p>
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
              This records your decision and reason on the gate record
              only — it does not execute the change. You cannot decide
              your own request; the engine enforces this.{" "}
              {isDesignPreview
                ? "Design preview: this records the decision on the preview rows only."
                : "An already-decided record cannot be decided again."}
            </p>
            <Textarea
              label="Reason"
              required
              hint="Recorded with the decision."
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
    </ApprovalsWorkspace>
  );
}
