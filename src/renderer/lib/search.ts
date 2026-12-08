/**
 * ITSM Step 6 — global search renderer helpers (presentation only).
 *
 * CONTRACT STATUS — READ BEFORE EDITING: Track A (Rust engine) owns
 * the Step 6 IPC contract. RECONCILED 2026-12-01 against Track A's
 * landed-but-uncommitted `rust/src/search.rs` (1941 lines) + migration
 * v8: the indexer, redaction, FTS5 provider, document builders and
 * `search:admin` exist; the JSON-RPC handlers (`search.query` /
 * `search.status` / `search.reindex` / `search.reconcile` /
 * `search.mappings.list`) are NOT yet wired — no `mod search` in
 * main.rs, no dispatch entries — so the wire field names are still
 * the brief contract, NOT yet verified against a live handler.
 * Reconciled from search.rs (engine is the authority):
 * - 11 record types, NOT 10: `role` is indexed too (RECORD_TYPES,
 *   build_role, v1 mapping seed).
 * - No `search:read` permission (header doc + read_permission /
 *   can_read): per-class `:read`, with any-of gates for user /
 *   device / role. The UI never gates the search box on one.
 * - `search:admin` gates reindex / reconcile / mapping updates.
 * - Elasticsearch health is `{state: "not-configured", note}` with
 *   the Step 11 note.
 * - `search.query` does a bounded synchronous catch-up (cap 200)
 *   and returns remaining lag; snippets come from the re-fetched
 *   record's permitted fields only, escaped, max 200 chars;
 *   candidates failing re-fetch/revalidation are dropped silently.
 * Every normalizer below accepts BOTH snake_case and camelCase wire
 * shapes (plus the engine's `molecule_id` / `source_id` / `status`
 * field names) and produces one canonical camelCase view, so a Track
 * A naming choice cannot break the pages. Unknown extra fields are
 * ignored (never rendered as prose, never logged). If the landed
 * engine differs in names/shapes, adapt THIS file and the pages to
 * the ENGINE — never the other way round.
 *
 * Bridge mapping (preload camelCase names, following the existing
 * convention — e.g. `events.list` -> `listEvents`):
 *   search.query          -> searchQuery
 *   search.status         -> getSearchStatus
 *   search.reindex        -> reindexSearch
 *   search.reconcile      -> reconcileSearch
 *   search.mappings.list  -> listSearchMappings
 *
 * Permissions (docs/itsm/MOLECULE_ITSM_PERMISSION_MATRIX.md §3.10):
 * search is permission-aware per record class — the `:read`
 * permission of each class searched governs what the engine returns.
 * There is NO `search:read` permission; the UI never gates the search
 * box on one and never filters results client-side. Rebuild /
 * reconcile / mappings management require `search:admin`.
 *
 * Privacy: a query string is sent to the engine only. It is never
 * stored (no search history is built in this step), never logged,
 * and never sent anywhere else.
 */

import type {
  EsConfig,
  EsRebuildResult,
  EsReconcileResult,
  SearchElasticsearchState,
  SearchMapping,
  SearchQueryResponse,
  SearchReconcileResult,
  SearchRecordType,
  SearchReindexResult,
  SearchResult,
  SearchStatus,
} from "../../shared/ipc";
import type { IconName } from "../components/icons";

export const PERM_SEARCH_ADMIN = "search:admin";

/** All record types the global search can return, in display order
 *  (11 — the engine indexes `role` too; see search.rs RECORD_TYPES). */
export const SEARCH_RECORD_TYPES: SearchRecordType[] = [
  "incident",
  "change",
  "problem",
  "request",
  "cmdb",
  "knowledge",
  "audit",
  "user",
  "device",
  "secret",
  "role",
];

