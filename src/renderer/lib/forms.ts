import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
} from "react";
import { registerNavGuard } from "./router";

/**
 * Form / validation primitives (Phase B, presentation only).
 *
 * These helpers validate format and requiredness in the UI. They NEVER
 * claim the backend accepted a value: submit through the preload bridge
 * and surface bridge errors verbatim (user-safe messages) via the toast
 * / ErrorState patterns. No auth/authz logic lives here.
 */

export type FormValues = Record<string, string>;

/** A validator returns an error message, or undefined when the value is valid. */
export type Validator = (value: string) => string | undefined;

/** Fails on empty / whitespace-only values. */
export const required =
  (message = "This field is required."): Validator =>
  (value) =>
    value.trim() ? undefined : message;

/**
 * Fails when the value is shorter than `min`. Empty values PASS, so
 * optional fields can use it — pair with `required` when the field
 * must be filled in.
 */
export const minLength =
  (min: number, message?: string): Validator =>
  (value) =>
    value === "" || value.length >= min
      ? undefined
      : (message ?? `Enter at least ${min} characters.`);

/** Fails when the value is longer than `max`. Empty values pass. */
export const maxLength =
  (max: number, message?: string): Validator =>
  (value) =>
    value.length <= max ? undefined : (message ?? `Enter at most ${max} characters.`);

/** Fails when the value is not an email address. Empty values pass. */
export const email =
  (message = "Enter a valid email address."): Validator =>
  (value) =>
    value.trim() === "" || /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value)
      ? undefined
      : message;

/** Fails when the value does not match `pattern`. Empty values pass. */
export const matchesPattern =
  (pattern: RegExp, message: string): Validator =>
  (value) =>
    value === "" || pattern.test(value) ? undefined : message;

/** Runs validators in order and returns the first error, if any. */
export const combineValidators =
  (...validators: Validator[]): Validator =>
  (value) => {
    for (const v of validators) {
      const error = v(value);
      if (error) return error;
    }
    return undefined;
  };

/** One entry of the validation summary: enough to label it and focus the field. */
export interface ValidationErrorItem {
  field: string;
  fieldId: string;
  label: string;
  message: string;
}

export interface FieldMeta {
  /** Human-readable label used in the validation summary. */
  label: string;
  /** DOM id of the field, used to focus it from the summary. */
  id: string;
}

export interface UseFormOptions<T extends FormValues> {
  initialValues: T;
  /** Label + DOM id per field, for the validation summary. Defaults: label = field name, id = field name. */
  fields?: Partial<Record<keyof T, FieldMeta>>;
  validators?: Partial<Record<keyof T, Validator | Validator[]>>;
  /** Validate a field when it loses focus. Defaults to true. */
  validateOnBlur?: boolean;
  /** Called with the values only after every validator passes. */
  onSubmit?: (values: T) => void | Promise<void>;
}

export interface UseFormResult<T extends FormValues> {
  values: T;
  errors: Partial<Record<keyof T, string>>;
  touched: Partial<Record<keyof T, boolean>>;
  /** True when any value differs from its initial value. */
  dirty: boolean;
  /** True when the last validation run found no errors. */
  isValid: boolean;
  isSubmitting: boolean;
  setValue: (field: keyof T, value: string) => void;
  setValues: (partial: Partial<T>) => void;
  /** Change handler for a field: pass to TextField / Select / Textarea onChange. */
  handleChange: (field: keyof T) => (e: { target: { value: string } }) => void;
  /** Blur handler for a field: validates it when validateOnBlur is on. */
  handleBlur: (field: keyof T) => () => void;
  /** Form submit handler: validates everything, then calls onSubmit. */
  handleSubmit: (e?: FormEvent) => void;
  validateField: (field: keyof T) => string | undefined;
  validateAll: () => boolean;
  resetForm: () => void;
  /**
   * A-D3: re-baseline the form to freshly loaded values. Sets the
   * values AND the dirty-comparison baseline, so seeding a form from
   * the engine does not mark it dirty — and Reset restores the seeded
   * values, not the proposed defaults the form started with.
   */
  resetBaseline: (values: T) => void;
  /**
   * Props to spread onto a field component, e.g.
   * `<TextField label="Username" {...form.fieldProps("username")} />`.
   * The field's DOM id defaults to the `fields` meta id, else the field name.
   */
  fieldProps: (field: keyof T, overrides?: { id?: string }) => {
    id: string;
    name: string;
    value: string;
    error: string | undefined;
    onChange: (e: { target: { value: string } }) => void;
    onBlur: () => void;
  };
  /** Current errors as summary items (empty when valid). */
  errorList: ValidationErrorItem[];
  /** Moves keyboard focus to a field by its DOM id. */
  focusField: (field: keyof T) => void;
}

