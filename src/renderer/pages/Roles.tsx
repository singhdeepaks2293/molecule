import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  Textarea,
  TextField,
  ValidationSummary,
} from "../components/primitives";
import { ConfirmDialog, Dialog, ErrorState, LoadingState, Skeleton } from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { IdentitySecondary, IdentityWorkspace } from "./IdentityWorkspace";
import { useToast } from "../lib/toast";
import type { ApiError, Role } from "../../shared/ipc";
import {
  combineValidators,
  maxLength,
  required,
  useForm,
} from "../lib/forms";

const PERMISSION_GROUPS = ["AAA intents", "Approvals", "Users & roles", "Audit", "Secrets"] as const;

type PermissionGroup = (typeof PERMISSION_GROUPS)[number];

type AllowDeny = "Allow" | "Deny" | "Partial";

/** Granular permission identifiers from the spec, grouped for the matrix. */
const PERMISSION_GROUP_MEMBERS: Record<PermissionGroup, string[]> = {
  "AAA intents": ["aaa.intent:read", "aaa.intent:write", "aaa.apply:request"],
  Approvals: ["change:approve"],
  "Users & roles": ["user:admin", "role:admin"],
  Audit: ["audit:read", "device:backup:read"],
  Secrets: ["secret:reference:read", "secret:reference:manage", "vault:admin", "vault:use"],
};

const PERMISSION_IDENTIFIERS = (Object.values(PERMISSION_GROUP_MEMBERS) as string[][]).flat();

const PERMISSION_LABELS: Record<string, string> = {
  "aaa.intent:read": "Read AAA intents",
  "aaa.intent:write": "Write AAA intents",
  "aaa.apply:request": "Request applying a change",
  "change:approve": "Approve changes",
  "device:backup:read": "Read device backups",
  "audit:read": "Read the audit log",
  "user:admin": "Administer users",
  "role:admin": "Administer roles",
  "secret:reference:read": "Read secret references",
  "secret:reference:manage": "Manage secret references",
  "vault:admin": "Vault administration",
  "vault:use": "Vault scoped use",
};

interface RoleRow {
  /** Exact engine grant list — preserved verbatim on save for any
   *  permission this form does not offer (P0: editing a role must
   *  never silently drop grants outside the matrix subset). */
  permissions: string[];
  role: string;
  displayName: string;
  description: string;
  access: Record<PermissionGroup, AllowDeny>;
  builtin: boolean;
}

/** Built-in role names as the engine defines them. The MATRIX below
 *  is the design-preview template; the real build renders engine data. */
const MATRIX: RoleRow[] = [
  {
    role: "Admin",
    displayName: "Admin",
    description: "Full administration of the local instance.",
    access: { "AAA intents": "Allow", Approvals: "Allow", "Users & roles": "Allow", Audit: "Allow", Secrets: "Allow" },
    permissions: [],
    builtin: true,
  },
  {
    role: "Network Engineer-Operator",
    displayName: "Network Engineer-Operator",
    description: "Authors and applies AAA intents; reads audit and secret references.",
    access: { "AAA intents": "Allow", Approvals: "Deny", "Users & roles": "Deny", Audit: "Allow", Secrets: "Allow" },
    permissions: [],
    builtin: true,
  },
  {
    role: "Read-Only",
    displayName: "Read-Only",
    description: "Views configuration, audit, and decisions. Changes nothing.",
    access: { "AAA intents": "Deny", Approvals: "Deny", "Users & roles": "Deny", Audit: "Allow", Secrets: "Deny" },
    permissions: [],
    builtin: true,
  },
  {
    role: "Approver",
    displayName: "Approver",
    description: "Reviews and approves or rejects high-risk changes. Cannot approve their own changes.",
    access: { "AAA intents": "Deny", Approvals: "Allow", "Users & roles": "Deny", Audit: "Allow", Secrets: "Deny" },
    permissions: [],
    builtin: true,
  },
];

// Preview template rows: expand group Allow into exact grants so the
// edit form seeds identically to engine rows.
for (const row of MATRIX) {
  row.permissions = PERMISSION_GROUPS.flatMap((g) =>
    row.access[g] === "Allow" ? PERMISSION_GROUP_MEMBERS[g] : [],
  );
}

