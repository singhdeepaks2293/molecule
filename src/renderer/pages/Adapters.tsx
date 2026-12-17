import { useCallback, useEffect, useState } from "react";
import { Badge, Button, Card, PageHeader, Select, Tabs, TextField } from "../components/primitives";
import { ConfirmDialog, EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { getApi, hasPermission } from "../lib/api";
import { useToast } from "../lib/toast";

/**
 * #83 T3 Adapters: typed external-system connections (NetBox,
 * Nautobot, GitHub, GitLab, Jira, ServiceNow, AWX, custom).
 * Credentials are referenced by vault secret id only — a secret
 * value is never entered or shown here. Health is honest:
 * unknown stays muted, never green. Only NetBox syncs in T3;
 * other types are health-only until their sync slice lands, and
 * custom has no generic request execution. The engine enforces
 * adapter:write / adapter:admin (delete, and the private-network
 * / insecure-HTTP flags); this page only presents.
 */
type Row = Record<string, any>;
const api = () => getApi() as any;
const call = (name: string, req?: any) => api()[name](req ?? {});
const items = (res: any): Row[] => (res?.ok ? (res.data?.items ?? res.data ?? []) : []);

const TYPES = [
  { id: "netbox", label: "NetBox" }, { id: "nautobot", label: "Nautobot" }, { id: "netsot", label: "netsot" },
  { id: "github", label: "GitHub" }, { id: "gitlab", label: "GitLab" },
  { id: "itsm", label: "itsm-bridge" },
  { id: "jira", label: "Jira" }, { id: "servicenow", label: "ServiceNow" },
  { id: "awx", label: "AWX" }, { id: "custom", label: "Custom" },
];

function healthTone(status: string): any {
  if (status === "healthy") return "ok";
  if (status === "unhealthy") return "danger";
  return "muted"; // unknown is never green
}
function statusTone(status: string): any {
  if (["succeeded", "completed", "ok", "resolved"].includes(status)) return "ok";
  if (["failed", "error"].includes(status)) return "danger";
  if (["running", "open", "pending", "pending-approval", "approved"].includes(status)) return "warning";
  if (["rejected"].includes(status)) return "danger";
  return "muted";
}
const show = (v: any) => (v === null || v === undefined || v === "" ? "—" : String(v));
const showVal = (v: any) =>
  v === null || v === undefined ? "—" : typeof v === "object" ? JSON.stringify(v) : String(v);

interface Form {
  name: string; slug: string; baseUrl: string; vaultRef: string;
  authScheme: string; healthPath: string;
  allowPrivateNetwork: boolean; allowInsecureHttp: boolean; enabled: boolean; transport: string; instanceId: string; autoCreateEndpoints: boolean;
}
const blankForm = (info?: Row): Form => ({
  name: "", slug: "", baseUrl: "", vaultRef: "",
  authScheme: info?.authSchemes?.[0] ?? "none",
  healthPath: info?.defaultHealthPath ?? "",
  allowPrivateNetwork: false, allowInsecureHttp: false, enabled: true, transport: "direct", instanceId: "", autoCreateEndpoints: false,
});

export function AdaptersPage() {
  const toast = useToast();
  const canWrite = hasPermission("adapter:write");
  const canAdmin = hasPermission("adapter:admin");
  const [type, setType] = useState("netbox");
  const [typeInfo, setTypeInfo] = useState<Row[]>([]);
  const [rows, setRows] = useState<Row[]>([]);
  const [selected, setSelected] = useState<Row | null>(null);
  const [form, setForm] = useState<Form>(blankForm());
  const [bindings, setBindings] = useState<Row[]>([]);
  const [runs, setRuns] = useState<Row[]>([]);
  const [conflicts, setConflicts] = useState<Row[]>([]);
  const [tickets, setTickets] = useState<Row[]>([]);
  const [staged, setStaged] = useState<Row[]>([]);
  const [commentBody, setCommentBody] = useState("");
  // #101 auto-trigger wiring form + tables
  // #103 webhook pull card (secret shown once, then cleared)
  const [webhook, setWebhook] = useState<Row | null>(null);
  const [webhookSecret, setWebhookSecret] = useState("");
  const [wirings, setWirings] = useState<Row[]>([]);
  const [triggers, setTriggers] = useState<Row[]>([]);
  const [wfDefId, setWfDefId] = useState("");
  const [wiringTicketId, setWiringTicketId] = useState("");
  const [scriptName, setScriptName] = useState("");
  const [closeLoop, setCloseLoop] = useState(false); // DEFAULT OFF
  const [commentWb, setCommentWb] = useState(false);
  const canApprove = hasPermission("spine:approve") || hasPermission("adapter:admin");
  const [writeback, setWriteback] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [pendingDelete, setPendingDelete] = useState(false);
  // Credential entry (write-only): basic = username+password,
  // bearer/token/api-key/private-token = token. On save these
  // create a vault secret; adapter stores only vaultRef id.
  const [credUser, setCredUser] = useState("");
  const [credPass, setCredPass] = useState("");
  const [credToken, setCredToken] = useState("");
  const clearCred = () => { setCredUser(""); setCredPass(""); setCredToken(""); };

  const info = typeInfo.find((t) => t.type === type);
  const typeLabel = info?.label ?? TYPES.find((t) => t.id === type)?.label ?? type;
  const authSchemes: string[] = info?.authSchemes?.length ? info.authSchemes : [form.authScheme || "none"];

  const load = useCallback(async (t: string) => {
    setLoading(true); setError("");
    const [ti, list] = await Promise.all([
      call("adapterTypeList"),
      call("adapterList", { type: t }),
    ]);
    if (ti.ok) setTypeInfo(items(ti));
    if (!list.ok) setError("Could not load adapters (adapter:read required).");
    else setRows(items(list));
    setLoading(false);
  }, []);
  useEffect(() => { void load(type); }, [load, type]);
  // Once type metadata arrives, default the form to that type's
  // auth scheme / health path (initial form starts blank).
  useEffect(() => {
    if (!selected && info && !(info.authSchemes ?? []).includes(form.authScheme)) {
      setForm((f) => ({ ...f,
        authScheme: info.defaultAuthScheme ?? info.authSchemes?.[0] ?? "none",
        healthPath: f.healthPath || info.defaultHealthPath || "" }));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [info, selected]);

  const open = useCallback(async (id: string) => {
    const [ad, bd, rn, cf, tk, st, wr, tr, wh] = await Promise.all([
      call("adapterGet", { id }),
      call("adapterBindingList", { adapterId: id }),
      call("adapterSyncRunList", { adapterId: id }),
      call("adapterConflictList", { adapterId: id }),
      call("adapterItsmTicketList", { adapterId: id, limit: 200 }),
      call("adapterItsmApprovalList", { adapterId: id }),
      call("adapterItsmWiringList", { adapterId: id }),
      call("adapterItsmTriggerList", { adapterId: id }),
      call("adapterWebhookGet", { adapterId: id }),
    ]);
    if (!ad.ok) { toast.error("Could not load adapter"); return; }
    const a = ad.data;
    setSelected(a);
    setForm({
      name: a.name ?? "", slug: a.slug ?? "", baseUrl: a.baseUrl ?? "",
      vaultRef: a.vaultRef ?? "", authScheme: a.authScheme ?? "none",
      healthPath: a.healthPath ?? "",
      allowPrivateNetwork: !!a.allowPrivateNetwork,
      allowInsecureHttp: !!a.allowInsecureHttp, enabled: !!a.enabled, transport: a.transport ?? "direct", instanceId: a.instanceId ?? "", autoCreateEndpoints: !!a.autoCreateEndpoints,
    });
    setBindings(items(bd)); setRuns(items(rn)); setConflicts(items(cf));
    setTickets(items(tk)); setStaged(items(st));
    setWirings(items(wr)); setTriggers(items(tr));
    setWebhook(wh.ok ? wh.data : null); setWebhookSecret(""); clearCred();
  }, [toast]);

  const switchType = (t: string) => {
    setType(t); setSelected(null);
    setBindings([]); setRuns([]); setConflicts([]); setTickets([]); setStaged([]);
    setWirings([]); setTriggers([]); setWebhook(null); setWebhookSecret("");
    setForm(blankForm(typeInfo.find((x) => x.type === t)));
  };
  const newAdapter = () => {
    setSelected(null); setBindings([]); setRuns([]); setConflicts([]); setTickets([]); setStaged([]);
    setWebhook(null); setWebhookSecret("");
    setForm(blankForm(info));
  };

  /** Run a mutation, toast honestly, then reload list + detail. */
  const act = async (name: string, req: Row, okMsg: string, reopenId?: string) => {
    if (busy) return null;
    setBusy(true);
    const res = await call(name, req);
    setBusy(false);
    if (!res.ok) {
      toast.error(res.error?.message || "Engine refused");
      await load(type);
      if (selected) await open(selected.id);
      return null;
    }
    toast.success(okMsg);
    await load(type);
    const id = reopenId ?? res.data?.id ?? selected?.id;
    if (id) await open(id);
    return res;
  };

  const save = async () => {
    if (!form.name.trim() || !form.baseUrl.trim() || (!selected && !form.slug.trim())) {
      toast.error(selected ? "Name and base URL required" : "Name, slug and base URL required");
      return;
    }
    const fields: Row = {
      name: form.name.trim(), baseUrl: form.baseUrl.trim(),
      authScheme: form.authScheme, enabled: form.enabled,
      allowPrivateNetwork: form.allowPrivateNetwork,
      allowInsecureHttp: form.allowInsecureHttp, transport: type === "netsot" ? form.transport : "direct",
      ...(type === "itsm" ? { instanceId: form.instanceId.trim() } : {}),
      ...((type === "netbox" || type === "netsot") ? { autoCreateEndpoints: form.autoCreateEndpoints } : {}),
    };
    // Always send (empty clears on update; backend treats "" as unset).
    fields.vaultRef = form.vaultRef.trim();
    const slugForSecret = (selected?.slug ?? form.slug).trim();
    if (form.authScheme === "basic" && (credUser || credPass)) {
      if (!credUser.trim() || !credPass) {
        toast.error("Basic auth needs both username and password"); return;
      }
      const sec = await call("vaultCreateSecret", {
        name: `adapter-${slugForSecret}-basic-${Date.now()}`,
        kind: "password", value: `${credUser.trim()}:${credPass}` });
      if (!sec.ok || !sec.data?.id) {
        toast.error(sec.error?.message || "Vault secret creation failed (vault:admin required)"); return;
      }
      fields.vaultRef = sec.data.id;
    } else if (["bearer", "token", "api-key", "private-token"].includes(form.authScheme) && credToken) {
      const sec = await call("vaultCreateSecret", {
        name: `adapter-${slugForSecret}-token-${Date.now()}`,
        kind: "api-token", value: credToken });
      if (!sec.ok || !sec.data?.id) {
        toast.error(sec.error?.message || "Vault secret creation failed (vault:admin required)"); return;
      }
      fields.vaultRef = sec.data.id;
    } else if (form.authScheme !== "none" && !fields.vaultRef) {
      toast.error(form.authScheme === "basic"
        ? "Enter username + password (stored in vault) or an existing vault secret reference"
        : "Enter token (stored in vault) or an existing vault secret reference");
      return;
    }
    clearCred();
    fields.healthPath = form.healthPath.trim();
    if (selected) {
      await act("adapterUpdate",
        { id: selected.id, expectedVersion: selected.version, ...fields },
        "Adapter updated", selected.id);
    } else {
      await act("adapterCreate",
        { type, slug: form.slug.trim(), ...fields }, "Adapter created");
    }
  };

  const remove = async () => {
    if (!selected) return;
    setPendingDelete(false);
    const res = await act("adapterDelete", { id: selected.id }, "Adapter deleted", "");
    if (res) newAdapter();
  };

  const healthCheck = (a: Row) =>
    act("adapterHealthCheck", { id: a.id }, `Health check done: ${a.name}`, a.id);
  const syncNow = (a: Row) =>
    act("adapterSync", { id: a.id }, `Sync finished: ${a.name}`, a.id);
  const webhookUrl = webhook
    ? `${window.location.origin.startsWith("http") ? window.location.origin : ""}${webhook.urlPath}`
    : "";
  const copyText = async (text: string, label: string) => {
    try { await navigator.clipboard.writeText(text); toast.success(`${label} copied`); }
    catch { toast.error(`Copy failed — select and copy the ${label} manually`); }
  };
  const webhookCreateOrRotate = async () => {
    if (!selected || busy) return;
    setBusy(true);
    const res = await call("adapterWebhookCreateOrRotate", { adapterId: selected.id });
    setBusy(false);
    if (!res.ok) { toast.error(res.error?.message || "Engine refused"); return; }
    setWebhook(res.data);
    setWebhookSecret(res.data?.secret ?? "");
    toast.success("Webhook secret created — copy it now, it is shown once");
  };
  const webhookAct = async (name: string, okMsg: string) => {
    if (!selected || busy) return;
    setBusy(true);
    const res = await call(name, { adapterId: selected.id });
    setBusy(false);
    if (!res.ok) { toast.error(res.error?.message || "Engine refused"); return; }
    setWebhook(res.data); setWebhookSecret("");
    toast.success(okMsg);
  };
  const resolve = (c: Row, resolution: "accept" | "keep") =>
    act("adapterConflictResolve", { id: c.id, resolution },
      resolution === "accept" ? "External value accepted" : "Desired value kept",
      selected?.id);

  const set = (k: keyof Form) => (e: any) =>
    setForm((f) => ({ ...f, [k]: e.target.type === "checkbox" ? e.target.checked : e.target.value }));
  const check = (k: keyof Form, label: string, disabled = false) => (
    <label style={{ display: "block", marginTop: 8 }}>
      <input type="checkbox" checked={!!form[k]} disabled={disabled || !canWrite}
        onChange={set(k)} /> {label}
    </label>
  );

  return (
    <div>
      <PageHeader title="Adapters"
        description="Typed connections to external systems. Credentials are vault secret references only — never values. NetBox/netsot sync into local SoT; itsm-bridge syncs incident/change/approval into external tickets with staged approvals (SoD) and gated writeback. Custom is health-only." />
      <Tabs tabs={TYPES} active={type} onChange={switchType} ariaLabel="Adapter types" />
      {info?.description ? <p><small>{info.description}
        {info.capability ? <> · Capability: {info.capability}</> : null}
        {" "}· Sync: {(type === "netbox" || type === "netsot" || type === "itsm") ? "supported" : "later slice"}</small></p> : null}
      {error ? <ErrorState title="Could not load" description={error} />
        : loading ? <LoadingState /> : (
        <div style={{ display: "grid", gridTemplateColumns: "1fr 400px", gap: 16, alignItems: "start" }}>
          <div>
            <Card>
              <h2>{typeLabel} adapters ({rows.length})</h2>
              {rows.length === 0
                ? <EmptyState title={`No ${typeLabel} adapters yet`}
                    description={canWrite ? "Create one in the connection form." : "adapter:write is required to create one."} />
                : <table className="data-table"><thead><tr>
                    <th>Name</th><th>Health</th><th>Last sync</th><th>Enabled</th><th />
                  </tr></thead>
                  <tbody>{rows.map((a) => (
                    <tr key={a.id} onClick={() => void open(a.id)} style={{ cursor: "pointer" }}>
                      <td>{a.name}<br /><small><code>{a.slug}</code> · {show(a.baseUrl)}</small>
                        {a.healthMessage ? <><br /><small>{a.healthMessage}</small></> : null}</td>
                      <td><Badge tone={healthTone(a.healthStatus)}>{a.healthStatus ?? "unknown"}</Badge>
                        {a.healthCheckedAt ? <><br /><small>{a.healthCheckedAt}</small></> : null}</td>
                      <td>{a.lastSyncAt ? <>{a.lastSyncAt}
                          {a.lastSyncStatus ? <> <Badge tone={statusTone(a.lastSyncStatus)}>{a.lastSyncStatus}</Badge></> : null}</>
                        : "never"}</td>
                      <td>{a.enabled ? "yes" : "no"}</td>
                      <td onClick={(e) => e.stopPropagation()}>
                        {canWrite ? <Button loading={busy} onClick={() => void healthCheck(a)}>Health check</Button> : null}{" "}
                        {(type === "netbox" || type === "netsot" || type === "itsm")
                          ? (canWrite ? <Button loading={busy} onClick={() => void syncNow(a)}>Sync now</Button> : null)
                          : <small>sync later slice</small>}
                      </td>
                    </tr>))}</tbody></table>}
              {canWrite ? <div style={{ marginTop: 12 }}>
                <Button onClick={newAdapter}>New {typeLabel} adapter</Button></div> : null}
            </Card>

            {selected ? (
              <>
                {(type === "netbox" || type === "netsot" || type === "itsm") ? (
                <Card>
                  <h2>Webhook pull {webhook?.configured
                    ? <Badge tone={webhook.enabled ? "ok" : "muted"}>
                        {webhook.enabled ? "enabled" : "disabled"}</Badge>
                    : <Badge tone="muted">not configured</Badge>}</h2>
                  <p><small>#103: the external system pings this URL when data changes;
                    Molecule then pulls the same sync as Sync now (10-second debounce —
                    many pings become one sync). Keep a Cron Task as fallback if a
                    ping is missed. The secret is stored in the vault and shown
                    <b> once</b> when created/rotated.</small></p>
                  {webhook?.configured ? (<>
                    <p>Webhook URL<br /><code>{webhookUrl}</code>{" "}
                      <Button onClick={() => void copyText(webhookUrl, "Webhook URL")}>Copy URL</Button></p>
                    <p><small>
                      Last received: {show(webhook.lastReceivedAt)}
                      {webhook.lastEventType ? <> · event {webhook.lastEventType}</> : null}
                      {" "}· Status: <Badge tone={statusTone(webhook.lastStatus ?? "never")}>
                        {webhook.lastStatus ?? "never"}</Badge>
                      {webhook.pending ? <> · sync queued for {show(webhook.pendingDueAt)}</> : null}
                      <br />Last webhook sync: {show(webhook.lastSyncAt)}
                      {" "}· received {webhook.receivedCount ?? 0} · syncs {webhook.syncCount ?? 0}
                      {webhook.lastError ? <><br />Error: {webhook.lastError}</> : null}
                    </small></p>
                  </>) : <p>No webhook yet. Create one, copy the URL + secret into
                    {type === "netbox" ? " NetBox (Operations → Webhooks)"
                      : type === "itsm" ? " itsm-bridge / ServiceNow (see docs — cloud PDI cannot reach LAN directly)"
                      : " the external system"}, and changes will pull automatically.</p>}
                  {webhookSecret ? (
                    <p><b>Secret (shown once — copy now):</b><br />
                      <code>{webhookSecret}</code>{" "}
                      <Button onClick={() => void copyText(webhookSecret, "Secret")}>Copy secret</Button>{" "}
                      <Button onClick={() => setWebhookSecret("")}>Hide</Button></p>
                  ) : null}
                  {canAdmin ? <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                    <Button variant="primary" loading={busy}
                      onClick={() => void webhookCreateOrRotate()}>
                      {webhook?.configured ? "Rotate secret" : "Create webhook"}</Button>
                    {webhook?.configured && webhook.enabled ? <>
                      <Button loading={busy} onClick={() => void webhookAct(
                        "adapterWebhookTest", "Test event queued — sync in ~10 seconds")}>
                        Send test event</Button>
                      <Button loading={busy} onClick={() => void webhookAct(
                        "adapterWebhookDisable", "Webhook disabled")}>Disable</Button>
                    </> : null}
                  </div> : <p><small>adapter:admin is required to create, rotate or disable the webhook.</small></p>}
                </Card>) : null}
                <Card>
                  <h2>Bindings ({bindings.length})</h2>
                  {bindings.length === 0 ? <p>No external bindings yet{(type === "netbox" || type === "netsot" || type === "itsm") ? " — run Sync now." : "."}</p>
                    : <table className="data-table"><thead><tr>
                        <th>External</th><th>SoT record</th><th>Status</th><th>Last seen</th>
                      </tr></thead>
                      <tbody>{bindings.map((b) => (
                        <tr key={b.id}>
                          <td>{show(b.externalType)} <code>{show(b.externalId)}</code></td>
                          <td>{show(b.entityType)} <code>{show(b.entityId)}</code></td>
                          <td><Badge tone={b.state === "missing" ? "warning" : "ok"}>{b.state ?? "active"}</Badge></td>
                          <td>{show(b.lastSeenAt)}</td>
                        </tr>))}</tbody></table>}
                </Card>
                <Card>
                  <h2>Conflicts ({conflicts.length})</h2>
                  {conflicts.length === 0 ? <p>No conflicts. Observed state never silently overwrites desired state.</p>
                    : <table className="data-table"><thead><tr>
                        <th>Field</th><th>Desired</th><th>External</th><th>Status</th><th />
                      </tr></thead>
                      <tbody>{conflicts.map((c) => {
                        const openC = !c.status || ["open", "pending"].includes(c.status);
                        return (
                          <tr key={c.id}>
                            <td>{show(c.entityType)} · {show(c.field)}</td>
                            <td>{showVal(c.desired)}</td>
                            <td>{showVal(c.external)}</td>
                            <td><Badge tone={statusTone(c.status ?? "open")}>{c.status ?? "open"}</Badge></td>
                            <td>{canWrite && openC ? <>
                              <Button loading={busy} onClick={() => void resolve(c, "accept")}>Accept external</Button>{" "}
                              <Button loading={busy} onClick={() => void resolve(c, "keep")}>Keep desired</Button>
                            </> : null}</td>
                          </tr>);
                      })}</tbody></table>}
                </Card>
                {type === "itsm" ? (
                <Card>
                  <h2>External tickets ({tickets.length})</h2>
                  <p><small>itsm-bridge mirror — native Molecule tickets are not overwritten.
                    Stage a change (assess/authorize/scheduled) or incident (ack/in-progress/resolve);
                    a second user decides (SoD). Writeback to the bridge only when ticked below.
                    Approval-decide writeback is <b>not live-verified</b>.</small></p>
                  <label style={{ display: "block", marginBottom: 8 }}>
                    <input type="checkbox" checked={writeback} disabled={!canWrite}
                      onChange={(e) => setWriteback(e.target.checked)} />{" "}
                    Write back to itsm-bridge on decide/comment (gated: enabled adapter + vault credential)
                  </label>
                  <TextField id="itsm-comment" label="Comment (applies to ticket button clicked)"
                    value={commentBody} disabled={!canWrite}
                    onChange={(e: any) => setCommentBody(e.target.value)} />
                  {tickets.length === 0 ? <p>No tickets yet — run Sync now.</p>
                    : <table className="data-table"><thead><tr>
                        <th>Ticket</th><th>Status</th><th>Priority</th><th>Assignee</th><th>Stage / actions</th>
                      </tr></thead>
                      <tbody>{tickets.map((t) => (
                        <tr key={t.id}>
                          <td>{show(t.entityType)} <code>{show(t.number ?? t.externalId)}</code><br />
                            <small>{show(t.title)}{t.state === "missing" ? " · missing externally" : ""}</small></td>
                          <td><Badge tone={statusTone(t.status ?? "")}>{t.status ?? "unknown"}</Badge>
                            {t.approvalState ? <><br /><small>approval: {t.approvalState}</small></> : null}</td>
                          <td>{show(t.priority)}</td>
                          <td>{show(t.assignee)}</td>
                          <td>{canWrite ? <>
                            {(t.entityType === "change"
                              ? ["assess", "authorize", "scheduled"]
                              : t.entityType === "incident"
                                ? ["ack", "in-progress", "resolve"] : []).map((stage) => (
                              <Button key={stage} loading={busy} onClick={() => void act(
                                "adapterItsmStageRequest", { ticketId: t.id, stage },
                                `Staged ${stage} — awaiting second-user decision`, selected?.id)}>
                                {stage}</Button>))}{" "}
                            {t.entityType === "approval" ? <>
                              <Button loading={busy} onClick={() => void act(
                                "adapterItsmApprovalDecide",
                                { ticketId: t.id, decision: "approved", dryRun: !writeback },
                                writeback ? "Approval decide sent (not live-verified)" : "Approval decide dry-run (not live-verified)",
                                selected?.id)}>Approve (ext)</Button>{" "}
                              <Button loading={busy} onClick={() => void act(
                                "adapterItsmApprovalDecide",
                                { ticketId: t.id, decision: "rejected", dryRun: !writeback },
                                writeback ? "Approval reject sent (not live-verified)" : "Approval reject dry-run (not live-verified)",
                                selected?.id)}>Reject (ext)</Button>{" "}
                            </> : null}
                            <Button loading={busy} onClick={() => {
                              if (!commentBody.trim()) { toast.error("Enter a comment first"); return; }
                              void act("adapterItsmComment",
                                { ticketId: t.id, body: commentBody.trim(), writeback },
                                writeback ? "Comment sent to itsm-bridge" : "Comment recorded locally",
                                selected?.id).then(() => setCommentBody(""));
                            }}>Comment</Button>
                          </> : null}</td>
                        </tr>))}</tbody></table>}
                  <h3>Staged approvals ({staged.length})</h3>
                  {staged.length === 0 ? <p>None staged.</p>
                    : <table className="data-table"><thead><tr>
                        <th>Stage</th><th>State</th><th>Requested by</th><th>Decided by</th><th>Writeback</th><th />
                      </tr></thead>
                      <tbody>{staged.map((a) => (
                        <tr key={a.id}>
                          <td>{show(a.stage)}</td>
                          <td><Badge tone={statusTone(a.state)}>{a.state}</Badge></td>
                          <td>{show(a.requestedBy)}</td>
                          <td>{show(a.decidedBy)}</td>
                          <td>{show(a.writebackState)}<br /><small>{show(a.writebackDetail)}</small></td>
                          <td>{canWrite && a.state === "pending" ? <>
                            <Button loading={busy} onClick={() => void act(
                              "adapterItsmStageDecide",
                              { approvalId: a.id, decision: "approved", writeback },
                              writeback ? "Approved + transition sent" : "Approved (local only)",
                              selected?.id)}>Approve</Button>{" "}
                            <Button loading={busy} onClick={() => void act(
                              "adapterItsmStageDecide",
                              { approvalId: a.id, decision: "rejected", writeback: false },
                              "Rejected", selected?.id)}>Reject</Button>
                          </> : null}</td>
                        </tr>))}</tbody></table>}
                  <h3>Auto-trigger wirings ({wirings.length})</h3>
                  <p><small>#101: when a wired ticket reaches <b>implement</b> inside its planned
                    window (checked on sync + Tick), one trigger is created for approval.
                    A second user decides (SoD vs wiring creator); approving starts the workflow.
                    Close-loop and comment writeback are opt-in and <b>off by default</b> —
                    with close-loop off the external ticket is never auto-closed.</small></p>
                  <TextField id="itsm-wf-def" label="Workflow definition id" required
                    value={wfDefId} disabled={!canWrite}
                    onChange={(e: any) => setWfDefId(e.target.value)}
                    placeholder="wf-standard-change-execution" />
                  <Select id="itsm-wiring-ticket" label="Ticket (optional — empty = all change tickets)"
                    value={wiringTicketId} disabled={!canWrite}
                    onChange={(e: any) => setWiringTicketId(e.target.value)}>
                    <option value="">All change tickets on this adapter</option>
                    {tickets.map((t) => (
                      <option key={t.id} value={t.id}>
                        {t.entityType} {t.number ?? t.externalId} — {t.title ?? ""} ({t.status ?? "?"})
                      </option>))}
                  </Select>
                  <TextField id="itsm-script-name" label="Script name (optional, passed in workflow input)"
                    value={scriptName} disabled={!canWrite}
                    onChange={(e: any) => setScriptName(e.target.value)} />
                  <label style={{ display: "block", marginTop: 8 }}>
                    <input type="checkbox" checked={closeLoop} disabled={!canWrite}
                      onChange={(e) => setCloseLoop(e.target.checked)} />{" "}
                    Close-loop: auto-close external ticket when workflow completes
                    (DEFAULT OFF — leave off to close tickets yourself)
                  </label>
                  <label style={{ display: "block", marginTop: 8 }}>
                    <input type="checkbox" checked={commentWb} disabled={!canWrite}
                      onChange={(e) => setCommentWb(e.target.checked)} />{" "}
                    Comment writeback: comment on the external ticket when the workflow starts
                  </label>
                  {canWrite ? <div style={{ marginTop: 12, display: "flex", gap: 8 }}>
                    <Button variant="primary" loading={busy} onClick={() => {
                      if (!wfDefId.trim()) { toast.error("Workflow definition id required"); return; }
                      void act("adapterItsmWiringCreate", {
                        adapterId: selected?.id,
                        workflowDefinitionId: wfDefId.trim(),
                        ...(wiringTicketId ? { ticketId: wiringTicketId } : {}),
                        ...(scriptName.trim() ? { scriptName: scriptName.trim() } : {}),
                        closeLoop, commentWriteback: commentWb,
                      }, "Wiring created (evaluated on sync / Tick)", selected?.id)
                        .then(() => { setCloseLoop(false); setCommentWb(false); });
                    }}>Create wiring</Button>
                    <Button loading={busy} onClick={() => void act(
                      "adapterItsmTriggerTick", { adapterId: selected?.id },
                      "Trigger evaluation done", selected?.id)}>Tick (evaluate now)</Button>
                  </div> : null}
                  {wirings.length === 0 ? <p>No wirings yet.</p>
                    : <table className="data-table"><thead><tr>
                        <th>Workflow</th><th>Scope</th><th>Close-loop</th><th>Comment</th>
                        <th>Enabled</th><th>Created by</th><th />
                      </tr></thead>
                      <tbody>{wirings.map((w) => (
                        <tr key={w.id}>
                          <td><code>{show(w.workflowDefinitionId)}</code>
                            {w.scriptName ? <><br /><small>script: {w.scriptName}</small></> : null}</td>
                          <td>{w.ticketId
                            ? <>ticket <code>{show(tickets.find((t) => t.id === w.ticketId)?.number ?? w.ticketId)}</code></>
                            : <>all {show(w.entityType)} tickets</>}</td>
                          <td>{w.closeLoop ? "ON" : "off"}</td>
                          <td>{w.commentWriteback ? "on" : "off"}</td>
                          <td>{w.enabled ? "yes" : "no"}</td>
                          <td>{show(w.createdBy)}</td>
                          <td>{canWrite ? <Button loading={busy} onClick={() => void act(
                            "adapterItsmWiringDelete", { id: w.id },
                            "Wiring deleted", selected?.id)}>Delete</Button> : null}</td>
                        </tr>))}</tbody></table>}
                  <h3>Triggers ({triggers.length})</h3>
                  {triggers.length === 0 ? <p>No triggers yet — a wired ticket must reach implement in its window.</p>
                    : <table className="data-table"><thead><tr>
                        <th>Ticket</th><th>State</th><th>Workflow instance</th>
                        <th>Decided by</th><th>Detail</th><th />
                      </tr></thead>
                      <tbody>{triggers.map((t) => (
                        <tr key={t.id}>
                          <td>{show(t.entityType)} <code>{show(t.ticketNumber ?? t.externalId)}</code>
                            <br /><small>{show(t.workflowDefinitionId)}</small></td>
                          <td><Badge tone={statusTone(t.state)}>{t.state}</Badge></td>
                          <td><code>{show(t.workflowInstanceId)}</code></td>
                          <td>{show(t.decidedBy)}</td>
                          <td><small>{show(t.detail)}</small></td>
                          <td>{canApprove && t.state === "pending-approval" ? <>
                            <Button loading={busy} onClick={() => void act(
                              "adapterItsmTriggerDecide",
                              { triggerId: t.id, decision: "approved" },
                              "Approved — workflow started", selected?.id)}>Approve</Button>{" "}
                            <Button loading={busy} onClick={() => void act(
                              "adapterItsmTriggerDecide",
                              { triggerId: t.id, decision: "rejected" },
                              "Rejected", selected?.id)}>Reject</Button>
                          </> : null}</td>
                        </tr>))}</tbody></table>}
                </Card>) : null}
                <Card>
                  <h2>Sync runs ({runs.length})</h2>
                  {runs.length === 0 ? <p>No sync runs yet.</p>
                    : <table className="data-table"><thead><tr>
                        <th>Started</th><th>Status</th><th>Finished</th><th>Detail</th>
                      </tr></thead>
                      <tbody>{runs.map((r) => (
                        <tr key={r.id}>
                          <td>{show(r.startedAt ?? r.createdAt)}</td>
                          <td><Badge tone={statusTone(r.status)}>{r.status}</Badge></td>
                          <td>{show(r.finishedAt)}</td>
                          <td>{show(r.message ?? r.error ??
                            (r.counts ? JSON.stringify(r.counts) : undefined))}</td>
                        </tr>))}</tbody></table>}
                </Card>
              </>
            ) : null}
          </div>

          <Card>
            <h2>{selected ? `${selected.name} ` : `New ${typeLabel} adapter`}
              {selected ? <Badge tone={healthTone(selected.healthStatus)}>
                {selected.healthStatus ?? "unknown"}</Badge> : null}</h2>
            {type === "custom"
              ? <p><small>Custom adapters are health-only in T3 — no generic request execution.</small></p> : null}
            <TextField id="adapter-name" label="Name" required value={form.name}
              disabled={!canWrite} onChange={set("name")} />
            {!selected ? <TextField id="adapter-slug" label="Slug" required value={form.slug}
              disabled={!canWrite} onChange={set("slug")} />
              : <p><small>Slug: <code>{selected.slug}</code> · Type: {selected.type}
                  {selected.capability ? <> · {selected.capability}</> : null}</small></p>}
            <TextField id="adapter-base-url" label="Base URL" required value={form.baseUrl}
              disabled={!canWrite} onChange={set("baseUrl")} placeholder="https://…" />
            {type === "itsm" ? <TextField id="adapter-instance-id" label="itsm-bridge instanceId" required
              value={form.instanceId} disabled={!canWrite} onChange={set("instanceId")}
              placeholder="pdi-servicenow"
              hint="Base URL is the bridge, e.g. http://192.168.1.18:18090. Bridge checks X-API-Key (api-key scheme)." /> : null}
            <TextField id="adapter-vault-ref" label="Vault secret reference" value={form.vaultRef}
              disabled={!canWrite} onChange={set("vaultRef")}
              hint="Secret id reference only — never paste the secret value here." />
            <Select id="adapter-auth" label="Auth scheme" value={form.authScheme}
              disabled={!canWrite} onChange={set("authScheme")}>
              {authSchemes.map((s) => <option key={s} value={s}>{s}</option>)}
            </Select>
            {form.authScheme === "basic" ? (<>
              <TextField id="adapter-username" label="Username" value={credUser}
                disabled={!canWrite} onChange={(e: any) => setCredUser(e.target.value)}
                hint={selected?.vaultRef ? "Leave blank to keep existing vault credential" : "Stored in vault as user:password — never on the adapter"} />
              <TextField id="adapter-password" label="Password" type="password" value={credPass}
                disabled={!canWrite} onChange={(e: any) => setCredPass(e.target.value)} />
            </>) : ["bearer", "token", "api-key", "private-token"].includes(form.authScheme) ? (
              <TextField id="adapter-token" label="Token" type="password" value={credToken}
                disabled={!canWrite} onChange={(e: any) => setCredToken(e.target.value)}
                hint={selected?.vaultRef ? "Leave blank to keep existing vault credential" : "Stored in vault — adapter keeps only the secret reference"} />
            ) : null}
            <TextField id="adapter-health-path" label="Health path" value={form.healthPath}
              disabled={!canWrite} onChange={set("healthPath")}
              placeholder={info?.defaultHealthPath ?? ""} />
            {check("allowPrivateNetwork", "Allow private network", !canAdmin)}
            {check("allowInsecureHttp", "Allow insecure HTTP", !canAdmin)}
            <p><small>Private-network and insecure-HTTP flags need adapter:admin; the engine enforces this.</small></p>
            {type === "netsot" ? (
              <Select id="adapter-transport" label="Transport (#99)" value={form.transport}
                disabled={!canWrite} onChange={set("transport")}>
                <option value="direct">direct (engine → netsot API, lab)</option>
                <option value="relay">relay (typed sot.fetch, fail-closed)</option>
              </Select>) : null}
            {(type === "netbox" || type === "netsot") ? check("autoCreateEndpoints", "Auto-create CI + Relay endpoints on sync (bulk, dedupe by management IP)") : null}
            {check("enabled", "Enabled")}
            {canWrite ? (
              <div style={{ display: "flex", gap: 8, flexWrap: "wrap", marginTop: 12 }}>
                <Button variant="primary" loading={busy} onClick={() => void save()}>
                  {selected ? "Save changes" : "Create adapter"}</Button>
                {selected ? <Button loading={busy} onClick={() => void healthCheck(selected)}>Health check</Button> : null}
                {selected && (type === "netbox" || type === "netsot" || type === "itsm")
                  ? <Button loading={busy} onClick={() => void syncNow(selected)}>Sync now</Button> : null}
                {selected && canAdmin
                  ? <Button variant="danger" loading={busy}
                      onClick={() => setPendingDelete(true)}>Delete</Button> : null}
              </div>
            ) : <p><small>Read-only: adapter:write is required to change connections.</small></p>}
            {selected?.healthMessage
              ? <p><small>Last health: {selected.healthMessage}
                  {selected.healthCheckedAt ? <> ({selected.healthCheckedAt})</> : null}</small></p> : null}
          </Card>
        </div>
      )}
      <ConfirmDialog open={pendingDelete} title="Delete adapter?"
        description={selected ? `${selected.name} (${selected.slug}) and its bindings will be removed. This cannot be undone.` : ""}
        confirmLabel="Delete" loading={busy}
        onCancel={() => setPendingDelete(false)} onConfirm={() => void remove()} />
    </div>
  );
}
