import { useCallback, useEffect, useState } from "react";
import { Badge, Button, Card, PageHeader, Select, TextField } from "../components/primitives";
import { EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { getApi, hasPermission } from "../lib/api";
import { useToast } from "../lib/toast";

/**
 * #83 T2 changeset spine: draft -> plan (immutable manifest +
 * frozen SoT snapshot + baseline) -> submit -> approve (different
 * human, spine:approve) -> run serial waves with per-device
 * leases/fencing and a write-ahead journal. T2 driver is noop
 * (touches no device); unknown outcomes stay unknown until a
 * human reconcile verdict. Engine enforces spine:* permissions.
 */
type Row = Record<string, any>;
const api = () => getApi() as any;
const call = (name: string, req?: any) => api()[name](req ?? {});

function tone(status: string): any {
  if (status === "completed" || status === "approved" || status === "succeeded") return "success";
  if (status === "unknown" || status === "stale" || status === "pending_approval") return "warning";
  if (status === "failed" || status === "rejected") return "danger";
  return "muted";
}

export function SpinePage() {
  const toast = useToast();
  const canWrite = hasPermission("spine:write");
  const canApprove = hasPermission("spine:approve");
  const [rows, setRows] = useState<Row[]>([]);
  const [devices, setDevices] = useState<Row[]>([]);
  const [leases, setLeases] = useState<Row[]>([]);
  const [selected, setSelected] = useState<Row | null>(null);
  const [runs, setRuns] = useState<Row[]>([]);
  const [journal, setJournal] = useState<Row[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [title, setTitle] = useState("");
  const [deviceId, setDeviceId] = useState("");
  const [wave, setWave] = useState("1");
  const [simulate, setSimulate] = useState("ok");
  const [maxFail, setMaxFail] = useState("0");
  const [pipelines, setPipelines] = useState<Row[]>([]);
  const [pipeName, setPipeName] = useState("");
  const [pipeRepo, setPipeRepo] = useState("");
  const [pipePath, setPipePath] = useState("intent.json");
  const [pipeRef, setPipeRef] = useState("main");
  // #96 GUI intent editor (add-user-vlan)
  const [tags, setTags] = useState<Row[]>([]);
  const [endpoints, setEndpoints] = useState<Row[]>([]);
  const [cis, setCis] = useState<Row[]>([]);
  const [inRepo, setInRepo] = useState("live-test");
  const [inRef, setInRef] = useState("main");
  const [inPath, setInPath] = useState("intent.json");
  const [inTitle, setInTitle] = useState("Add user VLAN on switch01");
  const [inDevice, setInDevice] = useState("switch01");
  const [inTag, setInTag] = useState("ull");
  const [inRangeMin, setInRangeMin] = useState("10");
  const [inRangeMax, setInRangeMax] = useState("20");
  const localInput = (d: Date) => new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
  const [inStart, setInStart] = useState(() => localInput(new Date()));
  const [inEnd, setInEnd] = useState(() => localInput(new Date(Date.now() + 45 * 60000)));
  const [inCi, setInCi] = useState("");
  const [inEndpoint, setInEndpoint] = useState("");
  const [inRc, setInRc] = useState(true);
  const [inRcPath, setInRcPath] = useState("devices/{device}/running-config.txt");
  const [intentResult, setIntentResult] = useState<Row | null>(null);
  const intentObj = {
    schemaVersion: 1, title: inTitle.trim(), kind: "add-user-vlan",
    device: inDevice.trim(), tag: inTag.trim(),
    vlanRange: [Number(inRangeMin), Number(inRangeMax)],
    scheduledStart: inStart ? new Date(inStart).toISOString() : "",
    scheduledEnd: inEnd ? new Date(inEnd).toISOString() : "",
    ...(inCi.trim() ? { ciId: inCi.trim() } : {}),
    ...(inEndpoint.trim() ? { endpointId: inEndpoint.trim() } : {}),
    runningConfig: { enabled: inRc, path: inRcPath.trim() },
  };
  const intentErrors: string[] = [];
  if (!inTitle.trim()) intentErrors.push("title required");
  if (!inDevice.trim()) intentErrors.push("device required");
  if (!inTag.trim()) intentErrors.push("tag required");
  if (!(Number(inRangeMin) >= 10 && Number(inRangeMax) <= 20 && Number(inRangeMin) <= Number(inRangeMax)))
    intentErrors.push("vlanRange must be within 10-20");
  if (!inStart || !inEnd || new Date(inEnd) <= new Date(inStart))
    intentErrors.push("scheduled end must be after start");
  if (!inRc) intentErrors.push("runningConfig must stay enabled for add-user-vlan");
  if (!inRcPath.includes("{device}")) intentErrors.push("runningConfig path must contain {device}");
  if (!inRepo.trim() || !inPath.trim().endsWith(".json")) intentErrors.push("repo + .json intent path required");

  const load = useCallback(async () => {
    setLoading(true); setError("");
    const [cs, dev, ls, gp] = await Promise.all([
      call("spineChangesetList", { limit: 100 }),
      call("sotDeviceList", { limit: 200 }),
      call("spineLeaseList"),
      call("gitopsPipelineList", { limit: 100 }),
    ]);
    setPipelines(gp.ok ? gp.data.items : []);
    void Promise.all([call("sotTagList"), api().listRelayEndpoints({}), api().listCis({})])
      .then(([tg, ep, ci]: any[]) => {
        if (tg.ok) setTags(tg.data.items ?? tg.data ?? []);
        if (ep.ok) setEndpoints(ep.data ?? []);
        if (ci.ok) setCis(ci.data ?? []);
      }).catch(() => undefined);
    if (!cs.ok) setError("Could not load changesets (spine:read required).");
    else setRows(cs.data.items);
    setDevices(dev.ok ? dev.data.items : []);
    setLeases(ls.ok ? ls.data.items : []);
    setLoading(false);
  }, []);
  useEffect(() => { void load(); }, [load]);

  const open = async (id: string) => {
    const [cs, rn, jr] = await Promise.all([
      call("spineChangesetGet", { id }),
      call("spineRunList", { changesetId: id, limit: 20 }),
      call("spineJournalList", { changesetId: id, limit: 200 }),
    ]);
    if (!cs.ok) { toast.error("Could not load changeset"); return; }
    setSelected(cs.data);
    setRuns(rn.ok ? rn.data.items : []);
    setJournal(jr.ok ? jr.data.items : []);
  };

  const act = async (name: string, req: Row, okMsg: string) => {
    if (busy) return;
    setBusy(true);
    const res = await call(name, req);
    setBusy(false);
    if (!res.ok) { toast.error(res.error.message || "Engine refused"); await load(); if (selected) await open(selected.id); return; }
    toast.success(okMsg);
    await load();
    const id = res.data.changesetId ?? res.data.id ?? selected?.id;
    if (id) await open(id);
  };

  const create = async () => {
    if (!title.trim() || !deviceId) { toast.error("Title and device required"); return; }
    await act("spineChangesetCreate", {
      title: title.trim(), driver: "noop",
      maxFailPercent: Number(maxFail) || 0,
      targets: [{ deviceId, wave: Number(wave) || 1, payload: { simulate } }],
      idempotencyKey: `gui-${Date.now()}`,
    }, "Changeset draft created");
    setTitle("");
  };

  const gitopsAct = async (name: string, req: Row, okMsg: string) => {
    if (busy) return;
    setBusy(true);
    const res = await call(name, req);
    setBusy(false);
    if (!res.ok) { toast.error(res.error.message || "Engine refused"); await load(); return; }
    toast.success(okMsg);
    await load();
    if (res.data?.changesetId) await open(res.data.changesetId);
  };

  const reconcile = async (run: Row, target: Row, verdict: string) => {
    await act("spineRunReconcile",
      { runId: run.id, verdicts: { [target.targetId]: verdict } },
      `Target reconciled: ${verdict}`);
  };

  return (
    <div>
      <PageHeader title="Changesets"
        description="Governed change spine: immutable manifest, approval by a different human, serial waves, device leases with fencing, write-ahead journal. Drivers: noop (proof) and config-push (T5, lab-simulated transport only — no real device is touched). Unknown stays unknown until reconciled." />
      {error ? <ErrorState title="Could not load" description={error} /> : loading ? <LoadingState /> : (
        <div style={{ display: "grid", gridTemplateColumns: "1fr 380px", gap: 16, alignItems: "start" }}>
          <div>
            <Card>
              <h2>Changesets ({rows.length})</h2>
              {rows.length === 0
                ? <EmptyState title="No changesets yet" description="Create a draft against a SoT device, plan it, submit, and have another approver approve before running." />
                : <table className="data-table"><thead><tr><th>Title</th><th>Status</th><th>Driver</th><th>Manifest</th><th>By</th></tr></thead>
                  <tbody>{rows.map((r) => (
                    <tr key={r.id} onClick={() => void open(r.id)} style={{ cursor: "pointer" }}>
                      <td>{r.title}</td>
                      <td><Badge tone={tone(r.status)}>{r.status}</Badge></td>
                      <td>{r.driver}</td>
                      <td>{r.manifestHash ? <code>{r.manifestHash.slice(0, 12)}…</code> : "—"}</td>
                      <td>{r.createdBy}</td>
                    </tr>))}</tbody></table>}
            </Card>
            {selected ? (
              <Card>
                <h2>{selected.title} <Badge tone={tone(selected.status)}>{selected.status}</Badge></h2>
                <p>Manifest: {selected.manifestHash ? <code>{selected.manifestHash}</code> : "not planned"}
                  <br />Baseline: {selected.baselineHash ? <code>{selected.baselineHash.slice(0, 16)}…</code> : "—"}
                  {" "}· Snapshot: {selected.snapshotId ? <code>{selected.snapshotId.slice(0, 8)}…</code> : "—"}
                  {" "}· Max fail: {selected.maxFailPercent}%
                  {selected.approvedBy ? <><br />Approved by {selected.approvedBy} (bound to manifest)</> : null}
                  {selected.status === "stale" ? <><br /><strong>Stale:</strong> SoT changed since plan — replan and re-approve.</> : null}
                  {selected.status === "unknown" ? <><br /><strong>Unknown outcome:</strong> lease retained; reconcile below, never blind retry.</> : null}
                </p>
                <table className="data-table"><thead><tr><th>Device</th><th>Wave</th><th>Status</th><th>Payload hash</th></tr></thead>
                  <tbody>{(selected.targets ?? []).map((t: Row) => (
                    <tr key={t.id}><td>{t.deviceName}</td><td>{t.wave}</td>
                      <td><Badge tone={tone(t.status)}>{t.status}</Badge></td>
                      <td><code>{t.payloadHash.slice(0, 12)}…</code></td></tr>))}</tbody></table>
                <div style={{ display: "flex", gap: 8, flexWrap: "wrap", marginTop: 12 }}>
                  {canWrite && ["draft", "stale", "rejected"].includes(selected.status)
                    ? <Button variant="primary" loading={busy} onClick={() => act("spineChangesetPlan", { id: selected.id, expectedVersion: selected.version }, "Planned: manifest frozen")}>Plan</Button> : null}
                  {canWrite && selected.status === "planned"
                    ? <Button variant="primary" loading={busy} onClick={() => act("spineChangesetSubmit", { id: selected.id }, "Submitted for approval")}>Submit</Button> : null}
                  {canApprove && selected.status === "pending_approval"
                    ? <><Button variant="primary" loading={busy} onClick={() => act("spineChangesetApprove", { id: selected.id, manifestHash: selected.manifestHash }, "Approved")}>Approve</Button>
                      <Button variant="danger" loading={busy} onClick={() => act("spineChangesetReject", { id: selected.id, reason: "rejected in GUI" }, "Rejected")}>Reject</Button></> : null}
                  {canWrite && selected.status === "approved"
                    ? <Button variant="primary" loading={busy} onClick={() => act("spineRunStart", { changesetId: selected.id, idempotencyKey: `gui-run-${selected.id}-${selected.version}` }, "Run finished")}>Run (noop)</Button> : null}
                  {canWrite && ["draft", "planned", "pending_approval", "approved", "stale"].includes(selected.status)
                    ? <Button loading={busy} onClick={() => act("spineChangesetCancel", { id: selected.id }, "Cancelled")}>Cancel</Button> : null}
                </div>
                {runs.map((run) => (
                  <div key={run.id}>
                    <h3>Run <Badge tone={tone(run.status)}>{run.status}</Badge>{" "}
                      <small>{run.startedAt} by {run.startedBy}</small></h3>
                    <table className="data-table"><thead><tr><th>Wave</th><th>Status</th><th>Fence</th><th>Message</th><th /></tr></thead>
                      <tbody>{(run.targets ?? []).map((t: Row) => (
                        <tr key={t.id}><td>{t.wave}</td>
                          <td><Badge tone={tone(t.status)}>{t.status}</Badge></td>
                          <td>{t.fencingToken ?? "—"}</td><td>{t.message ?? ""}</td>
                          <td>{canWrite && t.status === "unknown" ? <>
                            <Button onClick={() => reconcile(run, t, "succeeded")}>Mark succeeded</Button>{" "}
                            <Button onClick={() => reconcile(run, t, "failed")}>Mark failed</Button>
                          </> : null}</td></tr>))}</tbody></table>
                  </div>
                ))}
                <h3>Journal ({journal.length})</h3>
                <table className="data-table"><thead><tr><th>Phase</th><th>State</th><th>Hash</th><th>Actor</th></tr></thead>
                  <tbody>{journal.map((j) => (
                    <tr key={j.id}><td>{j.phase}</td><td>{j.state}</td>
                      <td><code>{j.hash.slice(0, 12)}…</code></td><td>{j.actor}</td></tr>))}</tbody></table>
              </Card>
            ) : null}
          </div>
          <div>
            {canWrite ? (
              <Card>
                <h2>New changeset (noop)</h2>
                <TextField id="spine-title" label="Title" required value={title}
                  onChange={(e: any) => setTitle(e.target.value)} />
                <Select id="spine-device" label="SoT device" value={deviceId}
                  onChange={(e: any) => setDeviceId(e.target.value)}>
                  <option value="">—</option>
                  {devices.map((d) => <option key={d.id} value={d.id}>{d.name} ({d.status})</option>)}
                </Select>
                <TextField id="spine-wave" label="Wave" type="number" value={wave}
                  onChange={(e: any) => setWave(e.target.value)} />
                <TextField id="spine-maxfail" label="Max fail %" type="number" value={maxFail}
                  onChange={(e: any) => setMaxFail(e.target.value)} />
                <Select id="spine-sim" label="Noop simulate" value={simulate}
                  onChange={(e: any) => setSimulate(e.target.value)}>
                  <option value="ok">ok</option><option value="fail">fail</option>
                  <option value="unknown">unknown</option>
                </Select>
                <div style={{ marginTop: 12 }}>
                  <Button variant="primary" loading={busy} onClick={create}>Create draft</Button>
                </div>
                <p><small>Approval needs a different user with spine:approve. Ansible / AWX drivers arrive in later #83 slices; config-push proposals come from Config → Drift.</small></p>
              </Card>
            ) : <Card><p>Read-only: spine:write is required to create changesets.</p></Card>}
            <Card>
              <h2>GitOps pipelines — local (#82)</h2>
              <p><small>Intent JSON in the built-in Git repo → spine changeset + local ITSM change → both approvals → execute → verify. Local drivers only (noop/config-push/ansible-local/relay-apply real device via Relay typed ops); AWX/ServiceNow/NetBox/Gitea not required. relay-apply keeps pre/post running config in Git (devices/&lt;device&gt;/running-config.txt).</small></p>
              {pipelines.length === 0
                ? <p>No pipelines yet.</p>
                : <table className="data-table"><thead><tr><th>Name</th><th>Status</th><th>Commit</th><th /></tr></thead>
                  <tbody>{pipelines.map((pl) => (
                    <tr key={pl.id}>
                      <td>{pl.name}<br /><small>{pl.repo}:{pl.path}@{pl.ref}</small>
                        {pl.lastError ? <><br /><small>{pl.lastError}</small></> : null}</td>
                      <td><Badge tone={tone(pl.effectiveStatus ?? pl.status)}>{pl.effectiveStatus ?? pl.status}</Badge>
                        {pl.itsmChange ? <><br /><small>{pl.itsmChange.number} · {pl.itsmChange.lifecycleState} · {pl.itsmChange.approvalState}</small></> : null}
                        {pl.policy ? <><br /><small>policy {pl.policy.mode} {pl.policy.allow ? "allow" : "DENY"} ({pl.policy.policyVersion})</small></> : null}
                        {pl.scenario?.kind === "add-user-vlan" ? <><br /><small>VLAN {pl.scenario.vlanId} {pl.scenario.prefix} · reservation {pl.scenario.reservation?.status} · {pl.scenario.state}{pl.scenario.checks ? ` · pre ${pl.scenario.checks.pre?.passed ? "pass" : "fail"} post ${pl.scenario.checks.post ? (pl.scenario.checks.post.passed ? "pass" : "fail") : "pending"}` : ""}{pl.scenario.baseline?.commit ? ` · baseline ${pl.scenario.baseline.commit.slice(0,8)}…` : ""}{pl.pr ? ` · PR #${pl.pr.number} ${pl.pr.state} ${pl.pr.sourceBranch}` : ""}</small></> : null}</td>
                      <td>{pl.commit ? <code>{pl.commit.slice(0, 8)}…</code> : "—"}
                        {pl.runningConfig?.enabled ? <><br /><small>running-config: pre {pl.runningConfig.pre?.state ?? "pending"}{pl.runningConfig.pre?.commit ? ` ${pl.runningConfig.pre.commit.slice(0, 8)}…` : ""} · post {pl.runningConfig.post?.state ?? "pending"}{pl.runningConfig.post?.commit ? ` ${pl.runningConfig.post.commit.slice(0, 8)}…` : ""}<br />{pl.runningConfig.path}</small></> : null}</td>
                      <td>{canWrite ? <>
                        <Button loading={busy} onClick={() => gitopsAct("gitopsReconcile", { id: pl.id }, "Reconciled: awaiting approval")}>Reconcile</Button>{" "}
                        <Button loading={busy} onClick={() => gitopsAct("gitopsExecute", { id: pl.id }, "Executed")}>Execute</Button>{" "}
                        {pl.scenario?.kind === "add-user-vlan" ? <Button loading={busy} onClick={() => gitopsAct("gitopsFinalize", { id: pl.id }, "Ticket verified + closed")}>Finalize</Button> : null}{" "}
                        {pl.pr?.state === "open" ? <Button loading={busy} onClick={() => gitopsAct("gitopsPrClose", { number: pl.pr.number, reason: "Closed from GUI without merging" }, `PR #${pl.pr.number} closed`)}>Close PR</Button> : null}
                      </> : null}</td>
                    </tr>))}</tbody></table>}
              {canWrite ? <>
                <TextField id="gitops-name" label="Pipeline name" required value={pipeName}
                  onChange={(e: any) => setPipeName(e.target.value)} />
                <TextField id="gitops-repo" label="Built-in Git repo (slug)" required value={pipeRepo}
                  onChange={(e: any) => setPipeRepo(e.target.value)} />
                <TextField id="gitops-path" label="Intent path" required value={pipePath}
                  onChange={(e: any) => setPipePath(e.target.value)} />
                <TextField id="gitops-ref" label="Ref" value={pipeRef}
                  onChange={(e: any) => setPipeRef(e.target.value)} />
                <div style={{ marginTop: 12 }}>
                  <Button variant="primary" loading={busy} onClick={() => {
                    if (!pipeName.trim() || !pipeRepo.trim() || !pipePath.trim()) { toast.error("Name, repo and path required"); return; }
                    void gitopsAct("gitopsPipelineCreate",
                      { name: pipeName.trim(), repo: pipeRepo.trim(), path: pipePath.trim(), ref: pipeRef.trim() || "main" },
                      "Pipeline created");
                    setPipeName("");
                  }}>Create pipeline</Button>
                </div>
              </> : null}
            </Card>

            {canWrite ? (
              <Card>
                <h2>Write intent — add user VLAN (#96)</h2>
                <p><small>Form → preview JSON → server validate → commit to built-in Git. No terminal needed. Then Reconcile the pipeline. Protected main still needs git:admin; approvals/execute gates unchanged.</small></p>
                <TextField id="intent-repo" label="Built-in Git repo (slug)" required value={inRepo} onChange={(e: any) => setInRepo(e.target.value)} />
                <TextField id="intent-ref" label="Ref / branch" value={inRef} onChange={(e: any) => setInRef(e.target.value)} />
                <TextField id="intent-path" label="Intent path" required value={inPath} onChange={(e: any) => setInPath(e.target.value)} />
                <TextField id="intent-title" label="Title" required value={inTitle} onChange={(e: any) => setInTitle(e.target.value)} />
                <Select id="intent-device" label="Device (local SoT)" value={inDevice} onChange={(e: any) => setInDevice(e.target.value)}>
                  <option value="">—</option>
                  {devices.map((d) => <option key={d.id} value={d.name}>{d.name} ({d.status})</option>)}
                  {inDevice && !devices.some((d) => d.name === inDevice) ? <option value={inDevice}>{inDevice}</option> : null}
                </Select>
                <Select id="intent-tag" label="Tag (allocation policy)" value={inTag} onChange={(e: any) => setInTag(e.target.value)}>
                  <option value="">—</option>
                  {tags.map((tg) => <option key={tg.id ?? tg.slug} value={tg.slug ?? tg.name}>{tg.slug ?? tg.name}</option>)}
                  {inTag && !tags.some((tg) => (tg.slug ?? tg.name) === inTag) ? <option value={inTag}>{inTag}</option> : null}
                </Select>
                <TextField id="intent-range-min" label="VLAN range start (10-20)" type="number" value={inRangeMin} onChange={(e: any) => setInRangeMin(e.target.value)} />
                <TextField id="intent-range-max" label="VLAN range end (10-20)" type="number" value={inRangeMax} onChange={(e: any) => setInRangeMax(e.target.value)} />
                <TextField id="intent-start" label="Scheduled start" type="datetime-local" value={inStart} onChange={(e: any) => setInStart(e.target.value)} />
                <TextField id="intent-end" label="Scheduled end" type="datetime-local" value={inEnd} onChange={(e: any) => setInEnd(e.target.value)} />
                <Select id="intent-ci" label="CI (Relay target)" value={inCi} onChange={(e: any) => setInCi(e.target.value)}>
                  <option value="">— select CI —</option>
                  {cis.map((c) => <option key={c.id} value={c.id}>{c.name} ({String(c.id).slice(0, 8)}…)</option>)}
                </Select>
                <Select id="intent-endpoint" label="Relay endpoint" value={inEndpoint} onChange={(e: any) => setInEndpoint(e.target.value)}>
                  <option value="">— select endpoint —</option>
                  {endpoints.map((ep) => <option key={ep.id} value={ep.id}>{ep.name ?? ep.host ?? ep.id} ({String(ep.id).slice(0, 12)}…)</option>)}
                </Select>
                <label style={{ display: "block", margin: "8px 0" }}>
                  <input type="checkbox" checked={inRc} onChange={(e: any) => setInRc(e.target.checked)} />{" "}
                  Keep running config in Git (required for add-user-vlan)
                </label>
                <TextField id="intent-rc-path" label="Running-config path" value={inRcPath} onChange={(e: any) => setInRcPath(e.target.value)} />
                {intentErrors.length ? <p><small>Fix: {intentErrors.join("; ")}</small></p> : null}
                <pre style={{ overflowX: "auto", fontSize: 12 }}>{JSON.stringify(intentObj, null, 2)}</pre>
                <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                  <Button loading={busy} onClick={async () => {
                    if (intentErrors.length) { toast.error(intentErrors[0]); return; }
                    const res = await call("gitopsIntentValidate", { intent: intentObj });
                    if (!res.ok) toast.error(res.error.message || "Server validation refused");
                    else { setIntentResult(res.data); toast.success(`Valid: VLAN ${res.data.vlanId} ${res.data.prefix}`); }
                  }}>Validate</Button>
                  <Button variant="primary" loading={busy} onClick={async () => {
                    if (intentErrors.length) { toast.error(intentErrors[0]); return; }
                    setBusy(true);
                    const res = await call("gitopsIntentCommit",
                      { repo: inRepo.trim(), ref: inRef.trim() || "main", path: inPath.trim(), intent: intentObj });
                    setBusy(false);
                    if (!res.ok) { toast.error(res.error.message || "Commit refused"); return; }
                    setIntentResult(res.data);
                    toast.success(`Intent committed ${String(res.data.commit).slice(0, 8)}…`);
                    await load();
                  }}>Commit intent to Git</Button>
                  {intentResult?.commit ? pipelines
                    .filter((pl) => pl.repo === inRepo.trim() && pl.path === inPath.trim())
                    .map((pl) => (
                      <Button key={pl.id} loading={busy}
                        onClick={() => gitopsAct("gitopsReconcile", { id: pl.id }, "Reconciled: awaiting approval")}>
                        Reconcile {pl.name}
                      </Button>)) : null}
                </div>
                {intentResult ? <p><small>
                  {intentResult.commit ? <>Committed <code>{intentResult.commit}</code> to {intentResult.repo}:{intentResult.path}@{intentResult.branch} by {intentResult.actor}. </> : null}
                  VLAN {intentResult.vlanId} · {intentResult.prefix} · gateway {intentResult.gateway}
                </small></p> : null}
              </Card>
            ) : null}
            <Card>
              <h2>Device leases ({leases.length})</h2>
              {leases.length === 0 ? <p>No active leases.</p>
                : <table className="data-table"><thead><tr><th>Device</th><th>Holder</th><th>Fence</th><th>Expires</th></tr></thead>
                  <tbody>{leases.map((l) => (
                    <tr key={l.deviceId}><td><code>{l.deviceId.slice(0, 8)}…</code></td>
                      <td>{l.holder}</td><td>{l.fencingToken}</td>
                      <td>{l.expired ? "expired" : l.expiresAt}</td></tr>))}</tbody></table>}
            </Card>
          </div>
        </div>
      )}
    </div>
  );
}
