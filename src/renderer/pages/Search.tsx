import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  TextField,
} from "../components/primitives";
import {
  EmptyState,
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import { Pagination } from "../components/Table";
import { Icon } from "../components/icons";
import { getApi } from "../lib/api";
import { formatDateTime } from "../lib/itsm";
import {
  EMPTY_SEARCH_FILTERS,
  SEARCH_RECORD_TYPES,
  detailPathForResult,
  hasActiveFilters,
  permissionFromErrorMessage,
  searchRecordTypeIcon,
  searchRecordTypeLabel,
  type SearchFilters,
} from "../lib/search";
import type { ApiError, SearchResult } from "../../shared/ipc";
import { navigate } from "../lib/router";
import {
  SearchSecondary,
  SearchStaleBanner,
  SearchWorkspace,
  safeSearchError,
  useSearchLoad,
} from "./SearchWorkspace";

const PAGE_SIZE = 25;

/** datetime-local value ("2026-12-01T07:30") -> ISO instant, or
 *  undefined when blank/invalid. */
function toIso(value: string): string | undefined {
  if (!value.trim()) return undefined;
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? undefined : date.toISOString();
}

export function SearchPage({ initialQuery }: { initialQuery: string }) {
  // The URL query is the source of truth: the header box navigates
  // here with ?q=…, and this page's own search input does the same,
  // so the two boxes stay in sync and Back works.
  const [query, setQuery] = useState(initialQuery);
  const [draftQuery, setDraftQuery] = useState(initialQuery);
  // Draft filter inputs; applied only on Apply, so typing does not
  // fire a request per keystroke (Events.tsx pattern).
  const [draftFilters, setDraftFilters] = useState<SearchFilters>(EMPTY_SEARCH_FILTERS);
  const [appliedFilters, setAppliedFilters] = useState<SearchFilters>(EMPTY_SEARCH_FILTERS);
  const [page, setPage] = useState(0);
  const [results, setResults] = useState<SearchResult[]>([]);
  const [total, setTotal] = useState(0);
  const [lag, setLag] = useState(0);
  const [degraded, setDegraded] = useState(false);
  /** D-10 notice verbatim from the engine when degraded, else null. */
  const [degradationNotice, setDegradationNotice] = useState<string | null>(null);
  const [providerLine, setProviderLine] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<ApiError | null>(null);
  /** True once a non-empty query has been run (drives the empty copy). */
  const [searched, setSearched] = useState(false);
  const load = useSearchLoad();
  const hasLoaded = load.hasLoaded;

  const runSearch = useCallback(
    async (q: string, filters: SearchFilters, pageIndex: number) => {
      if (!q.trim()) {
        load.reset();
        setResults([]);
        setTotal(0);
        setLag(0);
        setDegraded(false);
        setDegradationNotice(null);
        setProviderLine(null);
        setSearched(false);
        setLoading(false);
        setError(null);
        return;
      }
      const ticket = load.begin();
      setLoading(true);
      setError(null);
      const api = getApi();
      // The provider line needs the Elasticsearch state, which only
      // search.status reports. A failed status read degrades the line
      // to the provider the query response itself reports — never a
      // guessed "not configured".
      const [queryRes, statusRes] = await Promise.all([
        api.searchQuery({
          query: q.trim(),
          recordTypes: filters.recordTypes.length > 0 ? filters.recordTypes : undefined,
          state: filters.state.trim() || undefined,
          assignee: filters.assignee.trim() || undefined,
          owner: filters.owner.trim() || undefined,
          category: filters.category.trim() || undefined,
          dateFrom: toIso(filters.dateFrom),
          dateTo: toIso(filters.dateTo),
          limit: PAGE_SIZE,
          offset: pageIndex * PAGE_SIZE,
        }),
        api.getSearchStatus(),
      ]);
      if (!load.isCurrent(ticket)) return;
      setLoading(false);
      if (!queryRes.ok) {
        // Failed refresh keeps last-good results labelled stale;
        // failed first search is unavailable, never "no results".
        if (!load.fail(ticket)) setError(queryRes.error);
        setSearched(true);
        return;
      }
      if (!load.succeed(ticket)) return;
      setResults(queryRes.data.results);
      setTotal(queryRes.data.total);
      setLag(queryRes.data.lag);
      setDegraded(queryRes.data.degraded);
      // The D-10 notice, verbatim from the engine — the visible
      // "search degraded" signal (Step 11). Never invented here.
      setDegradationNotice(queryRes.data.degradationNotice ?? null);
      setSearched(true);
      const providerName =
        queryRes.data.provider === "fts5"
          ? "SQLite FTS5"
          : queryRes.data.provider === "elasticsearch"
            ? "Elasticsearch"
            : queryRes.data.provider;
      if (statusRes.ok) {
        const es = statusRes.data.elasticsearch;
        setProviderLine(
          es.state === "not-configured"
            ? `Search: ${providerName} · Elasticsearch not configured`
            : `Search: ${providerName} · Elasticsearch: ${es.state}`,
        );
      } else {
        setProviderLine(
          `Search: ${providerName} · Index status unavailable`,
        );
      }
    },
    [],
  );

  // A new ?q=… remounts this page (App keys by route), so this runs
  // once per submitted query. Filters reset with a new query.
  useEffect(() => {
    setQuery(initialQuery);
    setDraftQuery(initialQuery);
    setDraftFilters(EMPTY_SEARCH_FILTERS);
    setAppliedFilters(EMPTY_SEARCH_FILTERS);
    setPage(0);
    void runSearch(initialQuery, EMPTY_SEARCH_FILTERS, 0);
  }, [initialQuery, runSearch]);

  const submitQuery = () => {
    const q = draftQuery.trim();
    if (!q) {
      navigate("/app/search");
      return;
    }
    navigate(`/app/search?q=${encodeURIComponent(q)}`);
  };

  const applyFilters = () => {
    setPage(0);
    setAppliedFilters(draftFilters);
    void runSearch(query, draftFilters, 0);
  };

  const clearFilters = () => {
    setDraftFilters(EMPTY_SEARCH_FILTERS);
    setPage(0);
    setAppliedFilters(EMPTY_SEARCH_FILTERS);
    void runSearch(query, EMPTY_SEARCH_FILTERS, 0);
  };

  const retry = () => void runSearch(query, appliedFilters, page);

  const toggleType = (type: (typeof SEARCH_RECORD_TYPES)[number]) => {
    setDraftFilters((current) => ({
      ...current,
      recordTypes: current.recordTypes.includes(type)
        ? current.recordTypes.filter((t) => t !== type)
        : [...current.recordTypes, type],
    }));
  };

  const pages = Math.max(1, Math.ceil(total / PAGE_SIZE));
  const filtersActive = hasActiveFilters(appliedFilters);
  // Permission-aware search (matrix §3.10): the engine filters
  // results to records the caller may read. A whole-query refusal
  // names the missing permission when the engine names one.
  const deniedPermission = error?.code === "PERMISSION_DENIED"
    ? permissionFromErrorMessage(error.message)
    : null;

  return (
    <SearchWorkspace>
      <PageHeader drawingNo="MOL-SR-001"
        title="Search"
        description="Search across incidents, changes, problems, requests, CMDB records, knowledge articles, audit records, users, device clients, secret references and roles. Results are ranked by relevance and limited to records you are allowed to read."
        actions={
          <>
            <Button
              disabled={loading || !query.trim()}
              onClick={retry}
            >
              Refresh
            </Button>
            <Button onClick={() => navigate("/app/search/status")}>
              Index status
            </Button>
          </>
        }
      />
      {providerLine ? (
        <p className="form-note" role="note">
          {providerLine}
          {degraded ? " · Index degraded" : ""}
        </p>
      ) : null}
      {degraded && degradationNotice ? (
        <p
          className="form-note"
          role="alert"
          style={{ color: "var(--warning)" }}
        >
          {degradationNotice} — results below are served by SQLite FTS5,
          not by Elasticsearch.
        </p>
      ) : null}
      {lag > 0 ? (
        <p
          className="form-note"
          role="alert"
          style={{ color: "var(--warning)" }}
        >
          Index is {lag} event{lag === 1 ? "" : "s"} behind — results may be
          slightly stale.
        </p>
      ) : null}

      <SearchStaleBanner staleSince={load.staleSince} />
      <Card title="Search">
        <div
          style={{
            display: "flex",
            flexWrap: "wrap",
            gap: 12,
            alignItems: "flex-end",
          }}
        >
          <div style={{ minWidth: 280, flex: "1 1 280px" }}>
            <TextField
              id="search-query"
              label="Query"
              value={draftQuery}
              onChange={(e) => setDraftQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  submitQuery();
                }
              }}
              autoComplete="off"
              hint="Search terms are sent to the search engine only — they are never stored."
            />
          </div>
          <Button variant="primary" onClick={submitQuery}>
            Search
          </Button>
        </div>
        <SearchSecondary
          title={
            filtersActive
              ? "Advanced filters — filters applied"
              : "Advanced filters"
          }
        >
        <fieldset
          style={{
            border: "1px solid var(--surface-border, #ccc)",
            borderRadius: 6,
            padding: 12,
            marginTop: 16,
          }}
        >
          <legend>Record types</legend>
          <div
            style={{
              display: "flex",
              flexWrap: "wrap",
              gap: "4px 16px",
            }}
          >
            {SEARCH_RECORD_TYPES.map((type) => (
              <label
                key={type}
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 6,
                  whiteSpace: "nowrap",
                }}
              >
                <input
                  type="checkbox"
                  checked={draftFilters.recordTypes.includes(type)}
                  onChange={() => toggleType(type)}
                />
                {searchRecordTypeLabel(type)}
              </label>
            ))}
          </div>
          <p className="form-note" style={{ marginBottom: 0 }}>
            No type selected means all types.
          </p>
        </fieldset>
        <div
          style={{
            display: "flex",
            flexWrap: "wrap",
            gap: 12,
            alignItems: "flex-end",
            marginTop: 12,
          }}
        >
          <div style={{ minWidth: 180, flex: "1 1 180px" }}>
            <TextField
              id="search-state"
              label="State"
              value={draftFilters.state}
              onChange={(e) =>
                setDraftFilters((c) => ({ ...c, state: e.target.value }))
              }
              autoComplete="off"
              hint="e.g. open, in-progress, resolved"
            />
          </div>
          <div style={{ minWidth: 180, flex: "1 1 180px" }}>
            <TextField
              id="search-assignee"
              label="Assignee"
              value={draftFilters.assignee}
              onChange={(e) =>
                setDraftFilters((c) => ({ ...c, assignee: e.target.value }))
              }
              autoComplete="off"
            />
          </div>
          <div style={{ minWidth: 180, flex: "1 1 180px" }}>
            <TextField
              id="search-owner"
              label="Owner"
              value={draftFilters.owner}
              onChange={(e) =>
                setDraftFilters((c) => ({ ...c, owner: e.target.value }))
              }
              autoComplete="off"
            />
          </div>
          <div style={{ minWidth: 180, flex: "1 1 180px" }}>
            <TextField
              id="search-category"
              label="Category"
              value={draftFilters.category}
              onChange={(e) =>
                setDraftFilters((c) => ({ ...c, category: e.target.value }))
              }
              autoComplete="off"
            />
          </div>
          <div style={{ minWidth: 200, flex: "1 1 200px" }}>
            <TextField
              id="search-from"
              label="Updated from"
              type="datetime-local"
              value={draftFilters.dateFrom}
              onChange={(e) =>
                setDraftFilters((c) => ({ ...c, dateFrom: e.target.value }))
              }
            />
          </div>
          <div style={{ minWidth: 200, flex: "1 1 200px" }}>
            <TextField
              id="search-to"
              label="Updated to"
              type="datetime-local"
              value={draftFilters.dateTo}
              onChange={(e) =>
                setDraftFilters((c) => ({ ...c, dateTo: e.target.value }))
              }
            />
          </div>
          <Button variant="primary" onClick={applyFilters}>
            Apply filters
          </Button>
          <Button onClick={clearFilters}>Clear</Button>
        </div>
        </SearchSecondary>
        {query.trim() && !hasLoaded && !error ? (
          <p className="form-note" style={{ marginBottom: 0 }}>
            Result total unknown until the search succeeds.
          </p>
        ) : null}
        {searched && !loading && !error ? (
          <p className="form-note" style={{ marginBottom: 0 }}>
            {total} result{total === 1 ? "" : "s"} match
            {filtersActive ? " the current filters" : ""} (engine-reported
            total for records you may read; 25 per page).
          </p>
        ) : null}
      </Card>

      <div style={{ marginTop: 20 }}>
        {loading && !hasLoaded ? (
          <>
            <LoadingState label="Searching…" />
            <Skeleton lines={4} label="Loading search results" />
          </>
        ) : error && !hasLoaded ? (
          <ErrorState
            title={
              error.code === "PERMISSION_DENIED"
                ? "You don't have permission to search these records"
                : "Could not run the search"
            }
            description={
              error.code === "PERMISSION_DENIED" ? (
                deniedPermission ? (
                  <>Your account does not have the {deniedPermission} permission.</>
                ) : (
                  <>
                    Your account has no read permission for the record types
                    this search covers. Results are limited to records you
                    are allowed to read.
                  </>
                )
              ) : (
                "The search could not be run."
              )
            }
            details={
              error.code === "PERMISSION_DENIED" && deniedPermission
                ? `Missing permission: ${deniedPermission}`
                : safeSearchError(error)
            }
            onRetry={retry}
          />
        ) : !searched ? (
          <EmptyState
            title="No query entered"
            description="Type search terms above and press Search. The search covers incidents, changes, problems, requests, CMDB records, knowledge articles, audit records, users, device clients, secret references and roles."
          />
        ) : results.length === 0 ? (
          <EmptyState
            title="No results"
            description={
              filtersActive
                ? `No records match “${query}” with the current filters. Try widening the date range or clearing a filter.`
                : `No records you may read match “${query}”. Try different search terms.`
            }
          />
        ) : (
          <>
            <ul
              className="search-results"
              style={{ listStyle: "none", margin: 0, padding: 0 }}
            >
              {results.map((result) => {
                const path = detailPathForResult(result);
                return (
                  <li key={`${result.recordType}:${result.recordId}`} className="search-result">
                    <div className="search-result-head">
                      <span aria-hidden="true">
                        <Icon name={searchRecordTypeIcon(result.recordType)} size={16} />
                      </span>{" "}
                      <span className="search-result-type">
                        {searchRecordTypeLabel(result.recordType)}
                      </span>
                      {result.number ? (
                        <span className="mono search-result-number">
                          {result.number}
                        </span>
                      ) : null}
                      {result.state ? (
                        <Badge tone="muted">{result.state}</Badge>
                      ) : null}
                    </div>
                    {path ? (
                      <button
                        type="button"
                        className="link-button search-result-title"
                        onClick={() => navigate(path)}
                      >
                        {result.title}
                      </button>
                    ) : (
                      <span className="search-result-title">{result.title}</span>
                    )}
                    {/* Snippet rendered as plain text by React — the
                        engine returns it as text and it is never
                        injected as HTML. */}
                    {result.snippet ? (
                      <p className="search-result-snippet">{result.snippet}</p>
                    ) : null}
                    <p className="form-note search-result-meta">
                      {result.updatedAt
                        ? `Updated ${formatDateTime(result.updatedAt)}`
                        : "Updated date not recorded"}
                    </p>
                  </li>
                );
              })}
            </ul>
            {pages > 1 ? (
              <Pagination
                page={page}
                pages={pages}
                onPageChange={(next) => {
                  setPage(next);
                  void runSearch(query, appliedFilters, next);
                }}
                disabled={loading}
              />
            ) : null}
          </>
        )}
      </div>
    </SearchWorkspace>
  );
}
