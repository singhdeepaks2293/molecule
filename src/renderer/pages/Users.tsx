import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  PageHeader,
  Select,
  TextField,
  ValidationSummary,
} from "../components/primitives";
import {
  ConfirmDialog,
  Dialog,
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, getCurrentSession, hasPermission, isDesignPreview } from "../lib/api";
import { IdentityWorkspace } from "./IdentityWorkspace";
import { useToast } from "../lib/toast";
import {
  combineValidators,
  matchesPattern,
  minLength,
  required,
  useForm,
  useUnsavedChanges,
} from "../lib/forms";
import type { ApiError, UserSummary } from "../../shared/ipc";

/** Role names as the engine defines them (built-in roles). */
const ROLE_OPTIONS = [
  "Admin",
  "Network Engineer-Operator",
  "Read-Only",
  "Approver",
];
const STATUS_OPTIONS = ["active", "suspended", "disabled"];

const PREVIEW_USERS: UserSummary[] = [
  {
    username: "preview-admin",
    displayName: "Preview Admin",
    roles: ["Admin"],
    status: "active",
    mfaEnabled: true,
    lastLoginAt: "2026-11-30T09:14:00Z",
    createdAt: "2026-11-02T08:00:00Z",
  },
  {
    username: "preview-neteng-1",
    displayName: "Preview Network Engineer 1",
    roles: ["Network Engineer-Operator"],
    status: "active",
    mfaEnabled: true,
    lastLoginAt: "2026-11-30T08:52:00Z",
    createdAt: "2026-11-05T10:30:00Z",
  },
  {
    username: "preview-neteng-2",
    displayName: "Preview Network Engineer 2",
    roles: ["Network Engineer-Operator"],
    status: "active",
    mfaEnabled: false,
    lastLoginAt: "2026-11-29T17:40:00Z",
    createdAt: "2026-11-05T10:35:00Z",
  },
  {
    username: "preview-approver-1",
    displayName: "Preview Approver 1",
    roles: ["Approver"],
    status: "active",
    mfaEnabled: true,
    lastLoginAt: "2026-11-28T11:05:00Z",
    createdAt: "2026-11-10T14:20:00Z",
  },
  {
    username: "preview-readonly-1",
    displayName: "Preview Read-Only 1",
    roles: ["Read-Only"],
    status: "active",
    mfaEnabled: false,
    lastLoginAt: null,
    createdAt: "2026-11-20T09:00:00Z",
  },
  {
    username: "preview-suspended-1",
    displayName: "Preview Suspended 1",
    roles: ["Network Engineer-Operator"],
    status: "suspended",
    mfaEnabled: true,
    lastLoginAt: "2026-11-25T13:22:00Z",
    createdAt: "2026-11-12T16:45:00Z",
  },
];

function formatDate(value: string | null): string {
  if (!value) return "Never";
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
}

type UserFormValues = {
  username: string;
  displayName: string;
  /** Initial password — create only. The engine requires it (min
   *  length from the auth policy, default 12). */
  password: string;
  status: string;
  // NOTE: `mustChangePassword` is NOT a form field (useForm values
  // are strings only) — it is local state in UserForm and appended
  // to the submit payload. See the onSubmit wrapper below.
};

