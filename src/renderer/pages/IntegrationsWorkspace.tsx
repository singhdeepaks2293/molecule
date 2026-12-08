import {
  createContext,
  useContext,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Button } from "../components/primitives";
import { navigate } from "../lib/router";
import type { ApiError } from "../../shared/ipc";
/**
 * ITSM Integrations workspace (#67): external adapters,
 * instances, mappings, sync and manual review in one
 * scoped shell (`.itsm--scoped itsm--integrations`),
 * macOS-clean, ledger-first.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, capabilities, mappings, sync runs,
 * correlations, definitions); the instance ledger,
 * selected instance, actions, errors, stale and
 * permission explanations are never hidden. Expanding a
 * collapsed fold exits focus and restores prior state.
 *
 * Honesty: configured is not verified against a live
 * tenant; supported_untested is not supported_verified.
 * Unknown health stays unknown, never healthy. Sync
 * runs shown are the latest 10 only. A failed refresh
 * keeps last-good data labelled stale; a failed review
 * or health source is unavailable, never an empty queue
 * or zero. Credential references and raw engine error
 * messages are never rendered.
 */

const IntegrationsFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function IntegrationsSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(IntegrationsFocusContext);
  const [open, setOpen] = useState(defaultOpen);
  return (
    <details
      className="itsm-secondary itsm-fold"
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
      <summary className="itsm-fold-summary">{title}</summary>
      <div className="itsm-secondary-body">{children}</div>
    </details>
  );
}

export function IntegrationsWorkspace({
  children,
}: {
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return (
        localStorage.getItem("molecule.itsm.integrations.focus.v1") ===
        "1"
      );
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the ledger leads, guide is one click away.
      return (
        localStorage.getItem("molecule.itsm.integrations.guide.v1") ===
        "1"
      );
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem(
        "molecule.itsm.integrations.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--integrations${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM Integrations">
        <button
          type="button"
          className="itsm-subtab"
          onClick={() => navigate("/app/incidents")}
        >
          Incidents
        </button>
        <span className="itsm-subtab itsm-subtab--current" aria-current="page">
          Integrations
        </span>
        <span className="itsm-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the instance ledger in view"
          onClick={() => setFocusPersisted(!focus)}
        >
          {focus ? "Exit focus" : "Focus"}
        </Button>
      </nav>
      <details
        className="itsm-guide itsm-fold"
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
                "molecule.itsm.integrations.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How Integrations work — configured is not live-verified, sync runs are latest 10</summary>
        <div className="itsm-guide-body">
          <p>
            An instance being configured, or an adapter
            capability reading supported_untested, is not
            proof it works against a live tenant — only a
            recorded connection test or discovery probe
            against that instance is evidence, and a failed
            test is never reported as verified.
          </p>
          <p>
            Imported records are external-owned read-only
            mirrors until a mapping direction is declared;
            nothing in manual review is auto-resolved.
            Sync runs shown are the latest 10 only. A
            failed refresh keeps last-good data labelled
            stale, and a failed review or health source is
            unavailable — never an empty queue or zero.
            Design-preview rows are labelled preview data.
          </p>
        </div>
      </details>
      <IntegrationsFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </IntegrationsFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function useIntegrationsLoad() {
  const seq = useRef(0);
  const loadedAt = useRef<string | null>(null);
  const [staleSince, setStaleSince] = useState<string | null>(null);
  return useMemo(
    () => ({
      staleSince,
      begin: () => ++seq.current,
      succeed: (ticket: number) => {
        if (ticket !== seq.current) return false;
        loadedAt.current = new Date().toLocaleString();
        setStaleSince(null);
        return true;
      },
      /** True when stale data should be kept (a prior load succeeded). */
      fail: (ticket: number) => {
        if (ticket !== seq.current) return true;
        if (!loadedAt.current) return false;
        setStaleSince(loadedAt.current);
        return true;
      },
    }),
    [staleSince],
  );
}

export function IntegrationsStaleBanner({
  staleSince,
}: {
  staleSince: string | null;
}) {
  if (!staleSince) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the last successful load was {staleSince} and the latest
      refresh failed. The integrations below may no longer be current; an
      empty-looking ledger is not a claim that no instances exist.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages (which may
 *  carry record detail) are never rendered. */
export function safeIntegrationError(
  error: ApiError | undefined | null,
): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "CONFLICT"
        ? "Conflict — reload and retry"
        : code === "VALIDATION_FAILED"
          ? "The engine rejected the input as invalid"
          : "The integration action could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
