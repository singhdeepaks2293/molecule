import { Fragment, useCallback, useEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from "react";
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
      { path: "/app/scripts", label: "Scripts", icon: "bolt", permission: "qapp:read" },
      { path: "/app/git", label: "Git", icon: "branch", permission: "git:read" },
    ],
  },
  {
    title: "Checks",
    items: [
      { path: "/app/checks/pre", label: "Pre-checks", icon: "checkCircle", permission: "assurance:read" },
      { path: "/app/checks/post", label: "Post-checks", icon: "checkShield", permission: "assurance:read" },
      { path: "/app/checks", label: "Check Packs", icon: "list", permission: "checks:read" },
    ],
  },
  {
    title: "Inventory",
    items: [
      { path: "/app/inventory", label: "Inventory", icon: "database", permission: "itsm.cmdb:read" },
      { path: "/app/sot/sites", label: "SoT Sites", icon: "database", permission: "sot:read" },
      { path: "/app/sot/devices", label: "SoT Devices", icon: "server", permission: "sot:read" },
      { path: "/app/sot/interfaces", label: "SoT Interfaces", icon: "list", permission: "sot:read" },
      { path: "/app/sot/ipam", label: "SoT IPAM", icon: "layers", permission: "sot:read" },
      { path: "/app/sot/vlans", label: "SoT VLANs", icon: "layers", permission: "sot:read" },
      { path: "/app/sot/vrfs", label: "SoT VRFs", icon: "layers", permission: "sot:read" },
      { path: "/app/sot/custom-fields", label: "SoT Custom Fields", icon: "edit", permission: "sot:read" },
      { path: "/app/sot/tags", label: "SoT Tags", icon: "flag", permission: "sot:read" },
      { path: "/app/sot/snapshots", label: "SoT Snapshots", icon: "clock", permission: "sot:read" },
      { path: "/app/sot/conflicts", label: "SoT Conflicts", icon: "alert", permission: "sot:read" },
      { path: "/app/spine", label: "Changesets", icon: "swap", permission: "spine:read" },
      { path: "/app/adapters", label: "Adapters", icon: "link", permission: "adapter:read" },
      { path: "/app/cron-tasks", label: "Cron Tasks", icon: "clock", permission: "adapter:read" },
      { path: "/app/discovery", label: "Discovery", icon: "search", permission: "discovery:read" },
      { path: "/app/vendor-integrations", label: "Vendor Integrations", icon: "link", permission: "adapter:read" },
      { path: "/app/config", label: "Config", icon: "edit", permission: "config:read" },
    ],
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
  // Git repo detail: /app/git/<slug>
  if (route.startsWith("/app/git/")) {
    return `Git · ${decodeURIComponent(route.slice("/app/git/".length))}`;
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
  if (/^\/app\/(search|checks|relay|events|outbox|git)(\/|$)/.test(route)) return "split";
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


/** Workspace switcher chips. A workspace is only a landing page plus
 *  the nav sections that belong to it (Inventory sits with ITSM);
 *  switching navigates, it never filters or hides the sidebar.
 *  `permission` mirrors the landing item's own nav permission. */
interface Workspace {
  id: string;
  label: string;
  path: string;
  icon: IconName;
  sections: string[];
  permission?: string;
}

const WORKSPACES: Workspace[] = [
  { id: "operations", label: "Operations", path: "/app/overview", icon: "grid", sections: ["Operations"] },
  { id: "studio", label: "Studio", path: "/app/studio/home", icon: "flow", sections: ["Automation Studio"], permission: "workflow:read" },
  { id: "itsm", label: "ITSM", path: "/app/incidents", icon: "flag", sections: ["ITSM", "Inventory"] },
  { id: "intelligence", label: "Intelligence", path: "/app/intelligence", icon: "sparkle", sections: ["Intelligence"] },
  { id: "admin", label: "Admin", path: "/app/settings", icon: "gear", sections: ["Administration"] },
];

function workspaceForRoute(route: string): Workspace | null {
  const section = sectionForRoute(route);
  return WORKSPACES.find((w) => w.sections.includes(section)) ?? null;
}

/** One notifications-centre entry. Every entry is derived from data
 *  the shell already has: pending approvals and unacknowledged
 *  security events read through the existing API, plus the MFA
 *  setup flag carried on the session. Nothing is synthesised. */
interface Notice {
  id: string;
  kind: "approval" | "security" | "mfa";
  heading: string;
  detail: string;
  meta: string;
  when: string | null;
  path: string;
  tone: "info" | "warning" | "danger";
}

function formatWhen(iso: string | null | undefined): string | null {
  if (!iso) return null;
  const date = new Date(iso);
  return Number.isNaN(date.getTime()) ? iso : date.toLocaleString();
}

/* Right-hand drawer shared by the context panel and the
 * notifications centre. Inline styles (Shell.tsx-only change) use
 * the existing design tokens, so both themes and densities follow. */
const drawerOverlayStyle: CSSProperties = {
  position: "fixed", inset: 0, background: "var(--overlay)",
  zIndex: 60, display: "flex", justifyContent: "flex-end",
};
const drawerPanelStyle: CSSProperties = {
  width: "min(400px, 100vw)", height: "100%", overflowY: "auto",
  background: "var(--surface)", color: "var(--ink)",
  borderLeft: "1px solid var(--surface-border)",
  boxShadow: "var(--shadow-dialog)", padding: "var(--space-4)",
  display: "flex", flexDirection: "column", gap: "var(--space-4)",
  overscrollBehavior: "contain",
};
const drawerHeadStyle: CSSProperties = {
  display: "flex", alignItems: "center", gap: "var(--space-2)",
};
const sectionHeadStyle: CSSProperties = {
  margin: "0 0 var(--space-2)", fontSize: "var(--font-size-sm)",
  textTransform: "uppercase", letterSpacing: "0.06em", color: "var(--ink-muted)",
};
const iconButtonStyle: CSSProperties = {
  display: "inline-flex", alignItems: "center", justifyContent: "center",
  gap: 6, flexShrink: 0, minWidth: 40, minHeight: 40, padding: 8,
  border: "1px solid transparent", borderRadius: "var(--radius-sm)",
  background: "transparent", color: "var(--ink-muted)", position: "relative",
};

function RightDrawer({
  heading, onClose, children,
}: {
  heading: string;
  onClose: () => void;
  children: ReactNode;
}) {
  const closeRef = useRef<HTMLButtonElement | null>(null);
  const panelRef = useRef<HTMLElement | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  useEffect(() => {
    const previouslyFocused =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    closeRef.current?.focus();
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") { e.stopPropagation(); onCloseRef.current(); return; }
      if (e.key !== "Tab" || !panelRef.current) return;
      const items = Array.from(
        panelRef.current.querySelectorAll<HTMLElement>(
          'button, input, select, textarea, a[href], [tabindex]:not([tabindex="-1"])',
        ),
      ).filter((el) => !el.hasAttribute("disabled") && el.getClientRects().length > 0);
      if (items.length === 0) return;
      const first = items[0];
      const last = items[items.length - 1];
      if (e.shiftKey && document.activeElement === first) {
        e.preventDefault(); last.focus();
      } else if (!e.shiftKey && document.activeElement === last) {
        e.preventDefault(); first.focus();
      }
    };
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("keydown", onKey, true);
      if (previouslyFocused && document.contains(previouslyFocused)) {
        previouslyFocused.focus();
      }
    };
  }, []);
  return (
    <div
      style={drawerOverlayStyle}
      role="presentation"
      onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}
    >
      <aside ref={panelRef} style={drawerPanelStyle} role="dialog" aria-modal="true" aria-label={heading}>
        <div style={drawerHeadStyle}>
          <h2 style={{ margin: 0, flex: 1, fontSize: "var(--font-size-lg)" }}>{heading}</h2>
          <button
            ref={closeRef}
            type="button"
            style={iconButtonStyle}
            aria-label={`Close ${heading.toLowerCase()}`}
            onClick={onClose}
          >
            <Icon name="close" size={18} />
          </button>
        </div>
        {children}
      </aside>
    </div>
  );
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
  const [showContext, setShowContext] = useState(false);
  /** Notifications centre: null = not loaded yet (no badge is shown
   *  until a real count exists — never a fabricated zero). */
  const [notices, setNotices] = useState<Notice[] | null>(null);
  const [noticeErrors, setNoticeErrors] = useState<string[]>([]);
  const [noticesLoading, setNoticesLoading] = useState(false);
  const [noticesLoadedAt, setNoticesLoadedAt] = useState<Date | null>(null);
  const [noticeFilter, setNoticeFilter] = useState<"all" | Notice["kind"]>("all");
  const noticeSeqRef = useRef(0);

  const loadNotices = useCallback(async () => {
    const seq = ++noticeSeqRef.current;
    setNoticesLoading(true);
    const api = getApi();
    const [approvalsRes, eventsRes] = await Promise.allSettled([
      api.listApprovals(),
      api.listSecurityEvents(),
    ]);
    if (seq !== noticeSeqRef.current) return;
    const next: Notice[] = [];
    const errors: string[] = [];
    const describe = (source: string, res: PromiseSettledResult<{ ok: boolean; error?: { code?: string; message?: string } }>) => {
      if (res.status === "rejected") errors.push(`${source} could not be read.`);
      else if (!res.value.ok) {
        errors.push(
          res.value.error?.code === "PERMISSION_DENIED"
            ? `${source} are not available to this session (permission denied).`
            : `${source} could not be read${res.value.error?.message ? `: ${res.value.error.message}` : "."}`,
        );
      }
    };
    describe("Approvals", approvalsRes);
    describe("Security events", eventsRes);
    if (approvalsRes.status === "fulfilled" && approvalsRes.value.ok) {
      for (const approval of approvalsRes.value.data) {
        if (approval.status !== "pending") continue;
        next.push({
          id: `approval-${approval.id}`,
          kind: "approval",
          heading: approval.title || "Approval awaiting a decision",
          detail: approval.description,
          meta: `Approval · requested by ${approval.requestedBy}`,
          when: formatWhen(approval.createdAt),
          path: "/app/approvals",
          tone: "warning",
        });
      }
    }
    if (eventsRes.status === "fulfilled" && eventsRes.value.ok) {
      // Full engine vocabulary incl. Relay "high"; unknown ranks
      // above info, never benign.
      const rank: Record<string, number> = { critical: 0, high: 1, warning: 2, info: 4 };
      const rankOf = (sev: string) => rank[sev] ?? 3;
      const unacknowledged = eventsRes.value.data
        .filter((event) => !event.acknowledgedBy && !event.acknowledgedAt)
        .sort((a, b) =>
          rankOf(a.severity) - rankOf(b.severity) ||
          b.timestamp.localeCompare(a.timestamp));
      for (const event of unacknowledged) {
        next.push({
          id: `security-${event.id}`,
          kind: "security",
          heading: event.eventType,
          detail: event.detail,
          meta: `Security event · ${event.severity} · ${event.actor}`,
          when: formatWhen(event.timestamp),
          path: "/app/security-events",
          tone: event.severity === "critical" ? "danger" : event.severity === "warning" || event.severity === "high" ? "warning" : event.severity === "info" ? "info" : "warning",
        });
      }
    }
    // Approvals first (they wait on a person), then security by
    // severity — the order built above.
    setNotices(next);
    setNoticeErrors(errors);
    setNoticesLoadedAt(new Date());
    setNoticesLoading(false);
  }, []);

  // Badge freshness: load on mount and whenever the route changes
  // (e.g. after deciding an approval), and again when the centre
  // is opened. Two existing list calls; no polling.
  const routePathForNotices = route.split("?")[0];
  useEffect(() => { void loadNotices(); }, [loadNotices, routePathForNotices]);
  useEffect(() => {
    if (showNotifications) void loadNotices();
  }, [showNotifications, loadNotices]);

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

  const canAccess = (permission?: string) =>
    !permission || session.preview || session.permissions.includes(permission);
  const currentSection = sectionForRoute(route);
  const currentWorkspace = workspaceForRoute(route);
  const mfaNotice: Notice | null =
    session.mfaSetupRequired && !mfaEnrolled
      ? {
          id: "mfa-setup",
          kind: "mfa",
          heading: "Multi-factor authentication setup required",
          detail: "Your role requires MFA, but it has not been set up yet.",
          meta: "Session",
          when: null,
          path: "/app/mfa",
          tone: "warning",
        }
      : null;
  const allNotices: Notice[] | null =
    notices === null ? null : [...(mfaNotice ? [mfaNotice] : []), ...notices];
  const noticeCount = allNotices?.length ?? null;
  const openNotifications = () => { setShowContext(false); setShowNotifications(true); };
  const toggleContext = () => {
    setShowNotifications(false);
    setShowContext((open) => !open);
  };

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
    {
      id: "action-context",
      label: showContext ? "Close context panel" : "Open context panel",
      hint: "Shell",
      icon: "layers",
      keywords: "context panel route section session theme density",
      run: toggleContext,
    },
    {
      id: "action-notifications",
      label: "Open notifications centre",
      hint: noticeCount === null ? "Notifications" : `${noticeCount} needing attention`,
      icon: "alert",
      keywords: "notifications approvals security events alerts",
      run: openNotifications,
    },
    ...WORKSPACES.filter((workspace) => canAccess(workspace.permission)).map(
      (workspace) => ({
        id: `workspace-${workspace.id}`,
        label: `Go to ${workspace.label} workspace`,
        hint: "Workspace",
        icon: workspace.icon,
        keywords: `workspace ${workspace.label} ${workspace.path}`,
        run: () => navigate(workspace.path),
      }),
    ),
    ...(canAccess("config:read") ? [{
      id: "config-transports", label: "Config — Transports flags", hint: "Config",
      icon: "edit" as IconName,
      keywords: "transports flags sshDiscovery snmpv3Discovery relayConfigApply netboxWriteback kill switch",
      run: () => navigate("/app/config?tab=transports"),
    }] : []),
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
          <button
            type="button"
            className="sidebar-collapse-toggle"
            aria-label={collapsed ? "Expand navigation" : "Collapse navigation to icon rail"}
            aria-expanded={!collapsed}
            title={collapsed ? "Expand navigation" : "Collapse navigation"}
            onClick={toggleCollapsed}
          >
            <span aria-hidden="true">{collapsed ? "›" : "‹"}</span>
          </button>
        </div>
        {/* Workspace switcher: landing-page chips, active one follows
            the current route's section. A chip whose landing needs a
            permission this session lacks is disabled, not hidden, so
            the five workspaces always read the same. */}
        <nav
          aria-label="Workspaces"
          style={{
            display: "flex",
            flexWrap: "wrap",
            flexDirection: collapsed || narrow ? "column" : "row",
            alignItems: collapsed || narrow ? "center" : undefined,
            gap: 6,
            padding: collapsed || narrow ? "var(--space-3) 8px" : "var(--space-3)",
            borderBottom: "1px solid var(--rail-border)",
          }}
        >
          {WORKSPACES.map((workspace) => {
            const active = currentWorkspace?.id === workspace.id;
            const allowed = canAccess(workspace.permission);
            return (
              <button
                key={workspace.id}
                type="button"
                data-workspace={workspace.id}
                data-active={active}
                aria-current={active ? "page" : undefined}
                aria-label={`${workspace.label} workspace${allowed ? "" : " (permission required)"}`}
                title={
                  allowed
                    ? collapsed || narrow ? workspace.label : undefined
                    : `${workspace.label} requires the ${workspace.permission} permission`
                }
                disabled={!allowed}
                onClick={() => navigate(workspace.path)}
                style={{
                  display: "inline-flex", alignItems: "center", gap: 6,
                  minHeight: 32, minWidth: collapsed || narrow ? 40 : undefined,
                  justifyContent: "center",
                  padding: collapsed || narrow ? "6px 0" : "5px 10px",
                  borderRadius: 999,
                  border: `1px solid ${active ? "var(--rail-active-border)" : "var(--rail-border)"}`,
                  background: active ? "var(--rail-3)" : "transparent",
                  color: active ? "#fff" : "var(--rail-muted)",
                  fontSize: "var(--font-size-sm)",
                  fontWeight: active ? 650 : 550,
                  opacity: allowed ? 1 : 0.55,
                  cursor: allowed ? "pointer" : "not-allowed",
                }}
              >
                <Icon name={workspace.icon} size={15} />
                {collapsed || narrow ? null : workspace.label}
              </button>
            );
          })}
        </nav>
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
          <button
            type="button"
            className="sidebar-collapse-toggle sidebar-collapse-toggle--footer"
            aria-label={collapsed ? "Expand navigation" : "Collapse navigation to icon rail"}
            aria-expanded={!collapsed}
            title={collapsed ? "Expand navigation" : "Collapse navigation"}
            onClick={toggleCollapsed}
          >
            <span aria-hidden="true">{collapsed ? "›" : "‹"}</span>
            {collapsed || narrow ? null : <span>Collapse</span>}
          </button>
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
          {/* Breadcrumb owns the flexible space and wraps instead of
              truncating: theme/density moved to the context panel,
              notifications/context are icon buttons, and the account
              role lives in the context panel, account dialog and
              status bar rather than competing for topbar width. */}
          <span
            className="topbar-title"
            title={`${currentSection} / ${titleForRoute(route)}`}
            style={{
              flex: "1 1 160px", minWidth: 0,
              whiteSpace: "normal", overflow: "visible",
              textOverflow: "clip", overflowWrap: "anywhere",
              lineHeight: 1.25, paddingBlock: 6,
            }}
          >
            <span className="topbar-breadcrumb" style={{ display: "inline", whiteSpace: "normal" }}>
              {currentSection}<span aria-hidden="true"> / </span>
            </span>
            {titleForRoute(route)}
          </span>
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
            title="Commands"
            onClick={() => setPaletteOpen(true)}
          >
            <Icon name="command" size={16} />
            <kbd className="kbd">{isMac ? "Cmd K" : "Ctrl K"}</kbd>
          </button>
          <button
            type="button"
            className="topbar-notifications"
            style={iconButtonStyle}
            aria-label={
              noticeCount === null
                ? "Notifications"
                : `Notifications, ${noticeCount} needing attention`
            }
            aria-haspopup="dialog"
            aria-expanded={showNotifications}
            title="Notifications"
            onClick={openNotifications}
          >
            <Icon name="alert" size={19} />
            {noticeCount !== null && noticeCount > 0 ? (
              <span
                aria-hidden="true"
                style={{
                  position: "absolute", top: 2, right: 2,
                  minWidth: 17, height: 17, padding: "0 4px",
                  borderRadius: 999, display: "inline-flex",
                  alignItems: "center", justifyContent: "center",
                  background: "var(--danger-solid)", color: "#fff",
                  fontSize: 11, fontWeight: 700, lineHeight: 1,
                }}
              >
                {noticeCount > 99 ? "99+" : noticeCount}
              </span>
            ) : null}
          </button>
          <button
            type="button"
            style={{
              ...iconButtonStyle,
              ...(showContext
                ? { background: "var(--highlight-soft)", borderColor: "var(--highlight-border)", color: "var(--ink)" }
                : null),
            }}
            aria-label={showContext ? "Close context panel" : "Open context panel"}
            aria-haspopup="dialog"
            aria-expanded={showContext}
            aria-pressed={showContext}
            title="Context"
            onClick={toggleContext}
          >
            <Icon name="layers" size={19} />
          </button>
          <button
            type="button"
            className="topbar-user"
            aria-label={`Account: ${session.displayName}, ${role}`}
            onClick={() => setShowAccount(true)}
          >
            <span className="topbar-user-name">{session.displayName}</span>
            {session.preview ? <Badge tone="info">Preview</Badge> : null}
          </button>
        </header>

        <main id="main-content" className="workspace">
          {session.mfaSetupRequired && !mfaEnrolled ? (
            <div
              className="preview-banner"
              role="alert"
              id="mfa-setup-banner"
              style={{ marginBottom: mode === "immersive" ? 8 : 16 }}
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

      {showContext ? (
        <RightDrawer heading="Context" onClose={() => setShowContext(false)}>
          <section aria-label="Where you are">
            <h3 style={sectionHeadStyle}>Where you are</h3>
            <dl className="kv-list kv-list-stacked" style={{ margin: 0 }}>
              <dt>Page</dt><dd>{titleForRoute(route)}</dd>
              <dt>Section</dt><dd>{currentSection}</dd>
              <dt>Workspace</dt><dd>{currentWorkspace?.label ?? "—"}</dd>
              <dt>Route</dt>
              <dd style={{ fontFamily: "var(--font-mono)", fontSize: 12, overflowWrap: "anywhere" }}>
                {route}
              </dd>
              <dt>Layout</dt>
              <dd>{patternForRoute(route)} · {mode}</dd>
            </dl>
          </section>

          <section aria-label="Session">
            <h3 style={sectionHeadStyle}>Session</h3>
            <dl className="kv-list kv-list-stacked" style={{ margin: 0 }}>
              <dt>Signed in as</dt>
              <dd>{session.displayName} ({session.username})</dd>
              <dt>Roles</dt>
              <dd>{session.roles.length > 0 ? session.roles.join(", ") : "None assigned"}</dd>
              <dt>Mode</dt>
              <dd>{session.preview ? "Design preview — not authentication" : "Authenticated session"}</dd>
              <dt>Permissions</dt>
              <dd>
                {session.preview
                  ? "Preview shows every section"
                  : `${session.permissions.length} granted to this session`}
              </dd>
              <dt>MFA</dt>
              <dd>
                {session.mfaSetupRequired
                  ? mfaEnrolled ? "Enrolled" : "Setup required for your role"
                  : "Not flagged as required at sign-in"}
              </dd>
            </dl>
          </section>

          <section aria-label="Appearance">
            <h3 style={sectionHeadStyle}>Appearance</h3>
            <div className="field">
              <label className="field-label" htmlFor="theme-select-context">Theme</label>
              <select
                id="theme-select-context"
                className="field-input"
                value={theme}
                onChange={(e) => onThemeChange(e.target.value as Theme)}
              >
                <option value="light">Light</option>
                <option value="dark">Dark</option>
                <option value="system">System</option>
              </select>
              <p className="field-hint">Currently showing the {resolvedTheme} theme.</p>
            </div>
            <div className="field">
              <span className="field-label" id="density-label-context">Density</span>
              <div role="group" aria-labelledby="density-label-context" style={{ display: "flex", gap: 6 }}>
                {(["comfortable", "compact"] as Density[]).map((option) => (
                  <button
                    key={option}
                    type="button"
                    aria-pressed={density === option}
                    onClick={() => setDensity(option)}
                    style={{
                      flex: 1, minHeight: 36, padding: "6px 10px",
                      borderRadius: "var(--radius-sm)", cursor: "pointer",
                      border: `1px solid ${density === option ? "var(--highlight-border)" : "var(--surface-border)"}`,
                      background: density === option ? "var(--highlight-soft)" : "var(--surface)",
                      color: "var(--ink)", fontWeight: density === option ? 650 : 500,
                      textTransform: "capitalize",
                    }}
                  >
                    {option}
                  </button>
                ))}
              </div>
            </div>
            <Button variant="ghost" onClick={toggleCollapsed}>
              {collapsed ? "Expand navigation" : "Collapse navigation"}
            </Button>
          </section>

          <section aria-label="Quick links">
            <h3 style={sectionHeadStyle}>
              Quick links{currentSection !== "Molecule" ? ` — ${currentSection}` : ""}
            </h3>
            <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
              {(NAV_SECTIONS.find((section) => section.title === currentSection)?.items
                .filter((item) => canAccess(item.permission)) ?? [])
                .map((item) => (
                  <button
                    key={item.path}
                    type="button"
                    aria-current={routePath === item.path ? "page" : undefined}
                    onClick={() => { setShowContext(false); navigate(item.path); }}
                    style={{
                      display: "flex", alignItems: "center", gap: 10,
                      minHeight: 36, padding: "6px 10px", textAlign: "left",
                      borderRadius: "var(--radius-sm)", cursor: "pointer",
                      border: `1px solid ${routePath === item.path ? "var(--highlight-border)" : "transparent"}`,
                      background: routePath === item.path ? "var(--highlight-soft)" : "transparent",
                      color: "var(--ink)",
                      fontWeight: routePath === item.path ? 650 : 500,
                    }}
                  >
                    <Icon name={item.icon} size={16} />
                    <span style={{ flex: 1 }}>{item.label}</span>
                    {routePath === item.path ? <Badge tone="info">Here</Badge> : null}
                  </button>
                ))}
              <button
                type="button"
                onClick={openNotifications}
                style={{
                  display: "flex", alignItems: "center", gap: 10,
                  minHeight: 36, padding: "6px 10px", textAlign: "left",
                  borderRadius: "var(--radius-sm)", cursor: "pointer",
                  border: "1px solid transparent", background: "transparent",
                  color: "var(--ink)",
                }}
              >
                <Icon name="alert" size={16} />
                <span style={{ flex: 1 }}>Notifications</span>
                {noticeCount !== null && noticeCount > 0 ? (
                  <Badge tone="warning">{noticeCount}</Badge>
                ) : null}
              </button>
              <button
                type="button"
                onClick={() => { setShowContext(false); navigate("/app/help"); }}
                style={{
                  display: "flex", alignItems: "center", gap: 10,
                  minHeight: 36, padding: "6px 10px", textAlign: "left",
                  borderRadius: "var(--radius-sm)", cursor: "pointer",
                  border: "1px solid transparent", background: "transparent",
                  color: "var(--ink)",
                }}
              >
                <Icon name="keyboard" size={16} />
                <span style={{ flex: 1 }}>Help &amp; Shortcuts</span>
              </button>
            </div>
          </section>
        </RightDrawer>
      ) : null}

      {showNotifications ? (
        <RightDrawer heading="Notifications" onClose={() => setShowNotifications(false)}>
          <p style={{ margin: 0, color: "var(--ink-muted)", fontSize: "var(--font-size-sm)", lineHeight: 1.5 }}>
            Pending approvals, unacknowledged security events
            {mfaNotice ? ", and your MFA setup" : ""} — read live from
            the local backend, never cached counts.
            {session.preview ? " Design preview loads no engine records." : ""}
          </p>
          <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
            {(
              [
                ["all", "All"],
                ["approval", "Approvals"],
                ["security", "Security"],
                ...(mfaNotice ? [["mfa", "Session"] as const] : []),
              ] as ["all" | Notice["kind"], string][]
            ).map(([value, label]) => {
              const count = allNotices === null
                ? null
                : value === "all"
                  ? allNotices.length
                  : allNotices.filter((notice) => notice.kind === value).length;
              return (
                <button
                  key={value}
                  type="button"
                  aria-pressed={noticeFilter === value}
                  onClick={() => setNoticeFilter(value)}
                  style={{
                    minHeight: 32, padding: "5px 11px", borderRadius: 999,
                    cursor: "pointer", fontSize: "var(--font-size-sm)",
                    border: `1px solid ${noticeFilter === value ? "var(--highlight-border)" : "var(--surface-border)"}`,
                    background: noticeFilter === value ? "var(--highlight-soft)" : "var(--surface)",
                    color: "var(--ink)", fontWeight: noticeFilter === value ? 650 : 500,
                  }}
                >
                  {label}{count === null ? "" : ` (${count})`}
                </button>
              );
            })}
            <span style={{ flex: 1 }} />
            <Button variant="ghost" onClick={() => void loadNotices()} disabled={noticesLoading}>
              {noticesLoading ? "Refreshing…" : "Refresh"}
            </Button>
          </div>

          {noticeErrors.map((error) => (
            <p
              key={error}
              role="alert"
              style={{
                margin: 0, padding: "8px 10px", lineHeight: 1.5,
                fontSize: "var(--font-size-sm)",
                border: "1px dashed var(--rule-strong)",
                borderRadius: "var(--radius-sm)",
                background: "var(--surface-2)", color: "var(--ink-muted)",
              }}
            >
              {error}
            </p>
          ))}

          {allNotices === null ? (
            <p role="status" style={{ margin: 0, color: "var(--ink-muted)" }}>
              Loading notifications…
            </p>
          ) : allNotices.filter(
              (notice) => noticeFilter === "all" || notice.kind === noticeFilter,
            ).length === 0 ? (
            <EmptyState
              title={noticeErrors.length > 0 ? "Nothing from the sources that could be read" : "Nothing needs your attention"}
              description={
                noticeErrors.length > 0
                  ? "Some sources above could not be read, so this is not a claim that everything is clear."
                  : "No pending approvals and no unacknowledged security events right now."
              }
            />
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              {allNotices
                .filter((notice) => noticeFilter === "all" || notice.kind === noticeFilter)
                .map((notice) => (
                  <button
                    key={notice.id}
                    type="button"
                    onClick={() => { setShowNotifications(false); navigate(notice.path); }}
                    style={{
                      display: "block", width: "100%", textAlign: "left",
                      padding: "10px 12px", cursor: "pointer",
                      borderRadius: "var(--radius-md)",
                      border: "1px solid var(--surface-border)",
                      borderLeft: `3px solid var(--${notice.tone === "danger" ? "danger" : notice.tone === "warning" ? "warning" : "link"})`,
                      background: "var(--surface)", color: "var(--ink)",
                    }}
                  >
                    <span style={{ display: "flex", gap: 8, alignItems: "baseline" }}>
                      <span style={{ flex: 1, fontWeight: 650, overflowWrap: "anywhere" }}>
                        {notice.heading}
                      </span>
                      <Badge tone={notice.tone}>
                        {notice.kind === "approval" ? "Approval" : notice.kind === "security" ? "Security" : "Session"}
                      </Badge>
                    </span>
                    {notice.detail ? (
                      <span style={{ display: "block", marginTop: 4, color: "var(--ink-muted)", lineHeight: 1.5, overflowWrap: "anywhere" }}>
                        {notice.detail}
                      </span>
                    ) : null}
                    <span style={{ display: "block", marginTop: 6, color: "var(--ink-faint)", fontSize: "var(--font-size-sm)" }}>
                      {notice.meta}{notice.when ? ` · ${notice.when}` : ""}
                    </span>
                  </button>
                ))}
            </div>
          )}

          {noticesLoadedAt ? (
            <p style={{ margin: 0, color: "var(--ink-faint)", fontSize: "var(--font-size-sm)" }}>
              Last checked {noticesLoadedAt.toLocaleTimeString()}. Opening an
              item goes to the page that owns it — decisions and
              acknowledgements happen there.
            </p>
          ) : null}
        </RightDrawer>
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
                The theme control also lives in the context panel
                (top bar, layers icon).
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
                Compact tightens controls and rows. The context panel
                and the command palette ({isMac ? "Cmd" : "Ctrl"}+K) toggle it too.
              </p>
            </div>
            <Button variant="ghost" onClick={() => {
              setShowAccount(false);
              openNotifications();
            }}>
              View notifications
            </Button>
          </div>
        </Dialog>
      ) : null}
    </div>
  );
}
