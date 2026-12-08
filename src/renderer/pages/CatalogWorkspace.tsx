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
 * ITSM Service Catalog workspace (#55): catalog ledger + item
 * detail in one scoped shell (`.itsm--scoped itsm--catalog`),
 * macOS-clean, no invented marketplace. The ledger is primary;
 * detail keeps ordering, approval, fulfilment and the request
 * form in view.
 *
 * Focus is a reversible overlay collapsing only secondary folds
 * (guide, ledger-scope/ownership panels); the ledger, selected
 * item, order/edit actions, errors, stale and permission
 * explanations are never hidden. Expanding a collapsed fold
 * exits focus and restores the exact prior fold state.
 *
 * Honesty: items are versioned — editing creates a new version
 * and in-flight requests keep the version they started with.
 * The engine list returns the latest version of each item
 * visible to the caller's roles (inactive included here);
 * items not visible to your roles are neither shown nor
 * counted, so the loaded count is not a global total. An
 * inactive item cannot be ordered, but existing requests keep
 * their link. Expected duration and cost are informational,
 * not an SLA or billing. A failed refresh keeps last-good
 * rows labelled stale; a first-load failure is unavailable,
 * never an empty catalog or a zero count. Raw engine error
 * messages and raw rule JSON are never rendered.
 */

const CatalogFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function CatalogSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(CatalogFocusContext);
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

export function CatalogWorkspace({
  view,
  children,
}: {
  view: "ledger" | "detail" | "new";
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.itsm.catalog.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the ledger/detail leads, guide is one click away.
      return localStorage.getItem("molecule.itsm.catalog.guide.v1") === "1";
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem(
        "molecule.itsm.catalog.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--catalog itsm--catalog-${view}${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM Service Catalog">
        <button
          type="button"
          className="itsm-subtab"
          aria-current={view === "ledger" ? "page" : undefined}
          onClick={() => {
            if (view !== "ledger") navigate("/app/catalog");
          }}
        >
          Service catalog
        </button>
        {view === "detail" ? (
          <span className="itsm-subtab itsm-subtab--current" aria-current="page">
            Catalog item
          </span>
        ) : null}
        {view === "new" ? (
          <span className="itsm-subtab itsm-subtab--current" aria-current="page">
            New catalog item
          </span>
        ) : null}
        <span className="itsm-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the ledger or item in view"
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
                "molecule.itsm.catalog.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How the Service Catalog works — versioned items, visibility, inactive cannot be ordered, stale stays labelled
        </summary>
        <div className="itsm-guide-body">
          <p>
            Each catalog item defines what the requester is asked, what
            approval it needs, and how it is fulfilled. Items are
            versioned: editing creates a new version and in-flight
            requests keep the version they started with. Ordering creates
            a service request linked to the item version shown. An
            inactive item cannot be ordered, but existing requests keep
            their link and version.
          </p>
          <p>
            The ledger shows the latest version of each item visible to
            your roles, inactive items included; items not visible to
            your roles are neither shown nor counted, so the loaded count
            is not a global total. Expected duration and cost are
            informational only — not an SLA and not billing. A failed
            refresh keeps the last successful rows labelled stale — never
            presented as current, and never as an empty catalog.
            Design-preview rows are labelled preview data.
          </p>
        </div>
      </details>
      <CatalogFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </CatalogFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function useCatalogLoad() {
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

export function CatalogStaleBanner({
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
export function safeCatalogError(error: ApiError | undefined | null): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "CONFLICT"
        ? "Conflict — the item changed since it was loaded; reload and retry"
        : code === "VALIDATION_FAILED"
          ? "The engine rejected the input as invalid"
          : "The catalog action could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
