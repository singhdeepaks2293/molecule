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
 * Secret References workspace (#71): Administration shell
 * (`.admin--scoped admin--secrets`), macOS-clean,
 * reference-ledger-first.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, reference/material explainer); the ledger,
 * create/rotate/delete actions, errors, stale and
 * permission explanations are never hidden. Expanding a
 * collapsed fold exits focus and restores prior state.
 *
 * Honesty: this page shows reference metadata only. Secret
 * material is write-only — entered once, never displayed,
 * revealed or read back, and cleared after submission.
 * Rotation replaces the value only; name, type and
 * reference metadata are unchanged. A failed refresh keeps
 * last-good references labelled stale; a failed first load
 * is unavailable, never empty. Unknown type/date/creator
 * stay unknown. Raw engine error messages are never
 * rendered.
 */

const SecretsFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function SecretsSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(SecretsFocusContext);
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
  { path: "/app/vault", label: "Vault" },
  { path: "/app/health", label: "Service Health" },
  { path: "/app/approvals", label: "Approvals" },
  { path: "/app/settings", label: "Settings" },
  { path: "/app/profile", label: "Profile & API Tokens" },
  { path: "/app/help", label: "Help & Shortcuts" },
];

export function SecretsWorkspace({ children }: { children: ReactNode }) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.admin.secrets.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: the reference ledger leads.
      return localStorage.getItem("molecule.admin.secrets.guide.v1") === "1";
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem(
        "molecule.admin.secrets.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`admin-workspace admin--scoped admin--secrets${
        focus ? " admin--focus" : ""
      }`}
    >
      <nav className="admin-subtabs" aria-label="Administration">
        <span className="admin-subtab admin-subtab--current" aria-current="page">Secret References</span>
        {ADMIN_TABS.map((tab) => (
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
        <Button aria-pressed={focus} title="Collapse secondary panels and keep the reference ledger in view" onClick={() => setFocusPersisted(!focus)}>{focus ? "Exit focus" : "Focus"}</Button>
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
                "molecule.admin.secrets.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="admin-fold-summary">
          How Secret References work — metadata here, material
          write-only and never shown
        </summary>
        <div className="admin-guide-body">
          <p>
            A secret reference is a name pointing at material held
            by the engine vault. This page lists metadata only —
            name, type, reference, creator and updated time. The
            value is entered once at creation or rotation, is
            never displayed or read back, and is cleared from the
            form after submission. There is no reveal.
          </p>
          <p>
            Rotation replaces the value only; the name, type and
            reference do not change, and the old value stops
            working immediately. Deleting a reference removes the
            material and cannot be undone. Managing references
            requires `secret:reference:manage`, enforced by the
            engine.
          </p>
          <p>
            A failed refresh keeps the last-good references
            labelled stale; a failed first load is unavailable —
            never an empty list. Unknown type, creator or date
            values stay unknown, never guessed.
          </p>
        </div>
      </details>
      <SecretsFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </SecretsFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load
 *  keeps last-good data labelled stale; superseded
 *  responses never overwrite newer data. */
export function useSecretsLoad() {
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
    }),
    [staleSince, hasLoaded],
  );
}

export function SecretsStaleBanner({
  staleSince,
}: {
  staleSince: string | null;
}) {
  if (!staleSince) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the last successful load was {staleSince} and
      the latest refresh failed. The references below may no
      longer be current.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages
 *  (which may carry record detail) are never rendered. */
export function safeSecretError(
  error: ApiError | undefined | null,
): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "VALIDATION_FAILED"
        ? "The engine rejected the request as invalid"
        : code === "CONFLICT"
          ? "The reference changed underneath this request"
          : "The secret reference request could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
