import { useMemo, useState } from "react";
import { Badge, Button, Card, PageHeader, Select, TextField } from "../components/primitives";
import { getApi, hasPermission } from "../lib/api";
import { useToast } from "../lib/toast";
import catalog from "../lib/vendorCatalog.json";

/**
 * #106 Integrated netsot + itsm-bridge: ANY SoT vendor (netsot
 * registry) or ANY ITSM vendor (itsm-bridge registry) from
 * dropdowns with honest tier labels (live-verified /
 * docs-synthetic / registry-only), auth fields per auth type.
 * Submit creates vault secret + Molecule adapter (internal
 * sidecar) + cron sync + first sync. Sidecar vendor instance
 * is compose-env provisioned (no create-instance API in
 * netsot/itsm-bridge) — stated in the form.
 */
type Row = Record<string, any>;
const api = () => getApi() as any;
const call = (name: string, req?: any) => api()[name](req ?? {});
const tierTone = (t: string): any =>
  t === "live-verified" ? "ok" : t === "registry-only" || t === "none" ? "danger" : "warning";
function authKind(auth: string): "basic" | "oauth" | "token" | "none" {
  const a = (auth || "").toLowerCase();
  if (a.includes("oauth")) return "oauth";
  if (a.includes("basic")) return "basic";
  if (a === "none" || a.includes("sdk") || a.includes("windows")) return "none";
  return "token";
}

