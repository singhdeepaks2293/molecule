import { useCallback, useEffect, useState } from "react";
import { Badge, Button, Card, PageHeader, Select, Tabs, Textarea, TextField } from "../components/primitives";
import { ConfirmDialog, EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { getApi, hasPermission } from "../lib/api";
import { useToast } from "../lib/toast";
import { navigate } from "../lib/router";

/**
 * #83 T4 Config: scoped var sets (global < country < site < role
 * < device), Jinja renders frozen against a selector snapshot,
 * and drift checks of rendered artifacts against observed running
 * config. Drift is honest: clean / drifted / unknown — a device
 * with no observed config is unknown, never clean. Proposing a
 * drifted check creates a changeset on the spine for governed
 * remediation; nothing is pushed from here. The engine enforces
 * config:write; this page only presents.
 */
type Row = Record<string, any>;
const api = () => getApi() as any;
const call = (name: string, req?: any) => api()[name](req ?? {});
const items = (res: any): Row[] => (res?.ok ? (res.data?.items ?? res.data ?? []) : []);

const TABS = [
  { id: "varSets", label: "Var Sets" },
  { id: "renders", label: "Renders" },
  { id: "drift", label: "Drift" },
  { id: "push", label: "Push" },
  { id: "automation", label: "Automation" },
  { id: "writeback", label: "Writeback" },
  { id: "discovery", label: "Discovery" },
  { id: "queen", label: "Queen" },
  { id: "transports", label: "Transports" },
];
const TRANSPORT_FLAGS = [
  { key: "sshDiscovery", label: "SSH discovery" },
  { key: "snmpv3Discovery", label: "SNMPv3 discovery" },
  { key: "relayConfigApply", label: "Relay config apply" },
  { key: "netboxWriteback", label: "NetBox writeback" },
];
const SCOPES = ["global", "country", "site", "role", "device"];
const SELECTOR_FIELDS: { key: string; label: string; hint: string }[] = [
  { key: "siteIds", label: "Site IDs", hint: "Comma-separated SoT site ids" },
  { key: "countries", label: "Countries", hint: "Comma-separated country codes" },
  { key: "roles", label: "Roles", hint: "Comma-separated device roles" },
  { key: "tagsAll", label: "Tags (all must match)", hint: "Comma-separated tags" },
  { key: "deviceIds", label: "Device IDs", hint: "Comma-separated SoT device ids" },
  { key: "statuses", label: "Statuses", hint: "Comma-separated device statuses" },
];

function tone(status: string): any {
  if (["clean", "succeeded", "completed", "ok", "ready"].includes(status)) return "ok";
  if (["drifted", "failed", "error"].includes(status)) return "danger";
  if (["running", "pending", "open"].includes(status)) return "warning";
  return "muted"; // unknown is never green
}
const show = (v: any) => (v === null || v === undefined || v === "" ? "—" : String(v));
const shortHash = (v: any) => (v ? `${String(v).slice(0, 12)}…` : "—");
const commaList = (v: string): string[] =>
  v.split(",").map((s) => s.trim()).filter(Boolean);
const preStyle: React.CSSProperties = {
  whiteSpace: "pre-wrap", wordBreak: "break-word", overflowX: "auto",
  maxHeight: 400, overflowY: "auto", fontSize: 12,
};

interface VarForm {
  name: string; scopeType: string; scopeKey: string;
  vars: string; protectedKeys: string;
}
const blankVarForm = (): VarForm => ({
  name: "", scopeType: "global", scopeKey: "", vars: "{}", protectedKeys: "",
});
interface RenderForm {
  name: string; repo: string; commit: string; path: string;
  selector: Record<string, string>;
}
const blankRenderForm = (): RenderForm => ({
  name: "", repo: "", commit: "", path: "",
  selector: Object.fromEntries(SELECTOR_FIELDS.map((f) => [f.key, ""])),
});

export function ConfigPage() {
  const toast = useToast();
  const canWrite = hasPermission("config:write");
  const canPushWrite = hasPermission("push:write");
  const canPushAdmin = hasPermission("push:admin");
  const canAutomationWrite = hasPermission("automation:write");
  const canWritebackWrite = hasPermission("writeback:write");
  const canWritebackAdmin = hasPermission("writeback:admin");
  const canDiscoveryWrite = hasPermission("discovery:write");
  const canDiscoveryAdmin = hasPermission("discovery:admin");
  const canQueenWrite = hasPermission("queen:write");
  const canQueenAdmin = hasPermission("queen:admin");
  const canTransportAdmin = hasPermission("transport:admin");
  const [tab, setTabState] = useState(() => {
    const q = window.location.hash.split("?")[1] ?? "";
    const t = new URLSearchParams(q).get("tab") ?? "";
    return TABS.some((x) => x.id === t) ? t : "varSets";
  });
  const setTab = (id: string) => {
    setTabState(id);
    window.history.replaceState(null, "", `#/app/config?tab=${id}`);
  };
  const [varSets, setVarSets] = useState<Row[]>([]);
  const [renders, setRenders] = useState<Row[]>([]);
  const [drifts, setDrifts] = useState<Row[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  // Var sets
  const [selectedVarSet, setSelectedVarSet] = useState<Row | null>(null);
  const [varForm, setVarForm] = useState<VarForm>(blankVarForm());
  const [varsError, setVarsError] = useState("");
  const [pendingDelete, setPendingDelete] = useState(false);

  // Renders
  const [selectedRender, setSelectedRender] = useState<Row | null>(null);
  const [renderForm, setRenderForm] = useState<RenderForm>(blankRenderForm());

  // Drift
  const [selectedDrift, setSelectedDrift] = useState<Row | null>(null);
  const [driftRenderId, setDriftRenderId] = useState("");
  const [driftDevices, setDriftDevices] = useState<Row[]>([]);
  const [observed, setObserved] = useState<Record<string, string>>({});
  const [proposeTitle, setProposeTitle] = useState("");

  // Push (T5)
  const [pushStatus, setPushStatus] = useState<Row | null>(null);
  const [pushRecords, setPushRecords] = useState<Row[]>([]);
  const [labDevices, setLabDevices] = useState<Row[]>([]);
  const [labForm, setLabForm] = useState({ deviceId: "", platform: "eos", runningConfig: "" });

  // Automation (T6, read-only)
  const [autoStatus, setAutoStatus] = useState<Row | null>(null);
  const [autoPlans, setAutoPlans] = useState<Row[]>([]);
  const [autoRecords, setAutoRecords] = useState<Row[]>([]);
  // Writeback (T7, NetBox molecule_* only)
  const [wbStatus, setWbStatus] = useState<Row | null>(null);
  const [wbFields, setWbFields] = useState<Row[]>([]);
  const [wbBindings, setWbBindings] = useState<Row[]>([]);
  const [wbProposals, setWbProposals] = useState<Row[]>([]);
  const [wbOutbox, setWbOutbox] = useState<Row[]>([]);
  const [wbProbe, setWbProbe] = useState<Row | null>(null);
  const [wbForm, setWbForm] = useState({
    adapterId: "", fieldName: "molecule_owner", valueType: "string",
    deviceId: "", externalPk: "", bindingId: "", changes: "{}",
    labFields: "{}",
  });
  // Discovery (T8, signed scope, facts-only drafts)
  const [discStatus, setDiscStatus] = useState<Row | null>(null);
  const [discScopes, setDiscScopes] = useState<Row[]>([]);
  const [discRuns, setDiscRuns] = useState<Row[]>([]);
  const [discDrafts, setDiscDrafts] = useState<Row[]>([]);
  const [discSites, setDiscSites] = useState<Row[]>([]);
  const [discForm, setDiscForm] = useState({
    name: "", siteId: "", targets: "", credentialRefs: "",
    collectors: '[{\"kind\":\"ssh\",\"port\":22,\"username\":\"\",\"hostKeyPins\":{}},{\"kind\":\"snmpv3\",\"port\":161,\"securityLevel\":\"authPriv\",\"authProtocol\":\"sha256\",\"privProtocol\":\"aes128\",\"username\":\"\"}]',
    transportMode: "", labAddress: "", labFacts: "{}", labFault: "",
  });
  // Queen (T9, notification-only typed events)
  const [queenStatus, setQueenStatus] = useState<Row | null>(null);
  const [queenSubs, setQueenSubs] = useState<Row[]>([]);
  const [queenEvents, setQueenEvents] = useState<Row[]>([]);
  const [queenDeliveries, setQueenDeliveries] = useState<Row[]>([]);
  const [queenDlq, setQueenDlq] = useState<Row[]>([]);
  const [queenForm, setQueenForm] = useState({
    subName: "", subTypes: "discovery.run.finished", maxAttempts: "3",
    eventType: "discovery.run.finished", entityId: "", dedupeKey: "",
    payload: '{"state":"completed"}', workerId: "gui-worker",
  });
  // Transports (#86 phase 1, frozen mode + enable flags + kill switch)
  const [transportStatus, setTransportStatus] = useState<Row | null>(null);
  const [transportChanges, setTransportChanges] = useState<Row[]>([]);
  const [planForm, setPlanForm] = useState({
    name: "", driver: "ansible-local", repo: "", commit: "", path: "playbook.yml",
    eeImage: "", eeDigest: "", deviceIds: "", adapterId: "", jobTemplateId: "",
    varsSchema: "{}", vars: "{}",
  });

  const load = useCallback(async () => {
    setLoading(true); setError("");
    const [vs, rn, dr, ps, pr, ld, as, ap, ar, ws, wf, wb, wp, wo, ds, dsc, drn, dd, qs, qsub, qev, qdel, qdlq, ts, tch, sites] = await Promise.all([
      call("configVarSetList"),
      call("configRenderList"),
      call("configDriftList"),
      call("pushStatus"),
      call("pushRecordList", { limit: 50 }),
      call("pushLabDeviceList"),
      call("automationStatus"),
      call("automationPlanList", { limit: 50 }),
      call("automationRecordList", { limit: 50 }),
      call("writebackStatus"),
      call("writebackFieldList", { limit: 50 }),
      call("writebackBindingList", { limit: 50 }),
      call("writebackProposalList", { limit: 50 }),
      call("writebackOutboxList", { limit: 50 }),
      call("discoveryStatus"),
      call("discoveryScopeList", { limit: 50 }),
      call("discoveryRunList", { limit: 50 }),
      call("discoveryDraftList", { limit: 50 }),
      call("queenStatus"),
      call("queenSubscriptionList", { limit: 50 }),
      call("queenEventList", { limit: 50 }),
      call("queenDeliveryList", { limit: 50 }),
      call("queenDlqList", { limit: 50 }),
      call("transportStatus"),
      call("transportChangesList", { limit: 50 }),
      call("sotSiteList", { limit: 200 }),
    ]);
    if (!vs.ok || !rn.ok || !dr.ok) {
      setError("Could not load config (config:read required).");
    } else {
      setVarSets(items(vs)); setRenders(items(rn)); setDrifts(items(dr));
      if (ps.ok) setPushStatus(ps.data);
      if (pr.ok) setPushRecords(items(pr));
      if (ld.ok) setLabDevices(items(ld));
      if (as.ok) setAutoStatus(as.data);
      if (ap.ok) setAutoPlans(items(ap));
      if (ar.ok) setAutoRecords(items(ar));
      if (ws.ok) setWbStatus(ws.data);
      if (wf.ok) setWbFields(items(wf));
      if (wb.ok) setWbBindings(items(wb));
      if (wp.ok) setWbProposals(items(wp));
      if (wo.ok) setWbOutbox(items(wo));
      if (ds.ok) setDiscStatus(ds.data);
      if (dsc.ok) setDiscScopes(items(dsc));
      if (drn.ok) setDiscRuns(items(drn));
      if (dd.ok) setDiscDrafts(items(dd));
      if (qs.ok) setQueenStatus(qs.data);
      if (qsub.ok) setQueenSubs(items(qsub));
      if (qev.ok) setQueenEvents(items(qev));
      if (qdel.ok) setQueenDeliveries(items(qdel));
      if (qdlq.ok) setQueenDlq(items(qdlq));
      if (ts.ok) setTransportStatus(ts.data);
      if (tch.ok) setTransportChanges(items(tch));
      if (sites.ok) setDiscSites(items(sites));
    }
    setLoading(false);
  }, []);
  useEffect(() => { void load(); }, [load]);

  /** Run a mutation, toast honestly, then reload all lists. */
  const act = async (name: string, req: Row, okMsg: string) => {
    if (busy) return null;
    setBusy(true);
    const res = await call(name, req);
    setBusy(false);
    if (!res.ok) {
      toast.error(res.error?.message || "Engine refused");
      await load();
      return null;
    }
    toast.success(okMsg);
    await load();
    return res;
  };

  // ----- Var sets -----
  const openVarSet = (v: Row) => {
    setSelectedVarSet(v);
    setVarsError("");
    setVarForm({
      name: v.name ?? "", scopeType: v.scopeType ?? "global",
      scopeKey: v.scopeKey ?? "",
      vars: JSON.stringify(v.vars ?? {}, null, 2),
      protectedKeys: (v.protectedKeys ?? []).join(", "),
    });
  };
  const newVarSet = () => {
    setSelectedVarSet(null); setVarsError(""); setVarForm(blankVarForm());
  };
  const saveVarSet = async () => {
    if (!varForm.name.trim()) { toast.error("Name required"); return; }
    if (varForm.scopeType !== "global" && !varForm.scopeKey.trim()) {
      toast.error(`Scope key required for ${varForm.scopeType} scope`); return;
    }
    let vars: any;
    try {
      vars = JSON.parse(varForm.vars || "{}");
    } catch (e: any) {
      setVarsError(`Invalid JSON: ${e.message}`); return;
    }
    if (!vars || typeof vars !== "object" || Array.isArray(vars)) {
      setVarsError("Vars must be a JSON object, e.g. {\"ntp_server\": \"10.0.0.1\"}");
      return;
    }
    setVarsError("");
    const fields: Row = {
      name: varForm.name.trim(), scopeType: varForm.scopeType,
      scopeKey: varForm.scopeType === "global" ? "" : varForm.scopeKey.trim(),
      vars, protectedKeys: commaList(varForm.protectedKeys),
    };
    const res = selectedVarSet
      ? await act("configVarSetUpdate",
          { id: selectedVarSet.id, expectedVersion: selectedVarSet.version, ...fields },
          "Var set updated")
      : await act("configVarSetCreate", fields, "Var set created");
    if (res) {
      // No varSet.get in the contract: refetch the list so the
      // form/version reflect the engine, whatever save returned.
      const id = res.data?.id ?? selectedVarSet?.id;
      const list = await call("configVarSetList");
      const fresh = items(list).find((v) => v.id === id);
      if (fresh) { setVarSets(items(list)); openVarSet(fresh); }
    }
  };
  const removeVarSet = async () => {
    if (!selectedVarSet) return;
    setPendingDelete(false);
    const res = await act("configVarSetDelete", { id: selectedVarSet.id }, "Var set deleted");
    if (res) newVarSet();
  };
  const setVar = (k: keyof VarForm) => (e: any) => {
    if (k === "vars") setVarsError("");
    setVarForm((f) => ({ ...f, [k]: e.target.value }));
  };

  // ----- Renders -----
  const openRender = useCallback(async (id: string) => {
    const res = await call("configRenderGet", { id });
    if (!res.ok) { toast.error("Could not load render"); return; }
    setSelectedRender(res.data);
  }, [toast]);
  const createRender = async () => {
    const { name, repo, commit, path } = renderForm;
    if (!name.trim() || !repo.trim() || !commit.trim() || !path.trim()) {
      toast.error("Name, repo, commit and template path required"); return;
    }
    const selector: Row = {};
    for (const f of SELECTOR_FIELDS) selector[f.key] = commaList(renderForm.selector[f.key] ?? "");
    const res = await act("configRenderCreate", {
      name: name.trim(), repo: repo.trim(), commit: commit.trim(),
      path: path.trim(), selector,
    }, "Render created");
    if (res?.data?.id) {
      setSelectedRender(res.data.artifacts ? res.data : null);
      if (!res.data.artifacts) await openRender(res.data.id);
      setRenderForm(blankRenderForm());
    }
  };

  // ----- Drift -----
  const openDrift = useCallback(async (id: string) => {
    const res = await call("configDriftGet", { id });
    if (!res.ok) { toast.error("Could not load drift check"); return; }
    setSelectedDrift(res.data);
    setProposeTitle("");
  }, [toast]);
  const pickDriftRender = async (id: string) => {
    setDriftRenderId(id); setObserved({}); setDriftDevices([]);
    if (!id) return;
    const res = await call("configRenderGet", { id });
    if (!res.ok) { toast.error("Could not load render devices"); return; }
    setDriftDevices(res.data.artifacts ?? []);
  };
  const createDrift = async () => {
    if (!driftRenderId) { toast.error("Pick a render first"); return; }
    const observedMap: Record<string, string> = {};
    for (const [deviceId, text] of Object.entries(observed)) {
      if (text.trim()) observedMap[deviceId] = text;
    }
    if (Object.keys(observedMap).length === 0) {
      toast.error("Paste observed running config for at least one device (blank devices stay unknown)");
      return;
    }
    const res = await act("configDriftCreate",
      { renderId: driftRenderId, observed: observedMap }, "Drift check created");
    if (res?.data?.id) {
      if (res.data.items) setSelectedDrift(res.data);
      else await openDrift(res.data.id);
    }
  };
  const propose = async () => {
    if (!selectedDrift) return;
    const req: Row = { driftId: selectedDrift.id };
    if (proposeTitle.trim()) req.title = proposeTitle.trim();
    const res = await act("configPropose", req, "Changeset proposed from drift");
    if (res?.data) {
      if (res.data.drift) setSelectedDrift(res.data.drift);
      else await openDrift(selectedDrift.id);
      setProposeTitle("");
    }
  };

  const renderName = (id: string) =>
    renders.find((r) => r.id === id)?.name ?? `${String(id).slice(0, 8)}…`;

  return (
    <div>
      <PageHeader title="Config"
        description="Scoped var sets, Jinja renders frozen against a device selector, and drift checks against observed running config. Unknown stays unknown — a device with no observed config is never reported clean. Proposing drift creates a governed changeset; nothing is pushed from here." />
      <Tabs tabs={TABS} active={tab} onChange={setTab} ariaLabel="Config sections" />
      {error ? <ErrorState title="Could not load" description={error} />
        : loading ? <LoadingState /> : (
        <>
          {tab === "varSets" ? (
            <div style={{ display: "grid", gridTemplateColumns: "1fr 400px", gap: 16, alignItems: "start" }}>
              <Card>
                <h2>Var sets ({varSets.length})</h2>
                {varSets.length === 0
                  ? <EmptyState title="No var sets yet"
                      description={canWrite ? "Create one in the form — start with a global set." : "config:write is required to create one."} />
                  : <table className="data-table"><thead><tr>
                      <th>Name</th><th>Scope</th><th>Keys</th><th>Protected</th><th>Version</th><th>Updated</th>
                    </tr></thead>
                    <tbody>{varSets.map((v) => (
                      <tr key={v.id} onClick={() => openVarSet(v)} style={{ cursor: "pointer" }}>
                        <td>{v.name}<br /><small>by {show(v.createdBy)}</small></td>
                        <td><Badge tone="info">{v.scopeType}</Badge>
                          {v.scopeKey ? <><br /><small><code>{v.scopeKey}</code></small></> : null}</td>
                        <td>{Object.keys(v.vars ?? {}).length}</td>
                        <td>{(v.protectedKeys ?? []).length
                          ? (v.protectedKeys as string[]).join(", ") : "—"}</td>
                        <td>{show(v.version)}</td>
                        <td>{show(v.updatedAt ?? v.createdAt)}</td>
                      </tr>))}</tbody></table>}
                {canWrite ? <div style={{ marginTop: 12 }}>
                  <Button onClick={newVarSet}>New var set</Button></div> : null}
              </Card>
              <Card>
                <h2>{selectedVarSet ? selectedVarSet.name : "New var set"}</h2>
                <TextField id="config-varset-name" label="Name" required value={varForm.name}
                  disabled={!canWrite} onChange={setVar("name")} />
                <Select id="config-varset-scope" label="Scope" value={varForm.scopeType}
                  disabled={!canWrite} onChange={setVar("scopeType")}>
                  {SCOPES.map((s) => <option key={s} value={s}>{s}</option>)}
                </Select>
                <TextField id="config-varset-scope-key" label="Scope key"
                  required={varForm.scopeType !== "global"}
                  value={varForm.scopeKey}
                  disabled={!canWrite || varForm.scopeType === "global"}
                  onChange={setVar("scopeKey")}
                  hint={varForm.scopeType === "global"
                    ? "Global sets have no scope key."
                    : `The ${varForm.scopeType} this set applies to (country code, site/role/device id).`} />
                <Textarea id="config-varset-vars" label="Vars (JSON object)" rows={10}
                  value={varForm.vars} disabled={!canWrite} error={varsError || undefined}
                  onChange={setVar("vars")} placeholder={'{\n  "ntp_server": "10.0.0.1"\n}'} />
                <TextField id="config-varset-protected" label="Protected keys"
                  value={varForm.protectedKeys} disabled={!canWrite}
                  onChange={setVar("protectedKeys")}
                  hint="Comma-separated keys lower scopes may not override." />
                {canWrite ? (
                  <div style={{ display: "flex", gap: 8, flexWrap: "wrap", marginTop: 12 }}>
                    <Button variant="primary" loading={busy} onClick={() => void saveVarSet()}>
                      {selectedVarSet ? "Save changes" : "Create var set"}</Button>
                    {selectedVarSet
                      ? <Button variant="danger" loading={busy}
                          onClick={() => setPendingDelete(true)}>Delete</Button> : null}
                  </div>
                ) : <p><small>Read-only: config:write is required to change var sets.</small></p>}
                {selectedVarSet ? <p><small>Version {show(selectedVarSet.version)} ·
                  created by {show(selectedVarSet.createdBy)} at {show(selectedVarSet.createdAt)}</small></p> : null}
              </Card>
            </div>
          ) : null}

          {tab === "renders" ? (
            <div style={{ display: "grid", gridTemplateColumns: "1fr 400px", gap: 16, alignItems: "start" }}>
              <div>
                <Card>
                  <h2>Renders ({renders.length})</h2>
                  {renders.length === 0
                    ? <EmptyState title="No renders yet"
                        description={canWrite ? "Render a Jinja template from a repo commit against a device selector." : "config:write is required to create one."} />
                    : <table className="data-table"><thead><tr>
                        <th>Name</th><th>Template</th><th>Status</th><th>Devices</th><th>Created</th>
                      </tr></thead>
                      <tbody>{renders.map((r) => (
                        <tr key={r.id} onClick={() => void openRender(r.id)} style={{ cursor: "pointer" }}>
                          <td>{r.name}<br /><small>by {show(r.createdBy)}</small></td>
                          <td><code>{show(r.repo)}@{shortHash(r.commit)}</code>
                            <br /><small><code>{show(r.path)}</code></small></td>
                          <td><Badge tone={tone(r.status)}>{r.status ?? "unknown"}</Badge></td>
                          <td>{(r.frozenDeviceIds ?? r.artifacts ?? []).length}</td>
                          <td>{show(r.createdAt)}</td>
                        </tr>))}</tbody></table>}
                </Card>
                {selectedRender ? (
                  <Card>
                    <h2>{selectedRender.name}{" "}
                      <Badge tone={tone(selectedRender.status)}>{selectedRender.status ?? "unknown"}</Badge></h2>
                    <p><small>
                      <code>{show(selectedRender.repo)}@{show(selectedRender.commit)}</code> ·
                      {" "}<code>{show(selectedRender.path)}</code><br />
                      Template: <code>{shortHash(selectedRender.templateHash)}</code> ·
                      Snapshot: <code>{shortHash(selectedRender.snapshotHash)}</code> ·
                      Devices frozen: {(selectedRender.frozenDeviceIds ?? []).length}<br />
                      Selector: <code>{JSON.stringify(selectedRender.selector ?? {})}</code>
                    </small></p>
                    {(selectedRender.artifacts ?? []).length === 0
                      ? <p>No artifacts — the selector matched no devices, or the render has not produced any yet.</p>
                      : (selectedRender.artifacts as Row[]).map((a) => (
                        <details key={a.id ?? a.deviceId} style={{ marginTop: 10 }}>
                          <summary>{a.deviceName ?? a.deviceId}{" "}
                            <small>artifact <code>{shortHash(a.artifactHash)}</code> ·
                            vars <code>{shortHash(a.varsHash)}</code></small></summary>
                          <h3>Rendered config</h3>
                          <pre style={preStyle}>{a.content ?? ""}</pre>
                          <h3>Vars</h3>
                          <pre style={preStyle}>{JSON.stringify(a.vars ?? {}, null, 2)}</pre>
                          {a.provenance ? <>
                            <h3>Provenance</h3>
                            <pre style={preStyle}>{typeof a.provenance === "string"
                              ? a.provenance : JSON.stringify(a.provenance, null, 2)}</pre>
                          </> : null}
                        </details>))}
                  </Card>
                ) : null}
              </div>
              <Card>
                <h2>New render</h2>
                <TextField id="config-render-name" label="Name" required value={renderForm.name}
                  disabled={!canWrite}
                  onChange={(e: any) => setRenderForm((f) => ({ ...f, name: e.target.value }))} />
                <TextField id="config-render-repo" label="Repo" required value={renderForm.repo}
                  disabled={!canWrite}
                  onChange={(e: any) => setRenderForm((f) => ({ ...f, repo: e.target.value }))} />
                <TextField id="config-render-commit" label="Commit" required value={renderForm.commit}
                  disabled={!canWrite}
                  onChange={(e: any) => setRenderForm((f) => ({ ...f, commit: e.target.value }))} />
                <TextField id="config-render-path" label="Template path" required value={renderForm.path}
                  disabled={!canWrite} placeholder="templates/router.j2"
                  onChange={(e: any) => setRenderForm((f) => ({ ...f, path: e.target.value }))} />
                <p><small>Selector — comma-separated lists; empty means unconstrained.
                  The matched device set is frozen into the render.</small></p>
                {SELECTOR_FIELDS.map((f) => (
                  <TextField key={f.key} id={`config-render-selector-${f.key}`}
                    label={f.label} hint={f.hint} value={renderForm.selector[f.key] ?? ""}
                    disabled={!canWrite}
                    onChange={(e: any) => setRenderForm((prev) => ({
                      ...prev, selector: { ...prev.selector, [f.key]: e.target.value },
                    }))} />
                ))}
                {canWrite ? (
                  <div style={{ marginTop: 12 }}>
                    <Button variant="primary" loading={busy} onClick={() => void createRender()}>
                      Create render</Button>
                  </div>
                ) : <p><small>Read-only: config:write is required to create renders.</small></p>}
              </Card>
            </div>
          ) : null}

          {tab === "drift" ? (
            <div style={{ display: "grid", gridTemplateColumns: "1fr 400px", gap: 16, alignItems: "start" }}>
              <div>
                <Card>
                  <h2>Drift checks ({drifts.length})</h2>
                  {drifts.length === 0
                    ? <EmptyState title="No drift checks yet"
                        description={canWrite ? "Pick a render and paste observed running config to compare." : "config:write is required to create one."} />
                    : <table className="data-table"><thead><tr>
                        <th>Render</th><th>Status</th><th>Devices</th><th>Changeset</th><th>Created</th>
                      </tr></thead>
                      <tbody>{drifts.map((d) => {
                        const list: Row[] = d.items ?? [];
                        const count = (s: string) => list.filter((i) => i.status === s).length;
                        return (
                          <tr key={d.id} onClick={() => void openDrift(d.id)} style={{ cursor: "pointer" }}>
                            <td>{renderName(d.renderId)}<br /><small>by {show(d.createdBy)}</small></td>
                            <td><Badge tone={tone(d.status)}>{d.status ?? "unknown"}</Badge></td>
                            <td>{list.length
                              ? <small>{count("clean")} clean · {count("drifted")} drifted · {count("unknown")} unknown</small>
                              : "—"}</td>
                            <td>{d.changesetId ? <code>{shortHash(d.changesetId)}</code> : "—"}</td>
                            <td>{show(d.createdAt)}</td>
                          </tr>);
                      })}</tbody></table>}
                </Card>
                {selectedDrift ? (
                  <Card>
                    <h2>Drift: {renderName(selectedDrift.renderId)}{" "}
                      <Badge tone={tone(selectedDrift.status)}>{selectedDrift.status ?? "unknown"}</Badge></h2>
                    <p><small>Checked by {show(selectedDrift.createdBy)} at {show(selectedDrift.createdAt)}
                      {selectedDrift.changesetId
                        ? <> · Changeset <code>{selectedDrift.changesetId}</code></> : null}</small></p>
                    {(selectedDrift.items ?? []).length === 0
                      ? <p>No device results in this check.</p>
                      : (selectedDrift.items as Row[]).map((i) => (
                        <details key={i.deviceId} style={{ marginTop: 10 }}
                          open={i.status === "drifted"}>
                          <summary>{i.deviceName ?? i.deviceId}{" "}
                            <Badge tone={tone(i.status)}>{i.status ?? "unknown"}</Badge>{" "}
                            <small>artifact <code>{shortHash(i.artifactHash)}</code> ·
                            observed <code>{shortHash(i.observedHash)}</code></small></summary>
                          {i.diff
                            ? <pre style={preStyle}>{i.diff}</pre>
                            : <p><small>{i.status === "clean"
                                ? "Observed config matches the rendered artifact."
                                : i.status === "unknown"
                                  ? "No observed config — status is unknown, not clean."
                                  : "No diff recorded."}</small></p>}
                        </details>))}
                    {canWrite && !selectedDrift.changesetId ? (
                      <div style={{ marginTop: 16 }}>
                        <TextField id="config-propose-title" label="Changeset title (optional)"
                          value={proposeTitle}
                          onChange={(e: any) => setProposeTitle(e.target.value)} />
                        <Button variant="primary" loading={busy} onClick={() => void propose()}>
                          Propose changeset</Button>
                        <p><small>Creates a draft changeset on the spine for governed
                          remediation — approval and execution happen there.</small></p>
                      </div>
                    ) : null}
                    {selectedDrift.changesetId ? (
                      <div style={{ marginTop: 12 }}>
                        <Button onClick={() => navigate("/app/spine")}>Open Changesets</Button>
                      </div>
                    ) : null}
                    {!canWrite ? <p><small>Read-only: config:write is required to propose a changeset.</small></p> : null}
                  </Card>
                ) : null}
              </div>
              <Card>
                <h2>New drift check</h2>
                <Select id="config-drift-render" label="Render" value={driftRenderId}
                  disabled={!canWrite} onChange={(e: any) => void pickDriftRender(e.target.value)}>
                  <option value="">—</option>
                  {renders.map((r) => (
                    <option key={r.id} value={r.id}>{r.name} ({r.status ?? "unknown"})</option>
                  ))}
                </Select>
                {driftRenderId && driftDevices.length === 0
                  ? <p><small>This render has no artifacts to compare against.</small></p> : null}
                {driftDevices.map((a) => (
                  <Textarea key={a.deviceId} id={`config-drift-observed-${a.deviceId}`}
                    label={`Observed running config — ${a.deviceName ?? a.deviceId}`}
                    rows={6} value={observed[a.deviceId] ?? ""} disabled={!canWrite}
                    hint="Leave blank to leave this device unknown."
                    onChange={(e: any) => setObserved((o) => ({ ...o, [a.deviceId]: e.target.value }))} />
                ))}
                {canWrite ? (
                  <div style={{ marginTop: 12 }}>
                    <Button variant="primary" loading={busy} disabled={!driftRenderId}
                      onClick={() => void createDrift()}>Run drift check</Button>
                  </div>
                ) : <p><small>Read-only: config:write is required to run drift checks.</small></p>}
              </Card>
            </div>
          ) : null}
          {tab === "push" ? (
            <div style={{ display: "grid", gridTemplateColumns: "1fr 400px", gap: 16, alignItems: "start" }}>
              <div>
                <Card>
                  <h2>Config-push (T5)</h2>
                  <p><small>EOS full · IOS degraded (acknowledgement required, no atomicity
                    guarantee) · FortiOS refused. Transport is <strong>lab-simulated only</strong> —
                    the Relay is read-only and has no config.apply, so nothing here touches a
                    real device. Max-fail is forced to 0; dry-run is the default mode.</small></p>
                  <p>Kill switch:{" "}
                    <Badge tone={pushStatus?.killSwitchEngaged ? "danger" : "ok"}>
                      {pushStatus ? (pushStatus.killSwitchEngaged ? "ENGAGED — pushes blocked" : "released") : "unknown"}
                    </Badge>
                    {pushStatus?.killSwitchReason ? <small> ({pushStatus.killSwitchReason})</small> : null}</p>
                  {canPushAdmin ? (
                    <Button variant={pushStatus?.killSwitchEngaged ? "primary" : undefined}
                      loading={busy}
                      onClick={() => void act("pushKillSwitchSet",
                        { engaged: !pushStatus?.killSwitchEngaged },
                        pushStatus?.killSwitchEngaged ? "Kill switch released" : "Kill switch engaged")}>
                      {pushStatus?.killSwitchEngaged ? "Release kill switch" : "Engage kill switch"}
                    </Button>
                  ) : <p><small>push:admin is required to change the kill switch.</small></p>}
                </Card>
                <Card>
                  <h2>Push records ({pushRecords.length})</h2>
                  {pushRecords.length === 0
                    ? <EmptyState title="No push attempts yet"
                        description="Propose a drift changeset, approve it on the spine, then run it." />
                    : <table className="data-table"><thead><tr>
                        <th>Device</th><th>Platform</th><th>Mode</th><th>Status</th>
                        <th>Post-check</th><th>Backup</th><th>When</th>
                      </tr></thead>
                      <tbody>{pushRecords.map((r) => (
                        <tr key={r.id}>
                          <td><code>{shortHash(r.deviceId)}</code>
                            {r.degraded ? <><br /><small>degraded</small></> : null}</td>
                          <td>{r.platform}</td><td>{r.mode}</td>
                          <td><Badge tone={tone(r.status)}>{r.status}</Badge>
                            {r.errorCode ? <><br /><small>{r.errorCode}</small></> : null}</td>
                          <td>{r.postcheck}</td>
                          <td><code>{shortHash(r.backupHash)}</code></td>
                          <td>{show(r.createdAt)}</td>
                        </tr>))}</tbody></table>}
                </Card>
              </div>
              <Card>
                <h2>Lab-simulated devices ({labDevices.length})</h2>
                {labDevices.map((d) => (
                  <p key={d.deviceId}><code>{shortHash(d.deviceId)}</code> {d.platform}{" "}
                    <small>running <code>{shortHash(d.runningHash)}</code> v{d.version}</small></p>
                ))}
                {canPushWrite ? (<>
                  <TextField id="push-lab-device" label="SoT device ID" required
                    value={labForm.deviceId}
                    onChange={(e: any) => setLabForm({ ...labForm, deviceId: e.target.value })} />
                  <Select id="push-lab-platform" label="Platform" value={labForm.platform}
                    onChange={(e: any) => setLabForm({ ...labForm, platform: e.target.value })}>
                    <option value="eos">eos (full)</option>
                    <option value="ios">ios (degraded)</option>
                    <option value="fortios">fortios (refused)</option>
                  </Select>
                  <Textarea id="push-lab-running" label="Simulated running config" rows={6}
                    value={labForm.runningConfig}
                    onChange={(e: any) => setLabForm({ ...labForm, runningConfig: e.target.value })} />
                  <div style={{ marginTop: 12 }}>
                    <Button variant="primary" loading={busy} disabled={!labForm.deviceId.trim()}
                      onClick={() => void act("pushLabDeviceUpsert", labForm, "Lab device seeded")}>
                      Seed lab device</Button>
                  </div>
                </>) : <p><small>Read-only: push:write is required to seed lab devices.</small></p>}
              </Card>
            </div>
          ) : null}
          {tab === "automation" ? (
            <div style={{ display: "grid", gridTemplateColumns: "1fr 400px", gap: 16, alignItems: "start" }}>
              <div>
                <Card>
                  <h2>Automation — lightweight AWX (T6, read-only)</h2>
                  <p><small>Git-pinned playbooks are scanned against a read-only module
                    allowlist (shell/command and every mutating module are refused),
                    inventory is frozen, vars are typed, and an EE image digest is
                    required. <strong>ansible-local runs lab-simulated</strong> — the EE
                    sandbox runner is not wired and nothing touches a real device.
                    <strong> awx-remote</strong> really launches + polls a job template on
                    the configured AWX adapter; poll ambiguity stays unknown.
                    Max-fail is forced to 0; artifacts are redacted (var values never shown).</small></p>
                  <p>EE sandbox wired:{" "}
                    <Badge tone={autoStatus?.eeSandboxWired ? "ok" : "warning"}>
                      {autoStatus ? String(autoStatus.eeSandboxWired) : "unknown"}
                    </Badge>{" "}
                    ansible binary present:{" "}
                    <Badge tone="muted">
                      {autoStatus ? String(autoStatus.ansibleBinaryAvailable) : "unknown"}
                    </Badge></p>
                  <p><small>Allowed modules: {(autoStatus?.allowedModules ?? []).join(", ") || "—"}</small></p>
                </Card>
                <Card>
                  <h2>Plans ({autoPlans.length})</h2>
                  {autoPlans.length === 0
                    ? <EmptyState title="No automation plans yet"
                        description="Create a read-only plan from a git-pinned playbook, then run it through a spine changeset (driver ansible-local or awx-remote)." />
                    : <table className="data-table"><thead><tr>
                        <th>Name</th><th>Driver</th><th>Playbook</th><th>Modules</th>
                        <th>EE digest</th><th>Devices</th><th>Plan</th>
                      </tr></thead>
                      <tbody>{autoPlans.map((r) => (
                        <tr key={r.id}>
                          <td>{r.name}{r.simulated ? <><br /><small>simulated runner</small></> : null}</td>
                          <td>{r.driver}</td>
                          <td><code>{r.repo}@{shortHash(r.commit)}</code><br /><small>{r.path}</small></td>
                          <td>{(r.modules ?? []).join(", ")}</td>
                          <td><code>{shortHash(String(r.eeDigest ?? "").replace("sha256:", ""))}</code></td>
                          <td>{(r.inventory ?? []).length}</td>
                          <td><code>{shortHash(r.planHash)}</code></td>
                        </tr>))}</tbody></table>}
                </Card>
                <Card>
                  <h2>Automation records ({autoRecords.length})</h2>
                  {autoRecords.length === 0
                    ? <EmptyState title="No automation attempts yet"
                        description="Approve a changeset for a plan on the spine, then run it." />
                    : <table className="data-table"><thead><tr>
                        <th>Device</th><th>Driver</th><th>Status</th><th>Changed</th>
                        <th>AWX job</th><th>Artifact</th><th>When</th>
                      </tr></thead>
                      <tbody>{autoRecords.map((r) => (
                        <tr key={r.id}>
                          <td><code>{shortHash(r.deviceId)}</code>
                            {r.simulated ? <><br /><small>simulated</small></> : null}</td>
                          <td>{r.driver}</td>
                          <td><Badge tone={tone(r.status)}>{r.status}</Badge>
                            {r.errorCode ? <><br /><small>{r.errorCode}</small></> : null}</td>
                          <td>{r.changed}</td>
                          <td>{show(r.awxJobId)}</td>
                          <td><code>{shortHash(r.artifactHash)}</code></td>
                          <td>{show(r.createdAt)}</td>
                        </tr>))}</tbody></table>}
                </Card>
              </div>
              <Card>
                <h2>New read-only plan</h2>
                {canAutomationWrite ? (<>
                  <TextField id="auto-name" label="Name" required value={planForm.name}
                    onChange={(e: any) => setPlanForm({ ...planForm, name: e.target.value })} />
                  <Select id="auto-driver" label="Driver" value={planForm.driver}
                    onChange={(e: any) => setPlanForm({ ...planForm, driver: e.target.value })}>
                    <option value="ansible-local">ansible-local (lab-simulated)</option>
                    <option value="awx-remote">awx-remote (launch + poll)</option>
                  </Select>
                  <TextField id="auto-repo" label="Git repo" required value={planForm.repo}
                    onChange={(e: any) => setPlanForm({ ...planForm, repo: e.target.value })} />
                  <TextField id="auto-commit" label="Commit (full 40-hex)" required value={planForm.commit}
                    onChange={(e: any) => setPlanForm({ ...planForm, commit: e.target.value })} />
                  <TextField id="auto-path" label="Playbook path" required value={planForm.path}
                    onChange={(e: any) => setPlanForm({ ...planForm, path: e.target.value })} />
                  <TextField id="auto-ee-image" label="EE image (optional)" value={planForm.eeImage}
                    onChange={(e: any) => setPlanForm({ ...planForm, eeImage: e.target.value })} />
                  <TextField id="auto-ee-digest" label="EE digest sha256:<64hex> (required)" required
                    value={planForm.eeDigest}
                    onChange={(e: any) => setPlanForm({ ...planForm, eeDigest: e.target.value })} />
                  <TextField id="auto-devices" label="Frozen inventory device IDs (comma-separated)" required
                    value={planForm.deviceIds}
                    onChange={(e: any) => setPlanForm({ ...planForm, deviceIds: e.target.value })} />
                  {planForm.driver === "awx-remote" ? (<>
                    <TextField id="auto-adapter" label="AWX adapter ID/slug" required value={planForm.adapterId}
                      onChange={(e: any) => setPlanForm({ ...planForm, adapterId: e.target.value })} />
                    <TextField id="auto-jt" label="AWX job template ID" required value={planForm.jobTemplateId}
                      onChange={(e: any) => setPlanForm({ ...planForm, jobTemplateId: e.target.value })} />
                  </>) : null}
                  <Textarea id="auto-schema" label="Vars schema (JSON)" rows={4} value={planForm.varsSchema}
                    onChange={(e: any) => setPlanForm({ ...planForm, varsSchema: e.target.value })} />
                  <Textarea id="auto-vars" label="Typed vars (JSON, no secrets)" rows={4} value={planForm.vars}
                    onChange={(e: any) => setPlanForm({ ...planForm, vars: e.target.value })} />
                  <div style={{ marginTop: 12 }}>
                    <Button variant="primary" loading={busy}
                      disabled={!planForm.name.trim() || !planForm.repo.trim()
                        || !planForm.commit.trim() || !planForm.eeDigest.trim()
                        || !planForm.deviceIds.trim()}
                      onClick={() => {
                        let varsSchema: any, vars: any;
                        try {
                          varsSchema = JSON.parse(planForm.varsSchema || "{}");
                          vars = JSON.parse(planForm.vars || "{}");
                        } catch (e: any) { toast.error(`Invalid JSON: ${e.message}`); return; }
                        const req: Row = {
                          name: planForm.name.trim(), driver: planForm.driver,
                          repo: planForm.repo.trim(), commit: planForm.commit.trim(),
                          path: planForm.path.trim(), eeDigest: planForm.eeDigest.trim(),
                          deviceIds: commaList(planForm.deviceIds), varsSchema, vars,
                        };
                        if (planForm.eeImage.trim()) req.eeImage = planForm.eeImage.trim();
                        if (planForm.driver === "awx-remote") {
                          req.adapterId = planForm.adapterId.trim();
                          req.jobTemplateId = Number(planForm.jobTemplateId);
                        }
                        void act("automationPlanCreate", req, "Automation plan created (read-only)");
                      }}>
                      Create plan</Button>
                  </div>
                  <p><small>Run a plan via Changesets: driver = plan driver, target payload
                    {"{ planId, planHash }"} per frozen device, max-fail 0.</small></p>
                </>) : <p><small>Read-only: automation:write is required to create plans.</small></p>}
              </Card>
            </div>
          ) : null}

          {tab === "writeback" ? (
            <div style={{ display: "grid", gridTemplateColumns: "1fr 400px", gap: 16, alignItems: "start" }}>
              <div>
                <Card>
                  <h2>Writeback — governed NetBox (T7)</h2>
                  <p><small>Update-only, single object, registered <strong>molecule_*</strong>
                    custom fields only — never ordinary fields, create/delete or bulk.
                    Human-confirmed PK binding, immutable manifest + dry-run, spine
                    approval with a 60-minute execution window, ETag/If-Match CAS
                    (unproven blocks), durable outbox and independent read-back.
                    With a disabled NetBox adapter this runs
                    <strong> lab-simulated</strong> and records say so.</small></p>
                  <p>ETag CAS required:{" "}
                    <Badge tone="warning">{wbStatus ? String(wbStatus.etagCasRequired) : "unknown"}</Badge>{" "}
                    approval window: {wbStatus ? `${wbStatus.approvalWindowMinutes}m` : "unknown"}</p>
                  {(wbStatus?.adapters ?? []).map((a: any) => (
                    <p key={a.adapterId}><small>NetBox adapter <code>{a.slug}</code>:{" "}
                      {a.real ? "real (netbox-adapter)" : `lab-simulated — ${a.reason}`}
                      {" "}(enabled={String(a.enabled)}, auth={a.authScheme},
                      vaultRef={String(a.vaultRefConfigured)})</small></p>))}
                  {wbProbe ? <p><small>Probe: transport={wbProbe.object?.transport}{" "}
                    status={wbProbe.object?.status} path={wbProbe.object?.path} etagPresent={String(wbProbe.object?.etagPresent)} conditionalGET={String(wbProbe.object?.conditionalGetStatus)} stalePATCH={String(wbProbe.object?.staleIfMatchPatchStatus)} etagState={wbProbe.object?.etagState}{" "}
                    writeAllowed={String(wbProbe.writeAllowed)} — {wbProbe.note}</small></p> : null}
                </Card>
                <Card>
                  <h2>Registered fields ({wbFields.length})</h2>
                  {wbFields.length === 0
                    ? <EmptyState title="No molecule_* fields registered"
                        description="An admin registers each writable field per adapter/object type." />
                    : <table className="data-table"><thead><tr>
                        <th>Field</th><th>Object</th><th>Type</th><th>Authority</th><th>Enabled</th>
                      </tr></thead>
                      <tbody>{wbFields.map((r) => (
                        <tr key={r.id}><td><code>{r.fieldName}</code></td><td>{r.objectType}</td>
                          <td>{r.valueType}</td><td>{r.authority}</td>
                          <td>{String(r.enabled)}</td></tr>))}</tbody></table>}
                </Card>
                <Card>
                  <h2>Bindings ({wbBindings.length})</h2>
                  {wbBindings.length === 0
                    ? <EmptyState title="No confirmed PK bindings"
                        description="Confirm a device to NetBox PK binding explicitly; never inferred." />
                    : <table className="data-table"><thead><tr>
                        <th>Device</th><th>External</th><th>State</th><th>Confirmed by</th><th></th>
                      </tr></thead>
                      <tbody>{wbBindings.map((r) => (
                        <tr key={r.id}><td><code>{shortHash(r.entityId)}</code></td>
                          <td>{r.externalType} pk={r.externalPk}</td>
                          <td><Badge tone={tone(r.state)}>{r.state}</Badge></td>
                          <td>{r.confirmedBy}</td>
                          <td><Button loading={busy} onClick={async () => { const res: any = await act("writebackProbe",
                            { bindingId: r.id }, "Probe complete"); if (res?.data) setWbProbe(res.data); }}>Probe ETag</Button></td>
                        </tr>))}</tbody></table>}
                </Card>
                <Card>
                  <h2>Proposals ({wbProposals.length})</h2>
                  {wbProposals.length === 0
                    ? <EmptyState title="No writeback proposals yet"
                        description="Create a proposal for a dry-run diff + manifest; approval happens on the changeset." />
                    : <table className="data-table"><thead><tr>
                        <th>Object</th><th>Changes</th><th>Status</th><th>ETag</th><th>Transport</th><th></th>
                      </tr></thead>
                      <tbody>{wbProposals.map((r) => (
                        <tr key={r.id}>
                          <td>{r.externalType} pk={r.externalPk}
                            {r.simulated ? <><br /><small>simulated</small></> : null}</td>
                          <td>{(r.changes ?? []).map((c: any) =>
                            `${c.field}: ${JSON.stringify(c.from)} -> ${JSON.stringify(c.to)}`).join("; ")}</td>
                          <td><Badge tone={tone(r.status)}>{r.status}</Badge></td>
                          <td>{r.etagState}</td><td>{r.transport}</td>
                          <td>
                            <Button loading={busy} onClick={() => void act("writebackReconcile",
                              { proposalId: r.id }, "Reconciled by read-back")}>Reconcile</Button>{" "}
                            <Button loading={busy} onClick={() => void act("writebackCompensate",
                              { proposalId: r.id }, "Compensation proposal created")}>Compensate</Button>
                          </td>
                        </tr>))}</tbody></table>}
                </Card>
                <Card>
                  <h2>Outbox ({wbOutbox.length})</h2>
                  {wbOutbox.length === 0
                    ? <EmptyState title="Outbox empty" description="Durable send/read-back states appear here." />
                    : <table className="data-table"><thead><tr>
                        <th>State</th><th>HTTP</th><th>Message</th><th>When</th>
                      </tr></thead>
                      <tbody>{wbOutbox.map((r) => (
                        <tr key={r.id}><td><Badge tone={tone(r.state)}>{r.state}</Badge></td>
                          <td>{show(r.httpStatus)}</td><td>{r.message}</td>
                          <td>{show(r.updatedAt)}</td></tr>))}</tbody></table>}
                </Card>
              </div>
              <Card>
                <h2>Register / bind / propose</h2>
                <TextField id="wb-adapter" label="NetBox adapter ID/slug" required value={wbForm.adapterId}
                  onChange={(e: any) => setWbForm({ ...wbForm, adapterId: e.target.value })} />
                {canWritebackAdmin ? (<>
                  <TextField id="wb-field" label="molecule_* field" required value={wbForm.fieldName}
                    onChange={(e: any) => setWbForm({ ...wbForm, fieldName: e.target.value })} />
                  <Select id="wb-vtype" label="Value type" value={wbForm.valueType}
                    onChange={(e: any) => setWbForm({ ...wbForm, valueType: e.target.value })}>
                    <option value="string">string</option><option value="integer">integer</option>
                    <option value="boolean">boolean</option><option value="number">number</option>
                  </Select>
                  <div style={{ margin: "8px 0" }}>
                    <Button loading={busy} disabled={!wbForm.adapterId.trim() || !wbForm.fieldName.trim()}
                      onClick={() => void act("writebackFieldRegister", {
                        adapterId: wbForm.adapterId.trim(), objectType: "dcim.device",
                        fieldName: wbForm.fieldName.trim(), valueType: wbForm.valueType,
                      }, "Field registered")}>Register field (admin)</Button>
                  </div>
                  <Textarea id="wb-lab" label="Lab object custom fields (JSON, simulated only)" rows={3}
                    value={wbForm.labFields}
                    onChange={(e: any) => setWbForm({ ...wbForm, labFields: e.target.value })} />
                </>) : <p><small>writeback:admin required to register fields / seed lab objects.</small></p>}
                {canWritebackWrite ? (<>
                  <TextField id="wb-device" label="SoT device ID" value={wbForm.deviceId}
                    onChange={(e: any) => setWbForm({ ...wbForm, deviceId: e.target.value })} />
                  <TextField id="wb-pk" label="NetBox PK" value={wbForm.externalPk}
                    onChange={(e: any) => setWbForm({ ...wbForm, externalPk: e.target.value })} />
                  <div style={{ margin: "8px 0", display: "flex", gap: 8 }}>
                    <Button loading={busy} disabled={!wbForm.adapterId.trim() || !wbForm.deviceId.trim() || !wbForm.externalPk.trim()}
                      onClick={() => void act("writebackBindingConfirm", {
                        adapterId: wbForm.adapterId.trim(), deviceId: wbForm.deviceId.trim(),
                        externalType: "dcim.device", externalPk: Number(wbForm.externalPk),
                        confirm: true,
                      }, "Binding confirmed")}>Confirm PK binding</Button>
                    {canWritebackAdmin ? (
                      <Button loading={busy} disabled={!wbForm.adapterId.trim() || !wbForm.externalPk.trim()}
                        onClick={() => {
                          let customFields: any;
                          try { customFields = JSON.parse(wbForm.labFields || "{}"); }
                          catch (e: any) { toast.error(`Invalid JSON: ${e.message}`); return; }
                          void act("writebackLabObjectUpsert", {
                            adapterId: wbForm.adapterId.trim(), externalType: "dcim.device",
                            externalPk: Number(wbForm.externalPk), customFields,
                          }, "Lab object seeded (simulated)");
                        }}>Seed lab object</Button>) : null}
                  </div>
                  <TextField id="wb-binding" label="Binding ID" value={wbForm.bindingId}
                    onChange={(e: any) => setWbForm({ ...wbForm, bindingId: e.target.value })} />
                  <Textarea id="wb-changes" label="Changes (JSON molecule_* only)" rows={4}
                    value={wbForm.changes}
                    onChange={(e: any) => setWbForm({ ...wbForm, changes: e.target.value })} />
                  <div style={{ marginTop: 12 }}>
                    <Button variant="primary" loading={busy} disabled={!wbForm.bindingId.trim()}
                      onClick={() => {
                        let changes: any;
                        try { changes = JSON.parse(wbForm.changes || "{}"); }
                        catch (e: any) { toast.error(`Invalid JSON: ${e.message}`); return; }
                        void act("writebackProposalCreate",
                          { bindingId: wbForm.bindingId.trim(), changes },
                          "Proposal created — plan/approve/run its changeset");
                      }}>Create proposal (dry-run)</Button>
                  </div>
                  <p><small>Then plan, submit, approve (different user) and run the
                    changeset within 60 minutes.</small></p>
                </>) : <p><small>Read-only: writeback:write is required.</small></p>}
              </Card>
            </div>
          ) : null}

          {tab === "discovery" ? (
            <div style={{ display: "grid", gridTemplateColumns: "1fr 400px", gap: 16, alignItems: "start" }}>
              <div>
                <Card>
                  <h2>Discovery — signed scope, facts-only (T8)</h2>
                  <p><small>Scope is frozen under a hash and signed by a different
                    admin (SoD) before any run: at most <strong>256 literal
                    RFC1918/ULA addresses</strong>, SSH:22 with OOB host-key pins
                    and/or SNMPv3 authPriv only, vault-ref credentials
                    (max 2 auth attempts), typed facts only — no running-config,
                    pcap, neighbor crawl or schedule. Drafts expire in 7 days and
                    promote (promoter ≠ run creator) into SoT <strong>draft</strong>.
                    Transport mode is frozen into the scope: simulated = lab
                    targets (<strong>lab-simulated</strong>), shadow/real = real SSH
                    behind the Transports enable flag + kill switch (shadow drafts
                    never promote); SNMPv3 authPriv real collection runs
                    behind the snmpv3Discovery flag + kill switch, gated
                    scopes report <strong>unknown</strong>.</small></p>
                  <p>Cap: {discStatus ? discStatus.maxAddresses : "unknown"} addresses ·
                    breaker: {discStatus ? discStatus.breakerThreshold : "unknown"} consecutive failures ·
                    draft TTL: {discStatus ? `${discStatus.draftTtlDays}d` : "unknown"}</p>
                </Card>
                <Card>
                  <h2>Scopes ({discScopes.length})</h2>
                  {discScopes.length === 0
                    ? <EmptyState title="No discovery scopes" description="Create a scope, then a different admin signs/freezes it." />
                    : <table className="data-table"><thead><tr>
                        <th>Name</th><th>Addresses</th><th>Mode (frozen)</th><th>Status</th><th>Hash</th><th>Created by</th><th></th>
                      </tr></thead>
                      <tbody>{discScopes.map((r) => (
                        <tr key={r.id}><td>{r.name}</td><td>{(r.addresses ?? []).length}</td><td>{show(r.transportMode)}</td>
                          <td><Badge tone={tone(r.status)}>{r.status}</Badge></td>
                          <td><code>{shortHash(r.scopeHash)}</code></td><td>{r.createdBy}</td>
                          <td>
                            {r.status === "draft" && canDiscoveryAdmin ? (
                              <Button loading={busy} onClick={() => void act("discoveryScopeSign",
                                { id: r.id, scopeHash: r.scopeHash, confirm: true },
                                "Scope signed/frozen")}>Sign (admin, SoD)</Button>) : null}{" "}
                            {r.status === "signed" && canDiscoveryWrite ? (
                              <Button loading={busy} onClick={() => void act("discoveryRunCreate",
                                { scopeId: r.id }, "Discovery run finished")}>Run</Button>) : null}
                          </td></tr>))}</tbody></table>}
                </Card>
                <Card>
                  <h2>Runs ({discRuns.length})</h2>
                  {discRuns.length === 0
                    ? <EmptyState title="No discovery runs" description="Runs execute only signed scopes; unknown stays unknown." />
                    : <table className="data-table"><thead><tr>
                        <th>Status</th><th>Mode</th><th>Discovered</th><th>Unknown</th><th>Failed</th><th>Breaker</th><th>Simulated</th>
                      </tr></thead>
                      <tbody>{discRuns.map((r) => (
                        <tr key={r.id}><td><Badge tone={tone(r.status)}>{r.status}</Badge></td><td>{show(r.transportMode)}</td>
                          <td>{r.discovered}/{r.total}</td><td>{r.unknown}</td><td>{r.failed}</td>
                          <td>{String(r.breakerOpen)}</td><td>{String(r.simulated)}</td></tr>))}</tbody></table>}
                </Card>
                <Card>
                  <h2>Draft facts ({discDrafts.length})</h2>
                  {discDrafts.length === 0
                    ? <EmptyState title="No draft facts" description="Discovered facts land here for SoD promotion into SoT draft." />
                    : <table className="data-table"><thead><tr>
                        <th>Address</th><th>Hostname</th><th>Mode</th><th>Status</th><th>Expires</th><th>Simulated</th><th></th>
                      </tr></thead>
                      <tbody>{discDrafts.map((r) => (
                        <tr key={r.id}><td>{r.address}</td><td>{show(r.facts?.hostname)}</td><td>{show(r.transportMode)}</td>
                          <td><Badge tone={tone(r.status)}>{r.status}</Badge></td>
                          <td>{show(r.expiresAt)}</td><td>{String(r.simulated)}</td>
                          <td>{r.status === "draft" && canDiscoveryWrite ? (<>
                            <Button loading={busy} onClick={() => void act("discoveryDraftPromote",
                              { id: r.id, confirm: true }, "Promoted to SoT draft")}>Promote (SoD)</Button>{" "}
                            <Button loading={busy} onClick={() => void act("discoveryDraftReject",
                              { id: r.id }, "Draft rejected")}>Reject</Button></>) : null}</td>
                        </tr>))}</tbody></table>}
                </Card>
              </div>
              <Card>
                <h2>Create scope / seed lab</h2>
                {canDiscoveryWrite ? (<>
                  <TextField id="disc-name" label="Scope name" required value={discForm.name}
                    onChange={(e: any) => setDiscForm({ ...discForm, name: e.target.value })} />
                  <Select id="disc-site" label="SoT site (selected UUID is used)" value={discForm.siteId}
                    onChange={(e: any) => setDiscForm({ ...discForm, siteId: e.target.value })}>
                    <option value="">— select site —</option>
                    {discSites.map((s: Row) => (
                      <option key={s.id} value={s.id}>{s.name ?? s.slug ?? s.id} ({s.slug ?? s.status ?? ""})</option>))}
                  </Select>
                  {discSites.length === 0 ? <p><small>No SoT sites loaded — create/sync a site first (SoT tab); site UUID is required, never typed.</small></p> : null}
                  <Textarea id="disc-targets" label="Targets (literal RFC1918/ULA IPs/CIDRs, comma separated, ≤256)" rows={3}
                    value={discForm.targets}
                    onChange={(e: any) => setDiscForm({ ...discForm, targets: e.target.value })} />
                  <Textarea id="disc-collectors" label="Collectors (JSON: ssh hostKeyPins / snmpv3 authPriv)" rows={4}
                    value={discForm.collectors}
                    onChange={(e: any) => setDiscForm({ ...discForm, collectors: e.target.value })} />
                  <Select id="disc-mode" label="Transport mode (frozen into signed scope)"
                    value={discForm.transportMode}
                    onChange={(e: any) => setDiscForm({ ...discForm, transportMode: e.target.value })}>
                    <option value="">global default</option>
                    <option value="simulated">simulated (lab)</option>
                    <option value="shadow">shadow (real read-only, drafts never promote)</option>
                    <option value="real">real (real read-only, SoD promotion)</option>
                  </Select>
                  <TextField id="disc-refs" label="Vault credential refs (secret IDs, comma separated, ≤2)" required
                    value={discForm.credentialRefs}
                    onChange={(e: any) => setDiscForm({ ...discForm, credentialRefs: e.target.value })} />
                  <div style={{ margin: "8px 0" }}>
                    <Button variant="primary" loading={busy}
                      disabled={!discForm.name.trim() || !discForm.siteId.trim() || !discForm.targets.trim()}
                      onClick={() => {
                        let collectors: any;
                        try { collectors = JSON.parse(discForm.collectors || "[]"); }
                        catch (e: any) { toast.error(`Invalid JSON: ${e.message}`); return; }
                        const req: Row = {
                          name: discForm.name.trim(), siteId: discForm.siteId.trim(),
                          targets: commaList(discForm.targets), collectors,
                          credentialRefs: commaList(discForm.credentialRefs),
                        };
                        if (discForm.transportMode) req.transportMode = discForm.transportMode;
                        void act("discoveryScopeCreate", req,
                          "Scope created (draft — needs admin sign)");
                      }}>Create scope</Button>
                  </div>
                </>) : <p><small>Read-only: discovery:write is required.</small></p>}
                {canDiscoveryAdmin ? (<>
                  <TextField id="disc-lab-addr" label="Lab target address (simulated)" value={discForm.labAddress}
                    onChange={(e: any) => setDiscForm({ ...discForm, labAddress: e.target.value })} />
                  <Textarea id="disc-lab-facts" label="Lab facts (JSON typed facts only)" rows={3}
                    value={discForm.labFacts}
                    onChange={(e: any) => setDiscForm({ ...discForm, labFacts: e.target.value })} />
                  <Select id="disc-lab-fault" label="Lab fault" value={discForm.labFault}
                    onChange={(e: any) => setDiscForm({ ...discForm, labFault: e.target.value })}>
                    <option value="">none</option><option value="timeout">timeout</option>
                    <option value="auth-failed">auth-failed</option>
                    <option value="hostkey-mismatch">hostkey-mismatch</option>
                  </Select>
                  <div style={{ marginTop: 8 }}>
                    <Button loading={busy} disabled={!discForm.labAddress.trim()}
                      onClick={() => {
                        let facts: any;
                        try { facts = JSON.parse(discForm.labFacts || "{}"); }
                        catch (e: any) { toast.error(`Invalid JSON: ${e.message}`); return; }
                        const req: Row = { address: discForm.labAddress.trim(), facts };
                        if (discForm.labFault) req.fault = discForm.labFault;
                        void act("discoveryLabTargetUpsert", req, "Lab target seeded (simulated)");
                      }}>Seed lab target</Button>
                  </div>
                </>) : <p><small>discovery:admin required to seed lab targets / sign scopes.</small></p>}
              </Card>
            </div>
          ) : null}

          {tab === "queen" ? (
            <div style={{ display: "grid", gridTemplateColumns: "1fr 400px", gap: 16, alignItems: "start" }}>
              <div>
                <Card>
                  <h2>Queen — notification-only typed events (T9)</h2>
                  <p><small>In-process event distribution only: Queen carries
                    <strong> facts, never commands</strong> — no imperative or
                    secret payloads, no webhooks, no orchestration or approval.
                    Durable outbox with dedupe, per-subscriber deliveries under
                    claim leases with fencing tokens, bounded attempts into the
                    DLQ, and bounded <strong>7-day replay</strong>. Discovery and
                    writeback events land here automatically.</small></p>
                  <p>Kill switch: <strong>{queenStatus ? String(queenStatus.killSwitchEngaged) : "unknown"}</strong> ·
                    events: {queenStatus?.counts?.events ?? "unknown"} ·
                    pending: {queenStatus?.counts?.pending ?? "unknown"} ·
                    claimed: {queenStatus?.counts?.claimed ?? "unknown"} ·
                    acked: {queenStatus?.counts?.acked ?? "unknown"} ·
                    DLQ: {queenStatus?.counts?.dead ?? "unknown"}</p>
                  {canQueenAdmin ? (
                    <Button loading={busy} onClick={() => void act("queenKillSwitchSet",
                      { engaged: !(queenStatus?.killSwitchEngaged), confirm: true,
                        reason: "gui toggle" },
                      queenStatus?.killSwitchEngaged ? "Kill switch cleared" : "Kill switch engaged")}>
                      {queenStatus?.killSwitchEngaged ? "Clear kill switch" : "Engage kill switch"}
                    </Button>) : null}
                </Card>
                <Card>
                  <h2>Subscriptions ({queenSubs.length})</h2>
                  {queenSubs.length === 0
                    ? <EmptyState title="No subscriptions" description="Create one for explicit registered event types (no wildcard)." />
                    : <table className="data-table"><thead><tr>
                        <th>Name</th><th>Event types</th><th>Max attempts</th><th>Enabled</th><th></th>
                      </tr></thead>
                      <tbody>{queenSubs.map((r) => (
                        <tr key={r.id}><td>{r.name}</td>
                          <td>{(r.eventTypes ?? []).join(", ")}</td>
                          <td>{r.maxAttempts}</td><td>{String(r.enabled)}</td>
                          <td>{canQueenWrite ? (<>
                            <Button loading={busy} onClick={() => void act("queenDeliveryClaim",
                              { subscriptionId: r.id, workerId: queenForm.workerId, limit: 10 },
                              "Claimed deliveries (see Deliveries)")}>Claim</Button>{" "}
                            <Button loading={busy} onClick={() => void act("queenReplay",
                              { subscriptionId: r.id, fromSequence: 0, limit: 100, confirm: true },
                              "Replay queued (7d window)")}>Replay 7d</Button>{" "}
                            <Button loading={busy} onClick={() => void act("queenSubscriptionSetEnabled",
                              { id: r.id, enabled: !r.enabled },
                              r.enabled ? "Subscription disabled" : "Subscription enabled")}>
                              {r.enabled ? "Disable" : "Enable"}</Button>
                          </>) : null}</td></tr>))}</tbody></table>}
                </Card>
                <Card>
                  <h2>Deliveries ({queenDeliveries.length})</h2>
                  {queenDeliveries.length === 0
                    ? <EmptyState title="No deliveries" description="Publish a typed event or wait for discovery/writeback events." />
                    : <table className="data-table"><thead><tr>
                        <th>Seq</th><th>Event</th><th>State</th><th>Attempts</th><th>Lease</th><th></th>
                      </tr></thead>
                      <tbody>{queenDeliveries.map((r) => (
                        <tr key={r.id}><td>{r.seq}</td><td>{r.event?.eventType}</td>
                          <td><Badge tone={tone(r.state)}>{r.state}</Badge></td>
                          <td>{r.attempts}/{r.maxAttempts}</td>
                          <td>{show(r.leaseOwner)}</td>
                          <td>{r.state === "claimed" && canQueenWrite ? (<>
                            <Button loading={busy} onClick={() => void act("queenDeliveryAck",
                              { deliveryId: r.id, workerId: r.leaseOwner, fencingToken: r.fencingToken },
                              "Delivery acked")}>Ack</Button>{" "}
                            <Button loading={busy} onClick={() => void act("queenDeliveryNack",
                              { deliveryId: r.id, workerId: r.leaseOwner, fencingToken: r.fencingToken,
                                error: "gui nack" },
                              "Delivery nacked")}>Nack</Button>
                          </>) : null}</td></tr>))}</tbody></table>}
                </Card>
                <Card>
                  <h2>Dead-letter queue ({queenDlq.length})</h2>
                  {queenDlq.length === 0
                    ? <EmptyState title="DLQ empty" description="Deliveries that exhaust attempts land here." />
                    : <table className="data-table"><thead><tr>
                        <th>Seq</th><th>Event</th><th>Attempts</th><th>Last error</th><th></th>
                      </tr></thead>
                      <tbody>{queenDlq.map((r) => (
                        <tr key={r.id}><td>{r.seq}</td><td>{r.event?.eventType}</td>
                          <td>{r.attempts}/{r.maxAttempts}</td><td>{show(r.lastError)}</td>
                          <td>{canQueenAdmin ? (
                            <Button loading={busy} onClick={() => void act("queenDlqRequeue",
                              { deliveryId: r.id, confirm: true }, "Requeued from DLQ")}>Requeue</Button>
                          ) : null}</td></tr>))}</tbody></table>}
                </Card>
                <Card>
                  <h2>Outbox events ({queenEvents.length})</h2>
                  {queenEvents.length === 0
                    ? <EmptyState title="No events" description="Typed notifications appear here with monotonic sequence." />
                    : <table className="data-table"><thead><tr>
                        <th>Seq</th><th>Type</th><th>Entity</th><th>Producer</th><th>Expires</th>
                      </tr></thead>
                      <tbody>{queenEvents.map((r) => (
                        <tr key={r.id}><td>{r.seq}</td><td>{r.eventType}</td>
                          <td>{r.entityType}/{show(r.entityId)}</td><td>{r.producer}</td>
                          <td>{show(r.expiresAt)}</td></tr>))}</tbody></table>}
                </Card>
              </div>
              <Card>
                <h2>Subscribe / publish</h2>
                {canQueenWrite ? (<>
                  <TextField id="queen-sub-name" label="Subscription name" required value={queenForm.subName}
                    onChange={(e: any) => setQueenForm({ ...queenForm, subName: e.target.value })} />
                  <Textarea id="queen-sub-types" label="Event types (registered, comma separated, no wildcard)" rows={2}
                    value={queenForm.subTypes}
                    onChange={(e: any) => setQueenForm({ ...queenForm, subTypes: e.target.value })} />
                  <TextField id="queen-sub-attempts" label="Max attempts (1-5, then DLQ)" value={queenForm.maxAttempts}
                    onChange={(e: any) => setQueenForm({ ...queenForm, maxAttempts: e.target.value })} />
                  <div style={{ margin: "8px 0" }}>
                    <Button variant="primary" loading={busy} disabled={!queenForm.subName.trim()}
                      onClick={() => void act("queenSubscriptionCreate", {
                        name: queenForm.subName.trim(),
                        eventTypes: commaList(queenForm.subTypes),
                        maxAttempts: Number(queenForm.maxAttempts) || 3,
                      }, "Subscription created")}>Create subscription</Button>
                  </div>
                  <TextField id="queen-ev-type" label="Publish event type (registered)" required value={queenForm.eventType}
                    onChange={(e: any) => setQueenForm({ ...queenForm, eventType: e.target.value })} />
                  <TextField id="queen-ev-entity" label="Entity ID" required value={queenForm.entityId}
                    onChange={(e: any) => setQueenForm({ ...queenForm, entityId: e.target.value })} />
                  <TextField id="queen-ev-dedupe" label="Dedupe key" required value={queenForm.dedupeKey}
                    onChange={(e: any) => setQueenForm({ ...queenForm, dedupeKey: e.target.value })} />
                  <Textarea id="queen-ev-payload" label="Payload (JSON notification only — no commands/secrets)" rows={3}
                    value={queenForm.payload}
                    onChange={(e: any) => setQueenForm({ ...queenForm, payload: e.target.value })} />
                  <TextField id="queen-worker" label="Claim worker ID" value={queenForm.workerId}
                    onChange={(e: any) => setQueenForm({ ...queenForm, workerId: e.target.value })} />
                  <div style={{ marginTop: 8 }}>
                    <Button loading={busy}
                      disabled={!queenForm.entityId.trim() || !queenForm.dedupeKey.trim()}
                      onClick={() => {
                        let payload: any;
                        try { payload = JSON.parse(queenForm.payload || "{}"); }
                        catch (e: any) { toast.error(`Invalid JSON: ${e.message}`); return; }
                        void act("queenEventPublish", {
                          eventType: queenForm.eventType.trim(), entityType: "manual",
                          entityId: queenForm.entityId.trim(),
                          dedupeKey: queenForm.dedupeKey.trim(), payload,
                        }, "Event published to outbox");
                      }}>Publish notification</Button>
                  </div>
                </>) : <p><small>Read-only: queen:write is required.</small></p>}
              </Card>
            </div>
          ) : null}

          {tab === "transports" ? (
            <div style={{ display: "grid", gridTemplateColumns: "1fr 400px", gap: 16, alignItems: "start" }}>
              <div>
                <Card>
                  <h2>Transports — real collection governance (#86)</h2>
                  <p><small>Mode (<strong>simulated / shadow / real</strong>) is
                    <strong> frozen into each signed discovery scope</strong>; changing
                    the global default never alters a signed scope or run. Shadow
                    collects read-only from real devices but its drafts can never
                    be promoted. Per-transport enable flags <strong>default off</strong>;
                    a disabled transport or the kill switch makes <strong>no
                    connection</strong> and reports unknown. Relay apply and NetBox
                    writeback are separate flags below, each default off.</small></p>
                  <p>Default mode: <strong>{transportStatus?.settings?.defaultMode ?? "unknown"}</strong> ·
                    Kill switch: <strong>{transportStatus ? String(transportStatus.settings.killSwitch) : "unknown"}</strong> ·
                    updated by {show(transportStatus?.settings?.updatedBy)}</p>
                  {canTransportAdmin ? (<>
                    {["simulated", "shadow", "real"].map((m) => (
                      <span key={m}><Button loading={busy}
                        disabled={transportStatus?.settings?.defaultMode === m}
                        onClick={() => void act("transportSettingsSet",
                          { confirm: true, defaultMode: m, reason: "gui default mode" },
                          `Default mode ${m} (new scopes only)`)}>Default: {m}</Button>{" "}</span>
                    ))}
                    <Button loading={busy} onClick={() => void act("transportSettingsSet",
                      { confirm: true, killSwitch: !(transportStatus?.settings?.killSwitch),
                        reason: "gui toggle" },
                      transportStatus?.settings?.killSwitch ? "Kill switch released" : "Kill switch engaged")}>
                      {transportStatus?.settings?.killSwitch ? "Release kill switch" : "Engage kill switch"}
                    </Button>
                  </>) : <p><small>transport:admin required to change settings.</small></p>}
                </Card>
                <Card>
                  <h2>Per-transport flags (default off)</h2>
                  <table className="data-table"><thead><tr>
                    <th>Transport</th><th>Enabled</th><th>Available</th><th>Note</th><th></th>
                  </tr></thead>
                  <tbody>{TRANSPORT_FLAGS.map((f) => {
                    const r: Row = (transportStatus?.transports ?? []).find((x: Row) => x.key === f.key)
                      ?? { key: f.key, enabled: "unknown", available: "unknown", note: "status unavailable — unknown, not disabled" };
                    return (
                    <tr key={r.key}><td>{f.label}<br /><small>{r.key}</small></td><td>{String(r.enabled)}</td>
                      <td>{String(r.available)}</td><td><small>{r.note}</small></td>
                      <td>{canTransportAdmin && r.available ? (
                        <Button loading={busy} onClick={() => void act("transportSettingsSet",
                          { confirm: true, enabled: { [r.key]: !r.enabled }, reason: "gui toggle" },
                          r.enabled ? `${r.key} disabled` : `${r.key} enabled`)}>
                          {r.enabled ? "Disable" : "Enable"}</Button>) : null}</td></tr>); })}
                  </tbody></table>
                  <p><small>SSH fixed commands: {(transportStatus?.sshFixedCommands ?? []).join(", ") || "unknown"} ·
                    output cap {transportStatus?.sshOutputCapBytes ?? "unknown"} bytes ·
                    {show(transportStatus?.mutation)}</small></p>
                </Card>
              </div>
              <Card>
                <h2>Settings changes ({transportChanges.length})</h2>
                {transportChanges.length === 0
                  ? <EmptyState title="No changes" description="Admin settings changes are ledgered here." />
                  : <table className="data-table"><thead><tr>
                      <th>When</th><th>By</th><th>Mode</th><th>Kill</th><th>Reason</th>
                    </tr></thead>
                    <tbody>{transportChanges.map((r) => (
                      <tr key={r.id}><td>{show(r.changedAt)}</td><td>{r.changedBy}</td>
                        <td>{show(r.after?.defaultMode)}</td>
                        <td>{String(r.after?.killSwitch)}</td><td>{show(r.reason)}</td></tr>))}
                    </tbody></table>}
              </Card>
            </div>
          ) : null}
        </>
      )}
      <ConfirmDialog open={pendingDelete} title="Delete var set?"
        description={selectedVarSet
          ? `${selectedVarSet.name} (${selectedVarSet.scopeType}${selectedVarSet.scopeKey ? ` ${selectedVarSet.scopeKey}` : ""}) will be removed. Future renders will no longer see its vars. This cannot be undone.`
          : ""}
        confirmLabel="Delete" loading={busy}
        onCancel={() => setPendingDelete(false)} onConfirm={() => void removeVarSet()} />
    </div>
  );
}
