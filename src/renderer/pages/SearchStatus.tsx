import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
} from "../components/primitives";
import {
  ConfirmDialog,
  EmptyState,
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import {
  PERM_SEARCH_ADMIN,
  SEARCH_RECORD_TYPES,
  searchRecordTypeLabel,
} from "../lib/search";
import type {
  ApiError,
  SearchMapping,
  SearchReconcileResult,
  SearchReindexResult,
  SearchStatus,
} from "../../shared/ipc";
import { navigate } from "../lib/router";

/**
 * Search index health / admin (ITSM Step 6, UI/UX spec SRCH-02).
 *
 * Admin-visible: the whole page is gated on `search:admin` (the
 * permission the matrix assigns to rebuild / reconcile / mappings
 * management). Non-admins get the permission-denied state naming
 * `search:admin` instead of the page.
 *
 * No fake freshness: every number on this page comes from
 * `search.status` (plus the mappings list). A failed status call
 * shows the engine error — never cached or placeholder numbers.
 * Counts the engine does not report render as "—", not zero.
 */
export function SearchStatusPage() {
  const { notify } = useToast();
  const [status, setStatus] = useState<SearchStatus | null>(null);
  const [mappings, setMappings] = useState<SearchMapping[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [mappingsError, setMappingsError] = useState<string | null>(null);
  const [rebuildOpen, setRebuildOpen] = useState(false);
  const [reconcileOpen, setReconcileOpen] = useState(false);
  const [rebuildType, setRebuildType] = useState<string>("");
  const [actionLoading, setActionLoading] = useState(false);
  const [lastReindex, setLastReindex] = useState<SearchReindexResult | null>(null);
  const [lastReconcile, setLastReconcile] = useState<SearchReconcileResult | null>(null);

  const canAdmin = isDesignPreview || hasPermission(PERM_SEARCH_ADMIN);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    setMappingsError(null);
    const api = getApi();
    const [statusRes, mappingsRes] = await Promise.all([
      api.getSearchStatus(),
      api.listSearchMappings(),
    ]);
    setLoading(false);
    if (!statusRes.ok) {
      setError(statusRes.error);
      return;
    }
    setStatus(statusRes.data);
    if (!mappingsRes.ok) {
      setMappingsError(mappingsRes.error.message);
      setMappings([]);
    } else {
      setMappings(mappingsRes.data);
    }
  }, []);

  useEffect(() => {
    if (!canAdmin) return;
    void load();
  }, [canAdmin, load]);

  const runRebuild = async () => {
    setActionLoading(true);
    const res = await getApi().reindexSearch(
      rebuildType
        ? (rebuildType as (typeof SEARCH_RECORD_TYPES)[number])
        : undefined,
    );
    setActionLoading(false);
    setRebuildOpen(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    setLastReindex(res.data);
    setLastReconcile(null);
    notify(
      "success",
      res.data.indexed !== null
        ? `Index rebuilt for ${res.data.recordType ?? "all record types"}: ${res.data.indexed} record${res.data.indexed === 1 ? "" : "s"} indexed.`
        : `Index rebuild finished for ${res.data.recordType ?? "all record types"}.`,
    );
    void load();
  };

  const runReconcile = async () => {
    setActionLoading(true);
    const res = await getApi().reconcileSearch();
    setActionLoading(false);
    setReconcileOpen(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    setLastReconcile(res.data);
    setLastReindex(null);
    notify(
      "success",
      `Reconciliation checked ${res.data.checked} records — ${res.data.missing} missing, ${res.data.stale} stale, ${res.data.removed} removed, drift ${res.data.drift}.`,
    );
    void load();
  };

  const mappingColumns: Column<SearchMapping>[] = [
    {
      key: "recordType",
      header: "Record type",
      sortable: true,
      sortValue: (r) => r.recordType,
      render: (r) => searchRecordTypeLabel(r.recordType),
    },
    {
      key: "mappingVersion",
      header: "Mapping version",
      sortable: true,
      sortValue: (r) => r.mappingVersion ?? -1,
      render: (r) =>
        r.mappingVersion !== null ? `v${r.mappingVersion}` : "—",
    },
    {
      key: "textFields",
      header: "Text fields",
      render: (r) =>
        r.textFields.length > 0 ? r.textFields.join(", ") : "—",
    },
    {
      key: "filterFields",
      header: "Filter fields",
      render: (r) =>
        r.filterFields.length > 0 ? r.filterFields.join(", ") : "—",
    },
    {
      key: "neverIndexed",
      header: "Never indexed",
      render: (r) =>
        r.neverIndexed.length > 0 ? r.neverIndexed.join(", ") : "—",
    },
  ];

  // The administration controls do NOT depend on the status read:
  // an admin can rebuild or reconcile even when the status call
  // itself fails (the action reports its own engine result). They
  // render whenever the page is usable by an admin, below the status
  // sections — never faked, never hidden behind a failed read.
  const adminCard = (
    <div style={{ marginTop: 20 }}>
      <Card title="Administration">
        <p className="form-note">
          Rebuilding re-indexes every record (or one record type).
          Reconciliation checks the index against the records and
          reports missing, stale, removed and drifted entries. Both
          require typing to confirm and are audited by the engine.
        </p>
        <div style={{ display: "flex", flexWrap: "wrap", gap: 12, alignItems: "flex-end" }}>
          <label className="filter-select" htmlFor="search-rebuild-type">
            <span className="filter-select-label">Rebuild scope</span>
            <select
              id="search-rebuild-type"
              className="field-input"
              value={rebuildType}
              onChange={(e) => setRebuildType(e.target.value)}
              disabled={actionLoading}
            >
              <option value="">All record types</option>
              {SEARCH_RECORD_TYPES.map((type) => (
                <option key={type} value={type}>
                  {searchRecordTypeLabel(type)}
                </option>
              ))}
            </select>
          </label>
          <Button
            variant="danger"
            disabled={actionLoading}
            onClick={() => setRebuildOpen(true)}
          >
            Rebuild index
          </Button>
          <Button
            variant="danger"
            disabled={actionLoading}
            onClick={() => setReconcileOpen(true)}
          >
            Run reconciliation
          </Button>
        </div>
        {lastReindex ? (
          <p className="form-note" role="status">
            Last rebuild:{" "}
            {lastReindex.recordType ?? "all record types"} —{" "}
            {lastReindex.indexed !== null
              ? `${lastReindex.indexed} record${lastReindex.indexed === 1 ? "" : "s"} indexed`
              : "finished"}
            {lastReindex.durationMs !== null
              ? ` in ${lastReindex.durationMs} ms`
              : ""}
            .
          </p>
        ) : null}
        {lastReconcile ? (
          <p className="form-note" role="status">
            Last reconciliation: checked {lastReconcile.checked} ·{" "}
            {lastReconcile.missing} missing · {lastReconcile.stale}{" "}
            stale · {lastReconcile.removed} removed · drift{" "}
            {lastReconcile.drift}.
          </p>
        ) : null}
      </Card>
    </div>
  );

  return (
    <div>
      <PageHeader
        title="Search Index"
        description="Health of the SQLite FTS5 search index: provider state, per-type counts, freshness, and the indexed-field mappings. Rebuild and reconciliation are Admin-only and audited by the engine."
        actions={
          <>
            <Button disabled={!canAdmin || loading} onClick={() => void load()}>
              Refresh
            </Button>
            <Button onClick={() => navigate("/app/search")}>
              Back to search
            </Button>
          </>
        }
      />
      {!canAdmin ? (
        <ErrorState
          title="You don't have permission to view search index health"
          description="Your account does not have the search:admin permission."
          details="Missing permission: search:admin"
        />
      ) : loading ? (
        <>
          <LoadingState label="Loading search status…" />
          <Skeleton lines={4} label="Loading search status" />
        </>
      ) : error ? (
        <ErrorState
          title="Could not load search status"
          description="The search index status could not be loaded. No cached or placeholder numbers are shown."
          details={error.message}
          onRetry={() => void load()}
        />
      ) : status ? (
        <>
          {status.lag > 0 ? (
            <p
              className="form-note"
              role="alert"
              style={{ color: "var(--warning, #9a6b0f)" }}
            >
              Index is {status.lag} event{status.lag === 1 ? "" : "s"} behind
              — results may be slightly stale.
            </p>
          ) : null}
          <Card title="Provider">
            <dl className="kv-list">
              <dt>Search provider</dt>
              <dd>
                {status.provider === "fts5" ? "SQLite FTS5" : status.provider}
              </dd>
              <dt>Elasticsearch</dt>
              <dd>
                {status.elasticsearch.state === "not-configured" ? (
                  <>
                    <Badge tone="muted">Not configured</Badge>{" "}
                    {status.elasticsearch.note ||
                      "Elasticsearch is not configured — search runs on SQLite FTS5 only."}
                  </>
                ) : (
                  <>
                    <Badge tone="info">{status.elasticsearch.state}</Badge>{" "}
                    {status.elasticsearch.note}
                  </>
                )}
              </dd>
              <dt>Index integrity</dt>
              <dd>
                <Badge
                  tone={
                    status.integrity === "ok"
                      ? "ok"
                      : status.integrity === "unknown"
                        ? "muted"
                        : "warning"
                  }
                >
                  {status.integrity}
                </Badge>
              </dd>
              <dt>Schema version</dt>
              <dd>
                {status.schemaVersion !== null ? `v${status.schemaVersion}` : "—"}
              </dd>
            </dl>
          </Card>
          <div style={{ marginTop: 20 }}>
            <Card title="Freshness">
              <dl className="kv-list">
                <dt>Last indexed event</dt>
                <dd className="mono">{status.lastIndexedEventId ?? "—"}</dd>
                <dt>Pending events</dt>
                <dd>{status.pendingEvents}</dd>
                <dt>Events behind (lag)</dt>
                <dd>{status.lag}</dd>
              </dl>
            </Card>
          </div>
          <div style={{ marginTop: 20 }}>
            <Card title="Indexed records by type">
              <dl className="kv-list">
                {SEARCH_RECORD_TYPES.flatMap((type) => [
                  <dt key={`${type}-dt`}>{searchRecordTypeLabel(type)}</dt>,
                  <dd key={`${type}-dd`}>
                    {status.counts[type] !== null ? status.counts[type] : "—"}
                  </dd>,
                ])}
              </dl>
              <p className="form-note" style={{ marginBottom: 0 }}>
                Mapping versions:{" "}
                {Object.keys(status.mappingVersions).length === 0
                  ? "none reported"
                  : SEARCH_RECORD_TYPES.map((type) => {
                      const version = status.mappingVersions[type];
                      return `${searchRecordTypeLabel(type)} ${version !== null && version !== undefined ? `v${version}` : "—"}`;
                    }).join(" · ")}
              </p>
            </Card>
          </div>
          <div style={{ marginTop: 20 }}>
            <Card title="Indexed-field mappings">
              {mappingsError ? (
                <ErrorState
                  title="Could not load search mappings"
                  description="The mappings list could not be loaded. Index status above is unaffected."
                  details={mappingsError}
                  onRetry={() => void load()}
                />
              ) : mappings.length === 0 ? (
                <EmptyState
                  title="No mappings reported"
                  description="The engine reported no indexed-field mappings. Fields that are never indexed are not searchable."
                />
              ) : (
                <DataTable<SearchMapping>
                  columns={mappingColumns}
                  rows={mappings}
                  rowKey={(r) => r.recordType}
                  searchPlaceholder="Search mappings"
                  searchText={(r) =>
                    `${r.recordType} ${r.textFields.join(" ")} ${r.filterFields.join(" ")} ${r.neverIndexed.join(" ")}`
                  }
                  pageSize={25}
                  emptyTitle="No mappings match"
                  emptyDescription="No mappings match the table search."
                />
              )}
            </Card>
          </div>
        </>
      ) : null}
      {canAdmin && !loading ? adminCard : null}

      <ConfirmDialog
        open={rebuildOpen}
        title="Rebuild search index?"
        description={
          <>
            This re-indexes{" "}
            {rebuildType
              ? `all ${searchRecordTypeLabel(rebuildType).toLowerCase()} records`
              : "every record of every type"}
            . Search may return incomplete results while the rebuild runs.
          </>
        }
        confirmLabel="Rebuild index"
        requireTypedText="REBUILD"
        loading={actionLoading}
        onConfirm={() => void runRebuild()}
        onCancel={() => setRebuildOpen(false)}
      />
      <ConfirmDialog
        open={reconcileOpen}
        title="Run search reconciliation?"
        description="This checks the search index against the records and reports missing, stale, removed and drifted entries. It does not change records."
        confirmLabel="Run reconciliation"
        requireTypedText="RECONCILE"
        loading={actionLoading}
        onConfirm={() => void runReconcile()}
        onCancel={() => setReconcileOpen(false)}
      />
    </div>
  );
}
