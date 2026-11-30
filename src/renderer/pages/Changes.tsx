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
import type {
  ApiError,
  Change,
  ChangeRiskLevel,
  ChangeTemplate,
  ChangeType,
  Role,
  UserSummary,
} from "../../shared/ipc";
import {
  CHANGE_LIFECYCLE_STATES,
  CHANGE_RISK_LEVELS,
  CHANGE_TYPES,
  PERM_CHANGE_READ,
  PERM_CHANGE_WRITE,
  PREVIEW_CHANGES,
  assignableChangeUsers,
  changeApprovalLabel,
  changeExecutionLabel,
  changeLifecycleLabel,
  changeRiskLabel,
  changeTypeLabel,
  changeVerificationLabel,
  formatDateTime,
  takePendingChangePrefill,
  type ChangePrefill,
} from "../lib/itsm";

function riskTone(r: string): "danger" | "warning" | "info" | "muted" {
  if (r === "critical") return "danger";
  if (r === "high") return "warning";
  if (r === "medium") return "info";
  return "muted";
}

function lifecycleTone(s: string): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (s) {
    case "draft":
      return "info";
    case "pending-approval":
    case "approved":
    case "scheduled":
      return "warning";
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
      return "muted";
  }
}

function approvalTone(s: string): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (s) {
    case "pending":
    case "revalidation-required":
      return "warning";
    case "approved":
      return "ok";
    case "rejected":
    case "expired":
    case "revoked":
      return "danger";
    default:
      return "muted";
  }
}

/** "HH:MM–HH:MM" ranges inside a template's allowedWindows strings.
 *  Returns null when nothing parseable is found — the UI then says
 *  the window cannot be checked automatically instead of guessing. */
function parseAllowedRanges(allowedWindows: string[]): Array<[number, number]> {
  const ranges: Array<[number, number]> = [];
  const re = /(\d{1,2}):(\d{2})\s*[–-]\s*(\d{1,2}):(\d{2})/;
  for (const w of allowedWindows) {
    const m = re.exec(w);
    if (!m) continue;
    const start = Number(m[1]) * 60 + Number(m[2]);
    const end = Number(m[3]) * 60 + Number(m[4]);
    if (start < end) ranges.push([start, end]);
  }
  return ranges;
}

function windowWithinAllowed(
  startIso: string,
  endIso: string,
  allowedWindows: string[],
): boolean | null {
  const ranges = parseAllowedRanges(allowedWindows);
  if (ranges.length === 0) return null;
  const start = new Date(startIso);
  const end = new Date(endIso);
  if (Number.isNaN(start.getTime()) || Number.isNaN(end.getTime())) return null;
  const startMin = start.getUTCHours() * 60 + start.getUTCMinutes();
  const endMin = end.getUTCHours() * 60 + end.getUTCMinutes();
  return ranges.some(([rStart, rEnd]) => startMin >= rStart && endMin <= rEnd);
}

type CreateFormValues = {
  title: string;
  description: string;
  changeType: string;
  origin: string;
  incidentNumber: string;
  problemRef: string;
  templateId: string;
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
  scheduledStart: string;
  scheduledEnd: string;
  windowTimezone: string;
  approvalPolicyId: string;
  assigneeId: string;
  assignmentGroup: string;
};

