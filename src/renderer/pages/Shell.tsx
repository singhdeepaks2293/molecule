import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import type { Session } from "../App";
import { Badge, Button } from "../components/primitives";
import { Dialog, EmptyState } from "../components/feedback";
import { LogoMark } from "../components/Logo";
import { GlobalSearchBox } from "../components/GlobalSearchBox";
import { getApi } from "../lib/api";
import { navigate } from "../lib/router";
import type { Theme } from "../lib/theme";

const COLLAPSED_KEY = "molecule-nav-collapsed";

interface NavItem {
  path: string;
  label: string;
  icon: string;
  /** When set, the item is hidden unless the session holds this
   *  permission (or is in design preview). The target page still
   *  enforces the permission itself for direct-hash access. */
  permission?: string;
}

interface NavSection {
  title: string;
  items: NavItem[];
}

/** Sidebar navigation (spec §5, UI-04). Icons are single text glyphs,
 *  never emoji. */
const NAV_SECTIONS: NavSection[] = [
  {
    title: "Identity & Access",
    items: [
      { path: "/app/overview", label: "Overview", icon: "▦" },
      { path: "/app/users", label: "Users", icon: "◉" },
      { path: "/app/roles", label: "Roles & Permissions", icon: "◆" },
      { path: "/app/auth-policies", label: "Authentication Policies", icon: "▲" },
      { path: "/app/sessions", label: "Sessions", icon: "◐" },
      { path: "/app/mfa", label: "MFA Management", icon: "✦" },
    ],
  },
  {
    title: "Device AAA",
    items: [
      { path: "/app/tacacs", label: "TACACS+ Server", icon: "⬡" },
      { path: "/app/tacacs-config", label: "TACACS+ Configuration", icon: "⚙" },
      { path: "/app/radius", label: "RADIUS Server", icon: "⬢" },
      { path: "/app/radius-config", label: "RADIUS Configuration", icon: "⚙" },
      { path: "/app/server-groups", label: "Server Groups", icon: "▣" },
      { path: "/app/aaa-policies", label: "AAA Policies", icon: "✎" },
      { path: "/app/clients", label: "Network Device Clients", icon: "◉" },
    ],
  },
  {
    title: "Accounting & Security",
    items: [
      { path: "/app/accounting", label: "Accounting", icon: "■" },
      { path: "/app/audit", label: "Audit Logs", icon: "☰" },
      { path: "/app/security-events", label: "Security Events", icon: "▲" },
      { path: "/app/access-decisions", label: "Access Decisions", icon: "◆" },
    ],
  },
  {
    title: "Administration",
    items: [
      { path: "/app/secrets", label: "Secret References", icon: "✦" },
      { path: "/app/health", label: "Service Health", icon: "●" },
      { path: "/app/approvals", label: "Approvals", icon: "✓" },
      { path: "/app/settings", label: "Settings", icon: "⚙" },
    ],
  },
  {
    title: "ITSM",
    items: [
      { path: "/app/incidents", label: "Incidents", icon: "⚑" },
      { path: "/app/problems", label: "Problems", icon: "◈" },
      { path: "/app/requests", label: "Requests", icon: "✉" },
      { path: "/app/catalog", label: "Service Catalog", icon: "▤" },
      { path: "/app/cmdb", label: "CMDB", icon: "▦" },
      { path: "/app/knowledge", label: "Knowledge", icon: "✎" },
      { path: "/app/sla", label: "SLA", icon: "◷" },
      { path: "/app/changes", label: "Changes", icon: "⇄" },
      { path: "/app/pending-approvals", label: "Pending Approvals", icon: "☑" },
      { path: "/app/changes/calendar", label: "Change Calendar", icon: "◷" },
      { path: "/app/change-templates", label: "Change Templates", icon: "▤" },
      { path: "/app/custom-fields", label: "Custom Fields", icon: "✎" },
      { path: "/app/outbox", label: "Event Outbox", icon: "⇪" },
      { path: "/app/events", label: "Event Stream", icon: "◫" },
      { path: "/app/eca-rules", label: "Automation Rules", icon: "⚙" },
      { path: "/app/integrations", label: "Integrations", icon: "⇄" },
      {
        path: "/app/workflows",
        label: "Workflows",
        icon: "⤳",
        permission: "workflow:read",
      },
      {
        path: "/app/workflow-instances",
        label: "Workflow Instances",
        icon: "⧉",
        permission: "workflow:read",
      },
      {
        path: "/app/relay",
        label: "Relay",
        icon: "⇪",
        permission: "relay:read",
      },
      {
        path: "/app/checks",
        label: "Checks",
        icon: "◍",
        permission: "checks:read",
      },
    ],
  },
  {
    title: "Intelligence & Search",
    items: [
      { path: "/app/search", label: "Search", icon: "⌕" },
      {
        path: "/app/search/status",
        label: "Search Index",
        icon: "▧",
        permission: "search:admin",
      },
      { path: "/app/intelligence", label: "Decision Intelligence", icon: "✦" },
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
  const navRef = useRef<HTMLElement | null>(null);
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

  return (
    <div className="shell" data-collapsed={collapsed} data-narrow={narrow}>
      <aside className="sidebar" aria-label="Primary navigation">
        <div className="sidebar-brand">
          <LogoMark size={32} />
          {collapsed ? null : <span className="sidebar-brand-name">Molecule</span>}
        </div>
        <nav ref={navRef} onKeyDown={onNavKeyDown} aria-label="Sections">
          {NAV_SECTIONS.map((section) => (
            <div key={section.title} className="nav-section">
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
                .map((item) => {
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
                    {item.icon}
                  </span>
                  {collapsed ? null : <span>{item.label}</span>}
                </button>
                );
              })}
            </div>
          ))}
        </nav>
        <div className="sidebar-footer">
          {collapsed ? null : <span>Local-first · No cloud required</span>}
        </div>
      </aside>

      <div className="shell-main">
        <header className="topbar">
          <Button
            variant="ghost"
            aria-label={collapsed ? "Expand navigation" : "Collapse navigation"}
            aria-expanded={!collapsed}
            onClick={toggleCollapsed}
          >
            ☰
          </Button>
          <span className="topbar-title">{titleForRoute(route)}</span>
          <GlobalSearchBox currentQuery={currentQuery} />
          <span className="topbar-spacer" />
          <label htmlFor="theme-select">Theme</label>
          <select
            id="theme-select"
            value={theme}
            onChange={(e) => onThemeChange(e.target.value as Theme)}
          >
            <option value="light">Light</option>
            <option value="dark">Dark</option>
            <option value="system">System</option>
          </select>
          <Button
            variant="ghost"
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
            <span>{session.displayName}</span>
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
          <div className="workspace-inner">{children}</div>
        </main>
      </div>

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
        </Dialog>
      ) : null}
    </div>
  );
}
