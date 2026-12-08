import { useCallback, useEffect, useState } from "react";
import { Badge, Button, Card, PageHeader, TextField, Textarea } from "../components/primitives";
import { EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { getApi, hasPermission } from "../lib/api";
import { useToast } from "../lib/toast";
import type { InventoryItem } from "../../shared/ipc";

/** #30 Inventory: declared editable, observed readonly (observe only). */
export function InventoryPage() {
  const toast = useToast();
  const canWrite = hasPermission("itsm.cmdb:write");
  const [items, setItems] = useState<InventoryItem[]>([]);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [kind, setKind] = useState("device");
  const [name, setName] = useState("");
  const [site, setSite] = useState("");
  const [declared, setDeclared] = useState("{}");
  const [selected, setSelected] = useState<InventoryItem | null>(null);
  const [observedText, setObservedText] = useState("{}");

  const load = useCallback(async (cursor?: string) => {
    setLoading(true);
    const res = await getApi().listInventory(50, cursor);
    setLoading(false);
    if (!res.ok) { setError(res.error.message); return; }
    setError("");
    setItems((prev) => (cursor ? [...prev, ...res.data.items] : res.data.items));
    setNextCursor(res.data.nextCursor);
  }, []);
  useEffect(() => { void load(); }, [load]);

  const parse = (label: string, text: string) => {
    const v = JSON.parse(text || "{}");
    if (!v || typeof v !== "object" || Array.isArray(v)) throw new Error(`${label} must be a JSON object`);
    return v as Record<string, unknown>;
  };
  const create = async () => {
    try {
      const res = await getApi().createInventory({ kind, name, site: site || undefined, declared: parse("Declared", declared) });
      if (!res.ok) throw new Error(res.error.message);
      toast.success(`Inventory item ${res.data.name} created`);
      setName(""); void load();
    } catch (e) { toast.error(e instanceof Error ? e.message : "Create failed"); }
  };
  const saveDeclared = async () => {
    if (!selected) return;
    try {
      const res = await getApi().updateInventory({ id: selected.id, kind: selected.kind, name: selected.name, site: selected.site ?? undefined, declared: parse("Declared", declared) });
      if (!res.ok) throw new Error(res.error.message);
      setSelected(res.data); toast.success("Declared state saved"); void load();
    } catch (e) { toast.error(e instanceof Error ? e.message : "Save failed"); }
  };
  const observe = async () => {
    if (!selected) return;
    try {
      const res = await getApi().observeInventory({ id: selected.id, observed: parse("Observed", observedText) });
      if (!res.ok) throw new Error(res.error.message);
      setSelected(res.data); toast.success("Observation recorded"); void load();
    } catch (e) { toast.error(e instanceof Error ? e.message : "Observe failed"); }
  };
  const remove = async (item: InventoryItem) => {
    const res = await getApi().deleteInventory(item.id);
    if (!res.ok) { toast.error(res.error.message); return; }
    if (selected?.id === item.id) setSelected(null);
    toast.success(`Deleted ${item.name}`); void load();
  };
  const pick = (item: InventoryItem) => {
    setSelected(item);
    setDeclared(JSON.stringify(item.declared, null, 2));
    setObservedText(JSON.stringify(item.observed, null, 2));
  };

  return (
    <div>
      <PageHeader title="Inventory" description="Declared state is editable; observed state is written only by observation and shown readonly." />
      {error ? <ErrorState title="Inventory unavailable" description={error} /> : null}
      {canWrite ? (
        <Card>
          <h3>New item</h3>
          <TextField label="Kind" value={kind} onChange={(e: any) => setKind(e.target.value)} />
          <TextField label="Name" value={name} onChange={(e: any) => setName(e.target.value)} />
          <TextField label="Site (optional)" value={site} onChange={(e: any) => setSite(e.target.value)} />
          <Textarea id="inv-declared" label="Declared (JSON, editable)" value={declared} onChange={(e: any) => setDeclared(e.target.value)} />
          <Button onClick={() => void create()} disabled={!name.trim() || !kind.trim()}>Create</Button>
          {selected ? <Button onClick={() => void saveDeclared()}>Save declared for {selected.name}</Button> : null}
        </Card>
      ) : <p>Read-only: itsm.cmdb:write permission required to create or observe.</p>}
      {loading && items.length === 0 ? <LoadingState /> : items.length === 0 && !error ? (
        <EmptyState title="No inventory items" description="Create the first item above." />
      ) : (
        <div>
          {items.map((item) => (
            <Card key={item.id}>
              <strong>{item.name}</strong> <Badge tone="info">{item.kind}</Badge>
              {item.site ? <span> · {item.site}</span> : null}
              <div>Declared: <code>{JSON.stringify(item.declared)}</code></div>
              <div>Observed (readonly): <code>{JSON.stringify(item.observed)}</code></div>
              <div>Updated {item.updatedAt}</div>
              <Button onClick={() => pick(item)}>Select</Button>
              {canWrite ? <Button onClick={() => void remove(item)}>Delete</Button> : null}
            </Card>
          ))}
          {nextCursor ? <Button onClick={() => void load(nextCursor)}>Load more</Button> : null}
        </div>
      )}
      {selected && canWrite ? (
        <Card>
          <h3>Observe {selected.name}</h3>
          <Textarea id="inv-observed" label="Observed (JSON, via inventory.observe)" value={observedText} onChange={(e: any) => setObservedText(e.target.value)} />
          <Button onClick={() => void observe()}>Record observation</Button>
        </Card>
      ) : null}
    </div>
  );
}
