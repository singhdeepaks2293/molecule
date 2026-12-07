import { useEffect, useRef, useState, type ReactNode } from "react";
import { Button, TextField } from "./primitives";
import { Icon } from "./icons";

/* ---------- Dialog (modal, focus trap, Esc to close, focus return) ---------- */

function focusableIn(root: HTMLElement): HTMLElement[] {
  return Array.from(
    root.querySelectorAll<HTMLElement>(
      'button, input, select, textarea, a[href], [tabindex]:not([tabindex="-1"])',
    ),
  ).filter((el) => !el.hasAttribute("disabled") && el.getClientRects().length > 0);
}

export function Dialog({
  title,
  children,
  onClose,
  actions,
  size = "default",
}: {
  title: string;
  children: ReactNode;
  onClose: () => void;
  actions?: ReactNode;
  size?: "default" | "large";
}) {
  const ref = useRef<HTMLDivElement>(null);
  // Keep the latest onClose without re-running the mount effect when the
  // parent passes a new inline callback on every render.
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    const previouslyFocused = document.activeElement as HTMLElement | null;
    const dialog = ref.current;
    if (dialog) {
      const first = focusableIn(dialog)[0];
      (first ?? dialog).focus();
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onCloseRef.current();
        return;
      }
      if (e.key !== "Tab" || !dialog) return;
      const items = focusableIn(dialog);
      if (items.length === 0) {
        e.preventDefault();
        return;
      }
      const firstEl = items[0];
      const lastEl = items[items.length - 1];
      if (e.shiftKey && document.activeElement === firstEl) {
        e.preventDefault();
        lastEl.focus();
      } else if (!e.shiftKey && document.activeElement === lastEl) {
        e.preventDefault();
        firstEl.focus();
      }
    };
    // Capture phase so Esc works even if a control inside stops propagation.
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("keydown", onKey, true);
      if (previouslyFocused && document.contains(previouslyFocused)) {
        previouslyFocused.focus();
      }
    };
  }, []);

  return (
    <div className="dialog-overlay" role="presentation" onClick={() => onCloseRef.current()}>
      <div
        ref={ref}
        className="dialog"
        role="dialog"
        aria-modal="true"
        aria-label={title}
        tabIndex={-1}
        data-size={size}
        onClick={(e) => e.stopPropagation()}
      >
        <header className="dialog-header">
          <h2>{title}</h2>
          <button
            type="button"
            className="dialog-close"
            aria-label="Close dialog"
            onClick={() => onCloseRef.current()}
          >
            <Icon name="close" size={16} />
          </button>
        </header>
        <div className="dialog-body">{children}</div>
        {actions ? <footer className="dialog-footer">{actions}</footer> : null}
      </div>
    </div>
  );
}

/* ---------- ConfirmDialog (destructive-action confirmation) ---------- */

export function ConfirmDialog({
  open,
  title,
  description,
  confirmLabel,
  cancelLabel = "Cancel",
  onConfirm,
  onCancel,
  danger = true,
  requireTypedText,
  typedTextLabel,
  loading = false,
}: {
  /** Rendered only when true; returns null otherwise. */
  open: boolean;
  title: string;
  description: ReactNode;
  /** Label of the confirming button, e.g. "Delete user". */
  confirmLabel: string;
  cancelLabel?: string;
  onConfirm: () => void;
  onCancel: () => void;
  /** Danger styling on the confirm button. Defaults to true. */
  danger?: boolean;
  /**
   * When set, the user must type this exact text before the confirm
   * button enables — use for irreversible destructive actions.
   */
  requireTypedText?: string;
  typedTextLabel?: string;
  loading?: boolean;
}) {
  const [typed, setTyped] = useState("");
  useEffect(() => {
    if (open) setTyped("");
  }, [open ]);
  if (!open) return null;
  const canConfirm = !loading && (!requireTypedText || typed === requireTypedText);
  return (
    <Dialog
      title={title}
      onClose={onCancel}
      actions={
        <>
          <Button onClick={onCancel} disabled={loading}>
            {cancelLabel}
          </Button>
          <Button
            variant={danger ? "danger" : "primary"}
            onClick={onConfirm}
            disabled={!canConfirm}
            loading={loading}
          >
            {confirmLabel}
          </Button>
        </>
      }
    >
      <div className="confirm-description">{description}</div>
      {requireTypedText ? (
        <TextField
          id="confirm-typed-text"
          label={typedTextLabel ?? `Type “${requireTypedText}” to confirm`}
          hint="This must match exactly, including capitalisation."
          value={typed}
          onChange={(e) => setTyped(e.target.value)}
          autoComplete="off"
        />
      ) : null}
    </Dialog>
  );
}

