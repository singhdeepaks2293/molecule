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
 * Intelligence Search Index workspace (#69): index
 * health and administration in one scoped shell
 * (`.intelligence--scoped intelligence--search-index`),
 * macOS-clean, status-first.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, Elasticsearch detail, mappings,
 * Elasticsearch administration); provider, freshness,
 * counts, main administration actions,
 * provider/degraded/lag notices, errors, stale and
 * permission explanations are never hidden. Expanding a
 * collapsed fold exits focus and restores prior state.
 *
 * Honesty: configured is not available; degraded or
 * lagging index means results may be stale. Unknown
 * counts render as —, never zero. A failed refresh
 * keeps last-good data labelled stale per source; a
 * failed first load is unavailable, never empty or
 * healthy. API-key values and raw engine error
 * messages are never rendered.
 */

const SearchIndexFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function SearchIndexSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(SearchIndexFocusContext);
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

export function SearchIndexWorkspace({ children }: { children: ReactNode }) {
  const [focus, setFocus] = useState(() => {
    try {
      return (
        localStorage.getItem("molecule.intelligence.searchIndex.focus.v1") ===
        "1"
      );
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: provider and freshness lead.
      return (
        localStorage.getItem("molecule.intelligence.searchIndex.guide.v1") ===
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
        "molecule.intelligence.searchIndex.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`intelligence-workspace intelligence--scoped intelligence--search-index${
        focus ? " intelligence--focus" : ""
      }`}
    >
      <nav className="intelligence-subtabs" aria-label="Intelligence">
        <button
          type="button"
          className="intelligence-subtab"
          onClick={() => navigate("/app/search")}
        >
          Search
        </button>
        <span
          className="intelligence-subtab intelligence-subtab--current"
          aria-current="page"
        >
          Search Index
        </span>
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
          title="Collapse secondary panels and keep provider, freshness and counts in view"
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
                "molecule.intelligence.searchIndex.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="intelligence-fold-summary">
          How Search Index works — configured is not available, lag or
          degraded means results may be stale
        </summary>
        <div className="intelligence-guide-body">
          <p>
            Every number comes from the engine status read. A count the
            engine does not report is shown as — (unknown), never zero.
            Elasticsearch configured is not Elasticsearch available:
            only an available probe state means the cluster answered.
            When the index is degraded or behind (lag), search results
            may be stale and are labelled as such.
          </p>
          <p>
            A failed refresh keeps the last-good status, mappings and
            configuration labelled stale, per source; a failed first
            load is unavailable — never empty, zero or healthy. The
            API key is a secret reference only and its value is never
            shown. Rebuild and reconciliation are Admin-only, require
            typed confirmation, and are audited by the engine. Fields
            listed as never indexed are not searchable.
          </p>
        </div>
      </details>
      <SearchIndexFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </SearchIndexFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load
 *  keeps last-good data labelled stale; superseded
 *  responses never overwrite newer data. */
export function useSearchIndexLoad() {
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
      /** True when stale data should be kept. */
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

export function SearchIndexStaleBanner({
  staleSince,
}: {
  staleSince: string | null;
}) {
  if (!staleSince) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the last successful load was {staleSince} and
      the latest refresh failed. The values below may no longer be
      current and are not a claim that the index is healthy.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages
 *  (which may carry record detail) are never rendered. */
export function safeSearchIndexError(
  error: ApiError | undefined | null,
): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "VALIDATION_FAILED"
        ? "The engine rejected the request as invalid"
        : "The search index request could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
