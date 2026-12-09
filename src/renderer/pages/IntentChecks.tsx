import { useCallback, useEffect, useState } from "react";
import { Badge, Button, Card, PageHeader, TextField, Textarea } from "../components/primitives";
import { EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { getApi, hasPermission } from "../lib/api";
import { useToast } from "../lib/toast";

const STARTER = JSON.stringify({
  target: { selector: "group", value: "core" },
  observation: { type: "device.status", provider: "inventory", field: "observed.status" },
  assertion: { operator: "equals", expected: "up" },
  freshnessSeconds: 900, severity: "major", phase: "both",
  dependsOn: [], concurrency: { maxParallel: 5, batchSize: 10, failFast: false },
}, null, 2);

/** #82 Intent Checks: author once, run single/group, schedule,
 * Studio gate via check.run. Unknown is shown unknown, never pass. */
export function IntentChecksPage({ phase = "any" }: { phase?: "pre" | "post" | "any" }) {
  const toast = useToast();
  const canAuthor = hasPermission("assurance:author");
  const canRun = hasPermission("assurance:run");
  const [items, setItems] = useState<any[]>([]);
  const [runs, setRuns] = useState<any[]>([]);
  const [trend, setTrend] = useState<any>(null);
  const [schedules, setSchedules] = useState<any[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [slug, setSlug] = useState("");
  const [name, setName] = useState("");
  const [intent, setIntent] = useState("");
  const [spec, setSpec] = useState(() => STARTER.replace('"phase": "both"', `"phase": "${phase === "any" ? "both" : phase}"`));
  const [selected, setSelected] = useState<any>(null);
  const [interval, setIntervalSecs] = useState("900");

  const load = useCallback(async () => {
    setLoading(true);
    const [a, b, c] = await Promise.all([
      (getApi() as any).listAssurance(), (getApi() as any).listAssuranceRuns({ limit: 50 }),
      (getApi() as any).listAssuranceSchedules()]);
    setLoading(false);
    if (!a.ok) { setError("Intent checks unavailable from engine."); return; }
    setError(""); setItems(a.data.items ?? []);
    if (b.ok) { setRuns(b.data.items ?? []); setTrend(b.data.trend ?? null); }
    if (c.ok) setSchedules(c.data.items ?? []);
  }, []);
  useEffect(() => { void load(); }, [load]);

  const act = async (fn: () => Promise<any>, okMsg: string) => {
    const res = await fn();
    if (!res.ok) { toast.error("Engine rejected the request; check values and permissions."); return null; }
    toast.success(okMsg); await load(); return res.data;
  };

  return (
    <div>
      <PageHeader title={phase === "pre" ? "Pre-checks" : phase === "post" ? "Post-checks" : "Intent Checks"}
        description="Intent-based pre/post checks. Run on a single device or group, schedule for drift, or gate a Studio workflow with check.run. Unknown never passes." />
      {loading ? <LoadingState label="Loading intent checks" /> : error ? <ErrorState title="Unavailable" description={error} /> : (
        <>
          <Card>
            <h3>Definitions</h3>
            {items.filter((d) => phase === "any" || !d.phase || d.phase === phase || d.phase === "both" || d.phase === "any").length === 0 ? <EmptyState title="Empty" description="No intent checks yet. Create one below." /> :
              items.filter((d) => phase === "any" || !d.phase || d.phase === phase || d.phase === "both" || d.phase === "any").map((d) => (
                <div key={d.id} style={{ display: "flex", gap: 8, alignItems: "center", padding: "6px 0" }}>
                  <strong>{d.name}</strong><span>{d.slug} v{d.currentVersion}</span>
                  <Badge tone="info">{d.lifecycle}</Badge><span>{d.intent}</span>
                  {canRun && <Button onClick={() => void act(() => (getApi() as any).runAssurance({ id: d.id }), "Check run recorded")}>Run now</Button>}
                  {canAuthor && d.lifecycle !== "published" &&
                    <Button onClick={() => void act(() => (getApi() as any).publishAssurance({ id: d.id }), "Published")}>Publish</Button>}
                  <Button onClick={() => setSelected(d)}>Select</Button>
                </div>))}
          </Card>
          {canAuthor && (
            <Card>
              <h3>Create check</h3>
              <TextField label="Slug" value={slug} onChange={(e: any) => setSlug(e.target.value)} />
              <TextField label="Name" value={name} onChange={(e: any) => setName(e.target.value)} />
              <TextField label="Intent (what should be true)" value={intent} onChange={(e: any) => setIntent(e.target.value)} />
              <Textarea id="spec" label="Spec JSON (target single/group/site/kind/all, observation, assertion, freshness, dependsOn)" value={spec} onChange={(e: any) => setSpec(e.target.value)} />
              <Button onClick={() => {
                let parsed: any; try { parsed = JSON.parse(spec); } catch { toast.error("Spec is not valid JSON"); return; }
                void act(() => (getApi() as any).createAssurance({ slug, name, intent, spec: parsed }), "Check created (draft)");
              }}>Create draft</Button>
            </Card>)}
          <Card>
            <h3>Schedules {selected ? `for ${selected.slug}` : "(select a definition)"}</h3>
            {schedules.map((s) => (
              <div key={s.id}>{s.slug} v{s.version} every {s.intervalSeconds}s, next {s.nextDueAt}
                {s.maintenanceUntil ? `, maintenance until ${s.maintenanceUntil}` : ""}</div>))}
            {canRun && selected && <>
              <TextField label="Interval seconds" value={interval} onChange={(e: any) => setIntervalSecs(e.target.value)} />
              <Button onClick={() => void act(() => (getApi() as any).createAssuranceSchedule(
                { definitionId: selected.id, intervalSeconds: Number(interval), alertOnFail: true }), "Schedule created")}>Schedule</Button>
              <Button onClick={() => void act(() => (getApi() as any).sweepAssuranceSchedules(), "Due schedules run")}>Run due now</Button>
            </>}
          </Card>
          <Card>
            <h3>Evidence history {trend ? `(pass ${trend.pass} · fail ${trend.fail} · unknown ${trend.unknown}${trend.drift ? " · DRIFT vs intent" : ""})` : ""}</h3>
            {runs.filter((r) => phase === "any" || !r.phase || r.phase === phase || r.phase === "both").length === 0 ? <EmptyState title="Empty" description="No runs yet." /> : runs.filter((r) => phase === "any" || !r.phase || r.phase === phase || r.phase === "both").map((r) => (
              <div key={r.id} style={{ padding: "6px 0" }}>
                <Badge tone={r.verdict === "pass" ? "ok" : r.verdict === "fail" ? "danger" : "warning"}>{r.verdict}</Badge> {r.slug} v{r.version} · {r.origin} · {r.actor} · {r.finishedAt}
                {r.alert ? " · ALERT" : ""}
                <div>{(r.results ?? []).map((x: any, i: number) => (
                  <div key={i}>{x.targetName ?? "—"}: {x.verdict}
                    {x.actual !== undefined ? ` actual=${JSON.stringify(x.actual)} expected=${JSON.stringify(x.expected)}` : ""}
                    {x.reason ? ` (${x.reason})` : ""}</div>))}</div>
              </div>))}
          </Card>
        </>)}
    </div>
  );
}
