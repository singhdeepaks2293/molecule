/**
 * Drawn SVG icons for the Blueprint world.
 *
 * One consistent stroke (1.8px, round caps/joins, currentColor),
 * 24x24 viewBox, no fill. Icons are authored here — never unicode
 * glyphs as icons (craft-floor ban) and never an emoji.
 *
 * `NavIcon` renders the icon for a navigation entry by name.
 * `Icon` renders any icon by name for inline use (top bar, buttons).
 */

import type { ReactNode } from "react";

export type IconName =
  | "grid"
  | "user"
  | "users"
  | "shield"
  | "key"
  | "clock"
  | "lock"
  | "server"
  | "layers"
  | "doc"
  | "monitor"
  | "list"
  | "alert"
  | "checkShield"
  | "pulse"
  | "checkCircle"
  | "gear"
  | "flag"
  | "diamond"
  | "mail"
  | "book"
  | "database"
  | "swap"
  | "calendar"
  | "edit"
  | "send"
  | "activity"
  | "bolt"
  | "link"
  | "flow"
  | "play"
  | "radio"
  | "search"
  | "sparkle"
  | "clipboard"
  | "close"
  | "menu"
  | "command"
  | "sun"
  | "moon"
  | "rows"
  | "panelLeft"
  | "undo"
  | "redo"
  | "maximize"
  | "keyboard"
  | "chevronRight"
  | "arrowLeft"
  | "external"
  | "branch";