function UserForm({
  initial,
  initialRoles,
  roleOptions,
  editing,
  isSelf,
  onClose,
  onSubmit,
}: {
  initial: UserFormValues;
  initialRoles: string[];
  roleOptions: string[];
  editing: boolean;
  isSelf: boolean;
  onClose: () => void;
  onSubmit: (values: UserFormValues & { mustChangePassword: boolean; roles: string[] }) => void;
}) {
  const [mustChangePassword, setMustChangePassword] = useState(true);
  // Multi-role (P0): a user may hold several roles; the old single
  // select silently dropped every role after the first on save.
  const [roles, setRoles] = useState<string[]>(initialRoles);
  const [rolesError, setRolesError] = useState("");
  const allRoleOptions = [...new Set([...roleOptions, ...initialRoles])];
  const form = useForm<UserFormValues>({
    initialValues: initial,
    fields: {
      username: { label: "Username", id: "user-username" },
      displayName: { label: "Display name", id: "user-display-name" },
      password: { label: "Initial password", id: "user-password" },
      status: { label: "Status", id: "user-status" },
    },
    validators: {
      username: combineValidators(
        required(),
        minLength(3, "Username must be at least 3 characters."),
        matchesPattern(
          /^[a-z0-9._-]+$/,
          "Use lowercase letters, digits, dots, underscores, or hyphens.",
        ),
      ),
      displayName: required(),
      password: editing
        ? undefined
        : combineValidators(
            required("An initial password is required."),
            minLength(12, "Initial password must be at least 12 characters."),
          ),
    },
    onSubmit: (values) => {
      if (roles.length === 0) { setRolesError("Select at least one role."); return; }
      onSubmit({ ...values, mustChangePassword, roles });
    },
  });
  const unsaved = useUnsavedChanges(form.dirty);
  const requestClose = () => unsaved.requestLeave(onClose);

  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <TextField
          label="Username"
          required
          disabled={editing}
          hint={editing ? "Usernames cannot be changed." : "Lowercase letters, digits, dots, underscores, or hyphens."}
          {...form.fieldProps("username")}
        />
        <TextField label="Display name" required {...form.fieldProps("displayName")} />
        {!editing ? (
          <>
            <TextField
              label="Initial password"
              type="password"
              allowShowHide
              hint="At least 12 characters. The user changes it after first sign-in."
              required
              {...form.fieldProps("password")}
            />
            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={mustChangePassword}
                onChange={(e) => setMustChangePassword(e.target.checked)}
              />
              <span>
                Require a password change at next sign-in
                <span className="form-note" style={{ display: "block" }}>
                  On by default: a new account cannot be used until
                  its password has been changed.
                </span>
              </span>
            </label>
          </>
        ) : null}
        <fieldset className="form-field">
          <legend>Roles</legend>
          <p className="form-note" style={{ marginTop: 0 }}>
            A user may hold several roles; permissions are the union.
          </p>
          {allRoleOptions.map((role) => {
            const lockedSelfAdmin = isSelf && role === "Admin" && initialRoles.includes("Admin");
            return (
              <label key={role} className="checkbox-row">
                <input
                  type="checkbox"
                  checked={roles.includes(role)}
                  disabled={lockedSelfAdmin}
                  onChange={(e) => {
                    setRolesError("");
                    setRoles((prev) => e.target.checked ? [...prev, role] : prev.filter((r) => r !== role));
                  }}
                />
                <span>{role}{lockedSelfAdmin ? " — you cannot remove your own Admin role; another administrator must do it" : ""}</span>
              </label>
            );
          })}
          {rolesError ? <p className="form-error" role="alert">{rolesError}</p> : null}
        </fieldset>
        <Select
          label="Status"
          required
          options={STATUS_OPTIONS}
          {...form.fieldProps("status")}
        />
        <p className="form-note">
          The engine stores no email address and no per-user MFA policy:
          MFA is required by role through the auth policy. Changing the
          status to suspended or disabled revokes the user's sessions.
        </p>
        <p className="form-note">
          {isDesignPreview
            ? "Design preview: saving updates the preview rows only. No backend change is made."
            : "Saving creates or changes a real user account in the AAA engine."}
        </p>
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={requestClose}>
            Cancel
          </Button>
          <Button
            variant="primary"
            type="submit"
            loading={form.isSubmitting}
          >
            {editing ? "Save changes" : "Create user"}
          </Button>
        </div>
      </form>
      <ConfirmDialog
        open={unsaved.hasPendingNavigation}
        title="Discard changes?"
        description="You have unsaved changes. Closing will discard them."
        confirmLabel="Discard changes"
        onConfirm={unsaved.confirmLeave}
        onCancel={unsaved.cancelLeave}
      />
    </>
  );
}

