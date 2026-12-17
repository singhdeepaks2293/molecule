import { cloneElement, useEffect, useRef, useState } from "react";
import {
  clearSession,
  getApi,
  getCurrentSession,
  isDesignPreview,
  setPasswordChangeRequiredHandler,
  setSession as setApiSession,
  setSessionExpiredHandler,
  type CurrentSession,
} from "./lib/api";
import { navigate, navigateForce, onNavBlocked, useHashRoute } from "./lib/router";
import { applyTheme, getStoredTheme, watchSystemTheme, type Theme } from "./lib/theme";
import { ToastProvider } from "./lib/toast";
import { Button } from "./components/primitives";
import { ConfirmDialog, EmptyState } from "./components/feedback";
import { LoginPage } from "./pages/Login";
import { MfaPage } from "./pages/Mfa";
import { ChangePasswordPage } from "./pages/ChangePassword";
import { FirstAdminPage } from "./pages/FirstAdmin";
import { RecoveryPage } from "./pages/Recovery";
import { Shell } from "./pages/Shell";
import { OverviewPage } from "./pages/Overview";
import { UsersPage } from "./pages/Users";
import { RolesPage } from "./pages/Roles";
import { AuthPoliciesPage } from "./pages/AuthPolicies";
import { SessionsPage } from "./pages/Sessions";
import { MfaManagementPage } from "./pages/MfaManagement";
import { TacacsDashboardPage } from "./pages/TacacsDashboard";
import { TacacsConfigPage } from "./pages/TacacsConfig";
import { RadiusDashboardPage } from "./pages/RadiusDashboard";
import { RadiusConfigPage } from "./pages/RadiusConfig";
import { ServerGroupsPage } from "./pages/ServerGroups";
import { AaaPoliciesPage } from "./pages/AaaPolicies";
import { DeviceClientsPage } from "./pages/DeviceClients";
import { AccountingPage } from "./pages/Accounting";
import { AuditLogsPage } from "./pages/AuditLogs";
import { SecurityEventsPage } from "./pages/SecurityEvents";
import { AccessDecisionsPage } from "./pages/AccessDecisions";
import { SecretsPage } from "./pages/Secrets";
import { VaultPage } from "./pages/Vault";
import { HealthPage } from "./pages/Health";
import { ApprovalsPage } from "./pages/Approvals";
import { SettingsPage } from "./pages/Settings";
import { IncidentsPage } from "./pages/Incidents";
import { IncidentDetailPage } from "./pages/IncidentDetail";
import { ProblemsPage } from "./pages/Problems";
import { ProblemDetailPage } from "./pages/ProblemDetail";
import { RequestsPage } from "./pages/Requests";
import { RequestDetailPage } from "./pages/RequestDetail";
import { CatalogPage } from "./pages/Catalog";
import { CatalogItemDetailPage } from "./pages/CatalogItemDetail";
import { CmdbPage } from "./pages/Cmdb";
import { InventoryPage } from "./pages/Inventory";
import { SotPage } from "./pages/Sot";
import { SpinePage } from "./pages/Spine";
import { AdaptersPage } from "./pages/Adapters";
import { CronTasksPage } from "./pages/CronTasks";
import { DiscoveryPage } from "./pages/Discovery";
import { VendorIntegrationsPage } from "./pages/VendorIntegrations";
import { ConfigPage } from "./pages/Config";
import { QappsPage } from "./pages/Qapps";
import { IntentChecksPage } from "./pages/IntentChecks";
import { CiDetailPage } from "./pages/CiDetail";
import { KnowledgePage } from "./pages/Knowledge";
import { KnowledgeDetailPage } from "./pages/KnowledgeDetail";
import { SlaPage } from "./pages/Sla";
import { ChangesPage } from "./pages/Changes";
import { ChangeDetailPage } from "./pages/ChangeDetail";
import { PendingApprovalsPage } from "./pages/PendingApprovals";
import { ChangeCalendarPage } from "./pages/ChangeCalendar";
import { ChangeTemplatesPage } from "./pages/ChangeTemplates";
import { CustomFieldsPage } from "./pages/CustomFields";
import { OutboxPage } from "./pages/Outbox";
import { EventsPage } from "./pages/Events";
import { IntegrationsPage } from "./pages/Integrations";
import { EcaRulesPage } from "./pages/EcaRules";
import { AutomationStudioPage } from "./pages/AutomationStudio";
import { StudioCompanionPage } from "./pages/StudioViews";
import { HelpPage, ProfilePage } from "./pages/HelpProfile";
import { RelayPage } from "./pages/Relay";
import { ChecksPage } from "./pages/Checks";
import { GitPage } from "./pages/Git";
import { TextFsmTemplatesPage } from "./pages/TextFsmTemplates";
import { SearchPage } from "./pages/Search";
import { SearchStatusPage } from "./pages/SearchStatus";
import { DecisionIntelligencePage } from "./pages/DecisionIntelligence";

