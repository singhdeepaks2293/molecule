import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Badge,
  Button,
  Card,
  FilterBar,
  FilterSelect,
  PageHeader,
  TextField,
} from "../components/primitives";
import { ErrorState, LoadingState, Skeleton } from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import type { ApiError, AuditChainVerification, AuditEvent } from "../../shared/ipc";
import { ObservabilitySecondary, ObservabilityStaleBanner, ObservabilityWorkspace, useObservabilityLoad } from "./ObservabilityWorkspace";

const PREVIEW_AUDIT: AuditEvent[] = [
  {
    id: "audit-pv-0001",
    actor: "preview-admin",
    action: "auth.login",
    resource: "session",
    timestamp: "2026-11-30T09:14:00Z",
    result: "success",
  },
  {
    id: "audit-pv-0002",
    actor: "preview-neteng-2",
    action: "auth.login",
    resource: "session",
    timestamp: "2026-11-30T07:30:00Z",
    result: "failure",
    reason: "Invalid credentials",
  },
  {
    id: "audit-pv-0003",
    actor: "preview-admin",
    action: "users.suspend",
    resource: "user:preview-suspended-1",
    timestamp: "2026-11-29T13:22:00Z",
    result: "success",
  },
  {
    id: "audit-pv-0004",
    actor: "preview-approver-1",
    action: "approvals.approve",
    resource: "change:preview-change-014",
    timestamp: "2026-11-29T11:05:00Z",
    result: "success",
  },
  {
    id: "audit-pv-0005",
    actor: "preview-neteng-1",
    action: "tacacs.authorize",
    resource: "device:preview-switch-01",
    timestamp: "2026-11-28T16:40:00Z",
    result: "denied",
    reason: "No matching permit rule",
  },
  {
    id: "audit-pv-0006",
    actor: "preview-readonly-1",
    action: "users.create",
    resource: "user:preview-new-1",
    timestamp: "2026-11-28T09:00:00Z",
    result: "denied",
    reason: "Insufficient permissions",
  },
  {
    id: "audit-pv-0007",
    actor: "preview-admin",
    action: "secrets.rotate",
    resource: "secret:preview-tacacs-shared",
    timestamp: "2026-11-27T10:15:00Z",
    result: "success",
  },
];

function formatDate(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
}

function downloadCsv(filename: string, header: string[], lines: string[][]) {
  const esc = (value: string) => `"${value.replace(/"/g, '""')}"`;
  const csv = [header, ...lines]
    .map((row) => row.map(esc).join(","))
    .join("\n");
  const url = URL.createObjectURL(new Blob([csv], { type: "text/csv" }));
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = filename;
  anchor.click();
  URL.revokeObjectURL(url);
}

