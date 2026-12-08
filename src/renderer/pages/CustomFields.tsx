import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  PageHeader,
  Select,
  TextField,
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
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import {
  combineValidators,
  matchesPattern,
  maxLength,
  required,
  useForm,
  useUnsavedChanges,
} from "../lib/forms";
import type {
  ApiError,
  CustomFieldDefinition,
  CustomFieldMigrationReport,
  CustomFieldRecordType,
  CustomFieldType,
} from "../../shared/ipc";
import { PERM_CUSTOM_FIELDS } from "../lib/itsm";
import {
  CustomFieldsSecondary,
  CustomFieldsStaleBanner,
  CustomFieldsWorkspace,
  safeCustomFieldError,
  useCustomFieldsLoad,
} from "./CustomFieldsWorkspace";
import { formatDateTime } from "../lib/itsm";

// Every engine type (rust CUSTOM_FIELD_TYPES) and record type
// (CUSTOM_FIELD_RECORD_TYPES) — the UI must not hide engine capability.
const FIELD_TYPES: CustomFieldType[] = [
  "text", "textarea", "number", "integer", "decimal", "date", "datetime",
  "enum", "multi-choice", "boolean", "duration", "url", "email",
  "ip-address", "subnet", "mac-address", "hostname", "ci-reference",
  "user-reference", "record-reference",
];
const RECORD_TYPES: CustomFieldRecordType[] = [
  "incident", "change", "problem", "request", "ci", "catalog", "knowledge",
];
const OPTION_TYPES = new Set(["enum", "multi-choice"]);
const NUMERIC_TYPES = new Set(["number", "integer", "decimal", "duration"]);
const LENGTH_TYPES = new Set(["text", "textarea"]);

type DefFormValues = {
  recordType: string;
  key: string;
  label: string;
  fieldType: string;
  required: string;
  options: string;
  minValue: string;
  maxValue: string;
  maxLength: string;
};