export function searchRecordTypeLabel(recordType: string): string {
  switch (recordType) {
    case "incident":
      return "Incident";
    case "change":
      return "Change";
    case "problem":
      return "Problem";
    case "request":
      return "Request";
    case "cmdb":
      return "CMDB record";
    case "knowledge":
      return "Knowledge article";
    case "audit":
      return "Audit record";
    case "user":
      return "User";
    case "device":
      return "Device client";
    case "secret":
      return "Secret reference";
    case "role":
      return "Role";
    default:
      return recordType;
  }
}

/** Drawn icon for a search record type (the Blueprint icon system —
 *  one consistent stroke and weight; never a unicode glyph). */
export function searchRecordTypeIcon(recordType: string): IconName {
  switch (recordType) {
    case "incident":
      return "flag";
    case "change":
      return "swap";
    case "problem":
      return "alert";
    case "request":
      return "mail";
    case "cmdb":
      return "database";
    case "knowledge":
      return "book";
    case "audit":
      return "list";
    case "user":
      return "user";
    case "device":
      return "server";
    case "secret":
      return "key";
    case "role":
      return "shield";
    default:
      return "doc";
  }
}

/**
 * Hash route to the record's detail page, or the owning list page
 * for types with no detail page (audit, user, device, secret).
 * Returns null only when the record type is unknown — the result is
 * then shown without a link rather than linked somewhere wrong.
 * The engine is the authority on whether the caller may read the
 * record; the link never bypasses that (a denied detail page shows
 * its own permission-denied state).
 */
export function detailPathForResult(result: SearchResult): string | null {
  const id = result.number || result.recordId;
  switch (result.recordType) {
    case "incident":
      return `/app/incidents/${encodeURIComponent(id)}`;
    case "change":
      return `/app/changes/${encodeURIComponent(id)}`;
    case "problem":
      return `/app/problems/${encodeURIComponent(id)}`;
    case "request":
      return `/app/requests/${encodeURIComponent(id)}`;
    case "cmdb":
      return `/app/cmdb/${encodeURIComponent(id)}`;
    case "knowledge":
      return `/app/knowledge/${encodeURIComponent(id)}`;
    case "audit":
      return "/app/audit";
    case "user":
      return "/app/users";
    case "device":
      return "/app/clients";
    case "secret":
      return "/app/secrets";
    case "role":
      // No per-role detail page exists; the Roles list is the target.
      return "/app/roles";
    default:
      return null;
  }
}

/* ------------------------------------------------------------------ */
/* Wire-shape tolerance                                                */
/* ------------------------------------------------------------------ */

function asRecord(value: unknown): Record<string, unknown> | null {
  if (value && typeof value === "object" && !Array.isArray(value)) {
    return value as Record<string, unknown>;
  }
  return null;
}

function pick<T>(row: Record<string, unknown>, camel: string, snake: string): T | undefined {
  const value = row[camel] !== undefined ? row[camel] : row[snake];
  return value as T | undefined;
}

function asString(value: unknown): string | null {
  return typeof value === "string" ? value : null;
}

function asNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function asStringArray(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  return value.filter((v): v is string => typeof v === "string");
}

function isRecordType(value: string): value is SearchRecordType {
  return (SEARCH_RECORD_TYPES as string[]).includes(value);
}

export function normalizeSearchResult(raw: unknown): SearchResult | null {
  const row = asRecord(raw);
  if (!row) return null;
  const recordType = asString(pick(row, "recordType", "record_type"));
  // The engine's document key is `molecule_id` (the stable key, e.g.
  // INC-000001 / username) with `source_id` the internal id — accept
  // either as the record id if the handler returns those names.
  const recordId =
    asString(pick(row, "recordId", "record_id")) ??
    asString(row.molecule_id) ??
    asString(row.source_id);
  if (!recordType || !recordId) return null;
  return {
    recordType: isRecordType(recordType) ? recordType : (recordType as SearchRecordType),
    recordId,
    number: asString(pick(row, "number", "number")),
    title: asString(pick(row, "title", "title")) ?? recordId,
    // Rendered as plain text by React (never innerHTML) — see Search.tsx.
    snippet: asString(pick(row, "snippet", "snippet")) ?? "",
    // The engine document field is `status`; the brief calls it `state`.
    state: asString(pick(row, "state", "state")) ?? asString(row.status),
    rank: asNumber(pick(row, "rank", "rank")) ?? 0,
    updatedAt: asString(pick(row, "updatedAt", "updated_at")),
  };
}