function runValidators(
  validator: Validator | Validator[] | undefined,
  value: string,
): string | undefined {
  if (!validator) return undefined;
  const list = Array.isArray(validator) ? validator : [validator];
  for (const v of list) {
    const error = v(value);
    if (error) return error;
  }
  return undefined;
}

export function useForm<T extends FormValues>({
  initialValues,
  fields,
  validators,
  validateOnBlur = true,
  onSubmit,
}: UseFormOptions<T>): UseFormResult<T> {
  const initialRef = useRef(initialValues);
  const fieldsRef = useRef(fields);
  fieldsRef.current = fields;
  const validatorsRef = useRef(validators);
  validatorsRef.current = validators;
  const onSubmitRef = useRef(onSubmit);
  onSubmitRef.current = onSubmit;

  const [values, setValues] = useState<T>(initialValues);
  const [errors, setErrors] = useState<Partial<Record<keyof T, string>>>({});
  const [touched, setTouched] = useState<Partial<Record<keyof T, boolean>>>({});
  const [isSubmitting, setIsSubmitting] = useState(false);
  // Refs mirror state so setValue can re-validate live without reading
  // stale closures (and without side effects inside state updaters).
  const touchedRef = useRef(touched);
  touchedRef.current = touched;
  const errorsRef = useRef(errors);
  errorsRef.current = errors;

  const fieldMeta = useCallback((field: keyof T): FieldMeta => {
    const meta = fieldsRef.current?.[field];
    return { label: meta?.label ?? String(field), id: meta?.id ?? String(field) };
  }, []);

  const validateField = useCallback(
    (field: keyof T, value?: string): string | undefined => {
      const v = value ?? values[field];
      const error = runValidators(validatorsRef.current?.[field], v);
      setErrors((prev) => {
        if (prev[field] === error) return prev;
        const next = { ...prev };
        if (error) next[field] = error;
        else delete next[field];
        return next;
      });
      return error;
    },
    [values],
  );

  const validateAll = useCallback((): boolean => {
    const next: Partial<Record<keyof T, string>> = {};
    let valid = true;
    (Object.keys(values) as (keyof T)[]).forEach((field) => {
      const error = runValidators(validatorsRef.current?.[field], values[field]);
      if (error) {
        next[field] = error;
        valid = false;
      }
    });
    setErrors(next);
    return valid;
  }, [values]);

  const setValue = useCallback((field: keyof T, value: string) => {
    setValues((prev) => ({ ...prev, [field]: value }));
    // Re-validate live once a field has been touched or already has an
    // error, so a corrected value clears its message without waiting
    // for submit.
    if (touchedRef.current[field] || errorsRef.current[field]) {
      const error = runValidators(validatorsRef.current?.[field], value);
      setErrors((prevErrors) => {
        if (prevErrors[field] === error) return prevErrors;
        const next = { ...prevErrors };
        if (error) next[field] = error;
        else delete next[field];
        return next;
      });
    }
  }, []);

  const setValuesPartial = useCallback((partial: Partial<T>) => {
    setValues((prev) => ({ ...prev, ...partial }));
  }, []);

  const handleChange = useCallback(
    (field: keyof T) => (e: { target: { value: string } }) => {
      setValue(field, e.target.value);
    },
    [setValue],
  );

  const handleBlur = useCallback(
    (field: keyof T) => () => {
      setTouched((prev) => ({ ...prev, [field]: true }));
      if (validateOnBlur) validateField(field);
    },
    [validateField, validateOnBlur],
  );

  const handleSubmit = useCallback(
    (e?: FormEvent) => {
      e?.preventDefault();
      if (isSubmitting) return;
      setTouched((prev) => {
        const next = { ...prev };
        (Object.keys(values) as (keyof T)[]).forEach((f) => {
          next[f] = true;
        });
        return next;
      });
      if (!validateAll()) return;
      const submit = onSubmitRef.current;
      if (!submit) return;
      const result = submit(values);
      if (result instanceof Promise) {
        setIsSubmitting(true);
        void result.finally(() => setIsSubmitting(false));
      }
    },
    [isSubmitting, validateAll, values],
  );

  const resetForm = useCallback(() => {
    setValues(initialRef.current);
    setErrors({});
    setTouched({});
  }, []);

  const resetBaseline = useCallback((next: T) => {
    initialRef.current = next;
    setValues(next);
    setErrors({});
    setTouched({});
  }, []);

  const fieldProps = useCallback(
    (field: keyof T, overrides?: { id?: string }) => ({
      id: overrides?.id ?? fieldMeta(field).id,
      name: String(field),
      value: values[field],
      error: errors[field],
      onChange: handleChange(field),
      onBlur: handleBlur(field),
    }),
    [errors, fieldMeta, handleBlur, handleChange, values],
  );

  const focusField = useCallback(
    (field: keyof T) => {
      document.getElementById(fieldMeta(field).id)?.focus();
    },
    [fieldMeta],
  );

  const dirty = useMemo(
    () =>
      (Object.keys(initialRef.current) as (keyof T)[]).some(
        (k) => values[k] !== initialRef.current[k],
      ),
    [values],
  );

  const isValid = useMemo(
    () => Object.values(errors).every((e) => !e),
    [errors],
  );

  const errorList = useMemo<ValidationErrorItem[]>(
    () =>
      (Object.keys(errors) as (keyof T)[])
        .filter((f) => errors[f])
        .map((f) => {
          const meta = fieldMeta(f);
          return {
            field: String(f),
            fieldId: meta.id,
            label: meta.label,
            message: errors[f] as string,
          };
        }),
    [errors, fieldMeta],
  );

  return {
    values,
    errors,
    touched,
    dirty,
    isValid,
    isSubmitting,
    setValue,
    setValues: setValuesPartial,
    handleChange,
    handleBlur,
    handleSubmit,
    validateField: (field: keyof T) => validateField(field),
    validateAll,
    resetForm,
    resetBaseline,
    fieldProps,
    errorList,
    focusField,
  };
}

