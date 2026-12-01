import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  TextField,
} from "../components/primitives";
import {
  Dialog,
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import { DataTable, Pagination, type Column } from "../components/Table";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import type { ApiError } from "../../shared/ipc";
import {
  EVENT_MODULES,
  PERM_EVENTS_READ,
  eventModuleLabel,
  moduleOfEventType,
  prettyJson,
  type EventListFilters,
  type EventSchemaEntry,
  type Step5Event,
} from "../lib/step5";
import { formatDateTime } from "../lib/itsm";

const PAGE_SIZE = 25;

/** datetime-local value ("2026-12-01T07:30") -> ISO instant, or
 *  undefined when blank/invalid. */
function toIso(value: string): string | undefined {
  if (!value.trim()) return undefined;
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? undefined : date.toISOString();
}

function jsonBlock(value: unknown) {
  return (
    <pre
      className="mono"
      style={{
        background: "var(--hatch-widget-surface-muted, var(--color-surface-muted, #f0f2f5))",
        border: "1px solid var(--hatch-widget-border, var(--color-border, #ccc))",
        borderRadius: 6,
        padding: 12,
        maxHeight: 420,
        overflow: "auto",
        fontSize: 12,
        lineHeight: 1.5,
        whiteSpace: "pre-wrap",
        wordBreak: "break-word",
        margin: "8px 0 0",
      }}
    >
      {prettyJson(value)}
    </pre>
  );
}

export function EventsPage() {
  const { notify } = useToast();
  const [events, setEvents] = useState<Step5Event[]>([]);
  const [total, setTotal] = useState(0);
  const [totalKnown, setTotalKnown] = useState(true);
  const [page, setPage] = useState(0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [schemas, setSchemas] = useState<EventSchemaEntry[]>([]);
  const [schemaNote, setSchemaNote] = useState<string | null>(null);
  const [detail, setDetail] = useState<Step5Event | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);

  // Draft filter inputs; applied only when the user clicks Apply, so
  // typing does not fire a request per keystroke.
  const [draftModule, setDraftModule] = useState("");
  const [draftType, setDraftType] = useState("");
  const [draftAggregate, setDraftAggregate] = useState("");
  const [draftActor, setDraftActor] = useState("");
  const [draftFrom, setDraftFrom] = useState("");
  const [draftTo, setDraftTo] = useState("");
  const [applied, setApplied] = useState<EventListFilters>({});

  const canRead = isDesignPreview || hasPermission(PERM_EVENTS_READ);

  const load = useCallback(
    async (filters: EventListFilters, pageIndex: number) => {
      setLoading(true);
      setError(null);
      const api = getApi();
      const [listRes, schemaRes] = await Promise.all([
        api.listEvents({
          ...filters,
          limit: PAGE_SIZE,
          offset: pageIndex * PAGE_SIZE,
        }),
        api.listEventSchemas(),
      ]);
      if (!listRes.ok) {
        setError(listRes.error);
        setLoading(false);
        return;
      }
      setEvents(listRes.data.events);
      setTotal(listRes.data.total);
      setTotalKnown(listRes.data.totalKnown);
      if (!schemaRes.ok) {
        setSchemaNote(
          "The event-type list could not be loaded — type an event type to filter.",
        );
        setSchemas([]);
      } else {
        setSchemaNote(null);
        setSchemas(schemaRes.data);
      }
      setLoading(false);
    },
    [],
  );

  useEffect(() => {
    if (!canRead) return;
    void load(applied, page);
  }, [canRead, applied, page, load]);

  const applyFilters = () => {
    const filters: EventListFilters = {};
    if (draftModule) filters.module = draftModule;
    if (draftType.trim()) filters.eventType = draftType.trim();
    if (draftAggregate.trim()) filters.aggregateId = draftAggregate.trim();
    if (draftActor.trim()) filters.actorId = draftActor.trim();
    const from = toIso(draftFrom);
    const to = toIso(draftTo);
    if (from) filters.from = from;
    if (to) filters.to = to;
    setPage(0);
    setApplied(filters);
  };

  const clearFilters = () => {
    setDraftModule("");
    setDraftType("");
    setDraftAggregate("");
    setDraftActor("");
    setDraftFrom("");
    setDraftTo("");
    setPage(0);
    setApplied({});
  };

  const openDetail = async (row: Step5Event) => {
    setDetailLoading(true);
    const res = await getApi().getEvent(row.eventId);
    setDetailLoading(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    setDetail(res.data);
  };

  const pages = totalKnown
    ? Math.max(1, Math.ceil(total / PAGE_SIZE))
    : page + 1;
  // Without a total the engine cannot say how many pages exist; a
  // full page means there may be more.
  const mayHaveMore = !totalKnown && events.length === PAGE_SIZE;

  const columns: Column<Step5Event>[] = [
    {
      key: "occurred",
      header: "Occurred",
      sortable: true,
      sortValue: (r) => r.occurredAt,
      render: (r) => formatDateTime(r.occurredAt || null),
    },
    {
      key: "eventType",
      header: "Event type",
      sortable: true,
      sortValue: (r) => r.eventType,
      render: (r) => (
        <span>
          <span className="mono">{r.eventType}</span>
          {r.eventVersion !== null ? (
            <>
              {" "}
              <Badge tone="muted">v{r.eventVersion}</Badge>
            </>
          ) : null}
        </span>
      ),
    },
    {
      key: "aggregate",
      header: "Aggregate",
      render: (r) => (
        <span className="mono">
          {r.entityType ? `${r.entityType} ` : ""}
          {r.aggregateId || r.entityId || "—"}
        </span>
      ),
    },
    {
      key: "actor",
      header: "Actor",
      render: (r) => (
        <span className="mono">
          {r.actorId || "—"}
          {r.actorType ? ` (${r.actorType})` : ""}
        </span>
      ),
    },
    {
      key: "correlation",
      header: "Correlation",
      hideable: true,
      render: (r) => (
        <span className="mono">
          {r.correlationId ? `${r.correlationId.slice(0, 13)}…` : "—"}
        </span>
      ),
    },
    {
      key: "module",
      header: "Module",
      hideable: true,
      render: (r) => {
        const module = moduleOfEventType(r.eventType);
        return module ? eventModuleLabel(module) : "—";
      },
    },
    {
      key: "detail",
      header: "",
      render: (r) => (
        <Button
          variant="ghost"
          disabled={detailLoading}
          onClick={() => void openDetail(r)}
        >
          Details
        </Button>
      ),
    },
  ];

  return (
    <div>
      <PageHeader
        title="Event Stream"
        description="Every event the engine has recorded, newest first. Events carry ids, states and codes only — never free-text bodies or secrets."
        actions={
          <Button
            disabled={!canRead || loading}
            onClick={() => void load(applied, page)}
          >
            Refresh
          </Button>
        }
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      {!canRead && !isDesignPreview ? (
        <ErrorState
          title="You don't have permission to view the event stream"
          description="Your account does not have the events:read permission."
          details="Missing permission: events:read"
        />
      ) : loading ? (
        <>
          <LoadingState label="Loading events…" />
          <Skeleton lines={4} label="Loading events" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view the event stream"
              : "Could not load events"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account does not have the events:read permission."
              : "The event stream could not be loaded."
          }
          details={error.message}
          onRetry={() => void load(applied, page)}
        />
      ) : (
        <>
          <Card title="Filters">
            <div
              style={{
                display: "flex",
                flexWrap: "wrap",
                gap: 12,
                alignItems: "flex-end",
              }}
            >
              <label className="filter-select" htmlFor="events-module">
                <span className="filter-select-label">Module</span>
                <select
                  id="events-module"
                  className="field-input"
                  value={draftModule}
                  onChange={(e) => setDraftModule(e.target.value)}
                >
                  <option value="">All modules</option>
                  {EVENT_MODULES.map((m) => (
                    <option key={m} value={m}>
                      {eventModuleLabel(m)}
                    </option>
                  ))}
                </select>
              </label>
              <div style={{ minWidth: 260, flex: "1 1 260px" }}>
                <TextField
                  id="events-type"
                  label="Event type"
                  hint="Start typing — known types are suggested."
                  value={draftType}
                  onChange={(e) => setDraftType(e.target.value)}
                  list="events-type-list"
                  autoComplete="off"
                />
                <datalist id="events-type-list">
                  {schemas.map((s) => (
                    <option
                      key={`${s.eventType}@${s.version ?? ""}`}
                      value={s.eventType}
                    />
                  ))}
                </datalist>
              </div>
              <div style={{ minWidth: 200, flex: "1 1 200px" }}>
                <TextField
                  id="events-aggregate"
                  label="Aggregate ID"
                  value={draftAggregate}
                  onChange={(e) => setDraftAggregate(e.target.value)}
                  autoComplete="off"
                  hint="Internal aggregate ID (the UUID shown in the table) — not the record number such as INC-000001."
                />
              </div>
              <div style={{ minWidth: 200, flex: "1 1 200px" }}>
                <TextField
                  id="events-actor"
                  label="Actor"
                  value={draftActor}
                  onChange={(e) => setDraftActor(e.target.value)}
                  autoComplete="off"
                />
              </div>
              <div style={{ minWidth: 200, flex: "1 1 200px" }}>
                <TextField
                  id="events-from"
                  label="From"
                  type="datetime-local"
                  value={draftFrom}
                  onChange={(e) => setDraftFrom(e.target.value)}
                />
              </div>
              <div style={{ minWidth: 200, flex: "1 1 200px" }}>
                <TextField
                  id="events-to"
                  label="To"
                  type="datetime-local"
                  value={draftTo}
                  onChange={(e) => setDraftTo(e.target.value)}
                />
              </div>
              <Button variant="primary" onClick={applyFilters}>
                Apply filters
              </Button>
              <Button onClick={clearFilters}>Clear</Button>
            </div>
            {schemaNote ? <p className="form-note">{schemaNote}</p> : null}
            <p className="form-note" style={{ marginBottom: 0 }}>
              {totalKnown
                ? `${total} event${total === 1 ? "" : "s"} match the current filters.`
                : `Page ${page + 1} — ${events.length} event${events.length === 1 ? "" : "s"} on this page. The engine does not report a total match count, so later pages are reached with Next while a page comes back full.`}
            </p>
          </Card>
          <div style={{ marginTop: 20 }}>
            <DataTable<Step5Event>
              columns={columns}
              rows={events}
              rowKey={(r) => r.eventId}
              searchPlaceholder="Search this page"
              searchText={(r) =>
                `${r.eventType} ${r.aggregateId} ${r.entityId} ${r.actorId} ${r.correlationId ?? ""}`
              }
              pageSize={PAGE_SIZE}
              emptyTitle="No events match"
              emptyDescription={
                Object.keys(applied).length > 0
                  ? "No events match the current filters. Widen the time range or clear a filter."
                  : "No events have been recorded yet. Events appear here when records are created or changed."
              }
              resultCountLabel={(filtered, shown) =>
                totalKnown
                  ? `Page ${page + 1} of ${pages} — ${filtered} of ${shown} rows on this page, ${total} events match the filters`
                  : `Page ${page + 1} — ${filtered} of ${shown} rows on this page (no total from the engine)`
              }
            />
            {totalKnown ? (
              pages > 1 ? (
                <Pagination
                  page={page}
                  pages={pages}
                  onPageChange={(next) => setPage(next)}
                />
              ) : null
            ) : (
              <div className="pagination">
                <button
                  type="button"
                  disabled={page === 0}
                  onClick={() => setPage(page - 1)}
                  aria-label="Previous page"
                >
                  Previous
                </button>
                <span aria-live="polite">Page {page + 1}</span>
                <button
                  type="button"
                  disabled={!mayHaveMore}
                  onClick={() => setPage(page + 1)}
                  aria-label="Next page"
                >
                  Next
                </button>
              </div>
            )}
          </div>
        </>
      )}
      {detail ? (
        <Dialog
          title={`Event ${detail.eventType}`}
          size="large"
          onClose={() => setDetail(null)}
          actions={
            <Button onClick={() => setDetail(null)}>Close</Button>
          }
        >
          <dl className="kv-list">
            <dt>Event ID</dt>
            <dd className="mono">{detail.eventId}</dd>
            <dt>Event type</dt>
            <dd className="mono">
              {detail.eventType}
              {detail.eventVersion !== null ? ` (v${detail.eventVersion})` : ""}
            </dd>
            <dt>Schema</dt>
            <dd className="mono">{detail.schemaId ?? "Not recorded"}</dd>
            <dt>Occurred</dt>
            <dd>{formatDateTime(detail.occurredAt || null)}</dd>
            <dt>Producer</dt>
            <dd className="mono">{detail.producer || "—"}</dd>
            <dt>Source</dt>
            <dd className="mono">{detail.source || "—"}</dd>
            <dt>Workspace</dt>
            <dd className="mono">{detail.workspace || "—"}</dd>
            <dt>Aggregate</dt>
            <dd className="mono">
              {detail.entityType ? `${detail.entityType} ` : ""}
              {detail.aggregateId || "—"}
            </dd>
            <dt>Aggregate sequence</dt>
            <dd>
              {detail.aggregateSequence !== null
                ? String(detail.aggregateSequence)
                : "Not recorded"}
            </dd>
            <dt>Actor</dt>
            <dd className="mono">
              {detail.actorId || "—"}
              {detail.actorType ? ` (${detail.actorType})` : ""}
              {detail.actorRoles.length > 0
                ? ` — roles: ${detail.actorRoles.join(", ")}`
                : ""}
            </dd>
            <dt>Correlation ID</dt>
            <dd className="mono">{detail.correlationId ?? "—"}</dd>
            <dt>Causation ID</dt>
            <dd className="mono">{detail.causationId ?? "—"}</dd>
          </dl>
          <h3 style={{ marginTop: 16 }}>Envelope</h3>
          <p className="form-note">
            The full event envelope as the engine returned it. The payload
            carries ids, states and codes only.
          </p>
          {jsonBlock(detail.raw)}
        </Dialog>
      ) : null}
    </div>
  );
}
