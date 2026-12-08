import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Badge,
  Button,
  PageHeader,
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
import { hasPermission, isDesignPreview } from "../lib/api";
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
  PERM_PROBLEM_READ,
  PERM_PROBLEM_WRITE,
  PREVIEW_PROBLEMS,
  PROBLEM_STATES,
  problemCauseLabel,
  problemStateLabel,
  takePendingProblemPrefill,
  type Problem,
  type ProblemLifecycleState,
} from "../lib/itsmStep4";
import { step4Problems } from "../lib/step4Api";
import {
  ProblemsSecondary,
  ProblemsStaleBanner,
  ProblemsWorkspace,
  safeProblemError,
  useProblemsLoad,
} from "./ProblemsWorkspace";

function stateTone(s: string): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (s) {
    case "new":
    case "investigating":
      return "info";
    case "root-cause-identified":
    case "fix-in-progress":
      return "warning";
    case "known-error":
      return "danger";
    case "resolved":
      return "ok";
    case "closed":
    case "cancelled":
      return "muted";
    default:
      return "warning"; // unknown state stays visibly unknown
  }
}

type CreateFormValues = {
  title: string;
  description: string;
  ownerId: string;
  assignmentGroup: string;
  incidentNumbers: string;
  impactAssessment: string;
};

function CreateProblemForm({
  prefillTitle,
  prefillDescription,
  prefillIncidentNumber,
  onClose,
  onSubmit,
}: {
  prefillTitle?: string;
  prefillDescription?: string;
  prefillIncidentNumber?: string;
  onClose: () => void;
  onSubmit: (values: CreateFormValues) => void;
}) {
  const form = useForm<CreateFormValues>({
    initialValues: {
      title: prefillTitle ?? "",
      description: prefillDescription ?? "",
      ownerId: "",
      assignmentGroup: "",
      incidentNumbers: prefillIncidentNumber ?? "",
      impactAssessment: "",
    },
    fields: {
      title: { label: "Title", id: "problem-title" },
      description: { label: "Description", id: "problem-description" },
      ownerId: { label: "Owner", id: "problem-owner" },
      assignmentGroup: { label: "Assignment group", id: "problem-group" },
      incidentNumbers: { label: "Linked incidents", id: "problem-incidents" },
      impactAssessment: { label: "Impact assessment", id: "problem-impact" },
    },
    validators: {
      title: combineValidators(
        required("A title is required."),
        maxLength(500, "Title must be at most 500 characters."),
      ),
      description: required("A description is required."),
    },
    onSubmit,
  });
  const unsaved = useUnsavedChanges(form.dirty);
  const requestClose = () => unsaved.requestLeave(onClose);

  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        {prefillIncidentNumber ? (
          <p className="form-note" role="note">
            Created from incident {prefillIncidentNumber} — the incident
            is linked as evidence. The problem keeps its own lifecycle;
            resolving it does not close the incident.
          </p>
        ) : null}
        <TextField
          label="Title"
          required
          hint="Short summary of the underlying cause (at most 500 characters)."
          {...form.fieldProps("title")}
        />
        <Textarea
          label="Description"
          required
          hint="What is happening, what has been observed, and which incidents share the symptom."
          rows={4}
          {...form.fieldProps("description")}
        />
        <TextField
          label="Owner"
          hint="Username of the problem owner. Investigating requires an owner."
          {...form.fieldProps("ownerId")}
        />
        <TextField
          label="Assignment group"
          hint="Optional group name (at most 100 characters)."
          {...form.fieldProps("assignmentGroup")}
        />
        <TextField
          label="Linked incidents"
          hint="Comma-separated incident numbers (for example INC-000001, INC-000004). Investigating requires at least one linked incident or a documented proactive trigger."
          {...form.fieldProps("incidentNumbers")}
        />
        <Textarea
          label="Impact assessment"
          hint="What breaks if this recurs, and who is affected."
          rows={3}
          {...form.fieldProps("impactAssessment")}
        />
        <p className="form-note">
          {isDesignPreview
            ? "Design preview: creating adds a preview row only. No backend change is made."
            : "Creating a problem writes a real record to the ITSM engine and emits an outbox event."}
        </p>
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={requestClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Create problem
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

export function ProblemsPage() {
  const { notify } = useToast();
  const [realRows, setRealRows] = useState<Problem[]>([]);
  const [previewRows, setPreviewRows] = useState<Problem[]>(
    isDesignPreview ? PREVIEW_PROBLEMS : [],
  );
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [prefill, setPrefill] = useState<ReturnType<typeof takePendingProblemPrefill>>(null);
  const [selectedKeys, setSelectedKeys] = useState<string[]>([]);
  const loadGuard = useProblemsLoad();
  const [loadedOnce, setLoadedOnce] = useState(isDesignPreview);

  const canRead = isDesignPreview || hasPermission(PERM_PROBLEM_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_PROBLEM_WRITE);
  const rows = isDesignPreview ? previewRows : realRows;

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const res = await step4Problems.list();
    if (!res.ok) {
      // Refresh failure keeps last-good rows labelled stale;
      // first-load failure is unavailable, never empty/zero.
      if (!loadGuard.fail(ticket)) setError(res.error);
      setLoading(false);
      return;
    }
    if (!loadGuard.succeed(ticket)) return;
    setError(null);
    setRealRows(res.data.rows);
    setLoadedOnce(true);
    setLoading(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  // Create-from-incident prefill (set by the Incident detail page).
  useEffect(() => {
    const p = takePendingProblemPrefill();
    if (p) {
      setPrefill(p);
      setDialogOpen(true);
    }
  }, []);

  const submitCreate = async (values: CreateFormValues) => {
    const incidentNumbers = values.incidentNumbers
      .split(",")
      .map((t) => t.trim())
      .filter(Boolean);
    if (isDesignPreview) {
      const now = new Date().toISOString();
      const number = `PRB-${String(previewRows.length + 1).padStart(6, "0")}`;
      setPreviewRows((prev) => [
        {
          ...PREVIEW_PROBLEMS[0],
          id: `preview-prb-${prev.length + 1}`,
          number,
          title: values.title,
          description: values.description,
          ownerId: values.ownerId || null,
          assignmentGroup: values.assignmentGroup || null,
          lifecycleState: "new",
          rootCause: null,
          causeCategory: null,
          workaround: null,
          knownError: false,
          investigationTeam: [],
          affectedServices: [],
          reviewCadenceDays: 30,
          nextReviewAt: null,
          configurationItemIds: [],
          impactAssessment: values.impactAssessment || null,
          linkedIncidents: incidentNumbers.map((n) => ({
            id: n,
            number: n,
            title: `Incident ${n} (preview)`,
            lifecycleState: "new",
          })),
          actionItems: [],
          evidence: [],
          createdAt: now,
          updatedAt: now,
        },
        ...prev,
      ]);
      notify("success", "Preview only — no backend change was made");
      setDialogOpen(false);
      setPrefill(null);
      navigate(`/app/problems/${number}`);
      return;
    }
    const res = await step4Problems.create({
      title: values.title.trim(),
      description: values.description.trim(),
      /* No category and no priority: problems have neither
       * (domain model §2.3, engine schema). */
      ownerId: values.ownerId.trim() || undefined,
      assignmentGroup: values.assignmentGroup.trim() || undefined,
      /* The engine accepts incident numbers as well as UUIDs. */
      linkedIncidentIds: incidentNumbers.length > 0 ? incidentNumbers : undefined,
      impactAssessment: values.impactAssessment.trim() || undefined,
    });
    if (!res.ok) {
      notify("error", safeProblemError(res.error));
      return;
    }
    notify("success", `Problem ${res.data.number} created.`);
    setDialogOpen(false);
    setPrefill(null);
    navigate(`/app/problems/${res.data.number}`);
  };

  const ownerOptions = useMemo(() => {
    const values = new Set<string>();
    rows.forEach((r) => {
      if (r.ownerId) values.add(r.ownerId);
    });
    return [...values].sort();
  }, [rows]);

  const columns: Column<Problem>[] = [
    {
      key: "number",
      header: "Number",
      sortable: true,
      sortValue: (r) => r.number,
      render: (r) => (
        <button
          type="button"
          className="link-button mono"
          onClick={() => navigate(`/app/problems/${r.number}`)}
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
          {problemStateLabel(r.lifecycleState)}
        </Badge>
      ),
    },
    {
      key: "cause",
      header: "Cause",
      sortable: true,
      sortValue: (r) => r.causeCategory ?? "",
      hideable: true,
      render: (r) =>
        r.knownError ? (
          <>
            {problemCauseLabel(r.causeCategory)} <Badge tone="danger">Known error</Badge>
          </>
        ) : (
          problemCauseLabel(r.causeCategory)
        ),
    },
    {
      key: "owner",
      header: "Owner",
      sortable: true,
      sortValue: (r) => r.ownerId ?? "",
      render: (r) => r.ownerId ?? r.assignmentGroup ?? "Unassigned",
    },
    {
      key: "linked",
      header: "Linked incidents",
      sortable: true,
      sortValue: (r) => r.linkedIncidents.length,
      hideable: true,
      render: (r) => r.linkedIncidents.length,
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
    <ProblemsWorkspace view="ledger">
      <PageHeader drawingNo="MOL-PR-001"
        title="Problems"
        description="Underlying causes of one or more incidents. A problem stops incidents recurring — it is not an incident, and resolving it never auto-closes its incidents."
        actions={
          <>
          <Button variant="secondary" loading={loading} onClick={() => void load()}>
            Refresh
          </Button>
          <Button
            variant="primary"
            disabled={!canWrite}
            title={canWrite ? undefined : "Requires the itsm.problem:write permission."}
            onClick={() => setDialogOpen(true)}
          >
            New problem
          </Button>
          </>
        }
      />
      <ProblemsStaleBanner staleSince={loadGuard.staleSince} />
      <ProblemsSecondary title="Ledger scope — loaded rows only, total unknown">
        <p className="form-note" style={{ margin: 0 }}>
          {loadedOnce
            ? `${rows.length} problem${rows.length === 1 ? "" : "s"} loaded (the engine returns at most 200 and reports no global total, so the total is unknown; search, filters and sorting cover loaded rows only).`
            : "Problem total unknown until the ledger loads."}
        </p>
      </ProblemsSecondary>
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      {!canRead && !isDesignPreview ? (
        <ErrorState
          title="You don't have permission to view problems"
          description="Your account does not have the itsm.problem:read permission."
          details="Missing permission: itsm.problem:read"
        />
      ) : loading && !loadedOnce ? (
        <>
          <LoadingState label="Loading problems…" />
          <Skeleton lines={4} label="Loading problems" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view problems"
              : "Could not load problems"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account does not have the itsm.problem:read permission."
              : safeProblemError(error)
          }
          onRetry={() => void load()}
        />
      ) : (
        <DataTable<Problem>
          columns={columns}
          rows={rows}
          rowKey={(r) => r.number}
          searchPlaceholder="Search problems"
          searchText={(r) =>
            `${r.number} ${r.title} ${r.ownerId ?? ""} ${r.assignmentGroup ?? ""} ${r.rootCause ?? ""}`
          }
          emptyTitle="No problems yet"
          emptyDescription="No problem records exist yet. Create the first one from an incident, or proactively from a trend."
          emptyAction={
            canWrite ? (
              <Button variant="primary" onClick={() => setDialogOpen(true)}>
                New problem
              </Button>
            ) : undefined
          }
          filters={[
            {
              key: "state",
              label: "State",
              options: PROBLEM_STATES.map((s) => ({
                value: s,
                label: problemStateLabel(s as ProblemLifecycleState),
              })),
              getValue: (r) => r.lifecycleState,
            },
            {
              key: "owner",
              label: "Owner",
              options: ownerOptions,
              getValue: (r) => r.ownerId ?? "",
            },
          ]}
          selectable
          selectedKeys={selectedKeys}
          onSelectionChange={setSelectedKeys}
        />
      )}
      {dialogOpen ? (
        <Dialog title={prefill ? `New problem from ${prefill.incidentNumber}` : "New problem"} onClose={() => { setDialogOpen(false); setPrefill(null); }} size="large">
          <CreateProblemForm
            prefillTitle={prefill?.title}
            prefillDescription={prefill?.description}
            prefillIncidentNumber={prefill?.incidentNumber}
            onClose={() => { setDialogOpen(false); setPrefill(null); }}
            onSubmit={submitCreate}
          />
        </Dialog>
      ) : null}
    </ProblemsWorkspace>
  );
}
