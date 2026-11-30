import {
  useRef,
  useState,
  type ButtonHTMLAttributes,
  type InputHTMLAttributes,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
  type SelectHTMLAttributes,
  type TextareaHTMLAttributes,
} from "react";
import type { ValidationErrorItem } from "../lib/forms";

export type { ValidationErrorItem };

/* ---------- Button ---------- */

type ButtonVariant = "primary" | "secondary" | "danger" | "ghost";

interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  /** Shows a spinner, sets aria-busy, and disables the button while true. */
  loading?: boolean;
}

export function Button({
  variant = "secondary",
  type = "button",
  loading = false,
  disabled,
  children,
  ...props
}: ButtonProps) {
  return (
    <button
      type={type}
      data-variant={variant}
      disabled={disabled || loading}
      aria-busy={loading || undefined}
      {...props}
    >
      {loading ? <span className="button-spinner" aria-hidden="true" /> : null}
      {children}
    </button>
  );
}

/* ---------- Shared field chrome (label + hint + error) ---------- */

function fieldDescribedBy(id: string, hint?: string, error?: string): string {
  return [hint ? `${id}-hint` : null, error ? `${id}-error` : null]
    .filter(Boolean)
    .join(" ");
}

function FieldLabel({ id, label, required }: { id: string; label: string; required?: boolean }) {
  return (
    <label className="field-label" htmlFor={id}>
      {label}
      {required ? <span aria-hidden="true"> *</span> : null}
    </label>
  );
}

function FieldHint({ id, hint }: { id: string; hint?: string }) {
  if (!hint) return null;
  return (
    <p id={`${id}-hint`} className="field-hint">
      {hint}
    </p>
  );
}

function FieldError({ id, error }: { id: string; error?: string }) {
  if (!error) return null;
  return (
    <p id={`${id}-error`} className="field-error" role="alert">
      {error}
    </p>
  );
}

/* ---------- Text field (label + hint + error + show/hide) ---------- */

interface TextFieldProps extends InputHTMLAttributes<HTMLInputElement> {
  label: string;
  hint?: string;
  error?: string;
  allowShowHide?: boolean;
}

export function TextField({
  label,
  hint,
  error,
  allowShowHide,
  id,
  type = "text",
  ...props
}: TextFieldProps) {
  const [visible, setVisible] = useState(false);
  const inputType = allowShowHide && type === "password" ? (visible ? "text" : "password") : type;
  const describedBy = id ? fieldDescribedBy(id, hint, error) : "";
  return (
    <div className="field">
      {id ? <FieldLabel id={id} label={label} required={props.required} /> : null}
      <div className="field-row">
        <input
          id={id}
          className="field-input"
          type={inputType}
          aria-invalid={Boolean(error)}
          aria-describedby={describedBy || undefined}
          {...props}
        />
        {allowShowHide && type === "password" ? (
          <button
            type="button"
            className="field-toggle"
            aria-label={visible ? "Hide password" : "Show password"}
            aria-pressed={visible}
            onClick={() => setVisible((v) => !v)}
          >
            {visible ? "Hide" : "Show"}
          </button>
        ) : null}
      </div>
      {id ? <FieldHint id={id} hint={hint} /> : null}
      {id ? <FieldError id={id} error={error} /> : null}
    </div>
  );
}

/* ---------- Select (themed, readable in dark and light) ---------- */

export interface SelectOption {
  value: string;
  label: string;
  disabled?: boolean;
}

interface SelectProps extends Omit<SelectHTMLAttributes<HTMLSelectElement>, "children"> {
  id: string;
  label: string;
  hint?: string;
  error?: string;
  /** Options to render. Ignored when `children` (raw <option> elements) are given. */
  options?: (string | SelectOption)[];
  /** Renders a disabled empty option with this text as the first entry. */
  placeholder?: string;
  children?: ReactNode;
}

