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
 * Service Health workspace (#73): Administration shell
 * (`.admin--scoped admin--health`), macOS-clean,
 * status/metadata-first.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, known-service cards, readings explainer);
 * reported health, backend-unavailable warnings, restart
 * action, errors, stale and permission explanations are
 * never hidden. Expanding a collapsed fold exits focus and
 * restores prior state.
 *
 * Honesty: configured is not running — the TACACS+ and
 * RADIUS protocol servers are not implemented, however
 * they are configured. A missing health entry is unknown,
 * never healthy or proven not configured. lastCheckedAt
 * is when the health response was constructed, not a
 * probe time or uptime. A failed refresh keeps each
 * source's last-good data labelled stale; a failed first
 * load is unavailable, never empty or zero. Unknown
 * states stay unknown. Raw engine error messages are
 * never rendered.
 */

const HealthFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function HealthSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(HealthFocusContext);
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
  { path: "/app/approvals", label: "Approvals" },
  { path: "/app/settings", label: "Settings" },
  { path: "/app/profile", label: "Profile & API Tokens" },
  { path: "/app/help", label: "Help & Shortcuts" },
];

export function HealthWorkspace({ children }: { children: ReactNode }) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.admin.health.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: reported health leads.
      return localStorage.getItem("molecule.admin.health.guide.v1") === "1";
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem("molecule.admin.health.focus.v1", next ? "1" : "0");
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`admin-workspace admin--scoped admin--health${
        focus ? " admin--focus" : ""
      }`}
    >
      <nav className="admin-subtabs" aria-label="Administration">
        {ADMIN_TABS.slice(0, 2).map((tab) => (
          <button
            key={tab.path}
            type="button"
            className="admin-subtab"
            onClick={() => navigate(tab.path)}
          >
            {tab.label}
          </button>
        ))}
        <span className="admin-subtab admin-subtab--current" aria-current="page">Service Health</span>
        {ADMIN_TABS.slice(2).map((tab) => (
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
        <Button aria-pressed={focus} title="Collapse secondary panels and keep reported health in view" onClick={() => setFocusPersisted(!focus)}>{focus ? "Exit focus" : "Focus"}</Button>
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
                "molecule.admin.health.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="admin-fold-summary">
          How Service Health works — configured is not running
        </summary>
        <div className="admin-guide-body">
          <p>
            These are the health entries the engine reports,
            shown as reported. Configured is not running:
            the TACACS+ and RADIUS protocol servers are not
            implemented in this build, however they are
            configured — configuration and client registry
            only, no live requests are answered.
          </p>
          <p>
            A service with no health entry is unknown — not
            healthy, and not proven not configured. The
            “last check” time is when the health response
            was constructed, not a probe time, uptime, or
            proof the service was exercised. Restart engine
            is the only lifecycle action here; per-service
            restart and stop are not managed by this UI.
          </p>
          <p>
            A failed refresh keeps each source's last-good
            data labelled stale; a failed first load is
            unavailable — never an empty list or a zero
            count. Unknown states stay unknown, never
            guessed.
          </p>
        </div>
      </details>
      <HealthFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </HealthFocusContext.Provider>
    </div>
  );
}

export function HealthStaleBanner({
  stale,
}: {
  stale: Array<{ label: string; since: string }>;
}) {
  if (stale.length === 0) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the latest refresh failed for{" "}
      {stale.map((s) => `${s.label} (last successful load ${s.since})`).join(", ")}.
      The data below may no longer be current.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages
 *  (which may carry record detail) are never rendered. */
export function safeHealthError(
  error: ApiError | undefined | null,
): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "VALIDATION_FAILED"
        ? "The engine rejected the request as invalid"
        : code === "CONFLICT"
          ? "The health record changed underneath this request"
          : "The health request could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
