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
 * Decision Intelligence workspace (#70): suggestions and
 * human review in one scoped shell
 * (`.intelligence--scoped intelligence--decision`),
 * macOS-clean, review-queue-first.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, Laya prototype, model registry, datasets,
 * evaluations, advanced intelligence); providers, use
 * cases, the review queue, request form, errors, stale and
 * permission explanations are never hidden. Expanding a
 * collapsed fold exits focus and restores prior state.
 *
 * Honesty: suggestions are never auto-applied and feedback
 * never changes the source record. The rules provider has
 * no confidence score; unconfigured providers and the
 * gated change-risk use case never produce a score.
 * Unknown states stay unknown. A failed refresh keeps
 * last-good data labelled stale per source; a failed first
 * load is unavailable, never empty or healthy. Raw engine
 * error messages are never rendered.
 */

const DecisionFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function DecisionSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(DecisionFocusContext);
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

export function DecisionWorkspace({ children }: { children: ReactNode }) {
  const [focus, setFocus] = useState(() => {
    try {
      return (
        localStorage.getItem("molecule.intelligence.decision.focus.v1") ===
        "1"
      );
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: providers and review queue lead.
      return (
        localStorage.getItem("molecule.intelligence.decision.guide.v1") ===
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
        "molecule.intelligence.decision.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`intelligence-workspace intelligence--scoped intelligence--decision${
        focus ? " intelligence--focus" : ""
      }`}
    >
      <nav className="intelligence-subtabs" aria-label="Intelligence">
        <button type="button" className="intelligence-subtab" onClick={() => navigate("/app/search")}>Search</button>
        <button type="button" className="intelligence-subtab" onClick={() => navigate("/app/search/status")}>Search Index</button>
        <span className="intelligence-subtab intelligence-subtab--current" aria-current="page">Decision Intelligence</span>
        <span className="intelligence-subtabs-spacer" />
        <Button aria-pressed={focus} title="Collapse secondary panels and keep providers, use cases and the review queue in view" onClick={() => setFocusPersisted(!focus)}>{focus ? "Exit focus" : "Focus"}</Button>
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
                "molecule.intelligence.decision.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="intelligence-fold-summary">
          How Decision Intelligence works — suggestions only, never
          auto-applied, every decision needs human review
        </summary>
        <div className="intelligence-guide-body">
          <p>
            The rules provider is deterministic and local: no model,
            no network and no confidence score. Providers that are
            not configured are unavailable, never available, and
            the gated change-risk use case produces no score.
            Reviewing a suggestion records feedback for later
            evaluation only — it never changes, merges or
            classifies the source record.
          </p>
          <p>
            A failed refresh keeps the last-good providers, queue
            and admin sections labelled stale, per source; a failed
            first load is unavailable — never empty, zero or
            healthy. Unknown provider, use-case and decision
            states stay unknown. Model, dataset and evaluation
            administration is Admin-only (`intel:admin`).
          </p>
        </div>
      </details>
      <DecisionFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </DecisionFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load
 *  keeps last-good data labelled stale; superseded
 *  responses never overwrite newer data. */
export function useDecisionLoad() {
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

export function DecisionStaleBanner({
  staleSince,
}: {
  staleSince: string | null;
}) {
  if (!staleSince) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the last successful load was {staleSince} and
      the latest refresh failed. The values below may no longer be
      current and are not a claim that a provider is available.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages
 *  (which may carry record detail) are never rendered. */
export function safeDecisionError(
  error: ApiError | undefined | null,
): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "VALIDATION_FAILED"
        ? "The engine rejected the request as invalid"
        : "The decision intelligence request could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
