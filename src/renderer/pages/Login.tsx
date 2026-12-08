import { useEffect, useState } from "react";
import type { Session } from "../App";
import {
  Button,
  Select,
  TextField,
  ValidationSummary,
} from "../components/primitives";
import { Dialog } from "../components/feedback";
import { LogoMark, TopologyGraphic } from "../components/Logo";
import { getApi, isDesignPreview, setPendingSessionId } from "../lib/api";
import { useForm, required } from "../lib/forms";
import { navigate } from "../lib/router";
import type { Theme } from "../lib/theme";
import type { ErrorCode } from "../../shared/ipc";

/**
 * Login page (spec §4, UI-01).
 *
 * No authentication logic lives here: every submit goes through the
 * preload bridge (`getApi().login`), which the Rust AAA engine will
 * serve in a later phase. In the default build the bridge answers
 * AUTH_SERVICE_UNAVAILABLE, which is surfaced honestly.
 *
 * Nothing is stored in localStorage by this page. Error messages are
 * generic on purpose — they never reveal whether a username exists.
 *
 * Premium brand/trust markup (CSS lives in the parallel stylesheet
 * pass; no styles are defined here). New class hooks in this file:
 *   .login-brand-block .login-brand-copy .login-brand-meta
 *   .login-brand-meta-item .login-topology
 *   .login-trust-item .login-trust-title .login-trust-detail
 *   .login-card-head .login-form .login-assurance
 *   .login-alert .login-alert--notice|--error
 *   .login-instance-meta .login-meta-item .login-meta-label
 *   .login-meta-value .login-footer-links .login-theme-field
 *     (instance meta carries data-state=checking|read|unavailable)
 * Existing classes (.login-layout/.login-two-panel/.login-panel*,
 * .login-card, .login-trust-list, .kv-list …) are kept alongside.
 */

/** The 14 login states (spec §4). States that live on another screen
 *  are rendered from here in design preview via the state switcher. */
export const LOGIN_STATES: string[] = [
  "initial",
  "empty-field",
  "invalid-credentials",
  "account-locked",
  "account-disabled",
  "auth-service-unavailable",
  "mfa-required",
  "mfa-verification",
  "invalid-mfa-code",
  "recovery-code-verification",
  "session-expired",
  "password-change-required",
  "first-admin-setup",
  "secure-recovery-flow",
];

type LoginErrorState =
  | "invalid-credentials"
  | "account-locked"
  | "account-disabled"
  | "auth-service-unavailable"
  | "session-expired"
  | "password-change-required";

/** Map a backend error code to the login state it renders as, plus a
 *  generic, user-safe message. Backend detail is never shown to an
 *  unauthenticated user. */
export function mapAuthError(code: ErrorCode): {
  state: LoginErrorState | "mfa-required" | "first-admin-setup";
  message: string;
} {
  switch (code) {
    case "INVALID_CREDENTIALS":
      return {
        state: "invalid-credentials",
        message: "The username or password is incorrect. Please try again.",
      };
    case "ACCOUNT_LOCKED":
      return {
        state: "account-locked",
        message:
          "This account is locked. Contact your administrator, or use account recovery.",
      };
    case "ACCOUNT_DISABLED":
      return {
        state: "account-disabled",
        message: "This account is disabled. Contact your administrator.",
      };
    case "AUTH_SERVICE_UNAVAILABLE":
      return {
        state: "auth-service-unavailable",
        message:
          "The authentication service is unavailable. The AAA engine may not be installed or may have stopped — please try again later.",
      };
    case "SESSION_EXPIRED":
      return {
        state: "session-expired",
        message: "Your session has expired. Please sign in again.",
      };
    case "PASSWORD_CHANGE_REQUIRED":
      return {
        state: "password-change-required",
        message:
          "Your password must be changed before you can sign in. You will be asked to choose a new password now.",
      };
    case "MAINTENANCE_MODE":
      return {
        state: "auth-service-unavailable",
        message:
          "The engine is gated for a self-update; sign-in is refused until the update completes and the gate is cleared. If this persists, run the operator recovery (adopt.mjs update-run --bootstrap) from the server terminal.",
      };
    case "MFA_REQUIRED":
      return {
        state: "mfa-required",
        message: "Multi-factor authentication is required for this account.",
      };
    case "FIRST_ADMIN_REQUIRED":
      return {
        state: "first-admin-setup",
        message:
          "No administrator exists yet. Set up the first administrator account to continue.",
      };
    default:
      return {
        state: "invalid-credentials",
        message: "Sign in failed. Please try again.",
      };
  }
}