/** Authenticated session, held in memory only — never persisted to
 *  localStorage or any other insecure browser storage (spec §27).
 *  `sessionId` is the opaque engine session token; `permissions` are the
 *  granular permissions the engine granted this session and drive what
 *  the UI enables (presentation only — the engine enforces them). */
export interface Session {
  sessionId: string;
  username: string;
  displayName: string;
  roles: string[];
  permissions: string[];
  preview: boolean;
  /** B-D1: the engine reports this at login when the session's roles
   *  require MFA but the user has not enrolled yet. */
  mfaSetupRequired?: boolean;
}

const PREVIEW_SESSION: Session = {
  sessionId: "",
  username: "design-preview",
  displayName: "Design preview",
  roles: ["preview"],
  permissions: [],
  preview: true,
};

const SHELL_ROUTES: Record<string, (session: Session) => JSX.Element> = {
  "/app/overview": () => <OverviewPage />,
  "/app/users": () => <UsersPage />,
  "/app/roles": () => <RolesPage />,
  "/app/auth-policies": () => <AuthPoliciesPage />,
  "/app/sessions": () => <SessionsPage />,
  "/app/mfa": () => <MfaManagementPage />,
  "/app/tacacs": () => <TacacsDashboardPage />,
  "/app/tacacs-config": () => <TacacsConfigPage />,
  "/app/radius": () => <RadiusDashboardPage />,
  "/app/radius-config": () => <RadiusConfigPage />,
  "/app/server-groups": () => <ServerGroupsPage />,
  "/app/aaa-policies": () => <AaaPoliciesPage />,
  "/app/clients": () => <DeviceClientsPage />,
  "/app/accounting": () => <AccountingPage />,
  "/app/audit": () => <AuditLogsPage />,
  "/app/security-events": () => <SecurityEventsPage />,
  "/app/access-decisions": () => <AccessDecisionsPage />,
  "/app/secrets": () => <SecretsPage />,
  "/app/vault": () => <VaultPage />,
  "/app/health": () => <HealthPage />,
  "/app/approvals": () => <ApprovalsPage />,
  "/app/settings": () => <SettingsPage />,
  "/app/incidents": () => <IncidentsPage />,
  "/app/problems": () => <ProblemsPage />,
  "/app/requests": () => <RequestsPage />,
  "/app/catalog": () => <CatalogPage />,
  "/app/cmdb": () => <CmdbPage />,
  "/app/inventory": () => <InventoryPage />,
  "/app/sot": () => <SotPage tab="site" />,
  "/app/sot/sites": () => <SotPage tab="site" />,
  "/app/sot/devices": () => <SotPage tab="device" />,
  "/app/sot/interfaces": () => <SotPage tab="interface" />,
  "/app/sot/ipam": () => <SotPage tab="prefix" />,
  "/app/sot/vlans": () => <SotPage tab="vlan" />,
  "/app/sot/vrfs": () => <SotPage tab="vrf" />,
  "/app/sot/custom-fields": () => <SotPage tab="customFields" />,
  "/app/sot/tags": () => <SotPage tab="tags" />,
  "/app/sot/snapshots": () => <SotPage tab="snapshots" />,
  "/app/sot/conflicts": () => <SotPage tab="conflicts" />,
  "/app/spine": () => <SpinePage />,
  "/app/adapters": () => <AdaptersPage />,
  "/app/cron-tasks": () => <CronTasksPage />,
  "/app/discovery": () => <DiscoveryPage />,
  "/app/vendor-integrations": () => <VendorIntegrationsPage />,
  "/app/config": () => <ConfigPage />,
  "/app/scripts": () => <QappsPage />,
  "/app/git": () => <GitPage />,
  "/app/checks/pre": () => <IntentChecksPage phase="pre" />,
  "/app/checks/post": () => <IntentChecksPage phase="post" />,
  "/app/studio/checks": () => <IntentChecksPage phase="any" />,
  // Legacy route (pre-rename): redirect to Scripts.
  "/app/qapps": () => <LegacyQappsRedirect />,
  "/app/knowledge": () => <KnowledgePage />,
  "/app/sla": () => <SlaPage />,
  "/app/changes": () => <ChangesPage />,
  "/app/pending-approvals": () => <PendingApprovalsPage />,
  "/app/changes/calendar": () => <ChangeCalendarPage />,
  "/app/change-templates": () => <ChangeTemplatesPage />,
  "/app/custom-fields": () => <CustomFieldsPage />,
  "/app/outbox": () => <OutboxPage />,
  "/app/events": () => <EventsPage />,
  "/app/integrations": () => <IntegrationsPage />,
  "/app/eca-rules": () => <EcaRulesPage />,
  "/app/studio/home": () => <StudioCompanionPage view="home" />,
  "/app/studio/library": () => <StudioCompanionPage view="library" />,
  "/app/studio": () => <AutomationStudioPage view="builder" />,
  "/app/studio/versions": () => <StudioCompanionPage view="versions" />,
  "/app/studio/triggers": () => <StudioCompanionPage view="triggers" />,
  "/app/studio/templates": () => <StudioCompanionPage view="templates" />,
  "/app/studio/catalogue": () => <StudioCompanionPage view="catalogue" />,
  "/app/studio/approvals": () => <AutomationStudioPage view="approvals" />,
  "/app/studio/runs": () => <AutomationStudioPage view="runs" />,
  // Legacy paths land in the Studio (nav lives under Automation Studio).
  "/app/workflows": () => <AutomationStudioPage view="builder" />,
  "/app/workflow-instances": () => <AutomationStudioPage view="runs" />,
  "/app/relay": () => <RelayPage />,
  "/app/checks": () => <ChecksPage />,
  "/app/textfsm-templates": () => <TextFsmTemplatesPage />,
  "/app/intelligence": () => <DecisionIntelligencePage />,
  "/app/profile": (session) => <ProfilePage session={session} />,
  "/app/help": () => <HelpPage />,
};

