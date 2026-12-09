import { useCallback, useEffect, useRef, useState } from "react";
import { Badge, Button, Card, PageHeader, TextField, Textarea } from "../components/primitives";
import { EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { getApi, hasPermission } from "../lib/api";
import { useToast } from "../lib/toast";
import type { QappDefinition, QappDefinitionDetail, QappRun } from "../../shared/ipc";
import { QappsSecondary, QappsWorkspace } from "./QappsWorkspace";

/** Safe error copy: stable category only, never raw engine messages. */
function safeQappError(code?: string): string {
  if (code === "PERMISSION_DENIED" || code === "FORBIDDEN") return "Permission denied by the engine.";
  if (code === "CONFLICT") return "That conflicts with the current state (for example a duplicate slug or an already-published version); reload and try again.";
  if (code === "VALIDATION_FAILED" || code === "VALIDATION" || code === "INVALID_ARGUMENT") return "The engine rejected the values; check the fields, JSON, and declared inventory fields (allowlisted only).";
  return "The engine could not complete the request.";
}

const STARTER_SOURCE = "def run(ctx, input):\n    return {\"hello\": \"world\", \"asOf\": ctx[\"asOf\"]}\n";

/**
 * #31 Scripts: definitions ledger + inspector. Versioned drafts,
 * immutable published versions, real sandboxed test runs (labelled
 * as real runs), propose-only output. Failed loads are
 * unavailable/stale, never an empty list or a zero count.
 */
export function QappsPage() {
  const toast = useToast();
  const canAuthor = hasPermission("qapp:author");
  const canRun = hasPermission("qapp:run");
  const canAdmin = hasPermission("qapp:admin");
  const [items, setItems] = useState<QappDefinition[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [staleSince, setStaleSince] = useState<string | null>(null);
  const [selected, setSelected] = useState<QappDefinitionDetail | null>(null);
  const [runs, setRuns] = useState<QappRun[]>([]);
  const [busy, setBusy] = useState(false);
  const loadedAt = useRef<string | null>(null);
  const seq = useRef(0);

  // Create form
  const [slug, setSlug] = useState("");
  const [name, setName] = useState("");
  const [source, setSource] = useState(STARTER_SOURCE);
  const [outputKind, setOutputKind] = useState<"analysis" | "proposedChangeSet">("analysis");
  const [inventoryReads, setInventoryReads] = useState("[]");
  // Edit + run
  const [editSource, setEditSource] = useState("");
  const [runInput, setRunInput] = useState("{}");
  const [runVersion, setRunVersion] = useState<number>(1);
  const [lastRun, setLastRun] = useState<QappRun | null>(null);

  const load = useCallback(async () => {
    const ticket = ++seq.current;
    setLoading(true);
    const res = await getApi().listQapps();
    if (ticket !== seq.current) return;
    setLoading(false);
    if (!res.ok) {
      if (loadedAt.current) {
        setStaleSince(loadedAt.current);
        setError("");
      } else {
        setError(safeQappError(res.error.code));
      }
      return;
    }
    loadedAt.current = new Date().toLocaleString();
    setStaleSince(null);
    setError("");
    setItems(res.data.items);
  }, []);
  useEffect(() => { void load(); }, [load]);

  const select = async (id: string) => {
    const res = await getApi().getQapp(id);
    if (!res.ok) { toast.error(safeQappError(res.error.code)); return; }
    setSelected(res.data);
    setEditSource(res.data.versions[0]?.source ?? "");
    setRunVersion(res.data.currentVersion);
    setLastRun(null);
    const runRes = await getApi().listQappRuns(res.data.id);
    if (runRes.ok) setRuns(runRes.data.items);
  };

  const parseJson = (label: string, text: string) => {
    const v = JSON.parse(text || "{}");
    if (!v || typeof v !== "object") throw new Error(`${label} must be JSON`);
    return v;
  };

  const create = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const reads = parseJson("Inventory reads", inventoryReads);
      if (!Array.isArray(reads)) throw new Error("Inventory reads must be a JSON array");
      const res = await getApi().createQapp({
        slug: slug.trim(), name: name.trim(), source, outputKind, inventoryReads: reads,
      });
      if (!res.ok) throw new Error(safeQappError(res.error.code));
      toast.success(`Script ${res.data.slug} created as draft v1`);
      setSlug(""); setName(""); setSource(STARTER_SOURCE); setInventoryReads("[]");
      await load();
      await select(res.data.id);
    } catch (e) {
      toast.error(e instanceof Error ? e.message : "Create failed");
    } finally { setBusy(false); }
  };

  const saveEdit = async () => {
    if (!selected || busy) return;
    setBusy(true);
    try {
      const res = await getApi().updateQapp({ id: selected.id, source: editSource });
      if (!res.ok) throw new Error(safeQappError(res.error.code));
      toast.success(
        res.data.currentVersion === selected.currentVersion
          ? "Draft updated"
          : `Saved as new draft v${res.data.currentVersion} (published versions are immutable)`,
      );
      await load();
      await select(res.data.id);
    } catch (e) {
      toast.error(e instanceof Error ? e.message : "Save failed");
    } finally { setBusy(false); }
  };

  const publish = async () => {
    if (!selected || busy) return;
    setBusy(true);
    try {
      const res = await getApi().publishQapp(selected.id);
      if (!res.ok) throw new Error(safeQappError(res.error.code));
      toast.success(`Published v${res.data.currentVersion} — this version is now immutable`);
      await load();
      await select(res.data.id);
    } catch (e) {
      toast.error(e instanceof Error ? e.message : "Publish failed");
    } finally { setBusy(false); }
  };

  const deprecate = async () => {
    if (!selected || busy) return;
    setBusy(true);
    try {
      const res = await getApi().deprecateQapp(selected.id);
      if (!res.ok) throw new Error(safeQappError(res.error.code));
      toast.success("Deprecated — pinned published versions keep running");
      await load();
      await select(res.data.id);
    } catch (e) {
      toast.error(e instanceof Error ? e.message : "Deprecate failed");
    } finally { setBusy(false); }
  };

  const run = async () => {
    if (!selected || busy) return;
    setBusy(true);
    try {
      const input = parseJson("Run input", runInput);
      if (Array.isArray(input)) throw new Error("Run input must be a JSON object");
      const res = await getApi().runQapp({ id: selected.id, version: runVersion, input });
      if (!res.ok) throw new Error(safeQappError(res.error.code));
      setLastRun(res.data);
      if (res.data.status === "completed") toast.success("Script run completed");
      else toast.error(`Script run failed (${res.data.errorCode ?? "unknown"})`);
      const runRes = await getApi().listQappRuns(selected.id);
      if (runRes.ok) setRuns(runRes.data.items);
    } catch (e) {
      toast.error(e instanceof Error ? e.message : "Run failed");
    } finally { setBusy(false); }
  };

  const currentVersion = selected?.versions.find((v) => v.version === selected.currentVersion);
  const currentIsDraft = currentVersion != null && currentVersion.publishedAt == null;

  return (
    <QappsWorkspace>
      <PageHeader
        title="Scripts"
        description="Versioned Python analysis actions — sandboxed, propose-only, never applied automatically."
      />
      {staleSince && (
        <p role="status" className="qapps-stale">
          Showing definitions loaded at {staleSince}; the latest reload failed, so this list may be stale.
        </p>
      )}
      {loading && items.length === 0 ? (
        <LoadingState label="Loading Script definitions" />
      ) : error ? (
        <ErrorState title="Script definitions unavailable" description={error} onRetry={() => void load()} />
      ) : (
        <div className="qapps-layout">
          <Card>
            <h2>Definitions</h2>
            {items.length === 0 ? (
              <EmptyState
                title="No Scripts yet"
                description={canAuthor ? "Create the first Script below. It starts as a draft; publish to pin it in workflows." : "No Script definitions exist yet. Authoring requires qapp:author."}
              />
            ) : (
              <ul className="qapps-ledger">
                {items.map((item) => (
                  <li key={item.id}>
                    <button
                      type="button"
                      className="qapps-ledger-row"
                      aria-current={selected?.id === item.id ? "true" : undefined}
                      onClick={() => void select(item.id)}
                    >
                      <span className="qapps-ledger-name">{item.name}</span>
                      <span className="qapps-ledger-slug">{item.slug} · v{item.currentVersion} · {item.owner}</span>
                      <Badge tone={item.lifecycle === "published" ? "ok" : item.lifecycle === "deprecated" ? "warning" : "muted"}>
                        {item.lifecycle}
                      </Badge>
                    </button>
                  </li>
                ))}
              </ul>
            )}
            <p className="qapps-note">{items.length} definition{items.length === 1 ? "" : "s"} loaded.</p>
          </Card>

          <div className="qapps-main">
            {selected ? (
              <Card>
                <h2>{selected.name}</h2>
                <p className="qapps-note">
                  {selected.slug} · owner {selected.owner} · lifecycle {selected.lifecycle} ·
                  current v{selected.currentVersion}
                  {currentVersion && (
                    <> · output {currentVersion.outputKind} · timeout {currentVersion.timeoutSeconds}s ·
                    source sha256 {currentVersion.sourceSha256.slice(0, 12)}…</>
                  )}
                </p>
                <ul className="qapps-versions">
                  {selected.versions.map((v) => (
                    <li key={v.version}>
                      v{v.version} — {v.publishedAt ? `published ${v.publishedAt} (immutable)` : "draft"}
                      {v.inventoryReads.length > 0 && (
                        <> · inventory reads: {v.inventoryReads.map((r) => r.fields.join(", ")).join(" | ")}</>
                      )}
                    </li>
                  ))}
                </ul>
                {canAuthor && (
                  <>
                    <Textarea
                      id="qapps-edit-source"
                      label={currentIsDraft ? "Source (draft — editable)" : "Source (editing creates a new draft version)"}
                      rows={10}
                      value={editSource}
                      onChange={(e) => setEditSource(e.target.value)}
                    />
                    <div className="qapps-actions">
                      <Button disabled={busy} onClick={() => void saveEdit()}>Save</Button>
                      {currentIsDraft && (
                        <Button disabled={busy} onClick={() => void publish()}>
                          Publish v{selected.currentVersion}
                        </Button>
                      )}
                      {canAdmin && selected.lifecycle !== "deprecated" && (
                        <Button disabled={busy} onClick={() => void deprecate()}>Deprecate</Button>
                      )}
                    </div>
                    <p className="qapps-note">
                      Publishing makes this version immutable and pinnable from workflows
                      (<code>qapp.run</code>). The sandbox model: Linux namespaces, host
                      directories masked, no network, resource limits — a run is refused
                      if the sandbox cannot be established.
                    </p>
                  </>
                )}
                {canRun ? (
                  <>
                    <h3>Run</h3>
                    <p className="qapps-note">
                      This is a real sandboxed run, not a simulation. Draft versions may
                      only be test-run by their owner or a qapp:admin holder.
                    </p>
                    <TextField
                      id="qapps-run-version"
                      label="Version"
                      type="number"
                      min={1}
                      value={runVersion}
                      onChange={(e) => setRunVersion(Number(e.target.value))}
                    />
                    <Textarea
                      id="qapps-run-input"
                      label="Input JSON"
                      rows={4}
                      value={runInput}
                      onChange={(e) => setRunInput(e.target.value)}
                    />
                    <div className="qapps-actions">
                      <Button disabled={busy} onClick={() => void run()}>Run in sandbox</Button>
                    </div>
                    {lastRun && (
                      <div className="qapps-run-result" role="status">
                        <p>
                          Run {lastRun.status} · v{lastRun.version} · {lastRun.durationMs}ms
                          {lastRun.inventorySnapshotSha256 && (
                            <> · inventory snapshot sha256 {lastRun.inventorySnapshotSha256.slice(0, 12)}…</>
                          )}
                          {lastRun.errorCode && <> · {lastRun.errorCode}</>}
                        </p>
                        {lastRun.errorMessage && <p className="qapps-note">{lastRun.errorMessage}</p>}
                        {lastRun.output != null && (
                          <pre className="qapps-output">{JSON.stringify(lastRun.output, null, 2)}</pre>
                        )}
                        <p className="qapps-note">
                          Output is propose-only data; nothing was applied.
                        </p>
                      </div>
                    )}
                    {runs.length > 0 && (
                      <>
                        <h3>Recent runs</h3>
                        <ul className="qapps-runs">
                          {runs.slice(0, 10).map((r) => (
                            <li key={r.id}>
                              v{r.version} · {r.status}
                              {r.errorCode ? ` (${r.errorCode})` : ""} · {r.origin} · {r.actor} · {r.startedAt}
                            </li>
                          ))}
                        </ul>
                      </>
                    )}
                  </>
                ) : (
                  <p className="qapps-note">Running Scripts requires qapp:run.</p>
                )}
              </Card>
            ) : (
              <Card>
                <EmptyState title="Select a Script" description="Choose a definition to inspect versions, edit, publish, and run it in the sandbox." />
              </Card>
            )}

            {canAuthor && (
              <QappsSecondary title="Create a Script" defaultOpen={items.length === 0}>
                <TextField id="qapps-slug" label="Slug" value={slug} onChange={(e) => setSlug(e.target.value)} hint="Lowercase letters, digits, '-' or '_'; starts with a letter." />
                <TextField id="qapps-name" label="Name" value={name} onChange={(e) => setName(e.target.value)} />
                <Textarea id="qapps-create-source" label="Source — def run(ctx, input) -> dict" rows={8} value={source} onChange={(e) => setSource(e.target.value)} />
                <label className="qapps-field-label" htmlFor="qapps-output-kind">Output kind</label>
                <select
                  id="qapps-output-kind"
                  className="qapps-select"
                  value={outputKind}
                  onChange={(e) => setOutputKind(e.target.value as "analysis" | "proposedChangeSet")}
                >
                  <option value="analysis">analysis</option>
                  <option value="proposedChangeSet">proposedChangeSet (propose-only)</option>
                </select>
                <Textarea
                  id="qapps-inventory-reads" label="Inventory reads JSON (deny-by-default, allowlisted fields only)"
                  rows={3}
                  value={inventoryReads}
                  onChange={(e) => setInventoryReads(e.target.value)}
                  hint={'Example: [{"kind":"device","fields":["id","name","declared.role"],"limit":100}]'}
                />
                <div className="qapps-actions">
                  <Button disabled={busy || !slug.trim() || !name.trim()} onClick={() => void create()}>
                    Create draft
                  </Button>
                </div>
              </QappsSecondary>
            )}
          </div>
        </div>
      )}
    </QappsWorkspace>
  );
}
