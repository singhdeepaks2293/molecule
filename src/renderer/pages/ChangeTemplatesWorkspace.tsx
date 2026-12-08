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
 * ITSM Change Templates workspace (#62): standard-change
 * templates in one scoped shell
 * (`.itsm--scoped itsm--change-templates`), macOS-clean,
 * ledger-first.
 *
 * Focus is a reversible overlay collapsing only secondary
 * folds (guide, template-scope panel); the template ledger,
 * create/duplicate/deactivate actions, errors, stale and
 * permission explanations are never hidden. Expanding a
 * collapsed fold exits focus and restores prior fold state.
 *
 * Honesty: the engine lists only the latest version of each
 * template id (inactive included here) and reports that
 * total; older versions are not listed and their absence is
 * not a claim they do not exist. There is no edit and no
 * version 2 of an existing id — duplicating mints a new id
 * at version 1, and in-flight instances keep their pinned
 * template and version. An approval policy id is a stored
 * reference only; there is no per-template pre-approved-by
 * field, and a deviation voids pre-approval. Unknown risk
 * stays unknown. A failed refresh keeps the last successful
 * list labelled stale; a first-load failure is unavailable,
 * never zero templates. Raw engine error messages are never
 * rendered.
 */

const ChangeTemplatesFocusContext = createContext<{
  focus: boolean;
  exitFocus: () => void;
}>({ focus: false, exitFocus: () => {} });

export function ChangeTemplatesSecondary({
  title,
  children,
  defaultOpen = false,
}: {
  title: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  const { focus, exitFocus } = useContext(ChangeTemplatesFocusContext);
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

export function ChangeTemplatesWorkspace({
  children,
}: {
  children: ReactNode;
}) {
  const [focus, setFocus] = useState(() => {
    try {
      return (
        localStorage.getItem("molecule.itsm.changeTemplates.focus.v1") ===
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
        localStorage.getItem("molecule.itsm.changeTemplates.guide.v1") ===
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
        "molecule.itsm.changeTemplates.focus.v1",
        next ? "1" : "0",
      );
    } catch {
      /* session only */
    }
  };
  return (
    <div
      className={`itsm-workspace itsm--scoped itsm--change-templates${
        focus ? " itsm--focus" : ""
      }`}
    >
      <nav className="itsm-subtabs" aria-label="ITSM Change Templates">
        <button
          type="button"
          className="itsm-subtab"
          onClick={() => navigate("/app/changes")}
        >
          Changes
        </button>
        <button
          type="button"
          className="itsm-subtab"
          onClick={() => navigate("/app/changes/calendar")}
        >
          Change Calendar
        </button>
        <span className="itsm-subtab itsm-subtab--current" aria-current="page">
          Change Templates
        </span>
        <span className="itsm-subtabs-spacer" />
        <Button
          aria-pressed={focus}
          title="Collapse secondary panels and keep the template ledger in view"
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
                "molecule.itsm.changeTemplates.guide.v1",
                open ? "1" : "0",
              );
            } catch {
              /* session only */
            }
          }
        }}
      >
        <summary className="itsm-fold-summary">
          How Change Templates work — latest version only, no edit, deviation voids pre-approval
        </summary>
        <div className="itsm-guide-body">
          <p>
            A template is a pre-approved, low-risk, repeatable
            procedure a Standard change instantiates. The engine
            lists only the latest version of each template id,
            inactive templates included; older versions are not
            listed, and their absence here is not a claim they do
            not exist. There is no edit: duplicating mints a new
            template id at version 1, and in-flight instances keep
            their pinned template and version. Deactivating retires
            a template for new Standard changes without touching
            in-flight instances.
          </p>
          <p>
            An approval policy id is a stored reference only —
            there is no per-template pre-approved-by field. Running
            outside the allowed windows, touching a CI outside the
            allowed scope, or exceeding the risk ceiling voids
            pre-approval and routes the instance as Normal. A
            failed refresh keeps the last successful list labelled
            stale. Design-preview rows are labelled preview data.
          </p>
        </div>
      </details>
      <ChangeTemplatesFocusContext.Provider
        value={{ focus, exitFocus: () => setFocusPersisted(false) }}
      >
        {children}
      </ChangeTemplatesFocusContext.Provider>
    </div>
  );
}

/** Stale-load guard: failed refresh after a successful load keeps
 *  last-good data labelled stale; superseded responses never
 *  overwrite newer data. */
export function useChangeTemplatesLoad() {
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

export function ChangeTemplatesStaleBanner({
  staleSince,
}: {
  staleSince: string | null;
}) {
  if (!staleSince) return null;
  return (
    <p className="form-note" role="alert">
      Stale data — the last successful load was {staleSince} and the latest
      refresh failed. The templates below may no longer be current; an
      empty-looking list is not a claim that no templates exist.
    </p>
  );
}

/** Safe error category + stable code; raw engine messages (which may
 *  carry record detail) are never rendered. */
export function safeChangeTemplateError(
  error: ApiError | undefined | null,
): string {
  const code = error?.code ?? "";
  const category =
    code === "PERMISSION_DENIED"
      ? "Permission denied"
      : code === "CONFLICT"
        ? "Conflict — the template changed since it was loaded; reload and retry"
        : code === "VALIDATION_FAILED"
          ? "The engine rejected the input as invalid"
          : "The template action could not be completed";
  return /^[A-Z_]+$/.test(code) ? `${category} (${code})` : category;
}
