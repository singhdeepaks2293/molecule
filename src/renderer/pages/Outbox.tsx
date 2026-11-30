import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
} from "../components/primitives";
import {
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import type {
  ApiError,
  OutboxEvent,
  OutboxStatus,
} from "../../shared/ipc";
import { PERM_INCIDENT_READ, PERM_INCIDENT_WRITE, formatDateTime } from "../lib/itsm";

const EVENT_STATUSES = ["pending", "dispatched", "failed", "dead_letter"] as const;

export function OutboxPage() {
  const { notify } = useToast();
  const [status, setStatus] = useState<OutboxStatus | null>(null);
  const [events, setEvents] = useState<OutboxEvent[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [filter, setFilter] = useState<string>("pending");
  const [dispatching, setDispatching] = useState(false);

  const canRead = isDesignPreview || hasPermission(PERM_INCIDENT_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_INCIDENT_WRITE);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, eventsRes] = await Promise.all([
      api.getOutboxStatus(),
      api.listOutboxEvents(
        filter === "" ? undefined : (filter as OutboxEvent["status"]),
      ),
    ]);
    if (!statusRes.ok) {
      setError(statusRes.error);
      setLoading(false);
      return;
    }
    setStatus(statusRes.data);
    if (!eventsRes.ok) setError(eventsRes.error);
    else setEvents(eventsRes.data);
    setLoading(false);
  }, [filter]);

  useEffect(() => {
    void load();
  }, [load]);

  const dispatch = async () => {
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      return;
    }
    setDispatching(true);
    const res = await getApi().dispatchOutbox(100);
    setDispatching(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify(
      "success",
      `Dispatched ${res.data.dispatchedCount} event(s); ${res.data.remainingPending} still pending. ${res.data.note}`,
    );
    await load();
  };

  const columns: Column<OutboxEvent>[] = [
    {
      key: "eventId",
      header: "Event ID",
      render: (r) => <span className="mono">{r.event_id.slice(0, 13)}…</span>,
    },
    {
      key: "eventType",
      header: "Event type",
      sortable: true,
      sortValue: (r) => r.event_type,
      render: (r) => <span className="mono">{r.event_type}</span>,
    },
    {
      key: "occurred",
      header: "Occurred",
      sortable: true,
      sortValue: (r) => r.occurred_at,
      render: (r) => formatDateTime(r.occurred_at),
    },
    {
      key: "entity",
      header: "Entity",
      render: (r) => (
        <span className="mono">
          {r.entity.type} {r.entity.aggregate_id}
        </span>
      ),
    },
    {
      key: "status",
      header: "Status",
      sortable: true,
      sortValue: (r) => r.status,
      render: (r) => (
        <Badge
          tone={
            r.status === "dispatched"
              ? "ok"
              : r.status === "pending"
                ? "warning"
                : r.status === "failed"
                  ? "danger"
                  : "muted"
          }
        >
          {r.status}
        </Badge>
      ),
    },
    {
      key: "attempts",
      header: "Attempts",
      sortable: true,
      sortValue: (r) => r.attempts,
      render: (r) => String(r.attempts),
    },
    {
      key: "dispatchedAt",
      header: "Dispatched",
      sortable: true,
      sortValue: (r) => r.dispatched_at ?? "",
      hideable: true,
      render: (r) => formatDateTime(r.dispatched_at ?? null),
    },
  ];

  return (
    <div>
      <PageHeader
        title="Event Outbox"
        description="The transactional outbox for ITSM events. Every incident mutation writes its event in the same transaction as the record and the audit row."
        actions={
          <Button
            variant="primary"
            disabled={!canWrite || dispatching}
            title={
              canWrite
                ? "Mark pending events dispatched to local consumers."
                : "Requires the itsm.incident:write permission."
            }
            loading={dispatching}
            onClick={() => void dispatch()}
          >
            {dispatching ? "Dispatching…" : "Dispatch pending"}
          </Button>
        }
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <p className="form-note">
        No Kafka transport exists in Step 2. Dispatch marks pending events
        as dispatched to local consumers — none are registered yet — and
        outbox rows are never deleted, so future consumers can replay
        them. Event payloads carry ids, states, codes and reasons only,
        never free-text bodies or secrets.
      </p>
      {!canRead && !isDesignPreview ? (
        <ErrorState
          title="You don't have permission to view the outbox"
          description="Your account does not have the itsm.incident:read permission."
          details="Missing permission: itsm.incident:read"
        />
      ) : loading ? (
        <>
          <LoadingState label="Loading outbox…" />
          <Skeleton lines={4} label="Loading outbox" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view the outbox"
              : "Could not load outbox"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account does not have the itsm.incident:read permission."
              : "The outbox could not be loaded."
          }
          details={error.message}
          onRetry={() => void load()}
        />
      ) : status ? (
        <>
          <div className="card-grid">
            <Card title="Pending">
              <p style={{ fontSize: 28, margin: "4px 0" }}>{status.pending}</p>
              <p className="form-note" style={{ marginBottom: 0 }}>
                {status.oldestPending
                  ? `Oldest pending: ${status.oldestPending.eventType} at ${formatDateTime(status.oldestPending.occurredAt)}${status.oldestPendingAgeSeconds != null ? ` (${status.oldestPendingAgeSeconds}s old)` : ""}.`
                  : "No pending events."}
              </p>
            </Card>
            <Card title="Dispatched">
              <p style={{ fontSize: 28, margin: "4px 0" }}>{status.dispatched}</p>
              <p className="form-note" style={{ marginBottom: 0 }}>
                Marked dispatched by the local dispatcher.
              </p>
            </Card>
            <Card title="Failed">
              <p style={{ fontSize: 28, margin: "4px 0" }}>{status.failed}</p>
              <p className="form-note" style={{ marginBottom: 0 }}>
                Nothing can fail delivery in Step 2 — there are no consumers
                yet.
              </p>
            </Card>
            <Card title="Dead letter">
              <p style={{ fontSize: 28, margin: "4px 0" }}>{status.deadLetter}</p>
              <p className="form-note" style={{ marginBottom: 0 }}>
                No dead-letter producer exists in Step 2; the count exists
                for later steps.
              </p>
            </Card>
          </div>
          <div style={{ marginTop: 20 }}>
            <label className="filter-select" htmlFor="outbox-filter">
              <span className="filter-select-label">Status</span>
              <select
                id="outbox-filter"
                className="field-input"
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
              >
                <option value="">All</option>
                {EVENT_STATUSES.map((s) => (
                  <option key={s} value={s}>
                    {s}
                  </option>
                ))}
              </select>
            </label>
            <DataTable<OutboxEvent>
              columns={columns}
              rows={events}
              rowKey={(r) => r.event_id}
              searchPlaceholder="Search events"
              searchText={(r) => `${r.event_type} ${r.entity.type} ${r.entity.aggregate_id}`}
              emptyTitle="No events"
              emptyDescription={
                filter
                  ? `No ${filter} events in the outbox.`
                  : "No events in the outbox yet. Events appear here when incidents are created or changed."
              }
            />
          </div>
        </>
      ) : null}
    </div>
  );
}
