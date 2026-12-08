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
 * ITSM Knowledge workspace (#57): article ledger + article
 * detail in one scoped shell (`.itsm--scoped itsm--knowledge`),
 * macOS-clean, ledger-first.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, ledger-scope/details panels); the ledger,
 * selected article, lifecycle actions, errors, stale and
 * permission explanations are never hidden. Expanding a
 * collapsed fold exits focus and restores prior fold state.
 *
 * Honesty: articles are versioned and links pin the version
 * they used; publication requires a reviewer distinct from
 * the author and nothing auto-publishes; an article past its
 * review date is review-overdue, never silently unpublished;
 * unknown state/visibility stays unknown, never published or
 * requester-visible. The engine list returns at most 200
 * articles and reports no global total, so the loaded count
 * is not a total. A failed refresh keeps last-good rows
 * labelled stale; a first-load failure is unavailable, never
 * an empty knowledge base or a zero count. Raw engine error
 * messages are never rendered.
 */

const KnowledgeFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function KnowledgeSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(KnowledgeFocusContext);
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

export function KnowledgeWorkspace({
  view,
  children,
}: {
  view: "ledger" | "detail";
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.itsm.knowledge.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the ledger/detail leads, guide is one click away.
      return localStorage.getItem("molecule.itsm.knowledge.guide.v1") === "1";
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem(
        "molecule.itsm.knowledge.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--knowledge itsm--knowledge-${view}${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM Knowledge">
        <button
          type="button"
          className="itsm-subtab"
          aria-current={view === "ledger" ? "page" : undefined}
          onClick={() => {
            if (view !== "ledger") navigate("/app/knowledge");
          }}
        >
          Knowledge
        </button>
        {view === "detail" ? (
          <span className="itsm-subtab itsm-subtab--current" aria-current="page">
            Article
          </span>
        ) : null}
        <span className="itsm-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the ledger or article in view"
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
                "molecule.itsm.knowledge.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How Knowledge works — versioned articles, reviewer distinct from author, stale stays labelled
        </summary>
        <div className="itsm-guide-body">
          <p>
            Articles are versioned: editing creates a new revision and
            links pin the version they used, so a published v3 never
            rewrites the v2 an old incident linked to. Publication
            requires a reviewer distinct from the author (separation
            of duties) and nothing auto-publishes. An article past its
            review date is flagged review-overdue, never silently
            unpublished, and an internal-only article is never shown
            to a requester, even by search.
          </p>
          <p>
            The ledger loads at most 200 articles and the engine
            reports no global total, so the loaded count is not a
            total; search, filters and sorting cover loaded rows
            only. A failed refresh keeps the last successful rows
            labelled stale — never presented as current, and never
            as an empty knowledge base. Design-preview rows are
            labelled preview data.
          </p>
        </div>
      </details>
      <KnowledgeFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </KnowledgeFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function useKnowledgeLoad() {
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

export function KnowledgeStaleBanner({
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
export function safeKnowledgeError(error: ApiError | undefined | null): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "CONFLICT"
        ? "Conflict — the article changed since it was loaded; reload and retry"
        : code === "VALIDATION_FAILED"
          ? "The engine rejected the input as invalid"
          : "The Knowledge action could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
