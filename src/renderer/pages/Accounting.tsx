import { useCallback, useEffect, useMemo, useState } from "react";
import { Badge, Button, Card, PageHeader, Tabs } from "../components/primitives";
import { ErrorState, LoadingState, Skeleton } from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import type { AccountingRecord, ApiError } from "../../shared/ipc";
import { ObservabilitySecondary, ObservabilityStaleBanner, ObservabilityWorkspace, useObservabilityLoad } from "./ObservabilityWorkspace";

type Protocol = "tacacs" | "radius";

const PREVIEW_ACCOUNTING: AccountingRecord[] = [
  {
    id: "acct-pv-0001",
    service: "tacacs",
    startedAt: "2026-11-30T09:14:05Z",
    stoppedAt: "2026-11-30T09:15:40Z",
    username: "preview-neteng-1",
    client: "preview-switch-01",
    action: "session start",
    result: "success",
  },
  {
    id: "acct-pv-0002",
    service: "tacacs",
    startedAt: "2026-11-30T09:15:40Z",
    stoppedAt: null,
    username: "preview-neteng-1",
    client: "preview-switch-01",
    action: "command: show running-config",
    result: "success",
  },
  {
    id: "acct-pv-0003",
    service: "tacacs",
    startedAt: "2026-11-30T09:16:02Z",
    stoppedAt: null,
    username: "preview-neteng-2",
    client: "preview-router-01",
    action: "command: configure terminal",
    result: "denied",
  },
  {
    id: "acct-pv-0004",
    service: "tacacs",
    startedAt: "2026-11-30T09:20:11Z",
    stoppedAt: "2026-11-30T09:22:00Z",
    username: "preview-neteng-1",
    client: "preview-switch-01",
    action: "session stop",
    result: "success",
  },
  {
    id: "acct-pv-0005",
    service: "radius",
    startedAt: "2026-11-30T08:52:10Z",
    stoppedAt: "2026-11-30T08:55:00Z",
    username: "preview-neteng-1",
    client: "preview-vpn-gateway-01",
    action: "session start",
    result: "success",
  },
  {
    id: "acct-pv-0006",
    service: "radius",
    startedAt: "2026-11-30T08:55:00Z",
    stoppedAt: null,
    username: "preview-neteng-1",
    client: "preview-vpn-gateway-01",
    action: "interim update",
    result: "success",
  },
  {
    id: "acct-pv-0007",
    service: "radius",
    startedAt: "2026-11-30T09:40:33Z",
    stoppedAt: null,
    username: "preview-neteng-2",
    client: "preview-wifi-controller-01",
    action: "session start",
    result: "failure",
  },
  {
    id: "acct-pv-0008",
    service: "radius",
    startedAt: "2026-11-30T09:41:05Z",
    stoppedAt: "2026-11-30T09:42:00Z",
    username: "preview-neteng-2",
    client: "preview-wifi-controller-01",
    action: "session stop",
    result: "success",
  },
];

