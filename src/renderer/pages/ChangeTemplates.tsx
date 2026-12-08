import { useCallback, useEffect, useState } from "react";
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
import type { ApiError, ChangeRiskLevel, ChangeTemplate } from "../../shared/ipc";
import {
  CHANGE_RISK_LEVELS,
  PERM_CHANGE_READ,
  PERM_CHANGE_WRITE,
  PREVIEW_TEMPLATES,
  changeRiskLabel,
  formatDateTime,
} from "../lib/itsm";
import {
  ChangeTemplatesSecondary,
  ChangeTemplatesStaleBanner,
  ChangeTemplatesWorkspace,
  safeChangeTemplateError,
  useChangeTemplatesLoad,
} from "./ChangeTemplatesWorkspace";

type TemplateFormValues = {
  name: string;
  description: string;
  steps: string;
  verificationPlan: string;
  backoutPlan: string;
  riskLevel: string;
  allowedWindows: string;
  allowedCiScope: string;
  approvalPolicyId: string;
};

function TemplateForm({
  initial,
  onClose,
  onSubmit,
}: {
  /** Pre-fill for "duplicate as new template" (values copied; the
   *  engine always mints a NEW id at version 1 — there is no way to
   *  mint version 2 of an existing id). */
  initial?: ChangeTemplate | null;
  onClose: () => void;
  onSubmit: (values: TemplateFormValues) => void;
}) {
  const form = useForm<TemplateFormValues>({
    initialValues: {
      name: initial?.name ?? "",
      description: initial?.description ?? "",
      steps: initial ? initial.steps.map((s) => s.title).join("\n") : "",
      verificationPlan: initial?.verificationPlan ?? "",
      backoutPlan: initial?.backoutPlan ?? "",
      riskLevel: initial?.riskLevel ?? "medium",
      allowedWindows: initial
        ? (initial.allowedWindows ?? [])
            .map((w) => `${w.start.slice(0, 16)}, ${w.end.slice(0, 16)}`)
            .join("\n")
        : "",
      allowedCiScope: initial ? (initial.allowedCiScope ?? []).join(", ") : "",
      approvalPolicyId: initial?.approvalPolicyId ?? "",
    },
    fields: {
      name: { label: "Name", id: "template-name" },
      description: { label: "Description", id: "template-description" },
      steps: { label: "Steps", id: "template-steps" },
      verificationPlan: { label: "Verification plan", id: "template-verification" },
      backoutPlan: { label: "Backout plan", id: "template-backout" },
      riskLevel: { label: "Risk level (ceiling)", id: "template-risk" },
      allowedWindows: { label: "Allowed windows", id: "template-windows" },
      allowedCiScope: { label: "Allowed CI scope", id: "template-scope" },
      approvalPolicyId: { label: "Approval policy id", id: "template-policy" },
    },
    validators: {
      name: combineValidators(
        required("A name is required."),
        maxLength(200, "Name must be at most 200 characters."),
      ),
      steps: required("At least one step is required (one step per line)."),
      riskLevel: required("A risk level is required."),
    },
    onSubmit,
  });
  const unsaved = useUnsavedChanges(form.dirty);
  const requestClose = () => unsaved.requestLeave(onClose);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        {initial ? (
          <p className="form-note" role="note">
            Duplicating “{initial.name}” (v{initial.version}) as a NEW
            template — the engine always mints a new id at version 1;
            there is no way to mint version 2 of an existing template id.
            In-flight instances keep their pinned template and version.
          </p>
        ) : null}
        <TextField label="Name" required {...form.fieldProps("name")} />
        <Textarea
          label="Description"
          rows={3}
          {...form.fieldProps("description")}
        />
        <Textarea
          label="Steps"
          required
          hint="One step per line — these become the implementation-plan template for instances."
          rows={5}
          {...form.fieldProps("steps")}
        />
        <Textarea
          label="Verification plan"
          hint="The verification-plan template for instances."
          rows={3}
          {...form.fieldProps("verificationPlan")}
        />
        <Textarea
          label="Backout plan"
          hint="The backout-plan template for instances."
          rows={3}
          {...form.fieldProps("backoutPlan")}
        />
        <Select
          label="Risk level (ceiling)"
          required
          options={CHANGE_RISK_LEVELS.map((r) => ({
            value: r,
            label: changeRiskLabel(r),
          }))}
          hint="An instance may not exceed the template's risk ceiling."
          {...form.fieldProps("riskLevel")}
        />
        <Textarea
          label="Allowed windows"
          hint="One window per line, as 'start, end' datetimes (e.g. 2026-12-05T02:00, 2026-12-05T04:00). Instances may run only inside these windows; a window outside them voids pre-approval."
          rows={3}
          {...form.fieldProps("allowedWindows")}
        />
        <TextField
          label="Allowed CI scope"
          hint="Comma-separated free-text CI references instances of this template may touch. A CI outside this scope voids pre-approval."
          {...form.fieldProps("allowedCiScope")}
        />
        <TextField
          label="Approval policy id"
          hint="Optional stored policy reference. Pre-approval itself is recorded on instances the engine creates from the template — there is no per-template pre-approved-by field."
          {...form.fieldProps("approvalPolicyId")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={requestClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            {initial ? "Duplicate as new template" : "Create template"}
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

/**
 * Standard-change templates (Step 3, change doc §8). A template is a
 * managed record: name, version, structured steps, verification /
 * backout plans, risk ceiling, allowed windows (instants) and CI
 * scope (array), and an optional approval-policy id. Instances pin
 * templateId/templateVersion. There is no updateTemplate: creating
 * a template always mints a new id at version 1, so "new version"
 * is a duplicate-as-new-template. Deactivating retires a template
 * without deleting in-flight instances.
 */
export function ChangeTemplatesPage() {
  const { notify } = useToast();
  const [realRows, setRealRows] = useState<ChangeTemplate[]>([]);
  const [previewRows, setPreviewRows] = useState<ChangeTemplate[]>(
    isDesignPreview ? PREVIEW_TEMPLATES : [],
  );
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [dialog, setDialog] = useState<"create" | "version" | null>(null);
  const [selected, setSelected] = useState<ChangeTemplate | null>(null);
  const [viewing, setViewing] = useState<ChangeTemplate | null>(null);
  const [deactivateTarget, setDeactivateTarget] = useState<ChangeTemplate | null>(null);
  const [busy, setBusy] = useState(false);
  const [total, setTotal] = useState<number | null>(null);
  const [hasLoaded, setHasLoaded] = useState(isDesignPreview);
  const loadGuard = useChangeTemplatesLoad();

  const canRead = isDesignPreview || hasPermission(PERM_CHANGE_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_CHANGE_WRITE);
  const rows = isDesignPreview ? previewRows : realRows;

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const res = await getApi().listChangeTemplates(true);
    if (!res.ok) {
      // Failed refresh keeps last-good rows labelled stale; only a
      // first-load failure is unavailable (never zero templates).
      if (!loadGuard.fail(ticket)) setError(res.error);
      setLoading(false);
      return;
    }
    if (!loadGuard.succeed(ticket)) return;
    setError(null);
    setRealRows(res.data.templates);
    setTotal(res.data.total);
    setHasLoaded(true);
    setLoading(false);
    // loadGuard identity changes with stale state; begin/succeed/fail
    // close over refs, so the first instance stays correct.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const submitCreate = async (values: TemplateFormValues) => {
    if (busy) return;
    const steps = values.steps
      .split("\n")
      .map((s) => s.trim())
      .filter(Boolean)
      .map((title) => ({ title }));
    const allowedWindows: Array<{ start: string; end: string }> = [];
    for (const line of values.allowedWindows.split("\n")) {
      const trimmed = line.trim();
      if (!trimmed) continue;
      const [startRaw, endRaw] = trimmed.split(",").map((p) => p.trim());
      const start = new Date(startRaw ?? "");
      const end = new Date(endRaw ?? "");
      if (
        !startRaw ||
        !endRaw ||
        Number.isNaN(start.getTime()) ||
        Number.isNaN(end.getTime()) ||
        end <= start
      ) {
        notify(
          "error",
          `Allowed window “${trimmed}” is not a valid “start, end” pair with end after start.`,
        );
        return;
      }
      allowedWindows.push({ start: start.toISOString(), end: end.toISOString() });
    }
    const allowedCiScope = values.allowedCiScope
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    if (isDesignPreview) {
      const now = new Date().toISOString();
      setPreviewRows((prev) => [
        {
          id: `preview-tpl-${prev.length + 1}`,
          name: values.name.trim(),
          description: values.description.trim(),
          version: 1,
          active: true,
          steps,
          verificationPlan: values.verificationPlan.trim(),
          backoutPlan: values.backoutPlan.trim(),
          riskLevel: values.riskLevel as ChangeRiskLevel,
          allowedWindows,
          allowedCiScope,
          approvalPolicyId: values.approvalPolicyId.trim() || null,
          createdBy: "preview-admin",
          createdAt: now,
        },
        ...prev,
      ]);
      notify("success", "Preview only — no backend change was made");
      setDialog(null);
      setSelected(null);
      return;
    }
    setBusy(true);
    const res = await getApi().createChangeTemplate({
      name: values.name.trim(),
      description: values.description.trim() || undefined,
      steps,
      verificationPlan: values.verificationPlan.trim() || undefined,
      backoutPlan: values.backoutPlan.trim() || undefined,
      riskLevel: values.riskLevel as ChangeRiskLevel,
      allowedWindows,
      allowedCiScope,
      approvalPolicyId: values.approvalPolicyId.trim() || undefined,
    });
    setBusy(false);
    if (!res.ok) {
      notify("error", safeChangeTemplateError(res.error));
      return;
    }
    notify("success", `Template ${res.data.name} v${res.data.version} created.`);
    setDialog(null);
    setSelected(null);
    await load();
  };

  const deactivate = async (template: ChangeTemplate) => {
    if (busy) return;
    setBusy(true);
    const res = await getApi().deactivateChangeTemplate(template.id);
    setBusy(false);
    setDeactivateTarget(null);
    if (!res.ok) {
      notify("error", safeChangeTemplateError(res.error));
      return;
    }
    notify("success", `Template ${template.name} deactivated.`);
    await load();
  };

  const columns: Column<ChangeTemplate>[] = [
    {
      key: "name",
      header: "Name",
      sortable: true,
      sortValue: (r) => r.name,
      render: (r) => (
        <button
          type="button"
          className="link-button"
          onClick={() => setViewing(r)}
        >
          {r.name}
        </button>
      ),
    },
    {
      key: "version",
      header: "Version",
      sortable: true,
      sortValue: (r) => r.version,
      render: (r) => `v${r.version}`,
    },
    {
      key: "active",
      header: "Status",
      sortable: true,
      sortValue: (r) => (r.active ? "active" : "inactive"),
      render: (r) => (
        <Badge tone={r.active ? "ok" : "muted"}>
          {r.active ? "Active" : "Inactive"}
        </Badge>
      ),
    },
    {
      key: "risk",
      header: "Risk ceiling",
      sortable: true,
      sortValue: (r) => r.riskLevel,
      render: (r) => changeRiskLabel(r.riskLevel),
    },
    {
      key: "steps",
      header: "Steps",
      render: (r) => `${r.steps.length} steps`,
    },
    {
      key: "windows",
      header: "Allowed windows",
      hideable: true,
      render: (r) =>
        r.allowedWindows?.length
          ? r.allowedWindows
              .map((w) => `${formatDateTime(w.start)} → ${formatDateTime(w.end)}`)
              .join("; ")
          : "—",
    },
    {
      key: "scope",
      header: "CI scope",
      hideable: true,
      render: (r) =>
        r.allowedCiScope?.length ? r.allowedCiScope.join(", ") : "—",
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
      key: "actions",
      header: "Actions",
      render: (r) => (
        <span style={{ display: "flex", gap: 8 }}>
          <Button
            disabled={!canWrite || busy}
            title={!canWrite ? "Requires the itsm.change:write permission." : "Creates a new template (new id, version 1) with these values — the engine cannot mint version 2 of an existing id."}
            onClick={() => {
              setSelected(r);
              setDialog("version");
            }}
          >
            Duplicate…
          </Button>
          <Button
            variant="danger"
            disabled={!canWrite || busy || !r.active}
            title={
              !canWrite
                ? "Requires the itsm.change:write permission."
                : !r.active
                  ? "Already inactive."
                  : undefined
            }
            onClick={() => setDeactivateTarget(r)}
          >
            Deactivate
          </Button>
        </span>
      ),
    },
  ];

  return (
    <ChangeTemplatesWorkspace>
      <PageHeader drawingNo="MOL-CT-001"
        title="Standard change templates"
        description="Pre-approved, low-risk, repeatable procedures. A Standard change instantiates a template; a deviation voids the pre-approval and routes the instance as Normal. There is no edit: duplicating creates a new template (new id, version 1) — in-flight instances keep their pinned template and version."
        actions={
          <>
          <Button disabled={loading} onClick={() => void load()}>
            Refresh
          </Button>
          <Button
            variant="primary"
            disabled={!canWrite}
            title={
              canWrite
                ? undefined
                : "Requires the itsm.change:write permission."
            }
            onClick={() => {
              setSelected(null);
              setDialog("create");
            }}
          >
            New template
          </Button>
          </>
        }
      />
      <ChangeTemplatesSecondary title="Template scope — latest version only, inactive included">
        <p>
          {hasLoaded
            ? `${rows.length} of ${isDesignPreview ? rows.length : (total ?? rows.length)} templates loaded (the engine lists only the latest version of each template id, inactive included; search and sorting cover loaded rows only). Older versions are not listed — their absence is not a claim they do not exist.`
            : "Template total unknown until the list loads successfully."}
        </p>
      </ChangeTemplatesSecondary>
      <ChangeTemplatesStaleBanner staleSince={loadGuard.staleSince} />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      {!canRead && !isDesignPreview ? (
        <ErrorState
          title="You don't have permission to view change templates"
          description="Your account does not have the itsm.change:read permission."
          details="Missing permission: itsm.change:read"
        />
      ) : loading && !hasLoaded ? (
        <>
          <LoadingState label="Loading templates…" />
          <Skeleton lines={4} label="Loading templates" />
        </>
      ) : error && !hasLoaded ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view change templates"
              : "Could not load templates"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account does not have the itsm.change:read permission."
              : "The template list could not be loaded."
          }
          details={safeChangeTemplateError(error)}
          onRetry={() => void load()}
        />
      ) : (
        <DataTable<ChangeTemplate>
          columns={columns}
          rows={rows}
          rowKey={(r) => `${r.id}-v${r.version}`}
          searchPlaceholder="Search templates"
          searchText={(r) => `${r.name} ${r.description} ${(r.allowedCiScope ?? []).join(" ")}`}
          emptyTitle={loadGuard.staleSince ? "Templates unknown" : "No templates yet"}
          emptyDescription={
            loadGuard.staleSince
              ? "The latest refresh failed, so whether templates exist is unknown — this is not a claim that none exist."
              : "No standard-change templates exist yet. Create the first one to make a repeatable procedure pre-approvable."
          }
          emptyAction={
            canWrite ? (
              <Button
                variant="primary"
                onClick={() => {
                  setSelected(null);
                  setDialog("create");
                }}
              >
                New template
              </Button>
            ) : undefined
          }
        />
      )}
      {dialog ? (
        <Dialog
          title={
            dialog === "version"
              ? `Duplicate ${selected?.name ?? ""} as new template`
              : "New template"
          }
          onClose={() => {
            setDialog(null);
            setSelected(null);
          }}
          size="large"
        >
          <TemplateForm
            initial={dialog === "version" ? selected : null}
            onClose={() => {
              setDialog(null);
              setSelected(null);
            }}
            onSubmit={submitCreate}
          />
        </Dialog>
      ) : null}
      {viewing ? (
        <Dialog title={`${viewing.name} (v${viewing.version})`} onClose={() => setViewing(null)}>
          <dl className="kv-list">
            <dt>Status</dt>
            <dd>{viewing.active ? "Active" : "Inactive"}</dd>
            <dt>Description</dt>
            <dd>{viewing.description || "—"}</dd>
            <dt>Risk ceiling</dt>
            <dd>{changeRiskLabel(viewing.riskLevel)}</dd>
            <dt>Steps</dt>
            <dd>
              <ol style={{ margin: 0, paddingLeft: 18 }}>
                {viewing.steps.map((s, i) => (
                  <li key={i}>
                    {s.title}
                    {s.ciId ? ` (CI: ${s.ciId})` : ""}
                    {s.action ? ` — ${s.action}` : ""}
                  </li>
                ))}
              </ol>
            </dd>
            <dt>Verification plan</dt>
            <dd style={{ whiteSpace: "pre-wrap" }}>{viewing.verificationPlan || "—"}</dd>
            <dt>Backout plan</dt>
            <dd style={{ whiteSpace: "pre-wrap" }}>{viewing.backoutPlan || "—"}</dd>
            <dt>Allowed windows</dt>
            <dd>
              {viewing.allowedWindows?.length
                ? viewing.allowedWindows
                    .map((w) => `${formatDateTime(w.start)} → ${formatDateTime(w.end)}`)
                    .join("; ")
                : "—"}
            </dd>
            <dt>Allowed CI scope</dt>
            <dd>
              {viewing.allowedCiScope?.length ? viewing.allowedCiScope.join(", ") : "—"}
            </dd>
            <dt>Approval policy id</dt>
            <dd>{viewing.approvalPolicyId ?? "—"}</dd>
            <dt>Created</dt>
            <dd>{formatDateTime(viewing.createdAt)} by {viewing.createdBy}</dd>
          </dl>
          <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
            <Button onClick={() => setViewing(null)}>Close</Button>
          </div>
        </Dialog>
      ) : null}
      {deactivateTarget ? (
        <ConfirmDialog
          open
          title="Deactivate template?"
          description={`Deactivate “${deactivateTarget.name}” v${deactivateTarget.version}? New Standard changes can no longer select it; in-flight instances keep their version and are unaffected.`}
          confirmLabel="Deactivate template"
          onConfirm={() => void deactivate(deactivateTarget)}
          onCancel={() => setDeactivateTarget(null)}
        />
      ) : null}
    </ChangeTemplatesWorkspace>
  );
}
