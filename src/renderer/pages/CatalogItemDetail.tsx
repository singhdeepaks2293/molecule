import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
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
  CATALOG_CATEGORIES,
  catalogFieldTypeLabel,
  formatDateTime,
  fulfilmentTypeLabel,
  PERM_CATALOG_READ,
  PERM_CATALOG_WRITE,
  PERM_REQUEST_WRITE,
  type CatalogFieldDefinition,
  type CatalogFieldType,
  type CatalogItem,
} from "../lib/itsmStep4";
import { step4Catalog } from "../lib/step4Api";
import { CatalogOrderForm, goToRequest } from "../components/CatalogOrderForm";
import {
  CatalogSecondary,
  CatalogStaleBanner,
  CatalogWorkspace,
  safeCatalogError,
  useCatalogLoad,
} from "./CatalogWorkspace";

type ItemFormValues = {
  /** Stable item id (valid_id: lowercase letter start, [a-z0-9_-]).
   *  Required on create; never changes afterwards. */
  id: string;
  name: string;
  description: string;
  category: string;
  subcategory: string;
  ownerGroup: string;
  supportGroup: string;
  approvalRequired: string;
  fulfilmentType: string;
  expectedDurationMinutes: string;
  fulfilmentGroup: string;
  cost: string;
  costCurrency: string;
  slaPolicyId: string;
  fieldsText: string;
};

/** Parse one `key | label | type | required | options` line per form
 *  field. Lines that do not parse are reported back. There is no
 *  help-text or conditional-field column: the engine validator
 *  drops both, so offering them here would silently lose data. */
function parseFields(text: string): {
  fields: CatalogFieldDefinition[];
  badLines: string[];
} {
  const fields: CatalogFieldDefinition[] = [];
  const badLines: string[] = [];
  const validTypes: CatalogFieldType[] = [
    "text",
    "integer",
    "enum",
    "date",
    "boolean",
    "ip-address",
    "subnet",
    "user-reference",
    "ci-reference",
    "mac-address",
    "hostname",
    "secret-reference",
  ];
  for (const line of text.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const parts = trimmed.split("|").map((p) => p.trim());
    if (parts.length < 4 || !parts[0] || !parts[1]) {
      badLines.push(trimmed);
      continue;
    }
    const fieldType = parts[2] as CatalogFieldType;
    if (!validTypes.includes(fieldType)) {
      badLines.push(trimmed);
      continue;
    }
    const requiredFlag = parts[3].toLowerCase();
    if (requiredFlag !== "required" && requiredFlag !== "optional") {
      badLines.push(trimmed);
      continue;
    }
    fields.push({
      key: parts[0],
      label: parts[1],
      type: fieldType,
      required: requiredFlag === "required",
      options:
        fieldType === "enum" && parts[4]
          ? parts[4].split(",").map((o) => o.trim()).filter(Boolean)
          : undefined,
    });
  }
  return { fields, badLines };
}

function fieldsToText(fields: CatalogFieldDefinition[]): string {
  return fields
    .map(
      (f) =>
        `${f.key} | ${f.label} | ${f.type} | ${f.required ? "required" : "optional"} | ${(f.options ?? []).join(", ")}`,
    )
    .join("\n");
}