function CreateChangeForm({
  assignable,
  templates,
  prefill,
  onClose,
  onSubmit,
}: {
  assignable: UserSummary[];
  templates: ChangeTemplate[];
  prefill: ChangePrefill | null;
  onClose: () => void;
  onSubmit: (values: CreateFormValues) => void;
}) {
  const [localError, setLocalError] = useState<string | null>(null);
  const form = useForm<CreateFormValues>({
    initialValues: {
      title: prefill?.title ?? "",
      description: prefill?.description ?? "",
      changeType: "normal",
      origin: prefill ? "incident" : "standalone",
      incidentNumber: prefill?.incidentNumber ?? "",
      problemRef: "",
      templateId: "",
      riskLevel: "medium",
      riskAssessment: "",
      impactAssessment: "",
      implementationPlan: "",
      verificationPlan: "",
      backoutPlan: "",
      backoutNotApplicable: "no",
      backoutReason: "",
      ciIds: prefill ? prefill.configurationItemIds.join(", ") : "",
      noCi: "no",
      noCiReason: "",
      scheduledStart: "",
      scheduledEnd: "",
      windowTimezone: "UTC",
      approvalPolicyId: "",
      assigneeId: "",
      assignmentGroup: "",
    },
    fields: {
      title: { label: "Title", id: "change-title" },
      description: { label: "Description", id: "change-description" },
      changeType: { label: "Change type", id: "change-type" },
      origin: { label: "Origin", id: "change-origin" },
      incidentNumber: { label: "Incident number", id: "change-incident" },
      problemRef: { label: "Problem reference", id: "change-problem-ref" },
      templateId: { label: "Standard template", id: "change-template" },
      riskLevel: { label: "Risk level", id: "change-risk" },
      riskAssessment: { label: "Risk assessment", id: "change-risk-assessment" },
      impactAssessment: { label: "Impact assessment", id: "change-impact-assessment" },
      implementationPlan: { label: "Implementation plan", id: "change-implementation-plan" },
      verificationPlan: { label: "Verification plan", id: "change-verification-plan" },
      backoutPlan: { label: "Backout plan", id: "change-backout-plan" },
      backoutNotApplicable: { label: "Backout not applicable", id: "change-backout-na" },
      backoutReason: { label: "Backout not-applicable reason", id: "change-backout-reason" },
      ciIds: { label: "Affected CIs", id: "change-cis" },
      noCi: { label: "No CI touched", id: "change-no-ci" },
      noCiReason: { label: "No-CI reason", id: "change-no-ci-reason" },
      scheduledStart: { label: "Scheduled start", id: "change-window-start" },
      scheduledEnd: { label: "Scheduled end", id: "change-window-end" },
      windowTimezone: { label: "Window timezone", id: "change-window-tz" },
      approvalPolicyId: { label: "Approval policy", id: "change-policy" },
      assigneeId: { label: "Assignee", id: "change-assignee" },
      assignmentGroup: { label: "Assignment group", id: "change-group" },
    },
    validators: {
      title: combineValidators(
        required("A title is required."),
        maxLength(200, "Title must be at most 200 characters."),
      ),
      description: required("A description is required."),
      changeType: required("A change type is required."),
      riskLevel: required("A risk level is required."),
      riskAssessment: combineValidators(
        required("A risk assessment is required before approval."),
        maxLength(16384, "Risk assessment must be at most 16 KiB."),
      ),
      impactAssessment: combineValidators(
        required("An impact assessment is required before approval."),
        maxLength(16384, "Impact assessment must be at most 16 KiB."),
      ),
      implementationPlan: combineValidators(
        required("An implementation plan is required before approval."),
        maxLength(65536, "Implementation plan must be at most 64 KiB."),
      ),
      verificationPlan: combineValidators(
        required("A verification plan is required before approval."),
        maxLength(16384, "Verification plan must be at most 16 KiB."),
      ),
      windowTimezone: (v) =>
        v.trim() === "" || v.trim().length > 100
          ? "Enter a valid IANA timezone name, e.g. UTC or Asia/Kolkata."
          : undefined,
    },
    onSubmit: (v) => {
      // Cross-field rules the per-field validators cannot see.
      if (v.changeType === "standard" && !v.templateId) {
        setLocalError(
          "A Standard change must name an existing, active template and version — a template that cannot be named does not exist.",
        );
        return;
      }
      if (v.origin === "incident" && !v.incidentNumber.trim()) {
        setLocalError("Creating from an incident requires the incident number (e.g. INC-000001).");
        return;
      }
      if (v.origin === "problem" && !v.problemRef.trim()) {
        setLocalError("A problem reference is required when the origin is a problem.");
        return;
      }
      if (v.backoutNotApplicable === "yes" && !v.backoutReason.trim()) {
        setLocalError(
          "A backout plan marked not-applicable needs a reason (1–500 characters) — the approval reviews it.",
        );
        return;
      }
      if (v.backoutNotApplicable === "no" && !v.backoutPlan.trim()) {
        setLocalError(
          "A backout plan is required before approval, unless it is explicitly marked not-applicable with a reason.",
        );
        return;
      }
      const ciIds = v.ciIds.split(",").map((c) => c.trim()).filter(Boolean);
      if (v.noCi === "yes" && !v.noCiReason.trim()) {
        setLocalError("A change that touches no CI needs a reason.");
        return;
      }
      if (v.noCi === "no" && ciIds.length === 0) {
        setLocalError(
          "List at least one affected CI reference, or mark the change as touching no CI with a reason.",
        );
        return;
      }
      if ((v.changeType === "normal" || v.changeType === "emergency") && !v.approvalPolicyId.trim()) {
        setLocalError(
          "Normal and Emergency changes need an approval policy selected before approval is requested.",
        );
        return;
      }
      if (v.scheduledStart && v.scheduledEnd) {
        const start = new Date(v.scheduledStart);
        const end = new Date(v.scheduledEnd);
        if (!Number.isNaN(start.getTime()) && !Number.isNaN(end.getTime()) && end <= start) {
          setLocalError("The scheduled window end must be after its start.");
          return;
        }
      }
      setLocalError(null);
      onSubmit(v);
    },
  });
  const unsaved = useUnsavedChanges(form.dirty);
  const requestClose = () => unsaved.requestLeave(onClose);

  const selectedTemplate =
    form.values.changeType === "standard"
      ? templates.find((t) => t.id === form.values.templateId) ?? null
      : null;
  const activeTemplates = templates.filter((t) => t.active);

  // Deviation from the selected standard template (change doc §2
  // path C): any deviation voids the pre-approval and routes the
  // instance as Normal. Steps are compared exactly; the window is
  // compared against parseable "HH:MM–HH:MM" ranges in the template's
  // allowed windows (unparseable windows are reported as
  // uncheckable, never guessed).
  const stepsDiffer =
    selectedTemplate !== null &&
    form.values.implementationPlan.trim() !== "" &&
    form.values.implementationPlan.trim() !== selectedTemplate.steps.join("\n");
  const windowCheck =
    selectedTemplate !== null &&
    form.values.scheduledStart &&
    form.values.scheduledEnd
      ? windowWithinAllowed(
          new Date(form.values.scheduledStart).toISOString(),
          new Date(form.values.scheduledEnd).toISOString(),
          selectedTemplate.allowedWindows ?? [],
        )
      : null;
  const deviates = stepsDiffer || windowCheck === false;

  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        {localError ? (
          <p className="field-error" role="alert">
            {localError}
          </p>
        ) : null}
        {prefill ? (
          <p className="form-note" role="note">
            Pre-filled from incident {prefill.incidentNumber}: title,
            description and affected CIs were copied. The change still
            needs its own approval — the incident link is evidence, not
            approval.
          </p>
        ) : null}
        <Select
          label="Change type"
          required
          options={CHANGE_TYPES.map((t) => ({
            value: t,
            label: `${changeTypeLabel(t)}${t === "standard" ? " — pre-approved template, low-risk, repeatable" : t === "emergency" ? " — ECAB approval, short expiry" : " — full approval per policy"}`,
          }))}
          hint="Standard changes instantiate a pre-approved template. Normal and Emergency changes need an approval policy."
          {...form.fieldProps("changeType")}
        />
        <TextField
          label="Title"
          required
          hint="Short summary of the change (at most 200 characters)."
          {...form.fieldProps("title")}
        />
        <Textarea
          label="Description"
          required
          hint="What is changing, why, and what has already been tried."
          rows={4}
          {...form.fieldProps("description")}
        />
        <Select
          label="Origin"
          required
          options={[
            { value: "standalone", label: "Standalone" },
            { value: "incident", label: "From incident" },
            { value: "problem", label: "From problem (reference only — problems are Step 4)" },
          ]}
          hint="How this change started. The origin is recorded as provenance and cannot be changed later."
          {...form.fieldProps("origin")}
        />
        {form.values.origin === "incident" ? (
          <TextField
            label="Incident number"
            required
            hint="The incident this change fixes, e.g. INC-000001."
            placeholder="INC-000001"
            {...form.fieldProps("incidentNumber")}
          />
        ) : null}
        {form.values.origin === "problem" ? (
          <TextField
            label="Problem reference"
            required
            hint="Stored unresolved: problems land in Step 4, so this reference is kept as text and is never shown as a real problem record."
            placeholder="PRB-000001"
            {...form.fieldProps("problemRef")}
          />
        ) : null}
        {form.values.changeType === "standard" ? (
          <>
            <Select
              label="Standard template"
              required
              placeholder={
                activeTemplates.length === 0
                  ? "No active templates — create one first"
                  : "Select a template"
              }
              options={activeTemplates.map((t) => ({
                value: t.id,
                label: `${t.name} (v${t.version}) — risk ceiling ${changeRiskLabel(t.riskLevel)}`,
              }))}
              hint="A Standard change must name an existing, active template and version."
              {...form.fieldProps("templateId")}
            />
            {selectedTemplate ? (
              <div>
                <p className="form-note" role="note">
                  Template v{selectedTemplate.version}:{" "}
                  {selectedTemplate.steps.length} steps · risk ceiling{" "}
                  {changeRiskLabel(selectedTemplate.riskLevel)} ·{" "}
                  {selectedTemplate.allowedWindows?.length
                    ? `allowed windows: ${selectedTemplate.allowedWindows.join("; ")}`
                    : "no window restriction recorded"}
                  {selectedTemplate.allowedCiScope
                    ? ` · CI scope: ${selectedTemplate.allowedCiScope}`
                    : ""}
                  {selectedTemplate.preApprovedBy
                    ? ` · pre-approved by ${selectedTemplate.preApprovedBy}`
                    : ""}
                </p>
                {deviates ? (
                  <p className="field-error" role="alert">
                    Deviation from the template
                    {stepsDiffer ? " — the implementation plan differs from the template steps" : ""}
                    {windowCheck === false ? " — the scheduled window is outside the template's allowed windows" : ""}.
                    A deviation voids the template pre-approval and this
                    instance will route as a Normal change instead.
                  </p>
                ) : null}
                {windowCheck === null &&
                form.values.scheduledStart &&
                form.values.scheduledEnd ? (
                  <p className="form-note" role="note">
                    The template's allowed windows could not be checked
                    automatically — confirm the window above is inside
                    them before submitting.
                  </p>
                ) : null}
              </div>
            ) : null}
          </>
        ) : null}
        <Select
          label="Risk level"
          required
          options={CHANGE_RISK_LEVELS.map((r) => ({
            value: r,
            label: changeRiskLabel(r),
          }))}
          hint="Assessed by the requester. Critical requires a CAB policy — the engine checks the policy, not the judgement."
          {...form.fieldProps("riskLevel")}
        />
        <Textarea
          label="Risk assessment"
          required
          hint="What could go wrong, blast radius, who is affected (1–16 KiB)."
          rows={3}
          {...form.fieldProps("riskAssessment")}
        />
        <Textarea
          label="Impact assessment"
          required
          hint="Who and what is affected, and how (1–16 KiB)."
          rows={3}
          {...form.fieldProps("impactAssessment")}
        />
        <Textarea
          label="Implementation plan"
          required
          hint="Ordered steps; each step names the CI, the action, and the expected outcome (1–64 KiB). For a Standard change, start from the template steps."
          rows={5}
          {...form.fieldProps("implementationPlan")}
        />
        <Textarea
          label="Verification plan"
          required
          hint="The checks that will prove the change worked, and the evidence each produces (1–16 KiB)."
          rows={3}
          {...form.fieldProps("verificationPlan")}
        />
        <Textarea
          label="Backout plan"
          required={form.values.backoutNotApplicable === "no"}
          hint="How to undo the change, step by step (1–16 KiB). Required unless explicitly not-applicable."
          rows={3}
          {...form.fieldProps("backoutPlan")}
        />
        <Select
          label="Backout plan not applicable?"
          options={[
            { value: "no", label: "No — a backout plan is provided above" },
            { value: "yes", label: "Yes — no backout exists (reason required)" },
          ]}
          hint="e.g. a one-way data migration with no inverse. The reason is reviewed at approval, and the approval may refuse it."
          {...form.fieldProps("backoutNotApplicable")}
        />
        {form.values.backoutNotApplicable === "yes" ? (
          <TextField
            label="Backout not-applicable reason"
            required
            hint="1–500 characters."
            {...form.fieldProps("backoutReason")}
          />
        ) : null}
        <TextField
          label="Affected CIs"
          hint="Comma-separated CI references (e.g. core-sw-01, edge-fw-01). There is no CMDB yet — these are free-text references, not linked CI records."
          {...form.fieldProps("ciIds")}
        />
        <Select
          label="This change touches no CI"
          options={[
            { value: "no", label: "No — it touches the CIs above" },
            { value: "yes", label: "Yes — no CI is touched (reason required)" },
          ]}
          {...form.fieldProps("noCi")}
        />
        {form.values.noCi === "yes" ? (
          <TextField
            label="No-CI reason"
            required
            hint="1–500 characters."
            {...form.fieldProps("noCiReason")}
          />
        ) : null}
        <TextField
          label="Scheduled start"
          type="datetime-local"
          hint="Optional at draft; required before the change is scheduled. Stored as UTC."
          {...form.fieldProps("scheduledStart")}
        />
        <TextField
          label="Scheduled end"
          type="datetime-local"
          hint="Must be after the scheduled start."
          {...form.fieldProps("scheduledEnd")}
        />
        <TextField
          label="Window timezone"
          hint="IANA timezone name for the window, e.g. UTC or Asia/Kolkata."
          {...form.fieldProps("windowTimezone")}
        />
        <TextField
          label="Approval policy"
          required={
            form.values.changeType === "normal" ||
            form.values.changeType === "emergency"
          }
          hint="Policy id or name. Required for Normal and Emergency changes; optional for Standard (template default)."
          placeholder="e.g. sequential-two-approvers"
          {...form.fieldProps("approvalPolicyId")}
        />
        <Select
          label="Assignee"
          placeholder="Unassigned"
          options={assignable.map((u) => ({
            value: u.username,
            label: `${u.displayName} (${u.username})`,
          }))}
          hint="Only active users holding itsm.change:write can be assigned — the engine enforces this."
          {...form.fieldProps("assigneeId")}
        />
        <TextField
          label="Assignment group"
          hint="Optional group name (at most 100 characters)."
          {...form.fieldProps("assignmentGroup")}
        />
        <p className="form-note">
          {isDesignPreview
            ? "Design preview: creating adds a preview row only. No backend change is made."
            : "Creating a change writes a real record to the ITSM engine as a draft. Approval, scheduling and execution are separate steps on the change detail page."}
        </p>
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={requestClose}>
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

export function ChangesPage() {
  const { notify } = useToast();
  const [realRows, setRealRows] = useState<Change[]>([]);
  const [previewRows, setPreviewRows] = useState<Change[]>(
    isDesignPreview ? PREVIEW_CHANGES : [],
  );
  const [users, setUsers] = useState<UserSummary[]>([]);
  const [roles, setRoles] = useState<Role[]>([]);
  const [templates, setTemplates] = useState<ChangeTemplate[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [prefill, setPrefill] = useState<ChangePrefill | null>(null);
  const [selectedKeys, setSelectedKeys] = useState<string[]>([]);

  const canRead = isDesignPreview || hasPermission(PERM_CHANGE_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_CHANGE_WRITE);
  const rows = isDesignPreview ? previewRows : realRows;
  const assignable = useMemo(
    () => assignableChangeUsers(users, roles),
    [users, roles],
  );

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const api = getApi();
    const res = await api.listChanges({ limit: 100 });
    if (!res.ok) {
      setError(res.error);
      setLoading(false);
      return;
    }
    setRealRows(res.data.changes);
    // User/role/template lists only narrow pickers; a failure here
    // must not fail the change list.
    const [usersRes, rolesRes, templatesRes] = await Promise.all([
      api.listUsers(),
      api.listRoles(),
      api.listChangeTemplates(),
    ]);
    if (usersRes.ok) setUsers(usersRes.data);
    if (rolesRes.ok) setRoles(rolesRes.data);
    if (templatesRes.ok) setTemplates(templatesRes.data);
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  // Create-from-incident: the Incident detail page sets the prefill
  // and navigates here; open the create form pre-filled, once.
  useEffect(() => {
    const pending = takePendingChangePrefill();
    if (pending) {
      setPrefill(pending);
      setDialogOpen(true);
    }
  }, []);

  const submitCreate = async (values: CreateFormValues) => {
    const ciIds = values.ciIds
      .split(",")
      .map((c) => c.trim())
      .filter(Boolean);
    const changeType = values.changeType as ChangeType;
    const origin =
      values.origin === "incident"
        ? "incident"
        : values.origin === "problem"
          ? "problem"
          : "standalone";
    const base = {
      title: values.title.trim(),
      description: values.description.trim(),
      changeType,
      riskLevel: values.riskLevel as ChangeRiskLevel,
      riskAssessment: values.riskAssessment.trim(),
      impactAssessment: values.impactAssessment.trim(),
      implementationPlan: values.implementationPlan.trim(),
      verificationPlan: values.verificationPlan.trim(),
      backoutPlan:
        values.backoutNotApplicable === "yes"
          ? undefined
          : values.backoutPlan.trim() || undefined,
      backoutNotApplicable: values.backoutNotApplicable === "yes",
      backoutNotApplicableReason:
        values.backoutNotApplicable === "yes"
          ? values.backoutReason.trim()
          : undefined,
      configurationItemIds: ciIds.length > 0 ? ciIds : undefined,
      noCi: values.noCi === "yes",
      noCiReason:
        values.noCi === "yes" ? values.noCiReason.trim() : undefined,
      scheduledStart: values.scheduledStart
        ? new Date(values.scheduledStart).toISOString()
        : undefined,
      scheduledEnd: values.scheduledEnd
        ? new Date(values.scheduledEnd).toISOString()
        : undefined,
      windowTimezone: values.windowTimezone.trim() || undefined,
      approvalPolicyId: values.approvalPolicyId.trim() || undefined,
      assigneeId: values.assigneeId || undefined,
      assignmentGroup: values.assignmentGroup.trim() || undefined,
    };
    if (isDesignPreview) {
      const now = new Date().toISOString();
      const number = `CHG-${String(previewRows.length + 1).padStart(6, "0")}`;
      setPreviewRows((prev) => [
        {
          ...PREVIEW_CHANGES[0],
          id: `preview-chg-${prev.length + 1}`,
          number,
          version: 1,
          title: base.title,
          description: base.description,
          changeType,
          origin: changeType === "standard" ? "standard-template" : origin,
          templateId:
            changeType === "standard" ? values.templateId || null : null,
          templateVersion: changeType === "standard" ? 1 : null,
          linkedIncidentIds:
            origin === "incident" ? [values.incidentNumber.trim()] : [],
          linkedProblemIds:
            origin === "problem" ? [values.problemRef.trim()] : [],
          configurationItemIds: ciIds,
          noCi: base.noCi,
          noCiReason: base.noCiReason ?? null,
          riskLevel: base.riskLevel,
          riskAssessment: base.riskAssessment,
          impactAssessment: base.impactAssessment,
          implementationPlan: base.implementationPlan,
          verificationPlan: base.verificationPlan,
          backoutPlan: base.backoutPlan ?? null,
          backoutNotApplicable: base.backoutNotApplicable,
          backoutNotApplicableReason: base.backoutNotApplicableReason ?? null,
          scheduledStart: base.scheduledStart ?? null,
          scheduledEnd: base.scheduledEnd ?? null,
          windowTimezone: base.windowTimezone ?? null,
          lifecycleState: "draft",
          approvalState: "not-required",
          approvalInstance: null,
          approvalInstanceId: null,
          approvalPolicyId: base.approvalPolicyId ?? null,
          assigneeId: base.assigneeId ?? null,
          assignmentGroup: base.assignmentGroup ?? null,
          createdAt: now,
          updatedAt: now,
        },
        ...prev,
      ]);
      notify("success", "Preview only — no backend change was made");
      setDialogOpen(false);
      setPrefill(null);
      navigate(`/app/changes/${number}`);
      return;
    }
    const api = getApi();
    const res =
      origin === "incident"
        ? await api.createChangeFromIncident({
            incidentNumber: values.incidentNumber.trim(),
            ...base,
          })
        : await api.createChange({
            ...base,
            origin,
            templateId:
              changeType === "standard" ? values.templateId : undefined,
            linkedProblemIds:
              origin === "problem" ? [values.problemRef.trim()] : undefined,
          });
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify("success", `Change ${res.data.number} created.`);
    setDialogOpen(false);
    setPrefill(null);
    navigate(`/app/changes/${res.data.number}`);
  };

  const assigneeOptions = useMemo(() => {
    const values = new Set<string>();
    rows.forEach((r) => {
      if (r.assigneeId) values.add(r.assigneeId);
    });
    return [...values].sort();
  }, [rows]);

  const columns: Column<Change>[] = [
    {
      key: "number",
      header: "Number",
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
      key: "type",
      header: "Type",
      sortable: true,
      sortValue: (r) => r.changeType,
      render: (r) => changeTypeLabel(r.changeType),
    },
    {
      key: "lifecycle",
      header: "Lifecycle",
      sortable: true,
      sortValue: (r) => r.lifecycleState,
      render: (r) => (
        <Badge tone={lifecycleTone(r.lifecycleState)}>
          {changeLifecycleLabel(r.lifecycleState)}
        </Badge>
      ),
    },
    {
      key: "approval",
      header: "Approval",
      sortable: true,
      sortValue: (r) => r.approvalState,
      render: (r) => (
        <Badge tone={approvalTone(r.approvalState)}>
          {changeApprovalLabel(r.approvalState)}
        </Badge>
      ),
    },
    {
      key: "execution",
      header: "Execution",
      sortable: true,
      sortValue: (r) => r.executionState,
      hideable: true,
      render: (r) => changeExecutionLabel(r.executionState),
    },
    {
      key: "verification",
      header: "Verification",
      sortable: true,
      sortValue: (r) => r.verificationState,
      hideable: true,
      render: (r) => changeVerificationLabel(r.verificationState),
    },
    {
      key: "risk",
      header: "Risk",
      sortable: true,
      sortValue: (r) => r.riskLevel,
      render: (r) => (
        <Badge tone={riskTone(r.riskLevel)}>
          {changeRiskLabel(r.riskLevel)}
        </Badge>
      ),
    },
    {
      key: "window",
      header: "Scheduled window",
      sortable: true,
      sortValue: (r) => r.scheduledStart ?? "",
      hideable: true,
      render: (r) =>
        r.scheduledStart
          ? `${formatDateTime(r.scheduledStart)} → ${formatDateTime(r.scheduledEnd)}${r.windowTimezone ? ` (${r.windowTimezone})` : ""}`
          : "Unscheduled",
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
    <div>
      <PageHeader
        title="Changes"
        description="Native change records managed by the Molecule ITSM engine. Lifecycle, approval, execution and verification are four separate states — a change is never reduced to a single status."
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
              setPrefill(null);
              setDialogOpen(true);
            }}
          >
            New change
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
          title="You don't have permission to view changes"
          description="Your account does not have the itsm.change:read permission."
          details="Missing permission: itsm.change:read"
        />
      ) : loading ? (
        <>
          <LoadingState label="Loading changes…" />
          <Skeleton lines={4} label="Loading changes" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view changes"
              : "Could not load changes"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account does not have the itsm.change:read permission."
              : "The change list could not be loaded."
          }
          details={error.message}
          onRetry={() => void load()}
        />
      ) : (
        <DataTable<Change>
          columns={columns}
          rows={rows}
          rowKey={(r) => r.number}
          searchPlaceholder="Search changes"
          searchText={(r) =>
            `${r.number} ${r.title} ${r.changeType} ${r.riskLevel} ${r.assigneeId ?? ""} ${r.assignmentGroup ?? ""}`
          }
          emptyTitle="No changes yet"
          emptyDescription="No change records exist yet. Create the first one to start planning a controlled change."
          emptyAction={
            canWrite ? (
              <Button
                variant="primary"
                onClick={() => {
                  setPrefill(null);
                  setDialogOpen(true);
                }}
              >
                New change
              </Button>
            ) : undefined
          }
          filters={[
            {
              key: "type",
              label: "Type",
              options: CHANGE_TYPES.map((t) => ({
                value: t,
                label: changeTypeLabel(t),
              })),
              getValue: (r) => r.changeType,
            },
            {
              key: "state",
              label: "Lifecycle state",
              options: CHANGE_LIFECYCLE_STATES.map((s) => ({
                value: s,
                label: changeLifecycleLabel(s),
              })),
              getValue: (r) => r.lifecycleState,
            },
            {
              key: "risk",
              label: "Risk",
              options: CHANGE_RISK_LEVELS.map((r) => ({
                value: r,
                label: changeRiskLabel(r),
              })),
              getValue: (r) => r.riskLevel,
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
      {dialogOpen ? (
        <Dialog
          title={prefill ? `New change from ${prefill.incidentNumber}` : "New change"}
          onClose={() => {
            setDialogOpen(false);
            setPrefill(null);
          }}
          size="large"
        >
          <CreateChangeForm
            assignable={assignable}
            templates={templates}
            prefill={prefill}
            onClose={() => {
              setDialogOpen(false);
              setPrefill(null);
            }}
            onSubmit={submitCreate}
          />
        </Dialog>
      ) : null}
    </div>
  );
}