type RoleFormValues = Record<string, string>;

function permFieldId(permission: string): string {
  return `role-perm-${permission.replace(/[:.]/g, "-")}`;
}

function roleToFormValues(role: RoleRow | null, nameOverride?: string): RoleFormValues {
  const values: RoleFormValues = {
    name: nameOverride ?? role?.role ?? "",
    description: role?.description ?? "",
  };
  // Exact per-permission state from the engine grant list — never
  // derived from the group Allow/Deny/Partial summary (a Partial
  // group previously reset every member to not-set on edit).
  for (const p of PERMISSION_IDENTIFIERS) {
    values[p] = role?.permissions.includes(p) ? "allow" : "not-set";
  }
  return values;
}

/** Convert an engine role into a matrix row. A group is "Allow" only
 *  when every permission in it is granted, "Deny" when none is, and
 *  "Partial" otherwise. */
function roleToRow(role: Role): RoleRow {
  const access = {} as Record<PermissionGroup, AllowDeny>;
  for (const group of PERMISSION_GROUPS) {
    const members = PERMISSION_GROUP_MEMBERS[group];
    const granted = members.filter((p) => role.permissions.includes(p)).length;
    access[group] =
      granted === members.length
        ? "Allow"
        : granted === 0
          ? "Deny"
          : "Partial";
  }
  return {
    permissions: [...role.permissions],
    role: role.name,
    displayName: role.displayName ?? role.name,
    description: role.description,
    access,
    builtin: role.builtin,
  };
}

/** Permissions granted in a role form: only "allow" entries are sent —
 *  the engine stores a grant list, so "deny" and "not set" both mean
 *  the permission is absent. */
function permissionsFromForm(values: RoleFormValues, preserved: string[] = []): string[] {
  const offered = new Set(PERMISSION_IDENTIFIERS);
  const kept = preserved.filter((p) => !offered.has(p));
  return [...kept, ...PERMISSION_IDENTIFIERS.filter((p) => values[p] === "allow")];
}

type DialogMode = "create" | "edit" | "duplicate";

