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
 * ITSM CMDB workspace (#56): CI ledger + CI detail in one
 * scoped shell (`.itsm--scoped itsm--cmdb`), macOS-clean,
 * list-first (D-04) — no relationship graph, no discovery,
 * no live probing: recorded state only.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, ledger-scope/provenance panels); the ledger,
 * selected CI, lifecycle actions, errors, stale and
 * permission explanations are never hidden. Expanding a
 * collapsed fold exits focus and restores prior fold state.
 *
 * Honesty: lifecycle (administrative state) and status
 * (observed condition) are separate; a CI never confirmed
 * is unknown, never operational. The engine list returns
 * at most 200 CIs and reports no global total, so the
 * loaded count is not a total. A failed refresh keeps
 * last-good rows labelled stale; a first-load failure is
 * unavailable, never an empty CMDB or a zero count. Raw
 * engine error messages are never rendered.
 */

const CmdbFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function CmdbSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(CmdbFocusContext);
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

export function CmdbWorkspace({
  view,
  children,
}: {
  view: "ledger" | "detail" | "new";
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.itsm.cmdb.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the ledger/detail leads, guide is one click away.
      return localStorage.getItem("molecule.itsm.cmdb.guide.v1") === "1";
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem(
        "molecule.itsm.cmdb.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--cmdb itsm--cmdb-${view}${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM CMDB">
        <button
          type="button"
          className="itsm-subtab"
          aria-current={view === "ledger" ? "page" : undefined}
          onClick={() => {
            if (view !== "ledger") navigate("/app/cmdb");
          }}
        >
          CMDB
        </button>
        {view === "detail" ? (
          <span className="itsm-subtab itsm-subtab--current" aria-current="page">
            Configuration item
          </span>
        ) : null}
        {view === "new" ? (
          <span className="itsm-subtab itsm-subtab--current" aria-current="page">
            New CI
          </span>
        ) : null}
        <span className="itsm-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the ledger or CI in view"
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
                "molecule.itsm.cmdb.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How the CMDB works — recorded state only, unknown is never operational, stale stays labelled
        </summary>
        <div className="itsm-guide-body">
          <p>
            The CMDB is the inventory of what exists, what it depends on,
            and what state it is in — recorded state only. There is no
            discovery and no live probing, and relationships are lists,
            not a graph (D-04). Lifecycle (administrative state) and
            status (observed condition) are separate: a CI can be Active
            and Down. A CI whose state has never been confirmed is
            unknown, never operational — operational requires a
            confirmation event.
          </p>
          <p>
            The ledger loads at most 200 CIs and the engine reports no
            global total, so the loaded count is not a total; search,
            filters and sorting cover loaded rows only. A failed refresh
            keeps the last successful rows labelled stale — never
            presented as current, and never as an empty CMDB.
            Design-preview rows are labelled preview data.
          </p>
        </div>
      </details>
      <CmdbFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </CmdbFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function useCmdbLoad() {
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

export function CmdbStaleBanner({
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
export function safeCmdbError(error: ApiError | undefined | null): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "CONFLICT"
        ? "Conflict — the CI changed since it was loaded; reload and retry"
        : code === "VALIDATION_FAILED"
          ? "The engine rejected the input as invalid"
          : "The CMDB action could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
