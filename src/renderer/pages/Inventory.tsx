import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Badge, Button, Card, PageHeader, SearchField, TextField, Textarea } from "../components/primitives";
import { ConfirmDialog, EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { getApi, hasPermission } from "../lib/api";
import { useToast } from "../lib/toast";
import type { InventoryItem } from "../../shared/ipc";
import { InventorySecondary, InventoryWorkspace } from "./InventoryWorkspace";

/** Safe error copy: stable category only, never raw engine messages. */
function safeInventoryError(code?: string): string {
  if (code === "PERMISSION_DENIED" || code === "FORBIDDEN") return "Permission denied by the engine.";
  if (code === "CONFLICT") return "The record changed or is in use; reload and try again.";
  if (code === "NOT_FOUND") return "The record no longer exists; reload the list.";
  if (code === "VALIDATION" || code === "INVALID_ARGUMENT") return "The engine rejected the values; check the fields and JSON.";
  return "The engine could not complete the request.";
}

const PAGE_SIZE = 50;

/** Observed fields the engine allowlists (normalized scalars only).
 *  The inspector renders exactly these — never raw observed JSON. */
const OBSERVED_FIELDS: [string, string][] = [
  ["hostname", "Hostname"], ["vendor", "Vendor"], ["model", "Model"],
  ["serialNumber", "Serial number"], ["osVersion", "OS version"],
  ["firmwareVersion", "Firmware version"], ["managementIp", "Management IP"],
  ["status", "Status"], ["uptimeSeconds", "Uptime (seconds)"],
  ["interfaceCount", "Interface count"], ["lastSeenAt", "Last seen"],
  ["source", "Source"],
];

/**
 * #51 Inventory Records: ledger + inspector over generic records.
 * Declared editable, observed allowlisted read-only (no editor), cursor
 * pagination (loaded count, never a claimed total), stale-labelled
 * reload failure, confirm-gated delete, no raw errors/JSON dumps
 * in the ledger.
 */
export function InventoryPage() {
  const toast = useToast();
  const canWrite = hasPermission("itsm.cmdb:write");
  const [items, setItems] = useState<InventoryItem[]>([]);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState("");
  const [staleSince, setStaleSince] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState("device");
  const [name, setName] = useState("");
  const [site, setSite] = useState("");
  const [createDeclared, setCreateDeclared] = useState("{}");
  const [selected, setSelected] = useState<InventoryItem | null>(null);
  const [editDeclared, setEditDeclared] = useState("{}");
  const [pendingDelete, setPendingDelete] = useState<InventoryItem | null>(null);
  const [busy, setBusy] = useState(false);
  const loadedAt = useRef<string | null>(null);
  const seq = useRef(0);

  const load = useCallback(async (cursor?: string) => {
    const ticket = ++seq.current;
    if (cursor) setLoadingMore(true); else setLoading(true);
    const res = await getApi().listInventory(PAGE_SIZE, cursor);
    if (ticket !== seq.current) return;
    setLoading(false); setLoadingMore(false);
    if (!res.ok) {
      if (loadedAt.current && !cursor) {
        // Keep last rows, labelled stale — never present as current.
        setStaleSince(loadedAt.current);
        setError("");
      } else if (!cursor) {
        setError(safeInventoryError(res.error.code));
      } else {
        toast.error(`Could not load more records. ${safeInventoryError(res.error.code)}`);
      }
      return;
    }
    loadedAt.current = new Date().toLocaleString();
    setStaleSince(null); setError("");
    setItems((prev) => {
      if (!cursor) return res.data.items;
      const seen = new Set(prev.map((i) => i.id));
      return [...prev, ...res.data.items.filter((i) => !seen.has(i.id))];
    });
    setNextCursor(res.data.nextCursor);
  }, [toast]);
  useEffect(() => { void load(); }, [load]);

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return items;
    return items.filter((i) => [i.name, i.kind, i.site ?? ""].some((v) => v.toLowerCase().includes(q)));
  }, [items, query]);

  const parse = (label: string, text: string) => {
    const v = JSON.parse(text || "{}");
    if (!v || typeof v !== "object" || Array.isArray(v)) throw new Error(`${label} must be a JSON object`);
    return v as Record<string, unknown>;
  };
  const reconcile = (updated: InventoryItem) => {
    setSelected(updated);
    setEditDeclared(JSON.stringify(updated.declared, null, 2));
    setItems((prev) => prev.map((i) => (i.id === updated.id ? updated : i)));
  };
  const create = async () => {
    if (busy) return; setBusy(true);
    try {
      const res = await getApi().createInventory({ kind: kind.trim(), name: name.trim(), site: site.trim() || undefined, declared: parse("Declared", createDeclared) });
      if (!res.ok) throw new Error(safeInventoryError(res.error.code));
      toast.success(`Inventory record ${res.data.name} created`);
      setName(""); setSite(""); setCreateDeclared("{}");
      await load();
    } catch (e) { toast.error(e instanceof Error ? e.message : "Create failed"); }
    finally { setBusy(false); }
  };
  const saveDeclared = async () => {
    if (!selected || busy) return; setBusy(true);
    try {
      const res = await getApi().updateInventory({ id: selected.id, kind: selected.kind, name: selected.name, site: selected.site ?? undefined, declared: parse("Declared", editDeclared) });
      if (!res.ok) throw new Error(safeInventoryError(res.error.code));
      reconcile(res.data); toast.success("Declared state saved");
    } catch (e) { toast.error(e instanceof Error ? e.message : "Save failed"); }
    finally { setBusy(false); }
  };
  const remove = async () => {
    if (!pendingDelete || busy) return; setBusy(true);
    const item = pendingDelete;
    const res = await getApi().deleteInventory(item.id);
    setBusy(false); setPendingDelete(null);
    if (!res.ok) { toast.error(safeInventoryError(res.error.code)); return; }
    if (selected?.id === item.id) setSelected(null);
    setItems((prev) => prev.filter((i) => i.id !== item.id));
    toast.success(`Deleted ${item.name}`);
  };
  const collect = async () => {
    if (!selected || busy) return; setBusy(true);
    const res = await getApi().submitRelayJob({ capability: "inventory.collect", targetCiId: selected.id, idempotencyKey: `collect-${selected.id}-${Date.now()}` });
    setBusy(false);
    if (!res.ok) { toast.error(`Collect refused: ${safeInventoryError(res.error.code)} (needs Relay endpoint/credential for this CI)`); return; }
    toast.success(`inventory.collect submitted (${res.data.state}); platform facts update on completion, then checks can run`);
  };
  const pick = (item: InventoryItem) => {
    setSelected(item);
    setEditDeclared(JSON.stringify(item.declared, null, 2));
  };

  return (
    <InventoryWorkspace>
      <PageHeader title="Inventory" description="Generic records: declared state editable, observed state read-only. Typed devices, interfaces, sites and racks are not modelled yet." />
      {staleSince ? (
        <p className="form-note" role="alert">
          Stale data — the last successful load was {staleSince} and the latest refresh
          failed. Records below may no longer be current.
        </p>
      ) : null}
      {error ? <ErrorState title="Inventory unavailable" description={error} /> : null}
      {!canWrite ? <p className="form-note">Read-only: itsm.cmdb:write permission is required to create, edit declared state, or delete. Observed state is ingestion-supplied and never edited here.</p> : null}

      {canWrite ? (
        <InventorySecondary title="New record" defaultOpen={false}>
          <TextField label="Kind" value={kind} onChange={(e: any) => setKind(e.target.value)} />
          <TextField label="Name" value={name} onChange={(e: any) => setName(e.target.value)} />
          <TextField label="Site label (optional, plain text)" value={site} onChange={(e: any) => setSite(e.target.value)} />
          <Textarea id="inv-create-declared" label="Declared (JSON object, editable)" value={createDeclared} onChange={(e: any) => setCreateDeclared(e.target.value)} />
          <Button onClick={() => void create()} disabled={busy || !name.trim() || !kind.trim()}>Create record</Button>
        </InventorySecondary>
      ) : null}

      <div className="inventory-layout">
        <section className="inventory-ledger" aria-label="Inventory records">
          <div className="inventory-toolbar">
            <SearchField id="inv-search" label="Search loaded records" value={query} onChange={setQuery} placeholder="Name, kind or site label" />
            <Button onClick={() => void load()} disabled={loading}>Refresh</Button>
          </div>
          <p className="form-note">
            {loading && items.length === 0
              ? "Loading records…"
              : `${visible.length} of ${items.length} loaded record${items.length === 1 ? "" : "s"} shown${query.trim() ? " (search covers loaded records only)" : ""}.`}
          </p>
          {loading && items.length === 0 ? <LoadingState /> : items.length === 0 && !error ? (
            <EmptyState title="No inventory records" description="A successful load returned none. Create the first record above." />
          ) : visible.length === 0 ? (
            <EmptyState title="No loaded records match" description="Search covers loaded records only; load more or clear the search." />
          ) : (
            <table className="inventory-table">
              <thead><tr><th>Name</th><th>Kind</th><th>Site label</th><th>Updated</th><th><span className="visually-hidden">Actions</span></th></tr></thead>
              <tbody>
                {visible.map((item) => (
                  <tr key={item.id} aria-selected={selected?.id === item.id}>
                    <td><strong>{item.name}</strong></td>
                    <td><Badge tone="info">{item.kind}</Badge></td>
                    <td>{item.site ?? "Not recorded"}</td>
                    <td>{item.updatedAt}</td>
                    <td>
                      <Button onClick={() => pick(item)}>Inspect</Button>{" "}
                      {canWrite ? <Button onClick={() => setPendingDelete(item)} disabled={busy}>Delete</Button> : null}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
          {nextCursor ? (
            <Button onClick={() => void load(nextCursor)} disabled={loadingMore}>
              {loadingMore ? "Loading more…" : `Load next ${PAGE_SIZE} records`}
            </Button>
          ) : items.length > 0 && !error ? (
            <p className="form-note">End of records — the engine returned no further cursor.</p>
          ) : null}
        </section>

        <aside className="inventory-inspector" aria-label="Record inspector">
          {selected ? (
            <Card>
              <h3>{selected.name}</h3>
              <p className="form-note">
                {selected.kind}{selected.site ? ` · site label ${selected.site}` : " · no site label"} ·
                created {selected.createdAt} · updated {selected.updatedAt} (covers declared
                edits and observations; not a last-observed time)
              </p>
              <h4>Declared (editable)</h4>
              {canWrite ? (
                <>
                  <Textarea id="inv-edit-declared" label="Declared (JSON object)" value={editDeclared} onChange={(e: any) => setEditDeclared(e.target.value)} />
                  <Button onClick={() => void saveDeclared()} disabled={busy}>Save declared</Button>
                </>
              ) : (
                <pre className="inventory-json">{JSON.stringify(selected.declared, null, 2)}</pre>
              )}
              <h4>Observed (read-only, allowlisted fields)</h4>
              {OBSERVED_FIELDS.some(([k]) => selected.observed[k] !== undefined) ? (
                <dl className="kv-list">
                  {OBSERVED_FIELDS.filter(([k]) => selected.observed[k] !== undefined).map(([k, label]) => (
                    <div key={k}><dt>{label}</dt><dd>{String(selected.observed[k])}</dd></div>
                  ))}
                </dl>
              ) : (
                <p className="form-note">No observed fields recorded. Observed state is supplied by authorized ingestion/automation, not edited here, and only allowlisted normalized fields are shown.</p>
              )}
              <h4>Platform collect (#88)</h4>
              <p className="form-note">Runs inventory.collect via Relay for CI {selected.id}; requires endpoint + device credential in vault. Without platform facts, checks refuse.</p>
              <Button onClick={() => void collect()} disabled={busy}>Collect platform</Button>{" "}
              <Button onClick={() => setSelected(null)}>Close inspector</Button>
            </Card>
          ) : (
            <Card><p className="form-note">Select Inspect on a record to see declared (editable) and observed (read-only) state.</p></Card>
          )}
        </aside>
      </div>

      <ConfirmDialog
        open={pendingDelete !== null}
        title={pendingDelete ? `Delete ${pendingDelete.name}?` : "Delete record?"}
        description="This permanently deletes the inventory record, including its declared and observed state. Deletion is refused while an external mapping or projection target references it."
        confirmLabel="Delete record"
        onConfirm={() => void remove()}
        onCancel={() => setPendingDelete(null)}
      />
    </InventoryWorkspace>
  );
}
