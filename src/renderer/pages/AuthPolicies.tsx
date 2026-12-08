import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  Tabs,
  TextField,
  ValidationSummary,
} from "../components/primitives";
import { ConfirmDialog, ErrorState, LoadingState } from "../components/feedback";
import { getApi, hasPermission, isDesignPreview, PREVIEW_AUTH_POLICY } from "../lib/api";
import { IdentityWorkspace } from "./IdentityWorkspace";
import { useToast } from "../lib/toast";
import type { AuthPolicy } from "../../shared/ipc";
import {
  combineValidators,
  matchesPattern,
  required,
  useForm,
  useNavGuard,
  useUnsavedChanges,
  type UseFormResult,
} from "../lib/forms";

const TABS = [
  { id: "password", label: "Password" },
  { id: "account", label: "Account protection" },
  { id: "mfa", label: "MFA" },
  { id: "session", label: "Session policy" },
] as const;

type TabId = (typeof TABS)[number]["id"];

const wholeNumber = (label: string) =>
  combineValidators(
    required(`${label} is required.`),
    matchesPattern(/^\d+$/, "Enter a whole number."),
  );

interface FieldConfig {
  key: string;
  label: string;
  hint: string;
  kind: "text" | "select";
  options?: { value: string; label: string }[];
  placeholder?: string;
}

const TAB_FIELDS: Record<TabId, FieldConfig[]> = {
  password: [
    { key: "minLength", label: "Minimum password length", hint: "Shortest password the engine accepts, in characters.", kind: "text", placeholder: "12" },
    { key: "complexity", label: "Password complexity", hint: "Character classes a new password must contain.", kind: "select", options: [
      { value: "lower-upper-digit", label: "Lowercase, uppercase, and digits" },
      { value: "lower-upper-digit-symbol", label: "Lowercase, uppercase, digits, and symbols" },
      { value: "length-only", label: "Length only" },
    ] },
    { key: "historyCount", label: "Password history", hint: "Number of previous passwords that cannot be reused.", kind: "text", placeholder: "5" },
    { key: "maxAgeDays", label: "Maximum password age (days)", hint: "Forced rotation interval. Leave blank for no expiry.", kind: "text", placeholder: "90" },
    { key: "changeOnFirstLogin", label: "Password change on first login", hint: "Required for accounts created by an administrator.", kind: "select", options: [
      { value: "required", label: "Required" },
      { value: "not-required", label: "Not required" },
    ] },
  ],
  account: [
    { key: "lockoutThreshold", label: "Failed-attempt lockout threshold", hint: "Consecutive failed logins before the account locks.", kind: "text", placeholder: "5" },
    { key: "lockoutDurationMinutes", label: "Lockout duration (minutes)", hint: "How long a locked account stays locked.", kind: "text", placeholder: "15" },
    { key: "inactivityDisableDays", label: "Disable after inactivity (days)", hint: "Automatic disable after this long without a login. Leave blank to disable.", kind: "text", placeholder: "90" },
    { key: "lockoutRiskDetection", label: "Lockout-risk detection", hint: "Warns before a change that could lock every administrator out.", kind: "select", options: [
      { value: "warn", label: "Warn before applying" },
      { value: "block", label: "Block the change" },
      { value: "off", label: "Off" },
    ] },
    { key: "emergencyAccess", label: "Local emergency access", hint: "Break-glass local account, preserved during lockouts.", kind: "select", options: [
      { value: "preserved", label: "Preserved" },
      { value: "disabled", label: "Disabled" },
    ] },
    { key: "reachabilityCheck", label: "Reachability check before apply", hint: "Verify the engine can still be reached before a lockout-risk change is applied.", kind: "select", options: [
      { value: "required", label: "Required" },
      { value: "not-required", label: "Not required" },
    ] },
  ],
  mfa: [
    { key: "method", label: "MFA method", hint: "TOTP is the method implemented by the engine.", kind: "select", options: [
      { value: "totp", label: "TOTP authenticator app" },
      { value: "totp-recovery", label: "TOTP + recovery codes" },
    ] },
    { key: "requiredAdmin", label: "MFA required for Administrators", hint: "Administrators must use MFA.", kind: "select", options: [
      { value: "required", label: "Required" },
      { value: "not-required", label: "Not required" },
    ] },
    { key: "requiredApprover", label: "MFA required for Approvers", hint: "Approvers require stronger authentication per policy.", kind: "select", options: [
      { value: "required", label: "Required" },
      { value: "not-required", label: "Not required" },
    ] },
    { key: "gracePeriodDays", label: "MFA grace period (days)", hint: "Time allowed to enrol MFA after an account is created.", kind: "text", placeholder: "7" },
    { key: "recoveryCodeCount", label: "Recovery codes issued", hint: "Issued once at setup; stored by the user, never by the UI.", kind: "text", placeholder: "8" },
  ],
  session: [
    { key: "lifetimeMinutes", label: "Session lifetime (minutes)", hint: "Maximum age of an authenticated session.", kind: "text", placeholder: "480" },
    { key: "idleTimeoutMinutes", label: "Idle timeout (minutes)", hint: "Session expiry after inactivity.", kind: "text", placeholder: "30" },
    { key: "concurrentLimit", label: "Concurrent session limit", hint: "Maximum simultaneous sessions per user.", kind: "text", placeholder: "3" },
    { key: "revokeOnRoleChange", label: "Session revocation on role change", hint: "Existing sessions end when a user's roles change.", kind: "select", options: [
      { value: "revoke", label: "Revoke sessions" },
      { value: "keep", label: "Keep sessions" },
    ] },
    { key: "revokeOnPasswordChange", label: "Session revocation on password change", hint: "Existing sessions end when the password changes.", kind: "select", options: [
      { value: "revoke", label: "Revoke sessions" },
      { value: "keep", label: "Keep sessions" },
    ] },
  ],
};

