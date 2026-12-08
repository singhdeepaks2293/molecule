import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  Tabs,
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
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import {
  combineValidators,
  maxLength,
  required,
  useForm,
  useUnsavedChanges,
} from "../lib/forms";
import { navigate } from "../lib/router";
import type { ApiError } from "../../shared/ipc";
import {
  formatDateTime,
  fulfilmentTaskBlockedBy,
  fulfilmentTaskStateLabel,
  PERM_APPROVAL_DECIDE,
  PERM_REQUEST_READ,
  PERM_REQUEST_WRITE,
  PERM_RECORD_DELETE,
  REQUEST_ALLOWED_NEXT,
  requestActivityKindLabel,
  requestFulfilmentReady,
  requestStateLabel,
  type CatalogItem,
  type FulfilmentTask,
  type FulfilmentTaskState,
  type RequestActivity,
  type RequestLifecycleState,
  type ServiceRequest,
} from "../lib/itsmStep4";
import { step4Catalog, step4Requests } from "../lib/step4Api";
import { SlaStatusCard } from "../components/SlaStatus";
import { PERM_CHANGE_WRITE } from "../lib/itsm";
import type { ChangeRiskLevel, ChangeType } from "../../shared/ipc";
import {
  RequestsSecondary,
  RequestsStaleBanner,
  RequestsWorkspace,
  safeRequestError,
  useRequestsLoad,
} from "./RequestsWorkspace";

function stateTone(s: string): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (s) {
    case "submitted":
    case "triaged":
      return "info";
    case "awaiting-approval":
    case "approved":
    case "in-fulfilment":
      return "warning";
    case "fulfilled":
      return "ok";
    case "closed":
    case "cancelled":
      return "muted";
    case "rejected":
      return "danger";
    default:
      return "warning";
  }
}

/** Typed requested-field display. Secret-reference answers and
 *  answers whose catalog definition could not be loaded are never
 *  rendered raw — the type is what proves a value is safe to show. */
function requestedFieldDisplay(
  catalogItem: CatalogItem | null,
  key: string,
  value: unknown,
): { label: string; display: string } {
  const def = catalogItem?.formFields.find((f) => f.key === key);
  if (!def) {
    return {
      label: key,
      display: "Value recorded (field type unavailable — not shown)",
    };
  }
  if (def.type === "secret-reference") {
    return {
      label: def.label,
      display: "Secret reference recorded (name not shown)",
    };
  }
  let display: string;
  if (value === null || value === undefined || value === "") display = "—";
  else if (typeof value === "boolean") display = value ? "Yes" : "No";
  else if (Array.isArray(value)) display = value.map(String).join(", ");
  else if (typeof value === "object") display = "Value recorded (structured value not shown)";
  else display = String(value);
  return { label: def.label, display };
}

function taskTone(s: FulfilmentTaskState): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (s) {
    case "pending":
      return "info";
    case "in-progress":
      return "warning";
    case "done":
      return "ok";
    case "blocked":
      return "danger";
    case "skipped":
      return "muted";
  }
}

