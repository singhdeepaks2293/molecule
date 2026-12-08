import { useCallback, useEffect, useState } from "react";
import { Badge, Button, Card, PageHeader, ReadingRow, ServiceStateBadge } from "../components/primitives";
import { EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, isDesignPreview } from "../lib/api";
import { AaaSecondary, AaaWorkspace } from "./AaaWorkspace";
import type { AccountingRecord, ApiError, HealthEntry, RadiusConfig } from "../../shared/ipc";

/**
 * RADIUS dashboard (spec §13). RADIUS and TACACS+ are separate
 * subsystems: they share no sessions, clients, or accounting state, and
 * this page never merges them.
 *
 * The protocol server is NOT implemented in Phase C, so there are no
 * live request counts: the numbers here come from the stored
 * configuration, the registered clients, and the accounting records
 * the engine has recorded. The "Recent requests" table is the
 * accounting record list, not a live request feed.
 *
 * Transport security: plain RADIUS runs over UDP and its shared secret
 * protects only the password attribute — it is NOT end-to-end
 * encryption. RadSec (RADIUS over TLS) is a separate transport and is
 * not interchangeable with plain UDP RADIUS. EAP / 802.1X is not
 * implemented in Molecule, so no EAP/802.1X controls are exposed here.
 */

interface RadiusRequest {
  id: string;
  type: "authentication" | "accounting";
  client: string;
  user: string;
  result: string;
  timestamp: string;
}

/**
 * Design-preview-only request rows, for demonstrating table search, sort
 * and filtering. Synthetic data, used ONLY when VITE_DESIGN_PREVIEW=1.
 */
const PREVIEW_REQUESTS: RadiusRequest[] = [
  { id: "preview-rad-1", type: "authentication", client: "preview-ap-floor1-01", user: "preview-netops", result: "Access-Accept", timestamp: "2026-12-01T00:41:02.000Z" },
  { id: "preview-rad-2", type: "authentication", client: "preview-ap-floor1-01", user: "preview-guest", result: "Access-Reject", timestamp: "2026-12-01T00:40:47.000Z" },
  { id: "preview-rad-3", type: "accounting", client: "preview-sw-access-01", user: "preview-admin", result: "Start", timestamp: "2026-12-01T00:38:19.000Z" },
  { id: "preview-rad-4", type: "authentication", client: "preview-vpn-gw-01", user: "preview-netops", result: "Access-Accept", timestamp: "2026-12-01T00:35:11.000Z" },
  { id: "preview-rad-5", type: "accounting", client: "preview-sw-access-01", user: "preview-admin", result: "Stop", timestamp: "2026-12-01T00:31:58.000Z" },
  { id: "preview-rad-6", type: "authentication", client: "preview-ap-floor1-01", user: "preview-readonly", result: "Access-Reject", timestamp: "2026-12-01T00:29:03.000Z" },
];

