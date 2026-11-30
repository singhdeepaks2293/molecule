import {
  createContext,
  useCallback,
  useContext,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { ToastList, type ToastAction, type ToastItem } from "../components/feedback";

type ToastKind = ToastItem["kind"];

export interface NotifyOptions {
  /** Auto-dismiss delay in ms. Defaults to 5000 (8000 for errors). */
  durationMs?: number;
  /** Optional action button rendered on the toast. */
  action?: ToastAction;
}

interface ToastContextValue {
  /** Show a toast. Messages must be concise, actionable, and user-safe;
   *  bridge error text is passed through verbatim by the caller. */
  notify: (kind: ToastKind, message: string, options?: NotifyOptions) => void;
  success: (message: string, options?: NotifyOptions) => void;
  info: (message: string, options?: NotifyOptions) => void;
  warning: (message: string, options?: NotifyOptions) => void;
  error: (message: string, options?: NotifyOptions) => void;
  dismiss: (id: number) => void;
}

const ToastContext = createContext<ToastContextValue>({
  notify: () => undefined,
  success: () => undefined,
  info: () => undefined,
  warning: () => undefined,
  error: () => undefined,
  dismiss: () => undefined,
});

export function useToast(): ToastContextValue {
  return useContext(ToastContext);
}

const MAX_TOASTS = 5;

export function ToastProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const nextId = useRef(0);
  const timers = useRef(new Map<number, number>());

  const dismiss = useCallback((id: number) => {
    const timer = timers.current.get(id);
    if (timer !== undefined) {
      window.clearTimeout(timer);
      timers.current.delete(id);
    }
    setToasts((t) => t.filter((x) => x.id !== id));
  }, []);

  const notify = useCallback(
    (kind: ToastKind, message: string, options?: NotifyOptions) => {
      nextId.current += 1;
      const id = nextId.current;
      const durationMs = options?.durationMs ?? (kind === "error" ? 8000 : 5000);
      setToasts((t) => {
        const next = [...t, { id, kind, message, action: options?.action }];
        // Cap the stack: drop the oldest toast (and its timer) first.
        while (next.length > MAX_TOASTS) {
          const dropped = next.shift();
          if (dropped) {
            const timer = timers.current.get(dropped.id);
            if (timer !== undefined) {
              window.clearTimeout(timer);
              timers.current.delete(dropped.id);
            }
          }
        }
        return next;
      });
      timers.current.set(
        id,
        window.setTimeout(() => dismiss(id), durationMs),
      );
    },
    [dismiss],
  );

  const success = useCallback(
    (message: string, options?: NotifyOptions) => notify("success", message, options),
    [notify],
  );
  const info = useCallback(
    (message: string, options?: NotifyOptions) => notify("info", message, options),
    [notify],
  );
  const warning = useCallback(
    (message: string, options?: NotifyOptions) => notify("warning", message, options),
    [notify],
  );
  const error = useCallback(
    (message: string, options?: NotifyOptions) => notify("error", message, options),
    [notify],
  );

  return (
    <ToastContext.Provider value={{ notify, success, info, warning, error, dismiss }}>
      {children}
      <ToastList toasts={toasts} onDismiss={dismiss} />
    </ToastContext.Provider>
  );
}
