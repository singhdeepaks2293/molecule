import { useCallback, useEffect, useState } from "react";
import { Badge, Button, Card, Select, TextField } from "../components/primitives";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import { PERM_RELAY_MANAGE, newIdempotencyKey } from "../lib/step16";
import type { RelayEndpoint, RelayCredentialRef, RelayGroup, RelayPlatformCapability, ConfigurationItem, SecretRef, CheckPack } from "../../shared/ipc";

/** Lab Relay group auto-created/assigned by the E2E GUI. Jobs fail
 * closed (NO_RELAY_GROUP) until the CI is a member of an active
 * lab-only group; the worker envelope group is also "rg-lab". */
export const E2E_RELAY_GROUP = "rg-lab";

/** E2E Relay management: endpoint/credential/platform + payload templates.
 * Secrets are vault refs only — never values. Apply shadow never mutates;
 * real requires canary + planRef + relayConfigApply flag (engine-enforced). */
export const RELAY_TEMPLATES = [
  { id: "collect", label: "Collect (inventory.collect)", capability: "inventory.collect" },
  { id: "checks", label: "Checks (precheck.run, planRef=pack version)", capability: "precheck.run" },
  { id: "drift", label: "Drift (config.fetch + compare baseline)", capability: "config.fetch" },
  { id: "apply-shadow", label: "Apply shadow (no mutate)", capability: "config.apply" },
  { id: "apply-canary", label: "Apply canary real (1 device)", capability: "config.apply" },
  { id: "automation", label: "Automation verify (verify.run)", capability: "verify.run" },
] as const;

export function templatePayload(id: string, f: { planRef: string; hostname: string; platformHint: string }) {
  const base: Record<string, unknown> = {};
  if (f.planRef) base.planRef = f.planRef;
  if (f.platformHint) base.platformHint = f.platformHint;
  if (id === "apply-shadow" || id === "apply-canary") {
    base.apply = { mode: id === "apply-shadow" ? "shadow" : "real", canary: id === "apply-canary",
      ops: [{ op: "set_hostname", name: f.hostname || "demo-eos1" }] };
  }
  return base;
}

