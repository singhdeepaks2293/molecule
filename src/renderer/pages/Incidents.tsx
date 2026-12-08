import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Badge,
  Button,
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
import { DataTable, type Column } from "../components/Table";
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
import type { ApiError, Incident, Role, UserSummary } from "../../shared/ipc";
import {
  IncidentsSecondary,
  IncidentsStaleBanner,
  IncidentsWorkspace,
  safeIncidentError,
  useIncidentsLoad,
} from "./IncidentsWorkspace";
import {
  INCIDENT_CATEGORIES,
  INCIDENT_PRIORITIES,
  INCIDENT_STATES,
  PERM_INCIDENT_READ,
  PERM_INCIDENT_WRITE,
  assignableUsers,
  derivePriority,
  formatDateTime,
  PREVIEW_INCIDENTS,
  stateLabel,
} from "../lib/itsm";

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

/** Unknown lifecycle/priority values stay unknown — never guessed
 *  as a known state or a benign priority. */
function stateDisplay(s: string): string {
  return (INCIDENT_STATES as string[]).includes(s)
    ? stateLabel(s as Incident["lifecycleState"])
    : "Unknown state";
}
function priorityDisplay(p: string): string {
  return (INCIDENT_PRIORITIES as string[]).includes(p) ? p : "Unknown priority";
}

type CreateFormValues = {
  title: string;
  description: string;
  category: string;
  impact: string;
  urgency: string;
  subcategory: string;
  service: string;
  assigneeId: string;
  assignmentGroup: string;
  reportedForId: string;
  tags: string;
};