export function normalizeSearchResponse(raw: unknown): SearchQueryResponse | null {
  const row = asRecord(raw);
  if (!row) return null;
  const resultsRaw = row.results;
  if (!Array.isArray(resultsRaw)) return null;
  const results = resultsRaw
    .map(normalizeSearchResult)
    .filter((r): r is SearchResult => r !== null);
  const providerRaw = asString(pick(row, "provider", "provider"));
  return {
    results,
    total: asNumber(pick(row, "total", "total")) ?? results.length,
    lag: asNumber(pick(row, "lag", "lag")) ?? 0,
    provider: providerRaw === "elasticsearch" ? "elasticsearch" : "fts5",
    degraded: pick(row, "degraded", "degraded") === true,
    degradationNotice:
      asString(pick(row, "degradationNotice", "degradation_notice")) ?? null,
  };
}

export function normalizeSearchElasticsearch(raw: unknown): SearchElasticsearchState {
  const es = asRecord(raw);
  const countsRaw = asRecord(es?.counts);
  let counts: Record<string, number> | null = null;
  if (countsRaw) {
    counts = {};
    for (const [key, value] of Object.entries(countsRaw)) {
      const n = asNumber(value);
      if (n !== null) counts[key] = n;
    }
  }
  const modelRaw = asString(es?.model);
  return {
    state: asString(es?.state) ?? "unknown",
    note: asString(es?.note) ?? "",
    model: modelRaw === "a" || modelRaw === "b" ? modelRaw : null,
    baseUrl: asString(es?.baseUrl) ?? asString(es?.base_url) ?? null,
    indexName: asString(es?.indexName) ?? asString(es?.index_name) ?? "molecule_itsm_v1",
    apiKeyConfigured: es?.apiKeyConfigured === true || es?.api_key_configured === true,
    lastIndexedEventId:
      asString(es?.lastIndexedEventId) ?? asString(es?.last_indexed_event_id) ?? null,
    pendingDocuments: asNumber(es?.pendingDocuments) ?? asNumber(es?.pending_documents) ?? 0,
    lastError: asString(es?.lastError) ?? asString(es?.last_error) ?? null,
    lastProbeAt: asString(es?.lastProbeAt) ?? asString(es?.last_probe_at) ?? null,
    consecutiveFailures: asNumber(es?.consecutiveFailures) ?? asNumber(es?.consecutive_failures) ?? 0,
    counts,
    schemaVersion: asNumber(es?.schemaVersion) ?? asNumber(es?.schema_version) ?? 1,
    pinnedVersion: asString(es?.pinnedVersion) ?? asString(es?.pinned_version) ?? "9.5.7",
    bundlingGate: asString(es?.bundlingGate) ?? asString(es?.bundling_gate) ?? "",
    clusterVersion: asString(es?.clusterVersion) ?? asString(es?.cluster_version) ?? null,
    clusterHealth: es?.clusterHealth ?? es?.cluster_health ?? undefined,
  };
}

