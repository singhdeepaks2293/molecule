import {
  createContext,
  useContext,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Button } from "../components/primitives";
import { navigate } from "../lib/router";

/**
 * Observability workspace (#50): one shell for the six subtabs
 * (Accounting / Audit Logs / Security Events / Access Decisions /
 * Relay / Checks) so the area reads as a single workspace instead
 * of unrelated pages; no route changes.
 *
 * Focus mode is a reversible overlay: it collapses only secondary
 * panels (the guide fold here, plus any panel a subtab marks
 * secondary via ObservabilitySecondary) and never hides the main
 * table, form, errors, or permission explanations. Exiting focus
 * restores the exact prior fold state; explicitly expanding a
 * collapsed panel exits focus instead of fighting the fold.
 *
 * Honesty rules for the whole area: unknown is unknown — a value
 * the engine did not report, a verdict/severity outside the known
 * vocabulary, or a source that failed to load is shown as unknown
 * or unavailable, never as zero, empty, healthy, informational,
 * allow, or deny. Absence of records is only claimed after a
 * successful load returned none. Design-preview rows are labelled
 * preview data.
 */

export type ObservabilityTab =
  | "accounting"
  | "audit"
  | "security"
  | "access"
  | "relay"
  | "checks";

const TABS: { id: ObservabilityTab; label: string; path: string }[] = [
  { id: "accounting", label: "Accounting", path: "/app/accounting" },
  { id: "audit", label: "Audit Logs", path: "/app/audit" },
  { id: "security", label: "Security Events", path: "/app/security-events" },
  { id: "access", label: "Access Decisions", path: "/app/access-decisions" },
  { id: "relay", label: "Relay", path: "/app/relay" },
  { id: "checks", label: "Checks", path: "/app/checks" },
];

/** Per-subtab safeguard copy shown in the guide fold. Only facts
 *  the engine/pages already establish — no invented capability. */
const GUIDE: Record<ObservabilityTab, string> = {
  accounting:
    "Records the engine actually stored only. The TACACS+/RADIUS protocol servers are not implemented in this phase, so no live accounting is produced yet — an empty list after a successful load means the engine recorded none, and a failed load is unavailable, not zero sessions.",
  audit:
    "Append-only, hash-chained records as returned by the engine. Hash chaining does not make a local database physically immutable, and chain verification only proves what it checked — an unverified chain is unknown, not valid.",
  security:
    "Events with the severity the engine classified. A severity outside the known vocabulary is shown as unknown, never downgraded to informational; acknowledging an event is a triage marker, not a resolution.",
  access:
    "Recorded allow/deny verdicts only — the UI never decides access itself. A verdict outside allow/deny is shown as unknown, never guessed as deny, and a policy the engine did not record stays not recorded.",
  relay:
    "Local Relay worker state as reported by the engine: health, groups, nodes, jobs, evidence and host-key trust. A section that fails to load is unavailable, not empty, and no heartbeat or health is invented for a node that never reported one.",
  checks:
    "Check packs, runs and verdicts as recorded by the engine. A check that could not be judged is unevaluated, never a silent pass, and pack/run counts are unknown while their source has not loaded successfully.",
};

const ObservabilityFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({
  focus: false,
  exitFocus: () => {},
});

/** True while workspace Focus mode is on. Subtabs use this to
 *  collapse their secondary panels only — never the main content. */
export function useObservabilityFocus(): boolean {
  return useContext(ObservabilityFocusContext).focus;
}

/**
 * A secondary panel inside a subtab: collapsible fold that Focus
 * mode collapses as a reversible overlay on its own open state.
 * Main tables/forms must never be wrapped in this.
 */
export function ObservabilitySecondary({
  title,
  children,
}: {
  title: string;
  children: ReactNode;
}) {
  const { focus, exitFocus } = useContext(ObservabilityFocusContext);
  const [open, setOpen] = useState(true);
  return (
    <details
      className="observability-secondary observability-fold"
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
      <summary className="observability-fold-summary">{title}</summary>
      <div className="observability-secondary-body">{children}</div>
    </details>
  );
}

