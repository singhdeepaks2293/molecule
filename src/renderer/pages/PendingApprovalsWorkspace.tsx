import {
  createContext,
  useContext,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Button } from "../components/primitives";
import type { ApiError } from "../../shared/ipc";
/**
 * ITSM Pending Approvals workspace (#60): the aggregate approval
 * queue (change + generic problem/request/knowledge) in one scoped shell
 * (`.itsm--scoped itsm--pending-approvals`), macOS-clean,
 * ledger-first. This queue stays separate from the AAA
 * Approvals screen and from Automation Studio approvals
 * (different records, different separation-of-duties rules,
 * never merged); a waiting workflow run is not an approval.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, queue-scope panel); the queue, decide /
 * delegate actions, errors, stale and permission
 * explanations are never hidden. Expanding a collapsed fold
 * exits focus and restores prior fold state.
 *
 * Honesty: self-approval is disabled (requester cannot
 * approve their own change, R1), delegation decides nothing,
 * and a rejection is terminal. Unknown risk/policy stays
 * unknown, never low/single-approver. The engine reports a
 * total for pending approvals; the queue loads the latest
 * 100, so search, the awaiting-me filter and sorting cover
 * loaded rows only. A failed refresh keeps last-good rows
 * labelled stale; a first-load failure is unavailable,
 * never an empty queue or a zero count. Raw engine error
 * messages are never rendered.
 */

const PendingApprovalsFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function PendingApprovalsSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(PendingApprovalsFocusContext);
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

export function PendingApprovalsWorkspace({
  children,
}: {
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return (
        localStorage.getItem("molecule.itsm.pendingApprovals.focus.v1") ===
        "1"
      );
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the queue leads, guide is one click away.
      return (
        localStorage.getItem("molecule.itsm.pendingApprovals.guide.v1") ===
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
        "molecule.itsm.pendingApprovals.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--pending-approvals${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM Pending Approvals">
        <span className="itsm-subtab itsm-subtab--current" aria-current="page">
          Pending Approvals
        </span>
        <span className="itsm-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the approval queue in view"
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
                "molecule.itsm.pendingApprovals.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How Pending Approvals works — change and generic approvals in one queue, self-approval
          disabled, stale stays labelled
        </summary>
        <div className="itsm-guide-body">
          <p>
            This is the aggregate ITSM approval queue: change approvals plus generic problem, request and knowledge approvals, each labelled by kind and decided through its own engine path. It stays separate from
            the AAA Approvals screen and from Automation Studio approvals —
            different records, different separation-of-duties rules, never
            merged, and a waiting workflow run is not an approval.
            Separation of duties is engine-enforced: the requester cannot
            approve their own record (R1), delegation decides nothing, and
            a rejection is terminal for a change. Eligibility and expiry are engine-computed; expired approvals are reconciled on load and never shown as pending.
          </p>
          <p>
            The engine reports a total for pending approvals and the queue
            loads the latest 100, so search, the awaiting-me filter and
            sorting cover loaded rows only. A failed refresh keeps the last
            successful rows labelled stale — never presented as current,
            and never as an empty queue. Design-preview rows are labelled
            preview data.
          </p>
        </div>
      </details>
      <PendingApprovalsFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </PendingApprovalsFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function usePendingApprovalsLoad() {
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

export function PendingApprovalsStaleBanner({
  staleSince,
}: {
  staleSince: string | null;
}) {
  if (!staleSince) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the last successful load was {staleSince} and the latest
      refresh failed. What is shown may no longer be current; reload before
      deciding.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages (which may
 *  carry record detail) are never rendered. */
export function safePendingApprovalError(
  error: ApiError | undefined | null,
): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "CONFLICT"
        ? "Conflict — the approval changed since it was loaded; reload and retry"
        : code === "VALIDATION_FAILED"
          ? "The engine rejected the input as invalid"
          : "The approval action could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
