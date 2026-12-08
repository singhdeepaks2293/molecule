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
 * ITSM Requests workspace (#54): service-request ledger + request
 * detail in one scoped shell (`.itsm--scoped itsm--requests`),
 * macOS-clean, no invented KPI dashboard. The ledger is primary;
 * detail keeps lifecycle, approval, fulfilment tasks and SLA in
 * view.
 *
 * Focus is a reversible overlay collapsing only secondary folds
 * (guide, ledger-scope/requested-fields panels); the ledger,
 * selected request, lifecycle actions, errors, stale and
 * permission explanations are never hidden. Expanding a collapsed
 * fold exits focus and restores the exact prior fold state.
 *
 * Honesty: the engine list returns at most 200 records and no
 * global total, so the ledger says how many are loaded and that
 * the total is unknown — search/filters/sort apply to loaded rows
 * only. The requested-by date is not the SLA due date, and an
 * uncatalogued request has no catalog item — neither is invented.
 * A failed refresh keeps last-good rows labelled stale; a
 * first-load failure is unavailable, never an empty ledger or a
 * zero count. Unknown lifecycle values stay unknown. Raw engine
 * error messages are never rendered.
 */

const RequestsFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function RequestsSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(RequestsFocusContext);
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

export function RequestsWorkspace({
  view,
  children,
}: {
  view: "ledger" | "detail";
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.itsm.requests.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the ledger/detail leads, guide is one click away.
      return localStorage.getItem("molecule.itsm.requests.guide.v1") === "1";
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem(
        "molecule.itsm.requests.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--requests itsm--requests-${view}${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM Requests">
        <button
          type="button"
          className="itsm-subtab"
          aria-current={view === "ledger" ? "page" : undefined}
          onClick={() => {
            if (view !== "ledger") navigate("/app/requests");
          }}
        >
          Requests
        </button>
        {view === "detail" ? (
          <span className="itsm-subtab itsm-subtab--current" aria-current="page">
            Request detail
          </span>
        ) : null}
        <span className="itsm-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the ledger or request in view"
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
                "molecule.itsm.requests.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How Requests work — catalog, approval, fulfilment, loaded-rows scope, stale stays labelled
        </summary>
        <div className="itsm-guide-body">
          <p>
            Requests are native records in the Molecule ITSM engine for
            something asked for — information, access, a standard service.
            Catalog orders carry the item&apos;s form and fulfilment
            checklist; an uncatalogued request has no catalog item and is
            reported as such so the catalog can grow from demand. Approval
            is a dedicated engine decision — approved and rejected are
            never direct transitions — and fulfilment requires every
            non-skipped task done. The requested-by date is the
            requester&apos;s date, distinct from the SLA due date.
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
      <RequestsFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </RequestsFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function useRequestsLoad() {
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

export function RequestsStaleBanner({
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
export function safeRequestError(error: ApiError | undefined | null): string {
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