export function AuditLogsPage() {
  const { notify } = useToast();
  const [realRows, setRealRows] = useState<AuditEvent[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [backendAvailable, setBackendAvailable] = useState(true);
  const [resultFilter, setResultFilter] = useState("");
  const [fromDate, setFromDate] = useState("");
  const [toDate, setToDate] = useState("");
  const [actorFilter, setActorFilter] = useState("");
  const [actionFilter, setActionFilter] = useState("");
  const [chain, setChain] = useState<AuditChainVerification | null>(null);
  const [chainLoading, setChainLoading] = useState(false);
  const loadState = useObservabilityLoad();

  const rows = isDesignPreview ? PREVIEW_AUDIT : realRows;

  const load = useCallback(async () => {
    const ticket = loadState.begin();
    // A prior chain verdict is stale once the list reloads.
    setChain(null);
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, auditRes] = await Promise.all([
      api.getStatus(),
      // Server-side filters: the engine applies actor/action/date
      // ranges; the table's own result filter stays client-side.
      api.listAudit({
        actor: actorFilter || undefined,
        action: actionFilter || undefined,
        // The engine compares RFC3339 timestamps as strings: send
        // full-day bounds so the selected dates are inclusive.
        from: fromDate ? `${fromDate}T00:00:00Z` : undefined,
        to: toDate ? `${toDate}T23:59:59Z` : undefined,
      }),
    ]);
    const failure = !statusRes.ok ? statusRes.error : !auditRes.ok ? auditRes.error : null;
    if (failure) {
      if (!loadState.fail(ticket)) setError(failure);
    } else if (statusRes.ok && auditRes.ok && loadState.succeed(ticket)) {
      setBackendAvailable(statusRes.data.backendAvailable);
      setRealRows(auditRes.data);
    }
    setLoading(false);
  }, [actorFilter, actionFilter, fromDate, toDate]);

  const verifyChain = async () => {
    if (isDesignPreview) return;
    setChainLoading(true);
    const res = await getApi().verifyAuditChain();
    setChainLoading(false);
    if (!res.ok) {
      // Never leave a prior verdict standing after a failed verify.
      setChain(null);
      notify("error", res.error.message);
      return;
    }
    setChain(res.data);
    notify(
      res.data.valid ? "success" : "error",
      res.data.valid
        ? `Audit chain verified: ${res.data.checked} record(s) checked, no breaks found.`
        : `Audit chain verification FAILED: ${res.data.detail}`,
    );
  };

  useEffect(() => {
    void load();
  }, [load]);

  const visibleRows = useMemo(() => {
    return rows.filter((r) => {
      const day = r.timestamp.slice(0, 10);
      if (fromDate && day < fromDate) return false;
      if (toDate && day > toDate) return false;
      if (resultFilter && r.result !== resultFilter) return false;
      return true;
    });
  }, [rows, fromDate, toDate, resultFilter]);

  const actorOptions = useMemo(
    () => [...new Set(rows.map((r) => r.actor))].sort(),
    [rows],
  );
  const actionOptions = useMemo(
    () => [...new Set(rows.map((r) => r.action))].sort(),
    [rows],
  );

  const exportRows = () => {
    downloadCsv(
      "audit-log-export.csv",
      ["timestamp", "actor", "action", "resource", "result", "reason"],
      visibleRows.map((r) => [
        r.timestamp,
        r.actor,
        r.action,
        r.resource,
        r.result,
        r.reason ?? "",
      ]),
    );
    notify(
      "success",
      isDesignPreview
        ? "Preview only — exported the design-preview rows, not real audit data"
        : `Exported ${visibleRows.length} audit record(s) as CSV.`,
    );
  };

  const columns: Column<AuditEvent>[] = [
    {
      key: "timestamp",
      header: "Timestamp",
      sortable: true,
      sortValue: (r) => r.timestamp,
      render: (r) => formatDate(r.timestamp),
    },
    {
      key: "actor",
      header: "Actor",
      sortable: true,
      sortValue: (r) => r.actor,
      render: (r) => <span className="mono">{r.actor}</span>,
    },
    { key: "action", header: "Action", render: (r) => r.action },
    {
      key: "resource",
      header: "Resource",
      hideable: true,
      render: (r) => <span className="mono">{r.resource}</span>,
    },
    {
      key: "result",
      header: "Result",
      render: (r) => (
        <Badge
          tone={
            r.result === "success"
              ? "ok"
              : r.result === "failure"
                ? "danger"
                : "warning"
          }
        >
          {r.result}
        </Badge>
      ),
    },
    {
      key: "reason",
      header: "Reason",
      hideable: true,
      render: (r) => r.reason || "—",
    },
  ];

  const hasActiveFilters =
    resultFilter !== "" || fromDate !== "" || toDate !== "" || actorFilter !== "" || actionFilter !== "";
  const clearFilters = () => {
    setResultFilter("");
    setFromDate("");
    setToDate("");
    setActorFilter("");
    setActionFilter("");
  };

  return (
    <ObservabilityWorkspace active="audit">
    <div>
      <PageHeader drawingNo="MOL-AL-001"
        title="Audit logs"
        description="Append-only record of authentication, authorization, and administrative actions."
        actions={
          <>
            <Button
              disabled={isDesignPreview}
              title={
                isDesignPreview
                  ? "Chain verification needs the real engine"
                  : "Verify the hash chain over the recorded audit log"
              }
              loading={chainLoading}
              onClick={() => void verifyChain()}
            >
              {chainLoading ? "Verifying…" : "Verify chain"}
            </Button>{" "}
            <Button
              disabled={rows.length === 0 || loading || !!loadState.staleSince}
              title={
                isDesignPreview
                  ? "Download the preview rows as CSV"
                  : "Download the currently listed audit records as CSV"
              }
              onClick={exportRows}
            >
              Export
            </Button>
          </>
        }
      />
      {chain ? (
        <p className="form-note" role="status" style={{ marginTop: 0 }}>
          <Badge tone={chain.valid ? "ok" : "danger"}>
            {chain.valid ? "Chain valid" : "Chain broken"}
          </Badge>{" "}
          {chain.checked} record(s) checked. {chain.detail}
          {chain.brokenAt ? ` First break at record ${chain.brokenAt}.` : ""}
        </p>
      ) : null}
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <p className="form-note" style={{ marginTop: 0, marginBottom: 16 }}>
        Audit records are append-only and hash-chained by the backend. Hash
        chaining does not make a local database physically immutable.
      </p>
      <ObservabilitySecondary title="What is audited, retention and export">
      <div className="card-grid" style={{ marginBottom: 20 }}>
        <Card title="What is audited">
          <ul className="timeline">
            <li>Logins, MFA challenges, and session revocations</li>
            <li>User, role, and policy changes</li>
            <li>Approval requests, decisions, and executions</li>
            <li>Secret references created, rotated, and used</li>
            <li>TACACS+ and RADIUS access decisions</li>
          </ul>
        </Card>
        <Card title="Retention and export">
          <p style={{ marginTop: 0, lineHeight: 1.6 }}>
            Audit records are retained by the backend according to the
            retention policy. Export is available only once records exist —
            the backend, not the UI, decides what is exportable and in which
            format.
          </p>
        </Card>
      </div>
      </ObservabilitySecondary>
      {loading && !loadState.staleSince && realRows.length === 0 ? (
        <>
          <LoadingState label="Loading audit logs…" />
          <Skeleton lines={4} label="Loading audit logs" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view audit logs"
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "Audit logs are unavailable"
                : "Could not load audit logs"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account is not allowed to list audit events. Ask an administrator for access."
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "The audit log could not be loaded because the AAA engine is unavailable. It may have stopped — use Restart engine on the Service Health page and try again."
                : "The audit log could not be loaded."
          }
          onRetry={() => void load()}
        />
      ) : (
        <>
          {!isDesignPreview && !backendAvailable ? (
            <p className="form-note" role="note">
              The Rust AAA engine is unavailable, so no audit events exist
              yet. Install and configure the engine to record audit events;
              you can check service status on the Health page.
            </p>
          ) : null}
          <FilterBar
            hasActiveFilters={hasActiveFilters}
            onClearAll={clearFilters}
          >
            <FilterSelect
              id="audit-result-filter"
              label="Result"
              value={resultFilter}
              onChange={setResultFilter}
              options={["success", "failure", "denied"]}
            />
            <TextField
              id="audit-actor-filter"
              label="Actor (server filter)"
              type="text"
              value={actorFilter}
              onChange={(e) => setActorFilter(e.target.value)}
              hint="Applied by the engine when loading."
            />
            <TextField
              id="audit-action-filter"
              label="Action (server filter)"
              type="text"
              value={actionFilter}
              onChange={(e) => setActionFilter(e.target.value)}
              hint="Applied by the engine when loading."
            />
            <TextField
              id="audit-from-date"
              label="From date"
              type="date"
              value={fromDate}
              onChange={(e) => setFromDate(e.target.value)}
            />
            <TextField
              id="audit-to-date"
              label="To date"
              type="date"
              value={toDate}
              onChange={(e) => setToDate(e.target.value)}
            />
          </FilterBar>
          <ObservabilityStaleBanner staleSince={loadState.staleSince} />
          <DataTable<AuditEvent>
            columns={columns}
            rows={visibleRows}
            rowKey={(r) => r.id}
            searchPlaceholder="Search audit logs"
            searchText={(r) =>
              `${r.actor} ${r.action} ${r.resource} ${r.result} ${r.reason ?? ""}`
            }
            emptyTitle="No audit events recorded"
            emptyDescription="No audit events exist yet. Events are recorded by the Rust AAA engine."
            filters={[
              {
                key: "actor",
                label: "Actor",
                options: actorOptions,
                getValue: (r) => r.actor,
              },
              {
                key: "action",
                label: "Action",
                options: actionOptions,
                getValue: (r) => r.action,
              },
            ]}
            loading={false}
          />
        </>
      )}
    </div>
    </ObservabilityWorkspace>
  );
}
