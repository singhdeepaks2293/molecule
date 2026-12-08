import { useCallback, useEffect, useState } from "react";
import { Badge, Button, Card, PageHeader, ReadingRow, ServiceStateBadge } from "../components/primitives";
import { EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, isDesignPreview } from "../lib/api";
import { AaaWorkspace } from "./AaaWorkspace";
import type { AccountingRecord, ApiError, HealthEntry, TacacsConfig } from "../../shared/ipc";

/**
 * TACACS+ dashboard (spec §12). TACACS+ and RADIUS are separate
 * subsystems: they share no sessions, clients, or accounting state, and
 * this page never merges them.
 *
 * The protocol server is NOT implemented in Phase C, so there are no
 * live request counts: the numbers here come from the stored
 * configuration, the registered clients, and the accounting records
 * the engine has recorded. The "Recent requests" table is the
 * accounting record list, not a live request feed.
 */

interface TacacsRequest {
  id: string;
  type: "authentication" | "authorization" | "accounting";
  client: string;
  user: string;
  result: string;
  timestamp: string;
}

/**
 * Design-preview-only request rows, for demonstrating table search, sort
 * and filtering. Synthetic data, used ONLY when VITE_DESIGN_PREVIEW=1.
 */
const PREVIEW_REQUESTS: TacacsRequest[] = [
  { id: "preview-tac-1", type: "authentication", client: "preview-sw-access-01", user: "preview-netops", result: "Pass", timestamp: "2026-12-01T00:41:02.000Z" },
  { id: "preview-tac-2", type: "authorization", client: "preview-sw-access-01", user: "preview-netops", result: "Pass", timestamp: "2026-12-01T00:40:47.000Z" },
  { id: "preview-tac-3", type: "authentication", client: "preview-rtr-edge-01", user: "preview-admin", result: "Fail", timestamp: "2026-12-01T00:38:19.000Z" },
  { id: "preview-tac-4", type: "accounting", client: "preview-sw-access-01", user: "preview-netops", result: "Recorded", timestamp: "2026-12-01T00:35:11.000Z" },
  { id: "preview-tac-5", type: "authorization", client: "preview-rtr-edge-01", user: "preview-readonly", result: "Deny", timestamp: "2026-12-01T00:31:58.000Z" },
  { id: "preview-tac-6", type: "accounting", client: "preview-rtr-edge-01", user: "preview-admin", result: "Recorded", timestamp: "2026-12-01T00:29:03.000Z" },
];

const REQUEST_COLUMNS: Column<TacacsRequest>[] = [
  {
    key: "type",
    header: "Type",
    render: (row) => row.type,
    sortable: true,
    sortValue: (row) => row.type,
  },
  { key: "client", header: "Client", render: (row) => row.client, sortable: true, sortValue: (row) => row.client },
  { key: "user", header: "User", render: (row) => row.user, sortable: true, sortValue: (row) => row.user },
  {
    key: "result",
    header: "Result",
    render: (row) => (
      <Badge tone={row.result === "Pass" || row.result === "Recorded" ? "ok" : row.result === "Fail" ? "danger" : "warning"}>
        {row.result}
      </Badge>
    ),
  },
  {
    key: "timestamp",
    header: "Timestamp",
    render: (row) => new Date(row.timestamp).toLocaleString(),
    sortable: true,
    sortValue: (row) => row.timestamp,
  },
];

/** Map a stored accounting record onto a request row. The engine
 *  records no live TACACS+ requests in Phase C, so the action text
 *  decides the type; anything unrecognised is authentication. */
function accountingToRequest(record: AccountingRecord): TacacsRequest {
  const action = record.action.toLowerCase();
  const type: TacacsRequest["type"] =
    action.includes("command") || action.includes("authoriz")
      ? "authorization"
      : action.includes("account") || action.includes("session")
        ? "accounting"
        : "authentication";
  const result =
    record.result === "success"
      ? type === "accounting"
        ? "Recorded"
        : "Pass"
      : record.result === "failure"
        ? "Fail"
        : record.result === "denied"
          ? "Deny"
          : record.result;
  return {
    id: record.id,
    type,
    client: record.client,
    user: record.username,
    result,
    timestamp: record.startedAt,
  };
}

