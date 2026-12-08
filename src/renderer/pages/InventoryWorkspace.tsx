import { createContext, useContext, useState, type ReactNode } from "react";
import { Button } from "../components/primitives";

/**
 * Inventory workspace (#51): Records view over the generic
 * inventory_items model (#30). Typed Devices/Interfaces/Sites/Racks
 * do not exist in the engine yet, so this workspace deliberately
 * shows generic records only — no fake typed inventory, no site
 * entity, no observation history.
 *
 * Focus is a reversible overlay collapsing only secondary folds
 * (guide, create form, observe form); the records ledger, selected
 * record, errors and permission explanations are never hidden.
 * Declared state is editable; observed state is read-only in the
 * UI and changes only through inventory.observe. updatedAt covers
 * both declared edits and observations, so it is never labelled
 * "last observed". A failed load is unavailable/stale, never an
 * empty inventory or a zero count.
 */

const InventoryFocusContext = createContext<{ focus: boolean; exitFocus: () => void }>({
  focus: false,
  exitFocus: () => {},
});

export function InventorySecondary({ title, children, defaultOpen = true }: { title: string; children: ReactNode; defaultOpen?: boolean }) {
  const { focus, exitFocus } = useContext(InventoryFocusContext);
  const [open, setOpen] = useState(defaultOpen);
  return (
    <details
      className="inventory-secondary inventory-fold"
      open={!focus && open}
      onToggle={(e) => {
        const next = (e.currentTarget as HTMLDetailsElement).open;
        if (focus && next) { exitFocus(); return; }
        if (!focus) setOpen(next);
      }}
    >
      <summary className="inventory-fold-summary">{title}</summary>
      <div className="inventory-secondary-body">{children}</div>
    </details>
  );
}

export function InventoryWorkspace({ children }: { children: ReactNode }) {
  const [focus, setFocus] = useState(() => {
    try { return localStorage.getItem("molecule.inventory.focus.v1") === "1"; } catch { return false; }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try { return localStorage.getItem("molecule.inventory.guide.v1") === "1"; } catch { return false; }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try { localStorage.setItem("molecule.inventory.focus.v1", next ? "1" : "0"); } catch { /* session only */ }
  };
  return (
    <div className={`inventory-workspace inventory--scoped inventory--records${focus ? " inventory--focus" : ""}`}>
      <nav className="inventory-subtabs" aria-label="Inventory">
        <button type="button" className="inventory-subtab" aria-current="page">Records</button>
        <span className="inventory-subtabs-spacer" />
        <Button aria-pressed={focus} title="Collapse secondary panels and keep the records ledger in view" onClick={() => setFocusPersisted(!focus)}>
          {focus ? "Exit focus" : "Focus"}
        </Button>
      </nav>
      <details
        className="inventory-guide inventory-fold"
        open={!focus && guideOpen}
        onToggle={(e) => {
          const open = (e.currentTarget as HTMLDetailsElement).open;
          if (focus && open) { setFocusPersisted(false); return; }
          if (!focus) {
            setGuideOpen(open);
            try { localStorage.setItem("molecule.inventory.guide.v1", open ? "1" : "0"); } catch { /* session only */ }
          }
        }}
      >
        <summary className="inventory-fold-summary">How Inventory records work — declared editable, observed read-only</summary>
        <div className="inventory-guide-body">
          <p>
            Each record has a kind, name and optional site label (plain text, not a site
            entity). Declared state is what you intend and is editable; observed state is
            what was last reported and is read-only here — it changes only when an
            observation is recorded, which replaces the previous observed projection
            (there is no observation history yet).
          </p>
          <p>
            Records load by cursor, 50 at a time; the count shown is records loaded, not a
            total. A failed load is unavailable or stale — never an empty inventory.
            Design-preview rows are labelled preview data.
          </p>
        </div>
      </details>
      <InventoryFocusContext.Provider value={{ focus, exitFocus: () => setFocusPersisted(false) }}>
        {children}
      </InventoryFocusContext.Provider>
    </div>
  );
}
