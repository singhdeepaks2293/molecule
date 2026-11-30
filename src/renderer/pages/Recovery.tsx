import { useEffect, useRef, useState } from "react";
import { Button, TextField, ValidationSummary } from "../components/primitives";
import { LogoMark } from "../components/Logo";
import { isDesignPreview } from "../lib/api";
import {
  combineValidators,
  minLength,
  required,
  useForm,
} from "../lib/forms";
import { navigate } from "../lib/router";
import { scorePassword } from "./FirstAdmin";

/**
 * Secure account recovery flow.
 *
 * There is no recovery endpoint on the engine in Phase C, so in the
 * default build the honest state is "Recovery is not configured for
 * this instance". The full flow (request → recovery-code verification →
 * new password → success) is implemented as UI and simulated locally
 * ONLY in design preview, clearly labelled.
 *
 * The flow never confirms whether an account exists: the request step
 * always reports the same outcome regardless of the username entered.
 *
 * Note: recovery codes ARE usable as an MFA method at sign-in
 * (`auth.mfaChallenge` with method "recovery-code"), but there is no
 * engine method to reset a password with one — that is a contract gap
 * for a later phase.
 */

type RecoveryStep = "request" | "code" | "reset" | "success";

const NOT_CONFIGURED =
  "Recovery is not configured for this instance. Contact your administrator to regain access.";