const TAB_INITIAL: Record<TabId, Record<string, string>> = {
  password: { minLength: "12", complexity: "lower-upper-digit-symbol", historyCount: "5", maxAgeDays: "90", changeOnFirstLogin: "required" },
  account: { lockoutThreshold: "5", lockoutDurationMinutes: "15", inactivityDisableDays: "90", lockoutRiskDetection: "warn", emergencyAccess: "preserved", reachabilityCheck: "required" },
  mfa: { method: "totp-recovery", requiredAdmin: "required", requiredApprover: "required", gracePeriodDays: "7", recoveryCodeCount: "10" },
  session: { lifetimeMinutes: "480", idleTimeoutMinutes: "30", concurrentLimit: "3", revokeOnRoleChange: "revoke", revokeOnPasswordChange: "revoke" },
};

const TAB_VALIDATORS: Record<TabId, Record<string, ReturnType<typeof wholeNumber>>> = {
  password: {
    minLength: wholeNumber("Minimum password length"),
    historyCount: wholeNumber("Password history"),
    maxAgeDays: wholeNumber("Maximum password age"),
  },
  account: {
    lockoutThreshold: wholeNumber("Failed-attempt lockout threshold"),
    lockoutDurationMinutes: wholeNumber("Lockout duration"),
    inactivityDisableDays: wholeNumber("Disable after inactivity"),
  },
  mfa: {
    gracePeriodDays: wholeNumber("MFA grace period"),
    recoveryCodeCount: wholeNumber("Recovery codes issued"),
  },
  session: {
    lifetimeMinutes: wholeNumber("Session lifetime"),
    idleTimeoutMinutes: wholeNumber("Idle timeout"),
    concurrentLimit: wholeNumber("Concurrent session limit"),
  },
};

function usePolicyTabForm(
  tab: TabId,
  onSubmit: (values: Record<string, string>) => void,
) {
  return useForm({
    initialValues: TAB_INITIAL[tab],
    fields: Object.fromEntries(
      TAB_FIELDS[tab].map((f) => [f.key, { label: f.label, id: `auth-policy-${tab}-${f.key}` }]),
    ),
    validators: TAB_VALIDATORS[tab],
    onSubmit,
  });
}

/**
 * Fields the engine enforces, seeded from the loaded policy.
 */