/** User-safe message for each state, used by the design-preview switcher. */
function previewMessageFor(state: string): { title: string; body: string } {
  switch (state) {
    case "initial":
      return {
        title: "Initial",
        body: "The sign-in form, ready for credentials.",
      };
    case "empty-field":
      return {
        title: "Empty fields",
        body: "Username and password are required. Submit the empty form to see this state.",
      };
    case "invalid-credentials":
      return {
        title: "Invalid credentials",
        body: mapAuthError("INVALID_CREDENTIALS").message,
      };
    case "account-locked":
      return { title: "Account locked", body: mapAuthError("ACCOUNT_LOCKED").message };
    case "account-disabled":
      return { title: "Account disabled", body: mapAuthError("ACCOUNT_DISABLED").message };
    case "auth-service-unavailable":
      return {
        title: "Authentication service unavailable",
        body: mapAuthError("AUTH_SERVICE_UNAVAILABLE").message,
      };
    case "mfa-required":
      return {
        title: "MFA required",
        body: "Multi-factor authentication is required for this account. You will be taken to the verification screen.",
      };
    case "mfa-verification":
      return {
        title: "MFA verification",
        body: "This state renders on the MFA verification screen (/mfa).",
      };
    case "invalid-mfa-code":
      return {
        title: "Invalid MFA code",
        body: "This state renders on the MFA verification screen (/mfa) when the code is wrong or badly formatted.",
      };
    case "recovery-code-verification":
      return {
        title: "Recovery-code verification",
        body: "This state renders on the MFA verification screen (/mfa, recovery-code method) and in the secure recovery flow (/recovery).",
      };
    case "session-expired":
      return { title: "Session expired", body: mapAuthError("SESSION_EXPIRED").message };
    case "password-change-required":
      return {
        title: "Password change required",
        body: mapAuthError("PASSWORD_CHANGE_REQUIRED").message,
      };
    case "first-admin-setup":
      return {
        title: "First-admin setup",
        body: "No administrator exists yet. You will be taken to first-admin setup.",
      };
    case "secure-recovery-flow":
      return {
        title: "Secure recovery flow",
        body: "This state renders on the account recovery screen (/recovery).",
      };
    default:
      return { title: "", body: "" };
  }
}

