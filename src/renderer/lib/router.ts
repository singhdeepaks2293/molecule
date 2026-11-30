import { useEffect, useState } from "react";

/** Tiny hash router — no dependency. Routes are plain hash paths. */
export function useHashRoute(): string {
  const [route, setRoute] = useState(() =>
    window.location.hash.replace(/^#/, "") || "/login",
  );
  useEffect(() => {
    const onChange = () => {
      setRoute(window.location.hash.replace(/^#/, "") || "/login");
    };
    window.addEventListener("hashchange", onChange);
    return () => window.removeEventListener("hashchange", onChange);
  }, []);
  return route;
}

/**
 * A-D2: a page with unsaved changes can register a navigation guard
 * (see `useNavGuard` in forms.ts). While a guard reports dirty,
 * `navigate()` holds the navigation and notifies the App-level
 * listener, which shows the discard dialog; the dialog confirms via
 * `navigateForce()`. Only one page is mounted at a time, so a single
 * module-level guard is enough. Direct hash edits / reloads bypass
 * this (the `beforeunload` handler in forms.ts covers reloads).
 */
let navGuard: (() => boolean) | null = null;
let navBlockedListener: ((path: string) => void) | null = null;

export function registerNavGuard(guard: (() => boolean) | null): void {
  navGuard = guard;
}

export function onNavBlocked(cb: ((path: string) => void) | null): void {
  navBlockedListener = cb;
}

export function navigate(path: string): void {
  if (navGuard?.()) {
    navBlockedListener?.(path);
    return;
  }
  window.location.hash = `#${path}`;
}

/** Navigate even when a dirty-form guard is registered (used after
 *  the user confirms discarding their changes). */
export function navigateForce(path: string): void {
  window.location.hash = `#${path}`;
}