const REQUEST_COLUMNS: Column<RadiusRequest>[] = [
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
      <Badge tone={row.result === "Access-Accept" || row.result === "Start" || row.result === "Stop" ? "ok" : "danger"}>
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
 *  records no live RADIUS requests in Phase C, so the action text
 *  decides the type and the result. */
function accountingToRequest(record: AccountingRecord): RadiusRequest {
  const action = record.action.toLowerCase();
  const type: RadiusRequest["type"] =
    action.includes("account") || action.includes("session") || action.includes("interim")
      ? "accounting"
      : "authentication";
  let result: string;
  if (type === "accounting") {
    result = action.includes("start")
      ? "Start"
      : action.includes("stop")
        ? "Stop"
        : record.result === "success"
          ? "Start"
          : record.result;
  } else {
    result =
      record.result === "success"
        ? "Access-Accept"
        : record.result === "denied"
          ? "Access-Reject"
          : record.result;
  }
  return {
    id: record.id,
    type,
    client: record.client,
    user: record.username,
    result,
    timestamp: record.startedAt,
  };
}

export function RadiusDashboardPage() {
  const [health, setHealth] = useState<HealthEntry[]>([]);
  const [config, setConfig] = useState<RadiusConfig | null>(null);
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
      api.getRadiusConfig(),
      api.listRadiusClients(),
      api.listRadiusAccounting(),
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

  const radius = health.find((h) => h.service.toLowerCase().includes("radius"));
  const state = radius?.state ?? "unavailable";
  const unavailable = <Badge tone="muted">Unavailable</Badge>;
  const requests = isDesignPreview
    ? PREVIEW_REQUESTS
    : accounting.map(accountingToRequest);
  const successCount = accounting.filter((r) => r.result === "success").length;
  const failedCount = accounting.filter((r) => r.result === "failure").length;
  const deniedCount = accounting.filter((r) => r.result === "denied").length;

  return (
    <AaaWorkspace active="radius" view="overview">
      <PageHeader drawingNo="MOL-RD-001"
        title="RADIUS"
        description="Molecule's own RADIUS service: authentication and accounting for network devices and network access."
        actions={<Button onClick={() => void load()}>Refresh</Button>}
      />
      <p className="form-note" style={{ marginTop: 0, marginBottom: 16 }}>
        TACACS+ and RADIUS are separate subsystems in Molecule. They share no sessions, clients, or accounting state.
        RADIUS runs over UDP by default; RadSec (RADIUS over TLS) is a separate transport and is not interchangeable with plain UDP RADIUS.
        The RADIUS protocol server is not implemented in this phase, so no live requests are answered — the figures
        below come from the stored configuration, the registered clients, and the accounting records the engine has
        recorded. Nothing is simulated.
      </p>
      {loading ? (
        <LoadingState label="Loading RADIUS status…" />
      ) : error !== null ? (
        error.code === "PERMISSION_DENIED" ? (
          <ErrorState
            title="You do not have permission to view RADIUS status"
            description="Your account is not allowed to read RADIUS service data. Ask an administrator to grant the required permission."
            onRetry={() => void load()}
          />
        ) : (
          <ErrorState
            title="Could not load RADIUS status"
            description="RADIUS status could not be loaded from the local backend."
            onRetry={() => void load()}
          />
        )
      ) : (
        <>
          {!backendAvailable ? (
            <Card title="Backend unavailable">
              <p>
                The RADIUS service is not configured. It starts with the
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
                <dt>Authentication port</dt>
                <dd>{config ? String(config.authPort) : sourceError.config ? "Unavailable" : "Not configured"}</dd>
                <dt>Accounting port</dt>
                <dd>{config ? String(config.accountingPort) : sourceError.config ? "Unavailable" : "Not configured"}</dd>
                <dt>Transport</dt>
                <dd>UDP RADIUS (RadSec not configured)</dd>
                <dt>Detail</dt>
                <dd>{radius?.detail ?? "Unavailable — no service health entry was returned."}</dd>
                <dt>Last check</dt>
                <dd>
                  {radius?.lastCheckedAt
                    ? new Date(radius.lastCheckedAt).toLocaleString()
                    : "Not recorded"}
                </dd>
              </dl>
            </Card>
            <AaaSecondary title="Transport security">
              <dl className="kv-list">
                <dt>UDP RADIUS</dt>
                <dd>Default transport. The shared secret protects only the password attribute — it is not end-to-end encryption, and other attributes travel in the clear.</dd>
                <dt>RadSec</dt>
                <dd>RADIUS over TLS: a separate transport that encrypts the whole exchange. Not interchangeable with plain UDP RADIUS, and not configured here.</dd>
                <dt>EAP / 802.1X</dt>
                <dd><Badge tone="muted">Not implemented</Badge> — no EAP or 802.1X controls are exposed.</dd>
              </dl>
            </AaaSecondary>
            <Card title="Registered clients">
              {sourceError.clients && !isDesignPreview ? (
                <p className="form-note" role="status">Registered clients unavailable — the client registry failed to load; this is not a count of zero.</p>
              ) : clientCount === 0 && !isDesignPreview ? (
                <EmptyState
                  title="No clients registered"
                  description="No devices have been registered as RADIUS clients. See Device clients to register a device."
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

          <section className="readings" aria-label="RADIUS readings">
            <div className="readings-head">
              <h2 className="readings-title">Readings — RADIUS</h2>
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
                title="RADIUS requests unavailable"
                description="Accounting records failed to load, so recent requests are unavailable — this is not an empty history."
              />
            ) : requests.length === 0 && !isDesignPreview ? (
              <EmptyState
                title="No RADIUS requests recorded"
                description="Authentication and accounting requests will appear here once the RADIUS service is running. Nothing is simulated."
              />
            ) : (
              <DataTable<RadiusRequest>
                columns={REQUEST_COLUMNS}
                rows={requests}
                rowKey={(row) => row.id}
                searchPlaceholder="Search requests"
                searchText={(row) => `${row.type} ${row.client} ${row.user} ${row.result}`}
                emptyTitle="No RADIUS requests recorded"
                emptyDescription="Authentication and accounting requests will appear here once the RADIUS service is running."
                filters={[
                  {
                    key: "type",
                    label: "Type",
                    options: ["authentication", "accounting"],
                    getValue: (row) => row.type,
                  },
                  {
                    key: "result",
                    label: "Result",
                    options: ["Access-Accept", "Access-Reject", "Start", "Stop"],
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
