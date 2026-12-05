import { useEffect, useRef, useState } from "react";
import { Button, TextField, ValidationSummary } from "../components/primitives";
import { ConfirmDialog } from "../components/feedback";
import { LogoMark } from "../components/Logo";
import { getApi, isDesignPreview } from "../lib/api";
import {
  combineValidators,
  minLength,
  required,
  useForm,
  useUnsavedChanges,
} from "../lib/forms";
import { navigate } from "../lib/router";
import { mapAuthError } from "./Login";

/**
 * First-administrator setup (UI-03).
 *
 * Shown when no administrator exists yet (FIRST_ADMIN_REQUIRED). There
 * is no public self-registration and no default administrator account:
 * this screen exists only for the very first setup of a fresh instance,
 * and only until the first administrator is created.
 *
 * Setup goes through the bridge (`getApi().setupFirstAdmin`). In the
 * default build the real engine creates the administrator and returns
 * the recovery codes (and, when MFA is enabled, the TOTP secret and
 * provisioning URI) exactly once, shown here and never again.
 */

type StrengthLabel = "Weak" | "Fair" | "Good" | "Strong";

interface Strength {
  score: number; // 0..6
  label: StrengthLabel;
  percent: number;
}

/** Small strength scorer: length plus character classes. */
export function scorePassword(password: string): Strength {
  let score = 0;
  if (password.length >= 8) score += 1;
  if (password.length >= 12) score += 1;
  if (/[a-z]/.test(password)) score += 1;
  if (/[A-Z]/.test(password)) score += 1;
  if (/\d/.test(password)) score += 1;
  if (/[^A-Za-z0-9]/.test(password)) score += 1;
  const label: StrengthLabel =
    score <= 1 ? "Weak" : score <= 3 ? "Fair" : score <= 4 ? "Good" : "Strong";
  return { score, label, percent: Math.round((score / 6) * 100) };
}

const STRENGTH_COLOR: Record<StrengthLabel, string> = {
  Weak: "var(--danger)",
  Fair: "var(--warning)",
  Good: "var(--info)",
  Strong: "var(--ok)",
};

/** Design-preview-only placeholder codes, clearly labelled as such.
 *  Never used outside preview; never shown in the default build. */
function previewRecoveryCodes(): string[] {
  const groups = () => {
    const chars = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let out = "";
    for (let i = 0; i < 4; i += 1) {
      out += chars[Math.floor(Math.random() * chars.length)];
    }
    return out;
  };
  return Array.from({ length: 8 }, () => `${groups()}-${groups()}-${groups()}`);
}

