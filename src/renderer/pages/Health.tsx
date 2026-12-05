import { useCallback, useEffect, useState } from "react";
import { Badge, Button, Card, PageHeader, ServiceStateBadge } from "../components/primitives";
import { EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { useToast } from "../lib/toast";
import { getApi, getApiTransport, isDesignPreview } from "../lib/api";
import type { ApiError, HealthEntry } from "../../shared/ipc";

/**
 * Fixed service rows (spec §20). Bridge health entries are matched by
 * name; a service with no entry is shown as not-configured, never
 * invented. Restart/stop are lifecycle operations the UI does not own,
 * so they are offered only as disabled buttons with an explanation.
 */
const KNOWN_SERVICES: { name: string; match: string; note: string }[] = [
  { name: "Rust AAA engine", match: "engine", note: "Authoritative AAA: authentication, authorization, policy and accounting." },
  { name: "SQLite", match: "database", note: "Local persistence, managed by the engine once installed." },
  { name: "Secret storage (OS credential store)", match: "secret", note: "Secrets are held by the OS credential store via the engine, or in a 0600 key file when no credential store is available (reported as degraded)." },
  { name: "TACACS+ service", match: "tacacs", note: "Protocol server not implemented in this phase — configuration and client registry only." },
  { name: "RADIUS service", match: "radius", note: "Protocol server not implemented in this phase — configuration and client registry only." },
  { name: "IPC bridge", match: "IPC", note: "Preload bridge between the renderer and the main process." },
];

function findHealth(health: HealthEntry[], needle: string): HealthEntry | undefined {
  return health.find((h) => h.service.toLowerCase().includes(needle.toLowerCase()));
}

function formatTimestamp(timestamp: string | null): string {
  if (timestamp === null) return "Not recorded";
  const date = new Date(timestamp);
  return Number.isNaN(date.getTime()) ? timestamp : date.toLocaleString();
}

/**
 * Design-preview-only health rows, for demonstrating table search, sort
 * and filtering. Synthetic data, used ONLY when VITE_DESIGN_PREVIEW=1.
 * The default build shows only what the bridge reports.
 */
const PREVIEW_HEALTH: HealthEntry[] = [
  { service: "Rust AAA engine (preview)", state: "running", detail: "Healthy", lastCheckedAt: "2026-12-01T00:41:00.000Z" },
  { service: "TACACS+ service (preview)", state: "running", detail: "Listening", lastCheckedAt: "2026-12-01T00:41:00.000Z" },
  { service: "RADIUS service (preview)", state: "degraded", detail: "High reject rate in the last hour", lastCheckedAt: "2026-12-01T00:40:00.000Z" },
  { service: "Local database (SQLite) (preview)", state: "running", detail: "Healthy", lastCheckedAt: "2026-12-01T00:41:00.000Z" },
  { service: "Secret storage (preview)", state: "running", detail: "OS credential store reachable", lastCheckedAt: "2026-12-01T00:41:00.000Z" },
  { service: "IPC bridge (preview)", state: "running", detail: "Healthy", lastCheckedAt: "2026-12-01T00:41:00.000Z" },
];

const HEALTH_COLUMNS: Column<HealthEntry>[] = [
  {
    key: "service",
    header: "Service",
    render: (row) => row.service,
    sortable: true,
    sortValue: (row) => row.service,
  },
  {
    key: "state",
    header: "State",
    render: (row) => <ServiceStateBadge state={row.state} />,
    sortable: true,
    sortValue: (row) => row.state,
  },
  { key: "detail", header: "Detail", render: (row) => row.detail },
  {
    key: "lastChecked",
    header: "Last check",
    render: (row) => formatTimestamp(row.lastCheckedAt),
    sortable: true,
    sortValue: (row) => row.lastCheckedAt ?? "",
  },
];

export function HealthPage() {
  const { notify } = useToast();
  const [health, setHealth] = useState<HealthEntry[]>([]);
  const [appVersion, setAppVersion] = useState<string | null>(null);
  const [backendAvailable, setBackendAvailable] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [restarting, setRestarting] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, healthRes] = await Promise.all([
      api.getStatus(),
      api.listHealth(),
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
    setAppVersion(statusRes.data.appVersion);
    setBackendAvailable(statusRes.data.backendAvailable);
    setHealth(healthRes.data);
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  // The bridge card is synthetic (no engine health entry exists for
  // it): its state is which transport backs the API. In a plain
  // browser the web bridge is live, so the card must not claim the
  // renderer is "outside Electron" with no backend.
  const transport = getApiTransport();
  const bridgePresent = transport !== "preview";
  const bridgeDetail =
    transport === "electron"
      ? "Running — preload bridge active"
      : transport === "web"
        ? "Running — web bridge active (same-origin /api/rpc)"
        : "Unavailable — running outside Electron";
  const healthRows = isDesignPreview ? PREVIEW_HEALTH : health;

  const restartEngine = async () => {
    if (isDesignPreview) return;
    setRestarting(true);
    const res = await getApi().restartEngine();
    setRestarting(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify("success", "Engine restarted.");
    await load();
  };

  return (
    <div>
      <PageHeader drawingNo="MOL-HE-001"
        title="Health"
        description={`Service health for the local Molecule instance${appVersion ? ` (version ${appVersion})` : ""}.`}
        actions={
          <>
            <Button
              variant="secondary"
              disabled={isDesignPreview || restarting}
              title={isDesignPreview ? "No engine is running in design preview mode." : "Stop and start the AAA engine sidecar again."}
              loading={restarting}
              onClick={() => void restartEngine()}
            >
              {restarting ? "Restarting…" : "Restart engine"}
            </Button>{" "}
            <Button onClick={() => void load()}>Refresh</Button>
          </>
        }
      />
      {loading ? (
        <LoadingState label="Loading health…" />
      ) : error !== null ? (
        error.code === "PERMISSION_DENIED" ? (
          <ErrorState
            title="You do not have permission to view service health"
            description="Your account is not allowed to read health data. Ask an administrator to grant the required permission."
            details={error.message}
            onRetry={() => void load()}
          />
        ) : (
          <ErrorState
            title="Could not load health"
            description="Health data could not be loaded from the local backend."
            details={error.message}
            onRetry={() => void load()}
          />
        )
      ) : (
        <>
          {!backendAvailable ? (
            <Card title="Backend unavailable">
              <p>
                The Rust AAA engine is unavailable, so the services below
                are reported as not configured or unavailable. Health entries
                are produced by the engine once it is running.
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

          <Card title="Reported health">
            {isDesignPreview ? (
              <div className="preview-banner" role="note">
                Design preview data — not real operational data
              </div>
            ) : null}
            {healthRows.length === 0 && !isDesignPreview ? (
              <EmptyState
                title="No health data recorded yet"
                description="The backend reports no health entries. Health entries are produced by the Rust AAA engine."
              />
            ) : (
              <DataTable<HealthEntry>
                columns={HEALTH_COLUMNS}
                rows={healthRows}
                rowKey={(row) => row.service}
                searchPlaceholder="Search services"
                searchText={(row) => `${row.service} ${row.state} ${row.detail}`}
                emptyTitle="No health data recorded yet"
                emptyDescription="The backend reports no health entries."
                filters={[
                  {
                    key: "state",
                    label: "State",
                    options: ["running", "stopped", "degraded", "unavailable", "not-configured", "not-implemented"],
                    getValue: (row) => row.state,
                  },
                ]}
              />
            )}
          </Card>

          <div className="card-grid" style={{ marginTop: 20 }}>
            {KNOWN_SERVICES.map((service) => {
              const entry = findHealth(health, service.match);
              // The IPC bridge has no health entry from the backend; its
              // state is whether the preload bridge is present.
              const state =
                service.match === "IPC"
                  ? bridgePresent
                    ? "running"
                    : "unavailable"
                  : (entry?.state ?? "not-configured");
              const detail =
                service.match === "IPC"
                  ? bridgeDetail
                  : (entry?.detail ?? "Not installed yet. All privileged operations are unavailable.");
              return (
                <Card
                  key={service.name}
                  title={
                    service.match === "IPC" && transport === "web"
                      ? "Web bridge"
                      : service.name
                  }
                >
                  <p>
                    <ServiceStateBadge state={state} />
                  </p>
                  <p className="form-note">
                    {service.match === "IPC" && transport === "web"
                      ? "Web bridge between the renderer and the web server, which forwards calls to the Rust engine."
                      : service.note}
                  </p>
                  <dl className="kv-list">
                    <dt>Detail</dt>
                    <dd>{detail}</dd>
                    <dt>Last check</dt>
                    <dd>{entry ? formatTimestamp(entry.lastCheckedAt) : "Not recorded"}</dd>
                    <dt>Version</dt>
                    <dd>{appVersion ?? "Not recorded"}</dd>
                  </dl>
                  <p style={{ marginBottom: 8 }}>
                    <Button disabled title="Restarting a service is not supported by the UI — service lifecycle is managed outside Molecule">
                      Restart
                    </Button>{" "}
                    <Button disabled title="Stopping a service is not supported by the UI — service lifecycle is managed outside Molecule">
                      Stop
                    </Button>
                  </p>
                  <p className="form-note" style={{ marginBottom: 0 }}>
                    Restart and stop are unavailable: the UI does not manage
                    service lifecycle, and a restart here would be fake.{" "}
                    <Badge tone="muted">Not configured</Badge>
                  </p>
                </Card>
              );
            })}
          </div>
        </>
      )}
    </div>
  );
}
