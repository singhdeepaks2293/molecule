import {
  createContext,
  useContext,
  useState,
  type ReactNode,
} from "react";
import { Button } from "../components/primitives";
import { navigate } from "../lib/router";
import type { ApiError } from "../../shared/ipc";
/**
 * Administration Settings workspace (#75): Administration
 * shell (`.admin--scoped admin--settings`), macOS-clean,
 * form-first. The engine stores only the instance name,
 * log level, and audit retention; every other field on
 * these tabs is a proposal the engine does not store yet
 * and is never sent. Self-update lives on its own subtab
 * here and is Admin-only (`update:admin`).
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, stored-vs-proposal explainer, About);
 * the settings form, Updates panel, errors, stale and
 * permission explanations are never hidden. Expanding a
 * collapsed fold exits focus and restores prior state.
 *
 * Honesty: a failed refresh keeps each source's last-good
 * data labelled stale and saving is paused on stale
 * settings; a failed first load is unavailable, never
 * the built-in defaults presented as engine values.
 * Raw engine error messages are never rendered for the
 * settings/status sources.
 */

const SettingsFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function SettingsSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(SettingsFocusContext);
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
  { path: "/app/profile", label: "Profile & API Tokens" },
  { path: "/app/help", label: "Help & Shortcuts" },
];

export function SettingsWorkspace({ children }: { children: ReactNode }) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.admin.settings.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the settings form leads.
      return localStorage.getItem("molecule.admin.settings.guide.v1") === "1";
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem("molecule.admin.settings.focus.v1", next ? "1" : "0");
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`admin-workspace admin--scoped admin--settings${
        focus ? " admin--focus" : ""
      }`}
    >
      <nav className="admin-subtabs" aria-label="Administration">
        {ADMIN_TABS.slice(0, 4).map((tab) => (
          <button
            key={tab.path}
            type="button"
            className="admin-subtab"
            onClick={() => navigate(tab.path)}
          >
            {tab.label}
          </button>
        ))}
        <span className="admin-subtab admin-subtab--current" aria-current="page">Settings</span>
        {ADMIN_TABS.slice(4).map((tab) => (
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
        <Button aria-pressed={focus} title="Collapse secondary panels and keep the settings form in view" onClick={() => setFocusPersisted(!focus)}>{focus ? "Exit focus" : "Focus"}</Button>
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
                "molecule.admin.settings.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="admin-fold-summary">
          How Settings works — stored values, proposals, and updates
        </summary>
        <div className="admin-guide-body">
          <p>
            The engine stores only three settings here: the
            instance name, the log level, and audit
            retention. Every other field on these tabs is a
            proposal the engine does not store yet — it is
            labelled as such and is never sent when saving,
            so changing one changes nothing until the engine
            learns to store it. Theme is controlled from the
            shell, not here.
          </p>
          <p>
            The Updates subtab is the self-update path and
            is Admin-only. There is no background auto-check:
            an Admin checks on demand, reviews the exact
            candidate commit, and approves that commit —
            approval is never issued silently or reused.
          </p>
          <p>
            A failed refresh keeps each source's last-good
            data labelled stale, and saving is paused on
            stale settings so a stale form cannot overwrite
            newer engine values; a failed first load is
            unavailable — never the built-in defaults
            presented as engine values.
          </p>
        </div>
      </details>
      <SettingsFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </SettingsFocusContext.Provider>
    </div>
  );
}

export function SettingsStaleBanner({
  stale,
}: {
  stale: Array<{ label: string; since: string }>;
}) {
  if (stale.length === 0) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the latest refresh failed for{" "}
      {stale.map((s) => `${s.label} (last successful load ${s.since})`).join(", ")}.
      The values below may no longer be current, so saving is
      paused until a refresh succeeds.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages
 *  are never rendered for settings/status. */
export function safeSettingsError(
  error: ApiError | undefined | null,
): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "VALIDATION_FAILED"
        ? "The engine rejected the settings as invalid"
        : code === "CONFLICT"
          ? "The settings changed underneath this request"
          : "The settings request could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
