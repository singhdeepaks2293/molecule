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
  ChangeApprovalPolicy,
  ChangeRiskLevel,
  ChangeStep,
  ChangeTemplate,
  ChangeType,
  CheckPack,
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
  buildChangePolicy,
  changeApprovalLabel,
  changeApproverUsers,
  changeExecutionLabel,
  changeLifecycleLabel,
  changePolicyTypeLabel,
  changePrefillSourceLabel,
  changeRiskLabel,
  changeTypeLabel,
  changeVerificationLabel,
  formatDateTime,
  takePendingChangePrefill,
  templateDeviation,
  type ChangePrefill,
} from "../lib/itsm";
import {
  ChangesSecondary,
  ChangesStaleBanner,
  ChangesWorkspace,
  safeChangeError,
  useChangesLoad,
} from "./ChangesWorkspace";

function riskTone(r: string | null): "danger" | "warning" | "info" | "muted" {
  if (r === "critical") return "danger";
  if (r === "high") return "warning";
  if (r === "medium") return "info";
  if (r === "low" || r === null) return "muted";
  return "warning"; // unknown risk never looks low/benign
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
      return "warning"; // unknown state never looks benign
  }
}

function approvalTone(s: string): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (s) {
    case "pending":
    case "revalidation-required":
    case "retrospective-pending":
      return "warning";
    case "approved":
      return "ok";
    case "rejected":
    case "expired":
    case "revoked":
      return "danger";
    default:
      return "warning"; // unknown state never looks benign
  }
}

/** One step title per line of the steps textarea. */
function parseStepTitles(text: string): string[] {
  return text
    .split("\n")
    .map((s) => s.trim())
    .filter(Boolean);
}

function parseUsernames(text: string): string[] {
  return text
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
}

type CreateFormValues = {
  title: string;
  description: string;
  changeType: string;
  origin: string;
  incidentNumber: string;
  problemRef: string;
  requestRef: string;
  templateId: string;
  riskLevel: string;
  riskAssessment: string;
  impactAssessment: string;
  implementationPlan: string;
  stepsText: string;
  verificationPlan: string;
  checkPack: string;
  backoutPlan: string;
  backoutNotApplicable: string;
  backoutReason: string;
  ciIds: string;
  noCi: string;
  noCiReason: string;
  scheduledStart: string;
  scheduledEnd: string;
  windowTimezone: string;
  unscheduled: string;
  policyType: string;
  policyDeciders: string;
  policySteps: string;
  policyExpiryMinutes: string;
  allowsRetrospective: string;
};