export function Select({
  id,
  label,
  hint,
  error,
  options,
  placeholder,
  children,
  ...props
}: SelectProps) {
  return (
    <div className="field">
      <FieldLabel id={id} label={label} required={props.required} />
      <select
        id={id}
        className="field-input field-select"
        aria-invalid={Boolean(error)}
        aria-describedby={fieldDescribedBy(id, hint, error) || undefined}
        {...props}
      >
        {placeholder ? (
          <option value="" disabled>
            {placeholder}
          </option>
        ) : null}
        {children ??
          options?.map((o) =>
            typeof o === "string" ? (
              <option key={o} value={o}>
                {o}
              </option>
            ) : (
              <option key={o.value} value={o.value} disabled={o.disabled}>
                {o.label}
              </option>
            ),
          )}
      </select>
      <FieldHint id={id} hint={hint} />
      <FieldError id={id} error={error} />
    </div>
  );
}

/* ---------- Textarea ---------- */

interface TextareaProps extends TextareaHTMLAttributes<HTMLTextAreaElement> {
  id: string;
  label: string;
  hint?: string;
  error?: string;
}

export function Textarea({ id, label, hint, error, rows = 4, ...props }: TextareaProps) {
  return (
    <div className="field">
      <FieldLabel id={id} label={label} required={props.required} />
      <textarea
        id={id}
        className="field-input field-textarea"
        rows={rows}
        aria-invalid={Boolean(error)}
        aria-describedby={fieldDescribedBy(id, hint, error) || undefined}
        {...props}
      />
      <FieldHint id={id} hint={hint} />
      <FieldError id={id} error={error} />
    </div>
  );
}

/* ---------- Search field (with clear button) ---------- */

export function SearchField({
  id,
  label,
  placeholder,
  value,
  onChange,
  onClear,
  disabled,
}: {
  id: string;
  label: string;
  placeholder?: string;
  value: string;
  onChange: (value: string) => void;
  onClear?: () => void;
  disabled?: boolean;
}) {
  return (
    <div className="search-field">
      <label className="visually-hidden" htmlFor={id}>
        {label}
      </label>
      <input
        id={id}
        className="field-input"
        type="search"
        placeholder={placeholder ?? label}
        value={value}
        disabled={disabled}
        onChange={(e) => onChange(e.target.value)}
      />
      {value ? (
        <button
          type="button"
          className="search-clear"
          aria-label={`Clear ${label}`}
          disabled={disabled}
          onClick={() => {
            onChange("");
            onClear?.();
          }}
        >
          ✕
        </button>
      ) : null}
    </div>
  );
}

/* ---------- Filter controls ---------- */

export function FilterSelect({
  id,
  label,
  value,
  onChange,
  options,
  allLabel = "All",
}: {
  id: string;
  label: string;
  value: string;
  onChange: (value: string) => void;
  options: (string | SelectOption)[];
  /** Label for the "no filter" option (value ""). Defaults to "All". */
  allLabel?: string;
}) {
  return (
    <label className="filter-select" htmlFor={id}>
      <span className="filter-select-label">{label}</span>
      <select
        id={id}
        className="field-input"
        value={value}
        onChange={(e) => onChange(e.target.value)}
      >
        <option value="">{allLabel}</option>
        {options.map((o) =>
          typeof o === "string" ? (
            <option key={o} value={o}>
              {o}
            </option>
          ) : (
            <option key={o.value} value={o.value}>
              {o.label}
            </option>
          ),
        )}
      </select>
    </label>
  );
}

export function FilterBar({
  label = "Filters",
  onClearAll,
  hasActiveFilters = false,
  children,
}: {
  label?: string;
  onClearAll?: () => void;
  hasActiveFilters?: boolean;
  children: ReactNode;
}) {
  return (
    <div className="filter-bar" role="group" aria-label={label}>
      {children}
      {hasActiveFilters && onClearAll ? (
        <Button variant="ghost" onClick={onClearAll}>
          Clear filters
        </Button>
      ) : null}
    </div>
  );
}

/* ---------- Card ---------- */

