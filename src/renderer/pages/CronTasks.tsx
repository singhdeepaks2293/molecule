import { useCallback, useEffect, useState } from "react";
import { Badge, Button, Card, PageHeader, Select, TextField } from "../components/primitives";
import { ConfirmDialog, EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { getApi, hasPermission } from "../lib/api";
import { useToast } from "../lib/toast";

/**
 * #102 Cron Tasks: schedule adapter sync automatically.
 * "Sync now" on the Adapters page stays manual; here a user adds
 * a cron task (standard 5-field cron, UTC) and the engine runs
 * the same sync at each scheduled time. Only sync-supported
 * adapters (NetBox, netsot, itsm-bridge) can be scheduled.
 * Creating/editing/deleting/running needs adapter:admin; the
 * engine enforces it, this page only presents.
 * #103: a per-adapter webhook (Adapters page) pulls sync as
 * soon as data changes; cron here is the fallback if a webhook
 * ping is missed — keep both.
 */
type Row = Record<string, any>;
const api = () => getApi() as any;
const call = (name: string, req?: any) => api()[name](req ?? {});
const items = (res: any): Row[] => (res?.ok ? (res.data?.items ?? []) : []);
const show = (v: any) => (v === null || v === undefined || v === "" ? "—" : String(v));

const PRESETS = [
  { label: "Every 5 minutes", expr: "*/5 * * * *" },
  { label: "Every 15 minutes", expr: "*/15 * * * *" },
  { label: "Every 30 minutes", expr: "*/30 * * * *" },
  { label: "Every hour", expr: "0 * * * *" },
  { label: "Every day at 02:30 UTC", expr: "30 2 * * *" },
];

function statusTone(status: string): any {
  if (status === "completed") return "ok";
  if (status === "failed") return "danger";
  if (status === "running") return "warning";
  return "muted"; // never is not success
}

export function CronTasksPage() {
  const toast = useToast();
  const canAdmin = hasPermission("adapter:admin");
  const [crons, setCrons] = useState<Row[]>([]);
  const [adapters, setAdapters] = useState<Row[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  // Add/edit form
  const [editingId, setEditingId] = useState<string | null>(null);
  const [adapterId, setAdapterId] = useState("");
  const [name, setName] = useState("");
  const [cronExpr, setCronExpr] = useState("*/15 * * * *");
  const [enabled, setEnabled] = useState(true);
  const [pendingDelete, setPendingDelete] = useState<Row | null>(null);

  const load = useCallback(async () => {
    setLoading(true); setError("");
    const [list, ads] = await Promise.all([
      call("adapterCronList", { limit: 200 }),
      call("adapterList", { limit: 200 }),
    ]);
    if (!list.ok) setError("Could not load cron tasks (adapter:read required).");
    else setCrons(items(list));
    if (ads.ok) {
      const syncable = items(ads).filter(
        (a) => ["netbox", "netsot", "itsm"].includes(a.type));
      setAdapters(syncable);
      setAdapterId((cur) => cur || (syncable[0]?.id ?? ""));
    }
    setLoading(false);
  }, []);
  useEffect(() => { void load(); }, [load]);

  const resetForm = () => {
    setEditingId(null); setName(""); setCronExpr("*/15 * * * *");
    setEnabled(true);
  };

  const act = async (fn: () => Promise<any>, okMsg: string) => {
    setBusy(true);
    try {
      const res = await fn();
      if (!res?.ok) {
        toast.error(res?.error?.message ?? "Action failed");
        return false;
      }
      toast.success(okMsg);
      await load();
      return true;
    } finally { setBusy(false); }
  };

  const save = async () => {
    if (!adapterId) { toast.error("Pick an adapter first"); return; }
    if (!name.trim()) { toast.error("Give the task a name"); return; }
    const body = { adapterId, name: name.trim(), cronExpr: cronExpr.trim(), enabled };
    const ok = editingId
      ? await act(() => call("adapterCronUpdate", { id: editingId, ...body }),
                  "Cron task updated")
      : await act(() => call("adapterCronCreate", body), "Cron task added");
    if (ok) resetForm();
  };

  const edit = (c: Row) => {
    setEditingId(c.id); setAdapterId(c.adapterId); setName(c.name ?? "");
    setCronExpr(c.cronExpr ?? ""); setEnabled(!!c.enabled);
  };

  const toggle = (c: Row) =>
    void act(() => call("adapterCronUpdate", { id: c.id, enabled: !c.enabled }),
             c.enabled ? "Cron task paused" : "Cron task enabled");

  const runNow = async (c: Row) => {
    setBusy(true);
    try {
      const res = await call("adapterCronRunNow", { id: c.id });
      if (!res?.ok) toast.error(res?.error?.message ?? "Run failed");
      else if (res.data?.lastStatus === "completed")
        toast.success(`Sync finished: ${c.name}`);
      else
        toast.error(`Sync failed: ${res.data?.lastError ?? "see task status"}`);
      await load();
    } finally { setBusy(false); }
  };

  return (
    <div>
      <PageHeader title="Cron Tasks"
        description="Schedule adapter sync automatically. Pick an adapter and a time pattern; Molecule runs the same sync as the Sync now button, at that time, again and again. Times are UTC. A webhook (Adapters page → Webhook pull) syncs as soon as data changes; cron is the fallback if a ping is missed — keep both. Sync now still works by hand any time." />
      {error ? <ErrorState title="Could not load" description={error} />
        : loading ? <LoadingState /> : (
        <div style={{ display: "grid", gridTemplateColumns: "1fr 400px", gap: 16, alignItems: "start" }}>
          <Card>
            <h2>Cron tasks ({crons.length})</h2>
            {crons.length === 0
              ? <EmptyState title="No cron tasks yet"
                  description={canAdmin
                    ? "Add one in the form: choose an adapter, give it a name, pick how often it should sync."
                    : "adapter:admin is required to add a cron task."} />
              : <table className="data-table"><thead><tr>
                  <th>Task</th><th>Schedule (UTC)</th><th>Next run</th>
                  <th>Last run</th><th>On</th><th />
                </tr></thead>
                <tbody>{crons.map((c) => (
                  <tr key={c.id}>
                    <td>{c.name}<br />
                      <small>{show(c.adapterName)} · <code>{show(c.adapterSlug)}</code>
                        {" "}({show(c.adapterType)})
                        {c.webhookEnabled
                          ? <><br />webhook on · last ping {show(c.webhookLastReceivedAt)}</>
                          : c.webhookEnabled === false
                            ? <><br />webhook disabled</> : null}
                      </small></td>
                    <td><code>{c.cronExpr}</code></td>
                    <td>{c.enabled ? show(c.nextRunAt) : "paused"}</td>
                    <td>{c.lastRunAt
                        ? <>{c.lastRunAt}{" "}
                            <Badge tone={statusTone(c.lastStatus)}>{c.lastStatus}</Badge>
                            {c.lastError ? <><br /><small>{c.lastError}</small></> : null}</>
                        : <Badge tone="muted">never</Badge>}</td>
                    <td>{canAdmin
                      ? <input type="checkbox" checked={!!c.enabled} disabled={busy}
                          aria-label={`Enable ${c.name}`}
                          onChange={() => toggle(c)} />
                      : (c.enabled ? "yes" : "no")}</td>
                    <td>
                      {canAdmin ? <>
                        <Button loading={busy} onClick={() => void runNow(c)}>Run now</Button>{" "}
                        <Button disabled={busy} onClick={() => edit(c)}>Edit</Button>{" "}
                        <Button disabled={busy} onClick={() => setPendingDelete(c)}>Delete</Button>
                      </> : <small>adapter:admin to change</small>}
                    </td>
                  </tr>))}</tbody></table>}
          </Card>

          <Card>
            <h2>{editingId ? "Edit cron task" : "Add cron task"}</h2>
            {adapters.length === 0
              ? <p>No sync adapter yet. Create a NetBox, netsot or itsm-bridge
                  adapter first (Adapters page), then schedule its sync here.</p>
              : <>
                <Select id="cron-adapter" label="Adapter to sync"
                  value={adapterId} disabled={!canAdmin}
                  onChange={(e: any) => setAdapterId(e.target.value)}
                  options={adapters.map((a) => ({
                    value: a.id,
                    label: `${a.name} (${a.type})${a.enabled ? "" : " — adapter disabled"}`,
                  }))} />
                <TextField id="cron-name" label="Task name"
                  placeholder="e.g. Sync tickets every 15 minutes"
                  value={name} disabled={!canAdmin}
                  onChange={(e: any) => setName(e.target.value)} />
                <div style={{ margin: "8px 0" }}>
                  <small>How often? Pick one, or write your own below:</small><br />
                  {PRESETS.map((p) => (
                    <span key={p.expr}>
                      <Button disabled={!canAdmin || busy}
                        onClick={() => setCronExpr(p.expr)}>{p.label}</Button>{" "}
                    </span>))}
                </div>
                <TextField id="cron-expr" label="Cron expression (UTC)"
                  hint="5 parts: minute hour day-of-month month day-of-week. Example */15 * * * * = every 15 minutes. 30 2 * * * = every day 02:30 UTC."
                  value={cronExpr} disabled={!canAdmin}
                  onChange={(e: any) => setCronExpr(e.target.value)} />
                <label style={{ display: "block", margin: "8px 0" }}>
                  <input type="checkbox" checked={enabled} disabled={!canAdmin}
                    onChange={(e) => setEnabled(e.target.checked)} />{" "}
                  Enabled (run on schedule)
                </label>
                {canAdmin ? <>
                  <Button loading={busy} onClick={() => void save()}>
                    {editingId ? "Save changes" : "Add cron task"}</Button>{" "}
                  {editingId
                    ? <Button disabled={busy} onClick={resetForm}>Cancel edit</Button>
                    : null}
                </> : <p><small>adapter:admin is required to add or change cron tasks.</small></p>}
              </>}
          </Card>
        </div>)}
      <ConfirmDialog
        open={!!pendingDelete}
        title="Delete cron task?"
        description={pendingDelete
          ? `"${pendingDelete.name}" will stop syncing ${pendingDelete.adapterName} on schedule. The adapter and its data stay.`
          : ""}
        confirmLabel="Delete"
        onCancel={() => setPendingDelete(null)}
        onConfirm={() => {
          const c = pendingDelete; setPendingDelete(null);
          if (c) void act(() => call("adapterCronDelete", { id: c.id }),
                          "Cron task deleted");
        }} />
    </div>
  );
}