export function normalizeSearchStatus(raw: unknown): SearchStatus | null {
  const row = asRecord(raw);
  if (!row) return null;
  const countsRaw = asRecord(pick(row, "counts", "counts")) ?? {};
  const counts = {} as Record<SearchRecordType, number | null>;
  for (const type of SEARCH_RECORD_TYPES) {
    counts[type] = asNumber(countsRaw[type]);
  }
  const esRaw = asRecord(pick(row, "elasticsearch", "elasticsearch"));
  const mappingsRaw = asRecord(pick(row, "mappingVersions", "mapping_versions")) ?? {};
  const mappingVersions: Record<string, number | null> = {};
  for (const [key, value] of Object.entries(mappingsRaw)) {
    mappingVersions[key] = asNumber(value);
  }
  const providerRaw = asString(pick(row, "provider", "provider"));
  return {
    provider: providerRaw === "elasticsearch" ? "elasticsearch" : "fts5",
    elasticsearch: normalizeSearchElasticsearch(esRaw),
    counts,
    lastIndexedEventId: asString(pick(row, "lastIndexedEventId", "last_indexed_event_id")),
    pendingEvents: asNumber(pick(row, "pendingEvents", "pending_events")) ?? 0,
    lag: asNumber(pick(row, "lag", "lag")) ?? 0,
    integrity: asString(pick(row, "integrity", "integrity")) ?? "unknown",
    schemaVersion: asNumber(pick(row, "schemaVersion", "schema_version")),
    mappingVersions,
    degraded: pick(row, "degraded", "degraded") === true,
    degradationNotice:
      asString(pick(row, "degradationNotice", "degradation_notice")) ?? null,
  };
}

export function normalizeSearchMapping(raw: unknown): SearchMapping | null {
  const row = asRecord(raw);
  if (!row) return null;
  const recordType = asString(pick(row, "recordType", "record_type"));
  if (!recordType) return null;
  return {
    recordType,
    mappingVersion: asNumber(pick(row, "mappingVersion", "mapping_version")),
    textFields: asStringArray(pick(row, "textFields", "text_fields")),
    filterFields: asStringArray(pick(row, "filterFields", "filter_fields")),
    neverIndexed: asStringArray(pick(row, "neverIndexed", "never_indexed")),
  };
}

export function normalizeSearchReindex(raw: unknown): SearchReindexResult | null {
  const row = asRecord(raw);
  if (!row) return null;
  const esRaw = asRecord(pick(row, "elasticsearch", "elasticsearch"));
  let elasticsearch: SearchReindexResult["elasticsearch"] = null;
  if (esRaw) {
    elasticsearch = {
      status: asString(esRaw.status),
      note: asString(esRaw.note),
      recordType: asString(pick(esRaw, "recordType", "record_type")),
      indexed: asNumber(pick(esRaw, "indexed", "indexed")),
      skipped: asNumber(pick(esRaw, "skipped", "skipped")),
      total: asNumber(pick(esRaw, "total", "total")),
      durationMs: asNumber(pick(esRaw, "durationMs", "duration_ms")),
      drift: asNumber(pick(esRaw, "drift", "drift")),
    };
  }
  return {
    recordType: asString(pick(row, "recordType", "record_type")),
    indexed: asNumber(pick(row, "indexed", "indexed")),
    durationMs: asNumber(pick(row, "durationMs", "duration_ms")),
    total: asNumber(pick(row, "total", "total")),
    skipped: asNumber(pick(row, "skipped", "skipped")),
    drift: asNumber(pick(row, "drift", "drift")),
    remaining: asNumber(pick(row, "remaining", "remaining")),
    status: asString(pick(row, "status", "status")),
    elasticsearch,
  };
}

/** Normalizer for the ES config shape (`search.elasticsearch.*`). */
export function normalizeEsConfig(raw: unknown): EsConfig | null {
  const row = asRecord(raw);
  if (!row) return null;
  const modelRaw = asString(pick(row, "model", "model"));
  return {
    enabled: row.enabled === true,
    model: modelRaw === "a" ? "a" : "b",
    baseUrl: asString(pick(row, "baseUrl", "base_url")) ?? "",
    apiKeySecretId: asString(pick(row, "apiKeySecretId", "api_key_secret_id")),
    indexName: asString(pick(row, "indexName", "index_name")) ?? "molecule_itsm_v1",
    clusterVersion: asString(pick(row, "clusterVersion", "cluster_version")),
    apiKeyConfigured: row.apiKeyConfigured === true || row.api_key_configured === true,
    state: asString(pick(row, "state", "state")),
    note: asString(pick(row, "note", "note")),
    lastError: asString(pick(row, "lastError", "last_error")),
    lastProbeAt: asString(pick(row, "lastProbeAt", "last_probe_at")),
    pendingDocuments: asNumber(pick(row, "pendingDocuments", "pending_documents")),
    pinnedVersion: asString(pick(row, "pinnedVersion", "pinned_version")),
    openSearchAlternativeVersion: asString(
      pick(row, "openSearchAlternativeVersion", "open_search_alternative_version"),
    ),
  };
}

