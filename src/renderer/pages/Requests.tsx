import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  Tabs,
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
  fulfilmentTypeLabel,
  PERM_CATALOG_READ,
  PERM_REQUEST_READ,
  PERM_REQUEST_WRITE,
  PREVIEW_CATALOG_ITEMS,
  PREVIEW_REQUESTS,
  REQUEST_STATES,
  requestStateLabel,
  type CatalogItem,
  type ServiceRequest,
} from "../lib/itsmStep4";
import { step4Catalog, step4Requests } from "../lib/step4Api";
import { CatalogOrderForm, goToRequest } from "../components/CatalogOrderForm";
import {
  RequestsSecondary,
  RequestsStaleBanner,
  RequestsWorkspace,
  safeRequestError,
  useRequestsLoad,
} from "./RequestsWorkspace";

function stateTone(s: string): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (s) {
    case "submitted":
    case "triaged":
      return "info";
    case "awaiting-approval":
    case "approved":
    case "in-fulfilment":
      return "warning";
    case "fulfilled":
      return "ok";
    case "closed":
    case "cancelled":
      return "muted";
    case "rejected":
      return "danger";
    default:
      // Unknown lifecycle stays unknown — warning, never muted/benign.
      return "warning";
  }
}

type EngineerFormValues = {
  title: string;
  description: string;
  catalogItemId: string;
  requestedForId: string;
  dueDate: string;
  ciIds: string;
};

