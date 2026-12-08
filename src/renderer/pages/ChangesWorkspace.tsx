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
 * ITSM Changes workspace (#59): change ledger + change
 * detail in one scoped shell (`.itsm--scoped itsm--changes`),
 * macOS-clean, ledger-first. Calendar (#61) and Templates
 * (#62) are separate tabs and are not folded in here.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, ledger-scope/details panels); the ledger,
 * selected change, lifecycle/approval/execution/verification
 * actions, errors, stale and permission explanations are
 * never hidden. Expanding a collapsed fold exits focus and
 * restores prior fold state.
 *
 * Honesty: lifecycle, approval, execution and verification
 * are four separate engine states, never one status —
 * approved is not executed, executed is not verified, and a
 * policy violation is never presented as approved execution.
 * Unknown lifecycle/approval/execution/verification/risk
 * stays unknown, never approved/executed/verified/low. The
 * engine reports a global total; the ledger loads the
 * latest 100, so search/filters/sorting cover loaded rows
 * only. A failed refresh keeps last-good rows labelled
 * stale; a first-load failure is unavailable, never an
 * empty ledger or a zero count. Raw engine error messages
 * are never rendered.
 */

const ChangesFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function ChangesSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(ChangesFocusContext);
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

export function ChangesWorkspace({
  view,
  children,
}: {
  view: "ledger" | "detail";
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.itsm.changes.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the ledger/detail leads, guide is one click away.
      return localStorage.getItem("molecule.itsm.changes.guide.v1") === "1";
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem(
        "molecule.itsm.changes.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--changes itsm--changes-${view}${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM Changes">
        <button
          type="button"
          className="itsm-subtab"
          aria-current={view === "ledger" ? "page" : undefined}
          onClick={() => {
            if (view !== "ledger") navigate("/app/changes");
          }}
        >
          Changes
        </button>
        {view === "detail" ? (
          <span className="itsm-subtab itsm-subtab--current" aria-current="page">
            Change
          </span>
        ) : null}
        <span className="itsm-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the ledger or change in view"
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
                "molecule.itsm.changes.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How Changes works — four separate states, approved is not executed, stale stays labelled
        </summary>
        <div className="itsm-guide-body">
          <p>
            Lifecycle, approval, execution and verification are four
            separate engine states and are never collapsed into one
            status: an approved change has not executed, an executed
            change has not been verified, and an execution recorded
            as a policy violation is never presented as approved.
            Separation of duties is engine-enforced — the requester
            cannot approve their own change.
          </p>
          <p>
            The engine reports a global total and the ledger loads
            the latest 100 changes, so search, filters and sorting
            cover loaded rows only. A failed refresh keeps the last
            successful rows labelled stale — never presented as
            current, and never as an empty ledger. Design-preview
            rows are labelled preview data.
          </p>
        </div>
      </details>
      <ChangesFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </ChangesFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function useChangesLoad() {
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

export function ChangesStaleBanner({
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
export function safeChangeError(error: ApiError | undefined | null): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "CONFLICT"
        ? "Conflict — the change changed since it was loaded; reload and retry"
        : code === "VALIDATION_FAILED"
          ? "The engine rejected the input as invalid"
          : "The change action could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
