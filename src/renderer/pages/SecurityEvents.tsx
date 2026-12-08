import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Badge,
  Button,
  Card,
  FilterBar,
  FilterSelect,
  PageHeader,
} from "../components/primitives";
import {
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import type { ApiError, SecurityEvent as EngineSecurityEvent } from "../../shared/ipc";
import { ObservabilitySecondary, ObservabilityStaleBanner, ObservabilityWorkspace, useObservabilityLoad } from "./ObservabilityWorkspace";

/** Engine events map onto the display shape. Engine severity
 *  vocabulary is info/warning/critical plus high (Relay host-key
 *  events) — every emitted value must map, only a truly unknown
 *  value stays unknown. `eventType` is the category and
 *  `detail` is the human-readable summary. Step 13: an acknowledged
 *  event carries `acknowledgedBy`/`acknowledgedAt` and shows as
 *  Acknowledged. */
function engineEventToRow(e: EngineSecurityEvent): SecurityEvent {
  return {
    id: e.id,
    severity:
      e.severity === "critical"
        ? "critical"
        : e.severity === "high"
          ? "high"
          : e.severity === "warning" || e.severity === "medium"
            ? "medium"
            : e.severity === "low"
              ? "low"
              : e.severity === "info" || e.severity === "informational"
                ? "informational"
                : "unknown",
    title: e.detail,
    source: e.actor ? `${e.eventType} · ${e.actor}` : e.eventType,
    timestamp: e.timestamp,
    status: e.acknowledgedBy ? "Acknowledged" : "Open",
    acknowledgedBy: e.acknowledgedBy ?? null,
    acknowledgedAt: e.acknowledgedAt ?? null,
  };
}

type Severity = "informational" | "low" | "medium" | "high" | "critical" | "unknown";

interface SecurityEvent {
  id: string;
  severity: Severity;
  title: string;
  source: string;
  timestamp: string;
  status: string;
  /** Step 13: who acknowledged the event and when (null while Open). */
  acknowledgedBy?: string | null;
  acknowledgedAt?: string | null;
}

const SEVERITY_RANK: Record<Severity, number> = {
  informational: 0,
  low: 1,
  medium: 2,
  high: 3,
  critical: 4,
  // Unknown sorts above informational: it must not look benign.
  unknown: 5,
};

const SEVERITY_TONE: Record<
  Severity,
  "muted" | "info" | "warning" | "danger"
> = {
  informational: "muted",
  low: "info",
  medium: "info",
  high: "warning",
  critical: "danger",
  unknown: "warning",
};

const PREVIEW_EVENTS: SecurityEvent[] = [
  {
    id: "sec-pv-0001",
    severity: "critical",
    title: "Repeated failed logins locked an account",
    source: "preview-admin (auth)",
    timestamp: "2026-11-30T09:20:00Z",
    status: "Open",
  },
  {
    id: "sec-pv-0002",
    severity: "high",
    title: "MFA failure followed by recovery-code use",
    source: "preview-neteng-2 (auth)",
    timestamp: "2026-11-30T07:35:00Z",
    status: "Open",
  },
  {
    id: "sec-pv-0003",
    severity: "medium",
    title: "Denied TACACS+ authorization on preview-router-01",
    source: "TACACS+ service",
    timestamp: "2026-11-29T16:40:00Z",
    status: "Open",
  },
  {
    id: "sec-pv-0004",
    severity: "medium",
    title: "Policy violation: read-only user attempted a user create",
    source: "preview-readonly-1 (authz)",
    timestamp: "2026-11-28T09:00:00Z",
    status: "Acknowledged",
  },
  {
    id: "sec-pv-0005",
    severity: "low",
    title: "RADIUS service reported a malformed packet",
    source: "RADIUS service",
    timestamp: "2026-11-28T08:12:00Z",
    status: "Acknowledged",
  },
  {
    id: "sec-pv-0006",
    severity: "informational",
    title: "Secret rotation completed",
    source: "preview-tacacs-shared (secrets)",
    timestamp: "2026-11-27T10:15:00Z",
    status: "Resolved",
  },
];

function formatDate(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
}

export function SecurityEventsPage() {
  const { notify } = useToast();
  const [previewRows, setPreviewRows] = useState<SecurityEvent[]>(
    isDesignPreview ? PREVIEW_EVENTS : [],
  );
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [backendAvailable, setBackendAvailable] = useState(true);
  const [severityFilter, setSeverityFilter] = useState("");

  const [realRows, setRealRows] = useState<SecurityEvent[]>([]);
  const loadState = useObservabilityLoad();

  const load = useCallback(async () => {
    const ticket = loadState.begin();
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, eventsRes] = await Promise.all([
      api.getStatus(),
      api.listSecurityEvents(),
    ]);
    const failure = !statusRes.ok ? statusRes.error : !eventsRes.ok ? eventsRes.error : null;
    if (failure) {
      // Keep last rows labelled stale; first-load failure is unavailable.
      if (!loadState.fail(ticket)) setError(failure);
    } else if (statusRes.ok && eventsRes.ok && loadState.succeed(ticket)) {
      setBackendAvailable(statusRes.data.backendAvailable);
      setRealRows(eventsRes.data.map(engineEventToRow));
    }
    setLoading(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const sourceRows = isDesignPreview ? previewRows : realRows;
  const rows = useMemo(() => {
    return severityFilter === ""
      ? sourceRows
      : sourceRows.filter((r) => r.severity === severityFilter);
  }, [sourceRows, severityFilter]);

  /** Step 13: acknowledge is a triage marker, not a resolution —
   *  the event stays in the record, with who/when recorded. */
  const acknowledge = async (event: SecurityEvent) => {
    if (isDesignPreview) {
      setPreviewRows((prev) =>
        prev.map((r) =>
          r.id === event.id
            ? {
                ...r,
                status: "Acknowledged",
                acknowledgedBy: "preview-admin",
                acknowledgedAt: new Date().toISOString(),
              }
            : r,
        ),
      );
      notify("success", "Preview only — no backend change was made");
      return;
    }
    const res = await getApi().acknowledgeSecurityEvent(event.id);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    setRealRows((prev) => prev.map((r) => (r.id === event.id ? engineEventToRow(res.data) : r)));
    notify("success", `Event ${event.id} acknowledged.`);
  };

  const columns: Column<SecurityEvent>[] = [
    {
      key: "severity",
      header: "Severity",
      sortable: true,
      sortValue: (r) => SEVERITY_RANK[r.severity],
      render: (r) => (
        <Badge tone={SEVERITY_TONE[r.severity]}>
          {r.severity}
        </Badge>
      ),
    },
    { key: "title", header: "Event", render: (r) => r.title },
    { key: "source", header: "Source", render: (r) => r.source },
    {
      key: "timestamp",
      header: "Timestamp",
      sortable: true,
      sortValue: (r) => r.timestamp,
      render: (r) => formatDate(r.timestamp),
    },
    {
      key: "status",
      header: "Status",
      render: (r) => (
        <>
          <Badge
            tone={
              r.status === "Open"
                ? "danger"
                : r.status === "Acknowledged"
                  ? "warning"
                  : "ok"
            }
          >
            {r.status}
          </Badge>
          {r.acknowledgedBy ? (
            <span className="form-note" style={{ display: "block" }}>
              by {r.acknowledgedBy}
              {r.acknowledgedAt ? ` · ${formatDate(r.acknowledgedAt)}` : ""}
            </span>
          ) : null}
        </>
      ),
    },
    {
      key: "actions",
      header: "Actions",
      render: (r) => (
        <Button
          disabled={r.status !== "Open"}
          title={r.status !== "Open" ? "This event is already acknowledged." : undefined}
          onClick={() => void acknowledge(r)}
        >
          Acknowledge
        </Button>
      ),
    },
  ];

  return (
    <ObservabilityWorkspace active="security">
    <div>
      <PageHeader drawingNo="MOL-SV-001"
        title="Security events"
        description="Authentication failures, lockouts, policy violations, and other security-relevant events."
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <p className="form-note" style={{ marginTop: 0, marginBottom: 16 }}>
        Severity reflects the actual classification of each event by the
        backend, shown as text and a symbol — never colour alone. No events
        have been classified yet.
      </p>
      <ObservabilitySecondary title="Event sources and what happens to events">
      <div className="card-grid" style={{ marginBottom: 20 }}>
        <Card title="Event sources">
          <ul className="timeline">
            <li>Authentication failures and account lockouts</li>
            <li>MFA failures and recovery-code use</li>
            <li>Policy violations and denied access decisions</li>
            <li>TACACS+ and RADIUS service errors</li>
            <li>Secret access and rotation events</li>
          </ul>
        </Card>
        <Card title="What happens to events">
          <p style={{ marginTop: 0, lineHeight: 1.6 }}>
            Security events are classified by severity, stored by the backend,
            and written to the audit log. Critical events require review;
            nothing here auto-resolves an event or hides it from the record.
            Acknowledging an event is a triage marker — the event stays in
            the record with who acknowledged it and when.
          </p>
        </Card>
      </div>
      </ObservabilitySecondary>
      {loading && !loadState.staleSince && realRows.length === 0 ? (
        <>
          <LoadingState label="Loading security events…" />
          <Skeleton lines={4} label="Loading security events" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view security events"
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "Security events are unavailable"
                : "Could not load security events"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account is not allowed to list security events. Ask an administrator for access."
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "Security events could not be loaded because the AAA engine is unavailable. It may have stopped — use Restart engine on the Service Health page and try again."
                : "Security events could not be loaded."
          }
          onRetry={() => void load()}
        />
      ) : (
        <>
          {!isDesignPreview && !backendAvailable ? (
            <p className="form-note" role="note">
              The Rust AAA engine is unavailable, so no security events
              exist yet. Install and configure the engine to classify and
              store events; you can check service status on the Health page.
            </p>
          ) : null}
          <ObservabilityStaleBanner staleSince={loadState.staleSince} />
          <FilterBar
            hasActiveFilters={severityFilter !== ""}
            onClearAll={() => setSeverityFilter("")}
          >
            <FilterSelect
              id="severity-filter"
              label="Severity"
              value={severityFilter}
              onChange={setSeverityFilter}
              options={[
                "informational",
                "low",
                "medium",
                "high",
                "critical",
                "unknown",
              ]}
            />
          </FilterBar>
          <DataTable<SecurityEvent>
            columns={columns}
            rows={rows}
            rowKey={(r) => r.id}
            searchPlaceholder="Search security events"
            searchText={(r) => `${r.title} ${r.source} ${r.severity} ${r.status}`}
            emptyTitle="No security events recorded"
            emptyDescription="No security events have been recorded. Events are classified and stored by the Rust AAA engine."
            filters={[
              {
                key: "status",
                label: "Status",
                options: ["Open", "Acknowledged", "Resolved"],
                getValue: (r) => r.status,
              },
              {
                key: "source",
                label: "Source",
                options: [...new Set(rows.map((r) => r.source))].sort(),
                getValue: (r) => r.source,
              },
            ]}
            selectable={false}
            loading={false}
          />
        </>
      )}
    </div>
    </ObservabilityWorkspace>
  );
}
