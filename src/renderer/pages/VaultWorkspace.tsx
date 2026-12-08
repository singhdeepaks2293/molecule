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
 * Vault workspace (#72): Administration shell
 * (`.admin--scoped admin--vault`), macOS-clean,
 * status/metadata-first.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, envelope/recovery explainer); status,
 * degraded warnings, secret metadata, bindings, audit,
 * actions, errors, stale and permission explanations are
 * never hidden. Expanding a collapsed fold exits focus and
 * restores prior state.
 *
 * Honesty: metadata only — values and wrapped DEKs are
 * never returned or displayed, not even once. A failed
 * refresh keeps each source's last-good data labelled
 * stale; a failed first load is unavailable, never empty
 * or zero. Unknown state/counts stay unknown. Raw engine
 * error messages are never rendered.
 */

const VaultFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function VaultSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(VaultFocusContext);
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
  { path: "/app/health", label: "Service Health" },
  { path: "/app/approvals", label: "Approvals" },
  { path: "/app/settings", label: "Settings" },
  { path: "/app/profile", label: "Profile & API Tokens" },
  { path: "/app/help", label: "Help & Shortcuts" },
];

export function VaultWorkspace({ children }: { children: ReactNode }) {
  const [focus, setFocus] = useState(() => {
    try {
      return localStorage.getItem("molecule.admin.vault.focus.v1") === "1";
    } catch {
      return false;
    }
  });
  const [guideOpen, setGuideOpen] = useState(() => {
    try {
      // Default closed: vault status and metadata lead.
      return localStorage.getItem("molecule.admin.vault.guide.v1") === "1";
    } catch {
      return false;
    }
  });
  const setFocusPersisted = (next: boolean) => {
    setFocus(next);
    try {
      localStorage.setItem("molecule.admin.vault.focus.v1", next ? "1" : "0");
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`admin-workspace admin--scoped admin--vault${
        focus ? " admin--focus" : ""
      }`}
    >
      <nav className="admin-subtabs" aria-label="Administration">
        <button
          type="button"
          className="admin-subtab"
          onClick={() => navigate(ADMIN_TABS[0].path)}
        >
          {ADMIN_TABS[0].label}
        </button>
        <span className="admin-subtab admin-subtab--current" aria-current="page">Vault</span>
        {ADMIN_TABS.slice(1).map((tab) => (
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
        <Button aria-pressed={focus} title="Collapse secondary panels and keep vault status and metadata in view" onClick={() => setFocusPersisted(!focus)}>{focus ? "Exit focus" : "Focus"}</Button>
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
                "molecule.admin.vault.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="admin-fold-summary">
          How the Vault works — metadata here, values never shown
        </summary>
        <div className="admin-guide-body">
          <p>
            Secrets are envelope-encrypted by the Rust engine and
            released only to bound consumers. This page shows
            status and metadata only — values and wrapped keys
            are never returned or displayed, not even once.
            Creating, rotating, revoking, binding and KEK
            rotation require `vault:admin`; status and the
            metadata list require `vault:use` or `vault:admin`,
            enforced by the engine.
          </p>
          <p>
            Lose the KEK, lose the secrets — there is no escrow
            by default. A file-backed KEK is degraded mode, not
            equivalent to an OS-backed key store, and
            acknowledging it does not change that. Deleted means
            logically destroyed and unrecoverable through vault
            interfaces; no claim of physical erasure from all
            media is made.
          </p>
          <p>
            A failed refresh keeps each source's last-good data
            labelled stale; a failed first load is unavailable —
            never an empty list or a zero count. Unknown state
            and counts stay unknown, never guessed.
          </p>
        </div>
      </details>
      <VaultFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </VaultFocusContext.Provider>
    </div>
  );
}

export function VaultStaleBanner({
  stale,
}: {
  stale: Array<{ label: string; since: string }>;
}) {
  if (stale.length === 0) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the latest refresh failed for{" "}
      {stale.map((s) => `${s.label} (last successful load ${s.since})`).join(", ")}.
      The data below may no longer be current.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages
 *  (which may carry record detail) are never rendered. */
export function safeVaultError(
  error: ApiError | undefined | null,
): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "VALIDATION_FAILED"
        ? "The engine rejected the request as invalid"
        : code === "CONFLICT"
          ? "The vault record changed underneath this request"
          : "The vault request could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