function RoleDialog({
  mode,
  role,
  initial,
  onRequestClose,
  onSubmit,
}: {
  mode: DialogMode;
  role: RoleRow | null;
  initial: RoleFormValues;
  onRequestClose: (dirty: boolean, values: RoleFormValues) => void;
  onSubmit: (values: RoleFormValues) => void;
}) {
  const [expanded, setExpanded] = useState<Record<string, boolean>>({
    "AAA intents": true,
  });

  const form = useForm({
    initialValues: initial,
    fields: {
      name: { label: "Role name", id: "role-name" },
      description: { label: "Description", id: "role-description" },
      ...Object.fromEntries(
        PERMISSION_IDENTIFIERS.map((p) => [
          p,
          { label: PERMISSION_LABELS[p] ?? p, id: permFieldId(p) },
        ]),
      ),
    },
    validators: {
      name: combineValidators(
        required("Role name is required."),
        maxLength(64, "Role name must be at most 64 characters."),
      ),
      description: maxLength(280, "Description must be at most 280 characters."),
    },
    onSubmit: (values) => {
      onSubmit(values);
    },
  });

  const title =
    mode === "create"
      ? "New custom role"
      : mode === "edit"
        ? `Edit role: ${role?.role ?? ""}`
        : `Duplicate role: ${role?.role ?? ""}`;

  const toggleGroup = (group: PermissionGroup) => {
    setExpanded((prev) => ({ ...prev, [group]: !prev[group] }));
  };

  return (
    <Dialog
      title={title}
      size="large"
      onClose={() => onRequestClose(form.dirty, form.values)}
      actions={
        <>
          <Button onClick={() => onRequestClose(form.dirty, form.values)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" form="role-form">
            {mode === "create" ? "Create role" : mode === "edit" ? "Save changes" : "Create duplicate"}
          </Button>
        </>
      }
    >
      <form id="role-form" onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <TextField
          label="Role name"
          hint={
            mode === "create"
              ? "A name for the custom role. Built-in role names cannot be reused."
              : "Built-in roles are templates — saving creates a custom role, it does not change the template."
          }
          disabled={form.isSubmitting}
          required
          {...form.fieldProps("name")}
        />
        <Textarea
          label="Description"
          hint="What this role is for. Shown in the role list."
          rows={3}
          disabled={form.isSubmitting}
          {...form.fieldProps("description")}
        />
        <p className="form-note">
          Permissions are the granular identifiers enforced by the Rust
          engine. Choose Allow, Deny, or leave a permission Not set (the
          engine default applies). Expand a group to set its permissions.
        </p>
        {PERMISSION_GROUPS.map((group) => (
          <Card
            key={group}
            title={group}
            actions={
              <Button
                variant="ghost"
                type="button"
                aria-expanded={expanded[group] ?? false}
                onClick={() => toggleGroup(group)}
              >
                {expanded[group] ? "Collapse" : "Expand"}
              </Button>
            }
          >
            {expanded[group] ? (
              PERMISSION_GROUP_MEMBERS[group].map((p) => (
                <Select
                  key={p}
                  label={PERMISSION_LABELS[p] ?? p}
                  hint={p}
                  disabled={form.isSubmitting}
                  options={[
                    { value: "not-set", label: "Not set" },
                    { value: "allow", label: "Allow" },
                    { value: "deny", label: "Deny" },
                  ]}
                  {...form.fieldProps(p)}
                />
              ))
            ) : (
              <p className="form-note" style={{ marginTop: 0 }}>
                {PERMISSION_GROUP_MEMBERS[group]
                  .map(
                    (p) =>
                      `${p}: ${form.values[p] === "allow" ? "Allow" : form.values[p] === "deny" ? "Deny" : "Not set"}`,
                  )
                  .join(" · ")}
              </p>
            )}
          </Card>
        ))}
        {role && role.permissions.some((p) => !PERMISSION_IDENTIFIERS.includes(p)) ? (
          <p className="form-note">
            This role also holds {role.permissions.filter((p) => !PERMISSION_IDENTIFIERS.includes(p)).length}{" "}
            permission(s) this form does not list; they are preserved
            unchanged when you save.
          </p>
        ) : null}
        <p className="form-note">
          Creating or changing a role writes to the AAA engine. Only
          permissions set to Allow are granted; Deny and Not set both mean
          the permission is absent. Built-in roles are templates — saving
          one creates a custom role, it does not change the template.
        </p>
      </form>
    </Dialog>
  );
}

export function RolesPage() {
  const { notify } = useToast();
  const [realRoles, setRealRoles] = useState<Role[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [backendAvailable, setBackendAvailable] = useState(true);
  const [deleteTarget, setDeleteTarget] = useState<RoleRow | null>(null);

  /** Backend-driven permission: the engine enforces `role:admin`. */
  const canManageRoles = isDesignPreview || hasPermission("role:admin");
  /** In preview the matrix is the spec template; otherwise engine data. */
  const rows = isDesignPreview ? MATRIX : realRoles.map(roleToRow);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, rolesRes] = await Promise.all([
      api.getStatus(),
      api.listRoles(),
    ]);
    if (!statusRes.ok) {
      setError(statusRes.error);
    } else {
      setBackendAvailable(statusRes.data.backendAvailable);
      if (!rolesRes.ok) setError(rolesRes.error);
      else setRealRoles(rolesRes.data);
    }
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const submitRole = async (values: RoleFormValues) => {
    if (!dialog) return;
    if (isDesignPreview) {
      notify("error", "Design preview: roles are a template here — nothing is created.");
      setDialog(null);
      setPendingDiscard(null);
      return;
    }
    const api = getApi();
    const permissions = permissionsFromForm(values, dialog.role?.permissions ?? []);
    const name = values.name.trim();
    let res;
    if (dialog.mode === "edit" && dialog.role && !dialog.role.builtin) {
      res = await api.updateRole({
        name: dialog.role.role,
        description: values.description,
        permissions,
      });
    } else {
      // Create, duplicate, or editing a built-in template: always a
      // new custom role — built-ins are never modified in place.
      res = await api.createRole({
        name,
        description: values.description,
        permissions,
      });
    }
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    await api.refreshSession();
    notify("success", `Role ${res.data.name} saved.`);
    setDialog(null);
    setPendingDiscard(null);
    await load();
  };

  const confirmDeleteRole = async () => {
    if (!deleteTarget) return;
    if (isDesignPreview) {
      notify("error", "Design preview: roles are a template here — nothing is deleted.");
      setDeleteTarget(null);
      return;
    }
    const res = await getApi().deleteRole(deleteTarget.role);
    if (!res.ok) {
      notify("error", res.error.message);
      setDeleteTarget(null);
      return;
    }
    notify("success", `Role ${deleteTarget.role} deleted.`);
    setDeleteTarget(null);
    await load();
  };

  const [dialog, setDialog] = useState<{
    mode: DialogMode;
    role: RoleRow | null;
    initial: RoleFormValues;
  } | null>(null);
  /** Dialog + draft kept while the discard confirmation is open. */
  const [pendingDiscard, setPendingDiscard] = useState<{
    dialog: { mode: DialogMode; role: RoleRow | null; initial: RoleFormValues };
    draft: RoleFormValues;
  } | null>(null);
  const [discardOpen, setDiscardOpen] = useState(false);
  const [expandedGroups, setExpandedGroups] = useState<Record<string, boolean>>({
    "AAA intents": true,
  });

  const openDialog = (mode: DialogMode, role: RoleRow | null) => {
    const initial =
      mode === "duplicate" && role
        ? roleToFormValues(role, `${role.role} (copy)`)
        : roleToFormValues(role);
    setPendingDiscard(null);
    setDialog({ mode, role, initial });
  };

  /** Dialog close (Esc / overlay / Cancel): keep the draft when dirty
   *  and ask before discarding, instead of losing the form. */
  const handleRequestClose = (dirty: boolean, values: RoleFormValues) => {
    if (!dialog) return;
    if (!dirty) {
      setDialog(null);
      setPendingDiscard(null);
      return;
    }
    setPendingDiscard({ dialog, draft: values });
    setDialog(null);
    setDiscardOpen(true);
  };

  const columns: Column<RoleRow>[] = [
    {
      key: "role",
      header: "Role",
      sortable: true,
      sortValue: (r) => r.displayName,
      render: (r) => <strong>{r.displayName}</strong>,
    },
    { key: "description", header: "Description", render: (r) => r.description },
    {
      key: "kind",
      header: "Kind",
      render: (r) => <Badge tone="muted">{r.builtin ? "Built-in" : "Custom"}</Badge>,
    },
    {
      key: "actions",
      header: "Actions",
      render: (r) => (
        <span style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          <Button
            variant="secondary"
            disabled={!canManageRoles}
            title={canManageRoles ? undefined : "Requires the role:admin permission."}
            onClick={() => openDialog("edit", r)}
          >
            Edit
          </Button>
          <Button
            variant="secondary"
            disabled={!canManageRoles}
            title={canManageRoles ? undefined : "Requires the role:admin permission."}
            onClick={() => openDialog("duplicate", r)}
          >
            Duplicate
          </Button>
          <Button
            variant="danger"
            disabled={!canManageRoles || r.builtin}
            title={
              r.builtin
                ? "Built-in roles cannot be deleted."
                : canManageRoles
                  ? undefined
                  : "Requires the role:admin permission."
            }
            onClick={() => setDeleteTarget(r)}
          >
            Delete
          </Button>
        </span>
      ),
    },
  ];

  return (
    <IdentityWorkspace active="roles">
      <PageHeader drawingNo="MOL-RL-001"
        title="Roles"
        description="Role templates and the permission matrix enforced by the Rust AAA engine."
        actions={
          <Button
            variant="primary"
            disabled={!canManageRoles}
            title={canManageRoles ? undefined : "Requires the role:admin permission."}
            onClick={() => openDialog("create", null)}
          >
            New custom role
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
          <LoadingState label="Loading roles…" />
          <Skeleton lines={4} label="Loading roles" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view roles"
              : "Could not load roles"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account is not allowed to list roles. Ask an administrator for access."
              : "The role list could not be loaded."
          }
          onRetry={() => void load()}
        />
      ) : (
        <>
          {!isDesignPreview && !backendAvailable ? (
            <p className="form-note" role="note">
              The Rust AAA engine is unavailable, so no roles exist yet.
              Check service status on the Health page.
            </p>
          ) : null}
      <DataTable<RoleRow>
        columns={columns}
        rows={rows}
        rowKey={(r) => r.role}
        searchPlaceholder="Search roles"
        searchText={(r) => `${r.role} ${r.description}`}
        emptyTitle="No roles yet"
        emptyDescription="No roles have been defined."
      />

      <IdentitySecondary title="Permission matrix and identifiers">
      <div className="table-wrap" style={{ marginBottom: 20 }}>
        <div className="table-scroll">
          <table className="data-table">
            <thead>
              <tr>
                <th>Role</th>
                {PERMISSION_GROUPS.map((g) => (
                  <th key={g}>{g}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((row) => (
                <tr key={row.role}>
                  <td>
                    <strong>{row.role}</strong>
                    <br />
                    <span style={{ color: "var(--text-muted)", fontSize: "var(--font-size-sm)" }}>{row.description}</span>
                  </td>
                  {PERMISSION_GROUPS.map((g) => (
                    <td key={g}>
                      <Badge tone={row.access[g] === "Allow" ? "ok" : "muted"}>{row.access[g]}</Badge>
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </div>

      <Card title="Permission identifiers">
        <p className="form-note" style={{ marginTop: 0 }}>
          Permission identifiers enforced by the Rust engine — the UI never enforces permissions by hiding buttons alone.
          Expand a group to see the identifiers it contains.
        </p>
        {PERMISSION_GROUPS.map((group) => (
          <div key={group} style={{ marginBottom: 12 }}>
            <Button
              variant="ghost"
              type="button"
              aria-expanded={expandedGroups[group] ?? false}
              onClick={() =>
                setExpandedGroups((prev) => ({ ...prev, [group]: !prev[group] }))
              }
            >
              {(expandedGroups[group] ? "▾ " : "▸ ") + group}
            </Button>
            {expandedGroups[group] ? (
              <ul className="timeline" style={{ marginTop: 8 }}>
                {PERMISSION_GROUP_MEMBERS[group].map((p) => (
                  <li key={p}>
                    <span className="mono">{p}</span>
                    {" — "}
                    {PERMISSION_LABELS[p]}
                  </li>
                ))}
              </ul>
            ) : null}
          </div>
        ))}
        <p className="form-note">
          {isDesignPreview
            ? "Design preview: this matrix is the spec template, not live enforcement."
            : "The matrix above is built from the roles the engine returns; the engine enforces them, the UI only displays them."}
        </p>
      </Card>
      </IdentitySecondary>
        </>
      )}

      {dialog ? (
        <RoleDialog
          mode={dialog.mode}
          role={dialog.role}
          initial={dialog.initial}
          onRequestClose={handleRequestClose}
          onSubmit={(values) => void submitRole(values)}
        />
      ) : null}

      <ConfirmDialog
        open={deleteTarget !== null}
        title="Delete custom role?"
        description={
          deleteTarget
            ? `Delete the custom role ${deleteTarget.role}? Users with this role lose its permissions. This cannot be undone.`
            : ""
        }
        confirmLabel="Delete role"
        onConfirm={() => void confirmDeleteRole()}
        onCancel={() => setDeleteTarget(null)}
      />

      <ConfirmDialog
        open={discardOpen}
        title="Discard role changes?"
        description="You have unsaved changes in the role form. Leaving will discard them."
        confirmLabel="Discard changes"
        onConfirm={() => {
          setDiscardOpen(false);
          setPendingDiscard(null);
        }}
        onCancel={() => {
          // Reopen the same dialog seeded with the kept draft.
          setDiscardOpen(false);
          if (pendingDiscard) {
            setDialog({
              ...pendingDiscard.dialog,
              initial: pendingDiscard.draft,
            });
            setPendingDiscard(null);
          }
        }}
      />
    </IdentityWorkspace>
  );
}
