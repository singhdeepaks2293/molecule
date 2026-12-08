import { useState } from "react";
import type { Session } from "../App";
import {
  Button,
  Tabs,
  TextField,
  ValidationSummary,
} from "../components/primitives";
import { LogoMark, TopologyGraphic } from "../components/Logo";
import { getApi, getPendingSessionId, isDesignPreview } from "../lib/api";
import {
  combineValidators,
  matchesPattern,
  required,
  useForm,
} from "../lib/forms";
import { navigate } from "../lib/router";
import { mapAuthError } from "./Login";

/**
 * MFA verification screen (UI-02).
 *
 * Separate from the login screen: the user arrives here when sign-in
 * reports MFA_REQUIRED. Verification goes through the bridge
 * (`getApi().mfaChallenge`) using the pending session id the login
 * response carried (held in memory only by `src/renderer/lib/api.ts`).
 * The challenge is never sent with an empty session id: if no pending
 * session exists (e.g. the page was opened directly), the user is sent
 * back to sign in.
 *
 * Recovery codes are never displayed on this screen — they are only
 * entered here, one at a time.
 *
 * Premium brand/trust markup (CSS lives in the parallel stylesheet
 * pass; no styles are defined here). This screen now uses the same
 * two-panel shell as Login. New class hooks in this file:
 *   .mfa-layout .mfa-panel-brand .mfa-panel-form .mfa-card
 *   .mfa-trust-list .mfa-card-head .mfa-form .mfa-field
 *   .mfa-actions .mfa-help .mfa-verified
 *   .auth-steps .auth-step .auth-step--done .auth-step--current
 * plus the shared Login hooks (.login-brand-block/-copy/-meta,
 * .login-topology, .login-trust-item/-title/-detail,
 * .login-alert--notice|--error).
 */

type MfaMethod = "totp" | "recovery-code";

