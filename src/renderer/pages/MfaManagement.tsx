import { useCallback, useEffect, useState } from "react";
import { Badge, Button, Card, PageHeader, TextField, ValidationSummary } from "../components/primitives";
import { Dialog, ErrorState, LoadingState } from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, getCurrentSession, isDesignPreview } from "../lib/api";
import { IdentitySecondary, IdentityWorkspace } from "./IdentityWorkspace";
import { useToast } from "../lib/toast";
import { combineValidators, minLength, required, useForm } from "../lib/forms";
import type { ApiError, UserSummary } from "../../shared/ipc";

/**
 * MFA management (spec §24 states): per-user MFA enrollment status and
 * enrollment/reset actions.
 *
 * Data comes only from the bridge: listUsers supplies the user list and
 * whether MFA is enabled. The bridge reports no method detail or last-
 * used timestamp, so those are shown as "Not recorded", never invented.
 *
 * The engine has no method to enroll or reset MFA for *another* user in
 * Phase C — only self-service setup (`auth.setupMfa`,
 * `auth.verifyMfaSetup`, `auth.regenerateRecoveryCodes`) and password
 * change for the signed-in user. This page therefore offers self-service
 * enrollment below, and the per-user Enroll/Reset actions from Phase B
 * are removed rather than faked. TOTP secrets and recovery codes are
 * shown once, at setup, and never displayed again.
 */

interface MfaRow {
  username: string;
  displayName: string;
  method: string;
  enrolled: boolean;
  lastUsedAt: string | null;
}

const ROLE_REQUIREMENTS = [
  { role: "Admin", requirement: "MFA required", tone: "info" as const },
  { role: "Approver", requirement: "Stronger authentication required", tone: "info" as const },
  { role: "Network Engineer-Operator", requirement: "MFA required by policy", tone: "muted" as const },
  { role: "Read-Only", requirement: "MFA optional", tone: "muted" as const },
];

/**
 * Design-preview-only MFA rows, for demonstrating table search, sort,
 * filters and column visibility. Synthetic data, used ONLY when
 * VITE_DESIGN_PREVIEW=1. No secrets or recovery codes appear here.
 */
const PREVIEW_ROWS: MfaRow[] = [
  { username: "preview-admin", displayName: "Preview Admin", method: "TOTP", enrolled: true, lastUsedAt: "2026-12-01T00:41:00.000Z" },
  { username: "preview-netops", displayName: "Preview NetOps", method: "TOTP", enrolled: true, lastUsedAt: "2026-12-01T00:38:12.000Z" },
  { username: "preview-approver", displayName: "Preview Approver", method: "TOTP", enrolled: true, lastUsedAt: "2026-11-30T18:22:40.000Z" },
  { username: "preview-readonly", displayName: "Preview Reader", method: "Not enrolled", enrolled: false, lastUsedAt: null },
  { username: "preview-auditor", displayName: "Preview Auditor", method: "Recovery codes", enrolled: true, lastUsedAt: "2026-11-28T09:14:55.000Z" },
  { username: "preview-lab", displayName: "Preview Lab User", method: "Not enrolled", enrolled: false, lastUsedAt: null },
];

const MFA_COLUMNS: Column<MfaRow>[] = [
  { key: "username", header: "User", render: (row) => <span className="mono">{row.username}</span>, sortable: true, sortValue: (row) => row.username },
  { key: "displayName", header: "Display name", render: (row) => row.displayName, sortable: true, sortValue: (row) => row.displayName },
  { key: "method", header: "Method", render: (row) => row.method },
  {
    key: "enrolled",
    header: "Enrolled",
    render: (row) => (
      <Badge tone={row.enrolled ? "ok" : "muted"}>
        {row.enrolled ? "Enrolled" : "Not enrolled"}
      </Badge>
    ),
  },
  {
    key: "lastUsed",
    header: "Last used",
    hideable: true,
    render: (row) => (row.lastUsedAt ? new Date(row.lastUsedAt).toLocaleString() : "Not recorded"),
    sortable: true,
    sortValue: (row) => row.lastUsedAt ?? "",
  },
];

function toMfaRow(user: UserSummary): MfaRow {
  return {
    username: user.username,
    displayName: user.displayName,
    // The bridge reports only whether MFA is enabled; the method is
    // TOTP, the single method implemented in Phase A.
    method: user.mfaEnabled ? "TOTP" : "Not enrolled",
    enrolled: user.mfaEnabled,
    // No last-used timestamp is reported by the bridge.
    lastUsedAt: null,
  };
}

