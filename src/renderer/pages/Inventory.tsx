import { useState } from "react";
import { PageHeader, Textarea } from "../components/primitives";
/** #30 Inventory: declared editable, observed readonly. Data via inventory.* RPC (CMDB perms). */
export function InventoryPage() {
  const [declared, setDeclared] = useState("{}");
  return (<div><PageHeader title="Inventory" description="Declared state is editable; observed state is readonly (written by observation only)." />
    <Textarea label="Declared (editable)" value={declared} onChange={(e:any)=>setDeclared(e.target.value)} />
    <Textarea label="Observed (readonly)" value="{}" readOnly />
    <p>Items load via inventory.list (cursor, max 200).</p></div>);
}
