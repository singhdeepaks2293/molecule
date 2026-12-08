import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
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

/*
 * Premium dashboard markup (CSS lives in the parallel stylesheet pass;
 * no styles are defined here). New class hooks introduced by this file:
 *   .overview-dashboard            page root
 *   .overview-backend-alert(+ -copy, -actions)
 *   .readings-grid .readings-meta .readings-source .readings-read-at
 *   .readings-group .readings-group-title .readings-group-grid
 *   .readings-cell .readings-cell-main
 *   .readings-cell--ok|--attention|--danger|--unavailable|--neutral
 *     (mirrored in data-state on the same element)
 *   .overview-exceptions .exceptions-head .exceptions-title
 *   .exceptions-count .exception-list .exception-item
 *   .exception-item--danger|--warning|--unavailable|--ok
 *   .exception-mark .exception-body .exception-title .exception-detail
 *   .overview-panel--activity|--health|--alerts|--audit
 *   .timeline-item .timeline-item--<result|severity> .timeline-body
 *   .health-row--<service-state> (mirrored in data-state)
 * Existing classes (.readings*, .overview-grid, .timeline, .health-*)
 * are kept on the same elements so the current stylesheet still applies.
 */

interface OverviewData {
  backendAvailable: boolean;
  /** When this read completed (client clock) — shown as "Read …",
   *  never presented as engine freshness. */
  loadedAt: string;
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
  /** Sections whose refresh failed but which had a prior successful
   *  read: prior values are retained and labelled stale per source,
   *  never silently presented as current and never zeroed. */
  staleSections: string[];
  /** Per-source last successful read time (client clock). */
  sourceReadAt: Record<string, string>;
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
type ReadingState = "ok" | "attention" | "danger" | "unavailable" | "neutral";

function ReadingRow({
  label,
  value,
  sub,
  status,
  state = "neutral",
}: {
  label: string;
  value: ReactNode;
  sub: string;
  status?: ReactNode;
  /** Derived only from the value actually returned; an unread section
   *  is "unavailable", never ok/attention by implication. */
  state?: ReadingState;
}) {
  return (
    <div
      className={`readings-row readings-cell readings-cell--${state}`}
      data-state={state}
    >
      <div className="readings-cell-main">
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

type OverviewFold = "exceptions" | "identity" | "sessions" | "auth" | "security" | "services" | "activity" | "health" | "alerts" | "audit";
const FOLD_DEFAULTS: Record<OverviewFold, boolean> = {
  exceptions: true, identity: true, sessions: true, auth: true, security: true, services: true,
  activity: true, health: true, alerts: true, audit: true,
};
/** Secondary panels focus mode collapses; exceptions and the grouped
 *  readings always stay — they are the point of this page. */
const FOCUS_COLLAPSED: OverviewFold[] = ["activity", "health", "alerts", "audit"];

export function OverviewPage() {
  const [data, setData] = useState<OverviewData | null>(null);
  const dataRef = useRef<OverviewData | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [focus, setFocus] = useState(() => {
    try { return localStorage.getItem("molecule.overview.focus.v1") === "1"; } catch { return false; }
  });
  const [folds, setFolds] = useState<Record<OverviewFold, boolean>>(() => {
    try {
      const raw = localStorage.getItem("molecule.overview.folds.v1");
      return raw ? { ...FOLD_DEFAULTS, ...(JSON.parse(raw) as Partial<Record<OverviewFold, boolean>>) } : FOLD_DEFAULTS;
    } catch { return FOLD_DEFAULTS; }
  });
  const toggleFocus = () => setFocus((f) => {
    try { localStorage.setItem("molecule.overview.focus.v1", f ? "0" : "1"); } catch { /* session only */ }
    return !f;
  });
  // Focus is a reversible overlay on fold prefs: it collapses only the
  // secondary panels, never exceptions/readings, and exiting restores
  // the exact prior fold state. Explicitly expanding a collapsed panel
  // exits focus instead of fighting the controlled fold.
  const foldOpen = (k: OverviewFold) =>
    FOCUS_COLLAPSED.includes(k) ? !focus && folds[k] : folds[k];
  const onFold = (k: OverviewFold) => (e: { currentTarget: HTMLDetailsElement }) => {
    const open = e.currentTarget.open;
    if (focus && open && FOCUS_COLLAPSED.includes(k)) {
      try { localStorage.setItem("molecule.overview.focus.v1", "0"); } catch { /* session only */ }
      setFocus(false);
    }
    setFolds((prev) => {
      const next = { ...prev, [k]: open };
      try { localStorage.setItem("molecule.overview.folds.v1", JSON.stringify(next)); } catch { /* session only */ }
      return next;
    });
  };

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
    const prev = dataRef.current;
    if (!statusRes.ok) {
      if (prev) {
        // Refresh failed wholesale: keep every prior source, mark
        // each stale with its own last-successful read time.
        const stale = { ...prev, staleSections: Object.keys(prev.sourceReadAt) };
        dataRef.current = stale; setData(stale);
      } else setError(statusRes.error);
      setLoading(false);
      return;
    }
    // Any other section may fail on its own (e.g. the session lacks
    // the permission for it). That section renders as Unavailable;
    // it must not fail the whole overview.
    const failedSections: string[] = [];
    const permissionDeniedSections: string[] = [];
    const staleSections: string[] = [];
    const now = new Date().toISOString();
    const sourceReadAt: Record<string, string> = { ...(prev?.sourceReadAt ?? {}) };
    const take = <T,>(
      name: string,
      res: { ok: boolean; data?: T; error?: ApiError },
      prior: T | undefined,
      fallback: T,
    ): T => {
      if (res.ok && res.data !== undefined) { sourceReadAt[name] = now; return res.data; }
      // Prior successful read exists: retain it, stale per source.
      if (prior !== undefined && prev && !prev.failedSections.includes(name)) {
        staleSections.push(name);
        return prior;
      }
      failedSections.push(name);
      if (!res.ok && res.error?.code === "PERMISSION_DENIED") {
        permissionDeniedSections.push(name);
      }
      return fallback;
    };
    const next: OverviewData = {
      backendAvailable: statusRes.data.backendAvailable,
      loadedAt: now,
      users: take("users", usersRes, prev?.users, []),
      sessions: take("sessions", sessionsRes, prev?.sessions, []),
      health: take("health", healthRes, prev?.health, []),
      audit: take("audit", auditRes, prev?.audit, []),
      approvals: take("approvals", approvalsRes, prev?.approvals, []),
      securityEvents: take("security events", eventsRes, prev?.securityEvents, []),
      failedSections,
      permissionDeniedSections,
      staleSections,
      sourceReadAt,
    };
    dataRef.current = next;
    setData(next);
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  if (loading && data === null) {
    return <LoadingState label="Loading AAA overview…" />;
  }

  if (error !== null && data === null) {
    if (error.code === "PERMISSION_DENIED") {
      return (
        <ErrorState
          title="You do not have permission to view the AAA overview"
          description="Your account is not allowed to read overview data. Ask an administrator to grant the required permission."
          onRetry={() => void load()}
        />
      );
    }
    return (
      <ErrorState
        title="Could not load the AAA overview"
        description="The overview data could not be loaded from the local backend."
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

  const { backendAvailable, loadedAt, users, sessions, health, audit, approvals, securityEvents, failedSections, permissionDeniedSections, staleSections, sourceReadAt } = data;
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
    failedSections.includes(name) ||
    (!backendAvailable && !staleSections.includes(name));
  /** C-D-C3: the sub-line for an unavailable section — a permission
   *  denial says so, a backend outage says "No backend connected",
   *  any other failure says the data is not available. */
  const staleBadge = (name: string) =>
    staleSections.includes(name) ? <Badge tone="warning">Stale</Badge> : null;
  const sectionSub = (name: string, availableSub: string): string => {
    if (staleSections.includes(name))
      return `Stale — refresh failed; showing the read from ${sourceReadAt[name] ? formatTimestamp(sourceReadAt[name]) : "earlier"}`;
    if (!backendAvailable) return noBackend;
    if (permissionDeniedSections.includes(name)) return noPermission;
    if (failedSections.includes(name)) return "Data is not available for this session";
    return availableSub;
  };

  const serviceState = (entry: HealthEntry | undefined): ReadingState =>
    !entry
      ? "unavailable"
      : entry.state === "running"
        ? "ok"
        : entry.state === "degraded"
          ? "attention"
          : entry.state === "stopped" || entry.state === "unavailable"
            ? "danger"
            : "neutral";
  const serviceSub = (entry: HealthEntry | undefined): string =>
    entry
      ? entry.detail
      : sectionUnavailable("health")
        ? sectionSub("health", "")
        : "Not reported by the local backend";

  /**
   * Exceptions: only what this read actually returned. An unread
   * section is itself an exception (unavailable / missing permission),
   * so a quiet list can never be mistaken for "all healthy" when data
   * was refused. No thresholds are invented beyond "> 0 reported".
   */
  type ExceptionTone = "danger" | "warning" | "unavailable" | "ok";
  const exceptions: {
    id: string;
    tone: ExceptionTone;
    title: string;
    detail: string;
  }[] = [];
  if (!backendAvailable && staleSections.length === 0) {
    exceptions.push({
      id: "backend",
      tone: "unavailable",
      title: "Backend unavailable",
      detail:
        "The Rust AAA engine did not answer, so no reading below can be trusted as current. Restart the engine, then refresh.",
    });
  } else {
    for (const name of staleSections) {
      const label = name.charAt(0).toUpperCase() + name.slice(1);
      exceptions.push({
        id: `stale-${name}`, tone: "warning",
        title: `${label} is stale`,
        detail: `Refresh failed for this source; values shown are from ${sourceReadAt[name] ? formatTimestamp(sourceReadAt[name]) : "the previous read"}, not current.`,
      });
    }
    for (const name of failedSections) {
      const label = name.charAt(0).toUpperCase() + name.slice(1);
      exceptions.push({
        id: `section-${name}`,
        tone: "unavailable",
        title: permissionDeniedSections.includes(name)
          ? `${label} unavailable — missing permission`
          : `${label} unavailable`,
        detail: permissionDeniedSections.includes(name)
          ? "Your session is not allowed to read this section. It is shown as unavailable, not as zero."
          : "This section could not be read for this session. It is shown as unavailable, not as zero.",
      });
    }
    if (!sectionUnavailable("approvals") && pendingApprovals > 0) {
      exceptions.push({
        id: "pending-approvals",
        tone: "warning",
        title: `${pendingApprovals} approval${pendingApprovals === 1 ? "" : "s"} awaiting a decision`,
        detail: "Pending approvals in the approval list returned by this read — not an all-time count.",
      });
    }
    if (!sectionUnavailable("audit") && failedAttempts > 0) {
      exceptions.push({
        id: "failed-auth",
        tone: "warning",
        title: `${failedAttempts} failed authentication attempt${failedAttempts === 1 ? "" : "s"} in the returned audit events`,
        detail: "Failed results among the audit events returned by this read — not an all-time count.",
      });
    }
    if (!sectionUnavailable("health")) {
      for (const entry of health) {
        if (entry.state === "running") continue;
        const row = HEALTH_ROWS.find((r) =>
          entry.service.toLowerCase().includes(r.match),
        );
        exceptions.push({
          id: `health-${entry.service}`,
          tone:
            entry.state === "degraded"
              ? "warning"
              : entry.state === "stopped" || entry.state === "unavailable"
                ? "danger"
                : "unavailable",
          title: `${row ? row.name : entry.service} is ${entry.state}`,
          detail: entry.detail,
        });
      }
    }
    if (!sectionUnavailable("security events")) {
      const critical = securityEvents.filter(
        (e) => e.severity === "critical",
      ).length;
      const warnings = securityEvents.filter(
        (e) => e.severity === "warning",
      ).length;
      if (critical > 0) {
        exceptions.push({
          id: "security-critical",
          tone: "danger",
          title: `${critical} critical security event${critical === 1 ? "" : "s"}`,
          detail: "Critical-severity events in the security event list.",
        });
      }
      if (warnings > 0) {
        exceptions.push({
          id: "security-warning",
          tone: "warning",
          title: `${warnings} warning security event${warnings === 1 ? "" : "s"}`,
          detail: "Warning-severity events in the security event list.",
        });
      }
    }
  }

  return (
    <div className={`overview-dashboard overview--scoped${focus ? " overview--focus" : ""}`}>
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
        actions={
          <>
            <Button aria-pressed={focus} onClick={toggleFocus}>
              {focus ? "Exit focus" : "Focus"}
            </Button>
            <Button loading={loading} onClick={() => void load()}>Refresh</Button>
          </>
        }
      />

      {!backendAvailable ? (
        <Card title="Backend unavailable" className="overview-backend-alert">
          <p className="overview-backend-alert-copy">
            The Rust AAA engine is unavailable, so live overview data is
            unavailable. User, session, health and audit values below are
            shown as unavailable rather than estimated.
          </p>
          <p className="form-note">
            Safe recovery: restart the Rust AAA engine, then refresh this
            page. Nothing here can start the backend for you.
          </p>
          <div className="overview-backend-alert-actions">
            <Button variant="primary" onClick={() => void load()}>
              Refresh
            </Button>
          </div>
        </Card>
      ) : null}

      <details
        className="overview-exceptions overview-fold"
        aria-label="Exceptions needing attention"
        open={foldOpen("exceptions")}
        onToggle={onFold("exceptions")}
      >
        <summary className="exceptions-head overview-fold-summary">
          <h2 className="exceptions-title">Exceptions</h2>
          <span className="exceptions-count">
            {exceptions.length === 0 ? (
              <Badge tone="ok">Clear in this read</Badge>
            ) : (
              <Badge
                tone={
                  exceptions.some((e) => e.tone === "danger")
                    ? "danger"
                    : exceptions.some((e) => e.tone === "warning")
                      ? "warning"
                      : "muted"
                }
              >
                {exceptions.length} to review
              </Badge>
            )}
          </span>
        </summary>
        {exceptions.length === 0 ? (
          <ul className="exception-list">
            <li className="exception-item exception-item--ok" data-state="ok">
              <span className="exception-mark" aria-hidden="true" />
              <div className="exception-body">
                <p className="exception-title">
                  No exceptions in the returned data
                </p>
                <p className="exception-detail">
                  No pending approvals, failed authentications, degraded
                  services or security alerts were reported in this read.
                </p>
              </div>
            </li>
          </ul>
        ) : (
          <ul className="exception-list">
            {exceptions.map((item) => (
              <li
                key={item.id}
                className={`exception-item exception-item--${item.tone}`}
                data-state={item.tone}
              >
                <span className="exception-mark" aria-hidden="true" />
                <div className="exception-body">
                  <p className="exception-title">{item.title}</p>
                  <p className="exception-detail">{item.detail}</p>
                </div>
              </li>
            ))}
          </ul>
        )}
      </details>

      <section
        className="readings readings-grid"
        aria-label="Overview readings"
      >
        <div className="readings-head">
          <h2 className="readings-title">Readings — AAA overview</h2>
          <div className="readings-meta">
            <span className="readings-source readings-title">
              Local backend
            </span>
            <span className="readings-read-at">
              Read {formatTimestamp(loadedAt)}
            </span>
          </div>
        </div>

        <details className="readings-group overview-fold" open={foldOpen("identity")} onToggle={onFold("identity")}>
          <summary className="overview-fold-summary readings-group-summary">
            <h3 className="readings-group-title">Identity</h3>
            {sectionUnavailable("users") ? <Badge tone="muted">Unavailable</Badge> : staleBadge("users")}
          </summary>
          <div className="readings-group-grid">
            <ReadingRow
              label="Total users"
              value={sectionUnavailable("users") ? unavailable : users.length}
              sub={sectionSub("users", "From the local user list")}
              state={sectionUnavailable("users") ? "unavailable" : "neutral"}
            />
            <ReadingRow
              label="Active users"
              value={sectionUnavailable("users") ? unavailable : activeUsers}
              sub={sectionSub(
                "users",
                `Of ${users.length} user${users.length === 1 ? "" : "s"} in the local list`,
              )}
              state={sectionUnavailable("users") ? "unavailable" : "neutral"}
            />
          </div>
        </details>

        <details className="readings-group overview-fold" open={foldOpen("sessions")} onToggle={onFold("sessions")}>
          <summary className="overview-fold-summary readings-group-summary">
            <h3 className="readings-group-title">Sessions</h3>
            {sectionUnavailable("sessions") ? <Badge tone="muted">Unavailable</Badge> : staleBadge("sessions")}
          </summary>
          <div className="readings-group-grid">
            <ReadingRow
              label="Active sessions"
              value={sectionUnavailable("sessions") ? unavailable : activeSessions}
              sub={sectionSub("sessions", `Of ${sessions.length} session${sessions.length === 1 ? "" : "s"} in the local list`)}
              state={sectionUnavailable("sessions") ? "unavailable" : "neutral"}
            />
            <ReadingRow
              label="Total sessions"
              value={sectionUnavailable("sessions") ? unavailable : sessions.length}
              sub={sectionSub("sessions", "Sessions in the local list")}
              state={sectionUnavailable("sessions") ? "unavailable" : "neutral"}
            />
          </div>
        </details>

        <details className="readings-group overview-fold" open={foldOpen("auth")} onToggle={onFold("auth")}>
          <summary className="overview-fold-summary readings-group-summary">
            <h3 className="readings-group-title">Authentication &amp; approvals</h3>
            {sectionUnavailable("audit") || sectionUnavailable("approvals") ? <Badge tone="muted">Unavailable</Badge> : <>{staleBadge("audit")}{staleBadge("approvals")}</>}
          </summary>
          <div className="readings-group-grid">
            <ReadingRow
              label="Failed authentication attempts"
              value={sectionUnavailable("audit") ? unavailable : failedAttempts}
              sub={sectionSub("audit", "Failed results in the returned audit events")}
              state={
                sectionUnavailable("audit")
                  ? "unavailable"
                  : failedAttempts > 0
                    ? "attention"
                    : "ok"
              }
              status={
                sectionUnavailable("audit") ? undefined : failedAttempts > 0 ? (
                  <Badge tone="warning">Needs review</Badge>
                ) : (
                  <Badge tone="ok">None recorded</Badge>
                )
              }
            />
            <ReadingRow
              label="Pending approvals"
              value={
                sectionUnavailable("approvals") ? unavailable : pendingApprovals
              }
              sub={sectionSub("approvals", "Approvals awaiting a decision")}
              state={
                sectionUnavailable("approvals")
                  ? "unavailable"
                  : pendingApprovals > 0
                    ? "attention"
                    : "ok"
              }
              status={
                sectionUnavailable("approvals") ? undefined : pendingApprovals > 0 ? (
                  <Badge tone="warning">Awaiting decision</Badge>
                ) : (
                  <Badge tone="ok">None pending</Badge>
                )
              }
            />
            <ReadingRow
              label="Recent audit events"
              value={sectionUnavailable("audit") ? unavailable : audit.length}
              sub={sectionSub("audit", "Audit events returned by this read")}
              state={sectionUnavailable("audit") ? "unavailable" : "neutral"}
            />
          </div>
        </details>

        <details className="readings-group overview-fold" open={foldOpen("security")} onToggle={onFold("security")}>
          <summary className="overview-fold-summary readings-group-summary">
            <h3 className="readings-group-title">Security events</h3>
            {sectionUnavailable("security events") ? <Badge tone="muted">Unavailable</Badge> : staleBadge("security events")}
          </summary>
          <div className="readings-group-grid">
            <ReadingRow label="Critical events"
              value={sectionUnavailable("security events") ? unavailable : securityEvents.filter((e) => e.severity === "critical").length}
              sub={sectionSub("security events", "Critical-severity events returned by this read")}
              state={sectionUnavailable("security events") ? "unavailable" : securityEvents.some((e) => e.severity === "critical") ? "danger" : "ok"} />
            <ReadingRow label="Warning events"
              value={sectionUnavailable("security events") ? unavailable : securityEvents.filter((e) => e.severity === "warning").length}
              sub={sectionSub("security events", "Warning-severity events returned by this read")}
              state={sectionUnavailable("security events") ? "unavailable" : securityEvents.some((e) => e.severity === "warning") ? "attention" : "ok"} />
            <ReadingRow label="Unacknowledged events"
              value={sectionUnavailable("security events") ? unavailable : securityEvents.filter((e) => !e.acknowledgedBy).length}
              sub={sectionSub("security events", "Events with no acknowledgement recorded")}
              state={sectionUnavailable("security events") ? "unavailable" : "neutral"} />
          </div>
        </details>

        <details className="readings-group overview-fold" open={foldOpen("services")} onToggle={onFold("services")}>
          <summary className="overview-fold-summary readings-group-summary">
            <h3 className="readings-group-title">AAA services</h3>
            {sectionUnavailable("health") ? <Badge tone="muted">Unavailable</Badge> : staleBadge("health")}
          </summary>
          <div className="readings-group-grid">
            {HEALTH_ROWS.map((row) => { const entry = findHealth(health, row.match); return (
            <ReadingRow key={row.name}
              label={`${row.name} status`}
              value={entry ? <ServiceStateBadge state={entry.state} /> : unavailable}
              sub={serviceSub(entry)}
              state={serviceState(entry)}
            />); })}
          </div>
        </details>
      </section>

      <div className="overview-grid">
        <details className="overview-panel overview-panel--activity overview-fold" open={foldOpen("activity")} onToggle={onFold("activity")}>
          <summary className="overview-fold-summary overview-panel-summary">
            <h3 className="overview-panel-title">Authentication activity</h3>
            {sectionUnavailable("audit") && !isDesignPreview ? <Badge tone="muted">Unavailable</Badge> : null}
          </summary>
          <div className="overview-panel-body">
          {!isDesignPreview && sectionUnavailable("audit") ? (
            <EmptyState
              title="Authentication activity unavailable"
              description={sectionSub(
                "audit",
                "Authentication activity is not available for this session.",
              )}
            />
          ) : auditRows.length === 0 ? (
            <EmptyState
              title="No authentication activity yet"
              description="No audit events have been recorded."
            />
          ) : (
            <ol className="timeline">
              {auditRows.map((event) => (
                <li
                  key={event.id}
                  className={`timeline-item timeline-item--${event.result}`}
                  data-state={event.result}
                >
                  <span className="timeline-time">
                    {formatTimestamp(event.timestamp)}
                  </span>
                  <span className="timeline-body">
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
          </div>
        </details>

        <details className="overview-panel overview-panel--health overview-fold" open={foldOpen("health")} onToggle={onFold("health")}>
          <summary className="overview-fold-summary overview-panel-summary">
            <h3 className="overview-panel-title">Service health</h3>
            {sectionUnavailable("health") ? <Badge tone="muted">Unavailable</Badge> : null}
          </summary>
          <div className="overview-panel-body">
          {HEALTH_ROWS.map((row) => {
            const entry = findHealth(health, row.match);
            // Unread health is "unavailable", not "not configured":
            // not-configured is only claimed when health was read and
            // the service simply was not reported.
            const state = entry
              ? entry.state
              : sectionUnavailable("health")
                ? "unavailable"
                : "not-configured";
            return (
              <div
                key={row.name}
                className={`health-row health-row--${state}`}
                data-state={state}
              >
                <span className="health-name">{row.name}</span>
                <ServiceStateBadge state={state} />
                <span className="health-detail">{serviceSub(entry)}</span>
              </div>
            );
          })}
          </div>
        </details>

        <details className="overview-panel overview-panel--alerts overview-fold" open={foldOpen("alerts")} onToggle={onFold("alerts")}>
          <summary className="overview-fold-summary overview-panel-summary">
            <h3 className="overview-panel-title">Security alerts</h3>
            {sectionUnavailable("security events") ? <Badge tone="muted">Unavailable</Badge> : null}
          </summary>
          <div className="overview-panel-body">
          {sectionUnavailable("security events") ? (
            <EmptyState
              title="Security events unavailable"
              description={sectionSub(
                "security events",
                "Security events are not available for this session.",
              )}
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
                  <li
                    key={event.id}
                    className={`timeline-item timeline-item--${event.severity}`}
                    data-state={event.severity}
                  >
                    <span className="timeline-time">
                      {formatTimestamp(event.timestamp)}
                    </span>
                    <span className="timeline-body">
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
          </div>
        </details>

        <details className="overview-panel overview-panel--audit overview-fold" open={foldOpen("audit")} onToggle={onFold("audit")}>
          <summary className="overview-fold-summary overview-panel-summary">
            <h3 className="overview-panel-title">Recent audit activity</h3>
            {sectionUnavailable("audit") && !isDesignPreview ? <Badge tone="muted">Unavailable</Badge> : null}
          </summary>
          <div className="overview-panel-body">
          {isDesignPreview ? (
            <div className="preview-banner" role="note">
              Design preview data — not real operational data
            </div>
          ) : null}
          {!isDesignPreview && sectionUnavailable("audit") ? (
            <EmptyState
              title="Audit activity unavailable"
              description={sectionSub(
                "audit",
                "Audit activity is not available for this session.",
              )}
            />
          ) : (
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
          )}
          </div>
        </details>
      </div>
    </div>
  );
}