function ReasonForm({
  label,
  onClose,
  onSubmit,
  submitLabel,
}: {
  label: string;
  onClose: () => void;
  onSubmit: (reason: string) => void;
  submitLabel: string;
}) {
  const form = useForm<{ reason: string }>({
    initialValues: { reason: "" },
    fields: { reason: { label, id: "request-reason" } },
    validators: { reason: required("A reason is required.") },
    onSubmit: (v) => onSubmit(v.reason),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Textarea label={label} required rows={3} {...form.fieldProps("reason")} />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            {submitLabel}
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
    </>
  );
}

/** Fulfilment needs evidence (what was done + verification) — a
 *  bare reason is refused by the engine. */
function FulfilForm({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (evidence: string, reason: string) => void;
}) {
  const form = useForm<{ evidence: string; reason: string }>({
    initialValues: { evidence: "", reason: "" },
    fields: {
      evidence: { label: "Fulfilment evidence", id: "request-fulfil-evidence" },
      reason: { label: "Reason (optional)", id: "request-fulfil-reason" },
    },
    validators: {
      evidence: required("Fulfilment requires evidence — what was done, and verification where the catalog item requires it."),
    },
    onSubmit: (v) => onSubmit(v.evidence, v.reason),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Textarea label="Fulfilment evidence" required rows={4} {...form.fieldProps("evidence")} />
        <Textarea label="Reason (optional)" rows={2} {...form.fieldProps("reason")} />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Mark fulfilled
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
    </>
  );
}

/** The approval decision is taken on the approval instance — the
 *  only way a request reaches Approved or Rejected. */
function DecideForm({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (decision: "approve" | "reject", reason: string) => void;
}) {
  const form = useForm<{ decision: string; reason: string }>({
    initialValues: { decision: "approve", reason: "" },
    fields: {
      decision: { label: "Decision", id: "request-decision" },
      reason: { label: "Reason", id: "request-decision-reason" },
    },
    validators: { reason: required("A reason is required.") },
    onSubmit: (v) => onSubmit(v.decision as "approve" | "reject", v.reason),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Select
          label="Decision"
          required
          options={[
            { value: "approve", label: "Approve" },
            { value: "reject", label: "Reject" },
          ]}
          {...form.fieldProps("decision")}
        />
        <Textarea label="Reason" required rows={3} {...form.fieldProps("reason")} />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Record decision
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
    </>
  );
}

/** Create the change through the engine method (origin: request),
 *  not the in-app change prefill. */
function CreateChangeForm({
  request,
  onClose,
  onSubmit,
}: {
  request: ServiceRequest;
  onClose: () => void;
  onSubmit: (values: {
    title: string;
    description: string;
    changeType: ChangeType | "";
    riskLevel: ChangeRiskLevel | "";
  }) => void;
}) {
  const form = useForm<{
    title: string;
    description: string;
    changeType: string;
    riskLevel: string;
  }>({
    initialValues: {
      title: `Fulfil: ${request.title}`,
      description: request.description,
      changeType: "normal",
      riskLevel: "medium",
    },
    fields: {
      title: { label: "Change title", id: "request-change-title" },
      description: { label: "Description", id: "request-change-description" },
      changeType: { label: "Change type", id: "request-change-type" },
      riskLevel: { label: "Risk level", id: "request-change-risk" },
    },
    validators: {
      title: combineValidators(
        required("A title is required."),
        maxLength(200, "Title must be at most 200 characters."),
      ),
    },
    onSubmit: (v) =>
      onSubmit({
        title: v.title,
        description: v.description,
        changeType: (v.changeType || "") as ChangeType | "",
        riskLevel: (v.riskLevel || "") as ChangeRiskLevel | "",
      }),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <p className="form-note" role="note">
          The engine creates a draft change with origin “request” and sets
          this request&apos;s linked change. The request waits in
          fulfilment until the change is executed and verified.
        </p>
        <TextField label="Change title" required {...form.fieldProps("title")} />
        <Textarea label="Description" rows={3} {...form.fieldProps("description")} />
        <Select
          label="Change type"
          options={[
            { value: "normal", label: "Normal" },
            { value: "standard", label: "Standard" },
            { value: "emergency", label: "Emergency" },
          ]}
          {...form.fieldProps("changeType")}
        />
        <Select
          label="Risk level"
          options={[
            { value: "low", label: "Low" },
            { value: "medium", label: "Medium" },
            { value: "high", label: "High" },
            { value: "critical", label: "Critical" },
          ]}
          {...form.fieldProps("riskLevel")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Create change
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
    </>
  );
}

function DeleteRequestForm({
  request,
  onClose,
  onSubmit,
}: {
  request: ServiceRequest;
  onClose: () => void;
  onSubmit: (reason: string) => void;
}) {
  const form = useForm<{ reason: string; typed: string }>({
    initialValues: { reason: "", typed: "" },
    fields: {
      reason: { label: "Reason for deletion", id: "request-delete-reason" },
      typed: { label: `Type “${request.number}” to confirm`, id: "request-delete-typed" },
    },
    validators: {
      reason: required("A reason is required."),
      typed: (v) =>
        v.trim() === request.number ? undefined : `Type ${request.number} exactly to confirm deletion.`,
    },
    onSubmit: (v) => onSubmit(v.reason),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <p className="form-note" role="note">
          This soft-deletes the request record (it is excluded from lists
          and search). The number is never reused. Links and audit
          history are kept.
        </p>
        <Textarea label="Reason for deletion" required rows={3} {...form.fieldProps("reason")} />
        <TextField
          label={`Type “${request.number}” to confirm`}
          required
          placeholder={request.number}
          {...form.fieldProps("typed")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="danger" type="submit" loading={form.isSubmitting}>
            Delete request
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
    </>
  );
}

export function RequestDetailPage({ number }: { number: string }) {
  const { notify } = useToast();
  const [request, setRequest] = useState<ServiceRequest | null>(null);
  const [catalogItem, setCatalogItem] = useState<CatalogItem | null>(null);
  const [activities, setActivities] = useState<RequestActivity[]>([]);
  const [changeNumber, setChangeNumber] = useState<string | null>(null);
  const [incidentNumber, setIncidentNumber] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [action, setAction] = useState<string | null>(null);
  const [taskAction, setTaskAction] = useState<FulfilmentTask | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [busy, setBusy] = useState(false);
  const [tab, setTab] = useState("overview");
  const loadGuard = useRequestsLoad();
  const [unavailable, setUnavailable] = useState<string[]>([]);
  const [activityUnavailable, setActivityUnavailable] = useState(false);

  const canRead = isDesignPreview || hasPermission(PERM_REQUEST_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_REQUEST_WRITE);
  const canCreateChange =
    isDesignPreview ||
    (hasPermission(PERM_REQUEST_WRITE) && hasPermission(PERM_CHANGE_WRITE));
  const canDecide = isDesignPreview || hasPermission(PERM_APPROVAL_DECIDE);
  const canDelete = isDesignPreview || hasPermission(PERM_RECORD_DELETE);

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const res = await step4Requests.get(number);
    if (!res.ok) {
      // Refresh failure keeps the last-good request labelled stale;
      // first-load failure is unavailable, never an empty record.
      if (!loadGuard.fail(ticket)) setError(res.error);
      setLoading(false);
      return;
    }
    if (!loadGuard.succeed(ticket)) return;
    setError(null);
    setRequest(res.data);
    const missing: string[] = [];
    if (res.data.catalogItemId) {
      // Pinned schema: interpret answers with the exact catalog
      // version the request was ordered against, never the latest.
      // A missing/mismatched pinned version is unavailable, not a
      // silent substitution of a newer form definition.
      const pinned = res.data.catalogItemVersion;
      if (pinned == null) {
        setCatalogItem(null);
        missing.push("pinned catalog version");
      } else {
        const c = await step4Catalog.get(res.data.catalogItemId, pinned);
        if (c.ok && c.data.version === pinned) setCatalogItem(c.data);
        else {
          setCatalogItem(null);
          missing.push("pinned catalog version");
        }
      }
    }
    const actRes = await step4Requests.listActivities({ number });
    if (actRes.ok) {
      setActivities(actRes.data as RequestActivity[]);
      setActivityUnavailable(false);
    } else {
      // Keep any last-good entries, but mark the timeline
      // unavailable — never present it as empty/current.
      setActivityUnavailable(true);
      missing.push("activity timeline");
    }
    const api = getApi();
    if (res.data.linkedChangeId) {
      const r = await api.getChange(res.data.linkedChangeId);
      if (r.ok) setChangeNumber(r.data.number);
      else missing.push("linked change");
    }
    if (res.data.linkedIncidentId) {
      const r = await api.getIncident(res.data.linkedIncidentId);
      if (r.ok) setIncidentNumber(r.data.number);
      else missing.push("linked incident");
    }
    setUnavailable(missing);
    setLoading(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [number]);

  useEffect(() => {
    void load();
  }, [load]);

  const runMutation = async (
    label: string,
    call: () => Promise<{ ok: boolean; error?: ApiError }>,
  ): Promise<boolean> => {
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      setAction(null);
      setTaskAction(null);
      return true;
    }
    setBusy(true);
    const res = await call();
    setBusy(false);
    if (!res.ok) {
      if (res.error?.code === "CONFLICT") {
        notify(
          "error",
          "This request was modified since it was loaded. Reloading with the latest version — please retry.",
        );
        await load();
      } else {
        notify("error", safeRequestError(res.error));
      }
      return false;
    }
    notify("success", label);
    setAction(null);
    setTaskAction(null);
    await load();
    return true;
  };

  /* Lifecycle moves go through the dedicated engine methods, not
   *  the generic transition: triage (with an `uncatalogued` string description when
   *  the request has no catalog item), requestApproval (creates the
   *  approval instance AND moves to awaiting-approval),
   *  decideApproval (the ONLY way to approved/rejected),
   *  startFulfilment (materializes the fulfilment tasks from the
   *  catalog item — a plain transition would move the state without
   *  seeding them), fulfil (evidence is mandatory), close/reopen/
   *  cancel (reason is mandatory). */
  const doLifecycle = async (
    to: RequestLifecycleState,
    opts?: { reason?: string; fulfilmentEvidence?: string },
  ) => {
    if (!request) return;
    const base = { number: request.number, version: request.version };
    const label = `Request moved to ${requestStateLabel(to)}.`;
    switch (to) {
      case "triaged":
        await runMutation(label, () =>
          step4Requests.triage({
            ...base,
            reason: opts?.reason,
            uncatalogued: request.catalogItemId
              ? undefined
              : "Uncatalogued request triaged explicitly (no catalog item).",
          }),
        );
        return;
      case "fulfilled":
        await runMutation(label, () =>
          step4Requests.fulfil({
            ...base,
            fulfilmentEvidence: opts?.fulfilmentEvidence ?? "",
            reason: opts?.reason,
          }),
        );
        return;
      case "closed":
        await runMutation(label, () =>
          step4Requests.close({ ...base, reason: opts?.reason ?? "" }),
        );
        return;
      case "cancelled":
        await runMutation(label, () =>
          step4Requests.cancel({ ...base, reason: opts?.reason ?? "" }),
        );
        return;
      case "in-fulfilment":
        /* Reopen from fulfilled/closed (startFulfilment is the direct
         *  path from approved/triaged and is called from the button). */
        await runMutation(label, () =>
          step4Requests.reopen({ ...base, reason: opts?.reason ?? "" }),
        );
        return;
      default:
        await runMutation(label, () =>
          step4Requests.transition({ ...base, toState: to, reason: opts?.reason }),
        );
    }
  };

  /* Which next states are OFFERED. "approved"/"rejected" are never
   *  direct actions — the engine refuses them without an approval
   *  decision, so they are offered only as "Decide approval…" while
   *  an approval instance is pending. From triaged, a no-approval
   *  item starts fulfilment straight away (startFulfilment bypasses
   *  the allowed-next map); an approval-required item must request
   *  approval first, so awaiting-approval is hidden when the item
   *  does not require approval. */
  const pendingApproval =
    request?.approvalInstanceId != null && request?.approvalState === "pending";
  const nextStates = useMemo(() => {
    if (!request) return [] as RequestLifecycleState[];
    let offered = REQUEST_ALLOWED_NEXT[request.lifecycleState].filter(
      (st) => st !== "approved" && st !== "rejected",
    );
    if (request.lifecycleState === "triaged") {
      const approvalRequired = catalogItem?.approvalRequired ?? false;
      if (!approvalRequired) {
        offered = offered.filter((st) => st !== "awaiting-approval");
        offered = [...offered, "in-fulfilment"];
      }
    }
    return offered;
  }, [request, catalogItem]);
  const isTerminal =
    request?.lifecycleState === "closed" ||
    request?.lifecycleState === "cancelled" ||
    request?.lifecycleState === "rejected";

  if (!canRead && !isDesignPreview) {
    return (
      <RequestsWorkspace view="detail">
        <PageHeader drawingNo={number} title={`Request ${number}`} description="Request detail." />
        <ErrorState
          title="You don't have permission to view requests"
          description="Your account does not have the itsm.request:read permission."
          details="Missing permission: itsm.request:read"
        />
      </RequestsWorkspace>
    );
  }

  if ((loading && !request) || !request) {
    return (
      <RequestsWorkspace view="detail">
        <PageHeader drawingNo={number} title={`Request ${number}`} description="Loading request detail…" />
        {loading ? (
          <>
            <LoadingState label="Loading request…" />
            <Skeleton lines={6} label="Loading request" />
          </>
        ) : (
          <ErrorState
            title={
              error?.code === "PERMISSION_DENIED"
                ? "You don't have permission to view requests"
                : "Could not load request"
            }
            description={safeRequestError(error)}
            onRetry={() => void load()}
          />
        )}
      </RequestsWorkspace>
    );
  }

  const state = request.lifecycleState;
  const fulfilmentReady = requestFulfilmentReady(request);

  return (
    <RequestsWorkspace view="detail">
      <PageHeader drawingNo={number}
        title={`Request ${number}`}
        description={request.title}
        actions={
          <Button variant="secondary" onClick={() => navigate("/app/requests")}>
            Back to requests
          </Button>
        }
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}

      <RequestsStaleBanner staleSince={loadGuard.staleSince} />
      {unavailable.length > 0 ? (
        <p className="form-note" role="alert">
          Unavailable from the engine: {unavailable.join(", ")}. Those
          sections are not empty — they could not be loaded.
        </p>
      ) : null}
      <Card title="Lifecycle actions">
        {!canWrite ? (
          <p className="form-note">
            You have read-only access to this request (missing permission:
            itsm.request:write). Actions below are disabled.
          </p>
        ) : null}
        {isTerminal ? (
          <p className="form-note">
            This request is {requestStateLabel(state)} (terminal). No further
            lifecycle actions are available.
          </p>
        ) : null}
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          {nextStates.map((to) => {
            const blocked =
              to === "fulfilled" && !fulfilmentReady
                ? "Fulfilment requires every non-skipped task to be done first."
                : null;
            return (
              <Button
                key={to}
                variant={to === "cancelled" ? "danger" : "secondary"}
                disabled={!canWrite || busy || blocked !== null}
                title={
                  !canWrite
                    ? "Requires the itsm.request:write permission."
                    : blocked ?? undefined
                }
                onClick={() => {
                  /* requestApproval and startFulfilment take no reason
                   *  and are their own engine methods — call them
                   *  directly instead of opening the reason dialog. */
                  if (to === "awaiting-approval") {
                    void runMutation("Approval requested.", () =>
                      step4Requests.requestApproval({
                        number: request.number,
                        version: request.version,
                      }),
                    );
                    return;
                  }
                  if (to === "in-fulfilment" && (state === "approved" || state === "triaged")) {
                    void runMutation("Fulfilment started.", () =>
                      step4Requests.startFulfilment({
                        number: request.number,
                        version: request.version,
                      }),
                    );
                    return;
                  }
                  setAction(`transition:${to}`);
                }}
              >
                {to === "in-fulfilment" && state === "fulfilled" ? "Reopen…" : `${requestStateLabel(to)}…`}
              </Button>
            );
          })}
          {pendingApproval ? (
            <Button
              variant="primary"
              disabled={!canDecide || busy}
              title={
                !canDecide
                  ? "Requires the itsm.approval:decide permission (Approver role)."
                  : "Decide the pending approval on its approval instance — the only way this request reaches Approved or Rejected."
              }
              onClick={() => setAction("decide-approval")}
            >
              Decide approval…
            </Button>
          ) : null}
          <Button
            disabled={!canWrite || busy}
            title={!canWrite ? "Requires the itsm.request:write permission." : undefined}
            onClick={() => setAction("comment")}
          >
            Add comment…
          </Button>
          <Button
            variant="primary"
            disabled={
              !canCreateChange ||
              busy ||
              request.linkedChangeId != null ||
              (state !== "approved" && state !== "in-fulfilment")
            }
            title={
              !canCreateChange
                ? "Requires both itsm.request:write and itsm.change:write permissions."
                : request.linkedChangeId != null
                  ? "This request already has a linked change; creating another would replace the link."
                  : state !== "approved" && state !== "in-fulfilment"
                  ? "The engine creates a change from a request only once it is Approved or In fulfilment."
                  : "Create the change through the engine (origin: request) — it creates a draft change and links it to this request."
            }
            onClick={() => setAction("create-change")}
          >
            Create change…
          </Button>
          <Button
            variant="danger"
            disabled={!canDelete || busy}
            title={!canDelete ? "Requires the itsm.record:delete permission (Admin only)." : undefined}
            onClick={() => setConfirmDelete(true)}
          >
            Delete…
          </Button>
        </div>
        <p className="form-note" style={{ marginBottom: 0 }}>
          Only the legal next states from {requestStateLabel(state)} are
          offered as actions
          {nextStates.length > 0
            ? `: ${nextStates.map((s) => requestStateLabel(s)).join(", ")}.`
            : "."}{" "}
          {state === "in-fulfilment" && !fulfilmentReady
            ? "Fulfilment is blocked until every non-skipped task is done."
            : ""}
        </p>
      </Card>

      <div style={{ marginTop: 20 }}>
        <Tabs
          ariaLabel="Request sections"
          active={tab}
          onChange={setTab}
          tabs={[
            { id: "overview", label: "Overview" },
            { id: "tasks", label: `Fulfilment tasks (${request.fulfilmentTasks.length})` },
            { id: "approvals", label: "Approvals" },
            { id: "timeline", label: activityUnavailable ? "Timeline (unavailable)" : `Timeline (${activities.length})` },
          ]}
        />
      </div>

      {tab === "overview" ? (
        <div className="card-grid" style={{ marginTop: 20 }}>
          <Card title="Details">
            <dl className="kv-list">
              <div><dt>Number</dt><dd className="mono">{request.number}</dd></div>
              <div><dt>Title</dt><dd>{request.title}</dd></div>
              <div><dt>Description</dt><dd>{request.description || "—"}</dd></div>
              <div><dt>State</dt><dd><Badge tone={stateTone(state)}>{requestStateLabel(state)}</Badge></dd></div>
              <div>
                <dt>Catalog item</dt>
                <dd>
                  {request.requestType === "uncatalogued" ? (
                    <Badge tone="muted">Uncatalogued</Badge>
                  ) : request.catalogItemId ? (
                    <button type="button" className="link-button" onClick={() => navigate(`/app/catalog/${request.catalogItemId}`)}>
                      {catalogItem?.name ?? request.catalogItemId}
                      {request.catalogItemVersion ? ` (v${request.catalogItemVersion})` : ""}
                    </button>
                  ) : (
                    "—"
                  )}
                </dd>
              </div>
              <div><dt>Requested by date</dt><dd>{request.dueDate ? formatDateTime(request.dueDate) : "—"}</dd></div>
              <div><dt>Cost</dt><dd>{request.cost != null ? `${request.cost} ${request.costCurrency ?? ""}`.trim() : "Not priced"}</dd></div>
              <div><dt>Reopen count</dt><dd>{request.reopenCount}</dd></div>
            </dl>
          </Card>
          <Card title="People">
            <dl className="kv-list">
              <div><dt>Requester</dt><dd>{request.requesterId}</dd></div>
              <div><dt>Requested for</dt><dd>{request.requestedForId ?? "—"}</dd></div>
              <div><dt>Assignee</dt><dd>{request.assigneeId ?? "Unassigned"}</dd></div>
              <div><dt>Assignment group</dt><dd>{request.assignmentGroup ?? "—"}</dd></div>
              <div><dt>Created</dt><dd>{formatDateTime(request.createdAt)} by {request.createdBy}</dd></div>
              <div><dt>Updated</dt><dd>{formatDateTime(request.updatedAt)} by {request.updatedBy}</dd></div>
              {request.rejectedReason ? (<div><dt>Rejection reason</dt><dd>{request.rejectedReason}</dd></div>) : null}
              {request.closedReason ? (<div><dt>Closure reason</dt><dd>{request.closedReason}</dd></div>) : null}
              {request.cancelledReason ? (<div><dt>Cancellation reason</dt><dd>{request.cancelledReason}</dd></div>) : null}
              <div><dt>Fulfilled</dt><dd>{request.fulfilledAt ? formatDateTime(request.fulfilledAt) : "—"}</dd></div>
              <div><dt>Closed</dt><dd>{request.closedAt ? formatDateTime(request.closedAt) : "—"}</dd></div>
            </dl>
          </Card>
          <SlaStatusCard
            recordKind="request"
            status={{
              slaStatus: request.slaStatus ?? null,
              slaEvaluatedAt: request.slaEvaluatedAt ?? null,
              policyId: request.slaPolicyId ?? null,
              policyName: request.slaPolicyId ?? null,
              responseDueAt: request.responseDueAt ?? null,
              fulfilmentDueAt: request.fulfilmentDueAt ?? null,
              responseBreached: request.responseBreached,
              resolutionBreached: false,
              fulfilmentBreached: request.fulfilmentBreached,
              paused: request.slaPaused,
              totalPausedMinutes: request.totalPausedMinutes,
            }}
          />
          <RequestsSecondary title="Requested fields">
          <Card title="Requested fields">
            {Object.keys(request.requestedFields).length === 0 ? (
              <p className="form-note">No catalog form answers recorded.</p>
            ) : (
              <dl className="kv-list">
                {Object.entries(request.requestedFields).map(([key, value]) => {
                  const field = requestedFieldDisplay(catalogItem, key, value);
                  return (
                    <div key={key}>
                      <dt>{field.label}</dt>
                      <dd>{field.display}</dd>
                    </div>
                  );
                })}
              </dl>
            )}
            {request.fulfilmentEvidence ? (
              <>
                <h3>Fulfilment evidence</h3>
                <p>{request.fulfilmentEvidence}</p>
              </>
            ) : null}
          </Card>
          </RequestsSecondary>
          <Card title="Linked records">
            <dl className="kv-list">
              <div>
                <dt>Linked change</dt>
                <dd>
                  {request.linkedChangeId ? (
                    <button type="button" className="link-button mono" onClick={() => navigate(`/app/changes/${changeNumber ?? request.linkedChangeId}`)}>
                      {changeNumber ?? request.linkedChangeId}
                    </button>
                  ) : (
                    "None — use “Create change…” when this request needs a non-standard change."
                  )}
                </dd>
              </div>
              <div>
                <dt>Linked incident</dt>
                <dd>
                  {request.linkedIncidentId ? (
                    <button type="button" className="link-button mono" onClick={() => navigate(`/app/incidents/${incidentNumber ?? request.linkedIncidentId}`)}>
                      {incidentNumber ?? request.linkedIncidentId}
                    </button>
                  ) : (
                    "None"
                  )}
                </dd>
              </div>
              <div>
                <dt>Configuration items</dt>
                <dd>
                  {request.configurationItemIds.length === 0
                    ? "None"
                    : request.configurationItemIds.map((id) => (
                        <span key={id} style={{ marginRight: 8 }}>
                          <button type="button" className="link-button mono" onClick={() => navigate(`/app/cmdb/${id}`)}>
                            {id}
                          </button>
                        </span>
                      ))}
                </dd>
              </div>
            </dl>
          </Card>
        </div>
      ) : null}

      {tab === "tasks" ? (
        <div style={{ marginTop: 20 }}>
          <Card title="Fulfilment tasks">
            <p className="form-note" role="note">
              Tasks come from the catalog item and are materialized by
              Start fulfilment — the engine has no add-task method, so
              tasks cannot be invented here.
            </p>
            {request.fulfilmentTasks.length === 0 ? (
              <p className="form-note">
                No fulfilment tasks. Tasks are the execution: a request is
                not Fulfilled until every non-skipped task is done.
              </p>
            ) : (
              <ul>
                {[...request.fulfilmentTasks]
                  .sort((a, b) => a.position - b.position)
                  .map((task) => {
                    const blockers = fulfilmentTaskBlockedBy(task, request.fulfilmentTasks);
                    return (
                      <li key={task.id} style={{ marginBottom: 12 }}>
                        <strong>{task.position}. {task.title}</strong>{" "}
                        <Badge tone={taskTone(task.state)}>
                          {fulfilmentTaskStateLabel(task.state)}
                        </Badge>
                        {task.ownerId ? <span> — {task.ownerId}</span> : null}
                        {blockers.length > 0 ? (
                          <p className="form-note" role="note">
                            Blocked by: {blockers.map((b) => `${b.title} (${fulfilmentTaskStateLabel(b.state)})`).join(", ")}.
                          </p>
                        ) : null}
                        {task.evidence ? <p>Evidence: {task.evidence}</p> : null}
                        {task.skippedReason ? <p>Skipped: {task.skippedReason}</p> : null}
                        <div style={{ display: "flex", gap: 8, marginTop: 4 }}>
                          <Button
                            disabled={!canWrite || busy || task.state === "done" || blockers.length > 0}
                            title={
                              !canWrite
                                ? "Requires the itsm.request:write permission."
                                : blockers.length > 0
                                  ? "Blocked by unfinished dependencies."
                                  : task.state === "done"
                                    ? "Task is already done."
                                    : undefined
                            }
                            onClick={() => setTaskAction(task)}
                          >
                            Update…
                          </Button>
                        </div>
                      </li>
                    );
                  })}
              </ul>
            )}
            <p className="form-note">
              Fulfilment that needs a live device action Molecule cannot
              perform is a task with verification steps for a human
              operator, labelled as such — the record never claims a
              device was configured when it was not.
            </p>
          </Card>
        </div>
      ) : null}

      {tab === "approvals" ? (
        <div style={{ marginTop: 20 }}>
          <Card title="Approval">
            <dl className="kv-list">
              <div><dt>Approval state</dt><dd>{request.approvalState}</dd></div>
              <div><dt>Approval instance</dt><dd className="mono">{request.approvalInstanceId ?? "None — no approval instance was created for this request."}</dd></div>
            </dl>
            {request.approvalState === "awaiting-approval" || state === "awaiting-approval" ? (
              <p className="form-note">
                This request is waiting for an approval decision through the
                reusable approval service. The decision, decider and reason
                are recorded on the approval instance — the request itself
                carries no parallel approval logic.
              </p>
            ) : (
              <p className="form-note">
                No approval is pending. Catalog items that require approval
                route through Awaiting Approval; items that do not skip it
                entirely.
              </p>
            )}
          </Card>
        </div>
      ) : null}

      {tab === "timeline" ? (
        <div style={{ marginTop: 20 }}>
          <Card title="Activity timeline">
            {activityUnavailable ? (
              <p className="form-note" role="alert">
                Activity timeline unavailable — it could not be loaded from
                the engine, so it is not empty and any entries below are
                the last successful load, not current.
              </p>
            ) : null}
            {activities.length === 0 && !activityUnavailable ? (
              <p className="form-note">
                No timeline entries loaded. {isDesignPreview ? "Preview requests carry no activity history." : "Timeline entries appear here once the engine records activity for this request."}
              </p>
            ) : activities.length > 0 ? (
              <ul>
                {activities.map((a) => (
                  <li key={a.id}>
                    <strong>{requestActivityKindLabel(a.kind)}</strong> — {a.actor},{" "}
                    {formatDateTime(a.createdAt)}
                    {a.body ? <p>{a.body}</p> : null}
                  </li>
                ))}
              </ul>
            ) : null}
          </Card>
        </div>
      ) : null}

      {action?.startsWith("transition:") ? (
        <Dialog
          title={`Move to ${requestStateLabel(action.slice("transition:".length) as RequestLifecycleState)}`}
          onClose={() => setAction(null)}
        >
          {action.slice("transition:".length) === "fulfilled" ? (
            <FulfilForm
              onClose={() => setAction(null)}
              onSubmit={(evidence, reason) =>
                void doLifecycle("fulfilled", {
                  fulfilmentEvidence: evidence,
                  reason: reason || undefined,
                })
              }
            />
          ) : (
            <ReasonForm
              label="Reason"
              submitLabel={`Move to ${requestStateLabel(action.slice("transition:".length) as RequestLifecycleState)}`}
              onClose={() => setAction(null)}
              onSubmit={(reason) =>
                void doLifecycle(action.slice("transition:".length) as RequestLifecycleState, { reason })
              }
            />
          )}
        </Dialog>
      ) : null}

      {action === "decide-approval" && request.approvalInstanceId ? (
        <Dialog title="Decide approval" onClose={() => setAction(null)}>
          <DecideForm
            onClose={() => setAction(null)}
            onSubmit={async (decision, reason) => {
              await runMutation(
                decision === "approve" ? "Request approved." : "Request rejected.",
                async () => {
                  const ap = await getApi().getGenericApproval({ id: request.approvalInstanceId! });
                  if (!ap.ok) return ap;
                  return step4Requests.decideApproval({
                    approvalId: request.approvalInstanceId!,
                    decision,
                    reason,
                    expectedVersion: ap.data.version,
                  });
                },
              );
            }}
          />
        </Dialog>
      ) : null}

      {action === "create-change" ? (
        <Dialog title="Create change from this request" onClose={() => setAction(null)} size="large">
          <CreateChangeForm
            request={request}
            onClose={() => setAction(null)}
            onSubmit={async (values) => {
              const res = await step4Requests.createChange({
                number: request.number,
                version: request.version,
                title: values.title || undefined,
                description: values.description || undefined,
                changeType: values.changeType || undefined,
                riskLevel: values.riskLevel || undefined,
              });
              if (!res.ok) {
                notify("error", safeRequestError(res.error));
                return;
              }
              notify("success", `Change ${res.data.number} created from this request.`);
              setAction(null);
              navigate(`/app/changes/${res.data.number}`);
            }}
          />
        </Dialog>
      ) : null}

      {action === "comment" ? (
        <Dialog title="Add comment" onClose={() => setAction(null)}>
          <ReasonForm
            label="Comment"
            submitLabel="Add comment"
            onClose={() => setAction(null)}
            onSubmit={async (body) => {
              /* addComment needs the current version and returns the
               *  full request; there is no work-note method for
               *  requests — visibility is internal or
               *  requester-visible only. */
              await runMutation("Comment added.", () =>
                step4Requests.addComment({
                  number: request.number,
                  version: request.version,
                  body,
                  visibility: "internal",
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {taskAction ? (
        <Dialog title={`Update task: ${taskAction.title}`} onClose={() => setTaskAction(null)}>
          <TaskUpdateForm
            task={taskAction}
            onClose={() => setTaskAction(null)}
            onSubmit={async (state, evidence, reason) => {
              await runMutation("Fulfilment task updated.", () =>
                step4Requests.updateTask({
                  number: request!.number,
                  version: request!.version,
                  taskId: taskAction.id,
                  state,
                  evidence: evidence || undefined,
                  reason: reason || undefined,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {confirmDelete ? (
        <Dialog title={`Delete request ${request.number}?`} onClose={() => setConfirmDelete(false)}>
          <DeleteRequestForm
            request={request}
            onClose={() => setConfirmDelete(false)}
            onSubmit={(reason) => {
              setConfirmDelete(false);
              void runMutation(`Request ${request.number} deleted.`, () =>
                step4Requests.delete({ number: request.number, reason }),
              ).then((okResult) => {
                if (okResult) navigate("/app/requests");
              });
            }}
          />
        </Dialog>
      ) : null}
    </RequestsWorkspace>
  );
}

function TaskUpdateForm({
  task,
  onClose,
  onSubmit,
}: {
  task: FulfilmentTask;
  onClose: () => void;
  onSubmit: (state: FulfilmentTaskState, evidence: string, reason: string) => void;
}) {
  const [state, setState] = useState<FulfilmentTaskState>(task.state);
  const [evidence, setEvidence] = useState(task.evidence ?? "");
  const [skippedReason, setSkippedReason] = useState(task.skippedReason ?? "");
  const [localError, setLocalError] = useState<string | null>(null);
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        if (state === "done" && !evidence.trim()) {
          setLocalError("A done task needs fulfilment evidence — what was done, and how it was verified.");
          return;
        }
        if (state === "skipped" && !skippedReason.trim()) {
          setLocalError("A skipped task needs a reason.");
          return;
        }
        onSubmit(state, evidence, skippedReason);
      }}
      noValidate
    >
      {localError ? (
        <p className="field-error" role="alert">
          {localError}
        </p>
      ) : null}
      <Select
        id="task-state"
        label="State"
        required
        options={(
          ["pending", "in-progress", "done", "blocked", "skipped"] as FulfilmentTaskState[]
        ).map((s) => ({ value: s, label: fulfilmentTaskStateLabel(s) }))}
        value={state}
        onChange={(e) => setState(e.target.value as FulfilmentTaskState)}
      />
      <Textarea
        id="task-evidence"
        label="Evidence"
        hint="What was done, and for network tasks, verification — e.g. the port is up, the VLAN exists, the rule is in the firewall."
        rows={3}
        value={evidence}
        onChange={(e) => setEvidence(e.target.value)}
      />
      <Textarea
        id="task-skipped-reason"
        label="Skipped reason"
        hint="Required when the state is Skipped."
        rows={2}
        value={skippedReason}
        onChange={(e) => setSkippedReason(e.target.value)}
      />
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button variant="primary" type="submit">
          Update task
        </Button>
      </div>
    </form>
  );
}