export function VendorIntegrationsPage() {
  const toast = useToast();
  const canWrite = hasPermission("adapter:write");
  const [kind, setKind] = useState<"sot" | "itsm">("sot");
  const vendors: Row[] = kind === "sot" ? (catalog as any).sot : (catalog as any).itsm;
  const [vendorId, setVendorId] = useState("netbox");
  const vendor = useMemo(() => vendors.find((v) => v.id === vendorId) ?? vendors[0], [vendors, vendorId]);
  const [name, setName] = useState("");
  const [baseUrl, setBaseUrl] = useState("http://netsot:8080");
  const [instanceId, setInstanceId] = useState("");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [token, setToken] = useState("");
  const [clientId, setClientId] = useState("");
  const [clientSecret, setClientSecret] = useState("");
  const [cronExpr, setCronExpr] = useState("*/15 * * * *");
  const [syncNow, setSyncNow] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [result, setResult] = useState("");

  const switchKind = (k: "sot" | "itsm") => {
    setKind(k);
    setVendorId(k === "sot" ? "netbox" : "servicenow");
    setBaseUrl(k === "sot" ? "http://netsot:8080" : "http://itsm-bridge:8080");
    setInstanceId(k === "itsm" ? "pdi-servicenow" : "");
  };

  const submit = async () => {
    setBusy(true); setError(""); setResult("");
    try {
      const slugBase = (name || `${vendorId}-${kind}`).toLowerCase()
        .replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
      const slug = `${slugBase}-${Date.now().toString(36)}`;
      const ak = authKind(vendor.auth);
      let vaultRef = ""; let authScheme = "none";
      const secretValue =
        ak === "basic" ? (username && password ? `${username}:${password}` : "") :
        ak === "oauth" ? (token || (clientId && clientSecret ? `${clientId}:${clientSecret}` : "")) :
        ak === "token" ? token : "";
      if (secretValue) {
        const sec = await call("vaultCreateSecret", {
          name: `integration-${slug}`, kind: ak === "basic" ? "password" : "api-token", value: secretValue });
        if (!sec.ok || !sec.data?.id) throw new Error(sec.error?.message ?? "vault secret creation failed (vault:admin required)");
        vaultRef = sec.data.id;
        authScheme = kind === "itsm" ? "api-key" : ak === "basic" ? "basic" : "token";
      } else if (kind === "itsm") {
        throw new Error("itsm-bridge adapter needs its API key (token field) — stored in vault");
      }
      const adapter = await call("adapterCreate", {
        slug, name: name || `${vendor.product} (${kind === "sot" ? "netsot" : "itsm-bridge"})`,
        type: kind === "sot" ? "netsot" : "itsm", baseUrl,
        authScheme, vaultRef, enabled: true,
        allowPrivateNetwork: true, allowInsecureHttp: true,
        autoCreateEndpoints: kind === "sot",
        ...(kind === "itsm" ? { instanceId: instanceId || "pdi-servicenow" } : {}),
      });
      if (!adapter.ok) throw new Error(adapter.error?.message ?? "adapter create failed");
      let cronNote = "";
      if (cronExpr.trim()) {
        const cron = await call("adapterCronCreate", {
          adapterId: adapter.data.id, name: `Sync ${slug}`, cronExpr: cronExpr.trim(), enabled: true });
        cronNote = cron.ok ? ` Cron ${cronExpr} next ${cron.data.nextRunAt ?? "—"}.`
          : ` Cron failed: ${cron.error?.message}`;
      }
      let syncNote = "";
      if (syncNow) {
        const sync = await call("adapterSync", { id: adapter.data.id });
        syncNote = sync.ok
          ? ` First sync ${sync.data.status}: ${JSON.stringify(sync.data.counts ?? {})}`
          : ` First sync failed: ${sync.error?.message} (check sidecar instance env — docs/schema/29-integrations.md)`;
      }
      setResult(`Adapter ${slug} created (${vendor.product}, ${vendor.tier}).${cronNote}${syncNote}`);
      toast.success("Integration created");
      setPassword(""); setToken(""); setClientSecret("");
    } catch (e: any) { setError(e.message ?? String(e)); }
    setBusy(false);
  };

  const ak = authKind(vendor?.auth);
  return (
    <div>
      <PageHeader title="Vendor Integrations"
        description="Add any SoT (netsot) or ITSM (itsm-bridge) vendor. Tier is honest: live-verified, docs-synthetic (from vendor docs, not live-tested), registry-only (no adapter yet)." />
      {error && <Card><p role="alert">{error}</p></Card>}
      {result && <Card><p>{result}</p></Card>}
      <Card>
        <Select id="vi-kind" label="Integration type" value={kind}
          onChange={(e: any) => switchKind(e.target.value)}
          options={[{ value: "sot", label: "Source of Truth (netsot) — NetBox, Nautobot, Infoblox…" },
                    { value: "itsm", label: "ITSM (itsm-bridge) — ServiceNow, Jira, Freshservice…" }]} />
        <Select id="vi-vendor"
          label={kind === "sot" ? `SoT vendor (${vendors.length} in netsot registry)` : `ITSM vendor (${vendors.length} in itsm-bridge registry)`}
          value={vendorId} onChange={(e: any) => setVendorId(e.target.value)}
          options={vendors.map((v) => ({ value: v.id,
            label: `${v.vendor ? v.vendor + " " : ""}${v.product} — ${v.tier} (${v.state})` }))} />
        {vendor && <p><Badge tone={tierTone(vendor.tier)}>{vendor.tier}</Badge>{" "}
          state {vendor.state} · auth {vendor.auth}
          {vendor.tier !== "live-verified" && " — not live-verified; test sync before trusting data."}
          {vendor.state === "registry-only" && " Registry-only: sync will not work yet."}</p>}
        <TextField id="vi-name" label="Name" value={name} onChange={(e: any) => setName(e.target.value)}
          placeholder={kind === "sot" ? "e.g. Prod NetBox" : "e.g. Prod ServiceNow"} />
        <TextField id="vi-base" label="Sidecar URL (internal compose service)" value={baseUrl}
          onChange={(e: any) => setBaseUrl(e.target.value)}
          hint="compose profile integrations: netsot / itsm-bridge, internal network only" />
        {kind === "itsm" && <TextField id="vi-instance" label="itsm-bridge instance id" value={instanceId}
          onChange={(e: any) => setInstanceId(e.target.value)}
          hint="Must match sidecar-provisioned instance, e.g. pdi-servicenow" />}
        {ak === "basic" && <>
          <TextField id="vi-user" label="Username" value={username} onChange={(e: any) => setUsername(e.target.value)} />
          <TextField id="vi-pass" label="Password" type="password" value={password}
            onChange={(e: any) => setPassword(e.target.value)} hint="Stored in vault only" />
        </>}
        {ak === "oauth" && <>
          <TextField id="vi-client" label="OAuth client id" value={clientId} onChange={(e: any) => setClientId(e.target.value)} />
          <TextField id="vi-client-secret" label="OAuth client secret" type="password" value={clientSecret}
            onChange={(e: any) => setClientSecret(e.target.value)} hint="Stored in vault only" />
        </>}
        {(ak === "token" || ak === "oauth") &&
          <TextField id="vi-token" label={kind === "itsm" ? "itsm-bridge API key" : "API token"} type="password"
            value={token} onChange={(e: any) => setToken(e.target.value)} hint="Stored in vault only" />}
        {ak === "none" && <p>No credential fields for this vendor/auth type.</p>}
        <TextField id="vi-cron" label="Sync cron (UTC, blank = none)" value={cronExpr}
          onChange={(e: any) => setCronExpr(e.target.value)} hint="*/15 * * * * = every 15 minutes" />
        <label style={{ display: "block", margin: "8px 0" }}>
          <input type="checkbox" checked={syncNow} onChange={(e) => setSyncNow(e.target.checked)} /> Run first sync now
        </label>
        <Button disabled={!canWrite || busy} loading={busy} onClick={() => void submit()}>
          Add integration (vault secret + adapter + cron + sync)
        </Button>
        {!canWrite && <p>adapter:write required.</p>}
        <p><small>Honest limit: sidecar vendor instance (NetBox URL/token, ServiceNow instance) is provisioned by compose env/config — netsot/itsm-bridge have no create-instance API. This form creates everything Molecule-side. docs/schema/29-integrations.md</small></p>
      </Card>
    </div>
  );
}
