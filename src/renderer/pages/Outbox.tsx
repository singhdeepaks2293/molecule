import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  TextField,
  Textarea,
} from "../components/primitives";
import {
  Dialog,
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
import { PERM_INCIDENT_WRITE, formatDateTime } from "../lib/itsm";
import {
  OutboxSecondary,
  OutboxStaleBanner,
  OutboxWorkspace,
  safeOutboxError,
  useOutboxLoad,
} from "./OutboxWorkspace";
import {
  PERM_EVENTS_MANAGE,
  PERM_EVENTS_READ,
  consumerDeliveriesFromStatus,
  formatAgeSeconds,
  kafkaStateLabel,
  type DlqEntry,
  type KafkaStatus,
} from "../lib/step5";

const EVENT_STATUSES = ["pending", "dispatched", "failed", "dead_letter"] as const;

/** Type-to-confirm dialog with a required reason, for DLQ actions.
 *  The audit consequence is stated before confirming. */
function ReasonConfirmDialog({
  open,
  title,
  actionLabel,
  confirmWord,
  auditNote,
  onConfirm,
  onCancel,
  loading,
}: {
  open: boolean;
  title: string;
  actionLabel: string;
  confirmWord: string;
  auditNote: string;
  onConfirm: (reason: string) => void;
  onCancel: () => void;
  loading: boolean;
}) {
  const [reason, setReason] = useState("");
  const [typed, setTyped] = useState("");
  useEffect(() => {
    if (open) {
      setReason("");
      setTyped("");
    }
  }, [open ]);
  if (!open) return null;
  const canConfirm =
    !loading && reason.trim().length > 0 && typed === confirmWord;
  return (
    <Dialog
      title={title}
      onClose={onCancel}
      actions={
        <>
          <Button onClick={onCancel} disabled={loading}>
            Cancel
          </Button>
          <Button
            variant="danger"
            disabled={!canConfirm}
            loading={loading}
            onClick={() => onConfirm(reason.trim())}
          >
            {actionLabel}
          </Button>
        </>
      }
    >
      <p>{auditNote}</p>
      <p className="form-note">
        This will be recorded in the audit log with your username, the
        event, and the reason below.
      </p>
      <Textarea
        id="dlq-reason"
        label="Reason (required)"
        hint="Recorded in the audit log."
        rows={3}
        value={reason}
        onChange={(e) => setReason(e.target.value)}
        required
      />
      <TextField
        id="dlq-confirm-word"
        label={`Type “${confirmWord}” to confirm`}
        hint="This must match exactly, including capitalisation."
        value={typed}
        onChange={(e) => setTyped(e.target.value)}
        autoComplete="off"
      />
    </Dialog>
  );
}

export function OutboxPage() {
  const { notify } = useToast();
  const [status, setStatus] = useState<OutboxStatus | null>(null);
  const [events, setEvents] = useState<OutboxEvent[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [filter, setFilter] = useState<string>("pending");
  const [dispatching, setDispatching] = useState(false);
  const [hasLoaded, setHasLoaded] = useState(false);
  const outboxLoad = useOutboxLoad();

  // Step 5: DLQ, replay, Kafka.
  const [dlqEntries, setDlqEntries] = useState<DlqEntry[]>([]);
  const [dlqTotal, setDlqTotal] = useState(0);
  const [dlqLoading, setDlqLoading] = useState(false);
  const [dlqError, setDlqError] = useState<ApiError | null>(null);
  const [dlqConsumer, setDlqConsumer] = useState("");
  const [dlqEventType, setDlqEventType] = useState("");
  const [dlqApplied, setDlqApplied] = useState<{
    consumer?: string;
    eventType?: string;
  }>({});
  const [dlqAction, setDlqAction] = useState<
    { kind: "retry" | "discard"; entry: DlqEntry } | null
  >(null);
  const [dlqActing, setDlqActing] = useState(false);
  const [kafka, setKafka] = useState<KafkaStatus | null>(null);
  const [kafkaError, setKafkaError] = useState<ApiError | null>(null);
  const [kafkaLoading, setKafkaLoading] = useState(false);
  const [replayAggregate, setReplayAggregate] = useState("");
  const [replayEventType, setReplayEventType] = useState("");
  const [replayFrom, setReplayFrom] = useState("");
  const [replayTo, setReplayTo] = useState("");
  const [replayReason, setReplayReason] = useState("");
  const [replaying, setReplaying] = useState(false);

  // Step 5: the engine now requires events:read for outbox status
  // and list (Track A, events.rs) — the Step 2 incident:read gate no
  // longer matches what the engine enforces. Dispatch still accepts
  // itsm.incident:write (or events:manage) at the engine.
  const canRead = isDesignPreview || hasPermission(PERM_EVENTS_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_INCIDENT_WRITE);
  const canReadEvents = isDesignPreview || hasPermission(PERM_EVENTS_READ);
  const canManageEvents = isDesignPreview || hasPermission(PERM_EVENTS_MANAGE);

  const load = useCallback(async () => {
    const ticket = outboxLoad.begin();
    setLoading(true);
    const api = getApi();
    const [statusRes, eventsRes] = await Promise.all([
      api.getOutboxStatus(),
      api.listOutboxEvents(
        filter === "" ? undefined : (filter as OutboxEvent["status"]),
      ),
    ]);
    if (!statusRes.ok || !eventsRes.ok) {
      const failure = !statusRes.ok ? statusRes.error : (!eventsRes.ok ? eventsRes.error : null);
      if (!outboxLoad.fail(ticket)) setError(failure);
      setLoading(false);
      return;
    }
    if (!outboxLoad.succeed(ticket)) return;
    setError(null);
    setStatus(statusRes.data);
    setEvents(eventsRes.data);
    setHasLoaded(true);
    setLoading(false);
  }, [filter, outboxLoad]);

  const loadDlq = useCallback(async (filters: {
    consumer?: string;
    eventType?: string;
  }) => {
    setDlqLoading(true);
    setDlqError(null);
    const res = await getApi().listDlqEntries({ ...filters, limit: 100 });
    if (!res.ok) {
      setDlqError(res.error);
      setDlqLoading(false);
      return;
    }
    setDlqEntries(res.data.entries);
    setDlqTotal(res.data.total);
    setDlqLoading(false);
  }, []);

  const loadKafka = useCallback(async () => {
    setKafkaLoading(true);
    setKafkaError(null);
    const res = await getApi().getKafkaStatus();
    if (!res.ok) {
      setKafkaError(res.error);
      setKafkaLoading(false);
      return;
    }
    setKafka(res.data);
    setKafkaLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    if (!canReadEvents) return;
    void loadDlq(dlqApplied);
    void loadKafka();
  }, [canReadEvents, dlqApplied, loadDlq, loadKafka]);

  const dispatch = async () => {
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      return;
    }
    setDispatching(true);
    const res = await getApi().dispatchOutbox(100);
    setDispatching(false);
    if (!res.ok) {
      notify("error", safeOutboxError(res.error));
      return;
    }
    const perConsumer = (
      res.data as unknown as { perConsumer?: Record<string, number> }
    ).perConsumer;
    const perConsumerNote = perConsumer
      ? ` Per consumer: ${Object.entries(perConsumer)
          .map(([consumer, count]) => `${consumer} ${count}`)
          .join(", ")}.`
      : res.data.consumers.length > 0
        ? ` Consumers: ${res.data.consumers.join(", ")}.`
        : "";
    notify(
      "success",
      `Dispatched ${res.data.dispatchedCount} event(s); ${res.data.remainingPending} still pending.${perConsumerNote} ${res.data.note}`,
    );
    await load();
  };

  const applyDlqFilters = () => {
    const filters: { consumer?: string; eventType?: string } = {};
    if (dlqConsumer.trim()) filters.consumer = dlqConsumer.trim();
    if (dlqEventType.trim()) filters.eventType = dlqEventType.trim();
    setDlqApplied(filters);
  };

  const runDlqAction = async (reason: string) => {
    if (!dlqAction) return;
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      setDlqAction(null);
      return;
    }
    setDlqActing(true);
    const api = getApi();
    const res =
      dlqAction.kind === "retry"
        ? await api.retryOutboxEvent(dlqAction.entry.eventId, reason)
        : await api.discardOutboxEvent(dlqAction.entry.eventId, reason);
    setDlqActing(false);
    if (!res.ok) {
      notify("error", safeOutboxError(res.error));
      return;
    }
    notify(
      "success",
      dlqAction.kind === "retry"
        ? `Event ${dlqAction.entry.eventId.slice(0, 13)}… queued for retry.`
        : `Event ${dlqAction.entry.eventId.slice(0, 13)}… discarded.`,
    );
    setDlqAction(null);
    await loadDlq(dlqApplied);
    await load();
  };

  const runReplay = async () => {
    if (!replayReason.trim()) {
      notify("error", "A reason is required for replay.");
      return;
    }
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      return;
    }
    setReplaying(true);
    const toIso = (value: string): string | undefined => {
      if (!value.trim()) return undefined;
      const date = new Date(value);
      return Number.isNaN(date.getTime()) ? undefined : date.toISOString();
    };
    const res = await getApi().replayOutbox({
      aggregateId: replayAggregate.trim() || undefined,
      eventType: replayEventType.trim() || undefined,
      from: toIso(replayFrom),
      to: toIso(replayTo),
      reason: replayReason.trim(),
      limit: 100,
    });
    setReplaying(false);
    if (!res.ok) {
      notify("error", safeOutboxError(res.error));
      return;
    }
    notify(
      "success",
      `Replayed ${res.data.replayedCount} event(s) to local consumers.`,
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
          {EVENT_STATUSES.includes(r.status as (typeof EVENT_STATUSES)[number])
            ? r.status
            : "Unknown status"}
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

  const dlqColumns: Column<DlqEntry>[] = [
    {
      key: "eventId",
      header: "Event ID",
      render: (r) => <span className="mono">{r.eventId.slice(0, 13)}…</span>,
    },
    {
      key: "eventType",
      header: "Event type",
      sortable: true,
      sortValue: (r) => r.eventType,
      render: (r) => <span className="mono">{r.eventType || "—"}</span>,
    },
    {
      key: "consumer",
      header: "Consumer",
      sortable: true,
      sortValue: (r) => r.consumer,
      render: (r) => <span className="mono">{r.consumer || "—"}</span>,
    },
    {
      key: "attempts",
      header: "Attempts",
      sortable: true,
      sortValue: (r) => r.attempts ?? 0,
      render: (r) => (r.attempts !== null ? String(r.attempts) : "—"),
    },
    {
      key: "firstFailed",
      header: "Dead-lettered",
      sortable: true,
      sortValue: (r) => r.firstFailedAt ?? "",
      render: (r) => formatDateTime(r.firstFailedAt),
    },
    {
      key: "lastError",
      header: "Last error",
      render: (r) => (
        <span>{r.lastError ? "Error recorded (not shown)" : "Not recorded"}</span>
      ),
    },
    {
      key: "actions",
      header: "",
      render: (r) => (
        <span style={{ display: "flex", gap: 8 }}>
          <Button
            disabled={!canManageEvents}
            title={
              canManageEvents
                ? "Retry delivery of this event."
                : "Requires the events:manage permission."
            }
            onClick={() => setDlqAction({ kind: "retry", entry: r })}
          >
            Retry
          </Button>
          <Button
            variant="danger"
            disabled={!canManageEvents}
            title={
              canManageEvents
                ? "Discard this event permanently."
                : "Requires the events:manage permission."
            }
            onClick={() => setDlqAction({ kind: "discard", entry: r })}
          >
            Discard
          </Button>
        </span>
      ),
    },
  ];

  const consumers = status ? consumerDeliveriesFromStatus(status) : null;

  return (
    <OutboxWorkspace>
      <PageHeader drawingNo="MOL-OB-001"
        title="Event Outbox"
        description="The transactional outbox for ITSM events. Every incident mutation writes its event in the same transaction as the record and the audit row."
        actions={
          <Button
            variant="primary"
            disabled={!canWrite || dispatching}
            title={
              canWrite
                ? "Mark pending events dispatched to local consumers."
                : "Requires the itsm.incident:write or events:manage permission."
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
        Dispatch marks pending events as dispatched to local consumers, and
        outbox rows are never deleted, so future consumers can replay them.
        Event payloads carry ids, states, codes and reasons only, never
        free-text bodies or secrets. Kafka delivery, when configured, is
        reported in the Kafka card below.
      </p>
      {!canRead && !isDesignPreview ? (
        <ErrorState
          title="You don't have permission to view the outbox"
          description="Your account does not have the events:read permission."
          details="Missing permission: events:read"
        />
      ) : loading && !hasLoaded ? (
        <>
          <LoadingState label="Loading outbox…" />
          <Skeleton lines={4} label="Loading outbox" />
        </>
      ) : error && !hasLoaded ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view the outbox"
              : "Could not load outbox"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account does not have the events:read permission."
              : "The outbox could not be loaded."
          }
          details={safeOutboxError(error)}
          onRetry={() => void load()}
        />
      ) : status ? (
        <>
          <OutboxStaleBanner staleSince={outboxLoad.staleSince} />
          <p className="form-note">
            {events.length} events loaded (latest 50 for the chosen
            status; search and sorting cover loaded rows only). Status
            counts are whole-outbox totals ({status.total} total).
            Event total unknown until the first successful load.
          </p>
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
                Events whose delivery failed. Retry or discard them from
                the dead-letter browser below.
              </p>
            </Card>
            <Card title="Dead letter">
              <p style={{ fontSize: 28, margin: "4px 0" }}>{status.deadLetter}</p>
              <p className="form-note" style={{ marginBottom: 0 }}>
                Events that exhausted retries and were dead-lettered.
              </p>
            </Card>
          </div>

          <OutboxSecondary title="Per-consumer delivery — pending only">
            <Card title="Per-consumer delivery">
              {consumers === null ? (
                <p className="form-note" style={{ marginBottom: 0 }}>
                  This engine build does not report per-consumer delivery
                  status. Counts above are the whole outbox; no per-consumer
                  lag is shown rather than invented.
                </p>
              ) : consumers.length === 0 ? (
                <p className="form-note" style={{ marginBottom: 0 }}>
                  All consumers are caught up — no deliveries are pending.
                  The engine reports pending counts per consumer only, so a
                  consumer with nothing pending does not appear here.
                </p>
              ) : (
                <dl className="kv-list">
                  {consumers.map((c) => (
                    <div key={c.consumer}>
                      <dt>{c.consumer}</dt>
                      <dd>
                        {c.pending !== null ? `${c.pending} pending` : "pending unknown"}
                        {c.lag !== null ? ` · lag ${c.lag}` : ""}
                        {c.oldestPendingAgeSeconds !== null
                          ? ` · oldest pending ${formatAgeSeconds(c.oldestPendingAgeSeconds)} old`
                          : ""}
                        {c.state ? ` · ${c.state}` : ""}
                      </dd>
                    </div>
                  ))}
                </dl>
              )}
              {consumers !== null && consumers.length > 0 ? (
                <p className="form-note" style={{ marginBottom: 0 }}>
                  Only consumers with pending deliveries are listed; a
                  consumer with nothing pending does not appear. The
                  engine reports pending counts per consumer only — no
                  per-consumer lag or oldest-pending age is available.
                </p>
              ) : null}
            </Card>
          </OutboxSecondary>

          <OutboxSecondary title="Kafka — may be not configured">
            <Card title="Kafka">
              {kafkaLoading ? (
                <LoadingState label="Loading Kafka status…" />
              ) : kafkaError ? (
                <ErrorState
                  title="Could not load Kafka status"
                  description="The Kafka status could not be loaded."
                  details={safeOutboxError(kafkaError)}
                  onRetry={() => void loadKafka()}
                />
              ) : kafka ? (
                <>
                  <p>
                    State:{" "}
                    <Badge
                      tone={
                        kafka.state === "connected"
                          ? "ok"
                          : kafka.state === "not-configured"
                            ? "muted"
                            : kafka.state === "degraded" ||
                                kafka.state === "unavailable"
                              ? "danger"
                              : "warning"
                      }
                    >
                      {kafkaStateLabel(kafka.state)}
                    </Badge>
                  </p>
                  {kafka.state === "not-configured" ? (
                    <p className="form-note" style={{ marginBottom: 0 }}>
                      Kafka is not configured — local outbox only. No broker
                      is shown because none is configured. Kafka
                      configuration is an engine/admin operation; there is
                      no configure form here.
                    </p>
                  ) : (
                    <dl className="kv-list">
                      <dt>Broker</dt>
                      <dd className="mono">{kafka.broker ?? "Not configured"}</dd>
                      <dt>TLS</dt>
                      <dd>{kafka.tls ?? "Not reported"}</dd>
                      <dt>SASL mechanism</dt>
                      <dd>{kafka.saslMechanism ?? "Not reported"}</dd>
                      {kafka.lastError ? (
                        <>
                          <dt>Last error</dt>
                          <dd>Error recorded (not shown)</dd>
                        </>
                      ) : null}
                    </dl>
                  )}
                </>
              ) : null}
            </Card>
          </OutboxSecondary>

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

          <div style={{ marginTop: 20 }}>
            <h2>Dead-letter queue</h2>
            <p style={{ color: "var(--text-muted)", marginTop: -6 }}>
              One row per failed delivery (consumer), not per event. Discard is
              terminal: it marks every delivery of the event dead-letter, so a
              discarded entry stays listed as a record and is never re-dispatched.
            </p>
            {!canReadEvents && !isDesignPreview ? (
              <ErrorState
                title="You don't have permission to view the dead-letter queue"
                description="Your account does not have the events:read permission."
                details="Missing permission: events:read"
              />
            ) : dlqLoading ? (
              <>
                <LoadingState label="Loading dead-letter entries…" />
                <Skeleton lines={3} label="Loading dead-letter entries" />
              </>
            ) : dlqError ? (
              <ErrorState
                title={
                  dlqError.code === "PERMISSION_DENIED"
                    ? "You don't have permission to view the dead-letter queue"
                    : "Could not load dead-letter entries"
                }
                description={
                  dlqError.code === "PERMISSION_DENIED"
                    ? "Your account does not have the events:read permission."
                    : "The dead-letter queue could not be loaded."
                }
                details={safeOutboxError(dlqError)}
                onRetry={() => void loadDlq(dlqApplied)}
              />
            ) : (
              <>
                <p className="form-note">
                  {dlqTotal} dead-letter entr{dlqTotal === 1 ? "y" : "ies"}.
                  Retry re-queues an event for delivery; Discard drops it
                  permanently. Both need a reason and are recorded in the
                  audit log. Both require the events:manage permission.
                </p>
                <div
                  style={{
                    display: "flex",
                    flexWrap: "wrap",
                    gap: 12,
                    alignItems: "flex-end",
                    marginBottom: 12,
                  }}
                >
                  <div style={{ minWidth: 200, flex: "1 1 200px" }}>
                    <TextField
                      id="dlq-consumer"
                      label="Consumer"
                      value={dlqConsumer}
                      onChange={(e) => setDlqConsumer(e.target.value)}
                      autoComplete="off"
                    />
                  </div>
                  <div style={{ minWidth: 260, flex: "1 1 260px" }}>
                    <TextField
                      id="dlq-event-type"
                      label="Event type"
                      value={dlqEventType}
                      onChange={(e) => setDlqEventType(e.target.value)}
                      autoComplete="off"
                    />
                  </div>
                  <Button variant="primary" onClick={applyDlqFilters}>
                    Apply filters
                  </Button>
                  <Button
                    onClick={() => {
                      setDlqConsumer("");
                      setDlqEventType("");
                      setDlqApplied({});
                    }}
                  >
                    Clear
                  </Button>
                </div>
                <DataTable<DlqEntry>
                  columns={dlqColumns}
                  rows={dlqEntries}
                  rowKey={(r) => `${r.consumer}:${r.eventId}`}
                  searchPlaceholder="Search dead-letter entries"
                  searchText={(r) => `${r.eventType} ${r.consumer} ${r.eventId}`}
                  emptyTitle="Dead-letter queue is empty"
                  emptyDescription="No events have been dead-lettered. Entries appear here when delivery fails and retries are exhausted."
                />
                {!canManageEvents ? (
                  <p className="form-note">
                    Retry and Discard require the events:manage permission.
                  </p>
                ) : null}
              </>
            )}
          </div>

          <OutboxSecondary title="Replay — bounded, audited, reason required">
            <h2>Replay</h2>
            <p className="form-note">
              Re-send past outbox events to local consumers, for example
              after a consumer was fixed. Replay is bounded to 100 events
              per run. It requires the events:manage permission and is
              recorded in the audit log with the reason below.
            </p>
            {!canManageEvents && !isDesignPreview ? (
              <ErrorState
                title="You don't have permission to replay events"
                description="Your account does not have the events:manage permission."
                details="Missing permission: events:manage"
              />
            ) : (
              <div
                style={{
                  display: "flex",
                  flexWrap: "wrap",
                  gap: 12,
                  alignItems: "flex-end",
                }}
              >
                <div style={{ minWidth: 200, flex: "1 1 200px" }}>
                  <TextField
                    id="replay-aggregate"
                    label="Aggregate ID (optional)"
                    value={replayAggregate}
                    onChange={(e) => setReplayAggregate(e.target.value)}
                    autoComplete="off"
                    hint="Internal aggregate ID (UUID) — not the record number. Only dispatched, failed, or dead-lettered events are replayed; pending events are not."
                  />
                </div>
                <div style={{ minWidth: 240, flex: "1 1 240px" }}>
                  <TextField
                    id="replay-event-type"
                    label="Event type (optional)"
                    value={replayEventType}
                    onChange={(e) => setReplayEventType(e.target.value)}
                    autoComplete="off"
                  />
                </div>
                <div style={{ minWidth: 200, flex: "1 1 200px" }}>
                  <TextField
                    id="replay-from"
                    label="From (optional)"
                    type="datetime-local"
                    value={replayFrom}
                    onChange={(e) => setReplayFrom(e.target.value)}
                  />
                </div>
                <div style={{ minWidth: 200, flex: "1 1 200px" }}>
                  <TextField
                    id="replay-to"
                    label="To (optional)"
                    type="datetime-local"
                    value={replayTo}
                    onChange={(e) => setReplayTo(e.target.value)}
                  />
                </div>
                <div style={{ minWidth: 280, flex: "2 1 280px" }}>
                  <Textarea
                    id="replay-reason"
                    label="Reason (required)"
                    hint="Recorded in the audit log."
                    rows={2}
                    value={replayReason}
                    onChange={(e) => setReplayReason(e.target.value)}
                    required
                  />
                </div>
                <Button
                  variant="primary"
                  disabled={replaying || !replayReason.trim()}
                  loading={replaying}
                  onClick={() => void runReplay()}
                >
                  {replaying ? "Replaying…" : "Replay (max 100 events)"}
                </Button>
              </div>
            )}
          </OutboxSecondary>
        </>
      ) : null}
      {dlqAction ? (
        <ReasonConfirmDialog
          open={dlqAction !== null}
          title={
            dlqAction.kind === "retry"
              ? `Retry event ${dlqAction.entry.eventId.slice(0, 13)}…`
              : `Discard event ${dlqAction.entry.eventId.slice(0, 13)}…`
          }
          actionLabel={dlqAction.kind === "retry" ? "Retry event" : "Discard event"}
          confirmWord={dlqAction.kind === "retry" ? "RETRY" : "DISCARD"}
          auditNote={
            dlqAction.kind === "retry"
              ? "Retrying re-queues this event for delivery to its consumer. The retry is audited."
              : "Discarding drops this event permanently — it will not be delivered. The discard is audited."
          }
          loading={dlqActing}
          onConfirm={(reason) => void runDlqAction(reason)}
          onCancel={() => setDlqAction(null)}
        />
      ) : null}
    </OutboxWorkspace>
  );
}
