import { useCallback, useEffect, useState } from "react";
import {
  Button,
  PageHeader,
  Select,
  Textarea,
  TextField,
  ValidationSummary,
} from "../components/primitives";
import { ConfirmDialog, Dialog, ErrorState, LoadingState, Skeleton } from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { AaaWorkspace } from "./AaaWorkspace";
import { useToast } from "../lib/toast";
import {
  combineValidators,
  maxLength,
  required,
  useForm,
} from "../lib/forms";
import type { AaaPolicy, ApiError } from "../../shared/ipc";

const POLICY_TYPES = ["auth", "authz", "accounting"] as const;

type PolicyFormValues = Record<string, string>;

/**
 * The dialog's rich fields are stored as vendor-neutral intent rules
 * on the engine policy (one `key: value` entry per field). The engine
 * stores rules as strings; there is no vendor renderer in this phase.
 */
function rulesFromForm(values: PolicyFormValues): string[] {
  const rules: string[] = [];
  if (values.type) rules.push(`type: ${values.type}`);
  if (values.loginMethods?.trim()) rules.push(`login-methods: ${values.loginMethods.trim()}`);
  if (values.consolePolicy?.trim()) rules.push(`console-policy: ${values.consolePolicy.trim()}`);
  if (values.execAuthz && values.execAuthz !== "not-set") rules.push(`exec-authz: ${values.execAuthz}`);
  if (values.failureBehaviour) rules.push(`failure-behaviour: ${values.failureBehaviour}`);
  rules.push(`emergency-access: ${values.emergencyAccess === "true" ? "preserved" : "disabled"}`);
  return rules;
}

/** Normalise engine rules (opaque JSON) to the renderer's string
 *  form. The renderer stores `key: value` strings; a policy created
 *  elsewhere may hold an object instead, which is rendered the same
 *  way rather than breaking the table. */
function rulesToStrings(rules: unknown): string[] {
  if (Array.isArray(rules)) {
    return rules.map((r) => String(r));
  }
  if (rules && typeof rules === "object") {
    return Object.entries(rules as Record<string, unknown>).map(
      ([k, v]) => `${k}: ${typeof v === "string" ? v : JSON.stringify(v)}`,
    );
  }
  return [];
}

function formFromRules(policy: AaaPolicy): PolicyFormValues {
  const values: PolicyFormValues = { ...EMPTY_POLICY, name: policy.name, description: policy.description };
  for (const rule of rulesToStrings(policy.rules)) {
    const [key, ...rest] = rule.split(":");
    const value = rest.join(":").trim();
    if (key === "type") values.type = value;
    else if (key === "login-methods") values.loginMethods = value;
    else if (key === "console-policy") values.consolePolicy = value;
    else if (key === "exec-authz") values.execAuthz = value;
    else if (key === "failure-behaviour") values.failureBehaviour = value;
    else if (key === "emergency-access") values.emergencyAccess = value === "preserved" ? "true" : "false";
  }
  return values;
}

function formatDate(value: string | undefined): string {
  if (!value) return "—";
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
}