function CreateChangeForm({
  approvers,
  templates,
  checkPacks,
  prefill,
  onClose,
  onSubmit,
}: {
  approvers: UserSummary[];
  templates: ChangeTemplate[];
  checkPacks: CheckPack[];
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
      origin: prefill?.origin ?? "standalone",
      incidentNumber: prefill?.incidentNumber ?? "",
      problemRef: prefill?.problemNumber ?? "",
      requestRef: prefill?.requestNumber ?? "",
      templateId: "",
      riskLevel: "medium",
      riskAssessment: "",
      impactAssessment: "",
      implementationPlan: "",
      stepsText: "",
      verificationPlan: "",
      checkPack: "",
      backoutPlan: "",
      backoutNotApplicable: "no",
      backoutReason: "",
      ciIds: prefill ? prefill.configurationItemIds.join(", ") : "",
      noCi: "no",
      noCiReason: "",
      scheduledStart: "",
      scheduledEnd: "",
      windowTimezone: "UTC",
      unscheduled: "no",
      policyType: "none",
      policyDeciders: "",
      policySteps: "",
      policyExpiryMinutes: "1440",
      allowsRetrospective: "no",
    },
    fields: {
      title: { label: "Title", id: "change-title" },
      description: { label: "Description", id: "change-description" },
      changeType: { label: "Change type", id: "change-type" },
      origin: { label: "Creation path", id: "change-origin" },
      incidentNumber: { label: "Incident number", id: "change-incident" },
      problemRef: { label: "Problem reference", id: "change-problem-ref" },
      requestRef: { label: "Request reference", id: "change-request-ref" },
      templateId: { label: "Standard template", id: "change-template" },
      riskLevel: { label: "Risk level", id: "change-risk" },
      riskAssessment: { label: "Risk assessment", id: "change-risk-assessment" },
      impactAssessment: { label: "Impact assessment", id: "change-impact-assessment" },
      implementationPlan: { label: "Implementation plan", id: "change-implementation-plan" },
      stepsText: { label: "Implementation steps", id: "change-steps" },
      verificationPlan: { label: "Verification plan", id: "change-verification-plan" },
      checkPack: { label: "Check pack (pre/post verification)", id: "change-check-pack" },
      backoutPlan: { label: "Backout plan", id: "change-backout-plan" },
      backoutNotApplicable: { label: "Backout not applicable", id: "change-backout-na" },
      backoutReason: { label: "Backout not-applicable reason", id: "change-backout-reason" },
      ciIds: { label: "Affected CIs", id: "change-cis" },
      noCi: { label: "No CI touched", id: "change-no-ci" },
      noCiReason: { label: "No-CI reason", id: "change-no-ci-reason" },
      scheduledStart: { label: "Scheduled start", id: "change-window-start" },
      scheduledEnd: { label: "Scheduled end", id: "change-window-end" },
      windowTimezone: { label: "Window timezone", id: "change-window-tz" },
      unscheduled: { label: "Unscheduled", id: "change-unscheduled" },
      policyType: { label: "Approval policy", id: "change-policy" },
      policyDeciders: { label: "Policy deciders", id: "change-policy-deciders" },
      policySteps: { label: "Policy steps", id: "change-policy-steps" },
      policyExpiryMinutes: { label: "Approval expiry (minutes)", id: "change-policy-expiry" },
      allowsRetrospective: { label: "Allows retrospective execution", id: "change-policy-retro" },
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
      policyExpiryMinutes: (v) => {
        if (v.trim() === "") return undefined;
        const n = Number(v);
        if (!Number.isInteger(n) || n < 1 || n > 43200)
          return "Expiry must be a whole number of minutes between 1 and 43200.";
        return undefined;
      },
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
      if (v.origin === "request" && !v.requestRef.trim()) {
        setLocalError("A request reference is required when the origin is a service request.");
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
      if (v.unscheduled === "yes" && (v.scheduledStart || v.scheduledEnd)) {
        setLocalError("An unscheduled change must not carry a scheduled window — clear the window first.");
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
      // Approval policy: required for Normal/Emergency (the engine
      // refuses requestApproval without one); optional for Standard
      // (the template pre-approval covers it).
      if (
        (v.changeType === "normal" || v.changeType === "emergency") &&
        v.policyType === "none"
      ) {
        setLocalError(
          "Normal and Emergency changes need an approval policy — the engine refuses to request approval without one.",
        );
        return;
      }
      if (v.policyType !== "none") {
        if (v.policyType === "sequential") {
          const steps = v.policySteps
            .split("\n")
            .map((line) => parseUsernames(line))
            .filter((d) => d.length > 0);
          if (steps.length === 0 || steps.length > 10) {
            setLocalError("A sequential policy needs 1–10 steps, each with at least one decider.");
            return;
          }
        } else {
          const deciders = parseUsernames(v.policyDeciders);
          if (deciders.length === 0 || deciders.length > 50) {
            setLocalError("A single or parallel policy needs 1–50 deciders.");
            return;
          }
        }
        const unknown = policyDeciders(v).filter(
          (d) => !approvers.some((u) => u.username === d),
        );
        if (unknown.length > 0) {
          setLocalError(
            `Deciders must be active users holding itsm.change:approve — unknown or ineligible: ${unknown.join(", ")}.`,
          );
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
  // path C, engine `template_deviation`): any deviation voids the
  // pre-approval and routes the instance as Normal. When no steps
  // are typed, the engine copies the template steps, so the
  // effective steps are the template's and there is no deviation.
  const formSteps = parseStepTitles(form.values.stepsText);
  const effectiveSteps =
    formSteps.length > 0
      ? formSteps.map((title) => ({ title }))
      : (selectedTemplate?.steps.map((s) => ({ title: s.title })) ?? []);
  const deviation =
    selectedTemplate !== null
      ? templateDeviation(selectedTemplate, {
          configurationItemIds: form.values.ciIds
            .split(",")
            .map((c) => c.trim())
            .filter(Boolean),
          scheduledStart: form.values.scheduledStart
            ? new Date(form.values.scheduledStart).toISOString()
            : null,
          scheduledEnd: form.values.scheduledEnd
            ? new Date(form.values.scheduledEnd).toISOString()
            : null,
          steps: effectiveSteps,
          riskLevel: (form.values.riskLevel || null) as ChangeRiskLevel | null,
        })
      : null;

  const approverHint =
    approvers.length > 0
      ? `Eligible deciders: ${approvers.map((u) => u.username).join(", ")}.`
      : "No active users holding itsm.change:approve were found — add one before requesting approval.";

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
            Pre-filled from {changePrefillSourceLabel(prefill)}: title,
            description and affected CIs were copied. The change still
            needs its own approval — the source link is evidence, not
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
          label="Creation path"
          required
          options={[
            { value: "standalone", label: "Standalone" },
            { value: "incident", label: "From incident" },
            { value: "problem", label: "From problem" },
            { value: "request", label: "From service request" },
          ]}
          hint="How this change started. The engine records the origin as provenance — it is derived, not typed, and cannot be changed later."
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
            hint="The problem this change fixes, e.g. PRB-000001."
            placeholder="PRB-000001"
            {...form.fieldProps("problemRef")}
          />
        ) : null}
        {form.values.origin === "request" ? (
          <TextField
            label="Request reference"
            required
            hint="The service request this change fulfils, e.g. REQ-000001."
            placeholder="REQ-000001"
            {...form.fieldProps("requestRef")}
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
                  {selectedTemplate.allowedWindows.length > 0
                    ? `allowed windows: ${selectedTemplate.allowedWindows.map((w) => `${formatDateTime(w.start)} → ${formatDateTime(w.end)}`).join("; ")}`
                    : "no window restriction recorded"}
                  {selectedTemplate.allowedCiScope.length > 0
                    ? ` · CI scope: ${selectedTemplate.allowedCiScope.join(", ")}`
                    : ""}
                </p>
                {deviation ? (
                  <p className="field-error" role="alert">
                    Deviation from the template: {deviation}. A deviation
                    voids the template pre-approval and this instance
                    will route as a Normal change instead.
                  </p>
                ) : null}
              </div>
            ) : null}
          </>
        ) : null}
        <Select
          label="Scheduling"
          options={[
            { value: "no", label: "Scheduled — use the window below" },
            { value: "yes", label: "Unscheduled — executes directly when approved, with no window" },
          ]}
          hint="An unscheduled change skips scheduling and executes directly from approved. Standard on-demand changes are the usual case, but any type may be unscheduled — this is also how an emergency change executes immediately for a retrospective approval."
          {...form.fieldProps("unscheduled")}
        />
        <Select
          label="Risk level"
          required
          options={CHANGE_RISK_LEVELS.map((r) => ({
            value: r,
            label: changeRiskLabel(r),
          }))}
          hint="Assessed by the requester. The engine requires an assessed risk before approval can be requested."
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
          label="Implementation steps"
          hint="One step title per line (optional). For a Standard change, leaving this blank copies the template steps; typing different steps is a template deviation."
          rows={4}
          {...form.fieldProps("stepsText")}
        />
        <Textarea
          label="Verification plan"
          required
          hint="The checks that will prove the change worked, and the evidence each produces (1–16 KiB)."
          rows={3}
          {...form.fieldProps("verificationPlan")}
        />
        <Select
          label="Check pack (pre/post verification, optional)"
          options={[
            { value: "", label: "No check pack — manual verification plan only" },
            ...checkPacks
              .filter((pack) => !pack.status || pack.status === "published")
              .map((pack) => ({
                value: `${pack.id}@${pack.currentVersion}`,
                label: `${pack.name} v${pack.currentVersion} — ${pack.platform} · ${pack.changeType} (pinned version)`,
              })),
          ]}
          hint={
            checkPacks.length === 0
              ? "No published check packs were returned — author, test on a device and publish one in Checks first. Attaching a pack pins that exact version; the pre phase runs at creation and before apply, the post phase verifies after apply."
              : "Pins this exact published version to the change: pre-checks run at creation and before apply, post-checks verify after apply (immediate + soak, final verdict). It never silently moves to a newer version."
          }
          {...form.fieldProps("checkPack")}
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
          hint="e.g. a one-way data migration with no inverse. The reason is reviewed at approval, and the approval may refuse it. Rollback is honestly not-supported for such a change."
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
        <Select
          label="Approval policy"
          required={
            form.values.changeType === "normal" ||
            form.values.changeType === "emergency"
          }
          options={[
            { value: "none", label: "None — add a policy before requesting approval" },
            { value: "single", label: changePolicyTypeLabel("single") },
            { value: "sequential", label: changePolicyTypeLabel("sequential") },
            { value: "parallel", label: changePolicyTypeLabel("parallel") },
          ]}
          hint="The approval policy is an inline rule, not a stored policy id: who decides, in what order, and when it expires. Quorum policies are not available (deferred by the engine). For Standard changes the template pre-approval covers the instance, so no policy is needed unless the instance deviates."
          {...form.fieldProps("policyType")}
        />
        {form.values.policyType === "single" ||
        form.values.policyType === "parallel" ? (
          <TextField
            label="Deciders"
            required
            hint={`Comma-separated usernames. ${approverHint}`}
            placeholder="approver-1, approver-2"
            {...form.fieldProps("policyDeciders")}
          />
        ) : null}
        {form.values.policyType === "sequential" ? (
          <Textarea
            label="Approval steps"
            required
            hint={`One step per line; each line is a comma-separated list of usernames for that step. ${approverHint}`}
            rows={3}
            placeholder={"approver-1\napprover-2"}
            {...form.fieldProps("policySteps")}
          />
        ) : null}
        {form.values.policyType !== "none" ? (
          <TextField
            label="Approval expiry (minutes)"
            hint="How long the approval stays pending before it expires (1–43200). Default 1440 (24 hours)."
            {...form.fieldProps("policyExpiryMinutes")}
          />
        ) : null}
        {form.values.changeType === "emergency" &&
        form.values.policyType !== "none" ? (
          <Select
            label="Allows retrospective execution?"
            options={[
              { value: "no", label: "No — execute only after approval" },
              { value: "yes", label: "Yes — may execute before approval, then seek retrospective approval" },
            ]}
            hint="Emergency only. Without this, executing before approval is recorded as a policy violation — it is never presented as approved."
            {...form.fieldProps("allowsRetrospective")}
          />
        ) : null}
        <p className="form-note">
          {isDesignPreview
            ? "Design preview: creating adds a preview row only. No backend change is made."
            : "Creating a change writes a real record to the ITSM engine as a draft. Approval, scheduling and execution are separate steps on the change detail page. Changes have no assignee — the requester owns the record."}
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

/** All deciders named by the policy form (both shapes). */
function policyDeciders(v: CreateFormValues): string[] {
  if (v.policyType === "sequential") {
    return v.policySteps
      .split("\n")
      .flatMap((line) => parseUsernames(line));
  }
  return parseUsernames(v.policyDeciders);
}

function buildPolicy(v: CreateFormValues): ChangeApprovalPolicy | undefined {
  if (v.policyType === "none") return undefined;
  const type = v.policyType as "single" | "sequential" | "parallel";
  const expiry = Number(v.policyExpiryMinutes) || 1440;
  const steps =
    type === "sequential"
      ? v.policySteps
          .split("\n")
          .map((line) => parseUsernames(line))
          .filter((d) => d.length > 0)
      : [];
  return buildChangePolicy(
    type,
    parseUsernames(v.policyDeciders),
    steps,
    expiry,
    v.allowsRetrospective === "yes",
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
  const [checkPacks, setCheckPacks] = useState<CheckPack[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [total, setTotal] = useState<number | null>(null);
  const [loaded, setLoaded] = useState(isDesignPreview);
  const loadGuard = useChangesLoad();
  const [dialogOpen, setDialogOpen] = useState(false);
  const [prefill, setPrefill] = useState<ChangePrefill | null>(null);
  const [selectedKeys, setSelectedKeys] = useState<string[]>([]);

  const canRead = isDesignPreview || hasPermission(PERM_CHANGE_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_CHANGE_WRITE);
  const rows = isDesignPreview ? previewRows : realRows;
  const approvers = useMemo(
    () => changeApproverUsers(users, roles),
    [users, roles],
  );

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const api = getApi();
    const res = await api.listChanges({ limit: 100 });
    if (!res.ok) {
      // Failed refresh keeps last-good rows labelled stale;
      // first-load failure is unavailable, never empty/zero.
      if (!loadGuard.fail(ticket)) setError(res.error);
      setLoading(false);
      return;
    }
    if (!loadGuard.succeed(ticket)) return;
    setError(null);
    setRealRows(res.data.changes);
    setTotal(res.data.total);
    setLoaded(true);
    // User/role/template lists only narrow pickers; a failure here
    // must not fail the change list.
    const [usersRes, rolesRes, templatesRes, packsRes] = await Promise.all([
      api.listUsers(),
      api.listRoles(),
      api.listChangeTemplates(),
      api.listCheckPacks({ status: "published" }).catch(() => null),
    ]);
    if (packsRes && packsRes.ok) setCheckPacks(packsRes.data);
    if (usersRes.ok) setUsers(usersRes.data);
    if (rolesRes.ok) setRoles(rolesRes.data);
    if (templatesRes.ok) setTemplates(templatesRes.data.templates);
    setLoading(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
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
          : values.origin === "request"
            ? "request"
            : "standalone";
    const policy = buildPolicy(values);
    const packAt = values.checkPack.lastIndexOf("@");
    const checkPackId = packAt > 0 ? values.checkPack.slice(0, packAt) : undefined;
    const checkPackVersion = packAt > 0 ? Number(values.checkPack.slice(packAt + 1)) : undefined;
    const steps = parseStepTitles(values.stepsText).map((title) => ({ title }));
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
      unscheduled: values.unscheduled === "yes" ? true : undefined,
      policy,
      steps: steps.length > 0 ? steps : undefined,
      ...(checkPackId ? { checkPackId, checkPackVersion } : {}),
    };
    if (isDesignPreview) {
      const now = new Date().toISOString();
      const number = `CHG-${String(previewRows.length + 1).padStart(6, "0")}`;
      const previewSteps: ChangeStep[] = steps.map((s, i) => ({
        id: `preview-step-${i + 1}`,
        position: i + 1,
        title: s.title,
        ciId: null,
        action: "",
        expectedOutcome: "",
        state: "pending",
        dryRunSupported: true,
        backupSupported: true,
        lockoutRisk: false,
        detail: "",
      }));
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
          linkedRequestIds:
            origin === "request" ? [values.requestRef.trim()] : [],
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
          unscheduled: base.unscheduled ?? false,
          lifecycleState: "draft",
          approvalState: "not-required",
          approval: null,
          approvalInstanceId: null,
          approvalPolicy: policy ?? {},
          steps: previewSteps,
          links:
            origin === "incident"
              ? [
                  {
                    id: "preview-link-new",
                    targetType: "incident" as const,
                    targetId: values.incidentNumber.trim(),
                    linkType: "fixed-by-change" as const,
                    createdBy: "preview",
                    createdAt: now,
                  },
                ]
              : [],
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
            templateId:
              changeType === "standard" ? values.templateId : undefined,
            problemId:
              origin === "problem" ? values.problemRef.trim() : undefined,
            linkedRequestIds:
              origin === "request" ? [values.requestRef.trim()] : undefined,
          });
    if (!res.ok) {
      notify("error", safeChangeError(res.error));
      return;
    }
    notify("success", `Change ${res.data.number} created.`);
    setDialogOpen(false);
    setPrefill(null);
    navigate(`/app/changes/${res.data.number}`);
  };

  const columns: Column<Change>[] = [
    {
      key: "number",
      header: "Number",
      className: "col-id",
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
      sortValue: (r) => r.riskLevel ?? "",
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
          : r.unscheduled
            ? "Unscheduled (on-demand)"
            : "Unscheduled",
    },
    {
      key: "requester",
      header: "Requester",
      sortable: true,
      sortValue: (r) => r.requesterId,
      hideable: true,
      render: (r) => r.requesterId,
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
    <ChangesWorkspace view="ledger">
      <PageHeader
        drawingNo="MOL-CH-001"
        title="Changes"
        description="Native change records managed by the Molecule ITSM engine. Lifecycle, approval, execution and verification are four separate states — a change is never reduced to a single status. Changes have no assignee: the requester owns the record."
        meta={
          <span>
            {loaded
              ? `Showing ${rows.length} of ${total ?? rows.length} changes (latest 100 loaded; search, filters and sorting cover loaded rows only)`
              : "Change total unknown until the ledger loads"}
          </span>
        }
        actions={
          <>
          <Button onClick={() => void load()} disabled={loading}>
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
              setPrefill(null);
              setDialogOpen(true);
            }}
          >
            New change
          </Button>
          </>
        }
      />
      <ChangesStaleBanner staleSince={loadGuard.staleSince} />
      <ChangesSecondary title="Ledger scope — latest 100 loaded, engine total shown">
        <p className="form-note" style={{ margin: 0 }}>
          {loaded
            ? `Showing ${rows.length} of ${total ?? rows.length} changes (latest 100 loaded; search, filters and sorting cover loaded rows only). Lifecycle, approval, execution and verification are separate states — approved is not executed and executed is not verified.`
            : "Change total unknown until the ledger loads."}
        </p>
      </ChangesSecondary>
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
      ) : loading && !loaded ? (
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
          details={safeChangeError(error)}
          onRetry={() => void load()}
        />
      ) : (
        <DataTable<Change>
          columns={columns}
          rows={rows}
          rowKey={(r) => r.number}
          searchPlaceholder="Search changes"
          searchText={(r) =>
            `${r.number} ${r.title} ${r.changeType} ${r.riskLevel ?? ""} ${r.requesterId}`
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
              getValue: (r) => r.riskLevel ?? "",
            },
            {
              key: "requester",
              label: "Requester",
              options: [...new Set(rows.map((r) => r.requesterId))].sort(),
              getValue: (r) => r.requesterId,
            },
          ]}
          selectable
          selectedKeys={selectedKeys}
          onSelectionChange={setSelectedKeys}
        />
      )}
      {dialogOpen ? (
        <Dialog
          title={prefill ? `New change from ${changePrefillSourceLabel(prefill)}` : "New change"}
          onClose={() => {
            setDialogOpen(false);
            setPrefill(null);
          }}
          size="large"
        >
          <CreateChangeForm
            approvers={approvers}
            templates={templates}
            checkPacks={checkPacks}
            prefill={prefill}
            onClose={() => {
              setDialogOpen(false);
              setPrefill(null);
            }}
            onSubmit={submitCreate}
          />
        </Dialog>
      ) : null}
    </ChangesWorkspace>
  );
}
