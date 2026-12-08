/**
 * Shared catalog order form (Step 4, domain model §4).
 *
 * Renders the typed request form from a catalog item's field
 * definitions — the form is data, not code. Ordering calls
 * `itsm.catalog.order` (NOT `itsm.request.create`) and creates a
 * service request; the request keeps the catalog item version it
 * started with. NOTE: conditional fields are NOT honoured — the
 * engine validator drops `dependsOnKey`/`dependsOnValue` (and
 * `helpText`/`defaultValue`) on create/update, so every field the
 * item defines is shown. Restoring conditional fields needs an
 * engine change that persists them.
 */
import { useState } from "react";
import {
  Button,
  Select,
  TextField,
  Textarea,
  ValidationSummary,
} from "./primitives";
import { ConfirmDialog } from "./feedback";
import { isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import {
  combineValidators,
  maxLength,
  required,
  useForm,
  useUnsavedChanges,
} from "../lib/forms";
import { navigate } from "../lib/router";
import {
  catalogFieldTypeLabel,
  PREVIEW_REQUEST,
  type CatalogFieldDefinition,
  type CatalogItem,
} from "../lib/itsmStep4";
import { step4Catalog } from "../lib/step4Api";

function fieldInput(
  field: CatalogFieldDefinition,
  value: string,
  onChange: (value: string) => void,
  error?: string,
) {
  const id = `catalog-field-${field.key}`;
  const common = {
    id,
    label: field.label,
    error,
  };
  switch (field.type) {
    case "enum":
      return (
        <Select
          {...common}
          required={field.required}
          options={(field.options ?? []).map((o) => ({ value: o, label: o }))}
          value={value}
          onChange={(e) => onChange(e.target.value)}
        />
      );
    case "boolean":
      return (
        <Select
          {...common}
          required={field.required}
          options={[
            { value: "true", label: "Yes" },
            { value: "false", label: "No" },
          ]}
          value={value}
          onChange={(e) => onChange(e.target.value)}
        />
      );
    case "date":
      return (
        <TextField
          {...common}
          type="date"
          required={field.required}
          value={value}
          onChange={(e) => onChange(e.target.value)}
        />
      );
    case "integer":
      return (
        <TextField
          {...common}
          type="number"
          required={field.required}
          value={value}
          onChange={(e) => onChange(e.target.value)}
        />
      );
    case "text":
    case "ip-address":
    case "subnet":
    case "user-reference":
    case "ci-reference":
    case "mac-address":
    case "hostname":
    case "secret-reference":
      return field.key.toLowerCase().includes("justification") ||
        field.key.toLowerCase().includes("description") ? (
        <Textarea
          {...common}
          required={field.required}
          rows={3}
          value={value}
          onChange={(e) => onChange(e.target.value)}
        />
      ) : (
        <TextField
          {...common}
          required={field.required}
          value={value}
          onChange={(e) => onChange(e.target.value)}
        />
      );
  }
}

export function CatalogOrderForm({
  item,
  onClose,
  onOrdered,
}: {
  item: CatalogItem;
  onClose: () => void;
  /** Called with the created request number (preview or real). */
  onOrdered: (number: string) => void;
}) {
  const { notify } = useToast();
  const [answers, setAnswers] = useState<Record<string, string>>({});
  const [localError, setLocalError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const form = useForm<{ title: string; description: string; dueDate: string }>({
    initialValues: {
      title: `${item.name}`,
      description: "",
      dueDate: "",
    },
    fields: {
      title: { label: "Request title", id: "order-title" },
      description: { label: "Details", id: "order-description" },
      dueDate: { label: "Requested by date", id: "order-due-date" },
    },
    validators: {
      title: combineValidators(
        required("A title is required."),
        maxLength(200, "Title must be at most 200 characters."),
      ),
    },
    onSubmit: async (values) => {
      // Required-field validation for the catalog-defined form.
      for (const field of item.formFields) {
        if (
          field.type === "secret-reference" &&
          (answers[field.key] ?? "").trim() &&
          !/^[A-Za-z0-9_.-]{1,128}$/.test((answers[field.key] ?? "").trim())
        ) {
          setLocalError(
            `“${field.label}” must be a secret-reference name only (letters, digits, underscore, dot, hyphen) — never a secret value.`,
          );
          return;
        }
        if (field.required && !(answers[field.key] ?? "").trim()) {
          setLocalError(
            `“${field.label}” is required for ${item.name}.`,
          );
          return;
        }
      }
      setLocalError(null);
      if (isDesignPreview) {
        notify("success", "Preview only — no backend change was made");
        onOrdered(PREVIEW_REQUEST.number);
        return;
      }
      setSubmitting(true);
      const requestedFields: Record<string, unknown> = {};
      for (const field of item.formFields) {
        const raw = answers[field.key];
        if (raw === undefined || raw === "") continue;
        requestedFields[field.key] =
          field.type === "integer"
            ? Number(raw)
            : field.type === "boolean"
              ? raw === "true"
              : raw;
      }
      const res = await step4Catalog.order({
        catalogItemId: item.id,
        catalogItemVersion: item.version,
        title: values.title.trim(),
        description: values.description.trim() || undefined,
        requestedFields,
        dueDate: values.dueDate || undefined,
      });
      setSubmitting(false);
      if (!res.ok) {
        setLocalError(res.error.message);
        return;
      }
      notify("success", `Request ${res.data.number} created.`);
      onOrdered(res.data.number);
    },
  });
  const unsaved = useUnsavedChanges(form.dirty || Object.keys(answers).length > 0);
  const requestClose = () => unsaved.requestLeave(onClose);

  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        {localError ? (
          <p className="field-error" role="alert">
            {localError}
          </p>
        ) : null}
        <p className="form-note" role="note">
          Ordering <strong>{item.name}</strong> (catalog v{item.version})
          creates a service request. Approval is{" "}
          {item.approvalRequired
            ? "required — the request waits for approval before fulfilment."
            : "not required for this item."}{" "}
          Fulfilment is {item.fulfilmentType}; expected duration{" "}
          {item.expectedDurationMinutes != null ? `${item.expectedDurationMinutes} min` : "not stated"}.
        </p>
        <TextField
          label="Request title"
          required
          hint="Short summary of what you need."
          {...form.fieldProps("title")}
        />
        <Textarea
          label="Details"
          hint="Anything the fulfilment group needs to know."
          rows={3}
          {...form.fieldProps("description")}
        />
        <TextField
          label="Requested by date"
          type="date"
          hint="Optional date you need this by (distinct from the SLA due date)."
          {...form.fieldProps("dueDate")}
        />
        {item.formFields.map((field) => (
          <div key={field.key}>
            {fieldInput(field, answers[field.key] ?? "", (value) =>
              setAnswers((prev) => ({ ...prev, [field.key]: value })),
            )}
            <p className="form-note">
              {catalogFieldTypeLabel(field.type)}
              {field.required ? " — required" : " — optional"}
            </p>
          </div>
        ))}
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={requestClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting || submitting}>
            Submit request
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

/** Navigate to a request after ordering, from either surface. */
export function goToRequest(number: string): void {
  navigate(`/app/requests/${number}`);
}
