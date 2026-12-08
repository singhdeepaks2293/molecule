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
 * ITSM Event Outbox workspace (#64): transactional outbox
 * in one scoped shell (`.itsm--scoped itsm--outbox`),
 * macOS-clean, ledger-first.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, per-consumer/Kafka/replay panels); the
 * status counts, event ledger, dead-letter queue, dispatch
 * action, errors, stale and permission explanations are
 * never hidden. Expanding a collapsed fold exits focus and
 * restores prior fold state.
 *
 * Honesty: the ledger loads the latest 50 events for the
 * chosen status (engine default limit); search and sorting
 * cover loaded rows only, and the status counts are the
 * whole-outbox totals. Dispatched means marked dispatched
 * to local consumers, not proof every consumer processed
 * it; per-consumer pending is reported only for consumers
 * with pending deliveries. Kafka not-configured is local
 * outbox only, never a broker claim. Unknown status stays
 * unknown. A failed refresh keeps the last successful
 * status/ledger labelled stale; a first-load failure is
 * unavailable, never zero events. Raw engine error
 * messages are never rendered.
 */

const OutboxFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function OutboxSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(OutboxFocusContext);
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

export function OutboxWorkspace({
  children,
}: {
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return (
        localStorage.getItem("molecule.itsm.outbox.focus.v1") ===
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
        localStorage.getItem("molecule.itsm.outbox.guide.v1") ===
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
        "molecule.itsm.outbox.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--outbox${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM Event Outbox">
        <button
          type="button"
          className="itsm-subtab"
          onClick={() => navigate("/app/incidents")}
        >
          Incidents
        </button>
        <span className="itsm-subtab itsm-subtab--current" aria-current="page">
          Event Outbox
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
                "molecule.itsm.outbox.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How the Event Outbox works — latest 50 loaded, dispatched is local marking, Kafka may be unconfigured</summary>
        <div className="itsm-guide-body">
          <p>
            Every incident mutation writes its event in the same
            transaction as the record and the audit row, and
            outbox rows are never deleted, so future consumers
            can replay them. The ledger loads the latest 50
            events for the chosen status; search and sorting
            cover loaded rows only, while the status counts are
            whole-outbox totals.
          </p>
          <p>
            Dispatched means marked dispatched to local
            consumers, not proof every consumer processed the
            event. Per-consumer pending is reported only for
            consumers with pending deliveries. Kafka
            not-configured means local outbox only. A failed
            refresh keeps the last successful status and ledger
            labelled stale. Design-preview rows are labelled
            preview data.
          </p>
        </div>
      </details>
      <OutboxFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </OutboxFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function useOutboxLoad() {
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

export function OutboxStaleBanner({
  staleSince,
}: {
  staleSince: string | null;
}) {
  if (!staleSince) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the last successful load was {staleSince} and the latest
      refresh failed. The counts and events below may no longer be current; an
      empty-looking ledger is not a claim that no events exist.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages (which may
 *  carry record detail) are never rendered. */
export function safeOutboxError(
  error: ApiError | undefined | null,
): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "CONFLICT"
        ? "Conflict — the event changed since it was loaded; reload and retry"
        : code === "VALIDATION_FAILED"
          ? "The engine rejected the input as invalid"
          : "The outbox action could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