function CreateIncidentForm({
  assignable,
  allUsers,
  onClose,
  onSubmit,
}: {
  assignable: UserSummary[];
  allUsers: UserSummary[];
  onClose: () => void;
  onSubmit: (values: CreateFormValues) => void;
}) {
  const form = useForm<CreateFormValues>({
    initialValues: {
      title: "",
      description: "",
      category: "network.device-down",
      impact: "2",
      urgency: "2",
      subcategory: "",
      service: "",
      assigneeId: "",
      assignmentGroup: "",
      reportedForId: "",
      tags: "",
    },
    fields: {
      title: { label: "Title", id: "incident-title" },
      description: { label: "Description", id: "incident-description" },
      category: { label: "Category", id: "incident-category" },
      impact: { label: "Impact", id: "incident-impact" },
      urgency: { label: "Urgency", id: "incident-urgency" },
      subcategory: { label: "Subcategory", id: "incident-subcategory" },
      service: { label: "Affected service", id: "incident-service" },
      assigneeId: { label: "Assignee", id: "incident-assignee" },
      assignmentGroup: { label: "Assignment group", id: "incident-group" },
      reportedForId: { label: "Reported for", id: "incident-reported-for" },
      tags: { label: "Tags", id: "incident-tags" },
    },
    validators: {
      title: combineValidators(
        required("A title is required."),
        maxLength(200, "Title must be at most 200 characters."),
      ),
      description: required("A description is required."),
      category: required("A category is required."),
      impact: required("Impact is required."),
      urgency: required("Urgency is required."),
    },
    onSubmit,
  });
  const unsaved = useUnsavedChanges(form.dirty);
  const requestClose = () => unsaved.requestLeave(onClose);
  const derived = derivePriority(
    Number(form.values.impact) || 2,
    Number(form.values.urgency) || 2,
  );

  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <TextField
          label="Title"
          required
          hint="Short summary of the incident (at most 200 characters)."
          {...form.fieldProps("title")}
        />
        <Textarea
          label="Description"
          required
          hint="What happened, what is affected, and what has been tried so far."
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
          Priority is derived by the engine from impact × urgency — it
          cannot be typed in. With this impact and urgency the derived
          priority is <strong>{derived}</strong>.
        </p>
        <TextField
          label="Subcategory"
          hint="Optional free-text subcategory (at most 100 characters)."
          {...form.fieldProps("subcategory")}
        />
        <TextField
          label="Affected service"
          hint="Optional free-text service name (at most 100 characters)."
          {...form.fieldProps("service")}
        />
        <Select
          label="Assignee"
          placeholder="Unassigned"
          options={assignable.map((u) => ({
            value: u.username,
            label: `${u.displayName} (${u.username})`,
          }))}
          hint="Only active users holding itsm.incident:write can be assigned — the engine enforces this."
          {...form.fieldProps("assigneeId")}
        />
        <TextField
          label="Assignment group"
          hint="Optional group name (at most 100 characters)."
          {...form.fieldProps("assignmentGroup")}
        />
        <Select
          label="Reported for"
          placeholder="Reporter (self)"
          options={allUsers.map((u) => ({
            value: u.username,
            label: `${u.displayName} (${u.username})`,
          }))}
          hint="Optional: the person this was reported for. Defaults to you."
          {...form.fieldProps("reportedForId")}
        />
        <TextField
          label="Tags"
          hint="Optional comma-separated tags."
          {...form.fieldProps("tags")}
        />
        <p className="form-note">
          {isDesignPreview
            ? "Design preview: creating adds a preview row only. No backend change is made."
            : "Creating an incident writes a real record to the ITSM engine and emits an outbox event."}
        </p>
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={requestClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Create incident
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

export function IncidentsPage() {
  const { notify } = useToast();
  const [realRows, setRealRows] = useState<Incident[]>([]);
  const [previewRows, setPreviewRows] = useState<Incident[]>(
    isDesignPreview ? PREVIEW_INCIDENTS : [],
  );
  const [users, setUsers] = useState<UserSummary[]>([]);
  const [roles, setRoles] = useState<Role[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [total, setTotal] = useState<number | null>(null);
  const loadGuard = useIncidentsLoad();
  const [selectedKeys, setSelectedKeys] = useState<string[]>([]);

  const canRead = isDesignPreview || hasPermission(PERM_INCIDENT_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_INCIDENT_WRITE);
  const rows = isDesignPreview ? previewRows : realRows;
  const assignable = useMemo(
    () => assignableUsers(users, roles),
    [users, roles],
  );

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const api = getApi();
    const res = await api.listIncidents({ limit: 100 });
    if (!res.ok) {
      // Failed refresh keeps last-good rows labelled stale; only a
      // first-load failure is unavailable (never an empty ledger).
      if (!loadGuard.fail(ticket)) setError(res.error);
      setLoading(false);
      return;
    }
    if (!loadGuard.succeed(ticket)) return;
    setError(null);
    setRealRows(res.data.incidents);
    setTotal(res.data.total);
    // User/role lists only narrow the assignee picker; a failure here
    // must not fail the incident list.
    const [usersRes, rolesRes] = await Promise.all([
      api.listUsers(),
      api.listRoles(),
    ]);
    if (usersRes.ok) setUsers(usersRes.data);
    if (rolesRes.ok) setRoles(rolesRes.data);
    setLoading(false);
  }, [loadGuard]);

  useEffect(() => {
    void load();
  }, [load]);

  const submitCreate = async (values: CreateFormValues) => {
    const tags = values.tags
      .split(",")
      .map((t) => t.trim())
      .filter(Boolean);
    if (isDesignPreview) {
      const now = new Date().toISOString();
      const number = `INC-${String(previewRows.length + 1).padStart(6, "0")}`;
      setPreviewRows((prev) => [
        {
          ...PREVIEW_INCIDENTS[0],
          id: `preview-inc-${prev.length + 1}`,
          number,
          title: values.title,
          description: values.description,
          category: values.category as Incident["category"],
          impact: Number(values.impact),
          urgency: Number(values.urgency),
          priority: derivePriority(Number(values.impact), Number(values.urgency)),
          effectivePriority: derivePriority(Number(values.impact), Number(values.urgency)),
          assigneeId: values.assigneeId || null,
          assignmentGroup: values.assignmentGroup || null,
          lifecycleState: "new",
          tags,
          createdAt: now,
          updatedAt: now,
        },
        ...prev,
      ]);
      notify("success", "Preview only — no backend change was made");
      setDialogOpen(false);
      navigate(`/app/incidents/${number}`);
      return;
    }
    const api = getApi();
    const res = await api.createIncident({
      title: values.title.trim(),
      description: values.description.trim(),
      category: values.category as Incident["category"],
      impact: Number(values.impact),
      urgency: Number(values.urgency),
      subcategory: values.subcategory.trim() || undefined,
      service: values.service.trim() || undefined,
      assigneeId: values.assigneeId || undefined,
      assignmentGroup: values.assignmentGroup.trim() || undefined,
      reportedForId: values.reportedForId || undefined,
      tags: tags.length > 0 ? tags : undefined,
      source: "ui",
    });
    if (!res.ok) {
      notify("error", safeIncidentError(res.error));
      return;
    }
    notify("success", `Incident ${res.data.number} created.`);
    setDialogOpen(false);
    navigate(`/app/incidents/${res.data.number}`);
  };

  const assigneeOptions = useMemo(() => {
    const values = new Set<string>();
    rows.forEach((r) => {
      if (r.assigneeId) values.add(r.assigneeId);
    });
    return [...values].sort();
  }, [rows]);

  const columns: Column<Incident>[] = [
    {
      key: "number",
      header: "Number",
      sortable: true,
      sortValue: (r) => r.number,
      render: (r) => (
        <button
          type="button"
          className="link-button mono"
          onClick={() => navigate(`/app/incidents/${r.number}`)}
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
      key: "state",
      header: "State",
      sortable: true,
      sortValue: (r) => r.lifecycleState,
      render: (r) => (
        <Badge tone={stateTone(r.lifecycleState)}>
          {stateDisplay(r.lifecycleState)}
        </Badge>
      ),
    },
    {
      key: "priority",
      header: "Priority",
      sortable: true,
      sortValue: (r) => priorityRankValue(r.effectivePriority),
      render: (r) => (
        <Badge tone={priorityTone(r.effectivePriority)}>
          {priorityDisplay(r.effectivePriority)}
          {r.priorityOverride ? " (override)" : ""}
        </Badge>
      ),
    },
    {
      key: "category",
      header: "Category",
      sortable: true,
      sortValue: (r) => r.category,
      hideable: true,
      render: (r) => <span className="mono">{r.category}</span>,
    },
    {
      key: "assignee",
      header: "Assignee",
      sortable: true,
      sortValue: (r) => r.assigneeId ?? "",
      render: (r) => r.assigneeId ?? r.assignmentGroup ?? "Unassigned",
    },
    {
      key: "created",
      header: "Created",
      sortable: true,
      sortValue: (r) => r.createdAt,
      hideable: true,
      render: (r) => formatDateTime(r.createdAt),
    },
    {
      key: "updated",
      header: "Updated",
      sortable: true,
      sortValue: (r) => r.updatedAt,
      hideable: true,
      render: (r) => formatDateTime(r.updatedAt),
    },
  ];

  return (
    <IncidentsWorkspace view="ledger">
      <PageHeader drawingNo="MOL-IN-001"
        title="Incidents"
        description="Native incident records managed by the Molecule ITSM engine. Incidents only — changes, problems, requests and CMDB arrive in later steps."
        actions={
          <>
          <Button onClick={() => void load()} loading={loading}>
            Refresh
          </Button>
          <Button
            variant="primary"
            disabled={!canWrite}
            title={
              canWrite
                ? undefined
                : "Requires the itsm.incident:write permission."
            }
            onClick={() => setDialogOpen(true)}
          >
            New incident
          </Button>
          </>
        }
      />
      <IncidentsStaleBanner staleSince={loadGuard.staleSince} />
      <p className="form-note" role="note">
        {isDesignPreview
          ? `${rows.length} preview record${rows.length === 1 ? "" : "s"} shown.`
          : total === null
            ? "Incident total unknown until the ledger loads successfully."
            : `Showing ${rows.length} of ${total} incident${total === 1 ? "" : "s"} (latest 100 loaded; search, filters and sorting cover loaded rows only).`}
      </p>
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      {!canRead && !isDesignPreview ? (
        <ErrorState
          title="You don't have permission to view incidents"
          description="Your account does not have the itsm.incident:read permission. In Step 2, Approvers hold no ITSM permission, so they cannot read incidents yet — this is a known open item awaiting a user decision."
          details="Missing permission: itsm.incident:read"
        />
      ) : loading && rows.length === 0 && !loadGuard.staleSince ? (
        <>
          <LoadingState label="Loading incidents…" />
          <Skeleton lines={4} label="Loading incidents" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view incidents"
              : "Could not load incidents"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account does not have the itsm.incident:read permission. In Step 2, Approvers hold no ITSM permission, so they cannot read incidents yet."
              : "The incident list could not be loaded."
          }
          details={safeIncidentError(error)}
          onRetry={() => void load()}
        />
      ) : (
        <DataTable<Incident>
          columns={columns}
          rows={rows}
          rowKey={(r) => r.number}
          searchPlaceholder="Search incidents"
          searchText={(r) =>
            `${r.number} ${r.title} ${r.category} ${r.assigneeId ?? ""} ${r.assignmentGroup ?? ""}`
          }
          emptyTitle="No incidents yet"
          emptyDescription="No incident records exist yet. Create the first one to start tracking an outage or disruption."
          emptyAction={
            canWrite ? (
              <Button variant="primary" onClick={() => setDialogOpen(true)}>
                New incident
              </Button>
            ) : undefined
          }
          filters={[
            {
              key: "state",
              label: "State",
              options: INCIDENT_STATES.map((s) => ({
                value: s,
                label: stateLabel(s),
              })),
              getValue: (r) => r.lifecycleState,
            },
            {
              key: "priority",
              label: "Priority",
              options: INCIDENT_PRIORITIES,
              getValue: (r) => r.effectivePriority,
            },
            {
              key: "category",
              label: "Category",
              options: INCIDENT_CATEGORIES,
              getValue: (r) => r.category,
            },
            {
              key: "assignee",
              label: "Assignee",
              options: assigneeOptions,
              getValue: (r) => r.assigneeId ?? "",
            },
          ]}
          selectable
          selectedKeys={selectedKeys}
          onSelectionChange={setSelectedKeys}
        />
      )}
      <IncidentsSecondary title="Ledger scope — what this list does and does not cover">
        <p className="form-note">
          This ledger is the latest 100 incident records from the engine, newest
          first. The total above is the engine count; records beyond the loaded
          100 are not searched or filtered here. Selection is for inspection
          only — no bulk action is applied from this page.
        </p>
      </IncidentsSecondary>
      {dialogOpen ? (
        <Dialog
          title="New incident"
          onClose={() => setDialogOpen(false)}
          size="large"
        >
          <CreateIncidentForm
            assignable={assignable}
            allUsers={users}
            onClose={() => setDialogOpen(false)}
            onSubmit={submitCreate}
          />
        </Dialog>
      ) : null}
    </IncidentsWorkspace>
  );
}

function priorityRankValue(p: string): number {
  const n = Number(p.slice(1));
  return Number.isNaN(n) ? 99 : n;
}