/* ---------- Unsaved-changes guard ---------- */

export interface UnsavedChanges {
  /** True while a navigation attempt is waiting on confirmation. */
  hasPendingNavigation: boolean;
  /**
   * Call instead of navigating directly. Runs `proceed` immediately when
   * the form is clean; otherwise stores it and opens the confirmation
   * dialog (render a ConfirmDialog with open={hasPendingNavigation}).
   */
  requestLeave: (proceed: () => void) => void;
  /** Runs the stored navigation and closes the dialog. */
  confirmLeave: () => void;
  /** Discards the stored navigation and closes the dialog. */
  cancelLeave: () => void;
}

/**
 * Dirty tracking + a confirm-before-leave guard. Also registers a
 * `beforeunload` handler while dirty, so closing/reloading the window
 * prompts the same way. Render the confirmation with ConfirmDialog:
 *
 *   const unsaved = useUnsavedChanges(form.dirty);
 *   <ConfirmDialog open={unsaved.hasPendingNavigation} title="Discard changes?"
 *     description="You have unsaved changes. Leaving will discard them."
 *     confirmLabel="Discard changes" onConfirm={unsaved.confirmLeave}
 *     onCancel={unsaved.cancelLeave} />
 */
export function useUnsavedChanges(isDirty: boolean): UnsavedChanges {
  const pendingRef = useRef<(() => void) | null>(null);
  const [hasPendingNavigation, setHasPendingNavigation] = useState(false);

  useEffect(() => {
    if (!isDirty) return;
    const onBeforeUnload = (e: BeforeUnloadEvent) => {
      e.preventDefault();
      e.returnValue = "";
    };
    window.addEventListener("beforeunload", onBeforeUnload);
    return () => window.removeEventListener("beforeunload", onBeforeUnload);
  }, [isDirty]);

  const requestLeave = useCallback(
    (proceed: () => void) => {
      if (!isDirty) {
        proceed();
        return;
      }
      pendingRef.current = proceed;
      setHasPendingNavigation(true);
    },
    [isDirty],
  );

  const confirmLeave = useCallback(() => {
    const proceed = pendingRef.current;
    pendingRef.current = null;
    setHasPendingNavigation(false);
    proceed?.();
  }, []);

  const cancelLeave = useCallback(() => {
    pendingRef.current = null;
    setHasPendingNavigation(false);
  }, []);

  return { hasPendingNavigation, requestLeave, confirmLeave, cancelLeave };
}

/**
 * A-D2: wire a dirty page form into sidebar navigation. While the
 * form is dirty, `navigate()` (used by every sidebar item) is held
 * and the App-level discard dialog is shown instead; confirming
 * navigates. Registering is scoped to the mounted page — the guard
 * is cleared on unmount.
 */
export function useNavGuard(isDirty: boolean): void {
  const dirtyRef = useRef(isDirty);
  dirtyRef.current = isDirty;
  useEffect(() => {
    registerNavGuard(() => dirtyRef.current);
    return () => registerNavGuard(null);
  }, []);
}
