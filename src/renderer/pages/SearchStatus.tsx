import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  TextField,
} from "../components/primitives";
import {
  ConfirmDialog,
  Dialog,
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
  EsConfig,
  EsRebuildResult,
  EsReconcileResult,
  SearchMapping,
  SearchReconcileResult,
  SearchReindexResult,
  SearchStatus,
} from "../../shared/ipc";
import { navigate } from "../lib/router";
import {
  SearchIndexSecondary,
  SearchIndexStaleBanner,
  SearchIndexWorkspace,
  safeSearchIndexError,
  useSearchIndexLoad,
} from "./SearchIndexWorkspace";

/**
 * Search index health / admin (ITSM Step 6, UI/UX spec SRCH-02;
 * Elasticsearch provider administration added in Step 11).
 *
 * Admin-visible: the whole page is gated on `search:admin` (the
 * permission the matrix assigns to rebuild / reconcile / mappings
 * management, and — Step 11 decision, no new permission — to all
 * six `search.elasticsearch.*` methods). Non-admins get the
 * permission-denied state naming `search:admin` instead of the page.
 *
 * No fake freshness: every number on this page comes from
 * `search.status` (plus the mappings list and the ES config). A
 * failed status call shows the engine error — never cached or
 * placeholder numbers. Counts the engine does not report render
 * as "—", not zero. The API-key value is never shown: the config
 * reports only whether a key secret is set, never the value.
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
  // Step 11 — Elasticsearch administration.
  const [esConfig, setEsConfig] = useState<EsConfig | null>(null);
  const [esConfigError, setEsConfigError] = useState<string | null>(null);
  const [configureOpen, setConfigureOpen] = useState(false);
  const [cfgModel, setCfgModel] = useState<"a" | "b">("b");
  const [cfgBaseUrl, setCfgBaseUrl] = useState("");
  const [cfgSecretId, setCfgSecretId] = useState("");
  const [cfgError, setCfgError] = useState<string | null>(null);
  const [disableOpen, setDisableOpen] = useState(false);
  const [esRebuildOpen, setEsRebuildOpen] = useState(false);
  const [esReconcileOpen, setEsReconcileOpen] = useState(false);
  const [esRebuildType, setEsRebuildType] = useState<string>("");
  const [esActionLoading, setEsActionLoading] = useState(false);
  const [lastEsRebuild, setLastEsRebuild] = useState<EsRebuildResult | null>(null);
  const [lastEsReconcile, setLastEsReconcile] = useState<EsReconcileResult | null>(null);

  const canAdmin = isDesignPreview || hasPermission(PERM_SEARCH_ADMIN);
  const statusLoad = useSearchIndexLoad();
  const mappingsLoad = useSearchIndexLoad();
  const esConfigLoad = useSearchIndexLoad();
  const hasLoaded = statusLoad.hasLoaded;

  const load = useCallback(async () => {
    const statusTicket = statusLoad.begin();
    const mappingsTicket = mappingsLoad.begin();
    const esTicket = esConfigLoad.begin();
    setLoading(true);
    const api = getApi();
    const [statusRes, mappingsRes, esConfigRes] = await Promise.all([
      api.getSearchStatus(),
      api.listSearchMappings(),
      api.getElasticsearchConfig(),
    ]);
    if (!statusLoad.isCurrent(statusTicket)) return;
    setLoading(false);
    // Per-source honesty: a failed refresh keeps that source's
    // last-good data labelled stale; a failed first load is
    // unavailable for that source only, never empty/zero/healthy,
    // and never blanks the other sources.
    if (!statusRes.ok) {
      if (!statusLoad.fail(statusTicket)) setError(statusRes.error);
    } else if (statusLoad.succeed(statusTicket)) {
      setError(null);
      setStatus(statusRes.data);
    }
    if (!mappingsRes.ok) {
      if (!mappingsLoad.fail(mappingsTicket)) {
        setMappingsError(safeSearchIndexError(mappingsRes.error));
      }
    } else if (mappingsLoad.succeed(mappingsTicket)) {
      setMappingsError(null);
      setMappings(mappingsRes.data);
    }
    if (!esConfigRes.ok) {
      if (!esConfigLoad.fail(esTicket)) {
        setEsConfigError(safeSearchIndexError(esConfigRes.error));
      }
    } else if (esConfigLoad.succeed(esTicket)) {
      setEsConfigError(null);
      setEsConfig(esConfigRes.data);
    }
    // Load guards are stable per render via refs/state identity in
    // the workspace hook pattern used by #68.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (!canAdmin) return;
    void load();
  }, [canAdmin, load]);

  const runRebuild = async () => {
    setActionLoading(true);
    // #79: reindex is chunked (bounded per engine call so it can
    // never wedge the engine); repeat until it stops reporting
    // `running`, showing progress between chunks.
    let res = await getApi().reindexSearch(
      rebuildType
        ? (rebuildType as (typeof SEARCH_RECORD_TYPES)[number])
        : undefined,
    );
    for (let chunk = 0; res.ok && res.data.status === "running" && chunk < 10000; chunk += 1) {
      setLastReindex(res.data);
      res = await getApi().reindexSearch(
        rebuildType
          ? (rebuildType as (typeof SEARCH_RECORD_TYPES)[number])
          : undefined,
      );
    }
    setActionLoading(false);
    setRebuildOpen(false);
    if (!res.ok) {
      notify("error", safeSearchIndexError(res.error));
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
      notify("error", safeSearchIndexError(res.error));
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

  // ----- Step 11: Elasticsearch administration (all search:admin) -----

  const openConfigure = () => {
    setCfgModel((esConfig?.model as "a" | "b" | undefined) ?? "b");
    setCfgBaseUrl(esConfig?.baseUrl ?? "");
    setCfgSecretId(esConfig?.apiKeySecretId ?? "");
    setCfgError(null);
    setConfigureOpen(true);
  };

  const runConfigure = async () => {
    if (!cfgBaseUrl.trim() || !cfgSecretId.trim()) {
      setCfgError("Base URL and API-key secret id are both required.");
      return;
    }
    setEsActionLoading(true);
    setCfgError(null);
    const res = await getApi().configureElasticsearch({
      model: cfgModel,
      baseUrl: cfgBaseUrl.trim(),
      apiKeySecretId: cfgSecretId.trim(),
    });
    setEsActionLoading(false);
    if (!res.ok) {
      setCfgError(safeSearchIndexError(res.error));
      return;
    }
    setConfigureOpen(false);
    setLastEsRebuild(null);
    setLastEsReconcile(null);
    notify(
      "success",
      res.data.clusterVersion
        ? `Elasticsearch configured — cluster answered as version ${res.data.clusterVersion}.`
        : "Elasticsearch configuration saved. The cluster did not answer the probe — status shows unavailable, not healthy.",
    );
    void load();
  };

  const runProbe = async () => {
    setEsActionLoading(true);
    const res = await getApi().probeElasticsearch();
    setEsActionLoading(false);
    if (!res.ok) {
      notify("error", safeSearchIndexError(res.error));
      return;
    }
    notify(
      "success",
      res.data.state === "available"
        ? `Elasticsearch probe OK — ${res.data.clusterVersion ?? "cluster"} reachable.`
        : `Elasticsearch probe reports ${res.data.state}: ${res.data.note}`,
    );
    void load();
  };

  const runEsRebuild = async () => {
    setEsActionLoading(true);
    const res = await getApi().rebuildElasticsearch(
      esRebuildType
        ? (esRebuildType as (typeof SEARCH_RECORD_TYPES)[number])
        : undefined,
    );
    setEsActionLoading(false);
    setEsRebuildOpen(false);
    if (!res.ok) {
      notify("error", safeSearchIndexError(res.error));
      return;
    }
    setLastEsRebuild(res.data);
    setLastEsReconcile(null);
    notify(
      "success",
      `Elasticsearch rebuild finished for ${res.data.recordType ?? "all record types"}: ${res.data.indexed} record${res.data.indexed === 1 ? "" : "s"} indexed, ${res.data.skipped} skipped, drift ${res.data.drift}.`,
    );
    void load();
  };

  const runEsReconcile = async () => {
    setEsActionLoading(true);
    const res = await getApi().reconcileElasticsearch();
    setEsActionLoading(false);
    setEsReconcileOpen(false);
    if (!res.ok) {
      notify("error", safeSearchIndexError(res.error));
      return;
    }
    setLastEsReconcile(res.data);
    setLastEsRebuild(null);
    notify(
      "success",
      `Elasticsearch reconciliation checked ${res.data.checked} records — ${res.data.missing} missing, ${res.data.stale} stale, ${res.data.removed} removed, drift ${res.data.drift}.`,
    );
    void load();
  };

  const runDisable = async () => {
    setEsActionLoading(true);
    const res = await getApi().disableElasticsearch();
    setEsActionLoading(false);
    setDisableOpen(false);
    if (!res.ok) {
      notify("error", safeSearchIndexError(res.error));
      return;
    }
    notify("success", "Elasticsearch disabled — search now runs on SQLite FTS5 only. The cluster index is left intact.");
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
        {lastReindex?.elasticsearch &&
        lastReindex.elasticsearch.status === "deferred" ? (
          <p className="form-note" role="alert">
            Elasticsearch rebuild deferred:{" "}
            {lastReindex.elasticsearch.note ?? "the cluster could not be reached."}{" "}
            The FTS5 rebuild above still completed.
          </p>
        ) : null}
      </Card>
      <SearchIndexSecondary title="Elasticsearch administration">
        <Card title="Elasticsearch administration">
          <p className="form-note">
            Configure the Elasticsearch provider (Model B one-command
            local setup, or Model A operator-managed external cluster),
            probe the cluster, rebuild or reconcile the ES index, or
            disable the provider. Every action requires{" "}
            <span className="mono">search:admin</span> and is audited
            by the engine. The API key is a secret reference only:
            create the key as a secret first (Secrets), then paste its
            secret id here — the key value is never typed into this
            page and never shown back.
          </p>
          <div style={{ display: "flex", flexWrap: "wrap", gap: 12, alignItems: "flex-end" }}>
            <Button
              variant="primary"
              disabled={esActionLoading}
              onClick={openConfigure}
            >
              Configure Elasticsearch
            </Button>
            <Button disabled={esActionLoading} onClick={() => void runProbe()}>
              Probe cluster
            </Button>
            <label className="filter-select" htmlFor="search-es-rebuild-type">
              <span className="filter-select-label">ES rebuild scope</span>
              <select
                id="search-es-rebuild-type"
                className="field-input"
                value={esRebuildType}
                onChange={(e) => setEsRebuildType(e.target.value)}
                disabled={esActionLoading}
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
              disabled={esActionLoading}
              onClick={() => setEsRebuildOpen(true)}
            >
              Rebuild ES index
            </Button>
            <Button
              variant="danger"
              disabled={esActionLoading}
              onClick={() => setEsReconcileOpen(true)}
            >
              Reconcile ES index
            </Button>
            <Button
              variant="danger"
              disabled={esActionLoading}
              onClick={() => setDisableOpen(true)}
            >
              Disable Elasticsearch
            </Button>
          </div>
          {lastEsRebuild ? (
            <p className="form-note" role="status">
              Last ES rebuild: {lastEsRebuild.recordType ?? "all record types"} —{" "}
              {lastEsRebuild.indexed} record{lastEsRebuild.indexed === 1 ? "" : "s"} indexed,{" "}
              {lastEsRebuild.skipped} skipped, drift {lastEsRebuild.drift} in{" "}
              {lastEsRebuild.durationMs} ms.
            </p>
          ) : null}
          {lastEsReconcile ? (
            <p className="form-note" role="status">
              Last ES reconciliation: checked {lastEsReconcile.checked} ·{" "}
              {lastEsReconcile.missing} missing · {lastEsReconcile.stale}{" "}
              stale · {lastEsReconcile.removed} removed · drift{" "}
              {lastEsReconcile.drift}.
            </p>
          ) : null}
        </Card>
      </SearchIndexSecondary>
    </div>
  );

  return (
    <SearchIndexWorkspace>
      <PageHeader drawingNo="MOL-SS-001"
        title="Search Index"
        description="Health of the SQLite FTS5 search index and the Elasticsearch provider (Step 11): provider state, per-type counts, freshness, and the indexed-field mappings. Rebuild, reconciliation and Elasticsearch administration are Admin-only and audited by the engine."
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
      <SearchIndexStaleBanner staleSince={statusLoad.staleSince} />
      <SearchIndexStaleBanner staleSince={mappingsLoad.staleSince} />
      <SearchIndexStaleBanner staleSince={esConfigLoad.staleSince} />
      {!canAdmin ? (
        <ErrorState
          title="You don't have permission to view search index health"
          description="Your account does not have the search:admin permission."
          details="Missing permission: search:admin"
        />
      ) : loading && !hasLoaded ? (
        <>
          <LoadingState label="Loading search status…" />
          <Skeleton lines={4} label="Loading search status" />
        </>
      ) : error && !hasLoaded ? (
        <ErrorState
          title="Could not load search status"
          description="The search index status could not be loaded. No cached or placeholder numbers are shown."
          details={safeSearchIndexError(error)}
          onRetry={() => void load()}
        />
      ) : status ? (
        <>
          {status.lag > 0 ? (
            <p
              className="form-note"
              role="alert"
              style={{ color: "var(--warning)" }}
            >
              Index is {status.lag} event{status.lag === 1 ? "" : "s"} behind
              — results may be slightly stale.
            </p>
          ) : null}
          {status.degraded ? (
            <p className="form-note" role="alert" style={{ color: "var(--warning)" }}>
              Index degraded — search is served by SQLite FTS5 and
              results may be stale. Configured is not available.
            </p>
          ) : null}
          <Card title="Provider">
            <dl className="kv-list">
              <dt>Search provider</dt>
              <dd>
                {status.provider === "fts5"
                  ? "SQLite FTS5"
                  : status.provider === "elasticsearch"
                    ? "Elasticsearch"
                    : "Unknown provider"}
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
                    <Badge
                      tone={
                        status.elasticsearch.state === "available"
                        ? "ok"
                        : "warning"
                      }
                    >
                      {["available", "degraded", "unavailable"].includes(
                        status.elasticsearch.state,
                      )
                        ? status.elasticsearch.state
                        : "Unknown state"}
                    </Badge>{" "}
                    {status.elasticsearch.note}
                  </>
                )}
              </dd>
              <dt>Index integrity</dt>
              <dd>
                <Badge
                  tone={
                    status.integrity === "ok" ? "ok" : "warning"
                  }
                >
                  {status.integrity === "ok"
                    ? "ok"
                    : status.integrity === "unknown"
                      ? "Unknown"
                      : status.integrity}
                </Badge>
              </dd>
              <dt>Schema version</dt>
              <dd>
                {status.schemaVersion !== null ? `v${status.schemaVersion}` : "—"}
              </dd>
            </dl>
          </Card>
          <SearchIndexSecondary title="Elasticsearch detail">
            <Card title="Elasticsearch">
              {status.degraded && status.degradationNotice ? (
                <p
                  className="form-note"
                  role="alert"
                  style={{ color: "var(--warning)" }}
                >
                  {status.degradationNotice} — search is currently served
                  by SQLite FTS5.
                </p>
              ) : null}
              <dl className="kv-list">
                <dt>State</dt>
                <dd>
                  <Badge
                    tone={
                      status.elasticsearch.state === "available"
                        ? "ok"
                        : status.elasticsearch.state === "not-configured"
                          ? "muted"
                          : "warning"
                    }
                  >
                    {["available", "degraded", "unavailable", "not-configured"].includes(
                      status.elasticsearch.state,
                    )
                      ? status.elasticsearch.state
                      : "Unknown state"}
                  </Badge>{" "}
                  {status.elasticsearch.note}
                </dd>
                <dt>Deployment model</dt>
                <dd>
                  {status.elasticsearch.model === "b"
                    ? "B — one-command local (single node, loopback-only)"
                    : status.elasticsearch.model === "a"
                      ? "A — operator-managed external"
                      : "—"}
                </dd>
                <dt>Base URL</dt>
                <dd className="mono">{status.elasticsearch.baseUrl ?? "—"}</dd>
                <dt>Index</dt>
                <dd className="mono">{status.elasticsearch.indexName}</dd>
                <dt>API key</dt>
                <dd>
                  {status.elasticsearch.apiKeyConfigured
                    ? "Configured (secret reference only — the value is never shown)"
                    : "Not configured"}
                </dd>
                <dt>Last indexed event (ES)</dt>
                <dd className="mono">
                  {status.elasticsearch.lastIndexedEventId ?? "—"}
                </dd>
                <dt>Pending documents</dt>
                <dd>{status.elasticsearch.pendingDocuments}</dd>
                <dt>Last error</dt>
                <dd>
                  {status.elasticsearch.lastError
                    ? "Error recorded (detail not shown)"
                    : "—"}
                </dd>
                <dt>Last probe</dt>
                <dd className="mono">{status.elasticsearch.lastProbeAt ?? "—"}</dd>
                <dt>Consecutive failures</dt>
                <dd>{status.elasticsearch.consecutiveFailures}</dd>
                <dt>Schema version</dt>
                <dd>v{status.elasticsearch.schemaVersion}</dd>
                <dt>Pinned version</dt>
                <dd className="mono">{status.elasticsearch.pinnedVersion}</dd>
              </dl>
              <p className="form-note" style={{ marginBottom: 0 }}>
                Per-type ES counts:{" "}
                {status.elasticsearch.counts === null
                  ? "not reported yet — probe or rebuild to populate"
                  : SEARCH_RECORD_TYPES.map((type) => {
                      const n = status.elasticsearch.counts?.[type];
                      return `${searchRecordTypeLabel(type)} ${n !== null && n !== undefined ? n : "—"}`;
                    }).join(" · ")}
              </p>
              <p className="form-note" style={{ marginBottom: 0 }}>
                {status.elasticsearch.bundlingGate ||
                  "Model B cannot ship until licence sign-off + OpenSearch evaluation (OPEN-11-1)."}
              </p>
              {esConfigError ? (
                <p className="form-note" role="alert">
                  Could not load the Elasticsearch configuration: {esConfigError}
                </p>
              ) : null}
            </Card>
          </SearchIndexSecondary>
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
          <SearchIndexSecondary title="Indexed-field mappings — never-indexed fields are not searchable">
            <Card title="Indexed-field mappings">
              {mappingsError ? (
                <ErrorState
                  title="Could not load search mappings"
                  description="The mappings list could not be loaded. Index status above is unaffected."
                  details={mappingsError}
                  onRetry={() => void load()}
                />
              ) : !mappingsLoad.hasLoaded ? (
                <EmptyState
                  title="Mappings unknown"
                  description="Mappings have not loaded successfully yet — this is not a claim that no mappings exist."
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
          </SearchIndexSecondary>
        </>
      ) : null}
      {canAdmin && (!loading || hasLoaded) ? adminCard : null}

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
      <ConfirmDialog
        open={esRebuildOpen}
        title="Rebuild Elasticsearch index?"
        description={
          <>
            This drops and re-creates the Elasticsearch index (or
            deletes-by-query for one record type) and re-indexes from
            SQLite. Search keeps serving from FTS5 while it runs.
          </>
        }
        confirmLabel="Rebuild ES index"
        requireTypedText="REBUILD"
        loading={esActionLoading}
        onConfirm={() => void runEsRebuild()}
        onCancel={() => setEsRebuildOpen(false)}
      />
      <ConfirmDialog
        open={esReconcileOpen}
        title="Reconcile Elasticsearch index?"
        description="This compares the Elasticsearch index with SQLite and repairs drift (missing, stale and orphaned documents). It does not change records."
        confirmLabel="Reconcile ES index"
        requireTypedText="RECONCILE"
        loading={esActionLoading}
        onConfirm={() => void runEsReconcile()}
        onCancel={() => setEsReconcileOpen(false)}
      />
      <ConfirmDialog
        open={disableOpen}
        title="Disable Elasticsearch?"
        description="Search will run on SQLite FTS5 only. The Elasticsearch index is left intact on the cluster — disabling does not delete cluster data."
        confirmLabel="Disable Elasticsearch"
        requireTypedText="DISABLE"
        loading={esActionLoading}
        onConfirm={() => void runDisable()}
        onCancel={() => setDisableOpen(false)}
      />
      {configureOpen ? (
        <Dialog
          title="Configure Elasticsearch"
          onClose={() => setConfigureOpen(false)}
          actions={
            <>
              <Button
                variant="secondary"
                disabled={esActionLoading}
                onClick={() => setConfigureOpen(false)}
              >
                Cancel
              </Button>
              <Button
                variant="primary"
                disabled={esActionLoading}
                onClick={() => void runConfigure()}
              >
                {esActionLoading ? "Saving…" : "Save and probe"}
              </Button>
            </>
          }
        >
          <p className="form-note">
            The engine live-probes the cluster on save and reports the
            honest outcome: a saved config for a stopped node shows as
            unavailable, not healthy. Model B must be a loopback URL;
            plain HTTP to a non-loopback host is refused.
          </p>
          <Select
            id="es-config-model"
            label="Deployment model"
            value={cfgModel}
            onChange={(e) => setCfgModel(e.target.value as "a" | "b")}
            options={[
              { value: "b", label: "B — one-command local (loopback-only)" },
              { value: "a", label: "A — operator-managed external" },
            ]}
          />
          <TextField
            id="es-config-base-url"
            label="Base URL"
            hint={
              cfgModel === "b"
                ? "Model B: the loopback cluster, e.g. http://127.0.0.1:9200 (or https://127.0.0.1:9200 once TLS is on)."
                : "Model A: the operator-managed cluster URL (https only for non-loopback hosts)."
            }
            value={cfgBaseUrl}
            onChange={(e) => setCfgBaseUrl(e.target.value)}
            placeholder="http://127.0.0.1:9200"
            autoComplete="off"
          />
          <TextField
            id="es-config-secret-id"
            label="API-key secret id"
            hint="Create the Elasticsearch API key as a secret first (Secrets page), then paste its secret id here. The key value is never entered or shown on this page."
            value={cfgSecretId}
            onChange={(e) => setCfgSecretId(e.target.value)}
            placeholder="secret-…"
            autoComplete="off"
          />
          {esConfig?.apiKeyConfigured ? (
            <p className="form-note">
              A key secret is already set. Saving with a different secret
              id replaces it; leaving this field as-is keeps it.
            </p>
          ) : null}
          {cfgError ? (
            <p className="form-note" role="alert">
              {cfgError}
            </p>
          ) : null}
        </Dialog>
      ) : null}
    </SearchIndexWorkspace>
  );
}
