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
 * ITSM Incidents workspace (#52): triage ledger + incident detail
 * in one scoped shell (`.itsm--scoped itsm--incidents`), macOS-clean,
 * no invented KPI dashboard. The ledger is primary; detail keeps
 * summary, ownership, SLA and timeline in view.
 *
 * Focus is a reversible overlay collapsing only secondary folds
 * (guide, provenance/attachments/custom-field panels); the ledger,
 * selected incident, lifecycle actions, errors, stale and
 * permission explanations are never hidden. Expanding a collapsed
 * fold exits focus and restores the exact prior fold state.
 *
 * Honesty: the list loads the latest 100 records and shows the
 * engine total — search/filters/sort apply to loaded rows only and
 * are labelled so. A failed refresh keeps last-good rows labelled
 * stale; a first-load failure is unavailable, never an empty
 * ledger or a zero count. Unknown lifecycle/priority values stay
 * unknown. Raw engine error messages are never rendered.
 */

const IncidentsFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function IncidentsSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(IncidentsFocusContext);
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

export function IncidentsWorkspace({
  view,
  children,
}: {
  view: "ledger" | "detail";
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.itsm.incidents.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the ledger/detail leads, guide is one click away.
      return localStorage.getItem("molecule.itsm.incidents.guide.v1") === "1";
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem(
        "molecule.itsm.incidents.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--incidents itsm--incidents-${view}${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM Incidents">
        <button
          type="button"
          className="itsm-subtab"
          aria-current={view === "ledger" ? "page" : undefined}
          onClick={() => {
            if (view !== "ledger") navigate("/app/incidents");
          }}
        >
          Incidents
        </button>
        {view === "detail" ? (
          <span className="itsm-subtab itsm-subtab--current" aria-current="page">
            Incident detail
          </span>
        ) : null}
        <span className="itsm-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the ledger or incident in view"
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
                "molecule.itsm.incidents.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How Incidents work — engine records, loaded-rows scope, stale stays labelled
        </summary>
        <div className="itsm-guide-body">
          <p>
            Incidents are native records in the Molecule ITSM engine; priority is
            derived by the engine from impact × urgency and lifecycle moves are
            version-checked, so a conflicting edit is refused rather than
            overwritten. Attachments are references/metadata only — no file
            content is stored here.
          </p>
          <p>
            The ledger loads the latest 100 records and shows the engine total;
            search, filters and sorting cover loaded rows only. A failed refresh
            keeps the last successful rows labelled stale — never presented as
            current, and never as an empty ledger. Design-preview rows are
            labelled preview data.
          </p>
        </div>
      </details>
      <IncidentsFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </IncidentsFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function useIncidentsLoad() {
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

export function IncidentsStaleBanner({
  staleSince,
}: {
  staleSince: string | null;
}) {
  if (!staleSince) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the last successful load was {staleSince} and the latest
      refresh failed. What is shown may no longer be current.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages (which may
 *  carry record detail) are never rendered. */
export function safeIncidentError(error: ApiError | undefined | null): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "CONFLICT"
        ? "Conflict — the record changed since it was loaded; reload and retry"
        : code === "VALIDATION_FAILED"
            ? "The engine rejected the input as invalid"
            : "The request could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
