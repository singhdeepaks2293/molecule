import { createContext, useContext, useState, type ReactNode } from "react";
import { Button } from "../components/primitives";

/**
 * Scripts workspace (#31): pure Python analysis actions. A Script is
 * propose-only — output is data (optionally a validated proposed
 * change set), never an applied change. Python runs only inside
 * the engine's Linux namespace sandbox over frozen input; if the
 * sandbox cannot be established the run is refused, never run
 * unsandboxed. Studio simulation never executes Python.
 *
 * Focus is a reversible overlay collapsing only secondary folds
 * (guide, create form); the definitions ledger, selected Script,
 * run output, errors and permission explanations are never hidden.
 * A failed load is unavailable/stale, never an empty list.
 */

const QappsFocusContext = createContext<{ focus: boolean; exitFocus: () => void }>({
  focus: false,
  exitFocus: () => {},
});

export function QappsSecondary({ title, children, defaultOpen = true }: { title: string; children: ReactNode; defaultOpen?: boolean }) {
  const { focus, exitFocus } = useContext(QappsFocusContext);
  const [open, setOpen] = useState(defaultOpen);
  return (
    <details
      className="qapps-secondary qapps-fold"
      open={!focus && open}
      onToggle={(e) => {
        const next = (e.currentTarget as HTMLDetailsElement).open;
        if (focus && next) { exitFocus(); return; }
        if (!focus) setOpen(next);
      }}
    >
      <summary className="qapps-fold-summary">{title}</summary>
      <div className="qapps-secondary-body">{children}</div>
    </details>
  );
}

export function QappsWorkspace({ children }: { children: ReactNode }) {
  const [focus, setFocus] = useState(() => {
    try { return localStorage.getItem("molecule.qapps.focus.v1") === "1"; } catch { return false; }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try { return localStorage.getItem("molecule.qapps.guide.v1") === "1"; } catch { return false; }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try { localStorage.setItem("molecule.qapps.focus.v1", next ? "1" : "0"); } catch { /* session only */ }
  };
  return (
    <div className={`qapps-workspace qapps--scoped${focus ? " qapps--focus" : ""}`}>
      <nav className="qapps-subtabs" aria-label="Scripts">
        <button type="button" className="qapps-subtab" aria-current="page">Definitions</button>
        <span className="qapps-subtabs-spacer" />
        <Button aria-pressed={focus} title="Collapse secondary panels and keep the definitions ledger in view" onClick={() => setFocusPersisted(!focus)}>
          {focus ? "Exit focus" : "Focus"}
        </Button>
      </nav>
      <details
        className="qapps-guide qapps-fold"
        open={!focus && guideOpen}
        onToggle={(e) => {
          const open = (e.currentTarget as HTMLDetailsElement).open;
          if (focus && open) { setFocusPersisted(false); return; }
          if (!focus) {
            setGuideOpen(open);
            try { localStorage.setItem("molecule.qapps.guide.v1", open ? "1" : "0"); } catch { /* session only */ }
          }
        }}
      >
        <summary className="qapps-fold-summary">How Scripts work — sandboxed, propose-only analysis</summary>
        <div className="qapps-guide-body">
          <p>
            A Script is a versioned Python function <code>run(ctx, input) -&gt; dict</code>.
            Published versions are immutable; editing one creates a new draft version.
            Workflows pin a published version with the <code>qapp.run</code> action.
          </p>
          <p>
            Runs execute in a Linux namespace sandbox (user/mount/network/IPC/UTS
            namespaces, host directories masked, /usr read-only, resource limits,
            scrubbed environment, fresh /tmp). If the sandbox cannot be established
            the run is refused — a Script never runs unsandboxed. Declared inventory
            reads are projected by the engine, deny-by-default (allowlisted fields
            only), frozen into the input with a recorded hash. Secrets are never
            passed: <code>$secretRef</code> in Script input is refused.
          </p>
          <p>
            Output is data only. A proposed change set is validated and stored as run
            output — nothing is applied or approved by a Script. A test run here is a
            real sandboxed run; Studio simulation never executes Python.
          </p>
        </div>
      </details>
      <QappsFocusContext.Provider value={{ focus, exitFocus: () => setFocusPersisted(false) }}>
        {children}
      </QappsFocusContext.Provider>
    </div>
  );
}