function policyToForms(policy: AuthPolicy): Record<TabId, Record<string, string>> {
  return {
    password: { minLength: String(policy.minPasswordLength) },
    account: {
      lockoutThreshold: String(policy.lockoutThreshold),
      lockoutDurationMinutes: String(policy.lockoutMinutes),
    },
    mfa: {
      requiredAdmin: policy.mfaRequiredRoles.includes("Admin") ? "required" : "not-required",
      requiredApprover: policy.mfaRequiredRoles.includes("Approver") ? "required" : "not-required",
      recoveryCodeCount: String(policy.recoveryCodesCount),
    },
    session: {
      lifetimeMinutes: String(policy.sessionAbsoluteHours * 60),
      idleTimeoutMinutes: String(policy.sessionIdleMinutes),
    },
  };
}

function formsToPolicy(
  password: Record<string, string>,
  account: Record<string, string>,
  mfa: Record<string, string>,
  session: Record<string, string>,
): AuthPolicy {
  const mfaRequiredRoles: string[] = [];
  if (mfa.requiredAdmin === "required") mfaRequiredRoles.push("Admin");
  if (mfa.requiredApprover === "required") mfaRequiredRoles.push("Approver");
  return {
    minPasswordLength: Number(password.minLength) || 12,
    lockoutThreshold: Number(account.lockoutThreshold) || 5,
    lockoutMinutes: Number(account.lockoutDurationMinutes) || 15,
    sessionIdleMinutes: Number(session.idleTimeoutMinutes) || 30,
    sessionAbsoluteHours: Math.max(1, Math.round((Number(session.lifetimeMinutes) || 480) / 60)),
    mfaRequiredRoles,
    recoveryCodesCount: Number(mfa.recoveryCodeCount) || 10,
  };
}

