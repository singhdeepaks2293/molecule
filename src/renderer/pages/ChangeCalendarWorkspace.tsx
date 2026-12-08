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
 * ITSM Change Calendar workspace (#61): scheduled changes,
 * maintenance/blackout/freeze entries, approval deadlines and
 * engine-reported conflicts in one scoped shell
 * (`.itsm--scoped itsm--change-calendar`), macOS-clean,
 * calendar-first.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, calendar-scope panel); the calendar grid,
 * conflicts, add-entry action, errors, stale and permission
 * explanations are never hidden. Expanding a collapsed fold
 * exits focus and restores prior fold state.
 *
 * Honesty: the calendar is a view over what the engine
 * reports for the requested range — it never invents an
 * entry. The engine reports no CAB schedule, so none is
 * shown; approval deadlines are derived only from a pending
 * approval's recorded expiry; unscheduled changes do not
 * appear and their absence is not a claim that none exist.
 * Unknown change type/state/conflict kind stays unknown.
 * A failed refresh keeps the last successful calendar
 * labelled stale, and entries for a newly requested range
 * are unknown — never an empty range. A first-load failure
 * is unavailable, never zero entries. Raw engine error
 * messages are never rendered.
 */

const ChangeCalendarFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function ChangeCalendarSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(ChangeCalendarFocusContext);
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

export function ChangeCalendarWorkspace({
  children,
}: {
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return (
        localStorage.getItem("molecule.itsm.changeCalendar.focus.v1") ===
        "1"
      );
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the calendar leads, guide is one click away.
      return (
        localStorage.getItem("molecule.itsm.changeCalendar.guide.v1") ===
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
        "molecule.itsm.changeCalendar.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--change-calendar${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM Change Calendar">
        <button
          type="button"
          className="itsm-subtab"
          onClick={() => navigate("/app/changes")}
        >
          Changes
        </button>
        <span className="itsm-subtab itsm-subtab--current" aria-current="page">
          Change Calendar
        </span>
        <span className="itsm-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the calendar in view"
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
                "molecule.itsm.changeCalendar.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How the Change Calendar works — engine entries only, no CAB schedule, stale stays labelled
        </summary>
        <div className="itsm-guide-body">
          <p>
            The calendar shows only what the engine reports for the
            requested range: changes with a scheduled window,
            maintenance, blackout and freeze entries, conflicts the
            engine reports, and approval deadlines derived from a
            pending approval's recorded expiry. The engine reports
            no CAB schedule, so none is shown, and unscheduled
            changes do not appear — their absence here is not a
            claim that none exist.
          </p>
          <p>
            A failed refresh keeps the last successful calendar
            labelled stale; entries for a newly requested range are
            then unknown, never presented as an empty range.
            Design-preview rows are labelled preview data.
          </p>
        </div>
      </details>
      <ChangeCalendarFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </ChangeCalendarFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function useChangeCalendarLoad() {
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

export function ChangeCalendarStaleBanner({
  staleSince,
}: {
  staleSince: string | null;
}) {
  if (!staleSince) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the last successful load was {staleSince} and the latest
      refresh failed. Entries for the requested range are unknown and may
      no longer be current; an empty-looking range is not a claim that
      nothing is scheduled.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages (which may
 *  carry record detail) are never rendered. */
export function safeChangeCalendarError(
  error: ApiError | undefined | null,
): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "CONFLICT"
        ? "Conflict — the calendar changed since it was loaded; reload and retry"
        : code === "VALIDATION_FAILED"
          ? "The engine rejected the input as invalid"
          : "The calendar action could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
