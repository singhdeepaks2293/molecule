import { useState } from "react";
import type { Session } from "../App";
import {
  Button,
  TextField,
  ValidationSummary,
} from "../components/primitives";
import { LogoMark } from "../components/Logo";
import {
  getApi,
  getCurrentSession,
  getPendingSessionId,
  isDesignPreview,
  setPendingSessionId,
} from "../lib/api";
import {
  combineValidators,
  minLength,
  required,
  useForm,
} from "../lib/forms";
import { navigate } from "../lib/router";
import { mapAuthError } from "./Login";

/**
 * Password-change screen (Step 13 — the password-change-required
 * state, Phase D open item).
 *
 * Two modes, one page:
 *
 * * Pending mode — the user arrived from sign-in, where login
 *   returned `passwordChangeRequired` with a pending session id
 *   (held in memory only). Only the new password is asked: the
 *   pending token already proves the password was verified at
 *   login. On success the login completes — a full session, or a
 *   fresh MFA pending session when MFA is enabled.
 * * Current-session mode — the user is already signed in and their
 *   account was flagged afterwards (an admin reset the password
 *   mid-session). The current password is asked as well, because
 *   this is the full-session path of `auth.changePassword`.
 *
 * With neither a pending id nor a current session (e.g. the page
 * was opened directly), the user is sent back to sign in. Nothing
 * is stored in localStorage by this page.
 */
export function ChangePasswordPage({ onLogin }: { onLogin: (s: Session) => void }) {
  const [formError, setFormError] = useState("");
  const [done, setDone] = useState(false);
  const pendingSessionId = getPendingSessionId();
  const currentSession = getCurrentSession();
  const pendingMode = pendingSessionId !== null;

  const form = useForm({
    initialValues: { currentPassword: "", newPassword: "", confirmPassword: "" },
    fields: {
      currentPassword: { label: "Current password", id: "change-current-password" },
      newPassword: { label: "New password", id: "change-new-password" },
      confirmPassword: { label: "Confirm new password", id: "change-confirm-password" },
    },
    validators: {
      currentPassword: pendingMode
        ? () => undefined
        : required("Enter your current password."),
      newPassword: combineValidators(
        required("Enter a new password."),
        minLength(12, "New password must be at least 12 characters."),
      ),
      confirmPassword: required("Confirm the new password."),
    },
    onSubmit: async (values) => {
      setFormError("");
      if (values.newPassword !== values.confirmPassword) {
        setFormError("The new passwords do not match.");
        return;
      }
      if (isDesignPreview) {
        // Design preview ONLY: simulate the change locally.
        await new Promise((resolve) => window.setTimeout(resolve, 400));
        setDone(true);
        return;
      }
      let res;
      try {
        res = pendingMode
          ? await getApi().changePasswordWithPending({
              sessionId: pendingSessionId,
              newPassword: values.newPassword,
            })
          : await getApi().changePassword({
              currentPassword: values.currentPassword,
              newPassword: values.newPassword,
            });
      } catch {
        setFormError(mapAuthError("AUTH_SERVICE_UNAVAILABLE").message);
        return;
      }
      if (!res.ok) {
        if (res.error.code === "SESSION_EXPIRED") {
          setFormError("Your session has expired. Please sign in again.");
          return;
        }
        if (res.error.code === "INVALID_CREDENTIALS") {
          setFormError("The current password is incorrect.");
          return;
        }
        setFormError(mapAuthError(res.error.code).message);
        return;
      }
      const data = res.data;
      if (data === null) {
        // Full-session path (current-session mode): the bridge
        // normalised `{"changed": true}` to null. The password is
        // changed, the session stays valid.
        setDone(true);
        return;
      }
      if (data && typeof data === "object" && "pendingSessionId" in data && data.pendingSessionId) {
        // MFA is enabled: the change completed the password step and
        // issued a fresh MFA pending session.
        setPendingSessionId(data.pendingSessionId as string);
        navigate("/mfa");
        return;
      }
      if (data && typeof data === "object" && "sessionId" in data && data.sessionId) {
        onLogin({
          sessionId: data.sessionId as string,
          username: (data as { username: string }).username,
          displayName: (data as { displayName: string }).displayName,
          roles: (data as { roles: string[] }).roles,
          permissions: (data as { permissions?: string[] }).permissions ?? [],
          mfaSetupRequired: (data as { mfaSetupRequired?: boolean }).mfaSetupRequired === true,
          preview: false,
        });
        return;
      }
      setFormError(mapAuthError("AUTH_SERVICE_UNAVAILABLE").message);
    },
  });

  if (!pendingMode && !currentSession) {
    return (
      <div className="login-layout">
        <div className="login-right">
          <div className="login-card">
            <h1 className="login-title">Change password</h1>
            <p className="form-error" role="alert">
              There is no password-change session. Please sign in again.
            </p>
            <div className="login-actions">
              <Button variant="primary" type="button" onClick={() => navigate("/login")}>
                Back to sign in
              </Button>
            </div>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="login-layout">
      <div className="login-left">
        <div className="login-brand">
          <LogoMark size={44} />
          <div>
            <p className="login-brand-name">Molecule</p>
            <p className="login-subtitle">Network Orchestration</p>
          </div>
        </div>
        <p className="login-tagline">Choose a new password.</p>
        <p className="login-tagline-sub">
          {pendingMode
            ? "Your password must be changed before you can sign in. Your old password will stop working as soon as the new one is set."
            : "Your administrator reset your password, so it must be changed before you can continue. Your other sessions were revoked."}
        </p>
        <p className="login-security-note">
          Runs locally on this machine. No cloud account required.
        </p>
      </div>

      <div className="login-right">
        <div className="login-card">
          <h1 className="login-title">Change password</h1>
          {done ? (
            <>
              <p className="form-note" role="status">
                Password changed. Your other sessions were revoked; this
                session stays signed in.
              </p>
              <div className="login-actions">
                <Button variant="primary" type="button" onClick={() => navigate("/app/overview")}>
                  Continue to Molecule
                </Button>
              </div>
            </>
          ) : (
            <form onSubmit={form.handleSubmit} noValidate>
              <ValidationSummary errors={form.errorList} />
              {formError ? (
                <p className="form-error" role="alert">
                  {formError}
                </p>
              ) : null}
              {!pendingMode ? (
                <TextField
                  label="Current password"
                  type="password"
                  autoComplete="current-password"
                  allowShowHide
                  disabled={form.isSubmitting}
                  required
                  {...form.fieldProps("currentPassword")}
                />
              ) : null}
              <TextField
                label="New password"
                type="password"
                autoComplete="new-password"
                allowShowHide
                hint="At least 12 characters."
                disabled={form.isSubmitting}
                required
                {...form.fieldProps("newPassword")}
              />
              <TextField
                label="Confirm new password"
                type="password"
                autoComplete="new-password"
                allowShowHide
                disabled={form.isSubmitting}
                required
                {...form.fieldProps("confirmPassword")}
              />
              <div className="login-actions">
                <Button
                  variant="primary"
                  type="submit"
                  loading={form.isSubmitting}
                >
                  {form.isSubmitting ? "Changing…" : "Change password"}
                </Button>
                <Button
                  variant="ghost"
                  type="button"
                  disabled={form.isSubmitting}
                  onClick={() => navigate(pendingMode ? "/login" : "/app/overview")}
                >
                  Cancel
                </Button>
              </div>
            </form>
          )}
        </div>
      </div>
    </div>
  );
}
