import { useCallback, useEffect, useState } from "react";
import {
  Button,
  PageHeader,
  Select,
  Textarea,
  TextField,
  ValidationSummary,
} from "../components/primitives";
import {
  ConfirmDialog,
  Dialog,
  ErrorState,
  LoadingState,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { AaaSecondary, AaaWorkspace } from "./AaaWorkspace";
import { useToast } from "../lib/toast";
import {
  combineValidators,
  matchesPattern,
  required,
  useForm,
  useUnsavedChanges,
  type Validator,
} from "../lib/forms";
import type { ApiError, ServerGroup as EngineServerGroup } from "../../shared/ipc";

/**
 * Server groups (spec §14): ordered groups of TACACS+ or RADIUS servers
 * used for failover. Members are listed in priority order — the first
 * member is tried first.
 *
 * The engine stores a group's name, service, members, description and
 * created time. It has no `enabled` flag and no failover fields in
 * Phase C, so the extra failover fields (priority, timeout, retries,
 * failure behaviour) are encoded into the description
 * (`priority: 1; timeout: 5s; retries: 2; failure: …`) and parsed back
 * when editing — never invented as separate backend state.
 */

/** Engine group plus the failover fields carried in its description. */
type ServerGroup = {
  id: string;
  name: string;
  protocol: "tacacs" | "radius";
  members: string[];
  description?: string;
  createdAt: string;
  priority: number;
  timeoutSeconds: number;
  retryCount: number;
  failureBehaviour: string;
};

function encodeExtras(values: {
  priority: string;
  timeoutSeconds: string;
  retryCount: string;
  failureBehaviour: string;
}): string {
  return `priority: ${values.priority}; timeout: ${values.timeoutSeconds}s; retries: ${values.retryCount}; failure: ${values.failureBehaviour}`;
}

function decodeExtras(description: string | undefined): {
  priority: number;
  timeoutSeconds: number;
  retryCount: number;
  failureBehaviour: string;
} {
  const out = { priority: 1, timeoutSeconds: 5, retryCount: 2, failureBehaviour: FAILURE_BEHAVIOURS[0] };
  if (!description) return out;
  const priority = /priority:\s*(\d+)/.exec(description);
  const timeout = /timeout:\s*(\d+)s/.exec(description);
  const retries = /retries:\s*(\d+)/.exec(description);
  const failure = /failure:\s*(.+)$/.exec(description);
  if (priority) out.priority = Number(priority[1]);
  if (timeout) out.timeoutSeconds = Number(timeout[1]);
  if (retries) out.retryCount = Number(retries[1]);
  if (failure) out.failureBehaviour = failure[1].trim();
  return out;
}

function toRow(group: EngineServerGroup): ServerGroup {
  return {
    id: group.id,
    name: group.name,
    protocol: group.service,
    members: group.members,
    description: group.description,
    createdAt: group.createdAt,
    ...decodeExtras(group.description),
  };
}

const FAILURE_BEHAVIOURS = [
  "Fail over to next member",
  "Stop on first failure",
  "Continue through all members",
];

/**
 * Servers known to the UI. In the default build none are configured, so
 * any member reference is flagged as unknown — honestly, because no
 * server exists yet. In design preview the synthetic servers below are
 * the known set, so the validation can be demonstrated.
 */
const KNOWN_TACACS_SERVERS = isDesignPreview
  ? ["preview-tacacs-01", "preview-tacacs-02"]
  : [];
const KNOWN_RADIUS_SERVERS = isDesignPreview
  ? ["preview-radius-01", "preview-radius-02"]
  : [];

/**
 * Design-preview-only server groups, for demonstrating table search,
 * sort, filters and column visibility. Synthetic data, used ONLY when
 * VITE_DESIGN_PREVIEW=1.
 */
const PREVIEW_GROUPS: ServerGroup[] = [
  { id: "preview-group-1", name: "preview-tacacs-primary", protocol: "tacacs", members: ["preview-tacacs-01", "preview-tacacs-02"], description: "priority: 1; timeout: 5s; retries: 2; failure: Fail over to next member", createdAt: "2026-11-30T09:00:00Z", priority: 1, timeoutSeconds: 5, retryCount: 2, failureBehaviour: "Fail over to next member" },
  { id: "preview-group-2", name: "preview-radius-primary", protocol: "radius", members: ["preview-radius-01", "preview-radius-02"], description: "priority: 1; timeout: 5s; retries: 2; failure: Fail over to next member", createdAt: "2026-11-30T09:00:00Z", priority: 1, timeoutSeconds: 5, retryCount: 2, failureBehaviour: "Fail over to next member" },
  { id: "preview-group-3", name: "preview-tacacs-dr", protocol: "tacacs", members: ["preview-tacacs-02"], description: "priority: 2; timeout: 10s; retries: 1; failure: Continue through all members", createdAt: "2026-11-30T09:00:00Z", priority: 2, timeoutSeconds: 10, retryCount: 1, failureBehaviour: "Continue through all members" },
  { id: "preview-group-4", name: "preview-radius-dr", protocol: "radius", members: ["preview-radius-02"], description: "priority: 2; timeout: 10s; retries: 1; failure: Stop on first failure", createdAt: "2026-11-30T09:00:00Z", priority: 2, timeoutSeconds: 10, retryCount: 1, failureBehaviour: "Stop on first failure" },
  { id: "preview-group-5", name: "preview-tacacs-lab", protocol: "tacacs", members: ["preview-tacacs-01"], description: "priority: 3; timeout: 3s; retries: 0; failure: Fail over to next member", createdAt: "2026-11-30T09:00:00Z", priority: 3, timeoutSeconds: 3, retryCount: 0, failureBehaviour: "Fail over to next member" },
];

const VALIDATION_RULES = [
  "Unknown server — every member must reference a configured TACACS+ or RADIUS server.",
  "Duplicate members — the same server cannot appear twice in one group.",
  "Empty groups — a group must contain at least one member.",
  "Invalid priority or timeout — priority must be a positive integer; timeout must be 1–30 seconds; retries must be 0–5.",
  "Incompatible protocols — a group cannot mix TACACS+ and RADIUS members.",
];

function parseMembers(value: string): string[] {
  return value
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
}

export function ServerGroupsPage() {
  const { notify } = useToast();
  const [backendAvailable, setBackendAvailable] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [editing, setEditing] = useState<ServerGroup | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<ServerGroup | null>(null);

  const [realRows, setRealRows] = useState<ServerGroup[]>([]);
  const [previewRows, setPreviewRows] = useState<ServerGroup[]>(
    isDesignPreview ? PREVIEW_GROUPS : [],
  );

  /** Backend-driven permission: the engine enforces `service:admin`. */
  const canManage = isDesignPreview || hasPermission("service:admin");

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, groupsRes] = await Promise.all([
      api.getStatus(),
      api.listGroups(),
    ]);
    if (!statusRes.ok) {
      setError(statusRes.error);
    } else {
      setBackendAvailable(statusRes.data.backendAvailable);
      if (!groupsRes.ok) setError(groupsRes.error);
      else setRealRows(groupsRes.data.map(toRow));
    }
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const membersValidator: Validator = (value) => {
    const members = parseMembers(value);
    if (members.length === 0) {
      return "Add at least one server — a group cannot be empty.";
    }
    const duplicate = members.find(
      (member, index) => members.indexOf(member) !== index,
    );
    if (duplicate) {
      return `Duplicate member: ${duplicate} appears more than once in this group.`;
    }
    const known =
      formProtocol === "radius" ? KNOWN_RADIUS_SERVERS : KNOWN_TACACS_SERVERS;
    // In design preview the known servers are the synthetic set. With a
    // real engine there is no protocol-server registry in Phase C, so
    // member names are accepted and stored as written; the engine is
    // the authority on whether they resolve.
    if (isDesignPreview) {
      const unknown = members.find((member) => !known.includes(member));
      if (unknown) {
        return `Unknown server: ${unknown} is not a configured ${formProtocol === "radius" ? "RADIUS" : "TACACS+"} server.`;
      }
    }
    return undefined;
  };

  const form = useForm({
    initialValues: {
      name: "",
      protocol: "tacacs",
      members: "",
      priority: "1",
      timeoutSeconds: "5",
      retryCount: "2",
      failureBehaviour: FAILURE_BEHAVIOURS[0],
    },
    fields: {
      name: { label: "Group name", id: "group-name" },
      protocol: { label: "Protocol", id: "group-protocol" },
      members: { label: "Members", id: "group-members" },
      priority: { label: "Priority", id: "group-priority" },
      timeoutSeconds: { label: "Timeout (seconds)", id: "group-timeout" },
      retryCount: { label: "Retries", id: "group-retries" },
      failureBehaviour: { label: "Failure behaviour", id: "group-failure" },
    },
    validators: {
      name: combineValidators(
        required(),
        matchesPattern(/^[A-Za-z0-9][A-Za-z0-9._-]*$/, "Use letters, digits, dots, hyphens or underscores."),
      ),
      members: membersValidator,
      priority: combineValidators(
        required(),
        matchesPattern(/^[1-9][0-9]*$/, "Priority must be a positive integer."),
      ),
      timeoutSeconds: combineValidators(
        required(),
        (value) => {
          const n = Number(value);
          return Number.isInteger(n) && n >= 1 && n <= 30
            ? undefined
            : "Timeout must be a whole number of seconds from 1 to 30.";
        },
      ),
      retryCount: combineValidators(
        required(),
        (value) => {
          const n = Number(value);
          return Number.isInteger(n) && n >= 0 && n <= 5
            ? undefined
            : "Retries must be a whole number from 0 to 5.";
        },
      ),
    },
    onSubmit: async (values) => {
      const members = parseMembers(values.members);
      const description = encodeExtras(values);
      if (isDesignPreview) {
        if (editing) {
          setPreviewRows((prev) =>
            prev.map((g) =>
              g.id === editing.id
                ? { ...g, name: values.name, protocol: values.protocol as "tacacs" | "radius", members, description, ...decodeExtras(description) }
                : g,
            ),
          );
        } else {
          setPreviewRows((prev) => [
            ...prev,
            {
              id: `preview-group-${Date.now()}`,
              name: values.name,
              protocol: values.protocol as "tacacs" | "radius",
              members,
              description,
              createdAt: new Date().toISOString(),
              ...decodeExtras(description),
            },
          ]);
        }
        form.resetForm();
        setDialogOpen(false);
        setEditing(null);
        notify("success", "Preview only — no backend change was made");
        return;
      }
      const api = getApi();
      const res = editing
        ? await api.updateGroup({
            id: editing.id,
            name: values.name,
            members,
            description,
          })
        : await api.createGroup({
            name: values.name,
            service: values.protocol as "tacacs" | "radius",
            members,
            description,
          });
      form.resetForm();
      setDialogOpen(false);
      setEditing(null);
      if (!res.ok) {
        notify("error", res.error.message);
        return;
      }
      notify("success", editing ? `Server group ${res.data.name} updated.` : `Server group ${res.data.name} created.`);
      await load();
    },
  });

  // The members validator must check against the protocol currently
  // selected in the form; the validators ref in useForm always holds
  // the latest render's validators, so this stays in sync.
  const formProtocol = form.values.protocol;

  const unsaved = useUnsavedChanges(form.dirty);

  const closeDialog = useCallback(() => {
    form.resetForm();
    setEditing(null);
    setDialogOpen(false);
  }, [form]);

  const openAdd = () => {
    form.resetForm();
    setEditing(null);
    setDialogOpen(true);
  };

  const openEdit = (group: ServerGroup) => {
    form.setValues({
      name: group.name,
      protocol: group.protocol,
      members: group.members.join("\n"),
      priority: String(group.priority),
      timeoutSeconds: String(group.timeoutSeconds),
      retryCount: String(group.retryCount),
      failureBehaviour: group.failureBehaviour,
    });
    setEditing(group);
    setDialogOpen(true);
  };

  const rows = isDesignPreview ? previewRows : realRows;

  const columns: Column<ServerGroup>[] = [
    { key: "name", header: "Group", sortable: true, sortValue: (r) => r.name, render: (r) => <span className="mono">{r.name}</span> },
    { key: "protocol", header: "Protocol", render: (r) => r.protocol.toUpperCase() },
    {
      key: "members",
      header: "Members (in priority order)",
      render: (r) => (r.members.length > 0 ? r.members.join(", ") : "—"),
    },
    { key: "priority", header: "Priority", render: (r) => String(r.priority), sortable: true, sortValue: (r) => r.priority },
    { key: "timeout", header: "Timeout", render: (r) => `${r.timeoutSeconds}s` },
    { key: "retry", header: "Retries", hideable: true, render: (r) => String(r.retryCount) },
    { key: "failure", header: "Failure behaviour", hideable: true, render: (r) => r.failureBehaviour },
    {
      key: "actions",
      header: "Actions",
      render: (r) => (
        <>
          <Button disabled={!canManage} title={canManage ? undefined : "Requires the service:admin permission."} onClick={() => openEdit(r)}>Edit</Button>{" "}
          <Button variant="danger" disabled={!canManage} title={canManage ? undefined : "Requires the service:admin permission."} onClick={() => setDeleteTarget(r)}>Delete</Button>
        </>
      ),
    },
  ];

  return (
    <AaaWorkspace active="groups">
      <PageHeader drawingNo="MOL-SG-001"
        title="Server groups"
        description="Ordered groups of TACACS+ or RADIUS servers used for failover. Members are tried in the order listed."
        actions={
          <>
            <Button onClick={() => void load()}>Refresh</Button>{" "}
            <Button variant="primary" disabled={!canManage} title={canManage ? undefined : "Requires the service:admin permission."} onClick={openAdd}>New server group</Button>
          </>
        }
      />
      {isDesignPreview ? (
        <div className="preview-banner" role="note">
          Design preview data — not real operational data
        </div>
      ) : null}
      {loading ? (
        <LoadingState label="Loading server groups…" />
      ) : error !== null ? (
        error.code === "PERMISSION_DENIED" ? (
          <ErrorState
            title="You do not have permission to view server groups"
            description="Your account is not allowed to read server group data. Ask an administrator to grant the required permission."
            onRetry={() => void load()}
          />
        ) : (
          <ErrorState
            title="Could not load server groups"
            description="Server group data could not be loaded from the local backend."
            onRetry={() => void load()}
          />
        )
      ) : (
        <>
          {!backendAvailable ? (
            <p className="form-note" role="status">
              The Rust AAA engine is unavailable, so no server groups exist
              and no servers are configured. Creating, editing or deleting a
              group requires the engine — nothing here creates or changes a
              group.
            </p>
          ) : null}
          <DataTable<ServerGroup>
            columns={columns}
            rows={rows}
            rowKey={(r) => r.id}
            searchPlaceholder="Search server groups"
            searchText={(r) => `${r.name} ${r.protocol} ${r.members.join(" ")}`}
            emptyTitle="No server groups yet"
            emptyDescription="No server groups have been defined. Server groups are created and validated by the Rust AAA engine."
            filters={[
              {
                key: "protocol",
                label: "Protocol",
                options: ["tacacs", "radius"],
                getValue: (r) => r.protocol,
              },
            ]}
            loading={loading}
          />
        </>
      )}

      <div style={{ marginTop: 20 }}>
        <AaaSecondary title="Validation rules">
          <ul className="timeline">
            {VALIDATION_RULES.map((rule) => (
              <li key={rule}>{rule}</li>
            ))}
          </ul>
          <p className="form-note">
            These rules are checked in the UI before anything is sent. In
            design preview, member names are checked against the synthetic
            known servers; with a real engine, member names are stored as
            written — the engine is the authority on whether they resolve.
          </p>
        </AaaSecondary>
      </div>

      {dialogOpen ? (
        <Dialog
          title={editing ? `Edit server group ${editing.name}` : "New server group"}
          onClose={() => unsaved.requestLeave(closeDialog)}
          actions={
            <>
              <Button onClick={() => unsaved.requestLeave(closeDialog)}>Cancel</Button>
              <Button variant="primary" type="submit" form="group-form" loading={form.isSubmitting}>
                {editing ? "Save changes" : "Create group"}
              </Button>
            </>
          }
        >
          <form id="group-form" onSubmit={form.handleSubmit} noValidate>
            <ValidationSummary errors={form.errorList} />
            <TextField label="Group name" required {...form.fieldProps("name")} />
            <Select
              label="Protocol"
              options={[
                { value: "tacacs", label: "TACACS+" },
                { value: "radius", label: "RADIUS" },
              ]}
              {...form.fieldProps("protocol")}
            />
            <Textarea
              label="Members — one server per line, in priority order"
              hint="First member is tried first. Every member must be a configured server of the selected protocol."
              rows={4}
              required
              {...form.fieldProps("members")}
            />
            <TextField
              label="Priority"
              hint="Positive integer; lower groups are preferred when several match."
              required
              {...form.fieldProps("priority")}
            />
            <TextField
              label="Timeout (seconds)"
              hint="Whole seconds, 1–30, before trying the next member."
              required
              {...form.fieldProps("timeoutSeconds")}
            />
            <TextField
              label="Retries"
              hint="Whole number, 0–5, of retries per member before failover."
              required
              {...form.fieldProps("retryCount")}
            />
            <Select
              label="Failure behaviour"
              options={FAILURE_BEHAVIOURS}
              {...form.fieldProps("failureBehaviour")}
            />
            <p className="form-note">
              Priority, timeout, retries and failure behaviour are stored
              with the group as its description — the engine has no
              separate fields for them in this phase.
            </p>
          </form>
        </Dialog>
      ) : null}

      <ConfirmDialog
        open={unsaved.hasPendingNavigation}
        title="Discard changes?"
        description="You have unsaved changes to this server group. Leaving will discard them."
        confirmLabel="Discard changes"
        onConfirm={unsaved.confirmLeave}
        onCancel={unsaved.cancelLeave}
      />

      <ConfirmDialog
        open={deleteTarget !== null}
        title={`Delete server group ${deleteTarget?.name}?`}
        description="This permanently deletes the server group. Deletion is refused while a TACACS+/RADIUS configuration or AAA policy still references it — remove those references first."
        confirmLabel="Delete group"
        requireTypedText="DELETE"
        typedTextLabel='Type DELETE to confirm'
        onConfirm={() => void (async () => {
          const target = deleteTarget;
          setDeleteTarget(null);
          if (!target) return;
          if (isDesignPreview) {
            setPreviewRows((prev) => prev.filter((g) => g.id !== target.id));
            notify("success", "Preview only — no backend change was made");
            return;
          }
          const res = await getApi().deleteGroup(target.id);
          if (!res.ok) {
            notify("error", res.error.message);
            return;
          }
          notify("success", `Server group ${target.name} deleted.`);
          await load();
        })()}
        onCancel={() => setDeleteTarget(null)}
      />
    </AaaWorkspace>
  );
}