export function AuthPoliciesPage() {
  const { notify } = useToast();
  const [active, setActive] = useState<TabId>("password");
  const [pendingTab, setPendingTab] = useState<TabId | null>(null);
  const [policy, setPolicy] = useState<AuthPolicy | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  /** Backend-driven permission: the engine enforces `policy:admin`. */
  const canManage = isDesignPreview || hasPermission("policy:admin");

  const load = useCallback(async () => {
    if (isDesignPreview) {
      setPolicy(PREVIEW_AUTH_POLICY);
      setLoading(false);
      return;
    }
    setLoading(true);
    setError(null);
    const res = await getApi().getAuthPolicy();
    if (!res.ok) {
      setError(res.error.message);
      setPolicy(null);
    } else {
      setPolicy(res.data);
    }
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const savePolicy = async () => {
    const next = formsToPolicy(
      passwordForm.values,
      accountForm.values,
      mfaForm.values,
      sessionForm.values,
    );
    const res = await getApi().setAuthPolicy(next);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    setPolicy(res.data);
    notify("success", "Authentication policy saved.");
  };

  const passwordForm = usePolicyTabForm("password", () => void savePolicy());
  const accountForm = usePolicyTabForm("account", () => void savePolicy());
  const mfaForm = usePolicyTabForm("mfa", () => void savePolicy());
  const sessionForm = usePolicyTabForm("session", () => void savePolicy());

  // Seed the engine-supported fields from the loaded policy. Fields
  // the engine does not have keep their proposed defaults. A-D3:
  // re-baseline each tab to the seeded values, so a fresh load is
  // clean (Reset disabled, no spurious discard on tab switch) and
  // Reset/discarding restores engine values, not proposed defaults.
  useEffect(() => {
    if (!policy) return;
    const seeded = policyToForms(policy);
    const forms = { password: passwordForm, account: accountForm, mfa: mfaForm, session: sessionForm };
    (Object.keys(seeded) as TabId[]).forEach((tab) => {
      forms[tab].resetBaseline({ ...TAB_INITIAL[tab], ...seeded[tab] });
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [policy]);

  const forms: Record<TabId, UseFormResult<Record<string, string>>> = {
    password: passwordForm,
    account: accountForm,
    mfa: mfaForm,
    session: sessionForm,
  };
  const form = forms[active];

  const anyDirty = Object.values(forms).some((f) => f.dirty);
  // A-D2: sidebar navigation away from a dirty tab prompts first.
  useNavGuard(anyDirty);
  const unsaved = useUnsavedChanges(anyDirty);

  const requestTab = (next: TabId) => {
    if (next === active) return;
    if (form.dirty) {
      setPendingTab(next);
      return;
    }
    setActive(next);
  };

  const renderField = (field: FieldConfig) => {
    if (field.kind === "select") {
      return (
        <Select
          key={field.key}
          label={field.label}
          hint={field.hint}
          options={field.options ?? []}
          disabled={form.isSubmitting}
          {...form.fieldProps(field.key)}
        />
      );
    }
    return (
      <TextField
        key={field.key}
        label={field.label}
        inputMode="numeric"
        hint={field.hint}
        placeholder={field.placeholder}
        disabled={form.isSubmitting}
        {...form.fieldProps(field.key)}
      />
    );
  };

  return (
    <IdentityWorkspace active="policies">
      <PageHeader drawingNo="MOL-AU-001"
        title="Authentication policies"
        description="Password, account protection, MFA, and session policies."
      />
      <p className="form-note" style={{ marginTop: 0, marginBottom: 16 }}>
        These policies are enforced by the Rust engine — the form only
        proposes values; nothing here is enforced by the frontend. The
        engine enforces minimum password length, lockout threshold and
        duration, MFA-required roles, recovery-code count, and session
        lifetime/idle timeout. The other fields on these tabs (complexity,
        history, inactivity disable, grace period, concurrent limit,
        revocation toggles) are proposals the engine does not enforce yet
        and are not sent when saving.
      </p>
      {loading ? (
        <LoadingState label="Loading authentication policy…" />
      ) : error ? (
        <ErrorState
          title="Could not load the authentication policy"
          description="The policy could not be loaded from the AAA engine."
          onRetry={() => void load()}
        />
      ) : (
      <>
      <Tabs tabs={[...TABS]} active={active} onChange={(id) => requestTab(id as TabId)} />
      <Card title={TABS.find((t) => t.id === active)?.label}>
        <p className="form-note" style={{ marginTop: 0 }}>
          Current state:{" "}
          <Badge tone={policy ? "ok" : "muted"}>
            {isDesignPreview
              ? "Design preview — proposed defaults"
              : policy
                ? "Active policy from the engine"
                : "Not configured"}
          </Badge>
          {" "}— only the engine-enforced fields above are loaded from the engine; the rest are proposed defaults.
        </p>
        <form onSubmit={form.handleSubmit} noValidate>
          <ValidationSummary errors={form.errorList} />
          {TAB_FIELDS[active].map(renderField)}
          <div className="login-actions">
            <Button
              variant="primary"
              type="submit"
              loading={form.isSubmitting}
              disabled={!canManage}
              title={canManage ? undefined : "Requires the policy:admin permission."}
            >
              Save {TABS.find((t) => t.id === active)?.label.toLowerCase()} policy
            </Button>
            <Button
              variant="ghost"
              type="button"
              disabled={!form.dirty || form.isSubmitting}
              onClick={() => unsaved.requestLeave(() => form.resetForm())}
            >
              Reset changes
            </Button>
          </div>
        </form>
      </Card>
      </>
      )}

      <ConfirmDialog
        open={pendingTab !== null}
        title="Discard policy changes?"
        description="You have unsaved changes on this tab. Switching tabs will discard them."
        confirmLabel="Discard changes"
        onConfirm={() => {
          if (pendingTab) {
            form.resetForm();
            setActive(pendingTab);
            setPendingTab(null);
          }
        }}
        onCancel={() => setPendingTab(null)}
      />
      <ConfirmDialog
        open={unsaved.hasPendingNavigation}
        title="Discard policy changes?"
        description="You have unsaved changes. Resetting will discard them."
        confirmLabel="Discard changes"
        onConfirm={unsaved.confirmLeave}
        onCancel={unsaved.cancelLeave}
      />
    </IdentityWorkspace>
  );
}
