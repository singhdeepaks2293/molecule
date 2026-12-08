import {
  createContext,
  useContext,
  useState,
  type ReactNode,
} from "react";
import { Button } from "../components/primitives";
import { navigate } from "../lib/router";
import type { ApiError } from "../../shared/ipc";
/**
 * Administration Approvals workspace (#74): Administration
 * shell (`.admin--scoped admin--approvals`), macOS-clean,
 * ledger-first. This is the AAA approval gate record
 * (pending / approved / rejected) — distinct from ITSM
 * Pending Approvals and Automation Studio approvals, and
 * it carries no linked execution: approving records a
 * decision, it never executes a change by itself.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, gate explainer, permissions explainer);
 * the ledger, decision actions, errors, stale and
 * permission explanations are never hidden. Expanding a
 * collapsed fold exits focus and restores prior state.
 *
 * Honesty: a failed refresh keeps each source's last-good
 * data labelled stale; a failed first load is unavailable,
 * never an empty queue or a zero count. Unknown states
 * stay unknown. Decisions are not offered on stale data.
 * Raw engine error messages are never rendered.
 */

const ApprovalsFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function ApprovalsSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(ApprovalsFocusContext);
  const [open, setOpen] = useState(defaultOpen);
  return (
    <details
      className="admin-secondary admin-fold"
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
      <summary className="admin-fold-summary">{title}</summary>
      <div className="admin-secondary-body">{children}</div>
    </details>
  );
}

const ADMIN_TABS: Array<{ path: string; label: string }> = [
  { path: "/app/secrets", label: "Secret References" },
  { path: "/app/vault", label: "Vault" },
  { path: "/app/health", label: "Service Health" },
  { path: "/app/settings", label: "Settings" },
  { path: "/app/profile", label: "Profile & API Tokens" },
  { path: "/app/help", label: "Help & Shortcuts" },
];

export function ApprovalsWorkspace({ children }: { children: ReactNode }) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.admin.approvals.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the approval ledger leads.
      return localStorage.getItem("molecule.admin.approvals.guide.v1") === "1";
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem("molecule.admin.approvals.focus.v1", next ? "1" : "0");
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`admin-workspace admin--scoped admin--approvals${
        focus ? " admin--focus" : ""
      }`}
    >
      <nav className="admin-subtabs" aria-label="Administration">
        {ADMIN_TABS.slice(0, 3).map((tab) => (
          <button
            key={tab.path}
            type="button"
            className="admin-subtab"
            onClick={() => navigate(tab.path)}
          >
            {tab.label}
          </button>
        ))}
        <span className="admin-subtab admin-subtab--current" aria-current="page">Approvals</span>
        {ADMIN_TABS.slice(3).map((tab) => (
          <button
            key={tab.path}
            type="button"
            className="admin-subtab"
            onClick={() => navigate(tab.path)}
          >
            {tab.label}
          </button>
        ))}
        <span className="admin-subtabs-spacer" />
        <Button aria-pressed={focus} title="Collapse secondary panels and keep the approval ledger in view" onClick={() => setFocusPersisted(!focus)}>{focus ? "Exit focus" : "Focus"}</Button>
      </nav>
      <details
        className="admin-guide admin-fold"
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
                "molecule.admin.approvals.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="admin-fold-summary">
          How Approvals works — a gate record, never an execution
        </summary>
        <div className="admin-guide-body">
          <p>
            These are the AAA approval records the engine
            stores: pending, approved, or rejected, each with
            a requester and, once decided, a decider, a time,
            and a reason. This queue is distinct from ITSM
            Pending Approvals and Automation Studio
            approvals — deciding here decides nothing there.
          </p>
          <p>
            Approval never executes a change by itself, and
            this record carries no linked execution: an
            approved record is evidence of a decision, not
            proof anything was applied, verified, or
            recovered. The requester can never decide their
            own request — the engine refuses self-approval
            and self-rejection alike.
          </p>
          <p>
            A failed refresh keeps each source's last-good
            data labelled stale, and decisions are not
            offered on stale data; a failed first load is
            unavailable — never an empty queue or a zero
            count. Unknown states stay unknown, never
            guessed.
          </p>
        </div>
      </details>
      <ApprovalsFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </ApprovalsFocusContext.Provider>
    </div>
  );
}

export function ApprovalsStaleBanner({
  stale,
}: {
  stale: Array<{ label: string; since: string }>;
}) {
  if (stale.length === 0) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the latest refresh failed for{" "}
      {stale.map((s) => `${s.label} (last successful load ${s.since})`).join(", ")}.
      The data below may no longer be current, so requesting and
      deciding are paused until a refresh succeeds.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages
 *  (which may carry record detail) are never rendered. */
export function safeApprovalError(
  error: ApiError | undefined | null,
): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "VALIDATION_FAILED"
        ? "The engine rejected the request as invalid — the record may already be decided"
        : code === "CONFLICT"
          ? "The approval record changed underneath this request"
          : "The approval request could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
