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
  preApprovedBy: string;
};

function TemplateForm({
  initial,
  onClose,
  onSubmit,
}: {
  /** Pre-fill for "new version" (name kept, version bumped by the engine). */
  initial?: ChangeTemplate | null;
  onClose: () => void;
  onSubmit: (values: TemplateFormValues) => void;
}) {
  const form = useForm<TemplateFormValues>({
    initialValues: {
      name: initial?.name ?? "",
      description: initial?.description ?? "",
      steps: initial ? initial.steps.join("\n") : "",
      verificationPlan: initial?.verificationPlan ?? "",
      backoutPlan: initial?.backoutPlan ?? "",
      riskLevel: initial?.riskLevel ?? "low",
      allowedWindows: initial ? (initial.allowedWindows ?? []).join(", ") : "",
      allowedCiScope: initial?.allowedCiScope ?? "",
      approvalPolicyId: initial?.approvalPolicyId ?? "",
      preApprovedBy: initial?.preApprovedBy ?? "",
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
      approvalPolicyId: { label: "Approval policy", id: "template-policy" },
      preApprovedBy: { label: "Pre-approved by", id: "template-preapproved-by" },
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
            Creating a new version of “{initial.name}” (currently v
            {initial.version}). Editing a template creates a new version;
            in-flight instances keep theirs.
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
        <TextField
          label="Allowed windows"
          hint="Comma-separated, e.g. '02:00–04:00 UTC, any day'. Instances may run only inside these windows."
          {...form.fieldProps("allowedWindows")}
        />
        <TextField
          label="Allowed CI scope"
          hint="Which CIs instances of this template may touch, e.g. 'Managed network devices'."
          {...form.fieldProps("allowedCiScope")}
        />
        <TextField
          label="Approval policy"
          hint="Usually the pre-approval — the template is approved once, by CAB or by policy, not per instance."
          {...form.fieldProps("approvalPolicyId")}
        />
        <TextField
          label="Pre-approved by"
          hint="Who/what approved this template, e.g. 'CAB decision 2026-11-15'. Recorded so the audit trail shows why no human approves an instance."
          {...form.fieldProps("preApprovedBy")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={requestClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            {initial ? "Create new version" : "Create template"}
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
 * managed record: name, version, steps, verification/backout plans,
 * risk ceiling, allowed windows/scope, approval policy and
 * pre-approval provenance. Instances pin templateId/templateVersion.
 * Editing creates a new version; deactivating retires a template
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

  const canRead = isDesignPreview || hasPermission(PERM_CHANGE_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_CHANGE_WRITE);
  const rows = isDesignPreview ? previewRows : realRows;

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const res = await getApi().listChangeTemplates(true);
    if (!res.ok) {
      setError(res.error);
      setLoading(false);
      return;
    }
    setRealRows(res.data);
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const submitCreate = async (values: TemplateFormValues) => {
    const steps = values.steps
      .split("\n")
      .map((s) => s.trim())
      .filter(Boolean);
    if (isDesignPreview) {
      const now = new Date().toISOString();
      setPreviewRows((prev) => [
        {
          id: `preview-tpl-${prev.length + 1}`,
          name: values.name.trim(),
          description: values.description.trim(),
          version: selected ? selected.version + 1 : 1,
          active: true,
          steps,
          verificationPlan: values.verificationPlan.trim(),
          backoutPlan: values.backoutPlan.trim(),
          riskLevel: values.riskLevel as ChangeRiskLevel,
          allowedWindows: values.allowedWindows
            .split(",")
            .map((w) => w.trim())
            .filter(Boolean),
          allowedCiScope: values.allowedCiScope.trim() || null,
          approvalPolicyId: values.approvalPolicyId.trim() || null,
          preApprovedBy: values.preApprovedBy.trim() || null,
          preApprovedAt: null,
          createdBy: "preview-admin",
          createdAt: now,
          updatedAt: now,
        },
        ...prev,
      ]);
      notify("success", "Preview only — no backend change was made");
      setDialog(null);
      setSelected(null);
      return;
    }
    const res = await getApi().createChangeTemplate({
      name: values.name.trim(),
      description: values.description.trim() || undefined,
      steps,
      verificationPlan: values.verificationPlan.trim() || undefined,
      backoutPlan: values.backoutPlan.trim() || undefined,
      riskLevel: values.riskLevel as ChangeRiskLevel,
      allowedWindows: values.allowedWindows
        .split(",")
        .map((w) => w.trim())
        .filter(Boolean),
      allowedCiScope: values.allowedCiScope.trim() || undefined,
      approvalPolicyId: values.approvalPolicyId.trim() || undefined,
      preApprovedBy: values.preApprovedBy.trim() || undefined,
    });
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify("success", `Template ${res.data.name} v${res.data.version} created.`);
    setDialog(null);
    setSelected(null);
    await load();
  };

  const deactivate = async (template: ChangeTemplate) => {
    setBusy(true);
    const res = await getApi().deactivateChangeTemplate(template.id);
    setBusy(false);
    setDeactivateTarget(null);
    if (!res.ok) {
      notify("error", res.error.message);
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
        r.allowedWindows?.length ? r.allowedWindows.join("; ") : "—",
    },
    {
      key: "scope",
      header: "CI scope",
      hideable: true,
      render: (r) => r.allowedCiScope ?? "—",
    },
    {
      key: "preapproved",
      header: "Pre-approved by",
      hideable: true,
      render: (r) => r.preApprovedBy ?? "—",
    },
    {
      key: "updated",
      header: "Updated",
      sortable: true,
      sortValue: (r) => r.updatedAt,
      hideable: true,
      render: (r) => formatDateTime(r.updatedAt),
    },
    {
      key: "actions",
      header: "Actions",
      render: (r) => (
        <span style={{ display: "flex", gap: 8 }}>
          <Button
            disabled={!canWrite || busy}
            title={!canWrite ? "Requires the itsm.change:write permission." : undefined}
            onClick={() => {
              setSelected(r);
              setDialog("version");
            }}
          >
            New version…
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
    <div>
      <PageHeader
        title="Standard change templates"
        description="Pre-approved, low-risk, repeatable procedures. A Standard change instantiates a template; a deviation voids the pre-approval and routes the instance as Normal. Editing creates a new version — in-flight instances keep theirs."
        actions={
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
        }
      />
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
      ) : loading ? (
        <>
          <LoadingState label="Loading templates…" />
          <Skeleton lines={4} label="Loading templates" />
        </>
      ) : error ? (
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
          details={error.message}
          onRetry={() => void load()}
        />
      ) : (
        <DataTable<ChangeTemplate>
          columns={columns}
          rows={rows}
          rowKey={(r) => `${r.id}-v${r.version}`}
          searchPlaceholder="Search templates"
          searchText={(r) => `${r.name} ${r.description} ${r.allowedCiScope ?? ""}`}
          emptyTitle="No templates yet"
          emptyDescription="No standard-change templates exist yet. Create the first one to make a repeatable procedure pre-approvable."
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
              ? `New version of ${selected?.name ?? ""}`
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
                  <li key={i}>{s}</li>
                ))}
              </ol>
            </dd>
            <dt>Verification plan</dt>
            <dd style={{ whiteSpace: "pre-wrap" }}>{viewing.verificationPlan || "—"}</dd>
            <dt>Backout plan</dt>
            <dd style={{ whiteSpace: "pre-wrap" }}>{viewing.backoutPlan || "—"}</dd>
            <dt>Allowed windows</dt>
            <dd>{viewing.allowedWindows?.length ? viewing.allowedWindows.join("; ") : "—"}</dd>
            <dt>Allowed CI scope</dt>
            <dd>{viewing.allowedCiScope ?? "—"}</dd>
            <dt>Approval policy</dt>
            <dd>{viewing.approvalPolicyId ?? "—"}</dd>
            <dt>Pre-approved by</dt>
            <dd>
              {viewing.preApprovedBy ?? "—"}
              {viewing.preApprovedAt ? ` · ${formatDateTime(viewing.preApprovedAt)}` : ""}
            </dd>
            <dt>Created</dt>
            <dd>{formatDateTime(viewing.createdAt)} by {viewing.createdBy}</dd>
            <dt>Updated</dt>
            <dd>{formatDateTime(viewing.updatedAt)}</dd>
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
    </div>
  );
}