/** Legacy /app/qapps bookmarks land on the renamed Scripts page. */
function LegacyQappsRedirect() {
  useEffect(() => {
    navigateForce("/app/scripts");
  }, []);
  return <p role="status">Redirecting to Scripts…</p>;
}

/** Honest state for an unknown shell route: never silently render
 *  Overview for a path that does not exist (Phase B §29.1). */
function NotFoundPage() {
  return (
    <EmptyState
      title="Page not found"
      description="This page doesn't exist in Molecule. It may have been moved, or the address may be wrong. No data was loaded for it."
      action={
        <Button onClick={() => navigate("/app/overview")}>
          Go to Overview
        </Button>
      }
    />
  );
}

export function App() {
  const route = useHashRoute();
  const [session, setSession] = useState<Session | null>(null);
  const [theme, setTheme] = useState<Theme>(() => getStoredTheme());
  const [engineDown, setEngineDown] = useState<string | null>(null);
  const [restarting, setRestarting] = useState(false);
  /** B-D2: message shown on the login screen after a session-expiry
   *  sign-out (the "Your session has expired…" string). */
  const [loginNotice, setLoginNotice] = useState<string | null>(null);
  /** A-D2: a sidebar navigation held by a dirty-form guard, waiting
   *  for the user to confirm discarding their changes. */
  const [pendingNav, setPendingNav] = useState<string | null>(null);
  /** C-D-C2: bumped whenever engine availability flips, so the
   *  current page remounts and reloads instead of showing stale
   *  data (down snapshot after recovery, live values after death). */
  const [reloadNonce, setReloadNonce] = useState(0);
  const prevEngineAvailable = useRef<boolean | null>(null);

  useEffect(() => {
    applyTheme(theme);
    return watchSystemTheme(() => applyTheme(getStoredTheme()));
  }, [theme]);

  // A revoked/expired session signs the user out from anywhere in the
  // app: the engine is the authority, the UI just reacts honestly.
  // B-D2: an expiry-driven sign-out says so on the login screen
  // instead of landing on a bare form.
  useEffect(() => {
    setSessionExpiredHandler(() => {
      clearSession();
      setSession(null);
      setLoginNotice("Your session has expired. Please sign in again.");
      navigate("/login");
    });
    return () => setSessionExpiredHandler(null);
  }, []);

  // Step 13: a mid-session password-change flag (an admin reset the
  // password after this session was created) routes to the change
  // page instead of signing the user out — the session stays valid
  // for exactly the change-password call.
  useEffect(() => {
    setPasswordChangeRequiredHandler(() => {
      navigate("/change-password");
    });
    return () => setPasswordChangeRequiredHandler(null);
  }, []);

  // A-D2: a dirty page form holds sidebar navigation; show the
  // discard dialog here (App level, above every page).
  useEffect(() => {
    onNavBlocked((path) => setPendingNav(path));
    return () => onNavBlocked(null);
  }, []);

  // Session permissions are a login-time snapshot in React state,
  // but the engine resolves them live from role_permissions on
  // every call (auth.me included). Re-read via refreshSession on
  // sign-in, every 30s, and on focus so grants added after login
  // (e.g. qapp:read seeded by migration v34 while an Admin session
  // was already open) appear in nav without a re-login, and
  // revoked grants disappear just as promptly.
  const sessionId = session && !session.preview ? session.sessionId : null;
  useEffect(() => {
    if (!sessionId || isDesignPreview) return;
    let cancelled = false;
    const refresh = () => {
      void getApi()
        .refreshSession()
        .then((ok) => {
          if (cancelled || !ok) return;
          const cur = getCurrentSession();
          if (!cur || cur.sessionId !== sessionId) return;
          setSession((prev) => {
            if (!prev || prev.sessionId !== sessionId) return prev;
            const same =
              prev.username === cur.username &&
              prev.displayName === cur.displayName &&
              prev.roles.join("\0") === cur.roles.join("\0") &&
              prev.permissions.join("\0") === cur.permissions.join("\0");
            return same
              ? prev
              : { ...prev, username: cur.username, displayName: cur.displayName, roles: cur.roles, permissions: cur.permissions };
          });
        })
        .catch(() => { /* keep last-known session; engine still enforces */ });
    };
    refresh();
    const timer = window.setInterval(refresh, 30_000);
    window.addEventListener("focus", refresh);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
      window.removeEventListener("focus", refresh);
    };
  }, [sessionId]);

  // Engine lifecycle events pushed from the main process.
  useEffect(() => {
    if (isDesignPreview) return;
    const api = getApi();
    if (!api.onEngineStatus) return;
    const unsubscribe = api.onEngineStatus((event) => {
      setEngineDown(event.available ? null : event.detail);
      // C-D-C2: on an availability flip, remount the current page so
      // it reloads (recovery) or shows the down state (death) instead
      // of keeping stale values.
      if (
        prevEngineAvailable.current !== null &&
        prevEngineAvailable.current !== event.available
      ) {
        setReloadNonce((n) => n + 1);
      }
      prevEngineAvailable.current = event.available;
    });
    return unsubscribe;
  }, []);

  const restartEngine = async () => {
    setRestarting(true);
    const res = await getApi().restartEngine();
    setRestarting(false);
    if (res.ok) setEngineDown(null);
    else setEngineDown(res.error.message);
  };

  const isShellRoute = route.startsWith("/app/");
  /** Search routes carry a query string (/app/search?q=foo). The
   *  path part selects the page; `q` is the applied query. */
  const routePath = route.split("?")[0];
  const isSearchRoute = routePath === "/app/search";
  const isSearchStatusRoute = routePath === "/app/search/status";
  const searchQuery = (() => {
    try {
      return new URLSearchParams(route.split("?")[1] ?? "").get("q") ?? "";
    } catch {
      return "";
    }
  })();
  /** Incident detail is a dynamic route: /app/incidents/INC-000001. */
  const incidentDetailNumber = route.startsWith("/app/incidents/")
    ? decodeURIComponent(route.slice("/app/incidents/".length)) || null
    : null;
  /** Problem detail is a dynamic route: /app/problems/PRB-000001. */
  const problemDetailNumber = route.startsWith("/app/problems/")
    ? decodeURIComponent(route.slice("/app/problems/".length)) || null
    : null;
  /** Request detail is a dynamic route: /app/requests/REQ-000001. */
  const requestDetailNumber = route.startsWith("/app/requests/")
    ? decodeURIComponent(route.slice("/app/requests/".length)) || null
    : null;
  /** Catalog item detail is a dynamic route: /app/catalog/<id>
   *  (/app/catalog/new is the create form). */
  const catalogDetailId = route.startsWith("/app/catalog/")
    ? decodeURIComponent(route.slice("/app/catalog/".length)) || null
    : null;
  /** CI detail is a dynamic route: /app/cmdb/CI-000001. */
  const ciDetailNumber = route.startsWith("/app/cmdb/")
    ? decodeURIComponent(route.slice("/app/cmdb/".length)) || null
    : null;
  /** Knowledge article detail is a dynamic route: /app/knowledge/KB-000001. */
  const knowledgeDetailNumber = route.startsWith("/app/knowledge/")
    ? decodeURIComponent(route.slice("/app/knowledge/".length)) || null
    : null;
  /** Change detail is a dynamic route: /app/changes/CHG-000001.
   *  /app/changes/calendar is a static route, not a change number. */
  const changeDetailNumber =
    route.startsWith("/app/changes/") && route !== "/app/changes/calendar"
      ? decodeURIComponent(route.slice("/app/changes/".length)) || null
      : null;
  /** Git repo detail is a dynamic route: /app/git/<slug> (plan #78 §2). */
  const gitRepoSlug = routePath.startsWith("/app/git/")
    ? decodeURIComponent(routePath.slice("/app/git/".length)) || null
    : null;
  const canEnterShell = session !== null || isDesignPreview;
  const effectiveSession = session ?? (isDesignPreview ? PREVIEW_SESSION : null);

  useEffect(() => {
    if (isShellRoute && !canEnterShell) navigate("/login");
    if (route === "/" || route === "") navigate("/login");
    // L-6: a signed-in user has no business on the auth routes —
    // send them to Overview instead of showing a login form they
    // do not need. /change-password is excluded on purpose: the
    // mid-session password-change flow navigates there while the
    // session is still valid.
    if (
      session !== null &&
      ["/login", "/first-admin", "/mfa", "/recovery"].includes(route)
    ) {
      navigate("/app/overview");
    }
  }, [route, isShellRoute, canEnterShell, session]);

  // L-6: /first-admin is only meaningful before setup. Once an admin
  // exists the engine reports firstAdminRequired=false; send the user
  // to /login instead of showing a setup form that cannot succeed.
  // A failed status lookup leaves the page alone (fail safe — the
  // setup page reports its own errors).
  useEffect(() => {
    if (route !== "/first-admin" || session !== null || isDesignPreview) return;
    let cancelled = false;
    void getApi()
      .getStatus()
      .then((res) => {
        if (!cancelled && res.ok && !res.data.firstAdminRequired) {
          navigate("/login");
        }
      })
      .catch(() => {
        // Fail safe: leave the setup page.
      });
    return () => {
      cancelled = true;
    };
  }, [route, session]);

  const handleLogin = (s: Session) => {
    if (!s.preview && s.sessionId) {
      const current: CurrentSession = {
        sessionId: s.sessionId,
        username: s.username,
        displayName: s.displayName,
        roles: s.roles,
        permissions: s.permissions,
      };
      setApiSession(current);
    }
    setLoginNotice(null);
    setSession(s);
    navigate("/app/overview");
  };

  const handleLogout = () => {
    void getApi()
      .logout()
      .finally(() => {
        clearSession();
        setSession(null);
        navigate("/login");
      });
  };

  const changeTheme = (t: Theme) => {
    setTheme(t);
    applyTheme(t);
  };

  return (
    <ToastProvider>
      <a className="skip-link" href="#main-content">
        Skip to main content
      </a>
      {isDesignPreview ? (
        <div className="preview-banner" role="note">
          Design preview — no backend, not authentication. No real users,
          sessions, or services are shown.
        </div>
      ) : null}
      {engineDown && !isDesignPreview ? (
        <div
          className="preview-banner"
          role="alert"
          style={{ background: "var(--danger-bg)", color: "var(--danger)" }}
        >
          The AAA engine is unavailable: {engineDown}{" "}
          <button
            type="button"
            className="link-button"
            disabled={restarting}
            onClick={() => void restartEngine()}
            style={{ color: "inherit", textDecoration: "underline" }}
          >
            {restarting ? "Restarting…" : "Restart engine"}
          </button>
        </div>
      ) : null}
      {route === "/login" ? (
        <LoginPage onLogin={handleLogin} theme={theme} onThemeChange={changeTheme} notice={loginNotice} />
      ) : route === "/mfa" ? (
        <MfaPage onLogin={handleLogin} />
      ) : route === "/change-password" ? (
        <ChangePasswordPage onLogin={handleLogin} />
      ) : route === "/first-admin" ? (
        <FirstAdminPage onDone={() => navigate("/login")} />
      ) : route === "/recovery" ? (
        <RecoveryPage onDone={() => navigate("/login")} />
      ) : isShellRoute && effectiveSession ? (
        <Shell
          route={route}
          session={effectiveSession}
          theme={theme}
          onThemeChange={changeTheme}
          onLogout={handleLogout}
        >
          {cloneElement(
            gitRepoSlug ? (
              <GitPage slug={gitRepoSlug} />
            ) : incidentDetailNumber ? (
              <IncidentDetailPage number={incidentDetailNumber} />
            ) : problemDetailNumber ? (
              <ProblemDetailPage number={problemDetailNumber} />
            ) : requestDetailNumber ? (
              <RequestDetailPage number={requestDetailNumber} />
            ) : catalogDetailId ? (
              <CatalogItemDetailPage id={catalogDetailId} />
            ) : ciDetailNumber ? (
              <CiDetailPage number={ciDetailNumber} />
            ) : knowledgeDetailNumber ? (
              <KnowledgeDetailPage number={knowledgeDetailNumber} />
            ) : changeDetailNumber ? (
              <ChangeDetailPage number={changeDetailNumber} />
            ) : isSearchRoute ? (
              <SearchPage initialQuery={searchQuery} />
            ) : isSearchStatusRoute ? (
              <SearchStatusPage />
            ) : SHELL_ROUTES[routePath] ? (
              SHELL_ROUTES[routePath](effectiveSession)
            ) : (
              <NotFoundPage />
            ),
            { key: `${reloadNonce}:${route}` },
          )}
        </Shell>
      ) : (
        <LoginPage onLogin={handleLogin} theme={theme} onThemeChange={changeTheme} notice={loginNotice} />
      )}
      <ConfirmDialog
        open={pendingNav !== null}
        title="Discard changes?"
        description="You have unsaved changes on this page. Leaving will discard them."
        confirmLabel="Discard changes"
        onConfirm={() => {
          const path = pendingNav;
          setPendingNav(null);
          if (path) navigateForce(path);
        }}
        onCancel={() => setPendingNav(null)}
      />
    </ToastProvider>
  );
}
