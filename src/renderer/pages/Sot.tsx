import { useCallback, useEffect, useMemo, useState } from "react";
import { Badge, Button, Card, PageHeader, Select, TextField } from "../components/primitives";
import { ConfirmDialog, EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { getApi, hasPermission } from "../lib/api";
import { useToast } from "../lib/toast";

/**
 * #83 T1 Source of Truth: canonical desired state (sites, devices,
 * interfaces, IPAM, VLANs, VRFs), typed custom fields, tags,
 * immutable snapshots, and the observed/provenance sidecar
 * (Conflicts tab — observed never overwrites desired). The engine
 * enforces sot:read/write/admin; this page only presents.
 */

type Row = Record<string, any>;
interface FieldCfg { key: string; label: string; kind?: "text" | "number" | "bool" | "status" | "ref"; ref?: string; required?: boolean }
interface EntityCfg { kind: string; label: string; title: (r: Row) => string; fields: FieldCfg[] }

const STATUSES = ["draft", "active", "maintenance", "deprecated", "retired"];
const F = (key: string, label: string, extra?: Partial<FieldCfg>): FieldCfg => ({ key, label, ...extra });

const ENTITIES: EntityCfg[] = [
  { kind: "site", label: "Sites", title: (r) => r.name, fields: [
    F("slug", "Slug", { required: true }), F("name", "Name", { required: true }),
    F("region", "Region"), F("country", "Country"), F("status", "Status", { kind: "status" }),
    F("description", "Description")] },
  { kind: "device", label: "Devices", title: (r) => r.name, fields: [
    F("siteId", "Site", { kind: "ref", ref: "site", required: true }),
    F("name", "Name", { required: true }), F("role", "Role"), F("vendor", "Vendor"),
    F("model", "Model"), F("serial", "Serial"), F("managementIp", "Management IP"),
    F("status", "Status", { kind: "status" }), F("description", "Description")] },
  { kind: "interface", label: "Interfaces", title: (r) => r.name, fields: [
    F("deviceId", "Device", { kind: "ref", ref: "device", required: true }),
    F("name", "Name", { required: true }), F("type", "Type"),
    F("enabled", "Enabled", { kind: "bool" }), F("mtu", "MTU", { kind: "number" }),
    F("mac", "MAC"), F("vlanId", "VLAN", { kind: "ref", ref: "vlan" }),
    F("status", "Status", { kind: "status" }), F("description", "Description")] },
  { kind: "prefix", label: "Prefixes", title: (r) => r.cidr, fields: [
    F("cidr", "CIDR", { required: true }), F("vrfId", "VRF", { kind: "ref", ref: "vrf" }),
    F("siteId", "Site", { kind: "ref", ref: "site" }), F("vlanId", "VLAN", { kind: "ref", ref: "vlan" }),
    F("role", "Role"), F("status", "Status", { kind: "status" }), F("description", "Description")] },
  { kind: "ip", label: "IP Addresses", title: (r) => r.address, fields: [
    F("address", "Address", { required: true }), F("prefixId", "Prefix", { kind: "ref", ref: "prefix" }),
    F("vrfId", "VRF", { kind: "ref", ref: "vrf" }), F("deviceId", "Device", { kind: "ref", ref: "device" }),
    F("interfaceId", "Interface", { kind: "ref", ref: "interface" }), F("dnsName", "DNS name"),
    F("status", "Status", { kind: "status" }), F("description", "Description")] },
  { kind: "vlan", label: "VLANs", title: (r) => `${r.vid} · ${r.name}`, fields: [
    F("siteId", "Site", { kind: "ref", ref: "site", required: true }),
    F("vid", "VID (1-4094)", { kind: "number", required: true }), F("name", "Name", { required: true }),
    F("status", "Status", { kind: "status" }), F("description", "Description")] },
  { kind: "vrf", label: "VRFs", title: (r) => r.name, fields: [
    F("name", "Name", { required: true }), F("rd", "Route distinguisher"),
    F("status", "Status", { kind: "status" }), F("description", "Description")] },
];

const api = () => getApi() as any;
const call = (name: string, req?: any) => api()[name](req ?? {});
const cap = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

function safeError(code?: string): string {
  if (code === "PERMISSION_DENIED") return "Permission denied by the engine (sot:read/write/admin).";
  if (code === "CONFLICT") return "Conflict — duplicate natural key, stale version, or record still referenced. Reload and retry.";
  if (code === "VALIDATION_FAILED") return "The engine rejected the values; check required fields and formats.";
  return "The engine could not complete the request.";
}

export function SotPage({ tab = "site" }: { tab?: string }) {
  const toast = useToast();
  const canWrite = hasPermission("sot:write");
  const canAdmin = hasPermission("sot:admin");
  const [active, setActive] = useState(tab);
  const [rows, setRows] = useState<Row[]>([]);
  const [refs, setRefs] = useState<Record<string, Row[]>>({});
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [selected, setSelected] = useState<Row | null>(null);
  const [form, setForm] = useState<Record<string, string>>({});
  const [pendingDelete, setPendingDelete] = useState<Row | null>(null);
  const [busy, setBusy] = useState(false);
  const [extra, setExtra] = useState<Row[]>([]); // custom fields / tags / snapshots / conflicts
  const [extra2, setExtra2] = useState<Row[]>([]);
  const [sources, setSources] = useState<Row[]>([]); // #99 netsot/netbox sync sources
  const [adapterConflicts, setAdapterConflicts] = useState<Row[]>([]);
  const [cfRegistry, setCfRegistry] = useState<Row[]>([]);
  const loadSources = useCallback(async () => {
    const res = await call("adapterList", { limit: 100 });
    if (!res.ok) { setSources([]); return; }
    const out: Row[] = [];
    for (const a of res.data.items.filter((x: Row) => x.type === "netsot" || x.type === "netbox")) {
      const runs = await call("adapterSyncRunList", { adapterId: a.id, limit: 1 });
      out.push({ ...a, lastRun: runs.ok ? runs.data.items[0] : null });
    }
    setSources(out);
  }, []);
  useEffect(() => { void loadSources(); }, [loadSources]);
  const syncSource = async (a: Row) => {
    setBusy(true);
    const res = await call("adapterSync", { id: a.id });
    setBusy(false);
    if (!res.ok) { toast.error(safeError(res.error.code)); return; }
    const c = res.data.counts ?? {};
    if (res.data.status === "completed")
      toast.success(`Sync ${a.name}: seen ${c.seen ?? 0}, new draft ${c.createdDraft ?? 0}, conflicts ${c.conflicts ?? 0}`);
    else toast.error(`Sync failed: ${res.data.error ?? "unknown"}`);
    await loadSources(); await load(); await loadRefs();
  };

  const resolveConflict = async (c: Row, resolution: "accept" | "keep") => {
    setBusy(true);
    const res = await call("adapterConflictResolve", { id: c.id, resolution });
    setBusy(false);
    if (!res.ok) { toast.error(safeError(res.error.code)); return; }
    toast.success(resolution === "accept" ? "External value accepted" : "Desired value kept");
    await load(); await loadSources();
  };
  const cfg = useMemo(() => ENTITIES.find((e) => e.kind === active), [active]);

  const loadRefs = useCallback(async () => {
    const out: Record<string, Row[]> = {};
    for (const e of ENTITIES) {
      const res = await call(`sot${cap(e.kind)}List`, { limit: 200 });
      out[e.kind] = res.ok ? res.data.items : [];
    }
    setRefs(out);
  }, []);

  const load = useCallback(async () => {
    setLoading(true); setError(""); setSelected(null); setForm({});
    if (cfg) {
      const res = await call(`sot${cap(cfg.kind)}List`, { limit: 200 });
      if (!res.ok) setError(safeError(res.error.code)); else setRows(res.data.items);
    } else if (active === "customFields") {
      const res = await call("sotCustomFieldList");
      if (!res.ok) setError(safeError(res.error.code)); else setExtra(res.data.items);
    } else if (active === "tags") {
      const res = await call("sotTagList");
      if (!res.ok) setError(safeError(res.error.code)); else setExtra(res.data.items);
    } else if (active === "snapshots") {
      const res = await call("sotSnapshotList");
      if (!res.ok) setError(safeError(res.error.code)); else setExtra(res.data.items);
    } else if (active === "conflicts") {
      const [obs, prov, conf, reg] = await Promise.all([
        call("sotObservedList"), call("sotProvenanceList"),
        call("adapterConflictList", { status: "open", limit: 200 }),
        call("adapterCustomFieldRegistryList", { limit: 200 })]);
      if (!obs.ok) setError(safeError(obs.error.code));
      else { setExtra(obs.data.items); setExtra2(prov.ok ? prov.data.items : []);
        setAdapterConflicts(conf.ok ? conf.data.items : []);
        setCfRegistry(reg.ok ? reg.data.items : []); }
    }
    setLoading(false);
  }, [active, cfg]);

  useEffect(() => { void loadRefs(); }, [loadRefs]);
  useEffect(() => { void load(); }, [load]);

  const refLabel = (kind: string, id: string) => {
    const r = (refs[kind] ?? []).find((x) => x.id === id);
    const c = ENTITIES.find((e) => e.kind === kind);
    return r && c ? c.title(r) : id;
  };

  const submit = async () => {
    if (!cfg || busy) return;
    const payload: Row = {};
    for (const f of cfg.fields) {
      const v = (form[f.key] ?? "").trim();
      if (v === "") { if (f.required) { toast.error(`${f.label} is required`); return; } continue; }
      payload[f.key] = f.kind === "number" ? Number(v) : f.kind === "bool" ? v === "true" : v;
    }
    setBusy(true);
    const res = selected
      ? await call(`sot${cap(cfg.kind)}Update`, { id: selected.id, expectedVersion: selected.version, ...payload })
      : await call(`sot${cap(cfg.kind)}Create`, payload);
    setBusy(false);
    if (!res.ok) { toast.error(safeError(res.error.code)); return; }
    toast.success(`${cfg.label.slice(0, -1)} ${selected ? "updated" : "created"}`);
    await load(); await loadRefs();
  };

  const remove = async () => {
    if (!cfg || !pendingDelete) return;
    const res = await call(`sot${cap(cfg.kind)}Delete`, { id: pendingDelete.id });
    setPendingDelete(null);
    if (!res.ok) { toast.error(safeError(res.error.code)); return; }
    toast.success("Deleted"); await load(); await loadRefs();
  };

  const downloadCsv = async () => {
    if (!cfg) return;
    const res = await call("sotExport", { format: "csv", entity: cfg.kind });
    if (!res.ok) { toast.error(safeError(res.error.code)); return; }
    const url = URL.createObjectURL(new Blob([res.data.csv], { type: "text/csv" }));
    const a = document.createElement("a");
    a.href = url; a.download = res.data.filename; a.click();
    URL.revokeObjectURL(url);
  };

  const tabs = [...ENTITIES.map((e) => [e.kind, e.label] as const),
    ["customFields", "Custom Fields"], ["tags", "Tags"],
    ["snapshots", "Snapshots"], ["conflicts", "Conflicts"]] as const;

  return (
    <div>
      <PageHeader title="Source of Truth"
        description="Canonical desired state for sites, devices and IPAM. Observed/external values land in the sidecar (Conflicts) and never overwrite desired state. Draft records are unreviewed (e.g. migrated inventory)." />
      <Card>
        <h2>External SoT sources — netsot normalize (#99)</h2>
        <p>Any-vendor data via netsot canonical API (or NetBox) syncs here as draft + provenance;
          governed desired fields are never silently overwritten — drift becomes a conflict. Vendor custom fields are source-scoped (Conflicts sidecar, custom.*), never Molecule custom fields.</p>
        {sources.length === 0
          ? <EmptyState title="No netsot/NetBox source yet" description="Create a netsot adapter on the Adapters page (base URL of netsot API), then Sync here." />
          : <table className="data-table"><thead><tr>
              <th>Source</th><th>Vendor</th><th>Last sync</th><th>Counts (seen/new/conflicts/missing)</th><th />
            </tr></thead><tbody>
              {sources.map((a) => { const c = a.lastRun?.counts ?? {}; return (
                <tr key={a.id}>
                  <td>{a.name}<br /><small>{a.type} · <code>{a.slug}</code> · transport {a.transport ?? "direct"}</small></td>
                  <td>{c.vendor ?? a.type}</td>
                  <td>{a.lastSyncAt ?? "never"}{a.lastSyncStatus ? <> <Badge tone={a.lastSyncStatus === "completed" ? "muted" : "warning"}>{a.lastSyncStatus}</Badge></> : null}</td>
                  <td>{a.lastRun ? `${c.seen ?? 0}/${c.createdDraft ?? 0}/${c.conflicts ?? 0}/${c.missing ?? 0}` : "—"}</td>
                  <td>{canWrite ? <Button variant="primary" loading={busy} onClick={() => void syncSource(a)}>Sync</Button> : null}</td>
                </tr>); })}
            </tbody></table>}
      </Card>
      <div role="tablist" aria-label="SoT sections" style={{ display: "flex", gap: 6, flexWrap: "wrap", margin: "12px 0" }}>
        {tabs.map(([id, label]) => (
          <Button key={id} variant={active === id ? "primary" : "secondary"} onClick={() => setActive(id)}>{label}</Button>
        ))}
      </div>
      {error ? <ErrorState title="Could not load" description={error} /> : loading ? <LoadingState /> : cfg ? (
        <div style={{ display: "grid", gridTemplateColumns: "1fr 360px", gap: 16, alignItems: "start" }}>
          <Card>
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
              <h2>{cfg.label} ({rows.length})</h2>
              <Button onClick={downloadCsv}>Export CSV</Button>
            </div>
            {rows.length === 0 ? <EmptyState title={`No ${cfg.label.toLowerCase()} yet`} description="Create the first record with the form." /> : (
              <table className="data-table"><thead><tr>
                <th>Name</th><th>Status</th><th>Tags</th><th>Version</th><th />
              </tr></thead><tbody>
                {rows.map((r) => (
                  <tr key={r.id} onClick={() => { setSelected(r); setForm(Object.fromEntries(cfg.fields.map((f) => [f.key, r[f.key] == null ? "" : String(r[f.key])]))); }} style={{ cursor: "pointer" }}>
                    <td>{cfg.title(r)}</td>
                    <td><Badge tone={r.status === "draft" ? "warning" : "muted"}>{r.status}</Badge></td>
                    <td>{(r.tags ?? []).map((t: Row) => t.slug).join(", ")}</td>
                    <td>v{r.version}</td>
                    <td>{canWrite ? <Button variant="danger" onClick={(e) => { e.stopPropagation(); setPendingDelete(r); }}>Delete</Button> : null}</td>
                  </tr>
                ))}
              </tbody></table>
            )}
            {selected ? (
              <div>
                <h3>Detail</h3>
                {cfg.fields.map((f) => (
                  <p key={f.key}><strong>{f.label}:</strong>{" "}
                    {selected[f.key] == null ? "—" : f.kind === "ref" ? refLabel(f.ref!, selected[f.key]) : String(selected[f.key])}</p>
                ))}
                <p><strong>Custom fields:</strong> {JSON.stringify(selected.customFields ?? {})}</p>
              </div>
            ) : null}
          </Card>
          {canWrite ? (
            <Card>
              <h2>{selected ? `Edit ${cfg.title(selected)}` : `New ${cfg.label.slice(0, -1)}`}</h2>
              {cfg.fields.map((f) => f.kind === "ref" ? (
                <Select key={f.key} id={`sot-${f.key}`} label={f.label} value={form[f.key] ?? ""}
                  onChange={(e: any) => setForm({ ...form, [f.key]: e.target.value })}>
                  <option value="">—</option>
                  {(refs[f.ref!] ?? []).map((r) => (
                    <option key={r.id} value={r.id}>{ENTITIES.find((x) => x.kind === f.ref)!.title(r)}</option>
                  ))}
                </Select>
              ) : f.kind === "status" ? (
                <Select key={f.key} id={`sot-${f.key}`} label={f.label} value={form[f.key] ?? "active"}
                  onChange={(e: any) => setForm({ ...form, [f.key]: e.target.value })}>
                  {STATUSES.map((s) => <option key={s} value={s}>{s}</option>)}
                </Select>
              ) : f.kind === "bool" ? (
                <Select key={f.key} id={`sot-${f.key}`} label={f.label} value={form[f.key] ?? "true"}
                  onChange={(e: any) => setForm({ ...form, [f.key]: e.target.value })}>
                  <option value="true">true</option><option value="false">false</option>
                </Select>
              ) : (
                <TextField key={f.key} id={`sot-${f.key}`} label={f.label} required={f.required}
                  type={f.kind === "number" ? "number" : "text"} value={form[f.key] ?? ""}
                  onChange={(e: any) => setForm({ ...form, [f.key]: e.target.value })} />
              ))}
              <div style={{ display: "flex", gap: 8, marginTop: 12 }}>
                <Button variant="primary" loading={busy} onClick={submit}>{selected ? "Save (version-checked)" : "Create"}</Button>
                {selected ? <Button onClick={() => { setSelected(null); setForm({}); }}>Cancel edit</Button> : null}
              </div>
            </Card>
          ) : <Card><p>Read-only: sot:write is required to create or edit.</p></Card>}
        </div>
      ) : active === "customFields" ? (
        <Card><h2>Custom field definitions ({extra.length})</h2>
          {!canAdmin ? <p>Definitions are sot:admin; values are set on each record.</p> : null}
          {extra.length === 0 ? <EmptyState title="No custom fields" description="Define typed fields (text/number/boolean/select/date/ip) per entity type via the API or an admin session." />
          : <table className="data-table"><thead><tr><th>Key</th><th>Label</th><th>Type</th><th>Applies to</th><th>Required</th></tr></thead>
            <tbody>{extra.map((r) => <tr key={r.id}><td>{r.key}</td><td>{r.label}</td><td>{r.fieldType}</td><td>{r.appliesTo}</td><td>{r.required ? "yes" : "no"}</td></tr>)}</tbody></table>}
        </Card>
      ) : active === "tags" ? (
        <Card><h2>Tags ({extra.length})</h2>
          {extra.length === 0 ? <EmptyState title="No tags" description="Create tags via the API; assign them to any SoT record." />
          : <table className="data-table"><thead><tr><th>Slug</th><th>Name</th><th>Assignments</th></tr></thead>
            <tbody>{extra.map((r) => <tr key={r.id}><td>{r.slug}</td><td>{r.name}</td><td>{r.assignments}</td></tr>)}</tbody></table>}
        </Card>
      ) : active === "snapshots" ? (
        <Card><h2>Immutable snapshots ({extra.length})</h2>
          {canWrite ? <Button variant="primary" onClick={async () => {
            const res = await call("sotSnapshotCreate", {});
            if (!res.ok) toast.error(safeError(res.error.code));
            else { toast.success(`Snapshot ${res.data.hash.slice(0, 12)}… created`); await load(); }
          }}>Create snapshot</Button> : null}
          {extra.length === 0 ? <EmptyState title="No snapshots" description="A snapshot freezes canonical desired state under its SHA-256 hash." />
          : <table className="data-table"><thead><tr><th>Name</th><th>Hash</th><th>Created</th><th>By</th></tr></thead>
            <tbody>{extra.map((r) => <tr key={r.id}><td>{r.name}</td><td><code>{r.hash.slice(0, 16)}…</code></td><td>{r.createdAt}</td><td>{r.createdBy}</td></tr>)}</tbody></table>}
        </Card>
      ) : (
        <Card><h2>Sync conflicts — accept / keep ({adapterConflicts.length} open)</h2>
          <p>Drift from netsot/NetBox sync. Accept overwrites desired with external (version-checked); Keep retains desired. Nothing auto-resolves.</p>
          {adapterConflicts.length === 0 ? <EmptyState title="No open conflicts" description="External drift will appear here after a sync." />
          : <table className="data-table"><thead><tr><th>Entity</th><th>Field</th><th>Desired</th><th>External</th><th /></tr></thead>
            <tbody>{adapterConflicts.map((c) => <tr key={c.id}>
              <td>{c.entityType}</td><td>{c.field}</td>
              <td>{JSON.stringify(c.desired)}</td><td>{JSON.stringify(c.external)}</td>
              <td>{canWrite ? <><Button loading={busy} onClick={() => void resolveConflict(c, "accept")}>Accept external</Button>{" "}
                <Button loading={busy} onClick={() => void resolveConflict(c, "keep")}>Keep desired</Button></> : null}</td>
            </tr>)}</tbody></table>}
          <h3>External custom-field registry (source-scoped, read-only)</h3>
          {cfRegistry.length === 0 ? <p>No external custom fields observed yet (vendor custom_fields appear here after sync).</p>
          : <table className="data-table"><thead><tr><th>Source</th><th>Entity</th><th>Key</th><th>Type</th><th>Values</th><th>Last seen</th></tr></thead>
            <tbody>{cfRegistry.map((r, i) => <tr key={i}><td>{r.sourceSystem}</td><td>{r.entityType}</td>
              <td>custom.{r.key}</td><td>{r.valueType}</td><td>{r.values}</td><td>{r.lastSeenAt}</td></tr>)}</tbody></table>}
          <h2>Observed / external sidecar ({extra.length})</h2>
          <p>Observed values never overwrite desired state; field authority is explicit provenance config (sot:admin).</p>
          {extra.length === 0 ? <EmptyState title="Nothing observed yet" description="Discovery and adapters (later #83 slices) record observed values here." />
          : <table className="data-table"><thead><tr><th>Entity</th><th>Field</th><th>Observed</th><th>Source</th><th>Seen</th></tr></thead>
            <tbody>{extra.map((r) => <tr key={r.id}><td>{r.entityType}</td><td>{r.field}</td><td>{JSON.stringify(r.value)}</td><td>{r.sourceSystem}</td><td>{r.seenAt}</td></tr>)}</tbody></table>}
          <h3>Field provenance ({extra2.length})</h3>
          <table className="data-table"><thead><tr><th>Entity</th><th>Field</th><th>Source</th><th>Authority</th></tr></thead>
            <tbody>{extra2.slice(0, 200).map((r) => <tr key={r.id}><td>{r.entityType}</td><td>{r.field}</td><td>{r.source}/{r.sourceSystem}</td><td>{r.authority}</td></tr>)}</tbody></table>
        </Card>
      )}
      <ConfirmDialog open={!!pendingDelete} title="Delete record?"
        description="Records still referenced by other SoT records are refused by the engine."
        confirmLabel="Delete" onCancel={() => setPendingDelete(null)} onConfirm={remove} />
    </div>
  );
}
