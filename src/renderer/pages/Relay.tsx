import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  TextField,
} from "../components/primitives";
import {
  ConfirmDialog,
  Dialog,
  EmptyState,
  ErrorState,
  LoadingState,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import { formatBytes, formatDateTime } from "../lib/itsm";
import { RelayE2E } from "./RelayE2E";
import { ObservabilitySecondary, ObservabilityStaleBanner, ObservabilityWorkspace, useObservabilitySources } from "./ObservabilityWorkspace";
import {
  EVIDENCE_CHUNK_SIZE,
  EVIDENCE_MAX_CHUNKS,
  NOT_IMPLEMENTED_CAPABILITIES,
  PERM_RELAY_HOSTKEY_TRUST,
  PERM_RELAY_JOB_SUBMIT,
  PERM_RELAY_READ,
  READ_ONLY_CAPABILITIES,
  capabilityLabel,
  decodeEvidenceChunk,
  failureKindLabel,
  isRelayJobCancellable,
  isRelayJobRejected,
  jobStateLabel,
  newIdempotencyKey,
  rejectionLabel,
  rolloutStageLabel,
  runtimeStateExplanation,
  runtimeStateLabel,
  workerStateLabel,
} from "../lib/step16";
import type {
  ApiError,
  RelayEvidence,
  RelayGroup,
  RelayHealth,
  RelayHostKey,
  RelayJob,
  RelayJobDetail,
  RelayNode,
} from "../../shared/ipc";

/**
 * Relay (ITSM Step 16) — local Relay worker: health, groups, nodes,
 * jobs, evidence, host keys.
 *
 * What this page shows, honestly:
 * - Everything comes from the engine (`relay.*`). Until the engine
 *   implements those methods, every call returns the engine's
 *   honest refusal and the section shows that error — never
 *   invented rows, never a simulated success.
 * - The health card reports the runtime state as the engine
 *   reports it. `relay-runtime-not-installed` means no Python
 *   runtime is available and no job can run — it is shown as
 *   absent, never as a green worker.
 * - The submit form offers READ-ONLY capabilities only
 *   (`inventory.collect`, `config.fetch`, `config.backup`).
 *   `compareBaseline` is a separate engine method
 *   (`relay.device.compareBaseline`), not a submittable job.
 *   Write capabilities (`config.apply`, `config.rollback`) are
 *   not offered in Step 16 — they are listed as honestly
 *   not-implemented, disabled with the reason.
 * - Step 16 is lab-only: a job naming a production device is
 *   refused at creation (Relay Design §6). Remote Relay,
 *   rendering, apply/rollback, `verify.run` and discovery are
 *   not Step 16 and are shown as not-implemented, never as
 *   working controls.
 * - Evidence: redacted artifacts are shown as redacted, never
 *   rendered; chunked artifacts are fetched sequentially and
 *   assembled in order; content is rendered as text, never
 *   executed.
 * - Host-key trust is type-to-confirm: the operator types the
 *   fingerprint exactly. The fingerprint is shown in full.
 */

function jobStateBadge(state: string) {
  const tone =
    state === "completed" || state === "evaluated" || state === "closed"
      ? "ok"
      : state === "failed" || state === "rejected" || state === "expired"
        ? "danger"
        : state === "running" || state === "dispatched" || state === "acknowledged"
          ? "info"
          : state === "cancelled"
            ? "muted"
            : "warning";
  return <Badge tone={tone}>{jobStateLabel(state)}</Badge>;
}

function runtimeBadge(state: string) {
  const tone =
    state === "bundled"
      ? "ok"
      : state === "provisioning"
        ? "warning"
        : state === "relay-runtime-not-installed" || state === "degraded"
          ? "danger"
          : "muted";
  return <Badge tone={tone}>{runtimeStateLabel(state)}</Badge>;
}

function eventLabel(ev: { eventType?: string; type?: string }): string {
  return ev.eventType ?? ev.type ?? "event";
}

function eventTime(ev: { createdAt?: string; at?: string }): string {
  return formatDateTime(ev.createdAt ?? ev.at ?? null);
}

const GROUP_COLUMNS: Column<RelayGroup>[] = [
  {
    key: "id",
    header: "Group",
    render: (g) => <code>{g.id}</code>,
    sortable: true,
    sortValue: (g) => g.id,
  },
  { key: "name", header: "Name", render: (g) => g.name, sortable: true, sortValue: (g) => g.name },
  {
    key: "rolloutStage",
    header: "Rollout stage",
    render: (g) => rolloutStageLabel(g.rolloutStage),
    sortable: true,
    sortValue: (g) => g.rolloutStage,
  },
  {
    key: "labOnly",
    header: "Lab only",
    render: (g) =>
      g.labOnly ? <Badge tone="info">Lab only</Badge> : <Badge tone="muted">Not lab-only</Badge>,
  },
  {
    key: "state",
    header: "State",
    render: (g) => g.state ?? "—",
    sortable: true,
    sortValue: (g) => g.state ?? "",
  },
  {
    key: "members",
    header: "Members",
    render: (g) =>
      g.memberCount !== undefined && g.memberCount !== null
        ? String(g.memberCount)
        : g.memberNodeIds
          ? String(g.memberNodeIds.length)
          : "—",
  },
  {
    key: "createdAt",
    header: "Created",
    render: (g) => formatDateTime(g.createdAt),
  },
];

const NODE_COLUMNS: Column<RelayNode>[] = [
  {
    key: "id",
    header: "Node",
    render: (n) => <code>{n.id}</code>,
    sortable: true,
    sortValue: (n) => n.id,
  },
  { key: "name", header: "Name", render: (n) => n.name ?? "—", sortable: true, sortValue: (n) => n.name ?? "" },
  {
    key: "state",
    header: "State",
    render: (n) => <Badge tone={n.state === "connected" || n.state === "enrolled" ? "ok" : n.state === "revoked" || n.state === "disconnected" ? "danger" : "muted"}>{n.state}</Badge>,
    sortable: true,
    sortValue: (n) => n.state,
  },
  { key: "groupId", header: "Group", render: (n) => (n.groupId ? <code>{n.groupId}</code> : "—") },
  {
    key: "lastHeartbeat",
    header: "Last heartbeat",
    render: (n) => formatDateTime(n.lastHeartbeat),
    sortable: true,
    sortValue: (n) => n.lastHeartbeat ?? "",
  },
  { key: "version", header: "Version", render: (n) => n.version ?? "—" },
];

const HOSTKEY_COLUMNS: Column<RelayHostKey>[] = [
  { key: "host", header: "Host", render: (k) => <code>{k.host}</code>, sortable: true, sortValue: (k) => k.host },
  {
    key: "fingerprint",
    header: "Fingerprint",
    render: (k) => <code>{k.fingerprint}</code>,
  },
  { key: "algorithm", header: "Algorithm", render: (k) => k.algorithm ?? "—" },
  { key: "trustedBy", header: "Trusted by", render: (k) => k.trustedBy ?? "—" },
  { key: "trustedAt", header: "Trusted at", render: (k) => formatDateTime(k.trustedAt) },
];

const NOT_IN_STEP_16: { name: string; reason: string }[] = [
  {
    name: "Remote Relay",
    reason: "The gateway binary + supervisor + mTLS (Relay Design §13 item 7) comes after the local Relay is verified. Remote is not a Day 1 requirement and must not block the local Relay — no remote node can be registered from this page.",
  },
  {
    name: "plan.render",
    reason: "No template renderer exists yet — rendering is Step 17. The render capability is not offered here.",
  },
  {
    name: "config.rollback",
    reason: "Rollback is not offered; config.apply shadow/canary is in E2E templates above (flag-gated).",
  },
  {
    name: "verify.run",
    reason: "Post-apply verification is not offered by this build.",
  },
  {
    name: "Discovery",
    reason: "There is no discovery capability in Step 16. Nodes are registered explicitly (relay.node.register) and endpoints are created explicitly — nothing here scans a network.",
  },

  {
    name: "Host-key rotation & evidence deletion",
    reason: "relay.hostkey.rotate and relay.evidence.delete exist in the API contract but are not offered by this build — trust, list and revoke only.",
  },
  {
    name: "Group & node administration",
    reason: "Group create/suspend/revoke and node register/suspend/revoke exist in the API contract but are not offered by this build — this page lists groups and nodes read-only.",
  },
];

export function RelayPage() {
  const { notify } = useToast();
  const canRead = isDesignPreview || hasPermission(PERM_RELAY_READ);
  const canTrustHostKey = isDesignPreview || hasPermission(PERM_RELAY_HOSTKEY_TRUST);
  const canSubmit = isDesignPreview || hasPermission(PERM_RELAY_JOB_SUBMIT);

  const [health, setHealth] = useState<RelayHealth | null>(null);
  const [healthError, setHealthError] = useState<ApiError | null>(null);
  const [groups, setGroups] = useState<RelayGroup[]>([]);
  const [groupsError, setGroupsError] = useState<string | null>(null);
  const [nodes, setNodes] = useState<RelayNode[]>([]);
  const [nodesError, setNodesError] = useState<string | null>(null);
  const [jobs, setJobs] = useState<RelayJob[]>([]);
  const [jobsTotal, setJobsTotal] = useState(0);
  const [jobsError, setJobsError] = useState<string | null>(null);
  const [jobStateFilter, setJobStateFilter] = useState("");
  const [hostKeys, setHostKeys] = useState<RelayHostKey[]>([]);
  const [hostKeysError, setHostKeysError] = useState<string | null>(null);
  const [evidenceRows, setEvidenceRows] = useState<RelayEvidence[]>([]);
  const [evidenceTotal, setEvidenceTotal] = useState(0);
  const [evidenceError, setEvidenceError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const sources = useObservabilitySources();

  const [selectedJob, setSelectedJob] = useState<RelayJob | null>(null);
  const [jobDetail, setJobDetail] = useState<RelayJobDetail | null>(null);
  const [jobDetailLoading, setJobDetailLoading] = useState(false);
  const [jobDetailError, setJobDetailError] = useState<string | null>(null);
  const [showCancel, setShowCancel] = useState(false);
  const [cancelReason, setCancelReason] = useState("");
  const [cancelBusy, setCancelBusy] = useState(false);

  const [capability, setCapability] = useState<string>(READ_ONLY_CAPABILITIES[0]);
  const [targetCiId, setTargetCiId] = useState("");
  const [endpointId, setEndpointId] = useState("");
  const [groupId, setGroupId] = useState("");
  const [changeId, setChangeId] = useState("");
  const [submitError, setSubmitError] = useState<string | null>(null);
  const [submitBusy, setSubmitBusy] = useState(false);

  const [showTrust, setShowTrust] = useState(false);
  const [trustHost, setTrustHost] = useState("");
  const [trustFingerprint, setTrustFingerprint] = useState("");
  const [trustEndpointId, setTrustEndpointId] = useState("");
  const [trustAlgorithm, setTrustAlgorithm] = useState("ecdsa-sha2-nistp256");
  const [revokeKey, setRevokeKey] = useState<RelayHostKey | null>(null);
  const [revokeBusy, setRevokeBusy] = useState(false);
  const [confirmTrust, setConfirmTrust] = useState(false);
  const [trustBusy, setTrustBusy] = useState(false);

  const [evidenceView, setEvidenceView] = useState<RelayEvidence | null>(null);
  const [evidenceText, setEvidenceText] = useState<string | null>(null);
  const [evidenceTruncated, setEvidenceTruncated] = useState(false);
  const [evidenceLoading, setEvidenceLoading] = useState(false);
  const [evidenceViewError, setEvidenceViewError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    const api = getApi();
    const [healthRes, groupsRes, nodesRes, jobsRes, keysRes, evRes] = await Promise.all([
      api.getRelayHealth(),
      api.listRelayGroups(),
      api.listRelayNodes(),
      api.listRelayJobs({ limit: 100 }),
      api.listRelayHostKeys(),
      api.listRelayEvidence({ limit: 100 }),
    ]);
    setLoading(false);
    if (healthRes.ok) {
      sources.succeed("health");
      setHealth(healthRes.data);
      setHealthError(null);
    } else if (!sources.fail("health")) {
      setHealth(null);
      setHealthError(healthRes.error);
    } else {
      setHealthError(null); // keep last-good health, labelled stale
    }
    if (groupsRes.ok) {
      sources.succeed("groups");
      setGroups(groupsRes.data);
      setGroupsError(null);
    } else if (!sources.fail("groups")) {
      setGroupsError(groupsRes.error.message);
    } else {
      setGroupsError(null); // keep last-good groups, labelled stale
    }
    if (nodesRes.ok) {
      sources.succeed("nodes");
      setNodes(nodesRes.data);
      setNodesError(null);
    } else if (!sources.fail("nodes")) {
      setNodesError(nodesRes.error.message);
    } else {
      setNodesError(null);
    }
    if (jobsRes.ok) {
      sources.succeed("jobs");
      setJobs(jobsRes.data.jobs);
      setJobsTotal(jobsRes.data.total);
      setJobsError(null);
    } else if (!sources.fail("jobs")) {
      setJobsError(jobsRes.error.message);
    } else {
      setJobsError(null); // keep last-good jobs + total, labelled stale
    }
    if (keysRes.ok) {
      sources.succeed("hostKeys");
      setHostKeys(keysRes.data);
      setHostKeysError(null);
    } else if (!sources.fail("hostKeys")) {
      setHostKeysError(keysRes.error.message);
    } else {
      setHostKeysError(null);
    }
    if (evRes.ok) {
      sources.succeed("evidence");
      setEvidenceRows(evRes.data.evidence);
      setEvidenceTotal(evRes.data.total);
      setEvidenceError(null);
    } else if (!sources.fail("evidence")) {
      setEvidenceError(evRes.error.message);
    } else {
      setEvidenceError(null); // keep last-good evidence + total, stale
    }
  }, []);

  useEffect(() => {
    if (!canRead) return;
    void load();
  }, [canRead, load]);

  const loadJobDetail = useCallback(async (job: RelayJob) => {
    setSelectedJob(job);
    setJobDetail(null);
    setJobDetailError(null);
    setJobDetailLoading(true);
    const res = await getApi().getRelayJob(job.jobId || job.id);
    setJobDetailLoading(false);
    if (!res.ok) {
      setJobDetailError(res.error.message);
      return;
    }
    setJobDetail(res.data);
  }, []);

  const openEvidence = useCallback(async (evidenceId: string) => {
    setEvidenceView(null);
    setEvidenceText(null);
    setEvidenceTruncated(false);
    setEvidenceViewError(null);
    setEvidenceLoading(true);
    const res = await getApi().getRelayEvidence(evidenceId);
    if (!res.ok) {
      setEvidenceLoading(false);
      setEvidenceViewError(res.error.message);
      setEvidenceView({ id: evidenceId, sha256: "", kind: "", recordType: "", recordId: "", sizeBytes: 0, content: null, requiresChunked: false });
      return;
    }
    const data = res.data;
    setEvidenceView(data);
    if (data.redacted) {
      // Redacted at store time: never render content, never fetch chunks.
      setEvidenceLoading(false);
      return;
    }
    if (data.content !== null) {
      setEvidenceText(data.content);
      setEvidenceLoading(false);
      return;
    }
    if (!data.requiresChunked) {
      setEvidenceLoading(false);
      setEvidenceViewError("The engine returned no content and did not ask for a chunked fetch — nothing to show.");
      return;
    }
    // Chunked: fetch sequentially, advancing by the returned length.
    let offset = 0;
    let text = "";
    let chunks = 0;
    let failed: string | null = null;
    while (offset < data.sizeBytes && chunks < EVIDENCE_MAX_CHUNKS) {
      const chunk = await getApi().getRelayEvidenceChunk({
        evidenceId: data.id,
        offset,
        length: EVIDENCE_CHUNK_SIZE,
      });
      if (!chunk.ok) {
        failed = chunk.error.message;
        break;
      }
      if (chunk.data.length <= 0) {
        failed = "The engine returned an empty chunk — the artifact cannot be assembled.";
        break;
      }
      text += decodeEvidenceChunk(chunk.data.base64);
      offset += chunk.data.length;
      chunks++;
    }
    setEvidenceLoading(false);
    if (failed) {
      setEvidenceViewError(failed);
      return;
    }
    if (offset < data.sizeBytes) {
      setEvidenceTruncated(true);
    }
    setEvidenceText(text);
  }, []);

  const submitJob = async () => {
    if (!targetCiId.trim()) {
      setSubmitError("Target CI id is required.");
      return;
    }
    setSubmitError(null);
    setSubmitBusy(true);
    const res = await getApi().submitRelayJob({
      capability,
      targetCiId: targetCiId.trim(),
      ...(endpointId.trim() ? { endpointId: endpointId.trim() } : {}),
      ...(groupId ? { groupId } : {}),
      ...(changeId.trim() ? { changeId: changeId.trim() } : {}),
      idempotencyKey: newIdempotencyKey(),
    });
    setSubmitBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      setSubmitError(res.error.message);
      return;
    }
    notify("success", `Relay job ${res.data.jobId} submitted (${res.data.state}).`);
    setTargetCiId("");
    setEndpointId("");
    setChangeId("");
    await load();
  };

  const cancelJob = async () => {
    if (!selectedJob) return;
    if (!cancelReason.trim()) {
      notify("error", "A reason is required to cancel a job.");
      return;
    }
    setCancelBusy(true);
    const res = await getApi().cancelRelayJob({
      jobId: selectedJob.jobId || selectedJob.id,
      reason: cancelReason.trim(),
    });
    setCancelBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify("success", `Relay job ${res.data.jobId} cancelled (${res.data.state}).`);
    setShowCancel(false);
    setCancelReason("");
    setJobDetail((prev) => (prev ? { ...prev, job: res.data } : prev));
    await load();
  };

  const trustHostKey = async () => {
    if (!trustHost.trim() || !trustFingerprint.trim()) {
      notify("error", "Host and fingerprint are both required.");
      return;
    }
    setTrustBusy(true);
    const res = await getApi().trustRelayHostKey({
      host: trustHost.trim(),
      fingerprint: trustFingerprint.trim(),
      ...(trustEndpointId.trim() ? { endpointId: trustEndpointId.trim() } : {}),
      algorithm: trustAlgorithm,
    });
    setTrustBusy(false);
    setConfirmTrust(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify("success", `Host key trusted for ${res.data.host}.`);
    setShowTrust(false);
    setTrustHost("");
    setTrustFingerprint("");
    setTrustEndpointId("");
    await load();
  };

  const revokeHostKey = async () => {
    if (!revokeKey) return;
    setRevokeBusy(true);
    const res = await getApi().revokeRelayHostKey({ hostKeyId: revokeKey.id });
    setRevokeBusy(false);
    setRevokeKey(null);
    if (!res.ok) { notify("error", res.error.message); return; }
    notify("success", `Host key revoked for ${res.data.host} — it no longer matches at dispatch.`);
    await load();
  };

  if (!canRead) {
    return (
      <ObservabilityWorkspace active="relay">
      <>
        <PageHeader drawingNo="MOL-RY-001"
          title="Relay"
          description="Local Relay worker: read-only jobs against lab devices, with evidence and host-key trust."
        />
        <EmptyState
          title="No relay permission"
          description="Your role holds no relay permission. Reading relay state needs relay:read (Admin, Operator, Read-Only). The Approver role has no relay permissions, so there is nothing to show here — this is a permission state, not an empty list."
        />
      </>
      </ObservabilityWorkspace>
    );
  }

  if (loading)
    return (
      <ObservabilityWorkspace active="relay">
        <LoadingState label="Loading relay state…" />
      </ObservabilityWorkspace>
    );

  // The "rejected" filter is a COMPUTED pseudo-state (issue
  // #16): the engine never stores "rejected" as a job state
  // (D3 — stored status stays "closed"), so a rejected job is
  // one whose failureCode is in the rejection-code set.
  const filteredJobs = jobStateFilter
    ? jobStateFilter === "rejected"
      ? jobs.filter((j) => isRelayJobRejected(j))
      : jobs.filter((j) => j.state === jobStateFilter)
    : jobs;

  const jobColumns: Column<RelayJob>[] = [
    {
      key: "jobId",
      header: "Job",
      render: (j) => (
        <button type="button" className="link-button" onClick={() => void loadJobDetail(j)}>
          <code>{j.jobId}</code>
        </button>
      ),
      sortable: true,
      sortValue: (j) => j.jobId,
    },
    {
      key: "capability",
      header: "Capability",
      render: (j) => capabilityLabel(j.capability),
      sortable: true,
      sortValue: (j) => j.capability,
    },
    { key: "state", header: "State", render: (j) => jobStateBadge(j.state), sortable: true, sortValue: (j) => j.state },
    {
      key: "targetCiId",
      header: "Target CI",
      render: (j) => <code>{j.targetCiId}</code>,
      sortable: true,
      sortValue: (j) => j.targetCiId,
    },
    {
      key: "failure",
      header: "Failure",
      render: (j) =>
        j.failureKind
          ? `${failureKindLabel(j.failureKind)}${j.failureCode ? ` (${j.failureCode})` : ""}`
          : "—",
    },
    {
      key: "createdAt",
      header: "Created",
      render: (j) => formatDateTime(j.createdAt),
      sortable: true,
      sortValue: (j) => j.createdAt,
    },
  ];

  const evidenceColumns: Column<RelayEvidence>[] = [
    {
      key: "id",
      header: "Evidence",
      render: (e) => (
        <button type="button" className="link-button" onClick={() => void openEvidence(e.id)}>
          <code>{e.id}</code>
        </button>
      ),
      sortable: true,
      sortValue: (e) => e.id,
    },
    { key: "kind", header: "Kind", render: (e) => e.kind, sortable: true, sortValue: (e) => e.kind },
    {
      key: "record",
      header: "Record",
      render: (e) => (
        <>
          <code>{e.recordType}</code> / <code>{e.recordId}</code>
        </>
      ),
    },
    {
      key: "sizeBytes",
      header: "Size",
      render: (e) => formatBytes(e.sizeBytes),
      sortable: true,
      sortValue: (e) => e.sizeBytes,
    },
    {
      key: "sha256",
      header: "SHA-256",
      render: (e) => <code>{e.sha256 ? `${e.sha256.slice(0, 16)}…` : "—"}</code>,
    },
    {
      key: "redacted",
      header: "Redacted",
      render: (e) =>
        e.redacted ? <Badge tone="warning">Redacted</Badge> : <Badge tone="muted">Not redacted</Badge>,
    },
  ];

  return (
    <ObservabilityWorkspace active="relay">
    <>
      <PageHeader drawingNo="MOL-RY-001"
        title="Relay"
        description="Local Relay worker: read-only jobs against lab devices, with evidence and host-key trust. Step 16 is lab-only — a job naming a production device is refused at creation."
        actions={<Button onClick={() => void load()}>Refresh</Button>}
      />

      <Card title="Relay health">
        <ObservabilityStaleBanner staleSince={sources.stale.health ?? null} />
        {healthError ? (
          <ErrorState
            title="Could not load relay health"
            description={healthError.message}
            onRetry={() => void load()}
          />
        ) : health ? (
          <>
            <dl className="kv-list">
              <dt>Worker state</dt>
              <dd>
                <Badge tone={health.worker.state === "running" ? "ok" : health.worker.state === "not-installed" ? "danger" : "warning"}>
                  {workerStateLabel(health.worker.state)}
                </Badge>
                {health.worker.pid !== undefined && health.worker.pid !== null ? ` (pid ${health.worker.pid})` : ""}
                {health.worker.version ? ` — version ${health.worker.version}` : ""}
              </dd>
              <dt>Runtime state</dt>
              <dd>
                {runtimeBadge(health.runtime.state)}
                {health.runtime.pythonPath ? ` — ${health.runtime.pythonPath}` : ""}
                {health.runtime.venvReady !== undefined ? (health.runtime.venvReady ? " — venv ready" : " — venv not ready") : ""}
              </dd>
              <dt>Jobs</dt>
              <dd>
                {health.jobs.active} active / {health.jobs.total} total
              </dd>
            </dl>
            <p className="form-note">{runtimeStateExplanation(health.runtime.state)}</p><p><Button onClick={async()=>{const r=await getApi().startRelayWorker(); if(r.ok){notify("success","Relay worker started"); await load();} else notify("error",r.error.message);}}>Start worker</Button></p>
            {health.runtime.state === "relay-runtime-not-installed" ? (
              <p className="form-note">
                No job can run while the runtime is absent. This is an
                honest not-installed state, not an idle worker.
              </p>
            ) : null}
          </>
        ) : (
          <EmptyState
            title="No relay health reported"
            description="The engine returned no relay health. Health is produced by the engine once the relay.* methods are implemented."
          />
        )}
      </Card>

      <RelayE2E onChanged={() => void load()} />
      <div style={{ marginTop: 20 }}>
        <Card title="Relay groups">
        <ObservabilityStaleBanner staleSince={sources.stale.groups ?? null} />
          {groupsError ? (
            <ErrorState title="Could not load relay groups" description={groupsError} onRetry={() => void load()} />
          ) : (
            <DataTable
              columns={GROUP_COLUMNS}
              rows={groups}
              rowKey={(g) => g.id}
              searchPlaceholder="Search groups"
              searchText={(g) => `${g.id} ${g.name} ${g.rolloutStage} ${g.state ?? ""}`}
              emptyTitle="No relay groups"
              emptyDescription="The engine returned no relay groups. Groups are created by relay.group.create (not offered by this build — see “Not in Step 16” below)."
            />
          )}
        </Card>
      </div>

      <div style={{ marginTop: 20 }}>
        <Card title="Relay nodes">
        <ObservabilityStaleBanner staleSince={sources.stale.nodes ?? null} />
          {nodesError ? (
            <ErrorState title="Could not load relay nodes" description={nodesError} onRetry={() => void load()} />
          ) : (
            <DataTable
              columns={NODE_COLUMNS}
              rows={nodes}
              rowKey={(n) => n.id}
              searchPlaceholder="Search nodes"
              searchText={(n) => `${n.id} ${n.name ?? ""} ${n.state} ${n.groupId ?? ""}`}
              emptyTitle="No relay nodes"
              emptyDescription="The engine returned no relay nodes. Nodes are registered by relay.node.register (not offered by this build — see “Not in Step 16” below); a node that has never checked in shows no heartbeat."
            />
          )}
        </Card>
      </div>

      <div style={{ marginTop: 20 }}>
        <Card title={`Relay jobs${jobsTotal > 0 ? ` (${jobsTotal} total)` : ""}`}>
          <ObservabilityStaleBanner staleSince={sources.stale.jobs ?? null} />
          {jobsError ? (
            <ErrorState title="Could not load relay jobs" description={jobsError} onRetry={() => void load()} />
          ) : (
            <>
              <div style={{ display: "flex", gap: 12, marginBottom: 12, alignItems: "flex-end" }}>
                <div style={{ minWidth: 200 }}>
                  <Select
                    id="relay-job-state-filter"
                    label="State filter"
                    value={jobStateFilter}
                    options={["", "created", "validated", "dispatched", "acknowledged", "running", "completed", "failed", "expired", "cancelled", "rejected", "evaluated", "closed"]}
                    onChange={(e) => setJobStateFilter(e.target.value)}
                  />
                </div>
              </div>
              <DataTable
                columns={jobColumns}
                rows={filteredJobs}
                rowKey={(j) => j.jobId || j.id}
                searchPlaceholder="Search jobs"
                searchText={(j) => `${j.jobId} ${j.capability} ${j.state} ${j.targetCiId} ${j.failureKind ?? ""}`}
                emptyTitle="No relay jobs"
                emptyDescription="The engine returned no relay jobs. Submit a read-only job below to create one."
              />
            </>
          )}
        </Card>
      </div>

      <div style={{ marginTop: 20 }}>
        <Card title="Submit a read-only job">
          {!canSubmit ? (
            <EmptyState
              title="No job-submit permission"
              description="Submitting a relay job needs relay:submit (Admin only). Your role cannot submit jobs — the lists above are still readable."
            />
          ) : (
            <>
              <p className="form-note">
                Read-only jobs only. The job runs against a lab target
                through the local worker; a fresh idempotency key is
                minted per submit, so a re-submit is a new job, not a
                duplicate dispatch.
              </p>
              <div style={{ display: "flex", gap: 12, flexWrap: "wrap" }}>
                <div style={{ minWidth: 220, flex: "1 1 220px" }}>
                  <Select
                    id="relay-submit-capability"
                    label="Capability (read-only)"
                    value={capability}
                    options={[...READ_ONLY_CAPABILITIES]}
                    onChange={(e) => setCapability(e.target.value)}
                    required
                  />
                </div>
                <div style={{ minWidth: 220, flex: "1 1 220px" }}>
                  <TextField
                    id="relay-submit-target"
                    label="Target CI id"
                    hint="The CMDB configuration item this job runs against."
                    value={targetCiId}
                    onChange={(e) => setTargetCiId(e.target.value)}
                    autoComplete="off"
                    required
                  />
                </div>
                <div style={{ minWidth: 220, flex: "1 1 220px" }}>
                  <TextField
                    id="relay-submit-endpoint"
                    label="Endpoint ref (optional)"
                    hint="Endpoint record id for the target's connection details."
                    value={endpointId}
                    onChange={(e) => setEndpointId(e.target.value)}
                    autoComplete="off"
                  />
                </div>
                <div style={{ minWidth: 220, flex: "1 1 220px" }}>
                  <Select
                    id="relay-submit-group"
                    label="Relay group (optional)"
                    placeholder="No group — any eligible worker"
                    value={groupId}
                    options={groups.map((g) => ({ value: g.id, label: `${g.name} (${rolloutStageLabel(g.rolloutStage)}${g.labOnly ? ", lab-only" : ""})` }))}
                    onChange={(e) => setGroupId(e.target.value)}
                  />
                </div>
                <div style={{ minWidth: 220, flex: "1 1 220px" }}>
                  <TextField
                    id="relay-submit-change"
                    label="Change id (optional)"
                    hint="The change this job belongs to, if any."
                    value={changeId}
                    onChange={(e) => setChangeId(e.target.value)}
                    autoComplete="off"
                  />
                </div>
              </div>
              {submitError ? <p className="form-error">{submitError}</p> : null}
              <p style={{ marginTop: 12 }}>
                <Button onClick={() => void submitJob()} disabled={submitBusy || !targetCiId.trim()}>
                  {submitBusy ? "Submitting…" : "Submit job"}
                </Button>
              </p>
              <p className="form-note" style={{ marginTop: 12 }}>
                <strong>Not offered in Step 16 (write capabilities).</strong>
              </p>
              <ul>
                {NOT_IMPLEMENTED_CAPABILITIES.map((c) => (
                  <li key={c.capability} style={{ marginBottom: 8 }}>
                    <Badge tone="muted">Not implemented</Badge>{" "}
                    <code>{c.capability}</code> — {c.reason}
                  </li>
                ))}
              </ul>
            </>
          )}
        </Card>
      </div>

      <div style={{ marginTop: 20 }}>
        <Card title={`Evidence${evidenceTotal > 0 ? ` (${evidenceTotal} total)` : ""}`}>
          <ObservabilityStaleBanner staleSince={sources.stale.evidence ?? null} />
          {evidenceError ? (
            <ErrorState title="Could not load evidence" description={evidenceError} onRetry={() => void load()} />
          ) : (
            <DataTable
              columns={evidenceColumns}
              rows={evidenceRows}
              rowKey={(e) => e.id}
              searchPlaceholder="Search evidence"
              searchText={(e) => `${e.id} ${e.kind} ${e.recordType} ${e.recordId} ${e.sha256}`}
              emptyTitle="No evidence"
              emptyDescription="The engine returned no evidence records. Evidence is stored per job result and hash-verified against the result's evidence refs."
            />
          )}
          <p className="form-note" style={{ marginTop: 8 }}>
            Evidence content is rendered as text only. Redacted
            artifacts are shown as redacted and their content is never
            fetched or rendered. Artifacts over 512 KiB are fetched in
            sequential chunks and assembled in order.
          </p>
        </Card>
      </div>

      <div style={{ marginTop: 20 }}>
        <Card title="Trusted host keys">
          <ObservabilityStaleBanner staleSince={sources.stale.hostKeys ?? null} />
          {hostKeysError ? (
            <ErrorState title="Could not load host keys" description={hostKeysError} onRetry={() => void load()} />
          ) : (
            <>
              <DataTable
                columns={HOSTKEY_COLUMNS}
                rows={hostKeys}
                rowKey={(k) => k.id}
                searchPlaceholder="Search host keys"
                searchText={(k) => `${k.host} ${k.fingerprint}`}
                emptyTitle="No trusted host keys"
                emptyDescription="The engine returned no trusted host keys. Trusting a key requires typing its fingerprint exactly — a host key is never auto-accepted."
              />
              {hostKeys.map((k) => (
                <p key={k.id} className="form-note">
                  <code>{k.host}</code> {k.algorithm ?? ""} <code>{k.fingerprint}</code>{" "}
                  <Button disabled={!canTrustHostKey} onClick={() => setRevokeKey(k)}>Revoke</Button>
                </p>
              ))}
              <p style={{ marginTop: 12 }}>
                <Button
                  disabled={!canTrustHostKey}
                  title={canTrustHostKey ? "Trust a host key (type-to-confirm)" : "Trusting a host key needs relay:hostkey_trust (Admin only)."}
                  onClick={() => setShowTrust(true)}
                >
                  Trust host key
                </Button>{" "}
                <Button
                  disabled
                  title="Host-key rotation (relay.hostkey.rotate) is not offered by this build — trust, list and revoke only."
                >
                  Rotate host key
                </Button>
              </p>
              <p className="form-note">
                Rotation is not offered in Step 16:{" "}
                <code>relay.hostkey.rotate</code> exists in the API
                contract but this build offers trust, list and revoke only. A job accepts a presented key matching ANY trusted entry for its endpoint.
              </p>
            </>
          )}
        </Card>
      </div>

      <ObservabilitySecondary title="Not in Step 16 — not implemented, never implied">
      <div style={{ marginTop: 20 }}>
        <Card title="Not in Step 16">
          <p className="form-note">
            These capabilities are not part of this build. They are
            listed so the page never implies they work — each is
            disabled with the reason, never a working control.
          </p>
          <ul>
            {NOT_IN_STEP_16.map((item) => (
              <li key={item.name} style={{ marginBottom: 8 }}>
                <Badge tone="muted">Not implemented</Badge>{" "}
                <strong>{item.name}</strong> — {item.reason}
              </li>
            ))}
          </ul>
        </Card>
      </div>
      </ObservabilitySecondary>

      {selectedJob ? (
        <Dialog
          title={`Relay job — ${selectedJob.jobId}`}
          size="large"
          onClose={() => {
            setSelectedJob(null);
            setJobDetail(null);
            setJobDetailError(null);
          }}
          actions={
            <>
              <Button
                variant="ghost"
                onClick={() => {
                  setSelectedJob(null);
                  setJobDetail(null);
                  setJobDetailError(null);
                }}
              >
                Close
              </Button>
              {jobDetail && isRelayJobCancellable(jobDetail.job.state) && canSubmit ? (
                <Button variant="danger" onClick={() => setShowCancel(true)}>
                  Cancel job
                </Button>
              ) : null}
            </>
          }
        >
          {jobDetailLoading ? (
            <LoadingState label="Loading job…" />
          ) : jobDetailError ? (
            <ErrorState
              title="Could not load job"
              description={jobDetailError}
              onRetry={() => void loadJobDetail(selectedJob)}
            />
          ) : jobDetail ? (
            <>
              <dl className="kv-list">
                <dt>State</dt>
                <dd>{jobStateBadge(jobDetail.job.state)}</dd>
                <dt>Capability</dt>
                <dd>{capabilityLabel(jobDetail.job.capability)}</dd>
                <dt>Target CI</dt>
                <dd>
                  <code>{jobDetail.job.targetCiId}</code>
                </dd>
                <dt>Endpoint</dt>
                <dd>{jobDetail.job.endpointId ? <code>{jobDetail.job.endpointId}</code> : "—"}</dd>
                <dt>Group</dt>
                <dd>{jobDetail.job.groupId ? <code>{jobDetail.job.groupId}</code> : "—"}</dd>
                <dt>Change</dt>
                <dd>{jobDetail.job.changeId ? <code>{jobDetail.job.changeId}</code> : "—"}</dd>
                <dt>Idempotency key</dt>
                <dd>
                  <code>{jobDetail.job.idempotencyKey}</code>
                </dd>
                <dt>Failure</dt>
                <dd>
                  {jobDetail.job.rejection ? (
                    <>
                      {jobDetail.job.rejection.message}{" "}
                      <span className="form-note">
                        rejected before target execution — {jobDetail.job.rejection.stage} ·{" "}
                        {rejectionLabel(jobDetail.job.rejection.checkId)} ·{" "}
                        {jobDetail.job.rejection.checkId} ·{" "}
                        {jobDetail.job.rejection.failureCode}
                        {jobDetail.job.rejection.redispatched ? " · re-dispatched" : ""}
                      </span>
                    </>
                  ) : jobDetail.job.failureKind ? (
                    `${failureKindLabel(jobDetail.job.failureKind)}${jobDetail.job.failureCode ? ` (${jobDetail.job.failureCode})` : ""}`
                  ) : (
                    "—"
                  )}
                </dd>
                <dt>Created</dt>
                <dd>{formatDateTime(jobDetail.job.createdAt)}</dd>
                <dt>Completed</dt>
                <dd>{formatDateTime(jobDetail.job.completedAt)}</dd>
              </dl>

              <h3 style={{ marginTop: 16 }}>Lifecycle timeline</h3>
              {jobDetail.events.length === 0 ? (
                <p className="form-note">No lifecycle events recorded for this job yet.</p>
              ) : (
                <ol>
                  {jobDetail.events.map((ev, i) => (
                    <li key={`${eventLabel(ev)}-${i}`} style={{ marginBottom: 4 }}>
                      <code>{eventLabel(ev)}</code> — {eventTime(ev)}
                    </li>
                  ))}
                </ol>
              )}

              <h3 style={{ marginTop: 16 }}>Per-target results</h3>
              {jobDetail.targets.length === 0 ? (
                <p className="form-note">No per-target results recorded for this job yet.</p>
              ) : (
                <DataTable
                  columns={[
                    {
                      key: "ciId",
                      header: "CI",
                      render: (t) => <code>{t.ciId}</code>,
                    },
                    { key: "status", header: "Status", render: (t) => (t.status === "rejected" ? "Rejected" : t.status) },
                    {
                      key: "failure",
                      header: "Failure",
                      render: (t) =>
                        t.failureKind
                          ? `${failureKindLabel(t.failureKind)}${t.failureCode ? ` (${t.failureCode})` : ""}${t.status === "rejected" && t.details?.checkId ? ` · ${t.details.checkId}` : ""}`
                          : "—",
                    },
                    {
                      key: "evidence",
                      header: "Evidence",
                      render: (t) =>
                        t.evidenceRefs.length === 0
                          ? "—"
                          : t.evidenceRefs.map((ref) => (
                              <span key={ref} style={{ marginRight: 8 }}>
                                <button
                                  type="button"
                                  className="link-button"
                                  onClick={() => void openEvidence(ref)}
                                >
                                  <code>{ref}</code>
                                </button>
                              </span>
                            )),
                    },
                    {
                      key: "timing",
                      header: "Timing",
                      render: (t) =>
                        t.timing?.durationMs !== undefined && t.timing?.durationMs !== null
                          ? `${t.timing.durationMs} ms`
                          : t.timing?.completedAt
                            ? formatDateTime(t.timing.completedAt)
                            : "—",
                    },
                    { key: "summary", header: "Summary", render: (t) => t.summary ?? "—" },
                  ]}
                  rows={jobDetail.targets}
                  rowKey={(t) => t.ciId}
                  searchPlaceholder="Search targets"
                  searchText={(t) => `${t.ciId} ${t.status} ${t.failureKind ?? ""} ${t.summary ?? ""}`}
                  emptyTitle="No targets"
                  emptyDescription="This job recorded no per-target results."
                />
              )}
              <p className="form-note" style={{ marginTop: 8 }}>
                A job that fails on one target does not automatically fail
                the others: per-target results are independent (Relay
                Design §9). Whether the workflow halts the remaining
                targets is a workflow decision, not a Relay default.
              </p>
            </>
          ) : null}
        </Dialog>
      ) : null}

      {showCancel && selectedJob ? (
        <Dialog
          title={`Cancel job — ${selectedJob.jobId}`}
          onClose={() => {
            setShowCancel(false);
            setCancelReason("");
          }}
          actions={
            <>
              <Button
                variant="ghost"
                disabled={cancelBusy}
                onClick={() => {
                  setShowCancel(false);
                  setCancelReason("");
                }}
              >
                Back
              </Button>
              <Button variant="danger" disabled={cancelBusy || !cancelReason.trim()} onClick={() => void cancelJob()}>
                {cancelBusy ? "Cancelling…" : "Cancel job"}
              </Button>
            </>
          }
        >
          <p className="form-note">
            Cancelling sends a cancel to the worker, which aborts
            cleanly and reports what it had done as evidence. A cancel
            that arrives after the result was sent is a no-op — the
            result stands and the cancel is audited as a late cancel.
          </p>
          <TextField
            id="relay-cancel-reason"
            label="Reason"
            hint="Recorded with the cancellation."
            value={cancelReason}
            onChange={(e) => setCancelReason(e.target.value)}
            autoComplete="off"
            required
          />
        </Dialog>
      ) : null}

      {showTrust ? (
        <Dialog
          title="Trust host key"
          onClose={() => setShowTrust(false)}
          actions={
            <>
              <Button variant="ghost" onClick={() => setShowTrust(false)} disabled={trustBusy}>
                Cancel
              </Button>
              <Button
                disabled={trustBusy || !trustHost.trim() || !trustFingerprint.trim()}
                onClick={() => setConfirmTrust(true)}
              >
                Review &amp; trust
              </Button>
            </>
          }
        >
          <p className="form-note">
            Trusting a host key pins this fingerprint for the host. The
            worker never auto-accepts a host key: a mismatch fails the
            job with <code>connectivity / HOST_KEY_MISMATCH</code>.
            Get the fingerprint out of band (from the device or its
            known-hosts record) and compare it before trusting.
          </p>
          <TextField
            id="relay-trust-host"
            label="Host"
            hint="Hostname or IP the key belongs to."
            value={trustHost}
            onChange={(e) => setTrustHost(e.target.value)}
            autoComplete="off"
            required
          />
          <TextField
            id="relay-trust-fingerprint"
            label="Fingerprint"
            hint="Full fingerprint exactly as the device reports it."
            value={trustFingerprint}
            onChange={(e) => setTrustFingerprint(e.target.value)}
            autoComplete="off"
            required
          />
          <Select
            id="relay-trust-algorithm"
            label="Algorithm"
            hint="Must equal the presented key type (ssh-keygen -l shows it, e.g. ECDSA). A wrong algorithm never matches."
            value={trustAlgorithm}
            options={["ecdsa-sha2-nistp256", "ssh-ed25519", "ssh-rsa", "ecdsa-sha2-nistp384", "ecdsa-sha2-nistp521"]}
            onChange={(e) => setTrustAlgorithm(e.target.value)}
          />
          <TextField
            id="relay-trust-endpoint"
            label="Endpoint ref (optional)"
            hint="Endpoint record this key is bound to, if any."
            value={trustEndpointId}
            onChange={(e) => setTrustEndpointId(e.target.value)}
            autoComplete="off"
          />
        </Dialog>
      ) : null}

      <ConfirmDialog
        open={confirmTrust}
        title="Trust this host key?"
        description={
          <>
            <p>
              Host: <code>{trustHost.trim()}</code>
            </p>
            <p>
              Fingerprint: <code>{trustFingerprint.trim()}</code>
            </p>
            <p>
              Trusting pins this fingerprint for the host. If the
              device later presents a different key, jobs fail with a
              host-key mismatch instead of connecting. Type the
              fingerprint exactly to confirm you compared it.
            </p>
          </>
        }
        confirmLabel="Trust host key"
        requireTypedText={trustFingerprint.trim()}
        typedTextLabel="Type the fingerprint exactly to confirm"
        loading={trustBusy}
        onConfirm={() => void trustHostKey()}
        onCancel={() => setConfirmTrust(false)}
      />
      <ConfirmDialog
        open={revokeKey !== null}
        title="Revoke this host key?"
        description={<p>Host: <code>{revokeKey?.host}</code><br />Fingerprint: <code>{revokeKey?.fingerprint}</code><br />Revoked keys stop matching immediately; SSH jobs then fail closed until another trusted key matches.</p>}
        confirmLabel="Revoke host key"
        loading={revokeBusy}
        onConfirm={() => void revokeHostKey()}
        onCancel={() => setRevokeKey(null)}
      />

      {evidenceView ? (
        <Dialog
          title={`Evidence — ${evidenceView.id}`}
          size="large"
          onClose={() => {
            setEvidenceView(null);
            setEvidenceText(null);
            setEvidenceTruncated(false);
            setEvidenceViewError(null);
          }}
          actions={
            <Button
              variant="ghost"
              onClick={() => {
                setEvidenceView(null);
                setEvidenceText(null);
                setEvidenceTruncated(false);
                setEvidenceViewError(null);
              }}
            >
              Close
            </Button>
          }
        >
          <dl className="kv-list">
            <dt>SHA-256</dt>
            <dd>
              <code>{evidenceView.sha256 || "—"}</code>
            </dd>
            <dt>Kind</dt>
            <dd>{evidenceView.kind || "—"}</dd>
            <dt>Record</dt>
            <dd>
              <code>{evidenceView.recordType}</code> / <code>{evidenceView.recordId}</code>
            </dd>
            <dt>Size</dt>
            <dd>{formatBytes(evidenceView.sizeBytes)}</dd>
          </dl>
          {evidenceLoading ? (
            <LoadingState label="Loading evidence content…" />
          ) : evidenceViewError ? (
            <ErrorState
              title="Could not load evidence content"
              description={evidenceViewError}
              onRetry={() => void openEvidence(evidenceView.id)}
            />
          ) : evidenceView.redacted ? (
            <p className="form-note">
              <Badge tone="warning">Redacted</Badge> This artifact was
              redacted at store time. Its content is withheld — it is
              shown as redacted and never rendered, so no secret
              material is displayed here.
            </p>
          ) : evidenceText !== null ? (
            <>
              <pre
                style={{
                  whiteSpace: "pre-wrap",
                  wordBreak: "break-word",
                  maxHeight: 400,
                  overflow: "auto",
                  background: "var(--sheet-2)",
                  padding: 12,
                  borderRadius: 6,
                }}
              >
                {evidenceText}
              </pre>
              {evidenceTruncated ? (
                <p className="form-note">
                  Showing the first {EVIDENCE_MAX_CHUNKS * EVIDENCE_CHUNK_SIZE} bytes worth of
                  chunks — the artifact is larger than the viewer's
                  chunk bound, so the tail is not shown.
                </p>
              ) : null}
            </>
          ) : (
            <p className="form-note">No content available for this artifact.</p>
          )}
        </Dialog>
      ) : null}
    </>
    </ObservabilityWorkspace>
  );
}
