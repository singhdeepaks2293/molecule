import { useState } from "react";
import type { Session } from "../App";
import {
  Button,
  Tabs,
  TextField,
  ValidationSummary,
} from "../components/primitives";
import { LogoMark } from "../components/Logo";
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
    <div className="login-layout">
      <div className="login-left">
        <div className="login-brand">
          <LogoMark size={44} />
          <div>
            <p className="login-brand-name">Molecule</p>
            <p className="login-subtitle">Network Orchestration</p>
          </div>
        </div>
        <p className="login-tagline">Verify it&apos;s you.</p>
        <p className="login-tagline-sub">
          Multi-factor authentication protects this instance even if a
          password is stolen.
        </p>
        <p className="login-security-note">
          Runs locally on this machine. No cloud account required.
        </p>
      </div>

      <div className="login-right">
        <div className="login-card">
          <h1 className="login-title">Two-factor verification</h1>
          <p className="login-lede">
            Enter the code from your authenticator app, or use a recovery
            code.
          </p>

          {isDesignPreview ? (
            <p className="form-note">
              Design preview — no administrator/session is actually created.
            </p>
          ) : null}

          {verified ? (
            <div>
              <p className="form-note" role="status">
                Verification succeeded (design preview). In the real build
                this step completes sign-in and opens the console.
              </p>
              <div className="login-actions">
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
                <p className="form-error" role="alert">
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

              <form onSubmit={form.handleSubmit} noValidate>
                <ValidationSummary errors={form.errorList} />
                {method === "totp" ? (
                  <>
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
                  </>
                ) : (
                  <>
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
                  </>
                )}
                <div className="login-actions">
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

              <p className="form-note" style={{ marginTop: 16 }}>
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
      </div>
    </div>
  );
}