function PolicyDialog({
  initial,
  editing,
  onRequestClose,
  onSubmit,
}: {
  initial: PolicyFormValues;
  editing: boolean;
  onRequestClose: (dirty: boolean, values: PolicyFormValues) => void;
  onSubmit: (values: PolicyFormValues) => void;
}) {
  const [emergencyAccess, setEmergencyAccess] = useState(
    initial.emergencyAccess === "true",
  );

  const form = useForm({
    initialValues: initial,
    fields: {
      name: { label: "Policy name", id: "policy-name" },
      type: { label: "Type", id: "policy-type" },
      loginMethods: { label: "Login methods", id: "policy-login" },
      consolePolicy: { label: "Console policy", id: "policy-console" },
      failureBehaviour: { label: "Failure behaviour", id: "policy-failure" },
      execAuthz: { label: "EXEC / command authorization", id: "policy-exec" },
      description: { label: "Description", id: "policy-description" },
    },
    validators: {
      name: combineValidators(
        required("Policy name is required."),
        maxLength(64, "Policy name must be at most 64 characters."),
      ),
      description: maxLength(280, "Description must be at most 280 characters."),
    },
    onSubmit: (values) => {
      onSubmit({ ...values, emergencyAccess: String(emergencyAccess) });
    },
  });

  const dirty = form.dirty || emergencyAccess !== (initial.emergencyAccess === "true");

  return (
    <Dialog
      title={editing ? "Edit AAA policy" : "New AAA policy"}
      size="large"
      onClose={() => onRequestClose(dirty, { ...form.values, emergencyAccess: String(emergencyAccess) })}
      actions={
        <>
          <Button
            onClick={() =>
              onRequestClose(dirty, { ...form.values, emergencyAccess: String(emergencyAccess) })
            }
          >
            Cancel
          </Button>
          <Button variant="primary" type="submit" form="aaa-policy-form">
            {editing ? "Save changes" : "Create policy"}
          </Button>
        </>
      }
    >
      <form id="aaa-policy-form" onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <TextField
          label="Policy name"
          hint="A name for the vendor-neutral policy."
          disabled={form.isSubmitting}
          required
          {...form.fieldProps("name")}
        />
        <Select
          label="Type"
          hint="Authentication, authorization, or accounting."
          options={POLICY_TYPES.map((t) => ({ value: t, label: t }))}
          disabled={form.isSubmitting}
          {...form.fieldProps("type")}
        />
        <Textarea
          label="Description"
          hint="What this policy is for. Optional."
          rows={3}
          disabled={form.isSubmitting}
          {...form.fieldProps("description")}
        />
        <TextField
          label="Login methods"
          hint="e.g. tacacs, radius, local — in priority order."
          disabled={form.isSubmitting}
          {...form.fieldProps("loginMethods")}
        />
        <TextField
          label="Console policy"
          hint="Which methods apply to console access."
          disabled={form.isSubmitting}
          {...form.fieldProps("consolePolicy")}
        />
        <Select
          label="EXEC / command authorization"
          hint="Command authorization applies where the device family supports it; unsupported families ignore it."
          options={[
            { value: "enabled", label: "Enabled where supported" },
            { value: "disabled", label: "Disabled" },
            { value: "not-set", label: "Not set" },
          ]}
          disabled={form.isSubmitting}
          {...form.fieldProps("execAuthz")}
        />
        <Select
          label="Failure behaviour"
          hint="What happens when the AAA servers are unreachable."
          options={[
            { value: "deny", label: "Deny access" },
            { value: "local-fallback", label: "Fall back to local authentication" },
            { value: "permit", label: "Permit access (not recommended)" },
          ]}
          disabled={form.isSubmitting}
          {...form.fieldProps("failureBehaviour")}
        />
        <label className="checkbox-row">
          <input
            type="checkbox"
            checked={emergencyAccess}
            disabled={form.isSubmitting}
            onChange={(e) => setEmergencyAccess(e.target.checked)}
          />
          <span>
            Preserve local emergency access — local recovery is never removed
            by a policy change.
          </span>
        </label>
        <p className="form-note">
          Policies are vendor-neutral intent: the fields above are stored
          as intent rules on the engine policy. No vendor renderer exists
          in this phase, so nothing is pushed to a device.
        </p>
      </form>
    </Dialog>
  );
}

const EMPTY_POLICY: PolicyFormValues = {
  name: "",
  type: "auth",
  loginMethods: "",
  consolePolicy: "",
  failureBehaviour: "deny",
  execAuthz: "not-set",
  description: "",
  emergencyAccess: "true",
};