const TABS = [
  { id: "tacacs", label: "TACACS+ accounting" },
  { id: "radius", label: "RADIUS accounting" },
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

export function AccountingPage() {
  const { notify } = useToast();
  const [active, setActive] = useState("tacacs");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [backendAvailable, setBackendAvailable] = useState(true);
  const [serviceDetail, setServiceDetail] = useState<string | null>(null);

  const [realRows, setRealRows] = useState<AccountingRecord[]>([]);
  const loadState = useObservabilityLoad();

  const load = useCallback(async () => {
    const ticket = loadState.begin();
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, healthRes, accountingRes] = await Promise.all([
      api.getStatus(),
      api.listHealth(),
      active === "tacacs" ? api.listTacacsAccounting() : api.listRadiusAccounting(),
    ]);
    const failure = !statusRes.ok ? statusRes.error : !healthRes.ok ? healthRes.error : !accountingRes.ok ? accountingRes.error : null;
    if (failure) {
      if (!loadState.fail(ticket)) setError(failure);
    } else if (statusRes.ok && healthRes.ok && accountingRes.ok && loadState.succeed(ticket)) {
      setBackendAvailable(statusRes.data.backendAvailable);
      {
        const needle = active === "tacacs" ? "TACACS" : "RADIUS";
        const entry = healthRes.data.find((h) =>
          h.service.toUpperCase().includes(needle),
        );
        setServiceDetail(entry ? entry.detail : null);
        setRealRows(accountingRes.data);
      }
    }
    setLoading(false);
  }, [active]);

  useEffect(() => {
    void load();
  }, [load]);

  const isTacacs = active === "tacacs";
  const protocol: Protocol = isTacacs ? "tacacs" : "radius";
  const rows = isDesignPreview
    ? PREVIEW_ACCOUNTING.filter((r) => r.service === protocol)
    : realRows;

  const clientOptions = useMemo(
    () => [...new Set(rows.map((r) => r.client))].sort(),
    [rows],
  );

  const exportRows = () => {
    downloadCsv(
      `${protocol}-accounting-export.csv`,
      ["startedAt", "stoppedAt", "user", "client", "action", "result"],
      rows.map((r) => [r.startedAt, r.stoppedAt ?? "", r.username, r.client, r.action, r.result]),
    );
    notify(
      "success",
      isDesignPreview
        ? "Preview only — exported the design-preview rows, not real accounting data"
        : `Exported ${rows.length} accounting record(s) as CSV.`,
    );
  };

  const columns: Column<AccountingRecord>[] = [
    {
      key: "startedAt",
      header: "Started",
      sortable: true,
      sortValue: (r) => r.startedAt,
      render: (r) => formatDate(r.startedAt),
    },
    {
      key: "stoppedAt",
      header: "Stopped",
      hideable: true,
      render: (r) => (r.stoppedAt ? formatDate(r.stoppedAt) : "—"),
    },
    {
      key: "user",
      header: "User",
      sortable: true,
      sortValue: (r) => r.username,
      render: (r) => <span className="mono">{r.username}</span>,
    },
    { key: "client", header: "Client", render: (r) => r.client },
    { key: "action", header: "Action", render: (r) => r.action },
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
  ];

  return (
    <ObservabilityWorkspace active="accounting">
    <div>
      <PageHeader drawingNo="MOL-AC-001"
        title="Accounting"
        description="Accounting records from Molecule's TACACS+ and RADIUS services."
        actions={
          <Button
            disabled={rows.length === 0 || loading || !!loadState.staleSince}
            title={
              isDesignPreview
                ? "Download the preview rows as CSV"
                : "Download the currently listed accounting records as CSV"
            }
            onClick={exportRows}
          >
            Export
          </Button>
        }
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <Tabs tabs={TABS} active={active} onChange={(next) => { loadState.reset(); setRealRows([]); setActive(next); }} />
      <ObservabilitySecondary title={isTacacs ? "About TACACS+ accounting" : "About RADIUS accounting"}>
        <Card title={isTacacs ? "About TACACS+ accounting" : "About RADIUS accounting"}>
          <p style={{ marginTop: 0, lineHeight: 1.6 }}>
            {isTacacs
              ? "TACACS+ accounting records session starts and stops, command execution, and authorization events per device session. Records are produced by Molecule's TACACS+ service and stored by the Rust AAA engine."
              : "RADIUS accounting records session starts, interim updates, and stops reported by NAS clients. Records are produced by Molecule's RADIUS service and stored by the Rust AAA engine."}
          </p>
          <p className="form-note" style={{ marginBottom: 0 }}>
            Accounting data is retained by the backend according to the
            retention policy. TACACS+/RADIUS protocol servers are not
            implemented in Phase C, so no live accounting is produced yet —
            records appear only when the engine records them.
            {serviceDetail ? ` Service status: ${serviceDetail}.` : ""}
          </p>
        </Card>
      </ObservabilitySecondary>
      {loading && !loadState.staleSince && realRows.length === 0 ? (
        <>
          <LoadingState label="Loading accounting records…" />
          <Skeleton lines={4} label="Loading accounting records" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view accounting records"
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "Accounting is unavailable"
                : "Could not load accounting records"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account is not allowed to list accounting records. Ask an administrator for access."
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "Accounting records could not be loaded because the AAA engine is unavailable. It may have stopped — use Restart engine on the Service Health page and try again."
                : "Accounting records could not be loaded."
          }
          onRetry={() => void load()}
        />
      ) : (
        <>
          {!isDesignPreview && !backendAvailable ? (
            <p className="form-note" role="note">
              The Rust AAA engine is unavailable, so no accounting records
              exist yet. Install and configure the engine and start the{" "}
              {isTacacs ? "TACACS+" : "RADIUS"} service to record accounting;
              you can check service status on the Health page.
            </p>
          ) : null}
          <ObservabilityStaleBanner staleSince={loadState.staleSince} />
          <DataTable<AccountingRecord>
            columns={columns}
            rows={rows}
            rowKey={(r) => r.id}
            searchPlaceholder={
              isTacacs ? "Search TACACS+ accounting" : "Search RADIUS accounting"
            }
            searchText={(r) => `${r.username} ${r.client} ${r.action} ${r.result}`}
            emptyTitle={
              isTacacs
                ? "No TACACS+ accounting records"
                : "No RADIUS accounting records"
            }
            emptyDescription={
              isTacacs
                ? "No TACACS+ accounting records have been recorded. Records appear once the TACACS+ service is running."
                : "No RADIUS accounting records have been recorded. Records appear once the RADIUS service is running."
            }
            filters={[
              {
                key: "result",
                label: "Result",
                options: ["success", "failure", "denied"],
                getValue: (r) => r.result,
              },
              {
                key: "client",
                label: "Client",
                options: clientOptions,
                getValue: (r) => r.client,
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
