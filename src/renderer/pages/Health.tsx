import { useCallback, useEffect, useRef, useState } from "react";
import { Badge, Button, Card, PageHeader } from "../components/primitives";
import { EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { useToast } from "../lib/toast";
import { getApi, getApiTransport, isDesignPreview } from "../lib/api";
import type { ApiError, ApiResult, HealthEntry } from "../../shared/ipc";
import {
  HealthSecondary,
  HealthStaleBanner,
  HealthWorkspace,
  safeHealthError,
} from "./HealthWorkspace";

/**
 * Fixed service rows (spec §20), workspace #73. Bridge health
 * entries are matched by name; a service with no entry is
 * unknown — never healthy, never proven not configured, never
 * invented. Configured is not running (TACACS+/RADIUS protocol
 * servers are not implemented). Each source (status, health)
 * loads independently: a failed refresh keeps last-good data
 * labelled stale, a failed first load is unavailable — never
 * empty or zero. Unknown states stay unknown. Raw engine
 * error messages are never rendered. Restart engine is the
 * only lifecycle action; per-service restart/stop are not
 * owned by this UI.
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
  return Number.isNaN(date.getTime()) ? "Unknown date" : date.toLocaleString();
}

/**
 * Design-preview-only health rows, for demonstrating table search, sort
 * and filtering. Synthetic data, used ONLY when VITE_DESIGN_PREVIEW=1.
 * The default build shows only what the bridge reports.
 */
const PREVIEW_HEALTH: HealthEntry[] = [
  { service: "Rust AAA engine (preview)", state: "running", detail: "Healthy", lastCheckedAt: "2026-12-01T00:41:00.000Z" },
  { service: "TACACS+ service (preview)", state: "not-implemented", detail: "Protocol server not implemented — preview row", lastCheckedAt: "2026-12-01T00:41:00.000Z" },
  { service: "RADIUS service (preview)", state: "not-implemented", detail: "Protocol server not implemented — preview row", lastCheckedAt: "2026-12-01T00:40:00.000Z" },
  { service: "Local database (SQLite) (preview)", state: "running", detail: "Healthy", lastCheckedAt: "2026-12-01T00:41:00.000Z" },
  { service: "Secret storage (preview)", state: "running", detail: "OS credential store reachable", lastCheckedAt: "2026-12-01T00:41:00.000Z" },
  { service: "IPC bridge (preview)", state: "running", detail: "Healthy", lastCheckedAt: "2026-12-01T00:41:00.000Z" },
];

const KNOWN_STATES = new Set([
  "running",
  "stopped",
  "degraded",
  "unavailable",
  "not-configured",
  "not-implemented",
]);

export function healthStateLabel(state: string): string {
  if (!KNOWN_STATES.has(state)) return "Unknown state";
  return state
    .split("-")
    .map((w) => w.charAt(0).toUpperCase() + w.slice(1))
    .join(" ");
}

function HealthStateBadge({ state }: { state: string }) {
  const tone =
    state === "running"
      ? "ok"
      : state === "degraded" || !KNOWN_STATES.has(state)
        ? "warning"
        : state === "stopped" || state === "unavailable"
          ? "danger"
          : "muted";
  return <Badge tone={tone}>{healthStateLabel(state)}</Badge>;
}

interface Source<T> {
  data: T | null;
  error: ApiError | null;
  staleSince: string | null;
  hasLoaded: boolean;
  loadedAt: string | null;
}

const emptySource = <T,>(): Source<T> => ({
  data: null,
  error: null,
  staleSince: null,
  hasLoaded: false,
  loadedAt: null,
});

const INVALID: ApiError = { code: "UNKNOWN", message: "Invalid health response" };

function applySource<T>(
  prev: Source<T>,
  res: ApiResult<any> | null,
  valid: (data: any) => data is T,
): Source<T> {
  if (res?.ok && valid(res.data)) {
    return {
      data: res.data,
      error: null,
      staleSince: null,
      hasLoaded: true,
      loadedAt: new Date().toLocaleString(),
    };
  }
  const error = res && !res.ok ? res.error : INVALID;
  if (prev.hasLoaded) {
    return { ...prev, error, staleSince: prev.loadedAt };
  }
  return { ...prev, error };
}

const isRecord = (d: any): d is Record<string, any> =>
  typeof d === "object" && d !== null && !Array.isArray(d);
const isArray = (d: any): d is any[] => Array.isArray(d);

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
    render: (row) => <HealthStateBadge state={row.state} />,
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
  const [status, setStatus] = useState<Source<Record<string, any>>>(emptySource);
  const [health, setHealth] = useState<Source<HealthEntry[]>>(emptySource);
  const [loading, setLoading] = useState(true);
  const [restarting, setRestarting] = useState(false);
  const ticketRef = useRef(0);

  const load = useCallback(async () => {
    const ticket = ++ticketRef.current;
    setLoading(true);
    const api = getApi();
    const [statusRes, healthRes] = await Promise.all([
      api.getStatus(),
      api.listHealth(),
    ]);
    if (ticket !== ticketRef.current) return;
    setStatus((prev) => applySource(prev, statusRes, isRecord));
    setHealth((prev) => applySource(prev, healthRes, isArray));
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const appVersion =
    typeof status.data?.appVersion === "string" ? status.data.appVersion : null;
  const backendAvailable = status.data?.backendAvailable === true;
  const healthRows = isDesignPreview ? PREVIEW_HEALTH : (health.data ?? []);
  const stale = [
    ...(status.staleSince
      ? [{ label: "instance status", since: status.staleSince }]
      : []),
    ...(health.staleSince
      ? [{ label: "reported health", since: health.staleSince }]
      : []),
  ];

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

  const restartEngine = async () => {
    if (isDesignPreview || restarting) return;
    setRestarting(true);
    const res = await getApi().restartEngine();
    setRestarting(false);
    if (!res.ok) {
      notify("error", safeHealthError(res.error));
      return;
    }
    notify("success", "Engine restarted — refreshing reported health.");
    await load();
  };

  return (
    <HealthWorkspace>
      <PageHeader drawingNo="MOL-HE-001"
        title="Service Health"
        description={`Service health for the local Molecule instance${appVersion ? ` (app version ${appVersion})` : ""}. Configured is not running.`}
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
            <Button disabled={loading} onClick={() => void load()}>
              {loading ? "Refreshing…" : "Refresh"}
            </Button>
          </>
        }
      />
      <HealthStaleBanner stale={stale} />
      {loading && !health.hasLoaded && !status.hasLoaded ? (
        <LoadingState label="Loading health…" />
      ) : (
        <>
          {status.error && !status.hasLoaded ? (
            <ErrorState
              title="Instance status unavailable"
              description="Instance status could not be loaded — that is unavailable, not a healthy or empty reading."
              details={safeHealthError(status.error)}
              onRetry={() => void load()}
            />
          ) : status.hasLoaded && !backendAvailable && !isDesignPreview ? (
            <Card title="Backend unavailable">
              <p>
                The Rust AAA engine is reported unavailable, so
                engine-produced health entries cannot be current.
                Anything shown below is last-good or unavailable —
                never healthy by default.
              </p>
              <p className="form-note">
                Safe recovery: restart the Rust AAA engine, then
                refresh this page.
              </p>
              <Button variant="primary" disabled={loading} onClick={() => void load()}>
                Refresh
              </Button>
            </Card>
          ) : null}

          {health.error && !health.hasLoaded && !isDesignPreview ? (
            health.error.code === "PERMISSION_DENIED" ? (
              <ErrorState
                title="You do not have permission to view service health"
                description="Your account is not allowed to read health data. Ask an administrator to grant the required permission."
                details={safeHealthError(health.error)}
                onRetry={() => void load()}
              />
            ) : (
              <ErrorState
                title="Reported health unavailable"
                description="Health data could not be loaded from the local backend — unavailable, not an empty or healthy reading."
                details={safeHealthError(health.error)}
                onRetry={() => void load()}
              />
            )
          ) : (
            <Card title="Reported health">
              {isDesignPreview ? (
                <div className="preview-banner" role="note">
                  Design preview data — not real operational data
                </div>
              ) : null}
              <p className="form-note">
                Entries exactly as the engine reports them. “Last
                check” is when the health response was constructed,
                not a probe time or uptime. Unknown states stay
                unknown.
              </p>
              {healthRows.length === 0 && health.hasLoaded && !isDesignPreview ? (
                <EmptyState
                  title="No health entries returned"
                  description="The backend returned no health entries. That is not proof any service is healthy or not configured."
                />
              ) : (
                <DataTable<HealthEntry>
                  columns={HEALTH_COLUMNS}
                  rows={healthRows}
                  rowKey={(row) => row.service}
                  searchPlaceholder="Search services"
                  searchText={(row) => `${row.service} ${row.state} ${row.detail}`}
                  emptyTitle="No health entries returned"
                  emptyDescription="The backend returned no health entries."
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
          )}

          <HealthSecondary title="Known services — what is and is not running" defaultOpen>
            <div className="card-grid">
              {KNOWN_SERVICES.map((service) => {
                const entry = findHealth(healthRows, service.match);
                const state =
                  service.match === "IPC"
                    ? bridgePresent
                      ? "running"
                      : "unavailable"
                    : (entry?.state ?? "unknown");
                const detail =
                  service.match === "IPC"
                    ? bridgeDetail
                    : (entry?.detail ??
                      "No health entry was returned for this service — state unknown, not healthy and not proven not configured.");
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
                      <HealthStateBadge state={state} />
                    </p>
                    <p className="form-note">
                      {service.match === "IPC" && transport === "web"
                        ? "Web bridge between the renderer and the web server, which forwards calls to the Rust engine."
                        : service.note}
                    </p>
                    <dl className="kv-list">
                      <dt>Detail</dt>
                      <dd>{detail}</dd>
                      <dt>Response time</dt>
                      <dd>{entry ? formatTimestamp(entry.lastCheckedAt) : "Not recorded"}</dd>
                    </dl>
                    <p className="form-note" style={{ marginBottom: 0 }}>
                      Per-service restart and stop are unavailable:
                      this UI does not manage service lifecycle, and
                      a restart here would be fake.{" "}
                      <Badge tone="muted">Not managed here</Badge>
                    </p>
                  </Card>
                );
              })}
            </div>
          </HealthSecondary>

          <HealthSecondary title="What these readings do and do not prove">
            <p>
              A “running” entry is the engine's own report at
              response time, not an independent probe of the
              service. TACACS+ and RADIUS entries report
              not-implemented however they are configured —
              configured is not running, and no live protocol
              requests are answered. A missing entry, an unknown
              state, or a failed load is never healthy, empty,
              or zero.
            </p>
          </HealthSecondary>
        </>
      )}
    </HealthWorkspace>
  );
}