function ItemForm({
  item,
  onClose,
  onSubmit,
}: {
  item?: CatalogItem;
  onClose: () => void;
  onSubmit: (values: ItemFormValues, fields: CatalogFieldDefinition[]) => void;
}) {
  const [fieldsError, setFieldsError] = useState<string | null>(null);
  const form = useForm<ItemFormValues>({
    initialValues: {
      id: item?.id ?? "",
      name: item?.name ?? "",
      description: item?.description ?? "",
      category: item?.category ?? "network",
      subcategory: item?.subcategory ?? "",
      ownerGroup: item?.ownerGroup ?? "",
      supportGroup: item?.supportGroup ?? "",
      approvalRequired: item ? (item.approvalRequired ? "yes" : "no") : "no",
      fulfilmentType: item?.fulfilmentType ?? "manual",
      expectedDurationMinutes: item?.expectedDurationMinutes != null ? String(item.expectedDurationMinutes) : "",
      fulfilmentGroup: item?.fulfilmentGroup ?? "",
      cost: item?.cost != null ? String(item.cost) : "",
      costCurrency: item?.costCurrency ?? "",
      slaPolicyId: item?.slaPolicyId ?? "",
      fieldsText: item ? fieldsToText(item.formFields) : "",
    },
    fields: {
      id: { label: "Item id", id: "catalog-id" },
      name: { label: "Name", id: "catalog-name" },
      description: { label: "Description", id: "catalog-description" },
      category: { label: "Category", id: "catalog-category" },
      subcategory: { label: "Subcategory", id: "catalog-subcategory" },
      ownerGroup: { label: "Owner group", id: "catalog-owner-group" },
      supportGroup: { label: "Support group", id: "catalog-support-group" },
      approvalRequired: { label: "Approval required", id: "catalog-approval" },
      fulfilmentType: { label: "Fulfilment type", id: "catalog-fulfilment" },
      expectedDurationMinutes: { label: "Expected duration (minutes)", id: "catalog-duration" },
      fulfilmentGroup: { label: "Fulfilment group", id: "catalog-fulfilment-group" },
      cost: { label: "Cost", id: "catalog-cost" },
      costCurrency: { label: "Currency", id: "catalog-currency" },
      slaPolicyId: { label: "SLA policy", id: "catalog-sla" },
      fieldsText: { label: "Request form fields", id: "catalog-fields" },
    },
    validators: {
      id: item
        ? undefined
        : combineValidators(
            required("An item id is required."),
            (v) =>
              /^[a-z][a-z0-9_-]{0,63}$/.test(v.trim())
                ? undefined
                : "Id must start with a lowercase letter and use only a–z, 0–9, - and _ (max 64).",
          ),
      name: combineValidators(
        required("A name is required."),
        maxLength(200, "Name must be at most 200 characters."),
      ),
      description: required("A description is required."),
      category: required("A category is required."),
    },
    onSubmit: (values) => {
      const duration = values.expectedDurationMinutes.trim();
      if (duration && (!/^\d+$/.test(duration) || Number(duration) < 0)) {
        setFieldsError("Expected duration must be a non-negative whole number of minutes, or blank to clear it.");
        return;
      }
      const cost = values.cost.trim();
      if (cost && (!Number.isFinite(Number(cost)) || Number(cost) < 0)) {
        setFieldsError("Cost must be a non-negative number, or blank to clear it.");
        return;
      }
      const { fields, badLines } = parseFields(values.fieldsText);
      if (badLines.length > 0) {
        setFieldsError(
          `These field lines could not be parsed (expected “key | label | type | required/optional | options”): ${badLines.join("; ")}.`,
        );
        return;
      }
      setFieldsError(null);
      onSubmit(values, fields);
    },
  });
  const unsaved = useUnsavedChanges(form.dirty);
  const requestClose = () => unsaved.requestLeave(onClose);

  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        {fieldsError ? (
          <p className="field-error" role="alert">
            {fieldsError}
          </p>
        ) : null}
        {item ? (
          <p className="form-note" role="note">
            Editing creates a new version (v{item.version} → v{item.version + 1});
            in-flight requests keep the version they started with.
          </p>
        ) : null}
        {item ? (
          <TextField
            label="Item id"
            hint="Ids never change — editing creates a new version of the same item."
            disabled
            value={item.id}
            onChange={() => undefined}
          />
        ) : (
          <TextField
            label="Item id"
            required
            hint="Lowercase, e.g. cat-vlan. This is the id requests and the API use."
            placeholder="cat-vlan"
            {...form.fieldProps("id")}
          />
        )}
        <TextField
          label="Name"
          required
          hint="The requestable thing, e.g. VLAN provisioning."
          {...form.fieldProps("name")}
        />
        <Textarea
          label="Description"
          required
          rows={3}
          {...form.fieldProps("description")}
        />
        <Select
          label="Category"
          required
          options={[...CATALOG_CATEGORIES].map((c) => ({ value: c, label: c }))}
          {...form.fieldProps("category")}
        />
        <TextField label="Subcategory" {...form.fieldProps("subcategory")} />
        <TextField label="Owner group" {...form.fieldProps("ownerGroup")} />
        <TextField label="Support group" {...form.fieldProps("supportGroup")} />
        <Select
          label="Approval required"
          required
          options={[
            { value: "yes", label: "Yes — requests wait for approval" },
            { value: "no", label: "No — approval is skipped entirely" },
          ]}
          {...form.fieldProps("approvalRequired")}
        />
        <Select
          label="Fulfilment type"
          required
          options={[
            { value: "manual", label: "Manual" },
            { value: "automated", label: "Automated" },
            { value: "mixed", label: "Mixed" },
          ]}
          {...form.fieldProps("fulfilmentType")}
        />
        <TextField
          label="Expected duration (minutes)"
          hint="Informational, not an SLA — the v4 seeds use minutes (e.g. 120)."
          {...form.fieldProps("expectedDurationMinutes")}
        />
        <TextField label="Fulfilment group" {...form.fieldProps("fulfilmentGroup")} />
        <TextField
          label="Cost"
          hint="Optional, informational — Molecule is not a billing system."
          {...form.fieldProps("cost")}
        />
        <TextField label="Currency" hint="e.g. USD." {...form.fieldProps("costCurrency")} />
        <TextField
          label="SLA policy"
          hint="Optional SLA policy id that applies to requests for this item."
          {...form.fieldProps("slaPolicyId")}
        />
        <Textarea
          label="Request form fields"
          hint="One field per line: key | label | type | required/optional | options (comma-separated, enum only). Types: text, integer, enum, date, boolean, ip-address, subnet, user-reference, ci-reference, mac-address, hostname, secret-reference. The form is data, not code — adding a field needs no code change."
          rows={6}
          {...form.fieldProps("fieldsText")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={requestClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            {item ? "Save as new version" : "Create catalog item"}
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

export function CatalogItemDetailPage({ id }: { id: string }) {
  const { notify } = useToast();
  const isNew = id === "new";
  const [item, setItem] = useState<CatalogItem | null>(null);
  const [loading, setLoading] = useState(!isNew);
  const [error, setError] = useState<ApiError | null>(null);
  const [editOpen, setEditOpen] = useState(false);
  const [orderOpen, setOrderOpen] = useState(false);
  const [confirmDeactivate, setConfirmDeactivate] = useState(false);
  const [busy, setBusy] = useState(false);
  const loadGuard = useCatalogLoad();

  const canRead = isDesignPreview || hasPermission(PERM_CATALOG_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_CATALOG_WRITE);
  const canOrder = isDesignPreview || hasPermission(PERM_REQUEST_WRITE);

  const load = useCallback(async () => {
    if (isNew) return;
    const ticket = loadGuard.begin();
    setLoading(true);
    const res = await step4Catalog.get(id);
    if (!res.ok) {
      // Refresh failure keeps the last-good item labelled stale;
      // first-load failure is unavailable, never an empty item.
      if (!loadGuard.fail(ticket)) setError(res.error);
      setLoading(false);
      return;
    }
    if (!loadGuard.succeed(ticket)) return;
    setError(null);
    setItem(res.data);
    setLoading(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, isNew]);

  useEffect(() => {
    void load();
  }, [load]);

  const runMutation = async (
    label: string,
    call: () => Promise<{ ok: boolean; error?: ApiError }>,
  ): Promise<boolean> => {
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      setEditOpen(false);
      setConfirmDeactivate(false);
      return true;
    }
    setBusy(true);
    const res = await call();
    setBusy(false);
    if (!res.ok) {
      notify("error", safeCatalogError(res.error));
      return false;
    }
    notify("success", label);
    setEditOpen(false);
    setConfirmDeactivate(false);
    await load();
    return true;
  };

  const submitItem = async (
    values: ItemFormValues,
    fields: CatalogFieldDefinition[],
  ) => {
    const payload = {
      name: values.name.trim(),
      description: values.description.trim(),
      category: values.category,
      subcategory: values.subcategory.trim() || null,
      ownerGroup: values.ownerGroup.trim() || null,
      supportGroup: values.supportGroup.trim() || null,
      approvalRequired: values.approvalRequired === "yes",
      fulfilmentType: values.fulfilmentType as "manual" | "automated" | "mixed",
      expectedDurationMinutes: values.expectedDurationMinutes.trim()
        ? Number(values.expectedDurationMinutes)
        : null,
      fulfilmentGroup: values.fulfilmentGroup.trim() || null,
      cost: values.cost.trim() ? Number(values.cost) : null,
      costCurrency: values.costCurrency.trim() || null,
      slaPolicyId: values.slaPolicyId.trim() || null,
      formFields: fields,
    };
    if (isNew) {
      if (isDesignPreview) {
        notify("success", "Preview only — no backend change was made");
        navigate("/app/catalog");
        return;
      }
      const res = await step4Catalog.create({
        id: values.id.trim(),
        name: payload.name,
        description: payload.description,
        category: payload.category,
        subcategory: payload.subcategory ?? undefined,
        ownerGroup: payload.ownerGroup ?? undefined,
        supportGroup: payload.supportGroup ?? undefined,
        approvalRequired: payload.approvalRequired,
        fulfilmentType: payload.fulfilmentType,
        expectedDurationMinutes: payload.expectedDurationMinutes ?? undefined,
        fulfilmentGroup: payload.fulfilmentGroup ?? undefined,
        cost: payload.cost ?? undefined,
        costCurrency: payload.costCurrency ?? undefined,
        slaPolicyId: payload.slaPolicyId ?? undefined,
        formFields: payload.formFields,
      });
      if (!res.ok) {
        notify("error", safeCatalogError(res.error));
        return;
      }
      notify("success", `Catalog item ${res.data.name} created.`);
      navigate(`/app/catalog/${res.data.id}`);
      return;
    }
    if (!item) return;
    await runMutation("Catalog item saved as a new version.", () =>
      step4Catalog.update({ id: item.id, expectedVersion: item.version, ...payload }),
    );
  };

  if (isNew) {
    return (
      <CatalogWorkspace view="new">
        <PageHeader drawingNo="MOL-CA-002"
          title="New catalog item"
          description="Define a requestable thing: what the requester is asked, what approval it needs, and how it is fulfilled."
          actions={
            <Button variant="secondary" onClick={() => navigate("/app/catalog")}>
              Back to catalog
            </Button>
          }
        />
        {!canWrite && !isDesignPreview ? (
          <ErrorState
            title="You don't have permission to manage the catalog"
            description="Your account does not have the itsm.catalog:write permission. Catalog management is Admin-only in phase 1."
            details="Missing permission: itsm.catalog:write"
          />
        ) : (
          <Card title="Define the item">
            <ItemForm onClose={() => navigate("/app/catalog")} onSubmit={submitItem} />
          </Card>
        )}
      </CatalogWorkspace>
    );
  }

  if (!canRead && !isDesignPreview) {
    return (
      <CatalogWorkspace view="detail">
        <PageHeader drawingNo={id} title="Catalog item" description="Catalog item detail." />
        <ErrorState
          title="You don't have permission to view the catalog"
          description="Your account does not have the itsm.catalog:read permission."
          details="Missing permission: itsm.catalog:read"
        />
      </CatalogWorkspace>
    );
  }

  if (!item) {
    return (
      <CatalogWorkspace view="detail">
        <PageHeader drawingNo={id} title="Catalog item" description="Loading catalog item…" />
        {loading ? (
          <>
            <LoadingState label="Loading catalog item…" />
            <Skeleton lines={6} label="Loading catalog item" />
          </>
        ) : (
          <ErrorState
            title={
              error?.code === "PERMISSION_DENIED"
                ? "You don't have permission to view the catalog"
                : "Could not load catalog item"
            }
            description={
              error?.code === "PERMISSION_DENIED"
                ? "Your account does not have the itsm.catalog:read permission."
                : safeCatalogError(error)
            }
            onRetry={() => void load()}
          />
        )}
      </CatalogWorkspace>
    );
  }

  return (
    <CatalogWorkspace view="detail">
      <CatalogStaleBanner staleSince={loadGuard.staleSince} />
      <header className="detail-header">
        <div className="detail-header-main">
          <button type="button" className="detail-back" onClick={() => navigate("/app/catalog")}>
            Back to catalog
          </button>
          <p className="detail-eyebrow">{id}</p>
          <div className="detail-title-row">
            <h1 className="detail-title">{item.name}</h1>
            <span className="detail-state">
              {item.active ? <Badge tone="ok">Active</Badge> : <Badge tone="muted">Inactive</Badge>}
            </span>
          </div>
          {item.description ? <p className="detail-description">{item.description}</p> : null}
        </div>
        <div className="detail-meta">
          <span>v{item.version}</span>
        </div>
      </header>
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}

      <Card title="Order this item">
        <dl className="kv-list">
          <div>
            <dt>Version</dt>
            <dd>
              v{item.version} {item.active ? <Badge tone="ok">Active</Badge> : <Badge tone="muted">Inactive</Badge>}
            </dd>
          </div>
          <div>
            <dt>Approval</dt>
            <dd>
              {item.approvalRequired
                ? "Required — the request waits for approval before fulfilment."
                : "Not required — the approval step is skipped entirely."}
              {item.approvalPolicy?.expiryMinutes ? ` Approval expires after ${item.approvalPolicy.expiryMinutes} minutes.` : ""}
              {item.approvalPolicy?.steps?.[0]?.deciders?.roles ? ` Deciders: ${item.approvalPolicy.steps[0].deciders.roles.join(", ")}.` : ""}
              {item.autoApproveWhen ? " An auto-approve rule is recorded (rule not shown)." : ""}
            </dd>
          </div>
          <div>
            <dt>Fulfilment</dt>
            <dd>
              {fulfilmentTypeLabel(item.fulfilmentType)}
              {item.fulfilmentGroup ? ` by ${item.fulfilmentGroup}` : ""}
              {item.expectedDurationMinutes != null ? ` — expected ${item.expectedDurationMinutes} min` : ""}
            </dd>
          </div>
          <div>
            <dt>Cost</dt>
            <dd>
              {item.cost != null
                ? `${item.cost} ${item.costCurrency ?? ""}`.trim()
                : "Not priced (informational only)"}
            </dd>
          </div>
          <div>
            <dt>SLA policy</dt>
            <dd>{item.slaPolicyId ?? "None — no SLA applies to requests for this item"}</dd>
          </div>
        </dl>
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          <Button
            variant="primary"
            disabled={!canOrder || busy || !item.active}
            title={
              !canOrder
                ? "Requires the itsm.request:write permission."
                : !item.active
                  ? "This catalog item is inactive and cannot be requested."
                  : undefined
            }
            onClick={() => setOrderOpen(true)}
          >
            Order this item…
          </Button>
          <Button
            disabled={!canWrite || busy}
            title={!canWrite ? "Requires the itsm.catalog:write permission." : "Editing creates a new version."}
            onClick={() => setEditOpen(true)}
          >
            Edit (new version)…
          </Button>
          {!item.active ? (
            <Button
              disabled={!canWrite || busy}
              title={!canWrite ? "Requires the itsm.catalog:write permission." : undefined}
              onClick={() => {
                void runMutation(`Catalog item ${item.name} activated.`, () =>
                  step4Catalog.activate({ id: item.id, expectedVersion: item.version }),
                );
              }}
            >
              Activate
            </Button>
          ) : null}
          {item.active ? (
            <Button
              variant="danger"
              disabled={!canWrite || busy}
              title={!canWrite ? "Requires the itsm.catalog:write permission." : undefined}
              onClick={() => setConfirmDeactivate(true)}
            >
              Deactivate…
            </Button>
          ) : null}
        </div>
        <p className="form-note" style={{ marginBottom: 0 }}>
          Ordering creates a service request linked to this item at v
          {item.version}. Inactive items cannot be requested, but old
          requests keep their link.
        </p>
      </Card>

      <div className="detail-grid" style={{ marginTop: 20 }}>
        <div className="detail-main">
        <Card className="detail-panel" title="Request form (rendered from the item's field definitions)">
          {item.formFields.length === 0 ? (
            <p className="form-note">This item defines no form fields.</p>
          ) : (
            <dl className="kv-list">
              {item.formFields.map((f) => (
                <div key={f.key}>
                  <dt className="mono">{f.key}</dt>
                  <dd>
                    {f.label} — {catalogFieldTypeLabel(f.type)}
                    {f.required ? " — required" : " — optional"}
                    {f.options ? ` — options: ${f.options.join(", ")}` : ""}
                  </dd>
                </div>
              ))}
            </dl>
          )}
        </Card>
        <Card className="detail-panel" title="Fulfilment checklist template">
          {item.fulfilmentTasks.length === 0 ? (
            <p className="form-note">No fulfilment tasks defined.</p>
          ) : (
            <ol>
              {item.fulfilmentTasks.map((t, i) => (
                <li key={i}>
                  {t.title}
                  {t.dependsOn?.length ? ` (depends on: ${t.dependsOn.join(", ")})` : ""}
                </li>
              ))}
            </ol>
          )}
        </Card>
        </div>
        <aside className="detail-aside">
        <CatalogSecondary title="Ownership & visibility">
          <dl className="meta-list">
            <div><dt>Category</dt><dd className="mono">{item.category}{item.subcategory ? ` / ${item.subcategory}` : ""}</dd></div>
            <div><dt>Owner group</dt><dd>{item.ownerGroup ?? "—"}</dd></div>
            <div><dt>Support group</dt><dd>{item.supportGroup ?? "—"}</dd></div>
            <div><dt>Visible to roles</dt><dd>{item.visibleToRoles.length > 0 ? item.visibleToRoles.join(", ") : "All roles"}</dd></div>
            <div><dt>Created</dt><dd>{formatDateTime(item.createdAt)} by {item.createdBy}</dd></div>
            <div><dt>Updated</dt><dd>{formatDateTime(item.updatedAt)}</dd></div>
          </dl>
        </CatalogSecondary>
        </aside>
      </div>

      {orderOpen ? (
        <Dialog title={`Order: ${item.name}`} onClose={() => setOrderOpen(false)} size="large">
          <CatalogOrderForm
            item={item}
            onClose={() => setOrderOpen(false)}
            onOrdered={(number) => {
              setOrderOpen(false);
              goToRequest(number);
            }}
          />
        </Dialog>
      ) : null}

      {editOpen ? (
        <Dialog title={`Edit ${item.name} (new version)`} onClose={() => setEditOpen(false)} size="large">
          <ItemForm item={item} onClose={() => setEditOpen(false)} onSubmit={submitItem} />
        </Dialog>
      ) : null}

      <ConfirmDialog
        open={confirmDeactivate}
        title={`Deactivate ${item.name}?`}
        description="Inactive items cannot be requested, but existing requests keep their link and pinned version. Editing an inactive item stays inactive; use Activate to reverse this."
        confirmLabel="Deactivate item"
        danger={false}
        onConfirm={() => {
          void runMutation(`Catalog item ${item.name} deactivated.`, () =>
            step4Catalog.deactivate({ id: item.id, expectedVersion: item.version }),
          );
        }}
        onCancel={() => setConfirmDeactivate(false)}
      />
    </CatalogWorkspace>
  );
}
