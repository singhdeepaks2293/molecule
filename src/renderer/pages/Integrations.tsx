import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  Tabs,
  TextField,
  Textarea,
} from "../components/primitives";
import {
  Dialog,
  EmptyState,
  ErrorState,
  LoadingState,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import type {
  ApiError,
  IntegrationAdapter,
  IntegrationAdapterProfile,
  IntegrationCapability,
  IntegrationConnectionTest,
  IntegrationCorrelation,
  IntegrationGenericDefinition,
  IntegrationHealth,
  IntegrationInstance,
  IntegrationMapping,
  IntegrationMappingDefinition,
  IntegrationMappingField,
  IntegrationReviewItem,
  IntegrationSyncRun,
} from "../../shared/ipc";
import {
  PERM_INTEGRATION_ADMIN,
  PERM_SYNC_MANAGE,
  adapterErrorLabel,
  capabilityIsUsable,
  capabilityStateLabel,
  reviewKindLabel,
  reviewResolutionLabel,
  syncStateLabel,
  testOutcomeLabel,
} from "../lib/step7";
import { formatDateTime } from "../lib/itsm";
import {
  IntegrationsSecondary,
  IntegrationsStaleBanner,
  IntegrationsWorkspace,
  safeIntegrationError,
  useIntegrationsLoad,
} from "./IntegrationsWorkspace";

const KNOWN_HEALTH = new Set(["healthy","degraded","rate_limited","unreachable","auth_failed","version_unsupported","unknown","not_configured","disabled"]);
export function healthLabel(state: string): string {
  return KNOWN_HEALTH.has(state) ? state : "Unknown health";
}
/** Scalar review values only; objects show field names, never raw JSON. */
function reviewValueLabel(value: unknown): string {
  if (value === null || value === undefined) return "—";
  if (typeof value === "string" || typeof value === "number" || typeof value === "boolean") return String(value);
  if (Array.isArray(value)) return `${value.length} item(s)`;
  if (typeof value === "object") return `fields: ${Object.keys(value as object).join(", ") || "none"}`;
  return "value recorded (not shown)";
}

const AGGREGATES = ["incident", "change", "problem", "request", "ci", "knowledge"] as const;
// Adapters with a Step 8 profile (integration.adapter.profile). The
// Step 7 generic-rest adapter and the post-v1 custom SDK have no
// Step 8 profile, so the registry shows no profile button for them.
const STEP8_ADAPTER_KEYS = new Set(["servicenow", "helix", "jira", "manageengine", "ivanti", "freshservice", "smax", "solarwinds"]);
// Canonical incident fields the engine accepts (rust/src/itsm_step7.rs
// `canonical_fields`); "status" is not one of them — the incident
// lifecycle field is "lifecycleState" (Step 8 default mappings use it).
const CANONICAL_INCIDENT_FIELDS = ["title", "description", "priority", "urgency", "impact", "category", "lifecycleState", "assignee", "reporter"];

function healthTone(state: string): "ok" | "warning" | "danger" | "info" | "muted" {
  switch (state) {
    case "healthy":
      return "ok";
    case "degraded":
    case "rate_limited":
      return "warning";
    case "unreachable":
    case "auth_failed":
    case "version_unsupported":
      return "danger";
    default:
      return "muted";
  }
}

export function IntegrationsPage() {
  const { notify } = useToast();
  const [tab, setTab] = useState("instances");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [adapters, setAdapters] = useState<IntegrationAdapter[]>([]);
  // Step 8 adapter profile shown in the adapters tab (read-only).
  const [profileKey, setProfileKey] = useState<string | null>(null);
  const [profile, setProfile] = useState<IntegrationAdapterProfile | null>(null);
  const [profileLoading, setProfileLoading] = useState(false);
  // Step 8 profile for the adapter picked in the create dialog, so
  // the auth-method list only offers what that adapter supports.
  const [draftProfile, setDraftProfile] = useState<IntegrationAdapterProfile | null>(null);
  const [instances, setInstances] = useState<IntegrationInstance[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [instance, setInstance] = useState<IntegrationInstance | null>(null);
  const [capabilities, setCapabilities] = useState<IntegrationCapability[]>([]);
  const [mappings, setMappings] = useState<IntegrationMapping[]>([]);
  const [runs, setRuns] = useState<IntegrationSyncRun[]>([]);
  const [correlations, setCorrelations] = useState<IntegrationCorrelation[]>([]);
  const [definitions, setDefinitions] = useState<IntegrationGenericDefinition[]>([]);
  const [reviews, setReviews] = useState<IntegrationReviewItem[]>([]);
  const [health, setHealth] = useState<IntegrationHealth[]>([]);
  const [reviewsUnavailable, setReviewsUnavailable] = useState(false);
  const [healthUnavailable, setHealthUnavailable] = useState(false);
  const [detailUnavailable, setDetailUnavailable] = useState<string[]>([]);
  const [hasLoaded, setHasLoaded] = useState(false);
  const loadGuard = useIntegrationsLoad();
  const detailGuard = useIntegrationsLoad();
  const [lastTest, setLastTest] = useState<IntegrationConnectionTest | null>(null);
  const [busy, setBusy] = useState(false);
  const [showCreate, setShowCreate] = useState(false);
  const [showMapping, setShowMapping] = useState(false);
  const [showOpenApi, setShowOpenApi] = useState(false);
  const [showLink, setShowLink] = useState(false);
  const [resolving, setResolving] = useState<IntegrationReviewItem | null>(null);

  // Create-instance draft.
  const [draftAdapter, setDraftAdapter] = useState("generic-rest");
  const [draftName, setDraftName] = useState("");
  const [draftBaseUrl, setDraftBaseUrl] = useState("http://127.0.0.1:18080/");
  const [draftApiVersion, setDraftApiVersion] = useState("1.0.0");
  const [draftAuth, setDraftAuth] = useState("api-key");
  const [draftSecret, setDraftSecret] = useState("");
  const [draftLoopback, setDraftLoopback] = useState(false);

  // Mapping draft.
  const [mapAggregate, setMapAggregate] = useState<(typeof AGGREGATES)[number]>("incident");
  const [mapFields, setMapFields] = useState<IntegrationMappingField[]>([
    { source: "title", canonical: "title", transform: "copy", direction: "inbound", owner: "external" },
  ]);
  const [mapErrors, setMapErrors] = useState<string[]>([]);

  // OpenAPI draft.
  const [openApiDoc, setOpenApiDoc] = useState("");
  const [openApiResult, setOpenApiResult] = useState<IntegrationGenericDefinition | null>(null);

  // Link draft.
  const [linkMoleculeId, setLinkMoleculeId] = useState("");
  const [linkExternalId, setLinkExternalId] = useState("");

  // Resolve draft.
  const [resolveChoice, setResolveChoice] = useState("keep-local");
  const [resolveReason, setResolveReason] = useState("");
  const [resolveValue, setResolveValue] = useState("");

  const canAdmin = isDesignPreview || hasPermission(PERM_INTEGRATION_ADMIN);
  const canSync = isDesignPreview || hasPermission(PERM_SYNC_MANAGE);

  const loadAll = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const api = getApi();
    const [adaptersRes, instancesRes, reviewsRes, healthRes] = await Promise.all([
      api.listAdapters(),
      api.listIntegrationInstances(),
      api.listReviews(undefined, "open"),
      api.listIntegrationHealth(),
    ]);
    setLoading(false);
    if (!adaptersRes.ok || !instancesRes.ok) {
      // Failed refresh keeps last-good data labelled stale;
      // first-load failure is unavailable, never empty.
      if (!loadGuard.fail(ticket)) {
        setError(!adaptersRes.ok ? adaptersRes.error : !instancesRes.ok ? instancesRes.error : null);
      }
      return;
    }
    if (!loadGuard.succeed(ticket)) return;
    setError(null);
    setHasLoaded(true);
    setAdapters(adaptersRes.data);
    setInstances(instancesRes.data);
    // A failed review/health source is unavailable, never
    // an empty queue or zero — keep last-good rows.
    if (reviewsRes.ok) { setReviews(reviewsRes.data); setReviewsUnavailable(false); }
    else setReviewsUnavailable(true);
    if (healthRes.ok) { setHealth(healthRes.data); setHealthUnavailable(false); }
    else setHealthUnavailable(true);
  }, [loadGuard]);

  const loadDetail = useCallback(async (instanceId: string) => {
    const ticket = detailGuard.begin();
    const api = getApi();
    const [instRes, capsRes, mapsRes, runsRes, corrRes, defsRes] = await Promise.all([
      api.getIntegrationInstance(instanceId),
      api.listCapabilities(instanceId),
      api.listMappings(instanceId),
      api.listSyncRuns(instanceId, 10),
      api.listCorrelations(instanceId),
      api.listGenericDefinitions(instanceId),
    ]);
    const failed: string[] = [];
    if (!instRes.ok) failed.push("instance");
    if (!capsRes.ok) failed.push("capabilities");
    if (!mapsRes.ok) failed.push("mappings");
    if (!runsRes.ok) failed.push("sync runs");
    if (!corrRes.ok) failed.push("correlations");
    if (!defsRes.ok) failed.push("definitions");
    if (failed.length > 0) {
      // Keep last-good detail for this instance labelled
      // stale; never present another instance's rows.
      if (!detailGuard.fail(ticket)) setDetailUnavailable(failed);
      else setDetailUnavailable(failed);
      if (!instRes.ok && !instance) return;
    } else if (!detailGuard.succeed(ticket)) return;
    else setDetailUnavailable([]);
    if (instRes.ok) {
      setInstance(instRes.data);
      setLastTest(instRes.data.lastTestResult);
    }
    if (capsRes.ok) setCapabilities(capsRes.data);
    if (mapsRes.ok) setMappings(mapsRes.data);
    if (runsRes.ok) setRuns(runsRes.data);
    if (corrRes.ok) setCorrelations(corrRes.data);
    if (defsRes.ok) setDefinitions(defsRes.data);
  }, [detailGuard, instance]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  useEffect(() => {
    if (selectedId) void loadDetail(selectedId);
  }, [selectedId, loadDetail]);

  const selectInstance = (id: string) => {
    if (id !== selectedId) {
      setInstance(null);
      setCapabilities([]);
      setMappings([]);
      setRuns([]);
      setCorrelations([]);
      setDefinitions([]);
      setDetailUnavailable([]);
    }
    setSelectedId(id);
    setLastTest(null);
    setMapErrors([]);
    setOpenApiResult(null);
  };

  const loadProfile = useCallback(async (adapterKey: string) => {
    setProfileKey(adapterKey);
    setProfileLoading(true);
    const res = await getApi().getAdapterProfile(adapterKey);
    setProfileLoading(false);
    if (!res.ok) {
      notify("error", `Could not load the adapter profile: ${safeIntegrationError(res.error)}`);
      setProfile(null);
      return;
    }
    setProfile(res.data);
  }, [notify]);

  // Keep the create dialog's auth list honest: only the methods the
  // picked adapter actually supports (Step 8 profiles).
  useEffect(() => {
    if (!showCreate) {
      setDraftProfile(null);
      return;
    }
    let cancelled = false;
    void getApi().getAdapterProfile(draftAdapter).then((res) => {
      if (cancelled) return;
      if (res.ok) {
        setDraftProfile(res.data);
        if (res.data.authMethods.length > 0 && !res.data.authMethods.some((m) => m.method === draftAuth)) {
          setDraftAuth(res.data.authMethods[0].method);
        }
      } else {
        setDraftProfile(null);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [showCreate, draftAdapter]); // eslint-disable-line react-hooks/exhaustive-deps

  const loadDefaultMapping = async () => {
    if (!selectedId || !instance) return;
    setBusy(true);
    const res = await getApi().getAdapterDefaultMapping(instance.adapterKey, "incident");
    setBusy(false);
    if (!res.ok) {
      notify("error", `No default incident mapping for this adapter: ${safeIntegrationError(res.error)}`);
      return;
    }
    setMapAggregate("incident");
    setMapFields(res.data.definition.fields);
    setMapErrors([]);
    notify("info", `Default incident mapping loaded (${res.data.basis}; ${res.data.confidence} confidence). Confirm field names and choice values against your tenant, then validate.`);
  };

  const createInstance = async () => {
    if (!draftName.trim() || !draftBaseUrl.trim()) {
      notify("error", "A display name and a base URL are required.");
      return;
    }
    setBusy(true);
    const res = await getApi().createIntegrationInstance({
      adapterKey: draftAdapter,
      displayName: draftName.trim(),
      baseUrl: draftBaseUrl.trim(),
      apiVersion: draftApiVersion.trim(),
      authMethod: draftAuth as "api-key" | "bearer" | "basic" | "ar-jwt" | "rest-api-key" | "samanage",
      authSecretId: draftSecret.trim() || undefined,
      allowPlaintextLoopback: draftLoopback,
    });
    setBusy(false);
    if (!res.ok) {
      notify("error", `Could not create the instance: ${safeIntegrationError(res.error)}`);
      return;
    }
    notify("success", `Instance “${res.data.displayName}” created.`);
    setShowCreate(false);
    setDraftName("");
    setDraftSecret("");
    await loadAll();
    selectInstance(res.data.id);
  };

  const testConnection = async () => {
    if (!selectedId) return;
    setBusy(true);
    const res = await getApi().testIntegrationConnection(selectedId);
    setBusy(false);
    if (!res.ok) {
      notify("error", `Connection test failed to run: ${safeIntegrationError(res.error)}`);
      return;
    }
    setLastTest(res.data);
    notify(
      res.data.outcome === "success" ? "success" : "error",
      res.data.outcome === "success"
        ? "Connection test passed: reachable, authenticated, version supported."
        : `Connection test failed: ${adapterErrorLabel(res.data.errorCode ?? "unknown_error")}.`,
    );
    await loadDetail(selectedId);
  };

  const discover = async () => {
    if (!selectedId) return;
    setBusy(true);
    const res = await getApi().discoverCapabilities(selectedId);
    setBusy(false);
    if (!res.ok) {
      notify("error", `Capability discovery failed: ${safeIntegrationError(res.error)}`);
      return;
    }
    setCapabilities(res.data);
    notify("success", "Capabilities refreshed from a live probe.");
  };

  const runSync = async () => {
    if (!selectedId) return;
    setBusy(true);
    const res = await getApi().runSync(selectedId);
    setBusy(false);
    if (!res.ok) {
      notify("error", `Sync failed to start: ${safeIntegrationError(res.error)}`);
      return;
    }
    notify(
      res.data.counts.conflicts + res.data.counts.needsReview > 0 ? "info" : "success",
      `Sync finished: ${res.data.counts.imported} imported, ${res.data.counts.updated} updated, ${res.data.counts.conflicts} conflicts, ${res.data.counts.needsReview} held for review.`,
    );
    await loadDetail(selectedId);
    const reviewsRes = await getApi().listReviews(undefined, "open");
    if (reviewsRes.ok) setReviews(reviewsRes.data);
  };

  const validateMapping = async (): Promise<boolean> => {
    if (!selectedId) return false;
    const definition: IntegrationMappingDefinition = { aggregate: mapAggregate, fields: mapFields };
    const res = await getApi().validateMapping(selectedId, definition);
    if (!res.ok) {
      setMapErrors([safeIntegrationError(res.error)]);
      return false;
    }
    setMapErrors(res.data.errors);
    return res.data.valid;
  };

  const createMapping = async () => {
    if (!selectedId) return;
    const valid = await validateMapping();
    if (!valid) {
      notify("error", "The mapping is not valid — fix the listed errors first.");
      return;
    }
    setBusy(true);
    const res = await getApi().createMapping(selectedId, { aggregate: mapAggregate, fields: mapFields });
    setBusy(false);
    if (!res.ok) {
      notify("error", `Could not create the mapping: ${safeIntegrationError(res.error)}`);
      return;
    }
    notify("success", `Mapping v${res.data.version} created as a draft. Activate it to use it for sync.`);
    setShowMapping(false);
    await loadDetail(selectedId);
  };

  const activateMapping = async (mappingId: string) => {
    setBusy(true);
    const res = await getApi().activateMapping(mappingId, "Activated from the Integrations page.");
    setBusy(false);
    if (!res.ok) {
      notify("error", `Could not activate the mapping: ${safeIntegrationError(res.error)}`);
      return;
    }
    notify("success", `Mapping v${res.data.version} is now active.`);
    if (selectedId) await loadDetail(selectedId);
  };

  const importOpenApi = async () => {
    if (!selectedId || !openApiDoc.trim()) {
      notify("error", "Paste an OpenAPI document first.");
      return;
    }
    setBusy(true);
    const res = await getApi().importOpenApi(selectedId, openApiDoc);
    setBusy(false);
    if (!res.ok) {
      notify("error", `OpenAPI import failed: ${safeIntegrationError(res.error)}`);
      return;
    }
    setOpenApiResult(res.data);
    notify("success", `OpenAPI definition v${res.data.version} imported as a draft.`);
    await loadDetail(selectedId);
  };

  const linkCorrelation = async () => {
    if (!selectedId || !linkMoleculeId.trim() || !linkExternalId.trim()) {
      notify("error", "A Molecule record id and an external id are both required.");
      return;
    }
    setBusy(true);
    const res = await getApi().linkCorrelation(selectedId, "incident", linkMoleculeId.trim(), linkExternalId.trim());
    setBusy(false);
    if (!res.ok) {
      notify("error", `Could not link the records: ${safeIntegrationError(res.error)}`);
      return;
    }
    notify("success", "Records linked. The current Molecule record is the new common ancestor.");
    setShowLink(false);
    setLinkMoleculeId("");
    setLinkExternalId("");
    await loadDetail(selectedId);
  };

  const resolve = async () => {
    if (!resolving) return;
    if (!resolveReason.trim()) {
      notify("error", "A reason is required — every review decision is audited.");
      return;
    }
    let value: unknown;
    if (resolveChoice === "merged") {
      try {
        value = resolveValue.trim() ? JSON.parse(resolveValue) : null;
      } catch {
        notify("error", "The merged value must be valid JSON.");
        return;
      }
    }
    setBusy(true);
    const res = await getApi().resolveReview(resolving.id, resolveChoice, resolveReason.trim(), value);
    setBusy(false);
    if (!res.ok) {
      notify("error", `Could not resolve the review: ${safeIntegrationError(res.error)}`);
      return;
    }
    notify("success", "Review resolved and recorded in the audit trail.");
    setResolving(null);
    setResolveReason("");
    setResolveValue("");
    const reviewsRes = await getApi().listReviews(undefined, "open");
    if (reviewsRes.ok) setReviews(reviewsRes.data);
    if (selectedId) await loadDetail(selectedId);
  };

  const toggleTrust = async (inst: IntegrationInstance) => {
    setBusy(true);
    const res = await getApi().updateIntegrationInstance({
      instanceId: inst.id,
      trustedAutoImport: !inst.trustedAutoImport,
    });
    setBusy(false);
    if (!res.ok) {
      notify("error", `Could not change trusted auto-import: ${safeIntegrationError(res.error)}`);
      return;
    }
    notify(
      "success",
      res.data.trustedAutoImport
        ? "Trusted auto-import enabled for this instance (audited)."
        : "Trusted auto-import disabled — imports are held for review again.",
    );
    await loadAll();
    if (selectedId) await loadDetail(selectedId);
  };

  const instanceColumns: Column<IntegrationInstance>[] = [
    { key: "displayName", header: "Instance", render: (i) => i.displayName },
    { key: "adapterKey", header: "Adapter", render: (i) => i.adapterKey },
    { key: "baseUrl", header: "Base URL", render: (i) => <span className="mono">{i.baseUrl}</span> },
    { key: "apiVersion", header: "API version", render: (i) => i.apiVersion },
    {
      key: "healthState",
      header: "Health",
      render: (i) => <Badge tone={healthTone(i.healthState)}>{healthLabel(i.healthState)}</Badge>,
    },
    {
      key: "trustedAutoImport",
      header: "Trusted auto-import",
      render: (i) => (i.trustedAutoImport ? "Yes" : "No — held for review"),
    },
    {
      key: "actions",
      header: "",
      render: (i) => (
        <Button variant="secondary" onClick={() => selectInstance(i.id)}>
          Open
        </Button>
      ),
    },
  ];

  const reviewColumns: Column<IntegrationReviewItem>[] = [
    { key: "kind", header: "Kind", render: (r) => reviewKindLabel(r.kind) },
    { key: "field", header: "Field", render: (r) => r.field ?? "—" },
    { key: "reason", header: "Reason", render: (r) => r.reason },
    {
      key: "values",
      header: "Current / incoming",
      render: (r) => (
        <span>
          {reviewValueLabel(r.currentValue)} → {reviewValueLabel(r.incomingValue)}
        </span>
      ),
    },
    { key: "createdAt", header: "Opened", render: (r) => formatDateTime(r.createdAt) },
    {
      key: "actions",
      header: "",
      render: (r) => (
        <Button
          variant="secondary"
          disabled={!canSync}
          onClick={() => {
            setResolving(r);
            setResolveChoice(r.kind === "import" ? "import" : "keep-local");
            setResolveReason("");
            setResolveValue("");
          }}
        >
          Resolve
        </Button>
      ),
    },
  ];

  if (loading && !hasLoaded) return <IntegrationsWorkspace><LoadingState label="Loading integrations…" /></IntegrationsWorkspace>;
  if (error && !hasLoaded)
    return (
      <IntegrationsWorkspace><ErrorState
        title="Integrations could not be loaded"
        description="The engine refused the request or returned data the page could not read."
        details={safeIntegrationError(error)}
        onRetry={() => void loadAll()}
      /></IntegrationsWorkspace>
    );

  return (
    <IntegrationsWorkspace>
      <PageHeader drawingNo="MOL-IG-001"
        title="Integrations"
        description="External ITSM adapters, connections, mappings, sync and manual review. The poller is inbound-only; imported records are external-owned read-only mirrors until a direction is declared. Step 8 implements the seven platform adapters (ServiceNow, Helix, Jira, ManageEngine, Ivanti, Freshservice, SolarWinds); SMAX stays gated and the generic REST/OpenAPI adapter remains live. Nothing is verified against a live tenant."
      />
      <IntegrationsStaleBanner staleSince={loadGuard.staleSince} />
      <p>
        {hasLoaded
          ? `${instances.length} instance(s) loaded; search and sorting cover loaded rows only. Instance total unknown until a successful load reports it — the engine returns no separate total.`
          : "Instance total unknown until a successful load."}{" "}
        <Button variant="secondary" disabled={loading} onClick={() => void loadAll()}>
          Refresh
        </Button>
      </p>
      {!canAdmin && !canSync && (
        <Card>
          <p>
            Your role holds neither <span className="mono">integration:admin</span> nor{" "}
            <span className="mono">itsm.sync:manage</span>, so the engine refuses even read access to instances,
            mappings, sync runs and the review queue (only the adapter registry is session-readable). Instance
            administration, mapping changes, sync runs and review decisions are disabled — the engine enforces this
            and will refuse them.
          </p>
        </Card>
      )}
      <Tabs
        tabs={[
          { id: "instances", label: "Instances" },
          { id: "reviews", label: reviewsUnavailable ? "Manual review (unavailable)" : `Manual review (${reviews.length})` },
          { id: "health", label: "Health" },
          { id: "adapters", label: "Adapter registry" },
        ]}
        active={tab}
        onChange={setTab}
      />

      {tab === "instances" && (
        <div>
          <div style={{ display: "flex", justifyContent: "flex-end", margin: "12px 0" }}>
            <Button disabled={!canAdmin} onClick={() => setShowCreate(true)}>
              New instance
            </Button>
          </div>
          {instances.length === 0 ? (
            <EmptyState
              title="No instances yet"
              description="Create an instance to connect an external ITSM system. Credentials are stored as engine secrets (references only) — never in this page, in logs, or in events."
            />
          ) : (
            <DataTable columns={instanceColumns} rows={instances} rowKey={(i) => i.id} emptyTitle="No instances" emptyDescription="Create an instance to connect an external ITSM system." />
          )}

          {detailUnavailable.length > 0 && (
            <p role="alert">
              Stale detail — unavailable source(s): {detailUnavailable.join(", ")}. Shown detail is last-good for this
              instance or unknown, never empty.
            </p>
          )}
          {instance && (
            <Card>
              <h2>{instance.displayName}</h2>
              <p>
                Adapter <span className="mono">{instance.adapterKey}</span> ·{" "}
                <span className="mono">{instance.baseUrl}</span> · API {instance.apiVersion} ·{" "}
                {instance.deployment} · auth {instance.authMethod}
                {instance.authSecretId ? " · credential reference configured (not shown)" : " · no credential configured"}
              </p>
              <p>
                Health: <Badge tone={healthTone(instance.healthState)}>{healthLabel(instance.healthState)}</Badge>{" "}
                {instance.rateLimitUntil && (
                  <span>Rate-limited until {formatDateTime(instance.rateLimitUntil)} ({instance.consecutive429} consecutive 429s).</span>
                )}
              </p>
              <div style={{ display: "flex", gap: 8, flexWrap: "wrap", margin: "8px 0" }}>
                <Button disabled={!canAdmin || busy} onClick={() => void testConnection()}>
                  Test connection
                </Button>
                <Button disabled={!canSync || busy} onClick={() => void discover()}>
                  Discover capabilities
                </Button>
                <Button disabled={!canSync || busy} onClick={() => void runSync()}>
                  Run sync
                </Button>
                <Button disabled={!canSync} onClick={() => setShowMapping(true)}>
                  New mapping
                </Button>
                <Button disabled={!canAdmin} onClick={() => setShowOpenApi(true)}>
                  Import OpenAPI
                </Button>
                <Button disabled={!canSync} onClick={() => setShowLink(true)}>
                  Link records
                </Button>
                {canAdmin && (
                  <Button
                    variant="secondary"
                    disabled={busy}
                    onClick={() => void toggleTrust(instance)}
                  >
                    {instance.trustedAutoImport ? "Disable trusted auto-import" : "Enable trusted auto-import"}
                  </Button>
                )}
              </div>
              {lastTest && (
                <Card>
                  <h3>Last connection test — {testOutcomeLabel(lastTest.outcome)}</h3>
                  <p>
                    Reachable: {lastTest.reachable ? "yes" : "no"} · Auth: {lastTest.authOk ? "ok" : "failed"} ·
                    Version: {lastTest.versionOk ? "supported" : "unsupported"}
                    {lastTest.versionReported ? ` (reported ${lastTest.versionReported})` : ""} ·{" "}
                    {lastTest.latencyMs} ms
                  </p>
                  {lastTest.errorCode && (
                    <p>
                      {adapterErrorLabel(lastTest.errorCode)} (detail not shown)
                      {lastTest.retryAfterSeconds ? ` — retry after ${lastTest.retryAfterSeconds}s.` : ""}
                    </p>
                  )}
                  <p>
                    A failed test is recorded, never reported as verified. Plaintext HTTP is only allowed to loopback
                    (127.0.0.1/::1) behind the explicit setting, and this build has no TLS client — https connections
                    are refused (OPEN-7-1).
                  </p>
                </Card>
              )}

              <IntegrationsSecondary title="Capabilities" defaultOpen>
              {capabilities.length === 0 ? (
                <p>No capabilities recorded for this instance yet — run “Discover capabilities”.</p>
              ) : (
                <DataTable<IntegrationCapability>
                  columns={[
                    { key: "capability", header: "Capability", render: (c: IntegrationCapability) => c.capability },
                    {
                      key: "state",
                      header: "State",
                      render: (c) => (
                        <Badge tone={capabilityIsUsable(c.state) ? "ok" : "muted"}>{capabilityStateLabel(c.state)}</Badge>
                      ),
                    },
                    { key: "basis", header: "Basis", render: (c) => c.basis },
                    { key: "verifiedAt", header: "Verified", render: (c) => (c.verifiedAt ? formatDateTime(c.verifiedAt) : "—") },
                  ]}
                  rows={capabilities}
                  rowKey={(c) => c.capability}
                  emptyTitle="No capabilities recorded"
                  emptyDescription="Run “Discover capabilities” to probe this instance."
                />
              )}

              </IntegrationsSecondary>
              <IntegrationsSecondary title="Mappings" defaultOpen>
              {mappings.length === 0 ? (
                <p>No mappings yet. A mapping is a versioned, audited declaration of external field ↔ canonical field.</p>
              ) : (
                <DataTable<IntegrationMapping>
                  columns={[
                    { key: "aggregate", header: "Aggregate", render: (m: IntegrationMapping) => m.aggregate },
                    { key: "version", header: "Version", render: (m) => `v${m.version}` },
                    { key: "status", header: "Status", render: (m) => m.status },
                    { key: "createdAt", header: "Created", render: (m) => formatDateTime(m.createdAt) },
                    {
                      key: "actions",
                      header: "",
                      render: (m) =>
                        m.status !== "active" ? (
                          <Button variant="secondary" disabled={!canSync || busy} onClick={() => void activateMapping(m.id)}>
                            Activate
                          </Button>
                        ) : (
                          <span>Active</span>
                        ),
                    },
                  ]}
                  rows={mappings}
                  rowKey={(m) => m.id}
                  emptyTitle="No mappings"
                  emptyDescription="Create a mapping to declare how external fields map to canonical fields."
                />
              )}

              </IntegrationsSecondary>
              <IntegrationsSecondary title="Recent sync runs — latest 10 only" defaultOpen>
              {runs.length === 0 ? (
                <p>No sync runs yet.</p>
              ) : (
                <DataTable<IntegrationSyncRun>
                  columns={[
                    { key: "startedAt", header: "Started", render: (r: IntegrationSyncRun) => formatDateTime(r.startedAt) },
                    { key: "status", header: "Status", render: (r) => r.status },
                    {
                      key: "counts",
                      header: "Imported / updated / conflicts / held",
                      render: (r) =>
                        `${r.counts.imported} / ${r.counts.updated} / ${r.counts.conflicts} / ${r.counts.needsReview}`,
                    },
                    { key: "errorMessage", header: "Error", render: (r) => (r.errorMessage ? "error recorded (not shown)" : "—") },
                  ]}
                  rows={runs}
                  rowKey={(r) => r.id}
                  emptyTitle="No sync runs"
                  emptyDescription="Run a sync to import external records."
                />
              )}

              </IntegrationsSecondary>
              <IntegrationsSecondary title="Correlations (1:1 per instance)" defaultOpen>
              {correlations.length === 0 ? (
                <p>No correlations yet — records link on first import, or link them manually.</p>
              ) : (
                <DataTable<IntegrationCorrelation>
                  columns={[
                    { key: "recordType", header: "Type", render: (c: IntegrationCorrelation) => c.recordType },
                    { key: "moleculeId", header: "Molecule id", render: (c) => <span className="mono">{c.moleculeId}</span> },
                    { key: "externalId", header: "External id", render: (c) => <span className="mono">{c.externalId}</span> },
                    { key: "syncState", header: "Sync state", render: (c) => syncStateLabel(c.syncState) },
                    { key: "lastSyncAt", header: "Last sync", render: (c) => (c.lastSyncAt ? formatDateTime(c.lastSyncAt) : "—") },
                  ]}
                  rows={correlations}
                  rowKey={(c) => c.id}
                  emptyTitle="No correlations"
                  emptyDescription="Records link on first import, or link them manually."
                />
              )}

              </IntegrationsSecondary>
              {definitions.length > 0 && (
                  <IntegrationsSecondary title="Generic connector definitions" defaultOpen>
                  <DataTable<IntegrationGenericDefinition>
                    columns={[
                      { key: "version", header: "Version", render: (d: IntegrationGenericDefinition) => `v${d.version}` },
                      { key: "status", header: "Status", render: (d) => d.status },
                      { key: "openapiVersion", header: "OpenAPI", render: (d) => d.openapiVersion },
                      { key: "allowWrite", header: "Write", render: (d) => (d.allowWrite ? "allowed" : "read-only") },
                      { key: "createdAt", header: "Created", render: (d) => formatDateTime(d.createdAt) },
                    ]}
                    rows={definitions}
                    rowKey={(d) => d.id}
                    emptyTitle="No definitions"
                    emptyDescription="Import an OpenAPI document to create a generic connector definition."
                  />
                </IntegrationsSecondary>
              )}
            </Card>
          )}
        </div>
      )}

      {tab === "reviews" && (
        <div>
          <p>
            Nothing here is auto-resolved. Contested fields, untrusted imports and quarantined fields wait for a human
            decision, with a reason that is audited. Owner-wins per field; global last-write-wins is forbidden.
          </p>
          {reviewsUnavailable && (
            <p role="alert">Manual review source unavailable — the queue below is last-good or unknown, never proof it is empty.</p>
          )}
          {reviews.length === 0 && !reviewsUnavailable ? (
            <EmptyState title="Review queue is empty" description="No open review items. Conflicts and untrusted imports will appear here." />
          ) : (
            <DataTable columns={reviewColumns} rows={reviews} rowKey={(r) => r.id} emptyTitle="Review queue is empty" emptyDescription="No open review items." />
          )}
        </div>
      )}

      {tab === "health" && (
        <div>
          <p>
            Per-instance health: connection, last sync, error counts, and outbox dead-letter linkage. The dead-letter
            figure is a global total — the Step 5 outbox has no per-instance column, so its scope is named, not implied.
          </p>
          {healthUnavailable && (
            <p role="alert">Health source unavailable — figures below are last-good or unknown, never zero.</p>
          )}
          {health.length === 0 && !healthUnavailable ? (
            <EmptyState title="No instances to report on" description="Create an instance first." />
          ) : (
            health.map((h: IntegrationHealth) => (
              <Card key={h.instanceId}>
                <h3>{h.displayName}</h3>
                <p>
                  Health: <Badge tone={healthTone(h.healthState)}>{healthLabel(h.healthState)}</Badge>{" "}
                  {h.lastTestedAt ? <>last tested {formatDateTime(h.lastTestedAt)}</> : "never tested"} ·{" "}
                  {h.lastSyncAt ? <>last sync {formatDateTime(h.lastSyncAt)}</> : "never synced"} ·{" "}
                  {h.failedRuns} failed runs · {h.openReviews} open reviews · {h.openQuarantine} quarantined fields
                </p>
                <p>
                  Outbox dead letters ({h.outboxDeadLetterScope}): {h.outboxDeadLetterTotal}
                </p>
              </Card>
            ))
          )}
        </div>
      )}

      {tab === "adapters" && (
        <div>
          <p>
            One versioned adapter interface; no adapter runs without registration. Step 8 implements the seven platform
            adapters (ServiceNow, Helix, Jira, ManageEngine, Ivanti, Freshservice, SolarWinds, in D-12 order) alongside{" "}
            <span className="mono">generic-rest</span> from Step 7. OpenText SMAX stays{" "}
            <span className="mono">not-implemented</span> — gated (S-08) until a version is pinned from verified
            documentation. Custom third-party adapters are post-v1 (S-09). Nothing here is verified against a live
            tenant: dossier findings are <span className="mono">supported_untested</span> until a probe against your
            instance promotes them.
          </p>
          <DataTable<IntegrationAdapter>
            columns={[
              { key: "name", header: "Adapter", render: (a) => a.name },
              { key: "platform", header: "Platform", render: (a) => a.platform },
              { key: "adapterVersion", header: "Version", render: (a) => a.adapterVersion },
              { key: "apiVersions", header: "API versions", render: (a) => a.apiVersions.join(", ") },
              {
                key: "implementation",
                header: "Implementation",
                render: (a) => (
                  <Badge tone={a.implementation === "implemented" ? "ok" : "muted"}>{a.implementation}</Badge>
                ),
              },
              { key: "notes", header: "Notes", render: (a) => a.notes },
              {
                key: "profile",
                header: "Profile",
                render: (a) =>
                  STEP8_ADAPTER_KEYS.has(a.adapterKey) ? (
                    <Button
                      variant="secondary"
                      disabled={profileLoading && profileKey === a.adapterKey}
                      onClick={() => {
                        if (profileKey === a.adapterKey && profile) {
                          setProfile(null);
                          setProfileKey(null);
                        } else {
                          void loadProfile(a.adapterKey);
                        }
                      }}
                    >
                      {profileKey === a.adapterKey && profile ? "Hide profile" : "View profile"}
                    </Button>
                  ) : (
                    <span style={{ color: "var(--ink-muted)" }}>—</span>
                  ),
              },
            ]}
            rows={adapters}
            rowKey={(a) => a.adapterKey}
            emptyTitle="No adapters registered"
            emptyDescription="The adapter registry is empty — this should not happen."
          />
          {profileKey && profile && (
            <div style={{ marginTop: 16 }}>
            <Card title={`${profile.name} — adapter profile`}>
              {profile.gated && profile.gateReason && (
                <p style={{ color: "var(--warning)" }}>
                  Gated — not implemented: {profile.gateReason}
                </p>
              )}
              <p>
                Adapter v{profile.adapterVersion} · API floor <span className="mono">{profile.minApiVersion}</span>{" "}
                · API versions: {profile.apiVersions.join(", ") || "—"} · List{" "}
                <span className="mono">{profile.listPath || "—"}</span> · Test{" "}
                <span className="mono">{profile.testPath || "—"}</span> · Pagination {profile.pagination} (page{" "}
                {profile.pageSize}){profile.acceptHeader && (
                  <> · Accept <span className="mono">{profile.acceptHeader}</span></>
                )}
              </p>
              {profile.conditions && <p>Conditions: {profile.conditions}</p>}
              <p>
                Basis: {profile.dossierBasis} · confidence {profile.confidence}. Default 429 retry:{" "}
                {profile.defaultRetryAfterSeconds}s. {profile.rateLimitNotes}
              </p>
              {profile.errorNotes && <p>Errors: {profile.errorNotes}</p>}
              {profile.authMethods.length > 0 && (
                <div style={{ marginTop: 8 }}>
                  <strong>Auth methods</strong>
                  <ul>
                    {profile.authMethods.map((m) => (
                      <li key={m.method}>
                        <span className="mono">{m.method}</span> — <span className="mono">{m.header}</span> · secret{" "}
                        <span className="mono">{m.secretForm}</span> · {m.notes}
                      </li>
                    ))}
                  </ul>
                </div>
              )}
              {profile.capabilities.length > 0 && (
                <div style={{ marginTop: 8 }}>
                  <strong>Capabilities</strong>
                  <ul>
                    {profile.capabilities.map((c) => (
                      <li key={c.capability}>
                        <span className="mono">{c.capability}</span> —{" "}
                        <Badge tone={c.state === "supported_verified" ? "ok" : c.state === "supported_untested" ? "info" : "muted"}>
                          {c.state}
                        </Badge>{" "}
                        ({c.basis}
                        {c.limits.length > 0 ? `; ${c.limits.join("; ")}` : ""})
                      </li>
                    ))}
                  </ul>
                </div>
              )}
              {profile.dossierCapabilities.length > 0 && (
                <div style={{ marginTop: 8 }}>
                  <strong>Dossier capabilities (for display only — adapter gated)</strong>
                  <ul>
                    {profile.dossierCapabilities.map((c) => (
                      <li key={c.capability}>
                        <span className="mono">{c.capability}</span> — {c.state} ({c.basis}
                        {c.limits.length > 0 ? `; ${c.limits.join("; ")}` : ""})
                      </li>
                    ))}
                  </ul>
                </div>
              )}
              <div style={{ display: "flex", gap: 8, marginTop: 12 }}>
                <Button
                  variant="secondary"
                  onClick={() => {
                    setProfile(null);
                    setProfileKey(null);
                  }}
                >
                  Close profile
                </Button>
              </div>
            </Card>
            </div>
          )}
        </div>
      )}

      {showCreate && (<Dialog onClose={() => setShowCreate(false)} title="New instance">
        <Select
          id="new-adapter"
          label="Adapter"
          value={draftAdapter}
          onChange={(e) => setDraftAdapter(e.target.value)}
          options={adapters.map((a) => ({ value: a.adapterKey, label: `${a.name} (${a.implementation})` }))}
        />
        <TextField id="new-name" label="Display name" value={draftName} onChange={(e) => setDraftName(e.target.value)} />
        <TextField id="new-base-url" label="Base URL" value={draftBaseUrl} onChange={(e) => setDraftBaseUrl(e.target.value)} hint="Plaintext HTTP is only allowed to loopback (127.0.0.1/::1) behind the setting below. https is refused in this build (no TLS client crate yet)." />
        <TextField id="new-api-version" label="API version" value={draftApiVersion} onChange={(e) => setDraftApiVersion(e.target.value)} hint="Unsupported versions are refused at connect time (S-08)." />
        <Select
          id="new-auth"
          label="Auth method"
          value={draftAuth}
          onChange={(e) => setDraftAuth(e.target.value)}
          options={
            draftProfile
              ? draftProfile.authMethods.map((m) => ({
                  value: m.method,
                  label: `${m.method} — ${m.header}`,
                }))
              : [
                  { value: "api-key", label: "API key" },
                  { value: "bearer", label: "Bearer token" },
                  { value: "basic", label: "Basic" },
                ]
          }
        />
        <TextField
          id="new-secret"
          label="Credential secret reference (optional)"
          value={draftSecret}
          onChange={(e) => setDraftSecret(e.target.value)}
          hint="A secret reference id, never a credential value. The value itself is never shown here."
        />
        <label style={{ display: "flex", gap: 8, alignItems: "center", marginTop: 8 }}>
          <input type="checkbox" checked={draftLoopback} onChange={(e) => setDraftLoopback(e.target.checked)} />
          Allow plaintext HTTP to this loopback endpoint (D-18 — names the endpoint; required for http://127.0.0.1/::1)
        </label>
        <div style={{ display: "flex", gap: 8, marginTop: 16 }}>
          <Button disabled={busy} onClick={() => void createInstance()}>
            Create instance
          </Button>
          <Button variant="secondary" onClick={() => setShowCreate(false)}>
            Cancel
          </Button>
        </div>
      </Dialog>)}

      {showMapping && (<Dialog onClose={() => setShowMapping(false)} title="New mapping">
        <Select
          id="map-aggregate"
          label="Aggregate"
          value={mapAggregate}
          onChange={(e) => setMapAggregate(e.target.value as (typeof AGGREGATES)[number])}
          options={AGGREGATES.map((a) => ({ value: a, label: a }))}
        />
        <p>
          Writes into a field the target does not own are refused at validation time (S-01). Approval, execution and
          verification state can never be inbound-updatable (S-03).
        </p>
        {instance && instance.adapterKey !== "generic-rest" && instance.adapterKey !== "custom-sdk" && (
          <div style={{ marginBottom: 12 }}>
            <Button variant="secondary" disabled={busy} onClick={() => void loadDefaultMapping()}>
              Load {instance.adapterKey} default incident mapping
            </Button>
            <p style={{ marginTop: 4 }}>
              Starting template from the Step 8 adapter profile — field names and choice values are per-tenant;
              confirm them against your instance, then validate.
            </p>
          </div>
        )}
        {mapFields.map((f, idx) => (
          <div key={idx} style={{ display: "flex", gap: 8, alignItems: "flex-end", flexWrap: "wrap", marginBottom: 8 }}>
            <TextField
              id={`map-source-${idx}`}
              label="External field"
              value={f.source}
              onChange={(e) => {
                const next = [...mapFields];
                next[idx] = { ...next[idx], source: e.target.value };
                setMapFields(next);
              }}
            />
            <Select
              id={`map-canonical-${idx}`}
              label="Canonical field"
              value={f.canonical}
              onChange={(e) => {
                const next = [...mapFields];
                next[idx] = { ...next[idx], canonical: e.target.value };
                setMapFields(next);
              }}
              options={CANONICAL_INCIDENT_FIELDS.map((c) => ({ value: c, label: c }))}
            />
            <Select
              id={`map-direction-${idx}`}
              label="Direction"
              value={f.direction}
              onChange={(e) => {
                const next = [...mapFields];
                next[idx] = { ...next[idx], direction: e.target.value as IntegrationMappingField["direction"] };
                setMapFields(next);
              }}
              options={[
                { value: "inbound", label: "inbound" },
                { value: "outbound", label: "outbound" },
                { value: "bidirectional", label: "bidirectional" },
                { value: "read-only-mirror", label: "read-only-mirror" },
                { value: "disabled", label: "disabled" },
              ]}
            />
            <Select
              id={`map-owner-${idx}`}
              label="Owner"
              value={f.owner}
              onChange={(e) => {
                const next = [...mapFields];
                next[idx] = { ...next[idx], owner: e.target.value as "external" | "molecule" };
                setMapFields(next);
              }}
              options={[
                { value: "external", label: "external" },
                { value: "molecule", label: "molecule" },
              ]}
            />
            <Button
              variant="secondary"
              onClick={() => setMapFields(mapFields.filter((_, i) => i !== idx))}
            >
              Remove
            </Button>
          </div>
        ))}
        <Button
          variant="secondary"
          onClick={() =>
            setMapFields([
              ...mapFields,
              { source: "", canonical: "title", transform: "copy", direction: "inbound", owner: "external" },
            ])
          }
        >
          Add field
        </Button>
        {mapErrors.length > 0 && (
          <div style={{ marginTop: 12 }}>
            {mapErrors.map((e, i) => (
              <p key={i} style={{ color: "var(--danger)" }}>
                {e}
              </p>
            ))}
          </div>
        )}
        <div style={{ display: "flex", gap: 8, marginTop: 16 }}>
          <Button disabled={busy} onClick={() => void validateMapping()}>
            Validate only
          </Button>
          <Button disabled={busy} onClick={() => void createMapping()}>
            Create draft mapping
          </Button>
          <Button variant="secondary" onClick={() => setShowMapping(false)}>
            Cancel
          </Button>
        </div>
      </Dialog>)}

      {showOpenApi && (<Dialog onClose={() => setShowOpenApi(false)} title="Import OpenAPI document">
        <p>
          Paste-only in Step 7 (no URL fetch). OpenAPI 3.x only, 5 MiB limit. Remote $refs are refused. Writes and
          deletes default to off; select endpoints explicitly — nothing is selected by default.
        </p>
        <Textarea
          id="openapi-doc"
          label="OpenAPI document (JSON or YAML)"
          rows={10}
          value={openApiDoc}
          onChange={(e) => setOpenApiDoc(e.target.value)}
        />
        {openApiResult && (
          <p>
            Imported definition v{openApiResult.version} ({openApiResult.status}). Hash{" "}
            <span className="mono">{openApiResult.openapiHash.slice(0, 16)}…</span>
          </p>
        )}
        <div style={{ display: "flex", gap: 8, marginTop: 16 }}>
          <Button disabled={busy} onClick={() => void importOpenApi()}>
            Import
          </Button>
          <Button variant="secondary" onClick={() => setShowOpenApi(false)}>
            Close
          </Button>
        </div>
      </Dialog>)}

      {showLink && (<Dialog onClose={() => setShowLink(false)} title="Link records manually">
        <p>
          Creates a 1:1 correlation between a Molecule record and an external record. The current Molecule record is
          seeded as the common ancestor, so the next sync does not re-flag every field.
        </p>
        <TextField id="link-molecule" label="Molecule record id" value={linkMoleculeId} onChange={(e) => setLinkMoleculeId(e.target.value)} />
        <TextField id="link-external" label="External id" value={linkExternalId} onChange={(e) => setLinkExternalId(e.target.value)} />
        <div style={{ display: "flex", gap: 8, marginTop: 16 }}>
          <Button disabled={busy} onClick={() => void linkCorrelation()}>
            Link records
          </Button>
          <Button variant="secondary" onClick={() => setShowLink(false)}>
            Cancel
          </Button>
        </div>
      </Dialog>)}

      {resolving !== null && (<Dialog onClose={() => setResolving(null)} title="Resolve review item">
        {resolving && (
          <div>
            <p>
              <strong>{reviewKindLabel(resolving.kind)}</strong> — field{" "}
              <span className="mono">{resolving.field ?? "—"}</span>
            </p>
            <p>{resolving.reason}</p>
            <p>
              Old: {reviewValueLabel(resolving.oldValue)} · Current: {reviewValueLabel(resolving.currentValue)} ·
              Incoming: {reviewValueLabel(resolving.incomingValue)} · Ownership: {resolving.ownership ?? "unknown"} ·
              Proposed: {resolving.proposedResolution ?? "none recorded"}
            </p>
            <Select
              id="resolve-choice"
              label="Resolution"
              value={resolveChoice}
              onChange={(e) => setResolveChoice(e.target.value)}
              options={
                resolving.kind === "import"
                  ? [
                      { value: "import", label: reviewResolutionLabel("import") },
                      { value: "discard", label: reviewResolutionLabel("discard") },
                    ]
                  : [
                      { value: "keep-local", label: reviewResolutionLabel("keep-local") },
                      { value: "take-incoming", label: reviewResolutionLabel("take-incoming") },
                      { value: "merged", label: reviewResolutionLabel("merged") },
                    ]
              }
            />
            {resolveChoice === "merged" && (
              <Textarea
                id="resolve-value"
                label="Merged value (JSON)"
                rows={4}
                value={resolveValue}
                onChange={(e) => setResolveValue(e.target.value)}
              />
            )}
            <TextField
              id="resolve-reason"
              label="Reason (required, audited)"
              value={resolveReason}
              onChange={(e) => setResolveReason(e.target.value)}
            />
            <div style={{ display: "flex", gap: 8, marginTop: 16 }}>
              <Button disabled={busy || !canSync} onClick={() => void resolve()}>
                Resolve
              </Button>
              <Button variant="secondary" onClick={() => setResolving(null)}>
                Cancel
              </Button>
            </div>
          </div>
        )}
      </Dialog>)}
    </IntegrationsWorkspace>
  );
}