export function RecoveryPage({ onDone }: { onDone: () => void }) {
  const [step, setStep] = useState<RecoveryStep>("request");
  const [formError, setFormError] = useState("");
  const [requestSent, setRequestSent] = useState(false);

  // The reset form's confirm validator reads the current password
  // through this ref so the two fields can be compared without a
  // stale closure (useForm validators are per-field).
  const passwordRef = useRef("");

  const requestForm = useForm({
    initialValues: { username: "" },
    fields: { username: { label: "Username", id: "recovery-username" } },
    validators: { username: required("Username is required.") },
    onSubmit: async () => {
      setFormError("");
      if (!isDesignPreview) {
        // Default build: no recovery backend exists yet. Say so honestly
        // instead of pretending instructions were sent.
        setFormError(NOT_CONFIGURED);
        return;
      }
      // Design preview ONLY: simulate the request step locally.
      await new Promise((resolve) => window.setTimeout(resolve, 400));
      setRequestSent(true);
    },
  });

  const codeForm = useForm({
    initialValues: { code: "" },
    fields: { code: { label: "Recovery code", id: "recovery-code" } },
    validators: {
      code: (value: string) => {
        if (!value.trim()) return "Enter a recovery code.";
        if (value.replace(/[\s-]/g, "").length < 8) {
          return "Enter a complete recovery code.";
        }
        return undefined;
      },
    },
    onSubmit: async () => {
      setFormError("");
      if (!isDesignPreview) {
        setFormError(NOT_CONFIGURED);
        return;
      }
      // Design preview ONLY: any well-formed code advances the flow.
      setStep("reset");
    },
  });

  const resetForm = useForm({
    initialValues: { password: "", confirm: "" },
    fields: {
      password: { label: "New password", id: "recovery-new-password" },
      confirm: { label: "Confirm new password", id: "recovery-confirm-password" },
    },
    validators: {
      password: combineValidators(
        required("New password is required."),
        minLength(8, "Choose a stronger password (at least 8 characters)."),
        (value: string) =>
          scorePassword(value).score < 2
            ? "Choose a stronger password (at least 8 characters)."
            : undefined,
      ),
      confirm: combineValidators(
        required("Confirm your new password."),
        (value: string) =>
          value !== passwordRef.current ? "Passwords do not match." : undefined,
      ),
    },
    onSubmit: async () => {
      setFormError("");
      if (!isDesignPreview) {
        setFormError(NOT_CONFIGURED);
        return;
      }
      // Design preview ONLY: simulate the reset locally.
      await new Promise((resolve) => window.setTimeout(resolve, 400));
      setStep("success");
    },
  });

  const strength = scorePassword(resetForm.values.password);

  // Keep the confirm validator in sync with the password the user
  // just typed, so blur/submit validation compares current values.
  useEffect(() => {
    passwordRef.current = resetForm.values.password;
  }, [resetForm.values.password]);

  const goToStep = (next: RecoveryStep) => {
    setStep(next);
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
        <p className="login-tagline">Recover your account.</p>
        <p className="login-tagline-sub">
          Regain access with a recovery code. If recovery is not configured
          for this instance, your administrator can restore access.
        </p>
        <p className="login-security-note">
          Runs locally on this machine. No cloud account required. Recovery
          never reveals whether an account exists.
        </p>
      </div>

      <div className="login-right">
        <div className="login-card">
          <h1>Account recovery</h1>

          {isDesignPreview ? (
            <p className="form-note">
              Design preview — no administrator/session is actually created.
            </p>
          ) : null}

          {step === "request" ? (
            <>
              <p className="login-lede">
                Enter your username. If recovery is configured for this
                instance, instructions will be sent to the contact method
                on file for that account.
              </p>
              {formError ? (
                <p className="form-error" role="alert">
                  {formError}
                </p>
              ) : null}
              {requestSent ? (
                <div>
                  <p className="form-note" role="status">
                    If an account with that username exists, recovery
                    instructions have been sent. This message is always
                    shown, whether or not the account exists.
                  </p>
                  <div className="login-actions">
                    <Button
                      variant="primary"
                      type="button"
                      onClick={() => goToStep("code")}
                    >
                      I have a recovery code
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
                <form onSubmit={requestForm.handleSubmit} noValidate>
                  <ValidationSummary errors={requestForm.errorList} />
                  <TextField
                    label="Username"
                    type="text"
                    autoComplete="username"
                    hint="Recovery never reveals whether an account exists."
                    disabled={requestForm.isSubmitting}
                    required
                    {...requestForm.fieldProps("username")}
                  />
                  <div className="login-actions">
                    <Button
                      variant="primary"
                      type="submit"
                      loading={requestForm.isSubmitting}
                    >
                      {requestForm.isSubmitting
                        ? "Sending…"
                        : "Send recovery instructions"}
                    </Button>
                    <Button
                      variant="ghost"
                      type="button"
                      disabled={requestForm.isSubmitting}
                      onClick={() => navigate("/login")}
                    >
                      Back to sign in
                    </Button>
                  </div>
                </form>
              )}
              {!requestSent ? (
                <p className="form-note" style={{ marginTop: 16 }}>
                  Already have a recovery code?{" "}
                  <button
                    type="button"
                    className="link-button"
                    onClick={() => goToStep("code")}
                  >
                    Enter it here
                  </button>
                  .
                </p>
              ) : null}
            </>
          ) : null}

          {step === "code" ? (
            <>
              <p className="login-lede">
                Enter one of your recovery codes. Each code can be used
                only once.
              </p>
              {formError ? (
                <p className="form-error" role="alert">
                  {formError}
                </p>
              ) : null}
              <form onSubmit={codeForm.handleSubmit} noValidate>
                <ValidationSummary errors={codeForm.errorList} />
                <TextField
                  label="Recovery code"
                  type="text"
                  autoComplete="off"
                  placeholder="XXXX-XXXX-XXXX"
                  hint="Recovery-code verification: the code you saved when your account was set up. If you have no recovery codes left, contact your administrator."
                  disabled={codeForm.isSubmitting}
                  required
                  {...codeForm.fieldProps("code")}
                />
                <div className="login-actions">
                  <Button
                    variant="primary"
                    type="submit"
                    loading={codeForm.isSubmitting}
                  >
                    {codeForm.isSubmitting ? "Verifying…" : "Verify code"}
                  </Button>
                  <Button
                    variant="ghost"
                    type="button"
                    disabled={codeForm.isSubmitting}
                    onClick={() => goToStep("request")}
                  >
                    Back
                  </Button>
                </div>
              </form>
            </>
          ) : null}

          {step === "reset" ? (
            <>
              <p className="login-lede">
                Recovery code accepted. Choose a new password for your
                account.
              </p>
              {formError ? (
                <p className="form-error" role="alert">
                  {formError}
                </p>
              ) : null}
              <form onSubmit={resetForm.handleSubmit} noValidate>
                <ValidationSummary errors={resetForm.errorList} />
                <div className="form-grid">
                  <TextField
                    label="New password"
                    type="password"
                    autoComplete="new-password"
                    allowShowHide
                    disabled={resetForm.isSubmitting}
                    required
                    {...resetForm.fieldProps("password")}
                  />
                  <TextField
                    label="Confirm new password"
                    type="password"
                    autoComplete="new-password"
                    allowShowHide
                    disabled={resetForm.isSubmitting}
                    required
                    {...resetForm.fieldProps("confirm")}
                  />
                </div>
                {resetForm.values.password ? (
                  <p className="form-note">
                    Password strength: <strong>{strength.label}</strong>.
                    Use at least 12 characters with upper and lower case,
                    numbers, and symbols.
                  </p>
                ) : null}
                <div className="login-actions">
                  <Button
                    variant="primary"
                    type="submit"
                    loading={resetForm.isSubmitting}
                  >
                    {resetForm.isSubmitting
                      ? "Resetting password…"
                      : "Reset password"}
                  </Button>
                  <Button
                    variant="ghost"
                    type="button"
                    disabled={resetForm.isSubmitting}
                    onClick={() => navigate("/login")}
                  >
                    Cancel
                  </Button>
                </div>
              </form>
            </>
          ) : null}

          {step === "success" ? (
            <div>
              <p className="form-note" role="status">
                Your password has been reset. Sign in with your new
                password.
              </p>
              <div className="login-actions">
                <Button variant="primary" type="button" onClick={onDone}>
                  Return to sign in
                </Button>
              </div>
            </div>
          ) : null}
        </div>
      </div>
    </div>
  );
}
