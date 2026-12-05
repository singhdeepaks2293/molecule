import { Button } from "../components/primitives";
import { LogoMark } from "../components/Logo";
import { navigate } from "../lib/router";

/**
 * Secure account recovery flow (Step 13).
 *
 * Molecule is local-first and has no mail channel, so there is no
 * self-service password reset — and recovery codes are an MFA
 * sign-in method, not a password-reset method. The recovery flow is
 * admin-assisted, and this page says so honestly instead of
 * simulating a reset that does not exist (the Phase C version of
 * this page simulated a request → code → reset flow in design
 * preview; that simulation is removed):
 *
 * 1. A locked-out user asks an administrator to reset the password
 *    (Users → Reset password). The reset is audited, revokes all of
 *    the user's sessions, and sets a temporary password.
 * 2. At next sign-in the user is taken straight to the
 *    change-password screen (`/change-password`) and must choose a
 *    new password before any session is created.
 * 3. If MFA is enabled, the MFA challenge follows the change.
 *
 * The page never confirms whether an account exists: the guidance
 * is the same for every username. Recovery codes remain usable as
 * an MFA method at sign-in (`auth.mfaChallenge` with method
 * "recovery-code").
 */
export function RecoveryPage({ onDone }: { onDone: () => void }) {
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
          Account recovery on this instance is admin-assisted. Your
          administrator can restore access — no reset link is sent,
          because this instance sends no email.
        </p>
        <p className="login-security-note">
          Runs locally on this machine. No cloud account required.
          Recovery never reveals whether an account exists.
        </p>
      </div>

      <div className="login-right">
        <div className="login-card">
          <h1 className="login-title">Account recovery</h1>
          <p className="login-lede">
            If you forgot your password or are locked out, ask an
            administrator to reset it for you.
          </p>
          <ol className="form-note" style={{ paddingLeft: 20 }}>
            <li>
              An administrator opens Users, finds your account, and
              chooses <strong>Reset password</strong>. They give you
              the temporary password out of band.
            </li>
            <li>
              Sign in with the temporary password. You are taken
              straight to the change-password screen and must choose
              a new password before you can continue.
            </li>
            <li>
              Your old password stops working as soon as the new one
              is set, and your other sessions are revoked.
            </li>
          </ol>
          <p className="form-note">
            Recovery codes are for MFA sign-in only: if MFA is
            enabled, a recovery code can be entered on the MFA
            verification screen instead of a time-based code. A
            recovery code cannot reset a password.
          </p>
          <p className="form-note">
            If you are an administrator and have lost access to the
            only admin account, there is no self-service recovery —
            restore the instance from a backup of the data directory.
            (No default admin or backdoor exists, by design.)
          </p>
          <div className="login-actions">
            <Button variant="primary" type="button" onClick={() => navigate("/login")}>
              Back to sign in
            </Button>
            <Button variant="ghost" type="button" onClick={onDone}>
              Done
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
}
