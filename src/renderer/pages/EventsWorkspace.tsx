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
 * ITSM Event Stream workspace (#65): recorded events
 * in one scoped shell (`.itsm--scoped itsm--events`),
 * macOS-clean, ledger-first.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, filters); the event ledger, pagination,
 * errors, stale and permission explanations are never
 * hidden. Expanding a collapsed fold exits focus and
 * restores prior fold state.
 *
 * Honesty: this is a paged ledger (25 events per page,
 * newest first, manual refresh) — not a live stream.
 * Search and sorting cover the loaded page only. The
 * engine may not report a total match count; then the
 * total is unknown and Next is offered only while a page
 * comes back full. Unknown module stays unknown. Detail
 * shows allowlisted envelope fields and payload field
 * names only, never the raw envelope. A failed refresh
 * keeps the last successful page labelled stale; a
 * first-load failure is unavailable, never zero events.
 * Raw engine error messages are never rendered.
 */

const EventsFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function EventsSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(EventsFocusContext);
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

export function EventsWorkspace({
  children,
}: {
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return (
        localStorage.getItem("molecule.itsm.events.focus.v1") ===
        "1"
      );
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the ledger leads, guide is one click away.
      return (
        localStorage.getItem("molecule.itsm.events.guide.v1") ===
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
        "molecule.itsm.events.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--events${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM Event Stream">
        <button
          type="button"
          className="itsm-subtab"
          onClick={() => navigate("/app/incidents")}
        >
          Incidents
        </button>
        <span className="itsm-subtab itsm-subtab--current" aria-current="page">
          Event Stream
        </span>
        <span className="itsm-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the event ledger in view"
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
                "molecule.itsm.events.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How the Event Stream works — paged ledger, not live, total may be unknown</summary>
        <div className="itsm-guide-body">
          <p>
            Events are loaded 25 per page, newest first, and
            refreshed manually — this page is not a live
            stream, so new events appear only after Refresh
            or a filter/page change. Search and sorting cover
            the loaded page only; filters are applied by the
            engine across the whole stream.
          </p>
          <p>
            When the engine does not report a total match
            count, the total is unknown and Next is offered
            only while a page comes back full — a short page
            is the end, not proof of a total. Detail shows
            allowlisted envelope fields and payload field
            names only, never the raw envelope. A failed
            refresh keeps the last successful page labelled
            stale. Design-preview rows are labelled preview
            data.
          </p>
        </div>
      </details>
      <EventsFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </EventsFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function useEventsLoad() {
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

export function EventsStaleBanner({
  staleSince,
}: {
  staleSince: string | null;
}) {
  if (!staleSince) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the last successful load was {staleSince} and the latest
      refresh failed. The events below may no longer be current; an
      empty-looking ledger is not a claim that no events exist.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages (which may
 *  carry record detail) are never rendered. */
export function safeEventsError(
  error: ApiError | undefined | null,
): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "CONFLICT"
        ? "Conflict — reload and retry"
        : code === "VALIDATION_FAILED"
          ? "The engine rejected the input as invalid"
          : "The event stream action could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