export function MfaPage({ onLogin }: { onLogin: (s: Session) => void }) {
  const [method, setMethod] = useState<MfaMethod>("totp");
  const [formError, setFormError] = useState("");
  const [verified, setVerified] = useState(false);

  const form = useForm({
    initialValues: { code: "" },
    fields: { code: { label: "Verification code", id: "mfa-code" } },
    validators: {
      code: (value: string) => {
        if (method === "totp") {
          return combineValidators(
            required("Enter the 6-digit code from your authenticator app."),
            matchesPattern(
              /^\d{6}$/,
              "Enter the 6-digit code from your authenticator app.",
            ),
          )(value);
        }
        // Recovery code: groups of characters separated by dashes or spaces.
        const compact = value.replace(/[\s-]/g, "");
        if (!value.trim()) return "Enter a recovery code.";
        if (compact.length < 8) return "Enter a complete recovery code.";
        return undefined;
      },
    },
    onSubmit: async (values) => {
      setFormError("");

      if (isDesignPreview) {
        // Design preview ONLY: simulate the verification UI locally.
        // No session is actually created.
        await new Promise((resolve) => window.setTimeout(resolve, 400));
        setVerified(true);
        return;
      }

      let res;
      try {
        // The pending session id comes from the login response (memory
        // only). getApi().mfaChallenge refuses to send an empty one.
        res = await getApi().mfaChallenge({
          sessionId: getPendingSessionId() ?? undefined,
          code: values.code.trim(),
          method,
        });
      } catch {
        setFormError(mapAuthError("AUTH_SERVICE_UNAVAILABLE").message);
        return;
      }
      if (res.ok) {
        if (res.data.mfaRequired) {
          setFormError("Multi-factor authentication is still required. Please try again.");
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
      if (res.error.code === "MFA_INVALID") {
        // Invalid MFA code state: backend rejection.
        setFormError("The verification code is incorrect. Please try again.");
        return;
      }
      setFormError(mapAuthError(res.error.code).message);
    },
  });

  const switchMethod = (id: string) => {
    setMethod(id as MfaMethod);
    form.resetForm();
    setFormError("");
  };

  return (
    <div className="login-layout login-two-panel mfa-layout">
      <section
        className="login-left login-panel login-panel-brand mfa-panel-brand"
        aria-label="About Molecule"
      >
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
          <p className="login-tagline">Verify it&apos;s you.</p>
          <p className="login-tagline-sub">
            Multi-factor authentication protects this instance even if a
            password is stolen.
          </p>
        </div>
        <div className="login-topology">
          <TopologyGraphic />
        </div>
        <p className="login-security-note">
          Runs locally on this machine. No cloud account required. Your
          credentials and audit trail never leave this instance.
        </p>
        <ul className="login-trust-list mfa-trust-list">
          <li className="login-trust-item">
            <span className="login-trust-title">
              Authenticator or recovery code
            </span>
            <span className="login-trust-detail">
              Use the current 6-digit code, or one saved recovery code.
            </span>
          </li>
          <li className="login-trust-item">
            <span className="login-trust-title">Codes are never shown here</span>
            <span className="login-trust-detail">
              Recovery codes are entered on this screen, never displayed by
              it — and each one works only once.
            </span>
          </li>
          <li className="login-trust-item">
            <span className="login-trust-title">Verified locally</span>
            <span className="login-trust-detail">
              The local AAA engine checks the code; nothing is sent to a
              cloud service.
            </span>
          </li>
          <li className="login-trust-item">
            <span className="login-trust-title">Audited operator access</span>
            <span className="login-trust-detail">
              Verification is recorded in the local audit log.
            </span>
          </li>
        </ul>
      </section>

      <main className="login-right login-panel login-panel-form mfa-panel-form">
        <div className="login-card mfa-card">
          <div className="login-card-head mfa-card-head">
            <h1 className="login-title">Two-factor verification</h1>
            <p className="login-lede">
              Enter the code from your authenticator app, or use a recovery
              code.
            </p>
          </div>

          <ol className="auth-steps" aria-label="Sign-in progress">
            <li className="auth-step auth-step--done">Password</li>
            <li
              className="auth-step auth-step--current"
              aria-current="step"
            >
              Verification
            </li>
          </ol>

          {isDesignPreview ? (
            <p className="form-note login-alert login-alert--notice">
              Design preview — no administrator/session is actually created.
            </p>
          ) : null}

          {verified ? (
            <div className="mfa-verified">
              <p className="form-note login-alert login-alert--notice" role="status">
                Verification succeeded (design preview). In the real build
                this step completes sign-in and opens the console.
              </p>
              <div className="login-actions mfa-actions">
                <Button
                  variant="primary"
                  type="button"
                  onClick={() => navigate("/app/overview")}
                >
                  Continue to overview
                </Button>
                <Button
                  variant="ghost"
                  type="button"
                  onClick={() => navigate("/login")}
                >
                  Back to sign in
                </Button>
              </div>
            </div>
          ) : (
            <>
              {formError ? (
                <p
                  className="form-error login-alert login-alert--error"
                  role="alert"
                >
                  {formError}
                </p>
              ) : null}

              <Tabs
                tabs={[
                  { id: "totp", label: "Authenticator app" },
                  { id: "recovery-code", label: "Recovery code" },
                ]}
                active={method}
                onChange={switchMethod}
              />

              <form
                className="login-form mfa-form"
                onSubmit={form.handleSubmit}
                noValidate
              >
                <ValidationSummary errors={form.errorList} />
                {method === "totp" ? (
                  <div className="mfa-field">
                    <TextField
                      label="6-digit code"
                      type="text"
                      inputMode="numeric"
                      autoComplete="one-time-code"
                      maxLength={6}
                      placeholder="123456"
                      hint="Open your authenticator app and enter the current 6-digit code for Molecule. Codes change every 30 seconds."
                      disabled={form.isSubmitting}
                      required
                      {...form.fieldProps("code")}
                      onChange={(e) =>
                        form.setValue(
                          "code",
                          e.target.value.replace(/\D/g, "").slice(0, 6),
                        )
                      }
                    />
                  </div>
                ) : (
                  <div className="mfa-field">
                    <TextField
                      label="Recovery code"
                      type="text"
                      autoComplete="off"
                      placeholder="XXXX-XXXX-XXXX"
                      hint="Recovery-code verification: enter one of the recovery codes you saved when multi-factor authentication was set up. Each recovery code can be used only once. If you have no recovery codes left, contact your administrator — recovery codes are never shown here."
                      disabled={form.isSubmitting}
                      required
                      {...form.fieldProps("code")}
                    />
                  </div>
                )}
                <div className="login-actions mfa-actions">
                  <Button
                    variant="primary"
                    type="submit"
                    loading={form.isSubmitting}
                  >
                    {form.isSubmitting ? "Verifying…" : "Verify"}
                  </Button>
                  <Button
                    variant="ghost"
                    type="button"
                    disabled={form.isSubmitting}
                    onClick={() => navigate("/login")}
                  >
                    Back to sign in
                  </Button>
                </div>
              </form>

              <p className="form-note mfa-help">
                Lost access to your authenticator app and your recovery
                codes? Use{" "}
                <button
                  type="button"
                  className="link-button"
                  onClick={() => navigate("/recovery")}
                >
                  account recovery
                </button>
                .
              </p>
            </>
          )}
        </div>
      </main>
    </div>
  );
}
