import { useCallback, useEffect, useState, type ReactNode } from "react";
import { getApi, isDesignPreview } from "../lib/api";
import { Badge, Button, Card, PageHeader, ServiceStateBadge } from "../components/primitives";
import { EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import type {
  ApiError,
  Approval,
  AuditEvent,
  HealthEntry,
  SecurityEvent,
  SessionInfo,
  UserSummary,
} from "../../shared/ipc";

interface OverviewData {
  backendAvailable: boolean;
  users: UserSummary[];
  sessions: SessionInfo[];
  health: HealthEntry[];
  audit: AuditEvent[];
  approvals: Approval[];
  securityEvents: SecurityEvent[];
  /** Sections the engine refused (e.g. a permission the session
   *  lacks). Those render as Unavailable instead of failing the
   *  whole page. */
  failedSections: string[];
  /** C-D-C3: subset of failedSections refused for lack of a
   *  permission (PERMISSION_DENIED) — rendered as "missing
   *  permission", not "No backend connected", while the engine is
   *  up. */
  permissionDeniedSections: string[];
}

/** Fixed service-health rows (spec §6, UI-05), matched against the health
 *  list by service name. A service with no health entry is shown as
 *  not-configured, never invented. The engine reports services as
 *  `engine`, `database`, `secret-store`, `tacacs-server`,
 *  `radius-server`. */
const HEALTH_ROWS: { name: string; match: string }[] = [
  { name: "Auth engine", match: "engine" },
  { name: "TACACS+ service", match: "tacacs" },
  { name: "RADIUS service", match: "radius" },
  { name: "Local database", match: "database" },
  { name: "Secret storage", match: "secret" },
];

function findHealth(health: HealthEntry[], needle: string): HealthEntry | undefined {
  return health.find((h) =>
    h.service.toLowerCase().includes(needle.toLowerCase()),
  );
}

function formatTimestamp(timestamp: string): string {
  const date = new Date(timestamp);
  return Number.isNaN(date.getTime()) ? timestamp : date.toLocaleString();
}

/**
 * One reading in the ledger: a label, a mono value, and a sub-line.
 * Replaces the hero-metric stat cards — one thing at a time, a ruled
 * ledger of readings, no oversized numbers competing for attention.
 */
function ReadingRow({
  label,
  value,
  sub,
  status,
}: {
  label: string;
  value: ReactNode;
  sub: string;
  status?: ReactNode;
}) {
  return (
    <div className="readings-row">
      <div>
        <p className="readings-label">{label}</p>
        <p className="readings-sub">{sub}</p>
      </div>
      <div className="readings-value">{value}</div>
      {status ? <div className="readings-status">{status}</div> : null}
    </div>
  );
}

/**
 * Design-preview-only audit rows, for demonstrating table search, sort
 * and pagination. Synthetic data, used ONLY when VITE_DESIGN_PREVIEW=1.
 * The default build shows the honest empty state instead. Summary cards
 * stay Unavailable in preview — no invented metrics.
 */
const PREVIEW_AUDIT: AuditEvent[] = [
  { id: "preview-audit-1", actor: "preview-admin", action: "auth.login", resource: "user:preview-admin", timestamp: "2026-12-01T00:41:00.000Z", result: "success" },
  { id: "preview-audit-2", actor: "preview-netops", action: "auth.login", resource: "user:preview-netops", timestamp: "2026-12-01T00:38:12.000Z", result: "failure", reason: "Invalid credentials" },
  { id: "preview-audit-3", actor: "preview-admin", action: "users.create", resource: "user:preview-readonly", timestamp: "2026-12-01T00:35:44.000Z", result: "success" },
  { id: "preview-audit-4", actor: "preview-netops", action: "sessions.revoke", resource: "session:preview-7f3a", timestamp: "2026-12-01T00:31:05.000Z", result: "success" },
  { id: "preview-audit-5", actor: "preview-admin", action: "auth.mfaChallenge", resource: "user:preview-admin", timestamp: "2026-12-01T00:28:19.000Z", result: "success" },
  { id: "preview-audit-6", actor: "preview-approver", action: "approvals.grant", resource: "change:preview-1042", timestamp: "2026-12-01T00:22:51.000Z", result: "denied", reason: "Approver cannot approve their own change" },
];

const AUDIT_COLUMNS: Column<AuditEvent>[] = [
  {
    key: "actor",
    header: "Actor",
    render: (row) => row.actor,
    sortable: true,
    sortValue: (row) => row.actor,
  },
  {
    key: "action",
    header: "Action",
    render: (row) => row.action,
    sortable: true,
    sortValue: (row) => row.action,
  },
  {
    key: "resource",
    header: "Resource",
    render: (row) => row.resource,
    sortable: true,
    sortValue: (row) => row.resource,
  },
  {
    key: "result",
    header: "Result",
    render: (row) => (
      <Badge
        tone={
          row.result === "success"
            ? "ok"
            : row.result === "failure"
              ? "danger"
              : "warning"
        }
      >
        {row.result}
      </Badge>
    ),
  },
  {
    key: "timestamp",
    header: "Timestamp",
    render: (row) => formatTimestamp(row.timestamp),
    sortable: true,
    sortValue: (row) => row.timestamp,
  },
];

export function OverviewPage() {
  const [data, setData] = useState<OverviewData | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const api = getApi();
    const [
      statusRes,
      usersRes,
      sessionsRes,
      healthRes,
      auditRes,
      approvalsRes,
      eventsRes,
    ] = await Promise.all([
      api.getStatus(),
      api.listUsers(),
      api.listSessions(),
      api.listHealth(),
      api.listAudit(),
      api.listApprovals(),
      api.listSecurityEvents(),
    ]);
    if (!statusRes.ok) {
      setError(statusRes.error);
      setLoading(false);
      return;
    }
    // Any other section may fail on its own (e.g. the session lacks
    // the permission for it). That section renders as Unavailable;
    // it must not fail the whole overview.
    const failedSections: string[] = [];
    const permissionDeniedSections: string[] = [];
    const take = <T,>(
      name: string,
      res: { ok: boolean; data?: T; error?: ApiError },
      fallback: T,
    ): T => {
      if (res.ok && res.data !== undefined) return res.data;
      failedSections.push(name);
      // C-D-C3: a permission denial is not a backend outage — track
      // it separately so it renders as "missing permission".
      if (!res.ok && res.error?.code === "PERMISSION_DENIED") {
        permissionDeniedSections.push(name);
      }
      return fallback;
    };
    setData({
      backendAvailable: statusRes.data.backendAvailable,
      users: take("users", usersRes, []),
      sessions: take("sessions", sessionsRes, []),
      health: take("health", healthRes, []),
      audit: take("audit", auditRes, []),
      approvals: take("approvals", approvalsRes, []),
      securityEvents: take("security events", eventsRes, []),
      failedSections,
      permissionDeniedSections,
    });
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  if (loading) {
    return <LoadingState label="Loading AAA overview…" />;
  }

  if (error !== null) {
    if (error.code === "PERMISSION_DENIED") {
      return (
        <ErrorState
          title="You do not have permission to view the AAA overview"
          description="Your account is not allowed to read overview data. Ask an administrator to grant the required permission."
          details={error.message}
          onRetry={() => void load()}
        />
      );
    }
    return (
      <ErrorState
        title="Could not load the AAA overview"
        description="The overview data could not be loaded from the local backend."
        details={error.message}
        onRetry={() => void load()}
      />
    );
  }

  if (data === null) {
    return (
      <ErrorState
        title="Could not load the AAA overview"
        description="The overview data could not be loaded."
        onRetry={() => void load()}
      />
    );
  }

  const { backendAvailable, users, sessions, health, audit, approvals, securityEvents, failedSections, permissionDeniedSections } = data;
  const unavailable = <Badge tone="muted">Unavailable</Badge>;
  const noBackend = "No backend connected";
  const noPermission = "Unavailable — missing permission";

  const activeUsers = users.filter((u) => u.status === "active").length;
  const activeSessions = sessions.filter((s) => s.state === "active").length;
  const failedAttempts = audit.filter((e) => e.result === "failure").length;
  const pendingApprovals = approvals.filter((a) => a.status === "pending").length;
  const sortedAudit = [...audit].sort((a, b) =>
    b.timestamp.localeCompare(a.timestamp),
  );
  // Preview rows demonstrate table interactions only; every summary
  // card stays Unavailable in preview — no invented metrics.
  const auditRows = isDesignPreview ? PREVIEW_AUDIT : sortedAudit;
  const sectionUnavailable = (name: string) =>
    !backendAvailable || failedSections.includes(name);
  /** C-D-C3: the sub-line for an unavailable section — a permission
   *  denial says so, a backend outage says "No backend connected",
   *  any other failure says the data is not available. */
  const sectionSub = (name: string, availableSub: string): string => {
    if (!backendAvailable) return noBackend;
    if (permissionDeniedSections.includes(name)) return noPermission;
    if (failedSections.includes(name)) return "Data is not available for this session";
    return availableSub;
  };

  const tacacs = findHealth(health, "tacacs");
  const radius = findHealth(health, "radius");

  return (
    <div>
      <PageHeader
        drawingNo="MOL-OV-001"
        title="AAA Overview"
        description="Operational visibility across Molecule AAA. Values come from the local backend; unavailable services are shown as unavailable, never estimated."
        meta={
          backendAvailable ? (
            <Badge tone="ok">Backend connected</Badge>
          ) : (
            <Badge tone="danger">Backend unavailable</Badge>
          )
        }
        actions={<Button onClick={() => void load()}>Refresh</Button>}
      />

      {!backendAvailable ? (
        <Card title="Backend unavailable">
          <p>
            The Rust AAA engine is unavailable, so live overview data is
            unavailable. User, session, health and audit values below are
            shown as unavailable rather than estimated.
          </p>
          <p className="form-note">
            Safe recovery: restart the Rust AAA engine, then refresh this
            page. Nothing here can start the backend for you.
          </p>
          <Button variant="primary" onClick={() => void load()}>
            Refresh
          </Button>
        </Card>
      ) : null}

      <section className="readings" aria-label="Overview readings">
        <div className="readings-head">
          <h2 className="readings-title">Readings — AAA overview</h2>
          <span className="readings-title">Local backend</span>
        </div>
        <ReadingRow
          label="Total users"
          value={sectionUnavailable("users") ? unavailable : users.length}
          sub={sectionSub("users", "From the local user list")}
        />
        <ReadingRow
          label="Active users"
          value={sectionUnavailable("users") ? unavailable : activeUsers}
          sub={sectionSub("users", "From the local user list")}
        />
        <ReadingRow
          label="Active sessions"
          value={sectionUnavailable("sessions") ? unavailable : activeSessions}
          sub={sectionSub("sessions", "From the local session list")}
        />
        <ReadingRow
          label="Failed authentication attempts"
          value={sectionUnavailable("audit") ? unavailable : failedAttempts}
          sub={sectionSub("audit", "Failed results in the audit log")}
        />
        <ReadingRow
          label="TACACS+ service status"
          value={
            tacacs ? (
              <ServiceStateBadge state={tacacs.state} />
            ) : (
              unavailable
            )
          }
          sub={tacacs ? tacacs.detail : noBackend}
        />
        <ReadingRow
          label="RADIUS service status"
          value={
            radius ? (
              <ServiceStateBadge state={radius.state} />
            ) : (
              unavailable
            )
          }
          sub={radius ? radius.detail : noBackend}
        />
        <ReadingRow
          label="Pending approvals"
          value={sectionUnavailable("approvals") ? unavailable : pendingApprovals}
          sub={sectionSub("approvals", "Approvals awaiting a decision")}
        />
        <ReadingRow
          label="Recent audit events"
          value={sectionUnavailable("audit") ? unavailable : audit.length}
          sub={sectionSub("audit", "Events recorded in the audit log")}
        />
      </section>

      <div className="overview-grid">
        <Card title="Authentication activity">
          {auditRows.length === 0 ? (
            <EmptyState
              title="No authentication activity yet"
              description="No audit events have been recorded."
            />
          ) : (
            <ol className="timeline">
              {auditRows.map((event) => (
                <li key={event.id}>
                  <span className="timeline-time">
                    {formatTimestamp(event.timestamp)}
                  </span>
                  <span>
                    {event.actor} — {event.action} on {event.resource}{" "}
                    <Badge
                      tone={
                        event.result === "success"
                          ? "ok"
                          : event.result === "failure"
                            ? "danger"
                            : "warning"
                      }
                    >
                      {event.result}
                    </Badge>
                  </span>
                </li>
              ))}
            </ol>
          )}
        </Card>

        <Card title="Service health">
          {HEALTH_ROWS.map((row) => {
            const entry = findHealth(health, row.match);
            return (
              <div key={row.name} className="health-row">
                <span className="health-name">{row.name}</span>
                <ServiceStateBadge
                  state={entry ? entry.state : "not-configured"}
                />
                <span className="health-detail">
                  {entry ? entry.detail : noBackend}
                </span>
              </div>
            );
          })}
        </Card>

        <Card title="Security alerts">
          {sectionUnavailable("security events") ? (
            <EmptyState
              title="Security events unavailable"
              description="Security events are not available for this session."
            />
          ) : securityEvents.length === 0 ? (
            <EmptyState
              title="No security alerts"
              description="No events have been recorded."
            />
          ) : (
            <ol className="timeline">
              {[...securityEvents]
                .sort((a, b) => b.timestamp.localeCompare(a.timestamp))
                .slice(0, 8)
                .map((event) => (
                  <li key={event.id}>
                    <span className="timeline-time">
                      {formatTimestamp(event.timestamp)}
                    </span>
                    <span>
                      <Badge
                        tone={
                          event.severity === "critical"
                            ? "danger"
                            : event.severity === "warning"
                              ? "warning"
                              : "muted"
                        }
                      >
                        {event.severity}
                      </Badge>{" "}
                      {event.detail}
                    </span>
                  </li>
                ))}
            </ol>
          )}
        </Card>

        <Card title="Recent audit activity">
          {isDesignPreview ? (
            <div className="preview-banner" role="note">
              Design preview data — not real operational data
            </div>
          ) : null}
          <DataTable
            columns={AUDIT_COLUMNS}
            rows={auditRows}
            rowKey={(row) => row.id}
            searchPlaceholder="Search audit events"
            searchText={(row) =>
              `${row.actor} ${row.action} ${row.resource} ${row.result}`
            }
            emptyTitle="No authentication activity yet"
            emptyDescription="No audit events have been recorded."
            filters={[
              {
                key: "result",
                label: "Result",
                options: ["success", "failure", "denied"],
                getValue: (row) => row.result,
              },
            ]}
          />
        </Card>
      </div>
    </div>
  );
}