export function FirstAdminPage({ onDone }: { onDone: () => void }) {
  const [enableMfa, setEnableMfa] = useState(true);
  const [formError, setFormError] = useState("");
  // Recovery codes, shown once after a successful setup.
  const [recoveryCodes, setRecoveryCodes] = useState<string[] | null>(null);
  // TOTP provisioning info, returned only when MFA was enabled.
  const [totp, setTotp] = useState<{ totpUri: string; totpSecret: string } | null>(null);
  const [savedCodes, setSavedCodes] = useState(false);
  const [confirmComplete, setConfirmComplete] = useState(false);

  // The confirm validator reads the current password through this
  // ref so the two fields can be compared without a stale closure.
  const passwordRef = useRef("");

  const form = useForm({
    initialValues: { username: "", password: "", confirm: "" },
    fields: {
      username: { label: "Username", id: "first-admin-username" },
      password: { label: "Password", id: "first-admin-password" },
      confirm: { label: "Confirm password", id: "first-admin-confirm" },
    },
    validators: {
      username: combineValidators(
        required("Username is required."),
        minLength(3, "Enter at least 3 characters."),
      ),
      password: combineValidators(
        required("Password is required."),
        minLength(12, "Choose a stronger password (at least 12 characters)."),
        (value: string) =>
          scorePassword(value).score < 2
            ? "Choose a stronger password (at least 12 characters)."
            : undefined,
      ),
      confirm: combineValidators(
        required("Confirm your password."),
        (value: string) =>
          value !== passwordRef.current ? "Passwords do not match." : undefined,
      ),
    },
    onSubmit: async (values) => {
      setFormError("");

      if (isDesignPreview) {
        // Design preview ONLY: simulate setup locally and show recovery
        // codes once. No administrator is actually created.
        await new Promise((resolve) => window.setTimeout(resolve, 400));
        setRecoveryCodes(previewRecoveryCodes());
        if (enableMfa) {
          setTotp({
            totpUri: "otpauth://totp/Molecule:design-preview?secret=PREVIEW&issuer=Molecule",
            totpSecret: "PREVIEW",
          });
        }
        return;
      }

      let res;
      try {
        res = await getApi().setupFirstAdmin({
          username: values.username.trim(),
          password: values.password,
          enableMfa,
        });
      } catch {
        setFormError(mapAuthError("AUTH_SERVICE_UNAVAILABLE").message);
        return;
      }
      if (res.ok) {
        // Real backend: codes are returned once, at creation, never again.
        setRecoveryCodes(res.data.recoveryCodes);
        // With MFA enabled the engine also returns the TOTP secret and
        // provisioning URI once — show them alongside the codes.
        if (res.data.totpUri && res.data.totpSecret) {
          setTotp({ totpUri: res.data.totpUri, totpSecret: res.data.totpSecret });
        }
        return;
      }
      setFormError(mapAuthError(res.error.code).message);
    },
  });

  const strength = scorePassword(form.values.password);

  useEffect(() => {
    passwordRef.current = form.values.password;
  }, [form.values.password]);

  const unsaved = useUnsavedChanges(form.dirty && !recoveryCodes);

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
        <p className="login-tagline">Set up the first administrator.</p>
        <p className="login-tagline-sub">
          This instance has no administrator yet. Create one now — after
          this, new accounts can only be created by an administrator. There
          is no public self-registration and no default administrator.
        </p>
        <p className="login-security-note">
          Runs locally on this machine. No cloud account required.
        </p>
      </div>

      <div className="login-right">
        <div className="login-card">
          <h1 className="login-title">First administrator setup</h1>
          <p className="login-lede">
            Create the administrator account for this instance. Choose a
            strong password and keep the recovery codes somewhere safe.
          </p>

          {isDesignPreview ? (
            <p className="form-note">
              Design preview — no administrator/session is actually created.
            </p>
          ) : null}

          {recoveryCodes ? (
            <div>
              <p className="form-note" role="status">
                {isDesignPreview
                  ? "Design preview — these are example codes, not real recovery codes. "
                  : ""}
                Your recovery codes are shown once, now only. Save them
                somewhere safe — they are the only way back in if you lose
                access to multi-factor authentication, and they can never be
                shown again.
              </p>
              <div className="recovery-codes" aria-label="Recovery codes">
                {recoveryCodes.map((c) => (
                  <div key={c}>{c}</div>
                ))}
              </div>
              {totp ? (
                <>
                  <p className="form-note" style={{ marginTop: 16 }}>
                    Multi-factor authentication is enabled for this account.
                    Add it to your authenticator app now — the secret below
                    is shown once only.
                  </p>
                  <p>
                    <span className="mono" style={{ wordBreak: "break-all" }}>{totp.totpUri}</span>
                  </p>
                  <p className="form-note">
                    TOTP secret: <span className="mono">{totp.totpSecret}</span>
                  </p>
                </>
              ) : null}
              <label className="checkbox-row" style={{ marginTop: 16 }}>
                <input
                  type="checkbox"
                  checked={savedCodes}
                  onChange={(e) => setSavedCodes(e.target.checked)}
                />
                <span>I have saved the recovery codes</span>
              </label>
              <div className="login-actions">
                <Button
                  variant="primary"
                  type="button"
                  disabled={!savedCodes}
                  onClick={() => setConfirmComplete(true)}
                >
                  Complete setup
                </Button>
              </div>
              {!savedCodes ? (
                <p className="form-note">
                  Confirm you have saved the recovery codes before
                  completing setup.
                </p>
              ) : null}
              <ConfirmDialog
                open={confirmComplete}
                title="Complete first-admin setup?"
                description="Once setup is complete, this screen will not appear again and the recovery codes above will never be shown again. Make sure you have saved them somewhere safe."
                confirmLabel="Complete setup"
                onConfirm={() => {
                  setConfirmComplete(false);
                  onDone();
                }}
                onCancel={() => setConfirmComplete(false)}
              />
            </div>
          ) : (
            <form onSubmit={form.handleSubmit} noValidate>
              {formError ? (
                <p className="form-error" role="alert">
                  {formError}
                </p>
              ) : null}
              <ValidationSummary errors={form.errorList} />
              <TextField
                label="Username"
                type="text"
                autoComplete="username"
                hint="3 or more characters. This will be the instance administrator."
                disabled={form.isSubmitting}
                required
                {...form.fieldProps("username")}
              />
              <div className="form-grid">
                <TextField
                  label="Password"
                  type="password"
                  autoComplete="new-password"
                  allowShowHide
                  hint="At least 12 characters; 12 or more with mixed case, numbers, and symbols is stronger."
                  disabled={form.isSubmitting}
                  required
                  {...form.fieldProps("password")}
                />
                <TextField
                  label="Confirm password"
                  type="password"
                  autoComplete="new-password"
                  allowShowHide
                  disabled={form.isSubmitting}
                  required
                  {...form.fieldProps("confirm")}
                />
              </div>
              {form.values.password ? (
                <div style={{ marginBottom: 16 }}>
                  <div
                    className="password-strength"
                    role="img"
                    aria-label={`Password strength: ${strength.label}`}
                  >
                    <div
                      className="password-strength-bar"
                      style={{
                        width: `${strength.percent}%`,
                        background: STRENGTH_COLOR[strength.label],
                      }}
                    />
                  </div>
                  <p className="form-note">
                    Password strength: <strong>{strength.label}</strong>.
                    Use at least 12 characters with upper and lower case,
                    numbers, and symbols.
                  </p>
                </div>
              ) : null}
              <label className="checkbox-row">
                <input
                  type="checkbox"
                  checked={enableMfa}
                  disabled={form.isSubmitting}
                  onChange={(e) => setEnableMfa(e.target.checked)}
                />
                <span>
                  Enable multi-factor authentication for this account
                  (recommended)
                </span>
              </label>
              <div className="login-actions">
                <Button
                  variant="primary"
                  type="submit"
                  loading={form.isSubmitting}
                >
                  {form.isSubmitting
                    ? "Creating administrator…"
                    : "Create administrator"}
                </Button>
                <Button
                  variant="ghost"
                  type="button"
                  disabled={form.isSubmitting}
                  onClick={() =>
                    unsaved.requestLeave(() => navigate("/login"))
                  }
                >
                  Back to sign in
                </Button>
              </div>
              <p className="form-note" style={{ marginTop: 16 }}>
                This screen appears only while no administrator exists. Once
                the first administrator is created, accounts are managed
                from inside the console — there is no public registration.
              </p>
            </form>
          )}
        </div>
      </div>
      <ConfirmDialog
        open={unsaved.hasPendingNavigation}
        title="Discard setup?"
        description="You have unsaved changes. Leaving will discard the administrator details you entered."
        confirmLabel="Discard changes"
        onConfirm={unsaved.confirmLeave}
        onCancel={unsaved.cancelLeave}
      />
    </div>
  );
}