export function AaaPoliciesPage() {
  const { notify } = useToast();
  const [realRows, setRealRows] = useState<AaaPolicy[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [backendAvailable, setBackendAvailable] = useState(true);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [editing, setEditing] = useState<AaaPolicy | null>(null);
  const [pendingDiscard, setPendingDiscard] = useState<{
    draft: PolicyFormValues;
  } | null>(null);
  const [discardOpen, setDiscardOpen] = useState(false);

  /** Backend-driven permission: the engine enforces `aaa.intent:write`
   *  for policy create/update. */
  const canManage = isDesignPreview || hasPermission("aaa.intent:write");
  const rows = isDesignPreview ? [] : realRows;

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, policiesRes] = await Promise.all([
      api.getStatus(),
      api.listAaaPolicies(),
    ]);
    if (!statusRes.ok) {
      setError(statusRes.error);
    } else {
      setBackendAvailable(statusRes.data.backendAvailable);
      if (!policiesRes.ok) setError(policiesRes.error);
      else setRealRows(policiesRes.data);
    }
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const submitPolicy = async (values: PolicyFormValues) => {
    if (isDesignPreview) {
      notify("error", "Design preview: policies are not created without a backend.");
      setDialogOpen(false);
      setEditing(null);
      setPendingDiscard(null);
      return;
    }
    const api = getApi();
    const res = editing
      ? await api.updateAaaPolicy({
          id: editing.id,
          name: values.name.trim(),
          description: values.description,
          rules: rulesFromForm(values),
        })
      : await api.createAaaPolicy({
          name: values.name.trim(),
          description: values.description,
          rules: rulesFromForm(values),
        });
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify("success", editing ? `Policy ${res.data.name} updated.` : `Policy ${res.data.name} created.`);
    setDialogOpen(false);
    setEditing(null);
    setPendingDiscard(null);
    await load();
  };

  const columns: Column<AaaPolicy>[] = [
    { key: "name", header: "Policy", sortable: true, sortValue: (r) => r.name, render: (r) => r.name },
    { key: "description", header: "Description", render: (r) => r.description || "—" },
    { key: "rules", header: "Intent rules", render: (r) => rulesToStrings(r.rules).join(" · ") || "—" },
    {
      key: "updated",
      header: "Updated",
      sortable: true,
      sortValue: (r) => r.updatedAt ?? "",
      render: (r) => formatDate(r.updatedAt),
    },
    {
      key: "actions",
      header: "Actions",
      render: (r) => (
        <Button
          disabled={!canManage}
          title={canManage ? undefined : "Requires the aaa.intent:write permission."}
          onClick={() => {
            setEditing(r);
            setPendingDiscard(null);
            setDialogOpen(true);
          }}
        >
          Edit
        </Button>
      ),
    },
  ];

  const handleRequestClose = (dirty: boolean, values: PolicyFormValues) => {
    if (!dirty) {
      setDialogOpen(false);
      setPendingDiscard(null);
      return;
    }
    setPendingDiscard({ draft: values });
    setDialogOpen(false);
    setDiscardOpen(true);
  };

  return (
    <AaaWorkspace active="policies">
      <PageHeader drawingNo="MOL-AA-001"
        title="AAA policies"
        description="Vendor-neutral authentication, authorization, and accounting policies. Policies describe intent; the Rust engine enforces them."
        actions={
          <Button
            variant="primary"
            disabled={!canManage}
            title={canManage ? undefined : "Requires the aaa.intent:write permission."}
            onClick={() => {
              setEditing(null);
              setPendingDiscard(null);
              setDialogOpen(true);
            }}
          >
            New policy
          </Button>
        }
      />
      <p className="form-note" style={{ marginTop: 0, marginBottom: 16 }}>
        Vendor-specific adapters are out of scope for this phase. Policies here are vendor-neutral and are rendered
        to each device family by adapters in a later phase. No vendor-specific screens exist.
      </p>
      {loading ? (
        <>
          <LoadingState label="Loading AAA policies…" />
          <Skeleton lines={4} label="Loading AAA policies" />
        </>
      ) : error ? (
        <ErrorState
          title="Could not load AAA policies"
          description="The policy list could not be loaded from the AAA engine."
          onRetry={() => void load()}
        />
      ) : (
        <>
          {!isDesignPreview && !backendAvailable ? (
            <p className="form-note" role="note">
              The Rust AAA engine is unavailable, so no AAA policies exist
              yet. Check service status on the Health page.
            </p>
          ) : null}
      <DataTable<AaaPolicy>
        columns={columns}
        rows={rows}
        rowKey={(r) => r.id}
        searchPlaceholder="Search policies"
        searchText={(r) => `${r.name} ${r.description} ${rulesToStrings(r.rules).join(" ")}`}
        emptyTitle="No AAA policies yet"
        emptyDescription="No AAA policies have been defined yet."
      />
        </>
      )}
      {dialogOpen ? (
        <PolicyDialog
          initial={pendingDiscard?.draft ?? (editing ? formFromRules(editing) : EMPTY_POLICY)}
          editing={editing !== null}
          onRequestClose={handleRequestClose}
          onSubmit={(values) => void submitPolicy(values)}
        />
      ) : null}
      <ConfirmDialog
        open={discardOpen}
        title="Discard policy?"
        description="You have unsaved changes in the policy form. Closing will discard them."
        confirmLabel="Discard changes"
        onConfirm={() => {
          setDiscardOpen(false);
          setPendingDiscard(null);
        }}
        onCancel={() => {
          setDiscardOpen(false);
          setDialogOpen(true);
        }}
      />
    </AaaWorkspace>
  );
}