function EngineerRequestForm({
  catalogItems,
  onClose,
  onSubmit,
}: {
  catalogItems: CatalogItem[];
  onClose: () => void;
  onSubmit: (values: EngineerFormValues) => void;
}) {
  const form = useForm<EngineerFormValues>({
    initialValues: {
      title: "",
      description: "",
      catalogItemId: "",
      requestedForId: "",
      dueDate: "",
      ciIds: "",
    },
    fields: {
      title: { label: "Title", id: "request-title" },
      description: { label: "Description", id: "request-description" },
      catalogItemId: { label: "Catalog item", id: "request-catalog-item" },
      requestedForId: { label: "Requested for", id: "request-for" },
      dueDate: { label: "Requested by date", id: "request-due-date" },
      ciIds: { label: "Configuration items", id: "request-cis" },
    },
    validators: {
      title: combineValidators(
        required("A title is required."),
        maxLength(200, "Title must be at most 200 characters."),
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
        <p className="form-note" role="note">
          Engineer-created request. Pick a catalog item when the request
          matches one — the item&apos;s form and fulfilment checklist
          apply. Leave it blank for an uncatalogued request: it is
          reported as uncatalogued so the catalog can grow from demand.
          Assignment happens at triage — a new request is unassigned
          until then (the engine has no assignee on create).
        </p>
        <TextField
          label="Title"
          required
          hint="Short summary of what is requested (at most 200 characters)."
          {...form.fieldProps("title")}
        />
        <Textarea
          label="Description"
          required
          hint="What is needed, why, and any constraints."
          rows={4}
          {...form.fieldProps("description")}
        />
        <Select
          label="Catalog item"
          placeholder="Uncatalogued request (no catalog item)"
          options={catalogItems
            .filter((c) => c.active)
            .map((c) => ({ value: c.id, label: `${c.name} (v${c.version})` }))}
          {...form.fieldProps("catalogItemId")}
        />
        <TextField
          label="Requested for"
          hint="Optional username this request is for. Defaults to you."
          {...form.fieldProps("requestedForId")}
        />
        <TextField
          label="Requested by date"
          type="date"
          hint="Optional date this is needed by (distinct from the SLA due date)."
          {...form.fieldProps("dueDate")}
        />
        <TextField
          label="Configuration items"
          hint="Optional comma-separated CI numbers this request concerns."
          {...form.fieldProps("ciIds")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={requestClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Create request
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

export function RequestsPage() {
  const { notify } = useToast();
  const [tab, setTab] = useState("requests");
  const [realRows, setRealRows] = useState<ServiceRequest[]>([]);
  const [previewRows, setPreviewRows] = useState<ServiceRequest[]>(
    isDesignPreview ? PREVIEW_REQUESTS : [],
  );
  const [catalogItems, setCatalogItems] = useState<CatalogItem[]>(
    isDesignPreview ? PREVIEW_CATALOG_ITEMS : [],
  );
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [catalogError, setCatalogError] = useState<ApiError | null>(null);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [orderItem, setOrderItem] = useState<CatalogItem | null>(null);
  const [selectedKeys, setSelectedKeys] = useState<string[]>([]);
  const loadGuard = useRequestsLoad();
  const [loadedOnce, setLoadedOnce] = useState(isDesignPreview);

  const canRead = isDesignPreview || hasPermission(PERM_REQUEST_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_REQUEST_WRITE);
  const canReadCatalog = isDesignPreview || hasPermission(PERM_CATALOG_READ);
  const rows = isDesignPreview ? previewRows : realRows;

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const [res, catRes] = await Promise.all([
      step4Requests.list(),
      step4Catalog.list(),
    ]);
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
    if (catRes.ok) {
      setCatalogItems(catRes.data.rows);
      setCatalogError(null);
    } else setCatalogError(catRes.error);
    setLoading(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const submitCreate = async (values: EngineerFormValues) => {
    const ciIds = values.ciIds.split(",").map((c) => c.trim()).filter(Boolean);
    if (isDesignPreview) {
      const now = new Date().toISOString();
      const number = `REQ-${String(previewRows.length + 1).padStart(6, "0")}`;
      const item = catalogItems.find((c) => c.id === values.catalogItemId);
      setPreviewRows((prev) => [
        {
          ...PREVIEW_REQUESTS[0],
          id: `preview-req-${prev.length + 1}`,
          number,
          title: values.title,
          description: values.description,
          catalogItemId: values.catalogItemId || null,
          catalogItemVersion: item?.version ?? null,
          requestType: item?.id ?? "uncatalogued",
          requesterId: "preview-admin",
          requestedForId: values.requestedForId || null,
          assigneeId: null,
          assignmentGroup: null,
          lifecycleState: "submitted",
          approvalState: "not-required",
          executionState: "not-executed",
          verificationState: "not-verified",
          requestedFields: {},
          fulfilmentTasks: [],
          dueDate: values.dueDate || null,
          configurationItemIds: ciIds,
          createdAt: now,
          updatedAt: now,
        },
        ...prev,
      ]);
      notify("success", "Preview only — no backend change was made");
      setDialogOpen(false);
      navigate(`/app/requests/${number}`);
      return;
    }
    const res = await step4Requests.create({
      title: values.title.trim(),
      description: values.description.trim(),
      catalogItemId: values.catalogItemId || undefined,
      requestedForId: values.requestedForId.trim() || undefined,
      dueDate: values.dueDate || undefined,
      configurationItemIds: ciIds.length > 0 ? ciIds : undefined,
    });
    if (!res.ok) {
      notify("error", safeRequestError(res.error));
      return;
    }
    notify("success", `Request ${res.data.number} created.`);
    setDialogOpen(false);
    navigate(`/app/requests/${res.data.number}`);
  };

  /** The engine returns no catalog item name on a request — the
   *  name is a UI join from the loaded catalog items. */
  const catalogName = useCallback(
    (r: ServiceRequest): string | null =>
      r.catalogItemId
        ? (catalogItems.find((c) => c.id === r.catalogItemId)?.name ?? null)
        : null,
    [catalogItems],
  );

  const columns: Column<ServiceRequest>[] = [
    {
      key: "number",
      header: "Number",
      sortable: true,
      sortValue: (r) => r.number,
      render: (r) => (
        <button
          type="button"
          className="link-button mono"
          onClick={() => navigate(`/app/requests/${r.number}`)}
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
          {requestStateLabel(r.lifecycleState)}
        </Badge>
      ),
    },
    {
      key: "catalog",
      header: "Catalog item",
      sortable: true,
      sortValue: (r) => catalogName(r) ?? "",
      render: (r) =>
        r.requestType === "uncatalogued" ? (
          <Badge tone="muted">Uncatalogued</Badge>
        ) : (
          catalogName(r) ?? r.catalogItemId ?? "—"
        ),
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
      key: "sla",
      header: "SLA",
      sortable: true,
      sortValue: (r) => r.fulfilmentDueAt ?? "",
      hideable: true,
      render: (r) =>
        r.fulfilmentBreached ? (
          <Badge tone="danger">Fulfilment breached</Badge>
        ) : r.slaPaused ? (
          <Badge tone="warning">Paused</Badge>
        ) : r.fulfilmentDueAt ? (
          formatDateTime(r.fulfilmentDueAt)
        ) : (
          "No SLA applies"
        ),
    },
    {
      key: "due",
      header: "Requested by",
      sortable: true,
      sortValue: (r) => r.dueDate ?? "",
      hideable: true,
      render: (r) => (r.dueDate ? formatDateTime(r.dueDate) : "—"),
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

  const groupedCatalog = useMemo(() => {
    const groups = new Map<string, CatalogItem[]>();
    for (const item of catalogItems) {
      const list = groups.get(item.category) ?? [];
      list.push(item);
      groups.set(item.category, list);
    }
    return [...groups.entries()].sort(([a], [b]) => a.localeCompare(b));
  }, [catalogItems]);

  return (
    <RequestsWorkspace view="ledger">
      <PageHeader drawingNo="MOL-RQ-001"
        title="Service requests"
        description="Requests for something — information, access, a standard service — fulfilled from the catalog. A request that turns out to be a fault is reclassified as an incident; one that needs a non-standard change spawns a change."
        actions={
          <>
          <Button variant="secondary" loading={loading} onClick={() => void load()}>
            Refresh
          </Button>
          <Button
            variant="primary"
            disabled={!canWrite}
            title={canWrite ? undefined : "Requires the itsm.request:write permission."}
            onClick={() => setDialogOpen(true)}
          >
            New request
          </Button>
          </>
        }
      />
      <RequestsStaleBanner staleSince={loadGuard.staleSince} />
      <RequestsSecondary title="Ledger scope — loaded rows only, total unknown">
        <p className="form-note" style={{ margin: 0 }}>
          {loadedOnce
            ? `${rows.length} request${rows.length === 1 ? "" : "s"} loaded (the engine returns at most 200 and reports no global total, so the total is unknown; search, filters and sorting cover loaded rows only).`
            : "Request total unknown until the ledger loads."}
        </p>
      </RequestsSecondary>
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <Tabs
        ariaLabel="Request views"
        active={tab}
        onChange={setTab}
        tabs={[
          { id: "requests", label: "Requests" },
          { id: "portal", label: "Request portal" },
        ]}
      />

      {tab === "requests" ? (
        <div style={{ marginTop: 20 }}>
          {!canRead && !isDesignPreview ? (
            <ErrorState
              title="You don't have permission to view requests"
              description="Your account does not have the itsm.request:read permission."
              details="Missing permission: itsm.request:read"
            />
          ) : loading && !loadedOnce ? (
            <>
              <LoadingState label="Loading requests…" />
              <Skeleton lines={4} label="Loading requests" />
            </>
          ) : error ? (
            <ErrorState
              title={
                error.code === "PERMISSION_DENIED"
                  ? "You don't have permission to view requests"
                  : "Could not load requests"
              }
              description={
                error.code === "PERMISSION_DENIED"
                  ? "Your account does not have the itsm.request:read permission."
                  : safeRequestError(error)
              }
              onRetry={() => void load()}
            />
          ) : (
            <DataTable<ServiceRequest>
              columns={columns}
              rows={rows}
              rowKey={(r) => r.number}
              searchPlaceholder="Search requests"
              searchText={(r) =>
                `${r.number} ${r.title} ${catalogName(r) ?? ""} ${r.requesterId} ${r.assigneeId ?? ""}`
              }
              emptyTitle="No requests yet"
              emptyDescription="No service requests exist yet. Order one from the request portal, or create one as an engineer."
              emptyAction={
                canWrite ? (
                  <Button variant="primary" onClick={() => setDialogOpen(true)}>
                    New request
                  </Button>
                ) : undefined
              }
              filters={[
                {
                  key: "state",
                  label: "State",
                  options: REQUEST_STATES.map((s) => ({
                    value: s,
                    label: requestStateLabel(s),
                  })),
                  getValue: (r) => r.lifecycleState,
                },
                {
                  key: "catalog",
                  label: "Catalog item",
                  options: [...new Set(rows.map((r) => catalogName(r)).filter(Boolean))].map(
                    (n) => ({ value: n as string, label: n as string }),
                  ),
                  getValue: (r) => catalogName(r) ?? "",
                },
              ]}
              selectable
              selectedKeys={selectedKeys}
              onSelectionChange={setSelectedKeys}
            />
          )}
        </div>
      ) : (
        <div style={{ marginTop: 20 }}>
          {!canReadCatalog && !isDesignPreview ? (
            <ErrorState
              title="You don't have permission to browse the catalog"
              description="Your account does not have the itsm.catalog:read permission."
              details="Missing permission: itsm.catalog:read"
            />
          ) : catalogError ? (
            <ErrorState
              title="Could not load catalog"
              description={safeRequestError(catalogError)}
              onRetry={() => void load()}
            />
          ) : catalogItems.length === 0 ? (
            <ErrorState
              title="No catalog items"
              description="No active catalog items exist yet. Catalog items are managed on the Catalog page."
            />
          ) : (
            groupedCatalog.map(([category, items]) => (
              <div key={category} style={{ marginBottom: 20 }}>
                <h2 style={{ textTransform: "capitalize" }}>{category}</h2>
                <div className="card-grid">
                  {items.map((item) => (
                    <Card
                      key={item.id}
                      title={`${item.name} (v${item.version})`}
                      actions={
                        <Button
                          variant="primary"
                          disabled={!canWrite || !item.active}
                          title={
                            !canWrite
                              ? "Requires the itsm.request:write permission."
                              : !item.active
                                ? "This catalog item is inactive and cannot be requested."
                                : undefined
                          }
                          onClick={() => setOrderItem(item)}
                        >
                          Request this
                        </Button>
                      }
                    >
                      <p>{item.description}</p>
                      <dl className="kv-list">
                        <div>
                          <dt>Approval</dt>
                          <dd>{item.approvalRequired ? "Required" : "Not required"}</dd>
                        </div>
                        <div>
                          <dt>Fulfilment</dt>
                          <dd>
                            {fulfilmentTypeLabel(item.fulfilmentType)}
                            {item.expectedDurationMinutes != null ? ` — expected ${item.expectedDurationMinutes} min` : ""}
                          </dd>
                        </div>
                        <div>
                          <dt>Support group</dt>
                          <dd>{item.supportGroup ?? "—"}</dd>
                        </div>
                      </dl>
                      <Button
                        variant="secondary"
                        onClick={() => navigate(`/app/catalog/${item.id}`)}
                      >
                        View item details
                      </Button>
                    </Card>
                  ))}
                </div>
              </div>
            ))
          )}
        </div>
      )}

      {dialogOpen ? (
        <Dialog title="New request" onClose={() => setDialogOpen(false)} size="large">
          <EngineerRequestForm
            catalogItems={catalogItems}
            onClose={() => setDialogOpen(false)}
            onSubmit={submitCreate}
          />
        </Dialog>
      ) : null}

      {orderItem ? (
        <Dialog title={`Order: ${orderItem.name}`} onClose={() => setOrderItem(null)} size="large">
          <CatalogOrderForm
            item={orderItem}
            onClose={() => setOrderItem(null)}
            onOrdered={(number) => {
              setOrderItem(null);
              goToRequest(number);
            }}
          />
        </Dialog>
      ) : null}
    </RequestsWorkspace>
  );
}