export function ObservabilityWorkspace({
  active,
  children,
}: {
  active: ObservabilityTab;
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.observability.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the main table/form leads, guide is one click away.
      return localStorage.getItem("molecule.observability.guide.v1") === "1";
    } catch {
      return false;
    }
  });

  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem(
        "molecule.observability.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };

  return (
    <div
      className={`observability-workspace observability--scoped observability--${active}${
        focus ? " observability--focus" : ""
      }`}
    >
      <nav className="observability-subtabs" aria-label="Observability">
        {TABS.map((tab) => (
          <button
            key={tab.id}
            type="button"
            className="observability-subtab"
            aria-current={tab.id === active ? "page" : undefined}
            onClick={() => {
              if (tab.id !== active) navigate(tab.path);
            }}
          >
            {tab.label}
          </button>
        ))}
        <span className="observability-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the main table or form in view"
          onClick={() => setFocusPersisted(!focus)}
        >
          {focus ? "Exit focus" : "Focus"}
        </Button>
      </nav>

      <details
        className="observability-guide observability-fold"
        open={!focus && guideOpen}
        onToggle={(e) => {
          const open = (e.currentTarget as HTMLDetailsElement).open;
          if (focus && open) {
            // Expanding the guide exits focus; the guide preference
            // itself is left untouched so exit restores prior state.
            setFocusPersisted(false);
            return;
          }
          if (!focus) {
            setGuideOpen(open);
            try {
              localStorage.setItem(
                "molecule.observability.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="observability-fold-summary">
          How Observability works — unknown stays unknown, unavailable is not empty
        </summary>
        <div className="observability-guide-body">
          <p>{GUIDE[active]}</p>
          <p>
            If a list, count or status fails to load it is shown as
            unavailable or unknown — never as an empty list, a zero, or a
            healthy state. Design-preview rows are labelled preview data
            and are not real records, events, decisions or runs.
          </p>
        </div>
      </details>

      <ObservabilityFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </ObservabilityFocusContext.Provider>
    </div>
  );
}

/**
 * Stale-load guard for observability lists. A reload that fails
 * after a successful load must keep the last rows but label them
 * stale (never present them as current, never silently empty);
 * a late response from a superseded load (filter/tab changed)
 * must never overwrite newer rows.
 */
export function useObservabilityLoad() {
  const seq = useRef(0);
  const loadedAt = useRef<string | null>(null);
  const [staleSince, setStaleSince] = useState<string | null>(null);
  return {
    staleSince,
    begin: () => ++seq.current,
    /** True if this response is current and may be applied. */
    succeed: (ticket: number) => {
      if (ticket !== seq.current) return false;
      loadedAt.current = new Date().toLocaleString();
      setStaleSince(null);
      return true;
    },
    /**
     * True if stale rows should be kept (a prior load succeeded);
     * false on first-load failure, where the caller shows its
     * unavailable/error state instead of an empty list.
     */
    fail: (ticket: number) => {
      if (ticket !== seq.current) return true;
      if (!loadedAt.current) return false;
      setStaleSince(loadedAt.current);
      return true;
    },
    reset: () => {
      seq.current++;
      loadedAt.current = null;
      setStaleSince(null);
    },
  };
}

/** Per-source last-good tracking for multi-source pages (Relay,
 *  Checks): each source keeps its own last-successful read time.
 *  `fail(key)` returns true when a prior good read exists — the
 *  caller then keeps those rows/totals and shows the stale banner
 *  for that source only, never clearing to empty/zero. */
export function useObservabilitySources() {
  const loadedAt = useRef<Record<string, string>>({});
  const [stale, setStale] = useState<Record<string, string>>({});
  return {
    stale,
    succeed: (key: string) => {
      loadedAt.current[key] = new Date().toLocaleString();
      setStale((prev) => {
        if (!(key in prev)) return prev;
        const next = { ...prev }; delete next[key]; return next;
      });
    },
    fail: (key: string): boolean => {
      const at = loadedAt.current[key];
      if (!at) return false;
      setStale((prev) => ({ ...prev, [key]: at }));
      return true;
    },
  };
}

export function ObservabilityStaleBanner({ staleSince }: { staleSince: string | null }) {
  if (!staleSince) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the last successful load was {staleSince} and the
      latest refresh failed. Rows below may no longer be current.
    </p>
  );
}
