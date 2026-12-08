import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Badge,
  Button,
  PageHeader,
  Tabs,
} from "../components/primitives";
import {
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { hasPermission, isDesignPreview } from "../lib/api";
import { navigate } from "../lib/router";
import type { ApiError } from "../../shared/ipc";
import {
  CATALOG_CATEGORIES,
  formatDateTime,
  fulfilmentTypeLabel,
  PERM_CATALOG_READ,
  PERM_CATALOG_WRITE,
  PREVIEW_CATALOG_ITEMS,
  type CatalogItem,
} from "../lib/itsmStep4";
import { step4Catalog } from "../lib/step4Api";
import {
  CatalogSecondary,
  CatalogStaleBanner,
  CatalogWorkspace,
  safeCatalogError,
  useCatalogLoad,
} from "./CatalogWorkspace";

export function CatalogPage() {
  const [realRows, setRealRows] = useState<CatalogItem[]>([]);
  const [previewRows] = useState<CatalogItem[]>(PREVIEW_CATALOG_ITEMS);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [tab, setTab] = useState("browse");
  const [selectedKeys, setSelectedKeys] = useState<string[]>([]);
  const loadGuard = useCatalogLoad();
  const [loadedOnce, setLoadedOnce] = useState(isDesignPreview);

  const canRead = isDesignPreview || hasPermission(PERM_CATALOG_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_CATALOG_WRITE);
  const rows = isDesignPreview ? previewRows : realRows;

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    // includeInactive: the engine list is active-only by default,
    // which would make the Status filter and Inactive badges dead.
    const res = await step4Catalog.list({ includeInactive: true });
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

  const grouped = useMemo(() => {
    const groups = new Map<string, CatalogItem[]>();
    for (const item of rows) {
      const list = groups.get(item.category) ?? [];
      list.push(item);
      groups.set(item.category, list);
    }
    return [...groups.entries()].sort(([a], [b]) => a.localeCompare(b));
  }, [rows]);

  const columns: Column<CatalogItem>[] = [
    {
      key: "name",
      header: "Name",
      sortable: true,
      sortValue: (r) => r.name,
      render: (r) => (
        <button
          type="button"
          className="link-button"
          onClick={() => navigate(`/app/catalog/${r.id}`)}
        >
          {r.name}
        </button>
      ),
    },
    {
      key: "category",
      header: "Category",
      sortable: true,
      sortValue: (r) => r.category,
      render: (r) => <span className="mono">{r.category}</span>,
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
      sortValue: (r) => (r.active ? 1 : 0),
      render: (r) =>
        r.active ? (
          <Badge tone="ok">Active</Badge>
        ) : (
          <Badge tone="muted">Inactive</Badge>
        ),
    },
    {
      key: "approval",
      header: "Approval",
      sortable: true,
      sortValue: (r) => (r.approvalRequired ? 1 : 0),
      render: (r) => (r.approvalRequired ? "Required" : "Not required"),
    },
    {
      key: "fulfilment",
      header: "Fulfilment",
      sortable: true,
      sortValue: (r) => r.fulfilmentType,
      hideable: true,
      render: (r) => fulfilmentTypeLabel(r.fulfilmentType),
    },
    {
      key: "owner",
      header: "Owner group",
      sortable: true,
      sortValue: (r) => r.ownerGroup ?? "",
      hideable: true,
      render: (r) => r.ownerGroup ?? "—",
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
    <CatalogWorkspace view="ledger">
      <PageHeader drawingNo="MOL-CA-001"
        title="Service catalog"
        description="The menu of requestable things. Each item defines what the requester is asked, what approval it needs, and how it is fulfilled. Editing an item creates a new version; in-flight requests keep the version they started with."
        actions={
          <>
          <Button variant="secondary" loading={loading} onClick={() => void load()}>
            Refresh
          </Button>
          <Button
            variant="primary"
            disabled={!canWrite}
            title={
              canWrite
                ? "Catalog management is Admin-only in phase 1 (permission matrix §3.4)."
                : "Requires the itsm.catalog:write permission."
            }
            onClick={() => navigate("/app/catalog/new")}
          >
            New catalog item
          </Button>
          </>
        }
      />
      <CatalogStaleBanner staleSince={loadGuard.staleSince} />
      <CatalogSecondary title="Ledger scope — latest version visible to your roles">
        <p className="form-note" style={{ margin: 0 }}>
          {loadedOnce
            ? `${rows.length} catalog item${rows.length === 1 ? "" : "s"} loaded — the latest version of each item visible to your roles, inactive items included. Items not visible to your roles are neither shown nor counted, so this is not a global total; search, filters and sorting cover loaded rows only.`
            : "Catalog total unknown until the ledger loads."}
        </p>
      </CatalogSecondary>
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <Tabs
        ariaLabel="Catalog views"
        active={tab}
        onChange={setTab}
        tabs={[
          { id: "browse", label: "Browse by category" },
          { id: "all", label: "All items" },
        ]}
      />
      {!canRead && !isDesignPreview ? (
        <div style={{ marginTop: 20 }}>
          <ErrorState
            title="You don't have permission to view the catalog"
            description="Your account does not have the itsm.catalog:read permission."
            details="Missing permission: itsm.catalog:read"
          />
        </div>
      ) : loading && !loadedOnce ? (
        <div style={{ marginTop: 20 }}>
          <LoadingState label="Loading catalog…" />
          <Skeleton lines={4} label="Loading catalog" />
        </div>
      ) : error ? (
        <div style={{ marginTop: 20 }}>
          <ErrorState
            title={
              error.code === "PERMISSION_DENIED"
                ? "You don't have permission to view the catalog"
                : "Could not load catalog"
            }
            description={
              error.code === "PERMISSION_DENIED"
                ? "Your account does not have the itsm.catalog:read permission."
                : safeCatalogError(error)
            }
            onRetry={() => void load()}
          />
        </div>
      ) : tab === "all" ? (
        <div style={{ marginTop: 20 }}>
          <DataTable<CatalogItem>
            columns={columns}
            rows={rows}
            rowKey={(r) => r.id}
            searchPlaceholder="Search catalog items"
            searchText={(r) => `${r.name} ${r.description} ${r.category} ${r.subcategory ?? ""}`}
            emptyTitle="No catalog items yet"
            emptyDescription="No catalog items exist yet. Seed items come from the network request examples in the domain model; new items are added by catalog management."
            filters={[
              {
                key: "category",
                label: "Category",
                options: [...CATALOG_CATEGORIES].map((c) => ({ value: c, label: c })),
                getValue: (r) => r.category,
              },
              {
                key: "active",
                label: "Status",
                options: [
                  { value: "active", label: "Active" },
                  { value: "inactive", label: "Inactive" },
                ],
                getValue: (r) => (r.active ? "active" : "inactive"),
              },
            ]}
            selectable
            selectedKeys={selectedKeys}
            onSelectionChange={setSelectedKeys}
          />
        </div>
      ) : (
        <div style={{ marginTop: 20 }}>
          {rows.length === 0 ? (
            <ErrorState
              title="No catalog items yet"
              description="No catalog items exist yet. Seed items come from the network request examples in the domain model; new items are added by catalog management."
            />
          ) : (
            grouped.map(([category, items]) => (
              <div key={category} style={{ marginBottom: 20 }}>
                <h2 style={{ textTransform: "capitalize" }}>{category}</h2>
                <div className="card-grid">
                  {items.map((item) => (
                    <section key={item.id} className="card" aria-label={item.name}>
                      <div className="card-body">
                        <h3>
                          <button
                            type="button"
                            className="link-button"
                            onClick={() => navigate(`/app/catalog/${item.id}`)}
                          >
                            {item.name}
                          </button>{" "}
                          <span className="form-note">v{item.version}</span>{" "}
                          {item.active ? null : <Badge tone="muted">Inactive</Badge>}
                        </h3>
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
                            <dt>Fields</dt>
                            <dd>{item.formFields.length} form fields</dd>
                          </div>
                        </dl>
                      </div>
                    </section>
                  ))}
                </div>
              </div>
            ))
          )}
        </div>
      )}
    </CatalogWorkspace>
  );
}
