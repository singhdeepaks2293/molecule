import {
  createContext,
  useContext,
  useState,
  type ReactNode,
} from "react";
import { Button } from "../components/primitives";
import { navigate } from "../lib/router";

/**
 * Identity & Access workspace (#48): one shell for the five subtabs
 * (Users / Roles / Policies / Sessions / MFA) so the area reads as a
 * single workspace instead of five unrelated pages.
 *
 * Focus mode is a reversible overlay: it collapses only secondary
 * panels (the guide fold here, plus any panel a subtab marks
 * secondary via useIdentityFocus) and never hides the main table or
 * form, errors, or permission explanations. Exiting focus restores
 * the exact prior fold state; explicitly expanding a collapsed
 * panel exits focus instead of fighting the controlled fold.
 *
 * Honesty rules for the whole area: the Rust AAA engine enforces
 * identity, roles, policies, sessions and MFA — this UI only
 * displays and proposes. A failed load is unavailable, never an
 * empty list or a zero. Design-preview rows are labelled preview
 * data, and preview actions are labelled preview-only or disabled.
 */

export type IdentityTab = "users" | "roles" | "policies" | "sessions" | "mfa";

const TABS: { id: IdentityTab; label: string; path: string }[] = [
  { id: "users", label: "Users", path: "/app/users" },
  { id: "roles", label: "Roles & Permissions", path: "/app/roles" },
  { id: "policies", label: "Authentication Policies", path: "/app/auth-policies" },
  { id: "sessions", label: "Sessions", path: "/app/sessions" },
  { id: "mfa", label: "MFA Management", path: "/app/mfa" },
];

/** Per-subtab safeguard copy shown in the guide fold. Only facts the
 *  engine/pages already establish — no invented capability. */
const GUIDE: Record<IdentityTab, string> = {
  users:
    "Accounts are created and changed in the AAA engine (user:admin). Suspending or disabling a user revokes their sessions, and the last active administrator cannot be suspended or deleted.",
  roles:
    "The matrix is built from the roles the engine returns (role:admin to change them). The engine enforces permissions; hiding a button in this UI is never the enforcement.",
  policies:
    "Only the engine-enforced fields are loaded and sent on save (policy:admin). Fields the engine does not enforce yet are proposals, labelled as such, and are not sent.",
  sessions:
    "Sessions are issued and revoked by the AAA engine (session:revoke). Revoking a session signs that user out; revoking your own current session signs you out.",
  mfa:
    "TOTP secrets and recovery codes are shown once and never again. Enrolling or resetting MFA for another user is not available — the engine has no method for it; an admin reset from Users clears an enrolment.",
};

const IdentityFocusContext = createContext<{ focus: boolean; exitFocus: () => void }>({
  focus: false,
  exitFocus: () => {},
});

/** True while workspace Focus mode is on. Subtabs use this to
 *  collapse their secondary panels only — never the main content. */
export function useIdentityFocus(): boolean {
  return useContext(IdentityFocusContext).focus;
}

/**
 * A secondary panel inside a subtab: collapsible fold that Focus
 * mode collapses as a reversible overlay on its own open state.
 * Main tables/forms must never be wrapped in this.
 */
export function IdentitySecondary({
  title,
  children,
}: {
  title: string;
  children: ReactNode;
}) {
  const { focus, exitFocus } = useContext(IdentityFocusContext);
  const [open, setOpen] = useState(true);
  return (
    <details
      className="identity-secondary identity-fold"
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
      <summary className="identity-fold-summary">{title}</summary>
      <div className="identity-secondary-body">{children}</div>
    </details>
  );
}

export function IdentityWorkspace({
  active,
  children,
}: {
  active: IdentityTab;
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.identity.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the main table/form leads, guide is one click away.
      return localStorage.getItem("molecule.identity.guide.v1") === "1";
    } catch {
      return false;
    }
  });

  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem("molecule.identity.focus.v1", next ? "1" : "0");
    } catch {
      /* session only */
    }
  };

  return (
    <div
      className={`identity-workspace identity--scoped identity--${active}${
        focus ? " identity--focus" : ""
      }`}
    >
      <nav className="identity-subtabs" aria-label="Identity and Access">
        {TABS.map((tab) => (
          <button
            key={tab.id}
            type="button"
            className="identity-subtab"
            aria-current={tab.id === active ? "page" : undefined}
            onClick={() => {
              if (tab.id !== active) navigate(tab.path);
            }}
          >
            {tab.label}
          </button>
        ))}
        <span className="identity-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the main table or form in view"
          onClick={() => setFocusPersisted(!focus)}
        >
          {focus ? "Exit focus" : "Focus"}
        </Button>
      </nav>

      <details
        className="identity-guide identity-fold"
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
                "molecule.identity.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="identity-fold-summary">
          How Identity &amp; Access works — engine-enforced, not UI-enforced
        </summary>
        <div className="identity-guide-body">
          <p>{GUIDE[active]}</p>
          <p>
            If a list or policy fails to load it is shown as unavailable —
            never as an empty list or a zero. Design-preview rows are
            labelled preview data and are not real accounts, roles,
            sessions or enrolments.
          </p>
        </div>
      </details>

      <IdentityFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </IdentityFocusContext.Provider>
    </div>
  );
}