export function Card({
  title,
  actions,
  children,
  className = "",
}: {
  title?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  return (
    <section className={`card ${className}`} aria-label={typeof title === "string" ? title : undefined}>
      {title ? (
        <header className="card-header">
          <h2 className="card-title">{title}</h2>
          {actions ? <div className="card-actions">{actions}</div> : null}
        </header>
      ) : null}
      <div className="card-body">{children}</div>
    </section>
  );
}

/* ---------- Badge / status (text + icon, never colour alone) ---------- */

export type BadgeTone = "ok" | "warning" | "danger" | "info" | "muted";

const BADGE_ICON: Record<BadgeTone, string> = {
  ok: "●",
  warning: "▲",
  danger: "■",
  info: "ℹ",
  muted: "○",
};

export function Badge({ tone, children }: { tone: BadgeTone; children: ReactNode }) {
  return (
    <span className="badge" data-tone={tone}>
      <span aria-hidden="true">{BADGE_ICON[tone]}</span> {children}
    </span>
  );
}

export function ServiceStateBadge({ state }: { state: string }) {
  const tone: BadgeTone =
    state === "running"
      ? "ok"
      : state === "degraded"
        ? "warning"
        : state === "stopped" || state === "unavailable"
          ? "danger"
          : "muted";
  const label =
    state === "running"
      ? "Running"
      : state === "stopped"
        ? "Stopped"
        : state === "degraded"
          ? "Degraded"
          : state === "unavailable"
            ? "Unavailable"
            : state === "not-implemented"
              ? "Not implemented"
              : "Not configured";
  return <Badge tone={tone}>{label}</Badge>;
}

/* ---------- Tabs (arrow-key navigation, roving tabindex) ---------- */

export function Tabs({
  tabs,
  active,
  onChange,
  ariaLabel = "Sections",
}: {
  tabs: { id: string; label: string }[];
  active: string;
  onChange: (id: string) => void;
  ariaLabel?: string;
}) {
  const listRef = useRef<HTMLDivElement>(null);
  const activeIndex = Math.max(
    0,
    tabs.findIndex((t) => t.id === active),
  );

  const focusTab = (index: number) => {
    const el = listRef.current?.querySelectorAll<HTMLElement>('[role="tab"]')[index];
    el?.focus();
  };

  const onKeyDown = (e: ReactKeyboardEvent<HTMLButtonElement>, index: number) => {
    let next: number | null = null;
    if (e.key === "ArrowRight" || e.key === "ArrowDown") {
      next = (index + 1) % tabs.length;
    } else if (e.key === "ArrowLeft" || e.key === "ArrowUp") {
      next = (index - 1 + tabs.length) % tabs.length;
    } else if (e.key === "Home") {
      next = 0;
    } else if (e.key === "End") {
      next = tabs.length - 1;
    }
    if (next !== null) {
      e.preventDefault();
      onChange(tabs[next].id);
      focusTab(next);
    }
  };

  return (
    <div ref={listRef} className="tabs" role="tablist" aria-label={ariaLabel}>
      {tabs.map((t, i) => (
        <button
          key={t.id}
          type="button"
          role="tab"
          aria-selected={active === t.id}
          tabIndex={i === activeIndex ? 0 : -1}
          className="tab"
          data-active={active === t.id}
          onClick={() => onChange(t.id)}
          onKeyDown={(e) => onKeyDown(e, i)}
        >
          {t.label}
        </button>
      ))}
    </div>
  );
}

/* ---------- Validation summary (links focus the failing field) ---------- */

export function ValidationSummary({
  errors,
  title = "There is a problem",
  description,
}: {
  errors: ValidationErrorItem[];
  title?: string;
  description?: string;
}) {
  if (errors.length === 0) return null;
  const focusField = (fieldId: string) => {
    document.getElementById(fieldId)?.focus();
  };
  return (
    <div className="validation-summary" role="alert" aria-label={title}>
      <p className="validation-summary-title">{title}</p>
      {description ? <p className="validation-summary-text">{description}</p> : null}
      <ul className="validation-summary-list">
        {errors.map((e) => (
          <li key={e.fieldId}>
            <button
              type="button"
              className="link-button validation-summary-link"
              onClick={() => focusField(e.fieldId)}
            >
              {e.label}: {e.message}
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}

/* ---------- Page header ---------- */

export function PageHeader({
  title,
  description,
  actions,
}: {
  title: string;
  description?: string;
  actions?: ReactNode;
}) {
  return (
    <header className="page-header">
      <div>
        <h1 className="page-title">{title}</h1>
        {description ? <p className="page-description">{description}</p> : null}
      </div>
      {actions ? <div className="page-header-actions">{actions}</div> : null}
    </header>
  );
}
