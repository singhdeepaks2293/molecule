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
 * ITSM Custom Fields workspace (#63): incident custom-field
 * definitions in one scoped shell
 * (`.itsm--scoped itsm--custom-fields`), macOS-clean,
 * ledger-first.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, definition-scope panel); the definition ledger,
 * create/edit/deprecate/check-values actions, errors, stale and
 * permission explanations are never hidden. Expanding a
 * collapsed fold exits focus and restores prior fold state.
 *
 * Honesty: this page manages incident-record definitions
 * only (active and deprecated); the engine also supports
 * definitions for other record types, which are not loaded
 * or shown here, so their absence is not a claim none
 * exist. Key and field type are immutable; deprecating
 * preserves existing stored values and refuses new ones —
 * values are never deleted or coerced, and the value check
 * only re-validates, it never rewrites. There is no delete
 * and no rename. Unknown status stays unknown. A failed
 * refresh keeps the last successful list labelled stale; a
 * first-load failure is unavailable, never zero definitions.
 * Raw engine error messages are never rendered.
 */

const CustomFieldsFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function CustomFieldsSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(CustomFieldsFocusContext);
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

export function CustomFieldsWorkspace({
  children,
}: {
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return (
        localStorage.getItem("molecule.itsm.customFields.focus.v1") ===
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
        localStorage.getItem("molecule.itsm.customFields.guide.v1") ===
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
        "molecule.itsm.customFields.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--custom-fields${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM Custom Fields">
        <button
          type="button"
          className="itsm-subtab"
          onClick={() => navigate("/app/incidents")}
        >
          Incidents
        </button>
        <span className="itsm-subtab itsm-subtab--current" aria-current="page">
          Custom Fields
        </span>
        <span className="itsm-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the definition ledger in view"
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
                "molecule.itsm.customFields.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How Custom Fields work — incident definitions only, key/type immutable, deprecate preserves values</summary>
        <div className="itsm-guide-body">
          <p>
            This page manages custom-field definitions for
            incident records only, active and deprecated. The
            engine also supports definitions for other record
            types; they are not loaded or shown here, so their
            absence is not a claim none exist. Key and field
            type are immutable once created, and there is no
            delete and no rename.
          </p>
          <p>
            Deprecating a definition preserves existing stored
            values and refuses new ones; retiring an enum
            option likewise keeps stored values. The value
            check only re-validates stored values against the
            current definition — it never rewrites, deletes, or
            coerces a value. A failed refresh keeps the last
            successful list labelled stale. Design-preview rows
            are labelled preview data.
          </p>
        </div>
      </details>
      <CustomFieldsFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </CustomFieldsFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function useCustomFieldsLoad() {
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

export function CustomFieldsStaleBanner({
  staleSince,
}: {
  staleSince: string | null;
}) {
  if (!staleSince) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the last successful load was {staleSince} and the latest
      refresh failed. The definitions below may no longer be current; an
      empty-looking list is not a claim that no definitions exist.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages (which may
 *  carry record detail) are never rendered. */
export function safeCustomFieldError(
  error: ApiError | undefined | null,
): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "CONFLICT"
        ? "Conflict — the definition changed since it was loaded; reload and retry"
        : code === "VALIDATION_FAILED"
          ? "The engine rejected the input as invalid"
          : "The custom-field action could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
