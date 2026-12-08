import {
  createContext,
  useContext,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Button } from "../components/primitives";
import type { ApiError } from "../../shared/ipc";

/**
 * ITSM SLA workspace (#58): Policies / Calendars & holidays /
 * Breach history as peer subtabs in one scoped shell
 * (`.itsm--scoped itsm--sla`), macOS-clean, no invented KPI
 * dashboard. Policies and calendars are configuration; breach
 * history is recorded evaluation state, not a live clock.
 *
 * Focus is a reversible overlay collapsing only secondary folds
 * (guide, scope panels); the active subtab, policies, calendars,
 * breach rows, actions, errors, stale and permission explanations
 * are never hidden. Expanding a collapsed fold exits focus and
 * restores the exact prior fold state.
 *
 * Honesty: breach history loads at most the latest 200 breached
 * evaluations and the engine reports no global total, so counts
 * cover loaded rows only and the total is unknown. Deadlines are
 * computed by the engine in the calendar timezone; the renderer
 * never computes SLA state from its own clock. Evaluating a record
 * writes deadlines and may emit warning/breach events, so human
 * callers need itsm.sla:manage — itsm.sla:read alone cannot
 * evaluate. A failed refresh keeps last-good data labelled stale;
 * a first-load failure is unavailable, never empty or zero.
 * Unknown evaluation states stay unknown. Raw engine error
 * messages are never rendered.
 */

export type SlaView = "policies" | "calendars" | "breaches";

const SlaFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function SlaSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(SlaFocusContext);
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

export function SlaWorkspace({
  view,
  onViewChange,
  breachCount,
  children,
}: {
  view: SlaView;
  onViewChange: (view: SlaView) => void;
  /** Loaded breached rows, or null until a successful load. */
  breachCount: number | null;
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.itsm.sla.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the active subtab leads, guide is one click away.
      return localStorage.getItem("molecule.itsm.sla.guide.v1") === "1";
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem("molecule.itsm.sla.focus.v1", next ? "1" : "0");
    } catch {
      /* session only */
    }
  };
  const subtabs: Array<{ id: SlaView; label: string }> = [
    { id: "policies", label: "Policies" },
    { id: "calendars", label: "Calendars & holidays" },
    {
      id: "breaches",
      label:
        breachCount === null
          ? "Breach history"
          : `Breach history (${breachCount} loaded)`,
    },
  ];
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--sla itsm--sla-${view}${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM SLA">
        {subtabs.map((t) => (
          <button
            key={t.id}
            type="button"
            className="itsm-subtab"
            aria-current={view === t.id ? "page" : undefined}
            onClick={() => onViewChange(t.id)}
          >
            {t.label}
          </button>
        ))}
        <span className="itsm-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the active SLA view in view"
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
                "molecule.itsm.sla.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How SLA works — engine clock, loaded-rows scope, stale stays labelled
        </summary>
        <div className="itsm-guide-body">
          <p>
            Policies bind a record type, targets per priority and a
            calendar; deadlines are computed by the engine in the calendar
            timezone and stored as UTC — the engine&apos;s clock is the only
            clock, and this page never derives breach state from your
            browser clock. A record outside every policy&apos;s scope has no
            SLA and no deadlines. A breach is a recorded event, and it never
            auto-closes a record.
          </p>
          <p>
            Evaluating a record is a write: it stores deadlines and may emit
            warning, breach or met events, so it requires the
            itsm.sla:manage permission for human callers — read access alone
            cannot evaluate. Breach history loads at most the latest 200
            breached evaluations with no global total, so search, filters
            and sorting cover loaded rows only. A failed refresh keeps the
            last successful data labelled stale — never presented as
            current, and never as empty. Design-preview rows are labelled
            preview data.
          </p>
        </div>
      </details>
      <SlaFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </SlaFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function useSlaLoad() {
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

export function SlaStaleBanner({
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
export function safeSlaError(error: ApiError | undefined | null): string {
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