export function MfaManagementPage() {
  const { notify } = useToast();
  const [rows, setRows] = useState<MfaRow[]>([]);
  const [backendAvailable, setBackendAvailable] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [setupOpen, setSetupOpen] = useState(false);
  const [setupResult, setSetupResult] = useState<{ totpUri: string; totpSecret: string } | null>(null);
  const [verifiedCodes, setVerifiedCodes] = useState<string[] | null>(null);
  const [setupDone, setSetupDone] = useState(false);
  const [passwordOpen, setPasswordOpen] = useState(false);
  const [regenOpen, setRegenOpen] = useState(false);
  const [regenCodes, setRegenCodes] = useState<string[] | null>(null);
  const ownUsername = getCurrentSession()?.username ?? "";

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, usersRes] = await Promise.all([
      api.getStatus(),
      api.listUsers(),
    ]);
    if (!statusRes.ok) {
      setError(statusRes.error);
      setLoading(false);
      return;
    }
    if (!usersRes.ok) {
      setError(usersRes.error);
      setLoading(false);
      return;
    }
    setBackendAvailable(statusRes.data.backendAvailable);
    setRows(usersRes.data.map(toMfaRow));
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const displayRows = isDesignPreview ? PREVIEW_ROWS : rows;
  const columns = MFA_COLUMNS;

  const verifyForm = useForm({
    initialValues: { code: "" },
    fields: { code: { label: "Verification code", id: "mfa-setup-code" } },
    validators: {
      code: combineValidators(
        required("Enter the 6-digit code from your authenticator app."),
        (value: string) => (/^\d{6}$/.test(value) ? undefined : "Enter the 6-digit code from your authenticator app."),
      ),
    },
    onSubmit: async (values) => {
      const res = await getApi().verifyMfaSetup({ code: values.code.trim() });
      if (!res.ok) {
        notify("error", res.error.message);
        return;
      }
      // Recovery codes arrive with verification, not with setup.
      setVerifiedCodes(
        res.data.recoveryCodes.length > 0
          ? res.data.recoveryCodes
          : isDesignPreview
            ? ["PREVIEW-CODE-1", "PREVIEW-CODE-2"]
            : [],
      );
      setSetupDone(true);
      notify("success", "MFA enrollment verified for your account.");
      await load();
    },
  });

  const passwordForm = useForm({
    initialValues: { currentPassword: "", newPassword: "", confirmPassword: "" },
    fields: {
      currentPassword: { label: "Current password", id: "pwd-current" },
      newPassword: { label: "New password", id: "pwd-new" },
      confirmPassword: { label: "Confirm new password", id: "pwd-confirm" },
    },
    validators: {
      currentPassword: required("Enter your current password."),
      newPassword: combineValidators(
        required("Enter a new password."),
        minLength(12, "New password must be at least 12 characters."),
      ),
      confirmPassword: required("Confirm the new password."),
    },
    onSubmit: async (values) => {
      if (values.newPassword !== values.confirmPassword) {
        notify("error", "Passwords do not match.");
        return;
      }
      const res = await getApi().changePassword({
        currentPassword: values.currentPassword,
        newPassword: values.newPassword,
      });
      if (!res.ok) {
        notify("error", res.error.message);
        return;
      }
      // A password change revokes the user's OTHER sessions; this
      // session stays valid, so no sign-in is needed.
      notify("success", "Password changed. Your other sessions were revoked; this session stays signed in.");
      setPasswordOpen(false);
    },
  });

  const regenForm = useForm({
    initialValues: { password: "" },
    fields: { password: { label: "Current password", id: "mfa-regen-password" } },
    validators: {
      password: required("Enter your current password to issue new recovery codes."),
    },
    onSubmit: async (values) => {
      if (isDesignPreview) {
        setRegenCodes(["PREVIEW-CODE-1", "PREVIEW-CODE-2"]);
        return;
      }
      const res = await getApi().regenerateRecoveryCodes(values.password);
      if (!res.ok) {
        notify("error", res.error.message);
        return;
      }
      setRegenCodes(res.data.recoveryCodes);
      notify("success", "New recovery codes issued. The old ones no longer work — save these now.");
    },
  });

  const startSetup = async () => {
    if (isDesignPreview) {
      setSetupResult({
        totpUri: "otpauth://totp/Molecule:design-preview?secret=PREVIEW&issuer=Molecule",
        totpSecret: "PREVIEW",
      });
      setVerifiedCodes(null);
      setSetupDone(false);
      setSetupOpen(true);
      return;
    }
    const res = await getApi().setupMfa();
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    setSetupResult(res.data);
    setVerifiedCodes(null);
    setSetupDone(false);
    setSetupOpen(true);
  };

  return (
    <IdentityWorkspace active="mfa">
      <PageHeader drawingNo="MOL-MM-001"
        title="MFA management"
        description="Multi-factor authentication enrollments and policy."
        actions={<Button onClick={() => void load()}>Refresh</Button>}
      />
      {isDesignPreview ? (
        <div className="preview-banner" role="note">
          Design preview data — not real operational data
        </div>
      ) : null}
      <div className="card-grid" style={{ marginBottom: 20 }}>
        <Card title="My MFA enrollment">
          <p style={{ marginTop: 0, lineHeight: 1.6 }}>
            Signed in as <span className="mono">{ownUsername || "—"}</span>.
            Set up TOTP for your own account, verify it, regenerate your
            recovery codes, or change your password. The TOTP secret and
            recovery codes are shown once and never again.
          </p>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <Button
              variant="primary"
              disabled={isDesignPreview}
              title={isDesignPreview ? "Design preview — no backend" : undefined}
              onClick={() => void startSetup()}
            >
              Set up MFA for my account
            </Button>
            <Button
              disabled={isDesignPreview}
              title={isDesignPreview ? "Design preview — no backend" : undefined}
              onClick={() => {
                setRegenCodes(null);
                setRegenOpen(true);
              }}
            >
              Regenerate my recovery codes
            </Button>
            <Button
              disabled={isDesignPreview}
              title={isDesignPreview ? "Design preview — no backend" : undefined}
              onClick={() => setPasswordOpen(true)}
            >
              Change my password
            </Button>
          </div>
          <p className="form-note">
            Enrolling or resetting MFA for another user is not available in
            this phase — the engine has no method for it.
          </p>
        </Card>
      </div>
      <IdentitySecondary title="MFA policy, methods and requirement by role">
      <div className="card-grid" style={{ marginBottom: 20 }}>
        <Card title="MFA policy">
          <dl className="kv-list">
            <dt>Method</dt>
            <dd>TOTP (Phase A method)</dd>
            <dt>Administrators</dt>
            <dd><Badge tone="info">MFA required</Badge></dd>
            <dt>Approvers</dt>
            <dd><Badge tone="info">Stronger auth required</Badge></dd>
            <dt>Recovery codes</dt>
            <dd>Issued once at setup; never stored in the UI</dd>
          </dl>
        </Card>
        <Card title="Methods">
          <dl className="kv-list">
            <dt>TOTP</dt>
            <dd>Time-based one-time passwords from an authenticator app. The Phase A method.</dd>
            <dt>Recovery codes</dt>
            <dd>Single-use codes issued once at enrollment, for use when the authenticator is unavailable.</dd>
            <dt>Other methods</dt>
            <dd><Badge tone="muted">Not configured</Badge> — no other MFA method is implemented in Phase A.</dd>
          </dl>
          <p className="form-note">
            Enrollments are recorded by the Rust AAA engine. TOTP secrets
            are never displayed after enrollment.
          </p>
        </Card>
        <Card title="MFA requirement by role">
          <dl className="kv-list">
            {ROLE_REQUIREMENTS.map((r) => (
              <div key={r.role} style={{ display: "contents" }}>
                <dt>{r.role}</dt>
                <dd><Badge tone={r.tone}>{r.requirement}</Badge></dd>
              </div>
            ))}
          </dl>
          <p className="form-note">
            Requirements are policy, not UI preference: the engine enforces them at login, and the UI never
            grants access on its own.
          </p>
        </Card>
      </div>
      </IdentitySecondary>

      {loading ? (
        <LoadingState label="Loading MFA enrollments…" />
      ) : error !== null ? (
        error.code === "PERMISSION_DENIED" ? (
          <ErrorState
            title="You do not have permission to view MFA enrollments"
            description="Your account is not allowed to read MFA enrollment data. Ask an administrator to grant the required permission."
              onRetry={() => void load()}
          />
        ) : (
          <ErrorState
            title="Could not load MFA enrollments"
            description="MFA enrollment data could not be loaded from the local backend."
              onRetry={() => void load()}
          />
        )
      ) : (
        <>
          {!backendAvailable ? (
            <p className="form-note" role="status">
              The Rust AAA engine is unavailable, so no MFA enrollments are
              recorded. Enrollment and reset require the engine — nothing here
              enrolls or resets a user.
            </p>
          ) : null}
          <DataTable<MfaRow>
            columns={columns}
            rows={displayRows}
            rowKey={(row) => row.username}
            searchPlaceholder="Search users"
            searchText={(row) => `${row.username} ${row.displayName} ${row.method}`}
            emptyTitle="No MFA enrollments recorded yet"
            emptyDescription="No user has enrolled an MFA method. Enrollments appear here once the Rust AAA engine records them."
            filters={[
              {
                key: "enrolled",
                label: "Enrollment",
                options: ["Enrolled", "Not enrolled"],
                getValue: (row) => (row.enrolled ? "Enrolled" : "Not enrolled"),
              },
              {
                key: "method",
                label: "Method",
                options: ["TOTP", "Recovery codes", "Not enrolled"],
                getValue: (row) => row.method,
              },
            ]}
            loading={loading}
          />
        </>
      )}

      {setupOpen && setupResult ? (
        <Dialog
          title="Set up MFA for my account"
          onClose={() => {
            setSetupOpen(false);
            setSetupResult(null);
            setVerifiedCodes(null);
            setSetupDone(false);
            verifyForm.resetForm();
          }}
        >
          {setupDone ? (
            <>
              <p className="form-note" role="status">
                MFA is now enrolled for your account. Your recovery codes
                are shown once, now only — keep them somewhere safe, they
                are not shown again.
              </p>
              {verifiedCodes && verifiedCodes.length > 0 ? (
                <ul className="timeline">
                  {verifiedCodes.map((code) => (
                    <li key={code}><span className="mono">{code}</span></li>
                  ))}
                </ul>
              ) : (
                <p className="form-note">
                  No recovery codes were returned. Regenerate them from the
                  &ldquo;My MFA enrollment&rdquo; card if you need them.
                </p>
              )}
            </>
          ) : (
            <>
              <p className="form-note" role="status">
                Add this account to your authenticator app, then enter the
                6-digit code to verify. The secret below is shown once only
                — recovery codes are issued after verification.
              </p>
              <p>
                <span className="mono" style={{ wordBreak: "break-all" }}>{setupResult.totpUri}</span>
              </p>
              <p className="form-note">
                TOTP secret: <span className="mono">{setupResult.totpSecret}</span>
              </p>
              <form onSubmit={verifyForm.handleSubmit} noValidate>
                <ValidationSummary errors={verifyForm.errorList} />
                <TextField
                  label="6-digit code"
                  type="text"
                  inputMode="numeric"
                  maxLength={6}
                  required
                  {...verifyForm.fieldProps("code")}
                  onChange={(e) =>
                    verifyForm.setValue("code", e.target.value.replace(/\D/g, "").slice(0, 6))
                  }
                />
                <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
                  <Button
                    type="button"
                    onClick={() => {
                      setSetupOpen(false);
                      setSetupResult(null);
                      verifyForm.resetForm();
                    }}
                  >
                    Cancel
                  </Button>
                  <Button variant="primary" type="submit" loading={verifyForm.isSubmitting}>
                    Verify and enroll
                  </Button>
                </div>
              </form>
            </>
          )}
        </Dialog>
      ) : null}

      {regenOpen ? (
        <Dialog
          title="Regenerate my recovery codes"
          onClose={() => {
            setRegenOpen(false);
            setRegenCodes(null);
            regenForm.resetForm();
          }}
        >
          <p className="form-note" style={{ marginTop: 0 }}>
            New codes replace the old ones immediately — the old codes stop
            working. The new codes are shown once and never again. Your
            current password is required to issue them.
          </p>
          {regenCodes ? (
            <ul className="timeline">
              {regenCodes.map((code) => (
                <li key={code}><span className="mono">{code}</span></li>
              ))}
            </ul>
          ) : (
            <form onSubmit={regenForm.handleSubmit} noValidate>
              <ValidationSummary errors={regenForm.errorList} />
              <TextField
                label="Current password"
                type="password"
                allowShowHide
                required
                {...regenForm.fieldProps("password")}
              />
              <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
                <Button type="button" onClick={() => setRegenOpen(false)}>Cancel</Button>
                <Button variant="primary" type="submit" loading={regenForm.isSubmitting}>
                  Regenerate codes
                </Button>
              </div>
            </form>
          )}
        </Dialog>
      ) : null}

      {passwordOpen ? (
        <Dialog
          title="Change my password"
          onClose={() => {
            setPasswordOpen(false);
            passwordForm.resetForm();
          }}
        >
          <form onSubmit={passwordForm.handleSubmit} noValidate>
            <ValidationSummary errors={passwordForm.errorList} />
            <TextField label="Current password" type="password" allowShowHide required {...passwordForm.fieldProps("currentPassword")} />
            <TextField label="New password" type="password" allowShowHide required {...passwordForm.fieldProps("newPassword")} />
            <TextField label="Confirm new password" type="password" allowShowHide required {...passwordForm.fieldProps("confirmPassword")} />
            <p className="form-note">
              Changing your password revokes your other sessions — this
              session stays signed in.
            </p>
            <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
              <Button
                type="button"
                onClick={() => {
                  setPasswordOpen(false);
                  passwordForm.resetForm();
                }}
              >
                Cancel
              </Button>
              <Button variant="primary" type="submit" loading={passwordForm.isSubmitting}>
                Change password
              </Button>
            </div>
          </form>
        </Dialog>
      ) : null}
    </IdentityWorkspace>
  );
}
