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
 * ITSM Problems workspace (#53): root-cause investigation ledger + problem detail
 * in one scoped shell (`.itsm--scoped itsm--problems`), macOS-clean,
 * no invented KPI dashboard. The ledger is primary; detail keeps
 * root cause, known error, linked evidence and timeline in view.
 *
 * Focus is a reversible overlay collapsing only secondary folds
 * (guide, ledger-scope/configuration-item panels); the ledger,
 * selected problem, lifecycle actions, errors, stale and
 * permission explanations are never hidden. Expanding a collapsed
 * fold exits focus and restores the exact prior fold state.
 *
 * Honesty: the engine list returns at most 200 records and no
 * global total, so the ledger says how many are loaded and that
 * the total is unknown — search/filters/sort apply to loaded rows
 * only. Problems have no priority and no SLA (review cadence is
 * not an SLA). A failed refresh keeps last-good rows labelled
 * stale; a first-load failure is unavailable, never an empty
 * ledger or a zero count. Unknown lifecycle/cause values stay
 * unknown. Raw engine error messages are never rendered.
 */

const ProblemsFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function ProblemsSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(ProblemsFocusContext);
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

export function ProblemsWorkspace({
  view,
  children,
}: {
  view: "ledger" | "detail";
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.itsm.problems.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the ledger/detail leads, guide is one click away.
      return localStorage.getItem("molecule.itsm.problems.guide.v1") === "1";
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem(
        "molecule.itsm.problems.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--problems itsm--problems-${view}${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM Problems">
        <button
          type="button"
          className="itsm-subtab"
          aria-current={view === "ledger" ? "page" : undefined}
          onClick={() => {
            if (view !== "ledger") navigate("/app/problems");
          }}
        >
          Problems
        </button>
        {view === "detail" ? (
          <span className="itsm-subtab itsm-subtab--current" aria-current="page">
            Problem detail
          </span>
        ) : null}
        <span className="itsm-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the ledger or problem in view"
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
                "molecule.itsm.problems.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How Problems work — root cause, known error, loaded-rows scope, stale stays labelled
        </summary>
        <div className="itsm-guide-body">
          <p>
            Problems are native records in the Molecule ITSM engine for the
            underlying cause of one or more incidents; resolving a problem
            never auto-closes its incidents. Root Cause Identified, Known
            Error and Resolved are dedicated engine operations, not generic
            transitions, and lifecycle moves are version-checked. Problems
            have no priority and no SLA — the review cadence is a review
            rhythm, not a service-level clock.
          </p>
          <p>
            The ledger loads at most 200 records and the engine reports no
            global total, so search, filters and sorting cover loaded rows
            only and are labelled so. A failed refresh keeps the last
            successful rows labelled stale — never presented as current, and
            never as an empty ledger. Design-preview rows are labelled
            preview data.
          </p>
        </div>
      </details>
      <ProblemsFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </ProblemsFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function useProblemsLoad() {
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

export function ProblemsStaleBanner({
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
export function safeProblemError(error: ApiError | undefined | null): string {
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