/* ---------- Toasts ---------- */

export interface ToastAction {
  label: string;
  onClick: () => void;
}

export interface ToastItem {
  id: number;
  kind: "success" | "info" | "warning" | "error";
  message: string;
  action?: ToastAction;
}

export function ToastList({
  toasts,
  onDismiss,
}: {
  toasts: ToastItem[];
  onDismiss?: (id: number) => void;
}) {
  return (
    <div className="toast-list" aria-label="Notifications">
      {toasts.map((t) => (
        <div
          key={t.id}
          className="toast"
          data-kind={t.kind}
          data-state={t.kind}
          role={t.kind === "error" ? "alert" : "status"}
        >
          <span className="toast-message">{t.message}</span>
          {t.action ? (
            <button type="button" className="toast-action" onClick={t.action.onClick}>
              {t.action.label}
            </button>
          ) : null}
          {onDismiss ? (
            <button
              type="button"
              className="toast-dismiss"
              aria-label="Dismiss notification"
              onClick={() => onDismiss(t.id)}
            >
              <Icon name="close" size={16} />
            </button>
          ) : null}
        </div>
      ))}
    </div>
  );
}

/* ---------- Skeletons / loading ---------- */

export function Skeleton({ lines = 3, label = "Loading" }: { lines?: number; label?: string }) {
  return (
    <div className="skeleton" data-state="loading" role="status" aria-label={label}>
      {Array.from({ length: lines }, (_, i) => (
        <div key={i} className="skeleton-line" />
      ))}
    </div>
  );
}

export function LoadingState({ label = "Loading…" }: { label?: string }) {
  return (
    <div className="state-block" data-state="loading" role="status" aria-live="polite">
      <div className="spinner" aria-hidden="true" />
      <p>{label}</p>
    </div>
  );
}

/* ---------- Empty / error states (never fake data) ---------- */

export function EmptyState({
  title,
  description,
  action,
}: {
  title: string;
  description: ReactNode;
  action?: ReactNode;
}) {
  return (
    <div className="state-block" data-state="empty">
      <div className="state-icon" aria-hidden="true">
        <Icon name="doc" size={20} />
      </div>
      <h2>{title}</h2>
      <p>{description}</p>
      {action ? <div className="state-action">{action}</div> : null}
    </div>
  );
}

export function ErrorState({
  title,
  description,
  details,
  onRetry,
  retryLabel = "Try again",
}: {
  title: string;
  description: ReactNode;
  /** Optional technical detail (e.g. a bridge error message), shown verbatim. */
  details?: string;
  onRetry?: () => void;
  retryLabel?: string;
}) {
  return (
    <div className="state-block" data-state="error" role="alert">
      <div className="state-icon state-icon-danger" aria-hidden="true">
        <Icon name="alert" size={20} />
      </div>
      <h2>{title}</h2>
      <p>{description}</p>
      {details ? <p className="mono state-details">{details}</p> : null}
      {onRetry ? (
        <div className="state-action">
          <Button onClick={onRetry}>{retryLabel}</Button>
        </div>
      ) : null}
    </div>
  );
}
