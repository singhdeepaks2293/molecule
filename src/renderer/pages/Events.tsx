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
  type EventListFilters,
  type EventSchemaEntry,
  type Step5Event,
} from "../lib/step5";
import { formatDateTime } from "../lib/itsm";
import {
  EventsSecondary,
  EventsStaleBanner,
  EventsWorkspace,
  safeEventsError,
  useEventsLoad,
} from "./EventsWorkspace";

const PAGE_SIZE = 25;

/** datetime-local value ("2026-12-01T07:30") -> ISO instant, or
 *  undefined when blank/invalid. */
function toIso(value: string): string | undefined {
  if (!value.trim()) return undefined;
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? undefined : date.toISOString();
}

export function EventsPage() {
  const { notify } = useToast();
  const [events, setEvents] = useState<Step5Event[]>([]);
  const [total, setTotal] = useState(0);
  const [totalKnown, setTotalKnown] = useState(false);
  const [page, setPage] = useState(0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [schemas, setSchemas] = useState<EventSchemaEntry[]>([]);
  const [schemaNote, setSchemaNote] = useState<string | null>(null);
  const [detail, setDetail] = useState<Step5Event | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [hasLoaded, setHasLoaded] = useState(false);
  const loadGuard = useEventsLoad();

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
      const ticket = loadGuard.begin();
      setLoading(true);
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
        // Failed refresh keeps the last successful page labelled
        // stale; first-load failure is unavailable, never zero.
        if (!loadGuard.fail(ticket)) setError(listRes.error);
        setLoading(false);
        return;
      }
      if (!loadGuard.succeed(ticket)) return;
      setError(null);
      setHasLoaded(true);
      setEvents(listRes.data.events);
      setTotal(listRes.data.total);
      setTotalKnown(listRes.data.totalKnown);
      if (!schemaRes.ok) {
        setSchemaNote(
          "The event-type list could not be refreshed — suggestions may be stale or unavailable; type an event type to filter.",
        );
        // Keep last-good schemas; never blank them on failure.
      } else {
        setSchemaNote(null);
        setSchemas(schemaRes.data);
      }
      setLoading(false);
    },
    // loadGuard identity changes with staleSince; begin/fail/succeed
    // are stable via refs, so only the first guard is captured.
    // eslint-disable-next-line react-hooks/exhaustive-deps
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
      notify("error", safeEventsError(res.error));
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
        return module ? eventModuleLabel(module) : "Unknown module";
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
    <EventsWorkspace>
      <PageHeader drawingNo="MOL-EV-001"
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
      <EventsStaleBanner staleSince={loadGuard.staleSince} />
      {!hasLoaded && !loading && !error && canRead ? (
        <p className="form-note">Event total unknown until the first successful load.</p>
      ) : null}
      {!canRead && !isDesignPreview ? (
        <ErrorState
          title="You don't have permission to view the event stream"
          description="Your account does not have the events:read permission."
          details="Missing permission: events:read"
        />
      ) : loading && !hasLoaded ? (
        <>
          <LoadingState label="Loading events…" />
          <Skeleton lines={4} label="Loading events" />
        </>
      ) : error && !hasLoaded ? (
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
          details={safeEventsError(error)}
          onRetry={() => void load(applied, page)}
        />
      ) : (
        <>
          <EventsSecondary title="Filters — applied by the engine across the whole stream" defaultOpen>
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
                : `Page ${page + 1} — ${events.length} event${events.length === 1 ? "" : "s"} on this page. The engine does not report a total match count, so the total is unknown and later pages are reached with Next while a page comes back full.`}{" "}
              Search and sorting cover this loaded page only.
            </p>
          </Card>
          </EventsSecondary>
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
          <h3 style={{ marginTop: 16 }}>Payload fields</h3>
          <p className="form-note">
            Field names only — payload values and the raw envelope are
            not shown.{" "}
            {Object.keys(detail.payload).length > 0
              ? Object.keys(detail.payload).sort().join(", ")
              : "No payload fields recorded."}
          </p>
        </Dialog>
      ) : null}
    </EventsWorkspace>
  );
}
