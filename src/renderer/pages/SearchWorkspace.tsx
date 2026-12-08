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
 * Intelligence Search workspace (#68): permission-filtered
 * ranked search in one scoped shell
 * (`.intelligence--scoped intelligence--search`),
 * macOS-clean, results-first.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, advanced filters); the query box, results,
 * provider/degraded/lag notices, errors, stale and
 * permission explanations are never hidden. Expanding a
 * collapsed fold exits focus and restores prior state.
 *
 * Honesty: results are limited to records the caller may
 * read, so an empty page is not proof no matching record
 * exists. Total is the engine-reported match count for
 * the applied query/filters; pages hold 25. A degraded
 * index or lag means results may be stale, never current.
 * A failed refresh keeps last-good results labelled
 * stale; a failed first search is unavailable, never
 * "no results" or zero. Raw engine error messages are
 * never rendered.
 */

const SearchFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function SearchSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(SearchFocusContext);
  const [open, setOpen] = useState(defaultOpen);
  return (
    <details
      className="intelligence-secondary intelligence-fold"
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
      <summary className="intelligence-fold-summary">{title}</summary>
      <div className="intelligence-secondary-body">{children}</div>
    </details>
  );
}

export function SearchWorkspace({ children }: { children: ReactNode }) {
  const [focus, setFocus] = useState(() => {
    try {
      return (
        localStorage.getItem("molecule.intelligence.search.focus.v1") ===
        "1"
      );
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the query and results lead.
      return (
        localStorage.getItem("molecule.intelligence.search.guide.v1") ===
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
        "molecule.intelligence.search.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`intelligence-workspace intelligence--scoped intelligence--search${
        focus ? " intelligence--focus" : ""
      }`}
    >
      <nav className="intelligence-subtabs" aria-label="Intelligence">
        <span
          className="intelligence-subtab intelligence-subtab--current"
          aria-current="page"
        >
          Search
        </span>
        <button
          type="button"
          className="intelligence-subtab"
          onClick={() => navigate("/app/search/status")}
        >
          Search Index
        </button>
        <button
          type="button"
          className="intelligence-subtab"
          onClick={() => navigate("/app/intelligence")}
        >
          Decision Intelligence
        </button>
        <span className="intelligence-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the query and results in view"
          onClick={() => setFocusPersisted(!focus)}
        >
          {focus ? "Exit focus" : "Focus"}
        </Button>
      </nav>
      <details
        className="intelligence-guide intelligence-fold"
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
                "molecule.intelligence.search.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="intelligence-fold-summary">
          How Search works — permission-filtered, degraded or lagging
          index means results may be stale
        </summary>
        <div className="intelligence-guide-body">
          <p>
            Results are ranked by relevance and limited to records you
            are allowed to read — an empty page is not proof that no
            matching record exists. The total is the engine-reported
            match count for the applied query and filters; each page
            holds 25 results.
          </p>
          <p>
            When the index is degraded or behind, results may be stale
            and are labelled as such. A failed refresh keeps the
            last-good results labelled stale, and a failed first
            search is unavailable — never “no results” or zero.
            Search terms are sent to the search engine only; they are
            never stored.
          </p>
        </div>
      </details>
      <SearchFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </SearchFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful search
 *  keeps last-good results labelled stale; superseded
 *  responses never overwrite newer results. */
export function useSearchLoad() {
  const seq = useRef(0);
  const loadedAt = useRef<string | null>(null);
  const [staleSince, setStaleSince] = useState<string | null>(null);
  const [hasLoaded, setHasLoaded] = useState(false);
  return useMemo(
    () => ({
      staleSince,
      hasLoaded,
      begin: () => ++seq.current,
      isCurrent: (ticket: number) => ticket === seq.current,
      succeed: (ticket: number) => {
        if (ticket !== seq.current) return false;
        loadedAt.current = new Date().toLocaleString();
        setHasLoaded(true);
        setStaleSince(null);
        return true;
      },
      /** True when stale results should be kept. */
      fail: (ticket: number) => {
        if (ticket !== seq.current) return true;
        if (!loadedAt.current) return false;
        setStaleSince(loadedAt.current);
        return true;
      },
      reset: () => {
        seq.current++;
        loadedAt.current = null;
        setHasLoaded(false);
        setStaleSince(null);
      },
    }),
    [staleSince, hasLoaded],
  );
}

export function SearchStaleBanner({
  staleSince,
}: {
  staleSince: string | null;
}) {
  if (!staleSince) return null;
  return (
    <p className="form-note" role="alert">
      Stale results — the last successful search was {staleSince} and
      the latest refresh failed. The results below may no longer be
      current; an empty-looking page is not a claim that no records
      match.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages
 *  (which may carry record detail) are never rendered. */
export function safeSearchError(
  error: ApiError | undefined | null,
): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "VALIDATION_FAILED"
        ? "The engine rejected the query as invalid"
        : "The search could not be run";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