const PATHS: Record<IconName, ReactNode> = {
  grid: (
    <>
      <rect x="3.5" y="3.5" width="7" height="7" rx="1" />
      <rect x="13.5" y="3.5" width="7" height="7" rx="1" />
      <rect x="3.5" y="13.5" width="7" height="7" rx="1" />
      <rect x="13.5" y="13.5" width="7" height="7" rx="1" />
    </>
  ),
  user: (
    <>
      <circle cx="12" cy="8" r="3.6" />
      <path d="M5 20c1.2-3.2 3.8-5 7-5s5.8 1.8 7 5" />
    </>
  ),
  users: (
    <>
      <circle cx="9" cy="8.5" r="3.2" />
      <path d="M3.5 19.5c1-2.8 3-4.3 5.5-4.3s4.5 1.5 5.5 4.3" />
      <circle cx="16.5" cy="9.5" r="2.6" />
      <path d="M16 15.4c2 .3 3.6 1.6 4.5 4" />
    </>
  ),
  shield: (
    <>
      <path d="M12 3l7 2.8v5.4c0 4.6-3 7.8-7 9.3-4-1.5-7-4.7-7-9.3V5.8L12 3z" />
      <path d="M9 11.8l2.2 2.2L15.5 9.5" />
    </>
  ),
  key: (
    <>
      <circle cx="8" cy="14.5" r="4" />
      <path d="M11 11.5L19.5 3" />
      <path d="M16 6.5l2.5 2.5" />
      <path d="M13.5 9l2 2" />
    </>
  ),
  clock: (
    <>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M12 7v5l3.5 2" />
    </>
  ),
  lock: (
    <>
      <rect x="5.5" y="10.5" width="13" height="9.5" rx="1.5" />
      <path d="M8.5 10.5V8a3.5 3.5 0 017 0v2.5" />
      <circle cx="12" cy="15.2" r="1.2" />
    </>
  ),
  server: (
    <>
      <rect x="4" y="4" width="16" height="7" rx="1.5" />
      <rect x="4" y="13" width="16" height="7" rx="1.5" />
      <path d="M8 7.5h.01M8 16.5h.01" />
    </>
  ),
  layers: (
    <>
      <path d="M12 3.5l8.5 4.5L12 12.5 3.5 8 12 3.5z" />
      <path d="M4.5 12.5L12 16.5l7.5-4" />
      <path d="M4.5 16.5L12 20.5l7.5-4" />
    </>
  ),
  doc: (
    <>
      <path d="M6 3.5h8L19 8.5v12H6V3.5z" />
      <path d="M13.5 3.5v5.5H19" />
      <path d="M9 13h6M9 16.5h6" />
    </>
  ),
  monitor: (
    <>
      <rect x="3.5" y="4.5" width="17" height="12" rx="1.5" />
      <path d="M9 20.5h6M12 16.5v4" />
    </>
  ),
  list: (
    <>
      <path d="M8.5 6.5h11M8.5 12h11M8.5 17.5h11" />
      <path d="M4 6.5h.01M4 12h.01M4 17.5h.01" />
    </>
  ),
  alert: (
    <>
      <path d="M12 4L21.5 19.5h-19L12 4z" />
      <path d="M12 10v4.5" />
      <path d="M12 17.2h.01" />
    </>
  ),
  checkShield: (
    <>
      <path d="M12 3l7 2.8v5.4c0 4.6-3 7.8-7 9.3-4-1.5-7-4.7-7-9.3V5.8L12 3z" />
      <path d="M9 11.8l2.2 2.2L15.5 9.5" />
    </>
  ),
  pulse: (
    <>
      <path d="M3 12h4l2.5-6 4 12 2.5-6H21" />
    </>
  ),
  checkCircle: (
    <>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M8.5 12.2l2.4 2.4 4.6-5" />
    </>
  ),
  gear: (
    <>
      <circle cx="12" cy="12" r="3.2" />
      <path d="M12 2.8v2.7M12 18.5v2.7M2.8 12h2.7M18.5 12h2.7M5.5 5.5l1.9 1.9M16.6 16.6l1.9 1.9M18.5 5.5l-1.9 1.9M7.4 16.6l-1.9 1.9" />
    </>
  ),
  flag: (
    <>
      <path d="M6 21V4" />
      <path d="M6 4.5h11.5l-2.5 4 2.5 4H6" />
    </>
  ),
  diamond: (
    <>
      <path d="M12 3.5l7 8.5-7 8.5-7-8.5 7-8.5z" />
    </>
  ),
  mail: (
    <>
      <rect x="3.5" y="5.5" width="17" height="13" rx="1.5" />
      <path d="M4.5 7l7.5 5.5L19.5 7" />
    </>
  ),
  book: (
    <>
      <path d="M5 4.5A1.5 1.5 0 016.5 3H19v15H6.5A1.5 1.5 0 005 19.5v-15z" />
      <path d="M5 19.5A1.5 1.5 0 006.5 21H19v-3" />
      <path d="M9 7.5h6" />
    </>
  ),
  database: (
    <>
      <ellipse cx="12" cy="5.5" rx="7.5" ry="2.5" />
      <path d="M4.5 5.5v13c0 1.4 3.4 2.5 7.5 2.5s7.5-1.1 7.5-2.5v-13" />
      <path d="M4.5 12c0 1.4 3.4 2.5 7.5 2.5s7.5-1.1 7.5-2.5" />
    </>
  ),
  swap: (
    <>
      <path d="M4 8h13l-3-3M20 16H7l3 3" />
    </>
  ),
  calendar: (
    <>
      <rect x="3.5" y="5" width="17" height="16" rx="1.5" />
      <path d="M3.5 9.5h17M8 3v4M16 3v4" />
    </>
  ),
  edit: (
    <>
      <path d="M4 20l1-4L16.5 4.5a2.1 2.1 0 013 3L8 19l-4 1z" />
    </>
  ),
  send: (
    <>
      <path d="M20.5 3.5L10 14" />
      <path d="M20.5 3.5L14 20.5l-4-6.5-6.5-4 17-6.5z" />
    </>
  ),
  activity: (
    <>
      <path d="M3 12h4l2.5-6 4 12 2.5-6H21" />
    </>
  ),
  bolt: (
    <>
      <path d="M13 3L5 13.5h5.5L10.5 21l8-10.5h-5.5L13 3z" />
    </>
  ),
  link: (
    <>
      <path d="M10 14a4 4 0 005.7 0l2.6-2.6a4 4 0 00-5.7-5.7L11.5 6.8" />
      <path d="M14 10a4 4 0 00-5.7 0L5.7 12.6a4 4 0 005.7 5.7l1.1-1.1" />
    </>
  ),
  flow: (
    <>
      <rect x="3.5" y="3.5" width="6" height="6" rx="1" />
      <rect x="14.5" y="14.5" width="6" height="6" rx="1" />
      <circle cx="17.5" cy="6.5" r="3" />
      <path d="M9.5 6.5h5M17.5 9.5v5M6.5 9.5v4a2 2 0 002 2h6" />
    </>
  ),
  play: (
    <>
      <path d="M7 4.5l12 7.5-12 7.5V4.5z" />
    </>
  ),
  radio: (
    <>
      <circle cx="12" cy="12" r="2" />
      <path d="M8.5 8.5a5 5 0 000 7M15.5 8.5a5 5 0 010 7M5.8 5.8a9 9 0 000 12.4M18.2 5.8a9 9 0 010 12.4" />
    </>
  ),
  search: (
    <>
      <circle cx="11" cy="11" r="6.5" />
      <path d="M16 16l5 5" />
    </>
  ),
  sparkle: (
    <>
      <path d="M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8L12 3z" />
      <path d="M18.5 15.5l.9 2.6 2.6.9-2.6.9-.9 2.6-.9-2.6-2.6-.9 2.6-.9.9-2.6z" />
    </>
  ),
  clipboard: (
    <>
      <rect x="5.5" y="4.5" width="13" height="16.5" rx="1.5" />
      <path d="M9 4.5V3.5A1.5 1.5 0 0110.5 2h3A1.5 1.5 0 0115 3.5v1" />
      <path d="M9 12l2 2 4-4.5" />
    </>
  ),
  close: (
    <>
      <path d="M6 6l12 12M18 6L6 18" />
    </>
  ),
  menu: (
    <>
      <path d="M4 6.5h16M4 12h16M4 17.5h16" />
    </>
  ),
  command: (
    <>
      <path d="M9 9V6a3 3 0 1 0-3 3h3z" />
      <path d="M15 9h3a3 3 0 1 0-3-3v3z" />
      <path d="M15 15v3a3 3 0 1 0 3-3h-3z" />
      <path d="M9 15H6a3 3 0 1 0 3 3v-3z" />
      <path d="M9 9h6v6H9z" />
    </>
  ),
  sun: (
    <>
      <circle cx="12" cy="12" r="4" />
      <path d="M12 2.5v2.5M12 19v2.5M2.5 12H5M19 12h2.5M5 5l1.8 1.8M17.2 17.2L19 19M19 5l-1.8 1.8M6.8 17.2L5 19" />
    </>
  ),
  moon: (
    <>
      <path d="M20 14.5A8.5 8.5 0 1 1 9.5 4a7 7 0 0 0 10.5 10.5z" />
    </>
  ),
  rows: (
    <>
      <path d="M4 5.5h16M4 12h16M4 18.5h16" />
      <path d="M4 8.8h10M4 15.2h10" />
    </>
  ),
  panelLeft: (
    <>
      <rect x="3.5" y="4.5" width="17" height="15" rx="1.5" />
      <path d="M9.5 4.5v15" />
    </>
  ),
  undo: (
    <>
      <path d="M8 5L4 9l4 4" />
      <path d="M4 9h10a5 5 0 0 1 0 10h-3" />
    </>
  ),
  redo: (
    <>
      <path d="M16 5l4 4-4 4" />
      <path d="M20 9H10a5 5 0 0 0 0 10h3" />
    </>
  ),
  maximize: (
    <>
      <path d="M8.5 3.5h-5v5M15.5 3.5h5v5M8.5 20.5h-5v-5M15.5 20.5h5v-5" />
    </>
  ),
  keyboard: (
    <>
      <rect x="2.5" y="6" width="19" height="12" rx="1.5" />
      <path d="M6 9.5h.01M10 9.5h.01M14 9.5h.01M18 9.5h.01M6 13h.01M18 13h.01M9 15.5h6" />
    </>
  ),
  chevronRight: (
    <>
      <path d="M9 5l7 7-7 7" />
    </>
  ),
  arrowLeft: (
    <>
      <path d="M20 12H5" />
      <path d="M11 6l-6 6 6 6" />
    </>
  ),
  external: (
    <>
      <path d="M14 4h6v6" />
      <path d="M20 4L11 13" />
      <path d="M19 13.5V19a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 5 19V8a1.5 1.5 0 0 1 1.5-1.5H12" />
    </>
  ),
  branch: (
    <>
      <circle cx="6" cy="5" r="2.4" />
      <circle cx="6" cy="19" r="2.4" />
      <circle cx="18" cy="7" r="2.4" />
      <path d="M6 7.4v9.2" />
      <path d="M18 9.4c0 4.2-5.4 4.4-9 5.6" />
    </>
  ),
};

export function Icon({ name, size = 18 }: { name: IconName; size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      {PATHS[name]}
    </svg>
  );
}

/** The nav icon for an entry, looked up by the entry's icon name. */
export function NavIcon({ name }: { name: IconName }) {
  return <Icon name={name} size={18} />;
}