/** Normalizer for `search.elasticsearch.rebuild` results. */
export function normalizeEsRebuild(raw: unknown): EsRebuildResult | null {
  const row = asRecord(raw);
  if (!row) return null;
  return {
    recordType: asString(pick(row, "recordType", "record_type")),
    indexed: asNumber(pick(row, "indexed", "indexed")) ?? 0,
    skipped: asNumber(pick(row, "skipped", "skipped")) ?? 0,
    total: asNumber(pick(row, "total", "total")) ?? 0,
    durationMs: asNumber(pick(row, "durationMs", "duration_ms")) ?? 0,
    status: asString(pick(row, "status", "status")) ?? "",
    drift: asNumber(pick(row, "drift", "drift")) ?? 0,
  };
}

/** Normalizer for `search.elasticsearch.reconcile` results. */
export function normalizeEsReconcile(raw: unknown): EsReconcileResult | null {
  const row = asRecord(raw);
  if (!row) return null;
  return {
    checked: asNumber(pick(row, "checked", "checked")) ?? 0,
    missing: asNumber(pick(row, "missing", "missing")) ?? 0,
    stale: asNumber(pick(row, "stale", "stale")) ?? 0,
    removed: asNumber(pick(row, "removed", "removed")) ?? 0,
    drift: asNumber(pick(row, "drift", "drift")) ?? 0,
  };
}

export function normalizeSearchReconcile(raw: unknown): SearchReconcileResult | null {
  const row = asRecord(raw);
  if (!row) return null;
  return {
    checked: asNumber(pick(row, "checked", "checked")) ?? 0,
    missing: asNumber(pick(row, "missing", "missing")) ?? 0,
    stale: asNumber(pick(row, "stale", "stale")) ?? 0,
    removed: asNumber(pick(row, "removed", "removed")) ?? 0,
    drift: asNumber(pick(row, "drift", "drift")) ?? 0,
  };
}

/**
 * Extract a `scope:action` permission token (e.g. `search:admin`)
 * from an engine error message, when the engine names one. Returns
 * null when the message names no permission — callers then fall back
 * to describing the missing access without inventing a name.
 */
export function permissionFromErrorMessage(message: string): string | null {
  const match = /[a-z][a-z0-9_-]*:[a-z][a-z0-9_:-]*/i.exec(message);
  return match ? match[0] : null;
}

/** Filters the results page sends to the engine (all optional). */
export interface SearchFilters {
  recordTypes: SearchRecordType[];
  state: string;
  assignee: string;
  owner: string;
  category: string;
  dateFrom: string;
  dateTo: string;
}

export const EMPTY_SEARCH_FILTERS: SearchFilters = {
  recordTypes: [],
  state: "",
  assignee: "",
  owner: "",
  category: "",
  dateFrom: "",
  dateTo: "",
};

export function hasActiveFilters(filters: SearchFilters): boolean {
  return (
    filters.recordTypes.length > 0 ||
    filters.state.trim() !== "" ||
    filters.assignee.trim() !== "" ||
    filters.owner.trim() !== "" ||
    filters.category.trim() !== "" ||
    filters.dateFrom.trim() !== "" ||
    filters.dateTo.trim() !== ""
  );
}
