import {
  createContext,
  useContext,
  useState,
  type ReactNode,
} from "react";
import { Button } from "../components/primitives";
import { navigate } from "../lib/router";
/**
 * Administration Profile & API Tokens workspace (#76):
 * Administration shell (`.admin--scoped admin--profile`),
 * macOS-clean, identity-first. The profile shown is the
 * sign-in session snapshot; re-verification asks the
 * engine whether that session is still valid, it does
 * not rewrite the displayed snapshot. API tokens do not
 * exist yet (public API, issue #34) — nothing here can
 * mint, list or revoke one, and the page says so.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, token explainer, secrets explainer);
 * the identity card, API-token state, errors, stale and
 * permission explanations are never hidden. Expanding a
 * collapsed fold exits focus and restores prior state.
 *
 * Honesty: if re-verification fails, the snapshot is
 * labelled stale and may no longer be current — never
 * presented as current. Design preview is not
 * authentication and is never verified. No session token,
 * password, MFA secret or recovery code is ever shown.
 */

const ProfileFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function ProfileSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(ProfileFocusContext);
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
  { path: "/app/approvals", label: "Approvals" },
  { path: "/app/settings", label: "Settings" },
  { path: "/app/help", label: "Help & Shortcuts" },
];

export function ProfileWorkspace({ children }: { children: ReactNode }) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.admin.profile.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the identity card leads.
      return localStorage.getItem("molecule.admin.profile.guide.v1") === "1";
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem("molecule.admin.profile.focus.v1", next ? "1" : "0");
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`admin-workspace admin--scoped admin--profile${
        focus ? " admin--focus" : ""
      }`}
    >
      <nav className="admin-subtabs" aria-label="Administration">
        {ADMIN_TABS.slice(0, 5).map((tab) => (
          <button
            key={tab.path}
            type="button"
            className="admin-subtab"
            onClick={() => navigate(tab.path)}
          >
            {tab.label}
          </button>
        ))}
        <span className="admin-subtab admin-subtab--current" aria-current="page">Profile &amp; API Tokens</span>
        {ADMIN_TABS.slice(5).map((tab) => (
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
        <Button aria-pressed={focus} title="Collapse secondary panels and keep your identity in view" onClick={() => setFocusPersisted(!focus)}>{focus ? "Exit focus" : "Focus"}</Button>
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
                "molecule.admin.profile.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="admin-fold-summary">
          How Profile works — session snapshot, no API tokens yet
        </summary>
        <div className="admin-guide-body">
          <p>
            This page shows the identity, roles and
            permissions the engine granted at sign-in — a
            snapshot, not a live directory record. Verify
            session asks the engine whether that session is
            still valid; it does not rewrite the snapshot,
            so a role changed since sign-in is only picked
            up by signing in again.
          </p>
          <p>
            There are no API tokens in this build. The
            public API is planned work (issue #34); until
            it ships there is nothing to mint, list or
            revoke here, and programmatic access goes
            through the signed-in session only. Secrets
            that exist today live in Vault and Secret
            References, never as values on this page.
          </p>
          <p>
            If re-verification fails, the snapshot below is
            labelled stale and may no longer be current —
            it is never presented as current. Design
            preview is not authentication and is never
            verified. No session token, password, MFA
            secret or recovery code is ever shown here.
          </p>
        </div>
      </details>
      <ProfileFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </ProfileFocusContext.Provider>
    </div>
  );
}

export function ProfileStaleBanner({
  stale,
  verifiedAt,
}: {
  stale: boolean;
  verifiedAt: string | null;
}) {
  if (!stale) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — this session could not be re-verified
      {verifiedAt ? ` (last verified ${verifiedAt})` : ""}. The
      identity, roles and permissions below are the sign-in
      snapshot and may no longer be current.
    </p>
  );
}
