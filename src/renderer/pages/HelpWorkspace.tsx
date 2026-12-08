import {
  createContext,
  useContext,
  useState,
  type ReactNode,
} from "react";
import { Button } from "../components/primitives";
import { navigate } from "../lib/router";
/**
 * Administration Help & Shortcuts workspace (#77):
 * Administration shell (`.admin--scoped admin--help`),
 * macOS-clean, shortcuts-first. Only shortcuts that
 * exist in this build are listed, with their real
 * scope: Ctrl/Cmd+K is the shell's own shortcut and
 * fires even while typing; Builder shortcuts are
 * scoped to the Builder (undo/redo/Delete/? never
 * fire while typing, Ctrl/Cmd+S saves only in the
 * Builder with manage permission). No support desk,
 * external documentation or ticket system is invented
 * here — guidance points only at pages in this build.
 *
 * Focus is a reversible overlay collapsing only
 * secondary folds (guide, Studio steps, where things
 * live); the shortcut tables are never hidden.
 * Expanding a collapsed fold exits focus and restores
 * prior state.
 *
 * Honesty: simulation is local only and touches no
 * device, ticket or audit record; a workflow can wait
 * for approval but can never approve itself; unknown
 * or unavailable states elsewhere are never healthy,
 * empty or zero, and this page does not claim
 * otherwise.
 */

const HelpFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function HelpSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(HelpFocusContext);
  const [open, setOpen] = useState(defaultOpen);
  return (
    <details
      className="admin-secondary admin-fold"
      open={!focus && open}
      onToggle={(e) => {
        const next = (e.currentTarget as HTMLDetailsElement).open;
        if (focus && next) {
          exitFocus();
          return;
        }
        if (!focus) setOpen(next);
      }}
    >
      <summary className="admin-fold-summary">{title}</summary>
      <div className="admin-secondary-body">{children}</div>
    </details>
  );
}

const ADMIN_TABS: Array<{ path: string; label: string }> = [
  { path: "/app/secrets", label: "Secret References" },
  { path: "/app/vault", label: "Vault" },
  { path: "/app/health", label: "Service Health" },
  { path: "/app/approvals", label: "Approvals" },
  { path: "/app/settings", label: "Settings" },
  { path: "/app/profile", label: "Profile & API Tokens" },
];

export function HelpWorkspace({ children }: { children: ReactNode }) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.admin.help.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the shortcut tables lead.
      return localStorage.getItem("molecule.admin.help.guide.v1") === "1";
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem("molecule.admin.help.focus.v1", next ? "1" : "0");
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`admin-workspace admin--scoped admin--help${
        focus ? " admin--focus" : ""
      }`}
    >
      <nav className="admin-subtabs" aria-label="Administration">
        {ADMIN_TABS.slice(0, 6).map((tab) => (
          <button
            key={tab.path}
            type="button"
            className="admin-subtab"
            onClick={() => navigate(tab.path)}
          >
            {tab.label}
          </button>
        ))}
        <span className="admin-subtab admin-subtab--current" aria-current="page">Help &amp; Shortcuts</span>
        {ADMIN_TABS.slice(6).map((tab) => (
          <button
            key={tab.path}
            type="button"
            className="admin-subtab"
            onClick={() => navigate(tab.path)}
          >
            {tab.label}
          </button>
        ))}
        <span className="admin-subtabs-spacer" />
        <Button aria-pressed={focus} title="Collapse secondary panels and keep the shortcuts in view" onClick={() => setFocusPersisted(!focus)}>{focus ? "Exit focus" : "Focus"}</Button>
      </nav>
      <details
        className="admin-guide admin-fold"
        open={!focus && guideOpen}
        onToggle={(e) => {
          const open = (e.currentTarget as HTMLDetailsElement).open;
          if (focus && open) {
            setFocusPersisted(false);
            return;
          }
          if (!focus) {
            setGuideOpen(open);
            try {
              localStorage.setItem(
                "molecule.admin.help.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="admin-fold-summary">
          How Help works — only shortcuts that exist in this build
        </summary>
        <div className="admin-guide-body">
          <p>
            Only shortcuts that exist in this build are
            listed below, with their real scope.
            Ctrl/Cmd+K is the shell&apos;s own shortcut
            and fires even while typing in a field;
            Builder undo, redo, Delete and ? never fire
            while typing, and Ctrl/Cmd+S saves only in
            the Builder when you hold manage permission.
          </p>
          <p>
            There is no support desk, external
            documentation portal or ticket system behind
            this page — guidance points only at pages in
            this build. Simulation is local only and
            touches no device, ticket or audit record,
            and a workflow can wait for approval but can
            never approve itself.
          </p>
          <p>
            Where another page shows unknown,
            unavailable or stale, that is the honest
            state — never healthy, empty or zero — and
            nothing here claims otherwise.
          </p>
        </div>
      </details>
      <HelpFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </HelpFocusContext.Provider>
    </div>
  );
}