export function UsersPage() {
  const { notify } = useToast();
  const [realRows, setRealRows] = useState<UserSummary[]>([]);
  const [previewRows, setPreviewRows] = useState<UserSummary[]>(
    isDesignPreview ? PREVIEW_USERS : [],
  );
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [backendAvailable, setBackendAvailable] = useState(true);
  const [roleOptions, setRoleOptions] = useState<string[]>(ROLE_OPTIONS);
  const [selectedKeys, setSelectedKeys] = useState<string[]>([]);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [editingUser, setEditingUser] = useState<UserSummary | null>(null);
  const [confirmAction, setConfirmAction] = useState<
    | { kind: "suspend"; user: UserSummary }
    | { kind: "reactivate"; user: UserSummary }
    | { kind: "revoke-sessions"; user: UserSummary }
    | { kind: "delete"; user: UserSummary }
    | { kind: "reset-mfa"; user: UserSummary }
    | { kind: "suspend-selected"; usernames: string[] }
    | { kind: "revoke-selected"; usernames: string[] }
    | null
  >(null);
  /** Step 13: admin password reset — a small dialog of its own,
   *  because it needs a new temporary password. */
  const [resetPasswordUser, setResetPasswordUser] = useState<UserSummary | null>(null);
  const [resetPassword, setResetPassword] = useState("");
  const [resetMustChange, setResetMustChange] = useState(true);
  const [resetPasswordError, setResetPasswordError] = useState("");
  /** Backend-driven permission: the engine enforces `user:admin`; the
   *  UI only disables the buttons (presentation, never authorization). */
  const canManageUsers = isDesignPreview || hasPermission("user:admin");

  const rows = isDesignPreview ? previewRows : realRows;

  /** A-D1: the last active administrator cannot be suspended — the
   *  engine refuses it too, but the button is disabled up front with
   *  the reason, so nobody can brick the instance by accident. */
  const currentUsername = getCurrentSession()?.username;
  const activeAdmins = rows.filter(
    (u) => u.status === "active" && u.roles.includes("Admin"),
  );
  const isLastActiveAdmin = (u: UserSummary) =>
    u.status === "active" &&
    u.roles.includes("Admin") &&
    activeAdmins.length <= 1;
  const lastAdminTitle = (u: UserSummary) =>
    u.username === currentUsername
      ? "You are the last active administrator. Create or reactivate another administrator before suspending this account."
      : "This is the last active administrator. Create or reactivate another administrator before suspending this account.";
  const selectedHasLastAdmin = selectedKeys.some((username) => {
    const user = rows.find((u) => u.username === username);
    return user ? isLastActiveAdmin(user) : false;
  });

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, usersRes, rolesRes] = await Promise.all([
      api.getStatus(),
      api.listUsers(),
      api.listRoles(),
    ]);
    if (rolesRes.ok && rolesRes.data.length > 0) {
      setRoleOptions(rolesRes.data.map((r) => r.name));
    }
    if (!statusRes.ok) {
      setError(statusRes.error);
    } else {
      setBackendAvailable(statusRes.data.backendAvailable);
      if (!usersRes.ok) setError(usersRes.error);
      else setRealRows(usersRes.data);
    }
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const openCreate = () => {
    setEditingUser(null);
    setDialogOpen(true);
  };

  const openEdit = (user: UserSummary) => {
    setEditingUser(user);
    setDialogOpen(true);
  };

  const submitUser = async (values: UserFormValues & { mustChangePassword: boolean; roles: string[] }) => {
    if (isDesignPreview) {
      const now = new Date().toISOString();
      if (editingUser) {
        setPreviewRows((prev) =>
          prev.map((u) =>
            u.username === editingUser.username
              ? {
                  ...u,
                  displayName: values.displayName,
                  roles: values.roles,
                  status: values.status as UserSummary["status"],
                }
              : u,
          ),
        );
      } else {
        setPreviewRows((prev) => [
          ...prev,
          {
            username: values.username,
            displayName: values.displayName,
            roles: values.roles,
            status: values.status as UserSummary["status"],
            mfaEnabled: false,
            lastLoginAt: null,
            createdAt: now,
          },
        ]);
      }
      notify("success", "Preview only — no backend change was made");
      setDialogOpen(false);
      return;
    }
    const api = getApi();
    // A-D1: the edit form can also suspend (status field) — refuse
    // the last active admin here too, with the reason.
    if (
      editingUser &&
      values.status !== "active" &&
      isLastActiveAdmin(editingUser)
    ) {
      notify("error", lastAdminTitle(editingUser));
      return;
    }
    if (
      editingUser &&
      editingUser.username === currentUsername &&
      editingUser.roles.includes("Admin") &&
      !values.roles.includes("Admin")
    ) {
      notify("error", "You cannot remove your own Admin role. Another administrator must do it.");
      return;
    }
    const res = editingUser
      ? await api.updateUser({
          username: editingUser.username,
          displayName: values.displayName,
          roles: values.roles,
          status: values.status as UserSummary["status"],
        })
      : await api.createUser({
          username: values.username.trim(),
          password: values.password,
          displayName: values.displayName,
          roles: values.roles,
          mustChangePassword: values.mustChangePassword,
        });
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    // A role change can change the current session's permissions (and
    // the engine revokes sessions on role change); re-fetch them.
    await api.refreshSession();
    notify("success", editingUser ? `User ${res.data.username} updated.` : `User ${res.data.username} created.`);
    setDialogOpen(false);
    await load();
  };

  const submitResetPassword = async () => {
    if (!resetPasswordUser) return;
    if (resetPassword.length < 12) {
      setResetPasswordError("The temporary password must be at least 12 characters.");
      return;
    }
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      setResetPasswordUser(null);
      setResetPassword("");
      return;
    }
    const res = await getApi().adminResetPassword({
      username: resetPasswordUser.username,
      newPassword: resetPassword,
      mustChangePassword: resetMustChange,
    });
    if (!res.ok) {
      setResetPasswordError(res.error.message);
      return;
    }
    notify(
      "success",
      `Password reset for ${resetPasswordUser.username}. Give them the temporary password out of band — it is not shown again.`,
    );
    setResetPasswordUser(null);
    setResetPassword("");
    await load();
  };

  const runConfirmedAction = async () => {
    if (!confirmAction) return;
    if (isDesignPreview) {
      switch (confirmAction.kind) {
        case "suspend":
          setPreviewRows((prev) =>
            prev.map((u) =>
              u.username === confirmAction.user.username
                ? { ...u, status: "suspended" as const }
                : u,
            ),
          );
          break;
        case "reactivate":
          setPreviewRows((prev) =>
            prev.map((u) =>
              u.username === confirmAction.user.username
                ? { ...u, status: "active" as const }
                : u,
            ),
          );
          break;
        case "suspend-selected":
          setPreviewRows((prev) =>
            prev.map((u) =>
              confirmAction.usernames.includes(u.username)
                ? { ...u, status: "suspended" as const }
                : u,
            ),
          );
          setSelectedKeys([]);
          break;
        case "revoke-sessions":
        case "revoke-selected":
          // No session data changes on this page; the action itself is preview-only.
          break;
        case "delete":
          setPreviewRows((prev) =>
            prev.filter((u) => u.username !== confirmAction.user.username),
          );
          break;
        case "reset-mfa":
          setPreviewRows((prev) =>
            prev.map((u) =>
              u.username === confirmAction.user.username
                ? { ...u, mfaEnabled: false }
                : u,
            ),
          );
          break;
      }
      notify("success", "Preview only — no backend change was made");
      setConfirmAction(null);
      return;
    }
    const api = getApi();
    const action = confirmAction;
    setConfirmAction(null);
    let res;
    switch (action.kind) {
      case "suspend":
        res = await api.suspendUser(action.user.username);
        break;
      case "reactivate":
        res = await api.reactivateUser(action.user.username);
        break;
      case "revoke-sessions":
        res = await api.revokeUserSessions(action.user.username);
        break;
      case "delete":
        res = await api.deleteUser(action.user.username);
        break;
      case "reset-mfa":
        res = await api.adminResetMfa(action.user.username);
        break;
      case "suspend-selected":
        for (const username of action.usernames) {
          res = await api.suspendUser(username);
          if (!res.ok) break;
        }
        setSelectedKeys([]);
        break;
      case "revoke-selected":
        for (const username of action.usernames) {
          res = await api.revokeUserSessions(username);
          if (!res.ok) break;
        }
        setSelectedKeys([]);
        break;
      default:
        return;
    }
    if (!res || !res.ok) {
      notify("error", res && !res.ok ? res.error.message : "The action could not be completed.");
      return;
    }
    notify("success", "Done.");
    await load();
  };

  const confirmDescription = (): string => {
    if (!confirmAction) return "";
    switch (confirmAction.kind) {
      case "suspend":
        return `Suspend user ${confirmAction.user.username}? They will not be able to sign in until reactivated.`;
      case "reactivate":
        return `Reactivate user ${confirmAction.user.username}? They will be able to sign in again.`;
      case "revoke-sessions":
        return `Revoke all sessions for ${confirmAction.user.username}? They will have to sign in again.`;
      case "delete":
        return `Permanently delete user ${confirmAction.user.username}? Their account is removed; the audit trail keeps their username on past actions. This cannot be undone.`;
      case "reset-mfa":
        return `Reset MFA for ${confirmAction.user.username}? Their authenticator enrolment and recovery codes are cleared, and their sessions are revoked. They must enrol MFA again at next sign-in.`;
      case "suspend-selected":
        return `Suspend ${confirmAction.usernames.length} selected user(s)? They will not be able to sign in until reactivated.`;
      case "revoke-selected":
        return `Revoke all sessions for ${confirmAction.usernames.length} selected user(s)? They will have to sign in again.`;
    }
  };

  const columns: Column<UserSummary>[] = [
    {
      key: "username",
      header: "Username",
      sortable: true,
      sortValue: (r) => r.username,
      render: (r) => <span className="mono">{r.username}</span>,
    },
    {
      key: "displayName",
      header: "Display name",
      sortable: true,
      sortValue: (r) => r.displayName,
      render: (r) => r.displayName,
    },
    {
      key: "roles",
      header: "Roles",
      render: (r) => (r.roles.length > 0 ? r.roles.join(", ") : "—"),
    },
    {
      key: "status",
      header: "Status",
      render: (r) => (
        <>
          <Badge
            tone={
              r.status === "active"
                ? "ok"
                : r.status === "suspended"
                  ? "warning"
                  : "muted"
            }
          >
            {r.status}
          </Badge>{" "}
          {r.mustChangePassword ? (
            <Badge tone="warning">Must change password</Badge>
          ) : null}
        </>
      ),
    },
    {
      key: "mfa",
      header: "MFA",
      render: (r) => (
        <Badge tone={r.mfaEnabled ? "ok" : "muted"}>
          {r.mfaEnabled ? "Enabled" : "Not enabled"}
        </Badge>
      ),
    },
    {
      key: "lastLogin",
      header: "Last login",
      sortable: true,
      sortValue: (r) => r.lastLoginAt ?? "",
      hideable: true,
      render: (r) => formatDate(r.lastLoginAt),
    },
    {
      key: "created",
      header: "Created",
      sortable: true,
      sortValue: (r) => r.createdAt,
      hideable: true,
      render: (r) => formatDate(r.createdAt),
    },
    {
      key: "actions",
      header: "Actions",
      render: (r) => (
        <>
          <Button disabled={!canManageUsers} title={canManageUsers ? undefined : "Requires the user:admin permission."} onClick={() => openEdit(r)}>Edit</Button>{" "}
          {r.status === "active" ? (
            <Button
              disabled={!canManageUsers || isLastActiveAdmin(r)}
              title={
                !canManageUsers
                  ? "Requires the user:admin permission."
                  : isLastActiveAdmin(r)
                    ? lastAdminTitle(r)
                    : undefined
              }
              onClick={() => setConfirmAction({ kind: "suspend", user: r })}
            >
              Suspend
            </Button>
          ) : (
            <Button
              disabled={!canManageUsers}
              title={canManageUsers ? undefined : "Requires the user:admin permission."}
              onClick={() => setConfirmAction({ kind: "reactivate", user: r })}
            >
              Reactivate
            </Button>
          )}{" "}
          <Button
            disabled={!canManageUsers}
            title={canManageUsers ? undefined : "Requires the user:admin permission."}
            onClick={() =>
              setConfirmAction({ kind: "revoke-sessions", user: r })
            }
          >
            Revoke sessions
          </Button>{" "}
          <Button
            disabled={!canManageUsers || r.username === currentUsername}
            title={
              !canManageUsers
                ? "Requires the user:admin permission."
                : r.username === currentUsername
                  ? "You cannot reset your own password here — use Change password in your account menu."
                  : undefined
            }
            onClick={() => {
              setResetPassword("");
              setResetMustChange(true);
              setResetPasswordError("");
              setResetPasswordUser(r);
            }}
          >
            Reset password
          </Button>{" "}
          <Button
            disabled={!canManageUsers || r.username === currentUsername || !r.mfaEnabled}
            title={
              !canManageUsers
                ? "Requires the user:admin permission."
                : r.username === currentUsername
                  ? "You cannot reset your own MFA here — use the MFA management page."
                  : !r.mfaEnabled
                    ? "MFA is not enabled for this user."
                    : undefined
            }
            onClick={() => setConfirmAction({ kind: "reset-mfa", user: r })}
          >
            Reset MFA
          </Button>{" "}
          <Button
            variant="danger"
            disabled={
              !canManageUsers ||
              r.username === currentUsername ||
              isLastActiveAdmin(r)
            }
            title={
              !canManageUsers
                ? "Requires the user:admin permission."
                : r.username === currentUsername
                  ? "You cannot delete your own account."
                  : isLastActiveAdmin(r)
                    ? lastAdminTitle(r)
                    : undefined
            }
            onClick={() => setConfirmAction({ kind: "delete", user: r })}
          >
            Delete
          </Button>
        </>
      ),
    },
  ];

  const formInitial: UserFormValues = editingUser
    ? {
        username: editingUser.username,
        displayName: editingUser.displayName,
        password: "",
        status: editingUser.status,
      }
    : {
        username: "",
        displayName: "",
        password: "",
        status: "active",
      };

  return (
    <IdentityWorkspace active="users">
      <PageHeader drawingNo="MOL-US-001"
        title="Users"
        description="Local user accounts managed by the Molecule AAA engine."
        actions={
          <Button
            variant="primary"
            disabled={!canManageUsers}
            title={canManageUsers ? undefined : "Requires the user:admin permission."}
            onClick={openCreate}
          >
            New user
          </Button>
        }
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      {loading ? (
        <>
          <LoadingState label="Loading users…" />
          <Skeleton lines={4} label="Loading users" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view users"
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "User management is unavailable"
                : "Could not load users"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account is not allowed to list users. Ask an administrator for access."
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "The user list could not be loaded because the AAA engine is unavailable. It may have stopped — use Restart engine on the Service Health page and try again."
                : "The user list could not be loaded."
          }
          onRetry={() => void load()}
        />
      ) : (
        <>
          {!isDesignPreview && !backendAvailable ? (
            <p className="form-note" role="note">
              The Rust AAA engine is unavailable, so no user accounts exist
              yet. Restart the engine from the Service Health page, or
              install and configure it, to create and manage users; you can
              check service status on the Health page.
            </p>
          ) : null}
          <DataTable<UserSummary>
            columns={columns}
            rows={rows}
            rowKey={(r) => r.username}
            searchPlaceholder="Search users"
            searchText={(r) =>
              `${r.username} ${r.displayName} ${r.roles.join(" ")}`
            }
            emptyTitle="No users yet"
            emptyDescription="No user accounts have been created yet."
            filters={[
              {
                key: "status",
                label: "Status",
                options: STATUS_OPTIONS,
                getValue: (r) => r.status,
              },
              {
                key: "mfa",
                label: "MFA",
                options: ["Enabled", "Not enabled"],
                getValue: (r) => (r.mfaEnabled ? "Enabled" : "Not enabled"),
              },
            ]}
            selectable
            selectedKeys={selectedKeys}
            onSelectionChange={setSelectedKeys}
            selectionActions={
              <>
                <Button
                  variant="danger"
                  disabled={selectedKeys.length === 0 || selectedHasLastAdmin}
                  title={
                    selectedHasLastAdmin
                      ? "The selection includes the last active administrator, who cannot be suspended."
                      : undefined
                  }
                  onClick={() =>
                    setConfirmAction({
                      kind: "suspend-selected",
                      usernames: selectedKeys,
                    })
                  }
                >
                  Suspend selected
                </Button>{" "}
                <Button
                  disabled={selectedKeys.length === 0}
                  onClick={() =>
                    setConfirmAction({
                      kind: "revoke-selected",
                      usernames: selectedKeys,
                    })
                  }
                >
                  Revoke sessions for selected
                </Button>
              </>
            }
            loading={false}
          />
        </>
      )}
      {dialogOpen ? (
        <Dialog
          title={editingUser ? `Edit user ${editingUser.username}` : "New user"}
          onClose={() => setDialogOpen(false)}
          size="large"
        >
          <UserForm
            key={editingUser ? editingUser.username : "new"}
            initial={formInitial}
            initialRoles={editingUser ? editingUser.roles : ["Read-Only"]}
            roleOptions={roleOptions}
            isSelf={editingUser?.username === currentUsername}
            editing={editingUser !== null}
            onClose={() => setDialogOpen(false)}
            onSubmit={submitUser}
          />
        </Dialog>
      ) : null}
      <ConfirmDialog
        open={confirmAction !== null}
        title={
          confirmAction?.kind === "suspend" ||
          confirmAction?.kind === "suspend-selected"
            ? "Suspend user?"
            : confirmAction?.kind === "reactivate"
              ? "Reactivate user?"
              : confirmAction?.kind === "delete"
                ? "Delete user?"
                : confirmAction?.kind === "reset-mfa"
                  ? "Reset MFA?"
                  : "Revoke sessions?"
        }
        description={confirmDescription()}
        confirmLabel={
          confirmAction?.kind === "suspend" ||
          confirmAction?.kind === "suspend-selected"
            ? "Suspend"
            : confirmAction?.kind === "reactivate"
              ? "Reactivate"
              : confirmAction?.kind === "delete"
                ? "Delete"
                : confirmAction?.kind === "reset-mfa"
                  ? "Reset MFA"
                  : "Revoke sessions"
        }
        onConfirm={() => void runConfirmedAction()}
        onCancel={() => setConfirmAction(null)}
      />
      {resetPasswordUser ? (
        <Dialog
          title={`Reset password for ${resetPasswordUser.username}`}
          onClose={() => setResetPasswordUser(null)}
        >
          <p className="form-note">
            Sets a temporary password and revokes all of the user&apos;s
            sessions. Give the temporary password to the user out of
            band — it is never shown again and never logged. With
            &ldquo;require a password change&rdquo; on (default), they
            must choose a new password at next sign-in.
          </p>
          <TextField
            label="Temporary password"
            type="password"
            allowShowHide
            hint="At least 12 characters."
            value={resetPassword}
            onChange={(e) => setResetPassword(e.target.value)}
          />
          {resetPasswordError ? (
            <p className="form-error" role="alert">
              {resetPasswordError}
            </p>
          ) : null}
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={resetMustChange}
              onChange={(e) => setResetMustChange(e.target.checked)}
            />
            <span>Require a password change at next sign-in</span>
          </label>
          <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
            <Button type="button" onClick={() => setResetPasswordUser(null)}>
              Cancel
            </Button>
            <Button variant="primary" type="button" onClick={() => void submitResetPassword()}>
              Reset password
            </Button>
          </div>
        </Dialog>
      ) : null}
    </IdentityWorkspace>
  );
}