function DefinitionForm({
  initial,
  editing,
  onClose,
  onSubmit,
}: {
  initial: DefFormValues;
  editing: boolean;
  onClose: () => void;
  onSubmit: (values: DefFormValues) => void;
}) {
  const form = useForm<DefFormValues>({
    initialValues: initial,
    fields: {
      recordType: { label: "Record type", id: "cf-record-type" },
      key: { label: "Key", id: "cf-key" },
      label: { label: "Label", id: "cf-label" },
      fieldType: { label: "Field type", id: "cf-type" },
      required: { label: "Required", id: "cf-required" },
      options: { label: "Options", id: "cf-options" },
      minValue: { label: "Minimum value", id: "cf-min" },
      maxValue: { label: "Maximum value", id: "cf-max" },
      maxLength: { label: "Maximum length", id: "cf-maxlength" },
    },
    validators: {
      key: editing
        ? undefined
        : combineValidators(
            required("A key is required."),
            matchesPattern(
              /^[a-z][a-z0-9_]*$/,
              "Use a lowercase key starting with a letter (letters, digits, underscores).",
            ),
            maxLength(64, "Key must be at most 64 characters."),
          ),
      label: combineValidators(
        required("A label is required."),
        maxLength(100, "Label must be at most 100 characters."),
      ),
    },
    onSubmit,
  });
  const unsaved = useUnsavedChanges(form.dirty);
  const requestClose = () => unsaved.requestLeave(onClose);
  const fieldType = form.values.fieldType as CustomFieldType;

  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        {!editing ? (
          <Select
            label="Record type"
            required
            options={RECORD_TYPES}
            hint="Which records carry this field. Immutable once created."
            {...form.fieldProps("recordType")}
          />
        ) : null}
        {!editing ? (
          <TextField
            label="Key"
            required
            hint="Immutable once created. Lowercase, starts with a letter."
            {...form.fieldProps("key")}
          />
        ) : (
          <p className="form-note">
            Record type <span className="mono">{initial.recordType}</span>, key{" "}
            <span className="mono">{initial.key}</span> and field type{" "}
            <span className="mono">{initial.fieldType}</span> are immutable.
          </p>
        )}
        <TextField label="Label" required {...form.fieldProps("label")} />
        {!editing ? (
          <Select
            label="Field type"
            required
            options={FIELD_TYPES}
            hint="The type is immutable once created. All engine field types are listed."
            {...form.fieldProps("fieldType")}
          />
        ) : null}
        <label style={{ display: "block", margin: "4px 0 12px" }}>
          <input
            type="checkbox"
            checked={form.values.required === "true"}
            onChange={(e) =>
              form.setValue("required", e.target.checked ? "true" : "false")
            }
          />{" "}
          Required — enforced by the engine for this record type
        </label>
        {OPTION_TYPES.has(fieldType) ? (
          <TextField
            label="Options"
            hint="Comma-separated. Retiring an option later keeps existing stored values — they are never deleted or coerced."
            {...form.fieldProps("options")}
          />
        ) : null}
        {NUMERIC_TYPES.has(fieldType) || fieldType === "date" ? (
          <>
            <TextField
              label="Minimum value"
              hint={
                fieldType === "date"
                  ? "Optional date, YYYY-MM-DD."
                  : "Optional number."
              }
              {...form.fieldProps("minValue")}
            />
            <TextField
              label="Maximum value"
              hint={
                fieldType === "date"
                  ? "Optional date, YYYY-MM-DD."
                  : "Optional number."
              }
              {...form.fieldProps("maxValue")}
            />
          </>
        ) : null}
        {LENGTH_TYPES.has(fieldType) ? (
          <TextField
            label="Maximum length"
            hint="Optional maximum number of characters."
            inputMode="numeric"
            {...form.fieldProps("maxLength")}
          />
        ) : null}
        <p className="form-note">
          {isDesignPreview
            ? "Design preview: saving updates the preview rows only. No backend change is made."
            : "Deprecating a definition preserves existing values and refuses new ones."}
        </p>
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={requestClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            {editing ? "Save changes" : "Create definition"}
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

export function CustomFieldsPage() {
  const { notify } = useToast();
  const [rows, setRows] = useState<CustomFieldDefinition[]>([]);
  const [previewRows, setPreviewRows] = useState<CustomFieldDefinition[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [editing, setEditing] = useState<CustomFieldDefinition | null>(null);
  const [deprecateTarget, setDeprecateTarget] = useState<CustomFieldDefinition | null>(null);
  const [report, setReport] = useState<CustomFieldMigrationReport | null>(null);
  const [migratingId, setMigratingId] = useState<string | null>(null);
  const [hasLoaded, setHasLoaded] = useState(isDesignPreview);
  const [recordType, setRecordType] = useState<CustomFieldRecordType>("incident");
  const loadGuard = useCustomFieldsLoad();

  const canManage = isDesignPreview || hasPermission(PERM_CUSTOM_FIELDS);
  const data = (isDesignPreview ? previewRows : rows).filter((r) => r.recordType === recordType);

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const res = await getApi().listCustomFieldDefinitions(true, recordType);
    if (!res.ok) {
      // Failed refresh keeps last-good rows labelled stale;
      // first-load failure is unavailable, never zero definitions.
      if (!loadGuard.fail(ticket)) setError(res.error);
    } else if (loadGuard.succeed(ticket)) {
      setRows(res.data);
      setError(null);
      setHasLoaded(true);
    }
    setLoading(false);
    // loadGuard identity changes with stale state; begin/fail/succeed
    // are stable in effect via refs.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [recordType]);

  useEffect(() => {
    void load();
  }, [load]);

  const parseOptions = (raw: string) =>
    raw
      .split(",")
      .map((o) => o.trim())
      .filter(Boolean);

  const submitDefinition = async (values: DefFormValues) => {
    const options = OPTION_TYPES.has(values.fieldType)
      ? parseOptions(values.options)
      : undefined;
    const bounded = NUMERIC_TYPES.has(values.fieldType) || values.fieldType === "date";
    const minValue =
      !bounded || values.minValue.trim() === ""
        ? undefined
        : NUMERIC_TYPES.has(values.fieldType)
          ? Number(values.minValue)
          : values.minValue.trim();
    const maxValue =
      !bounded || values.maxValue.trim() === ""
        ? undefined
        : NUMERIC_TYPES.has(values.fieldType)
          ? Number(values.maxValue)
          : values.maxValue.trim();
    const maxLength =
      !LENGTH_TYPES.has(values.fieldType) || values.maxLength.trim() === ""
        ? undefined
        : Number(values.maxLength);
    if (isDesignPreview) {
      const now = new Date().toISOString();
      if (editing) {
        setPreviewRows((prev) =>
          prev.map((d) =>
            d.id === editing.id
              ? {
                  ...d,
                  label: values.label,
                  required: values.required === "true",
                  options: options ?? d.options,
                  updatedAt: now,
                }
              : d,
          ),
        );
      } else {
        setPreviewRows((prev) => [
          ...prev,
          {
            id: `preview-cf-${prev.length + 1}`,
            recordType: values.recordType as CustomFieldRecordType,
            key: values.key,
            label: values.label,
            fieldType: values.fieldType as CustomFieldType,
            required: values.required === "true",
            options: options ?? [],
            minValue: minValue != null ? String(minValue) : null,
            maxValue: maxValue != null ? String(maxValue) : null,
            maxLength: maxLength ?? null,
            status: "active",
            version: 1,
            createdBy: "preview-admin",
            createdAt: now,
            updatedAt: now,
          },
        ]);
      }
      notify("success", "Preview only — no backend change was made");
      setDialogOpen(false);
      setEditing(null);
      return;
    }
    const api = getApi();
    const res = editing
      ? await api.updateCustomFieldDefinition({
          id: editing.id,
          label: values.label,
          required: values.required === "true",
          options,
          minValue,
          maxValue,
          maxLength,
        })
      : await api.createCustomFieldDefinition({
          recordType: values.recordType as CustomFieldRecordType,
          key: values.key.trim(),
          label: values.label,
          fieldType: values.fieldType as CustomFieldType,
          required: values.required === "true",
          options,
          minValue,
          maxValue,
          maxLength,
        });
    if (!res.ok) {
      notify("error", safeCustomFieldError(res.error));
      return;
    }
    notify(
      "success",
      editing
        ? `Definition ${res.data.key} updated.`
        : `Definition ${res.data.key} created.`,
    );
    setDialogOpen(false);
    setEditing(null);
    if (!editing && values.recordType !== recordType) {
      setRecordType(values.recordType as CustomFieldRecordType);
    } else {
      await load();
    }
  };

  const runDeprecate = async () => {
    if (!deprecateTarget) return;
    const target = deprecateTarget;
    setDeprecateTarget(null);
    if (isDesignPreview) {
      setPreviewRows((prev) =>
        prev.map((d) =>
          d.id === target.id ? { ...d, status: "deprecated" as const } : d,
        ),
      );
      notify("success", "Preview only — no backend change was made");
      return;
    }
    const res = await getApi().deprecateCustomFieldDefinition(target.id);
    if (!res.ok) {
      notify("error", safeCustomFieldError(res.error));
      return;
    }
    notify(
      "success",
      `Definition ${target.key} deprecated. Existing values are preserved; no new values are accepted.`,
    );
    await load();
  };

  const runMigrate = async (def: CustomFieldDefinition) => {
    setMigratingId(def.id);
    if (isDesignPreview) {
      setReport({
        definitionId: def.id,
        key: def.key,
        definitionVersion: def.version,
        checked: 0,
        valid: 0,
        invalid: [],
        retiredOptions: [],
        note: "Design preview — no values checked.",
      });
      setMigratingId(null);
      return;
    }
    const res = await getApi().migrateCustomFieldValues(def.id);
    setMigratingId(null);
    if (!res.ok) {
      notify("error", safeCustomFieldError(res.error));
      return;
    }
    setReport(res.data);
  };

  const columns: Column<CustomFieldDefinition>[] = [
    {
      key: "recordType",
      header: "Record type",
      sortable: true,
      sortValue: (r) => r.recordType,
      render: (r) => r.recordType,
    },
    {
      key: "key",
      header: "Key",
      sortable: true,
      sortValue: (r) => r.key,
      render: (r) => <span className="mono">{r.key}</span>,
    },
    {
      key: "label",
      header: "Label",
      sortable: true,
      sortValue: (r) => r.label,
      render: (r) => r.label,
    },
    {
      key: "fieldType",
      header: "Type",
      sortable: true,
      sortValue: (r) => r.fieldType,
      render: (r) => r.fieldType,
    },
    {
      key: "required",
      header: "Required",
      render: (r) => (
        <Badge tone={r.required ? "warning" : "muted"}>
          {r.required ? "Required" : "Optional"}
        </Badge>
      ),
    },
    {
      key: "options",
      header: "Options",
      hideable: true,
      render: (r) => (r.options.length > 0 ? r.options.join(", ") : "—"),
    },
    {
      key: "status",
      header: "Status",
      sortable: true,
      sortValue: (r) => r.status,
      render: (r) => (
        <Badge
          tone={
            r.status === "active"
              ? "ok"
              : r.status === "deprecated"
                ? "muted"
                : "warning"
          }
        >
          {r.status === "active"
            ? "Active"
            : r.status === "deprecated"
              ? "Deprecated"
              : "Unknown status"}
        </Badge>
      ),
    },
    {
      key: "version",
      header: "Version",
      sortable: true,
      sortValue: (r) => r.version,
      hideable: true,
      render: (r) => String(r.version),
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
        <>
          <Button
            disabled={!canManage}
            title={
              canManage
                ? undefined
                : "Requires the itsm.custom-fields:manage permission (Admin only)."
            }
            onClick={() => {
              setEditing(r);
              setDialogOpen(true);
            }}
          >
            Edit
          </Button>{" "}
          <Button
            disabled={!canManage || r.status === "deprecated"}
            title={
              !canManage
                ? "Requires the itsm.custom-fields:manage permission (Admin only)."
                : r.status === "deprecated"
                  ? "Already deprecated."
                  : undefined
            }
            onClick={() => setDeprecateTarget(r)}
          >
            Deprecate
          </Button>{" "}
          <Button
            disabled={!canManage || migratingId === r.id}
            title={
              canManage
                ? "Re-validate stored values against the current definition. Nothing is rewritten, deleted, or coerced."
                : "Requires the itsm.custom-fields:manage permission (Admin only)."
            }
            onClick={() => void runMigrate(r)}
          >
            {migratingId === r.id ? "Checking…" : "Check values"}
          </Button>
        </>
      ),
    },
  ];

  const formInitial: DefFormValues = editing
    ? {
        recordType: editing.recordType,
        key: editing.key,
        label: editing.label,
        fieldType: editing.fieldType,
        required: editing.required ? "true" : "false",
        options: editing.options.join(", "),
        minValue: editing.minValue ?? "",
        maxValue: editing.maxValue ?? "",
        maxLength: editing.maxLength != null ? String(editing.maxLength) : "",
      }
    : {
        recordType,
        key: "",
        label: "",
        fieldType: "text",
        required: "false",
        options: "",
        minValue: "",
        maxValue: "",
        maxLength: "",
      };

  return (
    <CustomFieldsWorkspace>
      <PageHeader drawingNo="MOL-CF-001"
        title="Custom Fields"
        description="Admin-only custom-field definitions for every record type. Definitions are versioned; record type, key and type are immutable once created."
        actions={
          <>
          <Button disabled={loading} onClick={() => void load()}>
            Refresh
          </Button>{" "}
          <Button
            variant="primary"
            disabled={!canManage}
            title={
              canManage
                ? undefined
                : "Requires the itsm.custom-fields:manage permission (Admin only)."
            }
            onClick={() => {
              setEditing(null);
              setDialogOpen(true);
            }}
          >
            New definition
          </Button>
          </>
        }
      />
      <CustomFieldsSecondary title="Definition scope — selected record type, loaded rows">
        <p className="form-note">
          {hasLoaded
            ? `${data.length} ${recordType} definition${data.length === 1 ? "" : "s"} loaded (active and deprecated); search, filters and sorting cover loaded rows only.`
            : "Definition total unknown until the first successful load."}
        </p>
      </CustomFieldsSecondary>
      <div style={{ display: "flex", gap: 8, flexWrap: "wrap", margin: "8px 0" }} role="group" aria-label="Record type">
        {RECORD_TYPES.map((rt) => (
          <Button
            key={rt}
            variant={rt === recordType ? "primary" : undefined}
            aria-pressed={rt === recordType}
            onClick={() => setRecordType(rt)}
          >
            {rt}
          </Button>
        ))}
      </div>
      <CustomFieldsStaleBanner staleSince={loadGuard.staleSince} />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      {!canManage && !isDesignPreview ? (
        <ErrorState
          title="You don't have permission to manage custom fields"
          description="Custom-field definitions are Admin-only in Step 2."
          details="Missing permission: itsm.custom-fields:manage"
        />
      ) : loading && !hasLoaded ? (
        <>
          <LoadingState label="Loading custom-field definitions…" />
          <Skeleton lines={4} label="Loading custom-field definitions" />
        </>
      ) : error && !hasLoaded ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view custom fields"
              : "Could not load custom-field definitions"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account does not have the itsm.custom-fields:manage permission."
              : "The definition list could not be loaded."
          }
          details={safeCustomFieldError(error)}
          onRetry={() => void load()}
        />
      ) : (
        <DataTable<CustomFieldDefinition>
          columns={columns}
          rows={data}
          rowKey={(r) => r.id}
          searchPlaceholder="Search definitions"
          searchText={(r) => `${r.recordType} ${r.key} ${r.label} ${r.fieldType} ${r.status}`}
          emptyTitle="No custom fields yet"
          emptyDescription={`No custom-field definitions exist for ${recordType} records yet.`}
          emptyAction={
            canManage ? (
              <Button
                variant="primary"
                onClick={() => {
                  setEditing(null);
                  setDialogOpen(true);
                }}
              >
                New definition
              </Button>
            ) : undefined
          }
          filters={[
            {
              key: "status",
              label: "Status",
              options: ["active", "deprecated"],
              getValue: (r) => r.status,
            },
            {
              key: "fieldType",
              label: "Type",
              options: FIELD_TYPES,
              getValue: (r) => r.fieldType,
            },
            {
              key: "recordType",
              label: "Record type",
              options: RECORD_TYPES,
              getValue: (r) => r.recordType,
            },
          ]}
        />
      )}
      {dialogOpen ? (
        <Dialog
          title={editing ? `Edit ${editing.key}` : "New custom-field definition"}
          onClose={() => {
            setDialogOpen(false);
            setEditing(null);
          }}
          size="large"
        >
          <DefinitionForm
            key={editing ? editing.id : "new"}
            initial={formInitial}
            editing={editing !== null}
            onClose={() => {
              setDialogOpen(false);
              setEditing(null);
            }}
            onSubmit={submitDefinition}
          />
        </Dialog>
      ) : null}
      <ConfirmDialog
        open={deprecateTarget !== null}
        title="Deprecate definition?"
        description={
          deprecateTarget
            ? `Deprecate ${deprecateTarget.key} (${deprecateTarget.label})? Existing stored values are preserved and keep showing on records, but no new values will be accepted for this field.`
            : ""
        }
        confirmLabel="Deprecate"
        onConfirm={() => void runDeprecate()}
        onCancel={() => setDeprecateTarget(null)}
      />
      {report ? (
        <Dialog
          title={`Value check: ${report.key}`}
          onClose={() => setReport(null)}
          actions={<Button onClick={() => setReport(null)}>Close</Button>}
        >
          <dl className="kv-list">
            <dt>Definition version checked</dt>
            <dd>{report.definitionVersion}</dd>
            <dt>Values checked</dt>
            <dd>{report.checked}</dd>
            <dt>Valid</dt>
            <dd>{report.valid}</dd>
            <dt>Invalid</dt>
            <dd>{report.invalid.length}</dd>
            <dt>Retired options</dt>
            <dd>{report.retiredOptions.length}</dd>
          </dl>
          <p className="form-note">{report.note}</p>
          {report.invalid.length > 0 ? (
            <>
              <h3>Invalid values</h3>
              <ul>
                {report.invalid.map((v) => (
                  <li key={v.recordId}>
                    <span className="mono">{v.recordId}</span>: {v.reason}
                  </li>
                ))}
              </ul>
            </>
          ) : null}
          {report.retiredOptions.length > 0 ? (
            <>
              <h3>Retired options (kept, never coerced)</h3>
              <ul>
                {report.retiredOptions.map((v) => (
                  <li key={v.recordId}>
                    <span className="mono">{v.recordId}</span>: {v.reason}
                  </li>
                ))}
              </ul>
            </>
          ) : null}
          <p className="form-note">
            This check never rewrites, deletes, or coerces a stored value.
          </p>
        </Dialog>
      ) : null}
    </CustomFieldsWorkspace>
  );
}
