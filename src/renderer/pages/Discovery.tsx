import { useCallback, useEffect, useState } from "react";
import { Badge, Button, Card, PageHeader, Select, TextField } from "../components/primitives";
import { ConfirmDialog, EmptyState, ErrorState } from "../components/feedback";
import { getApi, hasPermission } from "../lib/api";
import { useToast } from "../lib/toast";

/**
 * #105 Subnet Discovery (bulk): scan CIDR(s) up to /22 total per
 * call — the GUI queues larger ranges as multiple /24 scans with
 * progress — then select-all bulk import as CI + Relay endpoint
 * (+ shared credential profile by vault reference, + SoT draft
 * device). CSV import (ip,hostname,vendor) for 100+ devices.
 * TCP connect only, no login attempts. Engine enforces caps,
 * confirm, public-range confirm, metadata/link-local refusal.
 */
type Row = Record<string, any>;
const api = () => getApi() as any;
const call = (name: string, req?: any) => api()[name](req ?? {});
const items = (res: any): Row[] => (res?.ok ? (res.data?.items ?? res.data ?? []) : []);

export function DiscoveryPage() {
  const toast = useToast();
  const canWrite = hasPermission("discovery:write");
  const [cidrsText, setCidrsText] = useState("10.20.4.0/24");
  const [confirmPublic, setConfirmPublic] = useState(false);
  const [results, setResults] = useState<Row[]>([]);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [progress, setProgress] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [sites, setSites] = useState<Row[]>([]);
  const [siteId, setSiteId] = useState("");
  const [secrets, setSecrets] = useState<Row[]>([]);
  const [secretRef, setSecretRef] = useState("");
  const [credUser, setCredUser] = useState("");
  const [transport, setTransport] = useState("ssh");
  const [csv, setCsv] = useState("ip,hostname,vendor\n");
  const [pending, setPending] = useState<null | "scan" | "import" | "csv">(null);
  const [lastImport, setLastImport] = useState<Row | null>(null);

  const load = useCallback(async () => {
    const [s, sec] = await Promise.all([
      call("sotSiteList", { limit: 200 }).catch(() => null),
      call("vaultSecretsList", { limit: 200 }).catch(() => null),
    ]);
    if (s?.ok) { setSites(items(s)); setSiteId((c) => c || (items(s)[0]?.id ?? "")); }
    if (sec?.ok) setSecrets(items(sec));
  }, []);
  useEffect(() => { void load(); }, [load]);

  const scan = async () => {
    const cidrs = cidrsText.split(/[\s,]+/).map((x) => x.trim()).filter(Boolean);
    if (!cidrs.length) { setError("Enter at least one CIDR, e.g. 10.20.4.0/24"); return; }
    setBusy(true); setError(""); setResults([]); setSelected(new Set());
    const all: Row[] = [];
    // Queue: one CIDR per call so progress is visible for 100+ hosts.
    for (let i = 0; i < cidrs.length; i++) {
      setProgress(`Scanning ${cidrs[i]} (${i + 1}/${cidrs.length})…`);
      const res = await call("discoverySubnetScan", { cidrs: [cidrs[i]], confirm: true, confirmPublic });
      if (!res.ok) { setError(res.error?.message ?? "scan failed"); break; }
      all.push(...(res.data.results ?? []));
      setResults([...all]);
      setSelected(new Set(all.map((r) => r.ip)));
      setProgress(`Scanned ${i + 1}/${cidrs.length} ranges, found ${all.length} devices`);
    }
    setBusy(false);
  };

  const importOpts = () => ({
    confirm: true,
    ...(siteId ? { siteId } : {}),
    ...(secretRef ? { credentialSecretRef: secretRef, credentialUsername: credUser } : {}),
    transport,
  });

  const doImport = async () => {
    const devices = results.filter((r) => selected.has(r.ip));
    if (!devices.length) { setError("Select at least one device"); return; }
    setBusy(true); setError("");
    const res = await call("discoverySubnetImport", { devices, ...importOpts() });
    setBusy(false);
    if (!res.ok) { setError(res.error?.message ?? "import failed"); return; }
    setLastImport(res.data);
    toast.success(`Imported: ${res.data.ciCreated} CI, ${res.data.endpointCreated} endpoints, ${res.data.credentialCreated} credentials (${res.data.ciReused} already existed)`);
  };

  const doCsv = async () => {
    setBusy(true); setError("");
    const res = await call("discoveryCsvImport", { csv, ...importOpts() });
    setBusy(false);
    if (!res.ok) { setError(res.error?.message ?? "CSV import failed"); return; }
    setLastImport(res.data);
    toast.success(`CSV imported: ${res.data.ciCreated} CI, ${res.data.endpointCreated} endpoints (${res.data.ciReused} already existed)`);
  };

  const toggle = (ip: string) => setSelected((cur) => {
    const next = new Set(cur);
    if (next.has(ip)) next.delete(ip); else next.add(ip);
    return next;
  });

  return (
    <div>
      <PageHeader title="Discovery" description="Find devices on a subnet and import them in bulk — CI + Relay endpoint + shared credential, no per-device adding." />
      {error && <ErrorState title="Discovery error" description={error} />}
      <Card>
        <h3>1. Scan subnet</h3>
        <p>One CIDR per line, up to /22 per range (1024 hosts). Larger estate: add multiple /24 lines — they scan one by one with progress. TCP ports 22, 23, 80, 443, 830, 8728, 8729, 5985, 5986. No login attempts.</p>
        <textarea value={cidrsText} onChange={(e) => setCidrsText(e.target.value)} rows={3} style={{ width: "100%" }} aria-label="CIDRs" />
        <label><input type="checkbox" checked={confirmPublic} onChange={(e) => setConfirmPublic(e.target.checked)} /> Public range — I own / am authorized to scan it</label>
        <div>
          <Button disabled={!canWrite || busy} onClick={() => setPending("scan")}>Scan</Button>
          {progress && <span> {progress}</span>}
        </div>
        {!canWrite && <p>discovery:write required to scan/import.</p>}
      </Card>

      <Card>
        <h3>2. Import selected ({selected.size}/{results.length})</h3>
        <Select id="disc-site" label="SoT site (draft devices)" value={siteId}
          onChange={(e: any) => setSiteId(e.target.value)}
          options={[{ value: "", label: "— none —" }, ...sites.map((s) => ({ value: s.id, label: s.name }))]} />
        <Select id="disc-secret" label="Shared credential profile (vault secret)" value={secretRef}
          onChange={(e: any) => setSecretRef(e.target.value)}
          options={[{ value: "", label: "— none —" }, ...secrets.map((s) => ({ value: s.id, label: s.name ?? s.id }))]} />
        <TextField id="disc-cred-user" label="Credential username" value={credUser} onChange={(e: any) => setCredUser(e.target.value)} />{" "}
        <Select id="disc-transport" label="Transport" value={transport}
          onChange={(e: any) => setTransport(e.target.value)}
          options={[{value:"ssh",label:"ssh"},{value:"tcp-cli",label:"tcp-cli"},{value:"eapi",label:"eapi"}]} />
        <div>
          <Button disabled={!canWrite || busy || !selected.size} onClick={() => setPending("import")}>
            Import {selected.size} devices (CI + Relay endpoint)
          </Button>
        </div>
        {lastImport && <p>Last import: CI created {lastImport.ciCreated}, reused {lastImport.ciReused}; endpoints {lastImport.endpointCreated}/{lastImport.endpointReused}; credentials {lastImport.credentialCreated}; SoT {lastImport.sotCreated}; errors {(lastImport.errors ?? []).length}</p>}
        {results.length === 0 ? <EmptyState title="No scan results yet" description="Scan a subnet above." /> : (
          <table>
            <thead><tr>
              <th><input type="checkbox" aria-label="Select all"
                checked={selected.size === results.length}
                onChange={(e) => setSelected(e.target.checked ? new Set(results.map((r) => r.ip)) : new Set())} /></th>
              <th>IP</th><th>Hostname</th><th>Open ports</th><th>Guess</th>
            </tr></thead>
            <tbody>
              {results.map((r) => (
                <tr key={r.ip}>
                  <td><input type="checkbox" checked={selected.has(r.ip)} onChange={() => toggle(r.ip)} /></td>
                  <td>{r.ip}</td><td>{r.hostname || "—"}</td>
                  <td>{(r.openPorts ?? []).join(", ")}</td>
                  <td><Badge tone="muted">{r.guess}</Badge></td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </Card>

      <Card>
        <h3>Or import CSV (100+ devices)</h3>
        <p>Header <code>ip,hostname,vendor</code> — one device per row, same bulk import + credential profile above.</p>
        <textarea value={csv} onChange={(e) => setCsv(e.target.value)} rows={6} style={{ width: "100%" }} aria-label="CSV devices" />
        <div><Button disabled={!canWrite || busy} onClick={() => setPending("csv")}>Import CSV</Button></div>
      </Card>

      <ConfirmDialog
        open={pending !== null}
        title={pending === "scan" ? "Scan these subnets?" : "Bulk import devices?"}
        description={pending === "scan"
          ? "TCP connect scan only, no login attempts. Only scan ranges you are authorized for."
          : "Creates CI + Relay endpoint (+ shared credential / SoT draft) for each selected device. Existing IPs are reused, not duplicated."}
        confirmLabel="Confirm"
        danger={false}
        onCancel={() => setPending(null)}
        onConfirm={() => { const p = pending; setPending(null); if (p === "scan") void scan(); else if (p === "import") void doImport(); else void doCsv(); }}
      />
    </div>
  );
}