export function LoginPage({
  onLogin,
  theme,
  onThemeChange,
  notice,
}: {
  onLogin: (s: Session) => void;
  theme: Theme;
  onThemeChange: (t: Theme) => void;
  /** B-D2: shown when the user landed here after a session-expiry
   *  sign-out (e.g. "Your session has expired. Please sign in again."). */
  notice?: string | null;
}) {
  const [formError, setFormError] = useState("");
  const [appVersion, setAppVersion] = useState<string | null>(null);
  const [instanceId, setInstanceId] = useState<string | null>(null);
  /** Honest instance-meta state: "checking" until the status read
   *  settles, then "read" or "unavailable" — never "unavailable"
   *  merely because the read has not finished yet. */
  const [statusState, setStatusState] = useState<
    "checking" | "read" | "unavailable"
  >("checking");
  const [previewState, setPreviewState] = useState<string>("initial");
  const [infoDialog, setInfoDialog] = useState<"security" | "help" | null>(null);

  useEffect(() => {
    let cancelled = false;
    void getApi()
      .getStatus()
      .then((res) => {
        if (cancelled) return;
        if (res.ok) {
          setAppVersion(res.data.appVersion);
          setInstanceId(res.data.instanceId);
          setStatusState("read");
          // Phase C fix: a fresh instance has no administrator, so the
          // sign-in form is a dead end — route straight to first-admin
          // setup. (The engine never returns FIRST_ADMIN_REQUIRED from
          // login — an unknown username is just INVALID_CREDENTIALS —
          // so this status check is the only path to setup.)
          if (res.data.firstAdminRequired) navigate("/first-admin");
        } else {
          setStatusState("unavailable");
        }
      })
      .catch(() => {
        if (!cancelled) {
          setAppVersion(null);
          setInstanceId(null);
          setStatusState("unavailable");
        }
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const form = useForm({
    initialValues: { username: "", password: "" },
    fields: {
      username: { label: "Username", id: "login-username" },
      password: { label: "Password", id: "login-password" },
    },
    validators: {
      username: required("Username is required."),
      password: required("Password is required."),
    },
    onSubmit: async (values) => {
      setFormError("");
      let res;
      try {
        res = await getApi().login({
          username: values.username.trim(),
          password: values.password,
        });
      } catch {
        setFormError(mapAuthError("AUTH_SERVICE_UNAVAILABLE").message);
        return;
      }
      if (res.ok) {
        if (res.data.passwordChangeRequired) {
          // Step 13: the account must change its password first
          // (temporary password, or an admin reset). The pending
          // session id is the single-use token for the change —
          // stored in memory only, never "".
          if (res.data.pendingSessionId) {
            setPendingSessionId(res.data.pendingSessionId);
            navigate("/change-password");
            return;
          }
          setFormError(
            "Your password must be changed, but the server did not return a pending session. Please try signing in again.",
          );
          return;
        }
        if (res.data.mfaRequired) {
          // Phase C fix: the login response carries the pending session
          // id for the MFA challenge — stored in memory only, never "".
          if (res.data.pendingSessionId) {
            setPendingSessionId(res.data.pendingSessionId);
            navigate("/mfa");
            return;
          }
          setFormError(
            "Multi-factor authentication is required, but the server did not return a pending session. Please try signing in again.",
          );
          return;
        }
        if (!res.data.sessionId) {
          setFormError(mapAuthError("AUTH_SERVICE_UNAVAILABLE").message);
          return;
        }
        onLogin({
          sessionId: res.data.sessionId,
          username: res.data.username,
          displayName: res.data.displayName,
          roles: res.data.roles,
          permissions: res.data.permissions ?? [],
          mfaSetupRequired: res.data.mfaSetupRequired === true,
          preview: false,
        });
        return;
      }
      const mapped = mapAuthError(res.error.code);
      if (mapped.state === "mfa-required") {
        navigate("/mfa");
        return;
      }
      if (mapped.state === "first-admin-setup") {
        navigate("/first-admin");
        return;
      }
      setFormError(mapped.message);
    },
  });

  const preview = isDesignPreview ? previewMessageFor(previewState) : null;

  return (
    <div className="login-layout login-two-panel">
      <section className="login-left login-panel login-panel-brand" aria-label="About Molecule">
        <div className="login-brand-block">
          <div className="login-brand">
            <LogoMark size={44} />
            <div className="login-brand-copy">
              <p className="login-brand-name">Molecule</p>
              <p className="login-subtitle">Network Orchestration</p>
            </div>
          </div>
          <p className="login-brand-meta">
            <span className="login-brand-meta-item">Local AAA engine</span>
            <span className="login-brand-meta-item">Operator console</span>
            <span className="login-brand-meta-item">Automation Studio</span>
          </p>
        </div>
        <div className="login-brand-copy">
          <p className="login-tagline">Secure access. Complete control.</p>
          <p className="login-tagline-sub">
            Sign in to manage your network devices, automation, and access
            policies from one local console.
          </p>
        </div>
        <div className="login-topology">
          <TopologyGraphic />
        </div>
        <p className="login-security-note">
          Runs locally on this machine. No cloud account required. Your
          credentials and audit trail never leave this instance.
        </p>
        <ul className="login-trust-list">
          <li className="login-trust-item">
            <span className="login-trust-title">Local-first instance</span>
            <span className="login-trust-detail">
              Credentials and the audit trail stay on this machine.
            </span>
          </li>
          <li className="login-trust-item">
            <span className="login-trust-title">Audited operator access</span>
            <span className="login-trust-detail">
              Sign-in activity is recorded in the local audit log.
            </span>
          </li>
          <li className="login-trust-item">
            <span className="login-trust-title">Second factor supported</span>
            <span className="login-trust-detail">
              Authenticator-app and recovery-code verification when MFA is
              enabled for your account.
            </span>
          </li>
          <li className="login-trust-item">
            <span className="login-trust-title">No cloud account required</span>
            <span className="login-trust-detail">
              Access is provisioned for this instance by its administrator.
            </span>
          </li>
        </ul>
      </section>

      <main className="login-right login-panel login-panel-form">
        <div className="login-card">
          <div className="login-card-head">
            <h1 className="login-title">Sign in to Molecule</h1>
            <p className="login-lede">
              Use the administrator or operator account created for this
              instance.
            </p>
          </div>

          {notice ? (
            <p
              className="form-note login-alert login-alert--notice"
              role="status"
              id="login-notice"
            >
              {notice}
            </p>
          ) : null}

          {formError ? (
            <p className="form-error login-alert login-alert--error" role="alert">
              {formError}
            </p>
          ) : null}

          <form className="login-form" onSubmit={form.handleSubmit} noValidate>
            <ValidationSummary errors={form.errorList} />
            <TextField
              label="Username"
              type="text"
              autoComplete="username"
              hint="The username created for this instance."
              disabled={form.isSubmitting}
              required
              {...form.fieldProps("username")}
            />
            <TextField
              label="Password"
              type="password"
              autoComplete="current-password"
              allowShowHide
              disabled={form.isSubmitting}
              required
              {...form.fieldProps("password")}
            />
            <div className="login-actions">
              <Button
                variant="primary"
                type="submit"
                loading={form.isSubmitting}
              >
                {form.isSubmitting ? "Signing in…" : "Sign in"}
              </Button>
              <Button
                variant="ghost"
                type="button"
                disabled={form.isSubmitting}
                onClick={() => navigate("/recovery")}
              >
                Forgot password
              </Button>
            </div>
          </form>

          <p className="login-assurance">
            Sessions are held in memory only and expire automatically.
            Authentication is handled by the local AAA engine — nothing is
            sent to a cloud service.
          </p>

          {isDesignPreview ? (
            <>
              <div className="login-actions" style={{ marginTop: 12 }}>
                <Button
                  variant="secondary"
                  type="button"
                  onClick={() => navigate("/app/overview")}
                >
                  Enter design preview
                </Button>
              </div>
              <div className="state-switcher">
                <Select
                  id="login-state-switcher"
                  label="Design preview — view login state"
                  value={previewState}
                  onChange={(e) => setPreviewState(e.target.value)}
                  options={LOGIN_STATES.map((s) => ({ value: s, label: s }))}
                />
                {preview && previewState !== "initial" ? (
                  <div style={{ marginTop: 12 }}>
                    <p className="form-error" role="status">
                      <strong>{preview.title}.</strong> {preview.body}
                    </p>
                    {previewState === "mfa-required" ||
                    previewState === "mfa-verification" ||
                    previewState === "invalid-mfa-code" ||
                    previewState === "recovery-code-verification" ? (
                      <Button
                        variant="secondary"
                        type="button"
                        onClick={() => navigate("/mfa")}
                      >
                        Open MFA verification
                      </Button>
                    ) : null}
                    {previewState === "first-admin-setup" ? (
                      <Button
                        variant="secondary"
                        type="button"
                        onClick={() => navigate("/first-admin")}
                      >
                        Open first-admin setup
                      </Button>
                    ) : null}
                    {previewState === "secure-recovery-flow" ||
                    previewState === "recovery-code-verification" ? (
                      <Button
                        variant="secondary"
                        type="button"
                        onClick={() => navigate("/recovery")}
                      >
                        Open account recovery
                      </Button>
                    ) : null}
                  </div>
                ) : null}
              </div>
            </>
          ) : null}

          <footer className="login-footer">
            <dl
              className="kv-list kv-list-stacked login-instance-meta"
              data-state={statusState}
              aria-label="Instance details"
            >
              <div className="login-meta-item">
                <dt className="login-meta-label">Engine status</dt>
                <dd className="login-meta-value">
                  {statusState === "checking"
                    ? "Checking…"
                    : statusState === "read"
                      ? "Status read from local engine"
                      : "Unavailable — status could not be read"}
                </dd>
              </div>
              <div className="login-meta-item">
                <dt className="login-meta-label">Version</dt>
                <dd className="mono login-meta-value">
                  {appVersion ??
                    (statusState === "checking" ? "checking…" : "unavailable")}
                </dd>
              </div>
              <div className="login-meta-item">
                <dt className="login-meta-label">Instance ID</dt>
                <dd className="mono login-meta-value">
                  {instanceId ??
                    (statusState === "checking" ? "checking…" : "unavailable")}
                </dd>
              </div>
            </dl>
            <p className="login-footer-links">
              <button
                type="button"
                className="link-button"
                onClick={() => setInfoDialog("security")}
              >
                Security info
              </button>
              {" · "}
              <button
                type="button"
                className="link-button"
                onClick={() => setInfoDialog("help")}
              >
                Help
              </button>
            </p>
            <div className="login-theme-field">
            <Select
              id="login-theme"
              label="Theme"
              value={theme}
              onChange={(e) => onThemeChange(e.target.value as Theme)}
              options={[
                { value: "system", label: "System" },
                { value: "light", label: "Light" },
                { value: "dark", label: "Dark" },
              ]}
            />
            </div>
          </footer>
        </div>
      </main>
      {infoDialog === "security" ? (
        <Dialog title="Security info" onClose={() => setInfoDialog(null)}>
          <p className="form-note">
            Molecule runs locally on this machine. Authentication is handled
            by the local AAA engine; no credentials are sent to any cloud
            service. Sessions are held in memory only and expire
            automatically. If your account is locked, contact your
            administrator.
          </p>
        </Dialog>
      ) : null}
      {infoDialog === "help" ? (
        <Dialog title="Help" onClose={() => setInfoDialog(null)}>
          <p className="form-note">
            Sign in with the username and password created for this instance.
            If you have forgotten your password, use “Forgot password” to
            start account recovery. If no administrator exists yet, you will
            be asked to set one up first. For anything else, contact your
            administrator.
          </p>
        </Dialog>
      ) : null}
    </div>
  );
}
