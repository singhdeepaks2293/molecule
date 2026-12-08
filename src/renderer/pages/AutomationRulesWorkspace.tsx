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
 * ITSM Automation Rules workspace (#66): event-condition-action rules
 * in one scoped shell (`.itsm--scoped itsm--automation-rules`),
 * macOS-clean, ledger-first.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, scope, condition, actions, recent runs); the rule ledger, selected rule, lifecycle actions,
 * errors, stale and permission explanations are never
 * hidden. Expanding a collapsed fold exits focus and
 * restores prior fold state.
 *
 * Honesty: the engine returns the full rule list with
 * no total field, so the count is the loaded rows and
 * search/sorting cover loaded rows only. Enabled means
 * eligible when a matching event is dispatched — not
 * proof the rule has fired or is healthy. Detail recent
 * runs are the latest 10 only; none returned does not
 * prove the rule never ran. Unknown version/trigger/
 * match stays unknown. Condition/action parameter
 * values are not dumped as raw JSON. A failed refresh
 * keeps last-good rules labelled stale; a first-load
 * failure is unavailable, never zero rules. Raw engine
 * error messages are never rendered.
 */

const AutomationRulesFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function AutomationRulesSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(AutomationRulesFocusContext);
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

export function AutomationRulesWorkspace({
  children,
}: {
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return (
        localStorage.getItem("molecule.itsm.automationRules.focus.v1") ===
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
        localStorage.getItem("molecule.itsm.automationRules.guide.v1") ===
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
        "molecule.itsm.automationRules.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--automation-rules${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM Automation Rules">
        <button
          type="button"
          className="itsm-subtab"
          onClick={() => navigate("/app/incidents")}
        >
          Incidents
        </button>
        <span className="itsm-subtab itsm-subtab--current" aria-current="page">
          Automation Rules
        </span>
        <span className="itsm-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the rule ledger in view"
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
                "molecule.itsm.automationRules.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How Automation Rules work — enabled is eligibility, recent runs are latest 10</summary>
        <div className="itsm-guide-body">
          <p>
            A rule fires only when an event with its trigger
            type is dispatched and its condition matches.
            Enabled means eligible for that evaluation — it
            is not proof the rule has fired, will fire, or
            is healthy. Disabling applies to later dispatch
            evaluations; it does not rewrite recorded runs.
          </p>
          <p>
            The engine returns the full rule list with no
            separate total, so counts describe loaded rows
            and search and sorting cover loaded rows only.
            Rule detail shows the latest 10 runs only; no
            runs returned does not prove the rule has never
            run. Testing is a dry run: no action executes
            and no run row is written. A failed refresh
            keeps last-good rules labelled stale. Design-
            preview rows are labelled preview data.
          </p>
        </div>
      </details>
      <AutomationRulesFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </AutomationRulesFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function useAutomationRulesLoad() {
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

export function AutomationRulesStaleBanner({
  staleSince,
}: {
  staleSince: string | null;
}) {
  if (!staleSince) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the last successful load was {staleSince} and the latest
      refresh failed. The rules below may no longer be current; an
      empty-looking ledger is not a claim that no rules exist.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages (which may
 *  carry record detail) are never rendered. */
export function safeAutomationRuleError(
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
          : "The automation rule action could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
