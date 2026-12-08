import { Fragment, useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import type { Session } from "../App";
import { Badge, Button } from "../components/primitives";
import { Dialog, EmptyState } from "../components/feedback";
import { LogoMark } from "../components/Logo";
import { GlobalSearchBox } from "../components/GlobalSearchBox";
import { Icon, NavIcon, type IconName } from "../components/icons";
import { getApi } from "../lib/api";
import { navigate } from "../lib/router";
import { resolveTheme, type Theme } from "../lib/theme";

const COLLAPSED_KEY = "molecule-nav-collapsed";
const DENSITY_KEY = "molecule-density";

/** Shell density: comfortable is the default rhythm; compact
 *  tightens controls/rows via the density tokens in tokens.css.
 *  Persisted as a local UI preference only. */
export type Density = "compact" | "comfortable";

function readDensity(): Density {
  try {
    return localStorage.getItem(DENSITY_KEY) === "compact"
      ? "compact"
      : "comfortable";
  } catch {
    return "comfortable";
  }
}

interface NavItem {
  path: string;
  label: string;
  /** Drawn SVG icon (icons.tsx) — never a unicode glyph. */
  icon: IconName;
  /** When set, the item is hidden unless the session holds this
   *  permission (or is in design preview). The target page still
   *  enforces the permission itself for direct-hash access. */
  permission?: string;
  /** Optional subgroup heading inside the section (Operations). */
  group?: string;
}

interface NavSection {
  title: string;
  items: NavItem[];
}

/** Sidebar navigation — the drawing index (spec §5, UI-04).
 *  Icons are drawn SVG from icons.tsx, one consistent stroke. */
const NAV_SECTIONS: NavSection[] = [
  {
    title: "Operations",
    items: [
      { path: "/app/overview", label: "Overview", icon: "grid" , group: "Home" },
      { path: "/app/users", label: "Users", icon: "user" , group: "Identity & Access" },
      { path: "/app/roles", label: "Roles & Permissions", icon: "shield" , group: "Identity & Access" },
      { path: "/app/auth-policies", label: "Authentication Policies", icon: "doc" , group: "Identity & Access" },
      { path: "/app/sessions", label: "Sessions", icon: "clock" , group: "Identity & Access" },
      { path: "/app/mfa", label: "MFA Management", icon: "lock" , group: "Identity & Access" },
      { path: "/app/tacacs", label: "TACACS+ Server", icon: "server" , group: "AAA Services" },
      { path: "/app/tacacs-config", label: "TACACS+ Configuration", icon: "gear" , group: "AAA Services" },
      { path: "/app/radius", label: "RADIUS Server", icon: "server" , group: "AAA Services" },
      { path: "/app/radius-config", label: "RADIUS Configuration", icon: "gear" , group: "AAA Services" },
      { path: "/app/server-groups", label: "Server Groups", icon: "layers" , group: "AAA Services" },
      { path: "/app/aaa-policies", label: "AAA Policies", icon: "doc" , group: "AAA Services" },
      { path: "/app/clients", label: "Network Device Clients", icon: "monitor" , group: "AAA Services" },
      { path: "/app/accounting", label: "Accounting", icon: "list" , group: "Observability" },
      { path: "/app/audit", label: "Audit Logs", icon: "list" , group: "Observability" },
      { path: "/app/security-events", label: "Security Events", icon: "alert" , group: "Observability" },
      { path: "/app/access-decisions", label: "Access Decisions", icon: "checkShield" , group: "Observability" },
      { path: "/app/relay", label: "Relay", icon: "radio", permission: "relay:read" , group: "Observability" },
      { path: "/app/checks", label: "Checks", icon: "checkCircle", permission: "checks:read" , group: "Observability" },
    ],
  },
  {
    title: "Automation Studio",
    items: [
      { path: "/app/studio/home", label: "Studio Home", icon: "grid", permission: "workflow:read" },
      { path: "/app/studio/library", label: "Library", icon: "book", permission: "workflow:read" },
      { path: "/app/studio", label: "Builder", icon: "flow", permission: "workflow:read" },
      { path: "/app/studio/versions", label: "Versions", icon: "layers", permission: "workflow:read" },
      { path: "/app/studio/triggers", label: "Triggers", icon: "bolt", permission: "workflow:read" },
      { path: "/app/studio/templates", label: "Templates", icon: "clipboard", permission: "workflow:read" },
      { path: "/app/studio/catalogue", label: "Action Catalogue", icon: "list", permission: "workflow:read" },
      { path: "/app/studio/approvals", label: "Approvals", icon: "checkCircle", permission: "workflow:read" },
      { path: "/app/studio/runs", label: "Runs", icon: "play", permission: "workflow:read" },
    ],
  },
  {
    title: "Inventory",
    items: [{ path: "/app/inventory", label: "Inventory", icon: "database", permission: "itsm.cmdb:read" }],
  },
  {
    title: "ITSM",
    items: [
      { path: "/app/incidents", label: "Incidents", icon: "flag" },
      { path: "/app/problems", label: "Problems", icon: "diamond" },
      { path: "/app/requests", label: "Requests", icon: "mail" },
      { path: "/app/catalog", label: "Service Catalog", icon: "grid" },
      { path: "/app/cmdb", label: "CMDB", icon: "database" },
      { path: "/app/knowledge", label: "Knowledge", icon: "book" },
      { path: "/app/sla", label: "SLA", icon: "clock" },
      { path: "/app/changes", label: "Changes", icon: "swap" },
      { path: "/app/pending-approvals", label: "Pending Approvals", icon: "clipboard" },
      { path: "/app/changes/calendar", label: "Change Calendar", icon: "calendar" },
      { path: "/app/change-templates", label: "Change Templates", icon: "layers" },
      { path: "/app/custom-fields", label: "Custom Fields", icon: "edit" },
      { path: "/app/outbox", label: "Event Outbox", icon: "send" },
      { path: "/app/events", label: "Event Stream", icon: "activity" },
      { path: "/app/eca-rules", label: "Automation Rules", icon: "bolt" },
      { path: "/app/integrations", label: "Integrations", icon: "link" },
    ],
  },
  {
    title: "Intelligence",
    items: [
      { path: "/app/search", label: "Search", icon: "search" },
      { path: "/app/search/status", label: "Search Index", icon: "list", permission: "search:admin" },
      { path: "/app/intelligence", label: "Decision Intelligence", icon: "sparkle" },
    ],
  },
  {
    title: "Administration",
    items: [
      { path: "/app/secrets", label: "Secret References", icon: "key" },
      { path: "/app/vault", label: "Vault", icon: "key" },
      { path: "/app/health", label: "Service Health", icon: "pulse" },
      { path: "/app/approvals", label: "Approvals", icon: "checkCircle" },
      { path: "/app/settings", label: "Settings", icon: "gear" },
      { path: "/app/profile", label: "Profile & API Tokens", icon: "user" },
      { path: "/app/help", label: "Help & Shortcuts", icon: "keyboard" },
    ],
  },
];

function titleForRoute(rawRoute: string): string {
  // Routes may carry a query string (e.g. /app/search?q=foo); match
  // on the path part only.
  const route = rawRoute.split("?")[0];
  for (const section of NAV_SECTIONS) {
    const item = section.items.find((i) => i.path === route);
    if (item) return item.label;
  }
  // Incident detail: /app/incidents/INC-000001
  if (route.startsWith("/app/incidents/")) {
    return `Incident ${decodeURIComponent(route.slice("/app/incidents/".length))}`;
  }
  // Problem detail: /app/problems/PRB-000001
  if (route.startsWith("/app/problems/")) {
    return `Problem ${decodeURIComponent(route.slice("/app/problems/".length))}`;
  }
  // Request detail: /app/requests/REQ-000001
  if (route.startsWith("/app/requests/")) {
    return `Request ${decodeURIComponent(route.slice("/app/requests/".length))}`;
  }
  // Catalog item detail: /app/catalog/<id> (or /app/catalog/new)
  if (route.startsWith("/app/catalog/")) {
    const id = decodeURIComponent(route.slice("/app/catalog/".length));
    return id === "new" ? "New catalog item" : `Catalog item ${id}`;
  }
  // CI detail: /app/cmdb/CI-000001
  if (route.startsWith("/app/cmdb/")) {
    return `CI ${decodeURIComponent(route.slice("/app/cmdb/".length))}`;
  }
  // Knowledge article detail: /app/knowledge/KB-000001
  if (route.startsWith("/app/knowledge/")) {
    return `Article ${decodeURIComponent(route.slice("/app/knowledge/".length))}`;
  }
  // Change detail: /app/changes/CHG-000001
  if (route.startsWith("/app/changes/") && route !== "/app/changes/calendar") {
    return `Change ${decodeURIComponent(route.slice("/app/changes/".length))}`;
  }
  // Unknown shell route: the page shows the not-found state, so the
  // topbar must say so instead of the generic product name.
  if (route.startsWith("/app/")) return "Page not found";
  return "Molecule";
}

/** Nav section a route belongs to (status bar). Exact nav matches
 *  win; detail routes fall back to the longest nav path they sit
 *  under (e.g. /app/incidents/INC-000001 → ITSM). */
function sectionForRoute(rawRoute: string): string {
  const route = rawRoute.split("?")[0];
  let best: { title: string; path: string } | null = null;
  for (const section of NAV_SECTIONS) {
    for (const item of section.items) {
      if (item.path === route) return section.title;
      if (
        route.startsWith(`${item.path}/`) &&
        (best === null || item.path.length > best.path.length)
      ) {
        best = { title: section.title, path: item.path };
      }
    }
  }
  return best?.title ?? "Molecule";
}

/** Per-tab page pattern (docs/ui-design-contract.md). Shell applies
 *  it to every route so existing pages share layout rhythm without
 *  each page re-implementing chrome. Studio stays immersive. */
export type PagePattern = "dashboard" | "table-drawer" | "split" | "config" | "studio";
export function patternForRoute(rawRoute: string): PagePattern {
  const route = rawRoute.split("?")[0];
  if (route === "/app/studio" || route.startsWith("/app/studio/")) return "studio";
  if (/^\/app\/(overview|tacacs|radius|health|sla|intelligence)$/.test(route)) return "dashboard";
  if (/^\/app\/(incidents|problems|requests|catalog|cmdb|knowledge|changes)\/.+/.test(route) && route !== "/app/changes/calendar") return "split";
  if (/^\/app\/(search|checks|relay|events|outbox)(\/|$)/.test(route)) return "split";
  if (/^\/app\/(auth-policies|tacacs-config|radius-config|server-groups|aaa-policies|mfa|settings|custom-fields|integrations|eca-rules|change-templates|secrets|vault)$/.test(route)) return "config";
  return "table-drawer";
}

/** One command-palette entry. Every entry is a real capability:
 *  a permission-filtered nav destination, a global-search submit,
 *  or a shell preference toggle. Nothing is listed that the shell
 *  cannot actually do. */
interface ShellCommand {
  id: string;
  label: string;
  hint: string;
  icon: IconName;
  keywords: string;
  /** The search-with-query entry always shows: its label is built
   *  from the typed query, so filtering it out would hide the one
   *  action that uses the query verbatim. */
  alwaysShow?: boolean;
  run: () => void;
}

/** Width at/below which the sidebar collapses to icons automatically.
 *  This is a transient layout mode only — it never overwrites the
 *  user's persisted collapsed preference (Phase B §29.1). */
const NARROW_QUERY = "(max-width: 1100px)";

function readCollapsed(): boolean {
  try {
    return localStorage.getItem(COLLAPSED_KEY) === "true";
  } catch {
    return false;
  }
}

export interface ShellProps {
  route: string;
  session: Session;
  theme: Theme;
  onThemeChange: (t: Theme) => void;
  onLogout: () => void;
  children: ReactNode;
}

export function Shell({
  route,
  session,
  theme,
  onThemeChange,
  onLogout,
  children,
}: ShellProps) {
  const [collapsed, setCollapsed] = useState<boolean>(readCollapsed);
  const [showNotifications, setShowNotifications] = useState(false);
  const [showAccount, setShowAccount] = useState(false);
  /** At <=640px the global search is a toggle: closed it is a
   *  44px icon button; open it takes the top bar (audit M-2). */
  const [searchOpen, setSearchOpen] = useState(false);
  const [density, setDensity] = useState<Density>(readDensity);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [paletteQuery, setPaletteQuery] = useState("");
  const [paletteIndex, setPaletteIndex] = useState(0);
  const navRef = useRef<HTMLElement | null>(null);
  const paletteInputRef = useRef<HTMLInputElement | null>(null);
  const paletteListRef = useRef<HTMLUListElement | null>(null);
  /** Element focused before the palette opened, so closing returns
   *  focus where the user left it. */
  const paletteReturnFocusRef = useRef<HTMLElement | null>(null);
  /** B-D1: true once the engine reports this user has enrolled MFA.
   *  The banner stays until then (login is deliberately not blocked
   *  — flag, don't block — per the Phase C decision). */
  const [mfaEnrolled, setMfaEnrolled] = useState(false);

  // B-D1: re-check enrolment whenever the route changes, so enrolling
  // MFA clears the banner without requiring a fresh sign-in. A failed
  // lookup keeps the banner (fail safe, never hide it on an error).
  useEffect(() => {
    if (!session.mfaSetupRequired || mfaEnrolled) return;
    let cancelled = false;
    void getApi()
      .listUsers()
      .then((res) => {
        if (cancelled || !res.ok) return;
        const me = res.data.find((u) => u.username === session.username);
        if (me?.mfaEnabled) setMfaEnrolled(true);
      })
      .catch(() => {
        // Keep the banner on any lookup failure.
      });
    return () => {
      cancelled = true;
    };
  }, [route, session.mfaSetupRequired, session.username, mfaEnrolled]);

  // Narrow layout mode: icons-only sidebar at <=1100px. Tracked
  // separately from `collapsed` so the stored preference survives a
  // resize — widening the window restores the user's own setting.
  const [narrow, setNarrow] = useState<boolean>(() =>
    window.matchMedia(NARROW_QUERY).matches,
  );
  useEffect(() => {
    const mq = window.matchMedia(NARROW_QUERY);
    const onChange = () => setNarrow(mq.matches);
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, []);

  // Density lives on <html> (tokens.css keys off it, so dialogs and
  // other root-level surfaces follow too) and is mirrored on the
  // .shell element in the markup below. Persisted like the theme
  // and collapsed preferences; storage failure is non-fatal.
  useEffect(() => {
    document.documentElement.setAttribute("data-density", density);
    try {
      localStorage.setItem(DENSITY_KEY, density);
    } catch {
      // Density is a preference only; ignore storage failures.
    }
  }, [density]);

  // Ctrl/Cmd+K toggles the command palette from anywhere in the
  // shell, including while typing in a field (the palette is the
  // shell's own shortcut, not a text-editing key).
  useEffect(() => {
    const onKeyDown = (e: globalThis.KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen((open) => !open);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  // Palette focus: capture the previously focused element, focus
  // the query input on open, and restore focus on close.
  useEffect(() => {
    if (paletteOpen) {
      paletteReturnFocusRef.current =
        document.activeElement instanceof HTMLElement
          ? document.activeElement
          : null;
      setPaletteQuery("");
      setPaletteIndex(0);
      paletteInputRef.current?.focus();
    } else if (paletteReturnFocusRef.current) {
      paletteReturnFocusRef.current.focus();
      paletteReturnFocusRef.current = null;
    }
  }, [paletteOpen]);

  // A new query starts from the first match again.
  useEffect(() => {
    setPaletteIndex(0);
  }, [paletteQuery]);

  // Keep the keyboard-active palette row in view.
  useEffect(() => {
    if (!paletteOpen) return;
    paletteListRef.current
      ?.querySelector<HTMLElement>(`[data-palette-index="${paletteIndex}"]`)
      ?.scrollIntoView({ block: "nearest" });
  }, [paletteOpen, paletteIndex]);

  // Arrow-key navigation between sidebar items (Phase B §29.1).
  // Tab order is unchanged (DOM order); arrows are an addition.
  const onNavKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (
      e.key !== "ArrowDown" &&
      e.key !== "ArrowUp" &&
      e.key !== "Home" &&
      e.key !== "End"
    ) {
      return;
    }
    const items = Array.from(
      navRef.current?.querySelectorAll<HTMLButtonElement>(".nav-item") ?? [],
    );
    const index = items.indexOf(document.activeElement as HTMLButtonElement);
    if (index === -1 || items.length === 0) return;
    e.preventDefault();
    let next = index;
    if (e.key === "ArrowDown") next = (index + 1) % items.length;
    if (e.key === "ArrowUp") next = (index - 1 + items.length) % items.length;
    if (e.key === "Home") next = 0;
    if (e.key === "End") next = items.length - 1;
    items[next]?.focus();
  };

  const toggleCollapsed = () => {
    setCollapsed((current) => {
      const next = !current;
      try {
        localStorage.setItem(COLLAPSED_KEY, String(next));
      } catch {
        // Collapsed state is a preference only; ignore storage failures.
      }
      return next;
    });
  };

  const toggleDensity = () =>
    setDensity((current) =>
      current === "compact" ? "comfortable" : "compact",
    );

  const resolvedTheme = resolveTheme(theme);
  const nextTheme: Theme = resolvedTheme === "dark" ? "light" : "dark";
  const trimmedPaletteQuery = paletteQuery.trim();

  // Command palette entries, rebuilt per render so labels always
  // name the action that will actually run (next theme, next
  // density, collapse vs expand). Nav entries use the same
  // permission filter as the sidebar.
  const paletteCommands: ShellCommand[] = [
    ...(trimmedPaletteQuery
      ? [
          {
            id: "action-search-query",
            label: `Search for “${trimmedPaletteQuery}”`,
            hint: "Global search",
            icon: "search" as IconName,
            keywords: "search find records",
            alwaysShow: true,
            run: () =>
              navigate(
                `/app/search?q=${encodeURIComponent(trimmedPaletteQuery)}`,
              ),
          },
        ]
      : [
          {
            id: "action-search",
            label: "Go to Search",
            hint: "Global search",
            icon: "search" as IconName,
            keywords: "search find records",
            run: () => navigate("/app/search"),
          },
        ]),
    {
      id: "action-theme",
      label: `Switch to ${nextTheme} theme`,
      hint: `Theme: ${theme}`,
      icon: nextTheme === "dark" ? "moon" : "sun",
      keywords: "theme dark light appearance",
      run: () => onThemeChange(nextTheme),
    },
    {
      id: "action-density",
      label: `Switch to ${density === "compact" ? "comfortable" : "compact"} density`,
      hint: `Density: ${density}`,
      icon: "rows",
      keywords: "density compact comfortable spacing rows",
      run: toggleDensity,
    },
    {
      id: "action-nav",
      label: collapsed ? "Expand navigation" : "Collapse navigation",
      hint: "Sidebar",
      icon: "panelLeft",
      keywords: "sidebar navigation collapse expand panel",
      run: toggleCollapsed,
    },
    ...NAV_SECTIONS.flatMap((section) =>
      section.items
        .filter(
          (item) =>
            !item.permission ||
            session.preview ||
            session.permissions.includes(item.permission),
        )
        .map((item) => ({
          id: `nav-${item.path}`,
          label: item.label,
          hint: section.title,
          icon: item.icon,
          keywords: `${section.title} ${item.path}`,
          run: () => navigate(item.path),
        })),
    ),
  ];

  const paletteTokens = trimmedPaletteQuery
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean);
  const visibleCommands = paletteCommands.filter((command) => {
    if (command.alwaysShow || paletteTokens.length === 0) return true;
    const haystack =
      `${command.label} ${command.hint} ${command.keywords}`.toLowerCase();
    return paletteTokens.every((token) => haystack.includes(token));
  });
  const activeCommand =
    visibleCommands[
      Math.min(paletteIndex, Math.max(visibleCommands.length - 1, 0))
    ];

  const runCommand = (command: ShellCommand | undefined) => {
    if (!command) return;
    setPaletteOpen(false);
    command.run();
  };

  const onPaletteKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (visibleCommands.length === 0) return;
      setPaletteIndex((index) => {
        const delta = e.key === "ArrowDown" ? 1 : -1;
        return (
          (index + delta + visibleCommands.length) % visibleCommands.length
        );
      });
    } else if (e.key === "Home") {
      e.preventDefault();
      setPaletteIndex(0);
    } else if (e.key === "End") {
      e.preventDefault();
      setPaletteIndex(Math.max(visibleCommands.length - 1, 0));
    } else if (e.key === "Enter") {
      e.preventDefault();
      runCommand(activeCommand);
    } else if (e.key === "Escape") {
      e.preventDefault();
      setPaletteOpen(false);
    }
  };

  const role = session.roles.length > 0 ? session.roles[0] : "No role assigned";
  // Search routes carry a query string (/app/search?q=foo); match nav
  // and titles on the path part, and feed the query to the header box.
  const routePath = route.split("?")[0];
  const currentQuery = (() => {
    try {
      return new URLSearchParams(route.split("?")[1] ?? "").get("q") ?? "";
    } catch {
      return "";
    }
  })();
  // The Studio is an immersive canvas surface: full-bleed workspace
  // with minimal padding (components.css). Every other route is the
  // standard workbench sheet with its reading-width column.
  const mode =
    routePath === "/app/studio" || routePath.startsWith("/app/studio/")
      ? "immersive"
      : "workbench";
  const isMac =
    typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.userAgent);

  return (
    <div
      className="shell"
      data-collapsed={collapsed}
      data-narrow={narrow}
      data-density={density}
      data-mode={mode}
      data-page-pattern={patternForRoute(route)}
    >
      <aside className="sidebar" aria-label="Primary navigation">
        <div className="sidebar-brand">
          <LogoMark size={32} />
          {collapsed || narrow ? null : (
            <span>
              <span className="sidebar-brand-name">Molecule</span>
              <span className="sidebar-brand-sub">Change orchestrator</span>
            </span>
          )}
        </div>
        <nav ref={navRef} onKeyDown={onNavKeyDown} aria-label="Sections">
          {NAV_SECTIONS.map((section) => (
            <div key={section.title} className={`nav-section${section.title === "Automation Studio" ? " nav-section-studio" : ""}`} data-nav-section={section.title}>
              {collapsed || narrow ? null : (
                <div className="nav-section-title">{section.title}</div>
              )}
              {section.items
                .filter(
                  (item) =>
                    !item.permission ||
                    session.preview ||
                    session.permissions.includes(item.permission),
                )
                .map((item, itemIndex, visibleItems) => {
                const showGroup =
                  !collapsed && !narrow && item.group &&
                  visibleItems[itemIndex - 1]?.group !== item.group;
                const isActive =
                  routePath === item.path ||
                  (item.path === "/app/incidents" &&
                    routePath.startsWith("/app/incidents/")) ||
                  (item.path === "/app/problems" &&
                    routePath.startsWith("/app/problems/")) ||
                  (item.path === "/app/requests" &&
                    routePath.startsWith("/app/requests/")) ||
                  (item.path === "/app/catalog" &&
                    routePath.startsWith("/app/catalog/")) ||
                  (item.path === "/app/cmdb" &&
                    routePath.startsWith("/app/cmdb/")) ||
                  (item.path === "/app/knowledge" &&
                    routePath.startsWith("/app/knowledge/")) ||
                  (item.path === "/app/changes" &&
                    routePath.startsWith("/app/changes/") &&
                    routePath !== "/app/changes/calendar");
                return (
                <Fragment key={item.path}>
                {showGroup ? (
                  <div className="nav-subgroup-title" data-nav-group={item.group}>{item.group}</div>
                ) : null}
                <button
                  key={item.path}
                  type="button"
                  className="nav-item"
                  data-active={isActive}
                  aria-current={isActive ? "page" : undefined}
                  title={collapsed || narrow ? item.label : undefined}
                  onClick={() => navigate(item.path)}
                >
                  <span className="nav-item-icon" aria-hidden="true">
                    <NavIcon name={item.icon} />
                  </span>
                  {collapsed || narrow ? null : (
                    <span className="nav-item-label">{item.label}</span>
                  )}
                </button>
                </Fragment>
                );
              })}
            </div>
          ))}
        </nav>
        <div className="sidebar-footer">
          {collapsed || narrow ? null : <span>Local-first · No cloud required</span>}
        </div>
      </aside>

      <div className="shell-main">
        <header className={`topbar${searchOpen ? " topbar-search-open" : ""}`}>
          <button
            type="button"
            className="hamburger"
            aria-label={collapsed ? "Expand navigation" : "Collapse navigation"}
            aria-expanded={!collapsed}
            onClick={toggleCollapsed}
          >
            <Icon name="menu" size={20} />
          </button>
          <span className="topbar-title"><span className="topbar-breadcrumb">{sectionForRoute(route)}<span aria-hidden="true"> / </span></span>{titleForRoute(route)}</span>
          <button
            type="button"
            className="topbar-search-toggle"
            aria-label={searchOpen ? "Close search" : "Search"}
            aria-expanded={searchOpen}
            onClick={() => setSearchOpen((open) => !open)}
          >
            <Icon name={searchOpen ? "close" : "search"} size={20} />
          </button>
          <GlobalSearchBox currentQuery={currentQuery} />
          <button
            type="button"
            className="topbar-command-button"
            aria-label={`Open command palette (${isMac ? "Command" : "Control"} K)`}
            aria-keyshortcuts="Control+K Meta+K"
            aria-haspopup="dialog"
            onClick={() => setPaletteOpen(true)}
          >
            <Icon name="command" size={16} />
            <span className="topbar-command-label">Commands</span>
            <kbd className="kbd">{isMac ? "Cmd K" : "Ctrl K"}</kbd>
          </button>
          <span className="topbar-spacer" />
          <button
            type="button"
            className="topbar-density-button"
            aria-label={`Switch to ${density === "compact" ? "comfortable" : "compact"} density`}
            aria-pressed={density === "compact"}
            title={`Density: ${density}`}
            onClick={toggleDensity}
          >
            <Icon name="rows" size={18} />
          </button>
          <span className="topbar-theme">
            <label htmlFor="theme-select">Theme</label>{" "}
            <select
              id="theme-select"
              value={theme}
              onChange={(e) => onThemeChange(e.target.value as Theme)}
            >
              <option value="light">Light</option>
              <option value="dark">Dark</option>
              <option value="system">System</option>
            </select>
          </span>
          <Button
            variant="ghost"
            className="topbar-notifications"
            aria-label="Notifications"
            onClick={() => setShowNotifications(true)}
          >
            Notifications
          </Button>
          <button
            type="button"
            className="topbar-user"
            aria-label={`Account: ${session.displayName}, ${role}`}
            onClick={() => setShowAccount(true)}
          >
            <span className="topbar-user-name">{session.displayName}</span>
            {session.preview ? null : <span className="topbar-user-role">({role})</span>}
            {session.preview ? <Badge tone="info">Preview</Badge> : null}
          </button>
        </header>

        <main id="main-content" className="workspace">
          {session.mfaSetupRequired && !mfaEnrolled ? (
            <div
              className="preview-banner"
              role="alert"
              id="mfa-setup-banner"
              style={{ marginBottom: 16 }}
            >
              Multi-factor authentication is required for your role, but
              you have not set it up yet.{" "}
              <button
                type="button"
                className="link-button"
                onClick={() => navigate("/app/mfa")}
                style={{ color: "inherit", textDecoration: "underline" }}
              >
                Set up MFA now
              </button>
            </div>
          ) : null}
          <div className={`workspace-inner page-pattern page-pattern-${patternForRoute(route)}`} data-page-pattern={patternForRoute(route)}>{children}</div>
        </main>

        {/* Status bar: only facts the shell actually knows — where
            you are, the shell preferences in force, and who the
            session says you are. No engine-health claim: the shell
            holds no live engine signal, so it invents none. */}
        <footer className="status-bar" aria-label="Shell status">
          <span className="status-bar-item status-bar-route">
            {sectionForRoute(route)}
            <span className="status-bar-sep" aria-hidden="true">
              ·
            </span>
            {titleForRoute(route)}
          </span>
          <span className="status-bar-item status-bar-path">{routePath}</span>
          <span className="status-bar-spacer" />
          <span className="status-bar-item status-bar-optional">
            Theme: {theme}
          </span>
          <span className="status-bar-item status-bar-optional">
            Density: {density}
          </span>
          <span className="status-bar-item status-bar-optional">
            Local-first
          </span>
          <span className="status-bar-item">
            {session.preview
              ? "Design preview"
              : `${session.displayName} · ${role}`}
          </span>
        </footer>
      </div>

      {paletteOpen ? (
        <div
          className="command-palette-overlay"
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) setPaletteOpen(false);
          }}
        >
          <div
            className="command-palette"
            role="dialog"
            aria-modal="true"
            aria-label="Command palette"
          >
            <div className="command-palette-search">
              <Icon name="command" size={18} />
              <input
                ref={paletteInputRef}
                className="command-palette-input"
                type="text"
                value={paletteQuery}
                onChange={(e) => setPaletteQuery(e.target.value)}
                onKeyDown={onPaletteKeyDown}
                placeholder="Go to a page, search, or run a shell action…"
                aria-label="Command palette"
                role="combobox"
                aria-expanded="true"
                aria-controls="command-palette-listbox"
                aria-activedescendant={
                  activeCommand
                    ? `command-palette-option-${activeCommand.id}`
                    : undefined
                }
                autoComplete="off"
              />
              <kbd className="kbd">Esc</kbd>
            </div>
            {visibleCommands.length > 0 ? (
              <ul
                ref={paletteListRef}
                id="command-palette-listbox"
                className="command-palette-list"
                role="listbox"
                aria-label="Commands"
              >
                {visibleCommands.map((command, index) => (
                  <li
                    key={command.id}
                    id={`command-palette-option-${command.id}`}
                    className="command-palette-option"
                    role="option"
                    aria-selected={command === activeCommand}
                    data-active={command === activeCommand}
                    data-palette-index={index}
                    onMouseEnter={() => setPaletteIndex(index)}
                    onClick={() => runCommand(command)}
                  >
                    <span className="command-palette-option-icon" aria-hidden="true">
                      <Icon name={command.icon} size={17} />
                    </span>
                    <span className="command-palette-option-label">
                      {command.label}
                    </span>
                    <span className="command-palette-option-hint">
                      {command.hint}
                    </span>
                  </li>
                ))}
              </ul>
            ) : (
              <p className="command-palette-empty">
                No matching page or action.
              </p>
            )}
            <div className="command-palette-footer">
              <span>Up / Down to move</span>
              <span>Enter to run</span>
              <span>Esc to close</span>
            </div>
          </div>
        </div>
      ) : null}

      {showNotifications ? (
        <Dialog
          title="Notifications"
          onClose={() => setShowNotifications(false)}
          actions={
            <Button onClick={() => setShowNotifications(false)}>Close</Button>
          }
        >
          <EmptyState
            title="No new notifications"
            description="There are no new notifications. Notifications will appear here when the local backend records events."
          />
        </Dialog>
      ) : null}

      {showAccount ? (
        <Dialog
          title="Account"
          onClose={() => setShowAccount(false)}
          actions={
            <>
              <Button variant="danger" onClick={onLogout}>
                Sign out
              </Button>
              <Button onClick={() => setShowAccount(false)}>Close</Button>
            </>
          }
        >
          <dl className="kv-list">
            <dt>Display name</dt>
            <dd>{session.displayName}</dd>
            <dt>Username</dt>
            <dd>{session.username}</dd>
            <dt>Roles</dt>
            <dd>
              {session.roles.length > 0 ? session.roles.join(", ") : "None"}
            </dd>
            <dt>Preview mode</dt>
            <dd>{session.preview ? "Yes — design preview, not authentication" : "No"}</dd>
          </dl>
          <div className="form-section" style={{ marginTop: 16 }}>
            <h2>Preferences</h2>
            <div className="field">
              <label className="field-label" htmlFor="theme-select-dialog">
                Theme
              </label>
              <select
                id="theme-select-dialog"
                className="field-input"
                value={theme}
                onChange={(e) => onThemeChange(e.target.value as Theme)}
              >
                <option value="light">Light</option>
                <option value="dark">Dark</option>
                <option value="system">System</option>
              </select>
              <p className="field-hint">
                The theme control also lives in the top bar on wider
                screens; at narrow widths it is here.
              </p>
            </div>
            <div className="field">
              <label className="field-label" htmlFor="density-select-dialog">
                Density
              </label>
              <select
                id="density-select-dialog"
                className="field-input"
                value={density}
                onChange={(e) => setDensity(e.target.value as Density)}
              >
                <option value="comfortable">Comfortable</option>
                <option value="compact">Compact</option>
              </select>
              <p className="field-hint">
                Compact tightens controls and rows. The top bar and the
                command palette ({isMac ? "Cmd" : "Ctrl"}+K) toggle it too.
              </p>
            </div>
            <Button variant="ghost" onClick={() => {
              setShowAccount(false);
              setShowNotifications(true);
            }}>
              View notifications
            </Button>
          </div>
        </Dialog>
      ) : null}
    </div>
  );
}