export function TacacsDashboardPage() {
  const [health, setHealth] = useState<HealthEntry[]>([]);
  const [config, setConfig] = useState<TacacsConfig | null>(null);
  const [clientCount, setClientCount] = useState(0);
  const [clientNames, setClientNames] = useState<string[]>([]);
  const [accounting, setAccounting] = useState<AccountingRecord[]>([]);
  const [backendAvailable, setBackendAvailable] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  /** Per-source failures: unavailable, never zero/not-configured. */
  const [sourceError, setSourceError] = useState<{ config?: boolean; clients?: boolean; accounting?: boolean }>({});

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, healthRes, configRes, clientsRes, accountingRes] = await Promise.all([
      api.getStatus(),
      api.listHealth(),
      api.getTacacsConfig(),
      api.listTacacsClients(),
      api.listTacacsAccounting(),
    ]);
    if (!statusRes.ok) {
      setError(statusRes.error);
      setLoading(false);
      return;
    }
    if (!healthRes.ok) {
      setError(healthRes.error);
      setLoading(false);
      return;
    }
    setBackendAvailable(statusRes.data.backendAvailable);
    setSourceError({ config: !configRes.ok, clients: !clientsRes.ok, accounting: !accountingRes.ok });
    setHealth(healthRes.data);
    if (configRes.ok) setConfig(configRes.data);
    if (clientsRes.ok) {
      setClientCount(clientsRes.data.length);
      setClientNames(clientsRes.data.map((c) => c.name));
    }
    if (accountingRes.ok) setAccounting(accountingRes.data);
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const tacacs = health.find((h) => h.service.toLowerCase().includes("tacacs"));
  const state = tacacs?.state ?? "unavailable";
  const unavailable = <Badge tone="muted">Unavailable</Badge>;
  const requests = isDesignPreview
    ? PREVIEW_REQUESTS
    : accounting.map(accountingToRequest);
  const successCount = accounting.filter((r) => r.result === "success").length;
  const failedCount = accounting.filter((r) => r.result === "failure").length;
  const deniedCount = accounting.filter((r) => r.result === "denied").length;

  return (
    <AaaWorkspace active="tacacs" view="overview">
      <PageHeader drawingNo="MOL-TD-001"
        title="TACACS+"
        description="Molecule's own TACACS+ service: authentication, authorization, and accounting for network devices."
        actions={<Button onClick={() => void load()}>Refresh</Button>}
      />
      <p className="form-note" style={{ marginTop: 0, marginBottom: 16 }}>
        TACACS+ and RADIUS are separate subsystems in Molecule. They share no sessions, clients, or accounting state.
        The TACACS+ protocol server is not implemented in this phase, so no live requests are answered — the figures
        below come from the stored configuration, the registered clients, and the accounting records the engine has
        recorded. Nothing is simulated.
      </p>
      {loading ? (
        <LoadingState label="Loading TACACS+ status…" />
      ) : error !== null ? (
        error.code === "PERMISSION_DENIED" ? (
          <ErrorState
            title="You do not have permission to view TACACS+ status"
            description="Your account is not allowed to read TACACS+ service data. Ask an administrator to grant the required permission."
            onRetry={() => void load()}
          />
        ) : (
          <ErrorState
            title="Could not load TACACS+ status"
            description="TACACS+ status could not be loaded from the local backend."
            onRetry={() => void load()}
          />
        )
      ) : (
        <>
          {!backendAvailable ? (
            <Card title="Backend unavailable">
              <p>
                The TACACS+ service is not configured. It starts with the
                Rust AAA engine, which is unavailable, so request
                counts, clients and sessions are unavailable.
              </p>
              <p className="form-note">
                Safe recovery: restart the Rust AAA engine, then refresh this
                page. Nothing here can start the service for you.
              </p>
              <Button variant="primary" onClick={() => void load()}>
                Refresh
              </Button>
            </Card>
          ) : null}

          <div className="card-grid" style={{ marginBottom: 20 }}>
            <Card title="Configuration status — not running">
              <p>
                <ServiceStateBadge state={state} />
              </p>
              <dl className="kv-list">
                <dt>Configured enabled</dt>
                <dd>{config ? (config.enabled ? "Yes — configured only, not running" : "No") : sourceError.config ? "Unavailable" : "Not configured"}</dd>
                <dt>Port</dt>
                <dd>{config ? String(config.port) : sourceError.config ? "Unavailable" : "Not configured"}</dd>
                <dt>Timeout</dt>
                <dd>{config ? `${config.timeoutSeconds}s` : sourceError.config ? "Unavailable" : "Not configured"}</dd>
                <dt>Retries</dt>
                <dd>{config ? String(config.retries) : sourceError.config ? "Unavailable" : "Not configured"}</dd>
                <dt>Detail</dt>
                <dd>{tacacs?.detail ?? "Unavailable — no service health entry was returned."}</dd>
                <dt>Last check</dt>
                <dd>
                  {tacacs?.lastCheckedAt
                    ? new Date(tacacs.lastCheckedAt).toLocaleString()
                    : "Not recorded"}
                </dd>
              </dl>
            </Card>
            <Card title="Registered clients">
              {sourceError.clients && !isDesignPreview ? (
                <p className="form-note" role="status">Registered clients unavailable — the client registry failed to load; this is not a count of zero.</p>
              ) : clientCount === 0 && !isDesignPreview ? (
                <EmptyState
                  title="No clients registered"
                  description="No devices have been registered as TACACS+ clients. See Device clients to register a device."
                />
              ) : (
                <>
                  <p>
                    <strong>{clientCount}</strong> registered client(s)
                  </p>
                  <p className="form-note">
                    {clientNames.join(", ")}
                  </p>
                </>
              )}
            </Card>
          </div>

          <section className="readings" aria-label="TACACS+ readings">
            <div className="readings-head">
              <h2 className="readings-title">Readings — TACACS+</h2>
              <span className="readings-title">Recorded by the engine</span>
            </div>
            <ReadingRow label="Accounting records" value={backendAvailable && !sourceError.accounting ? accounting.length : unavailable} sub="Recorded by the engine" />
            <ReadingRow label="Successful records" value={backendAvailable && !sourceError.accounting ? successCount : unavailable} sub="Result: success" />
            <ReadingRow label="Failed records" value={backendAvailable && !sourceError.accounting ? failedCount : unavailable} sub="Result: failure" />
            <ReadingRow label="Denied records" value={backendAvailable && !sourceError.accounting ? deniedCount : unavailable} sub="Result: denied" />
            <ReadingRow label="Registered clients" value={backendAvailable && !sourceError.clients ? clientCount : unavailable} sub="From the client registry" />
          </section>

          <Card title="Recent requests">
            {isDesignPreview ? (
              <div className="preview-banner" role="note">
                Design preview data — not real operational data
              </div>
            ) : null}
            {sourceError.accounting && !isDesignPreview ? (
              <EmptyState
                title="TACACS+ requests unavailable"
                description="Accounting records failed to load, so recent requests are unavailable — this is not an empty history."
              />
            ) : requests.length === 0 && !isDesignPreview ? (
              <EmptyState
                title="No TACACS+ requests recorded"
                description="Authentication, authorization, and accounting requests will appear here once the TACACS+ service is running. Nothing is simulated."
              />
            ) : (
              <DataTable<TacacsRequest>
                columns={REQUEST_COLUMNS}
                rows={requests}
                rowKey={(row) => row.id}
                searchPlaceholder="Search requests"
                searchText={(row) => `${row.type} ${row.client} ${row.user} ${row.result}`}
                emptyTitle="No TACACS+ requests recorded"
                emptyDescription="Authentication, authorization, and accounting requests will appear here once the TACACS+ service is running."
                filters={[
                  {
                    key: "type",
                    label: "Type",
                    options: ["authentication", "authorization", "accounting"],
                    getValue: (row) => row.type,
                  },
                  {
                    key: "result",
                    label: "Result",
                    options: ["Pass", "Fail", "Deny", "Recorded"],
                    getValue: (row) => row.result,
                  },
                ]}
              />
            )}
          </Card>
        </>
      )}
    </AaaWorkspace>
  );
}