export function RelayE2E({ onChanged }: { onChanged: () => void }) {
  const { notify } = useToast();
  const canManage = isDesignPreview || hasPermission(PERM_RELAY_MANAGE);
  const [endpoints, setEndpoints] = useState<RelayEndpoint[]>([]);
  const [caps, setCaps] = useState<RelayPlatformCapability[]>([]);
  const [creds, setCreds] = useState<RelayCredentialRef[]>([]);
  const [ciId, setCiId] = useState(""); const [address, setAddress] = useState("");
  const [port, setPort] = useState("2200"); const [transport, setTransport] = useState("tcp-cli");
  const [tlsVerify, setTlsVerify] = useState(true);
  const [kind, setKind] = useState("management"); const [secretRef, setSecretRef] = useState("");
  const [username, setUsername] = useState("molecule"); const [platform, setPlatform] = useState("eos");
  const [template, setTemplate] = useState<string>("collect");
  const [planRef, setPlanRef] = useState(""); const [hostname, setHostname] = useState("demo-eos1");
  const [busy, setBusy] = useState(false); const [result, setResult] = useState("");
  const [cis, setCis] = useState<ConfigurationItem[]>([]); const [secrets, setSecrets] = useState<SecretRef[]>([]);
  const [packs, setPacks] = useState<CheckPack[]>([]); const [packId, setPackId] = useState("");
  const [groups, setGroups] = useState<RelayGroup[]>([]); const [endpointId, setEndpointId] = useState("");

  const load = useCallback(async () => {
    const api = getApi();
    const [e, c, ci, sec, pk, gr] = await Promise.all([api.listRelayEndpoints({}), api.listRelayCapabilities(),
      api.listCis({}), api.listSecrets(), api.listCheckPacks({}), api.listRelayGroups()]);
    if (e.ok) setEndpoints(e.data);
    if (c.ok) setCaps(c.data);
    if (gr.ok) setGroups(gr.data);
    let selectedCi = ciId;
    if (ci.ok) { setCis(ci.data); selectedCi = ciId || ci.data.find((x) => x.name === "switch1")?.id || ci.data[0]?.id || ""; if (!ciId && selectedCi) setCiId(selectedCi); }
    if (sec.ok) { setSecrets(sec.data); setSecretRef((v) => v || sec.data.find((x) => x.name === "switch1-device-credential")?.id || ""); }
    if (pk.ok) { setPacks(pk.data); setPackId((v) => v || pk.data.find((x) => x.platform === "eos")?.id || pk.data[0]?.id || ""); }
    // Credential refs for the selected CI — refreshed on every load
    // (incl. after Bind credential) and on CI change, not only via
    // the List credentials button.
    if (selectedCi) { const cr = await api.listRelayCredentials(selectedCi); if (cr.ok) setCreds(cr.data); }
  }, [ciId]);
  useEffect(() => { void load(); }, [load]);

  /** Ensure the selected CI belongs to the active lab-only rg-lab
   * group, creating the group if needed. Idempotent; a CI already
   * in another group surfaces the engine refusal (never moved). */
  const ensureGroup = async (): Promise<{ ok: boolean; data?: unknown; error?: { message: string } }> => {
    const api = getApi();
    const listed = await api.listRelayGroups();
    if (!listed.ok) return listed;
    let group = listed.data.find((g) => g.name === E2E_RELAY_GROUP);
    if (!group) {
      const created = await api.createRelayGroup({ name: E2E_RELAY_GROUP, rolloutStage: "canary", labOnly: true });
      if (!created.ok) return created;
      group = created.data;
    }
    if (!group.labOnly || (group.state && group.state !== "active")) {
      return { ok: false, error: { message: `Relay group ${E2E_RELAY_GROUP} exists but is ${group.state ?? "unknown"}/labOnly=${group.labOnly}; jobs need an active lab-only group — fix it before dispatch` } };
    }
    if (group.memberNodeIds?.includes(ciId)) return { ok: true, data: group };
    return api.addRelayGroupMember({ groupId: group.id, ciId });
  };

  const run = async (label: string, fn: () => Promise<{ ok: boolean; data?: unknown; error?: { message: string } }>) => {
    setBusy(true); const r = await fn(); setBusy(false);
    if (!r.ok) { notify("error", r.error?.message ?? label); setResult(r.error?.message ?? ""); return; }
    notify("success", label); setResult(JSON.stringify(r.data, null, 2).slice(0, 2000));
    await load(); onChanged();
  };

  const pack = packs.find((x) => x.id === packId);
  const ci = cis.find((x) => x.id === ciId);
  const autoPlanRef = template === "checks" ? (pack?.current?.id ?? "")
    : template.startsWith("apply") ? `e2e-relay-${ci?.number ?? ciId}-${new Date().toISOString().slice(0, 10)}` : "";
  const effectivePlanRef = planRef || autoPlanRef;
  if (!canManage) return <Card title="E2E device management"><p className="form-note">Needs relay:manage.</p></Card>;
  return (<>
    <div style={{ marginTop: 20 }}><Card title="E2E device management (endpoint / credential / platform)">
      <div style={{ display: "flex", gap: 12, flexWrap: "wrap" }}>
        <Select id="e2e-ci" label="Target CI (by name)" value={ciId} options={cis.map((x) => ({ value: x.id, label: `${x.name} (${x.number}, ${x.lifecycleState})` }))} onChange={(e) => setCiId(e.target.value)} />
        <TextField id="e2e-addr" label="Address" hint="e.g. 172.24.23.4" value={address} onChange={(e) => setAddress(e.target.value)} />
        <TextField id="e2e-port" label="Port" value={port} onChange={(e) => setPort(e.target.value)} />
        <Select id="e2e-transport" label="Transport" value={transport} options={["tcp-cli", "ssh", "eapi"]} onChange={(e) => { setTransport(e.target.value); if (e.target.value !== "eapi") setTlsVerify(true); }} />
        {transport === "eapi" ? (
          <label className="form-note" title="TLS certificate verification for eAPI. Uncheck only for a lab device with a self-signed certificate — the engine refuses tlsVerify:false for other transports.">
            <input id="e2e-tls-verify" type="checkbox" checked={tlsVerify} onChange={(e) => setTlsVerify(e.target.checked)} />{" "}
            Verify TLS certificate (eAPI){tlsVerify ? "" : " — OFF: lab self-signed opt-out"}
          </label>
        ) : null}
        <TextField id="e2e-kind" label="Kind" value={kind} onChange={(e) => setKind(e.target.value)} />
        <Select id="e2e-platform" label="Platform" value={platform} options={["eos", "ios-xe", "fortios"]} onChange={(e) => setPlatform(e.target.value)} />
        <Select id="e2e-secret" label="Vault secret (by name)" value={secretRef} options={secrets.map((x) => ({ value: x.id, label: `${x.name} (${x.kind})` }))} onChange={(e) => setSecretRef(e.target.value)} />
        <TextField id="e2e-user" label="Device username" value={username} onChange={(e) => setUsername(e.target.value)} />
      </div>
      <p style={{ display: "flex", gap: 8, flexWrap: "wrap", marginTop: 12 }}>
        <Button disabled={busy || !ciId || !address} onClick={() => void run("Endpoint created", () => getApi().createRelayEndpoint({ ciId, kind, address, port: Number(port) || 22, transport, tlsVerify: transport === "eapi" ? tlsVerify : true, isPrimary: true }))}>Create endpoint</Button>
        <Button disabled={busy || !ciId || !secretRef} onClick={() => void run("Credential bound", () => getApi().setRelayCredential({ ciId, secretRef, username, kind: "password", privilege: "enable" }))}>Bind credential</Button>
        <Button disabled={busy || !ciId} onClick={() => void run("Platform facts set", () => getApi().setRelayPlatformFacts({ ciId, platform }))}>Set platform</Button>
        <Button disabled={busy || !ciId} onClick={() => void run("Credentials listed", async () => { const r = await getApi().listRelayCredentials(ciId); if (r.ok) setCreds(r.data); return r; })}>List credentials</Button>
        <Button disabled={busy || !ciId} onClick={() => void run(`Assigned to ${E2E_RELAY_GROUP}`, ensureGroup)}>Assign to {E2E_RELAY_GROUP}</Button>
        <Button disabled={busy} onClick={() => void run("Worker started", () => getApi().startRelayWorker())}>Start worker</Button>
      </p>
      <p className="form-note">Endpoints {endpoints.length}: {endpoints.map((e) => `${e.address ?? e.host ?? "unknown"}:${e.port} ${e.transport}${e.transport === "eapi" ? ` tlsVerify=${e.tlsVerify === false ? "false (lab opt-out)" : "true"}` : ""} (${e.state})`).join(", ") || "none"}</p>
      <p className="form-note">Credentials {creds.length} (refs only){creds.length ? `: ${creds.map((c) => `${c.kind ?? "credential"}/${c.state ?? "?"}`).join(", ")}` : ""} · Platform capabilities {caps.length}</p>
      <p className="form-note">Relay group: {groups.find((g) => g.memberNodeIds?.includes(ciId))?.name ?? "none — auto-assigned to rg-lab on submit"}</p>
      {endpoints.map((e) => <p key={e.id}><code>{e.id}</code> {e.ciId} <Button disabled={busy} onClick={() => void run("Endpoint retired", () => getApi().retireRelayEndpoint({ endpointId: e.id, reason: "E2E retire" }))}>Retire</Button></p>)}
    </Card></div>
    <div style={{ marginTop: 20 }}><Card title="Payload templates (collect / checks / drift / apply / automation)">
      <div style={{ display: "flex", gap: 12, flexWrap: "wrap" }}>
        <Select id="e2e-endpoint" label="Endpoint (selected is used)" value={endpointId} options={[{value:"",label:"Primary endpoint (default)"},...endpoints.filter((e)=>e.ciId===ciId&&e.state==="active").map((e)=>({value:e.id,label:`${e.address??e.host}:${e.port} ${e.transport}${e.isPrimary?" (primary)":""}`}))]} onChange={(e)=>setEndpointId(e.target.value)} />
        <Select id="e2e-template" label="Template" value={template} options={RELAY_TEMPLATES.map((t) => ({ value: t.id, label: t.label }))} onChange={(e) => setTemplate(e.target.value)} />
        <Select id="e2e-pack" label="Check pack (by name)" value={packId} options={packs.map((x) => ({ value: x.id, label: `${x.name} (${x.platform} v${x.currentVersion})` }))} onChange={(e) => setPackId(e.target.value)} />
        <TextField id="e2e-plan" label="planRef override (blank = auto)" hint={effectivePlanRef ? `auto: ${effectivePlanRef}` : "auto from pack/CI"} value={planRef} onChange={(e) => setPlanRef(e.target.value)} />
        <TextField id="e2e-hostname" label="Apply hostname op" value={hostname} onChange={(e) => setHostname(e.target.value)} />
      </div>
      <p className="form-note">Shadow never mutates. Real canary: single device, planRef required, relayConfigApply flag must be enabled in Transports. Drift template fetches config; compare baseline separately below.</p>
      <p style={{ display: "flex", gap: 8, marginTop: 12 }}>
        <Button disabled={busy || !ciId} onClick={() => {
          const t = RELAY_TEMPLATES.find((x) => x.id === template)!;
          // Auto-assign rg-lab first: dispatch fails closed with
          // NO_RELAY_GROUP for a CI in no group.
          void run(`${t.label} submitted`, async () => {
            const g = await ensureGroup();
            if (!g.ok) return g;
            if (template === "checks" && pack) {
              return getApi().runPrecheck({ packId: pack.id, packVersion: pack.currentVersion, targetCiId: ciId, ...(endpointId?{endpointId}:{}) });
            }
            if (template === "automation") {
              // verify.run needs engine-resolved checks/templates:
              // raw relay.job.submit carries neither and the worker
              // refuses it (missing checks) as MISSING_TARGET_RESULT.
              // Route via checks.verify.run device-health like checks.
              if (!pack) return { ok: false, error: { message: "No check pack selected for verify.run (seeded EOS pack: eos-device-health)" } };
              return getApi().runVerify({ packId: pack.id, packVersion: pack.currentVersion, targetCiId: ciId, targetCiIds: [ciId], mode: "device-health", phase: "post", ...(endpointId?{endpointId}:{}) });
            }
            return getApi().submitRelayJob({ capability: t.capability, targetCiId: ciId, ...(endpointId?{endpointId}:{}),
              idempotencyKey: newIdempotencyKey(), ...templatePayload(template, { planRef: effectivePlanRef, hostname, platformHint: platform }) } as never);
          });
        }}>Submit template</Button>
        <Button disabled={busy || !ciId} onClick={() => void run("Baseline compared", async () => { const g = await ensureGroup(); return g.ok ? getApi().compareRelayBaseline({ ciId }) : g; })}>Compare baseline (drift)</Button>
        <Badge tone="info">{template}</Badge>
      </p>
      {result ? <pre style={{ whiteSpace: "pre-wrap", maxHeight: 240, overflow: "auto" }}>{result}</pre> : null}
    </Card></div>
  </>);
}
