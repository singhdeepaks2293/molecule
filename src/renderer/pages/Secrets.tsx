import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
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
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import {
  combineValidators,
  minLength,
  required,
  useForm,
  useUnsavedChanges,
} from "../lib/forms";
import type { ApiError, SecretRef } from "../../shared/ipc";
import {
  SecretsSecondary,
  SecretsStaleBanner,
  SecretsWorkspace,
  safeSecretError,
  useSecretsLoad,
} from "./SecretsWorkspace";

const SECRET_TYPES = [
  "TACACS+ shared secret",
  "RADIUS shared secret",
  "API token",
  "Device credential",
];

const PREVIEW_SECRETS: SecretRef[] = [
  {
    id: "secret-pv-0001",
    name: "preview-tacacs-shared",
    kind: "TACACS+ shared secret",
    reference: "secret:tacacs/clients",
    createdBy: "preview-admin",
    createdAt: "2026-11-02T08:00:00Z",
    updatedAt: "2026-11-27T10:15:00Z",
  },
  {
    id: "secret-pv-0002",
    name: "preview-radius-shared",
    kind: "RADIUS shared secret",
    reference: "secret:radius/clients",
    createdBy: "preview-admin",
    createdAt: "2026-11-02T08:00:00Z",
    updatedAt: "2026-11-20T09:00:00Z",
  },
  {
    id: "secret-pv-0003",
    name: "preview-api-token",
    kind: "API token",
    reference: "automation:preview-automation-1",
    createdBy: "preview-admin",
    createdAt: "2026-11-05T08:00:00Z",
    updatedAt: "2026-11-15T14:30:00Z",
  },
  {
    id: "secret-pv-0004",
    name: "preview-device-cred-01",
    kind: "Device credential",
    reference: "device:preview-switch-01",
    createdBy: "preview-admin",
    createdAt: "2026-11-10T08:00:00Z",
    updatedAt: "2026-11-10T08:00:00Z",
  },
  {
    id: "secret-pv-0005",
    name: "preview-device-cred-02",
    kind: "Device credential",
    reference: "device:preview-router-01",
    createdBy: "preview-admin",
    createdAt: "2026-11-10T08:00:00Z",
    updatedAt: "2026-11-10T08:00:00Z",
  },
  {
    id: "secret-pv-0006",
    name: "preview-old-api-token",
    kind: "API token",
    reference: "automation:preview-old-job",
    createdBy: "preview-admin",
    createdAt: "2026-10-01T08:00:00Z",
    updatedAt: "2026-10-01T12:00:00Z",
  },
];

function formatDate(value: string | null | undefined): string {
  if (!value) return "Not recorded";
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? "Unknown date" : date.toLocaleString();
}

type SecretFormValues = {
  name: string;
  type: string;
  value: string;
  /** Where the secret is used — stored as the engine `reference`. */
  reference: string;
};

function SecretForm({
  title,
  initial,
  rotate = false,
  onClose,
  onSubmit,
}: {
  title: string;
  initial: SecretFormValues;
  /** Rotation replaces the value only; metadata is read-only. */
  rotate?: boolean;
  onClose: () => void;
  onSubmit: (values: SecretFormValues) => void;
}) {
  const form = useForm<SecretFormValues>({
    initialValues: initial,
    fields: {
      name: { label: "Reference name", id: "secret-name" },
      type: { label: "Type", id: "secret-type" },
      value: { label: "Secret value", id: "secret-value" },
      reference: { label: "Reference", id: "secret-reference" },
    },
    validators: {
      name: combineValidators(
        required(),
        minLength(3, "Reference name must be at least 3 characters."),
      ),
      value: combineValidators(
        required(),
        minLength(8, "Secret value must be at least 8 characters."),
      ),
    },
    onSubmit,
  });
  const unsaved = useUnsavedChanges(form.dirty);
  const requestClose = () => unsaved.requestLeave(onClose);

  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <TextField label="Reference name" required disabled={rotate} hint={rotate ? "Rotation replaces the value only — the name does not change." : undefined} {...form.fieldProps("name")} />
        <Select label="Type" required disabled={rotate} options={SECRET_TYPES} {...form.fieldProps("type")} />
        <TextField
          label={rotate ? "Replacement secret value" : "Secret value"}
          type="password"
          hint="Write-only: the value is sent to the engine once and cleared. It is never displayed or read back again — there is no reveal."
          required
          {...form.fieldProps("value")}
        />
        <TextField
          label="Reference (optional)"
          disabled={rotate}
          hint={rotate ? "Rotation replaces the value only — the reference does not change." : "Where this secret is used, for example a service or device client."}
          {...form.fieldProps("reference")}
        />
        <p className="form-note">
          {isDesignPreview
            ? "Design preview: saving adds the reference metadata to the preview rows only. The value is cleared immediately and never shown."
            : "Saving creates a real secret reference in the AAA engine. The value is stored by the engine and never shown again."}
        </p>
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={requestClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            {title}
          </Button>
        </div>
      </form>
      <ConfirmDialog
        open={unsaved.hasPendingNavigation}
        title="Discard changes?"
        description="You have unsaved changes. Closing will discard them, and the secret value will be cleared."
        confirmLabel="Discard changes"
        onConfirm={unsaved.confirmLeave}
        onCancel={unsaved.cancelLeave}
      />
    </>
  );
}

export function SecretsPage() {
  const { notify } = useToast();
  const [previewRows, setPreviewRows] = useState<SecretRef[]>(
    isDesignPreview ? PREVIEW_SECRETS : [],
  );
  const [realRows, setRealRows] = useState<SecretRef[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [backendAvailable, setBackendAvailable] = useState<boolean | null>(null);
  const secretsLoad = useSecretsLoad();
  const [selectedKeys, setSelectedKeys] = useState<string[]>([]);
  const [createOpen, setCreateOpen] = useState(false);
  const [rotateTarget, setRotateTarget] = useState<SecretRef | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<
    SecretRef | SecretRef[] | null
  >(null);

  /** Backend-driven permission: the engine enforces `secret:reference:manage`. */
  const canManage = isDesignPreview || hasPermission("secret:reference:manage");

  const load = useCallback(async () => {
    const ticket = secretsLoad.begin();
    setLoading(true);
    const api = getApi();
    const [statusRes, secretsRes] = await Promise.all([
      api.getStatus(),
      api.listSecrets(),
    ]);
    if (!secretsLoad.isCurrent(ticket)) return;
    // Status and references are independent sources: a status
    // failure never blanks references, and vice versa.
    if (statusRes.ok) setBackendAvailable(statusRes.data.backendAvailable);
    if (!secretsRes.ok) {
      // Failed refresh keeps last-good references labelled
      // stale; only a failed first load is unavailable.
      if (!secretsLoad.fail(ticket)) setError(secretsRes.error);
    } else if (secretsLoad.succeed(ticket)) {
      setError(null);
      setRealRows(secretsRes.data);
    }
    setLoading(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const rows = isDesignPreview ? previewRows : realRows;

  const submitCreate = async (values: SecretFormValues) => {
    // Secret material is never kept after submission: the form is reset
    // (clearing the value) on every path below.
    if (isDesignPreview) {
      setPreviewRows((prev) => [
        ...prev,
        {
          id: `secret-pv-${String(prev.length + 1).padStart(4, "0")}`,
          name: values.name,
          kind: values.type,
          reference: values.reference || "",
          createdBy: "preview-admin",
          createdAt: new Date().toISOString(),
          updatedAt: new Date().toISOString(),
        },
      ]);
      notify("success", "Preview only — no backend change was made");
      setCreateOpen(false);
      return;
    }
    const res = await getApi().createSecret({
      name: values.name,
      kind: values.type,
      reference: values.reference || undefined,
      value: values.value,
    });
    setCreateOpen(false);
    if (!res.ok) {
      notify("error", safeSecretError(res.error));
      return;
    }
    notify("success", `Secret reference ${res.data.name} created. The value is stored by the engine and never shown again.`);
    await load();
  };

  const submitRotate = async (_values: SecretFormValues) => {
    // The new value is cleared on every path; only metadata changes.
    if (!rotateTarget) return;
    if (isDesignPreview) {
      setPreviewRows((prev) =>
        prev.map((r) =>
          r.id === rotateTarget.id
            ? { ...r, updatedAt: new Date().toISOString() }
            : r,
        ),
      );
      notify("success", "Preview only — no backend change was made");
      setRotateTarget(null);
      return;
    }
    const res = await getApi().rotateSecret({
      id: rotateTarget.id,
      value: _values.value,
    });
    setRotateTarget(null);
    if (!res.ok) {
      notify("error", safeSecretError(res.error));
      return;
    }
    notify("success", `Secret ${rotateTarget.name} rotated. The old value stops working immediately.`);
    await load();
  };

  const runDelete = async () => {
    if (!deleteTarget) return;
    const ids = Array.isArray(deleteTarget)
      ? deleteTarget.map((r) => r.id)
      : [deleteTarget.id];
    if (isDesignPreview) {
      setPreviewRows((prev) => prev.filter((r) => !ids.includes(r.id)));
      setSelectedKeys([]);
      notify("success", "Preview only — no backend change was made");
      setDeleteTarget(null);
      return;
    }
    const api = getApi();
    for (const id of ids) {
      const res = await api.deleteSecret(id);
      if (!res.ok) {
        notify("error", `${safeSecretError(res.error)} Some selected references may already have been deleted — the list has been refreshed.`);
        setDeleteTarget(null);
        setSelectedKeys([]);
        await load();
        return;
      }
    }
    setSelectedKeys([]);
    notify("success", ids.length > 1 ? `${ids.length} secret references deleted.` : "Secret reference deleted.");
    setDeleteTarget(null);
    await load();
  };

  const deleteDescription = (): string => {
    if (!deleteTarget) return "";
    if (Array.isArray(deleteTarget)) {
      return `Delete ${deleteTarget.length} selected secret reference(s)? The secret material is removed from the engine's store and can no longer be used. This cannot be undone.`;
    }
    return `Delete the secret reference ${deleteTarget.name}? The secret material is removed from the engine's store and can no longer be used. This cannot be undone.`;
  };

  const columns: Column<SecretRef>[] = [
    {
      key: "name",
      header: "Name",
      sortable: true,
      sortValue: (r) => r.name,
      render: (r) => <span className="mono">{r.name}</span>,
    },
    { key: "type", header: "Type", render: (r) => r.kind || "Unknown type" },
    {
      key: "reference",
      header: "Reference",
      render: (r) => (r.reference ? <span className="mono">{r.reference}</span> : "—"),
    },
    {
      key: "createdBy",
      header: "Created by",
      hideable: true,
      render: (r) => r.createdBy || "Not recorded",
    },
    {
      key: "updated",
      header: "Updated",
      sortable: true,
      sortValue: (r) => r.updatedAt ?? "",
      render: (r) => formatDate(r.updatedAt),
    },
    {
      key: "actions",
      header: "Actions",
      render: (r) => (
        <>
          <Button disabled={!canManage} title={canManage ? undefined : "Requires the secret:reference:manage permission."} onClick={() => setRotateTarget(r)}>
            Rotate
          </Button>{" "}
          <Button
            variant="danger"
            disabled={!canManage}
            title={canManage ? undefined : "Requires the secret:reference:manage permission."}
            onClick={() => setDeleteTarget(r)}
          >
            Delete
          </Button>
        </>
      ),
    },
  ];

  return (
    <SecretsWorkspace>
      <PageHeader drawingNo="MOL-SC-001"
        title="Secrets"
        description="References to vault secrets (envelope-encrypted; KEK in the OS credential store when available, otherwise a 0600 key file in degraded mode — see Vault). Secret values are never displayed."
        actions={
          <>
          <Button onClick={() => void load()} loading={loading && secretsLoad.hasLoaded}>
            Refresh
          </Button>{" "}
          <Button
            variant="primary"
            disabled={!canManage}
            title={canManage ? undefined : "Requires the secret:reference:manage permission."}
            onClick={() => setCreateOpen(true)}
          >
            New secret reference
          </Button>
          </>
        }
      />
      <SecretsStaleBanner staleSince={secretsLoad.staleSince} />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <SecretsSecondary title="References, metadata, and material">
        <Card title="References, metadata, and material">
          <p style={{ marginTop: 0, lineHeight: 1.6 }}>
            A <strong>secret reference</strong> is a name that points at secret
            material held outside the UI — the vault key store is
            preferred. <strong>Metadata</strong> (name, type, reference,
            created by, updated) is what this screen shows. <strong>Material</strong> (the
            actual secret value) is never displayed, never stored in the UI,
            and is cleared from memory immediately after submission.
          </p>
        </Card>
      </SecretsSecondary>
      {loading && !secretsLoad.hasLoaded ? (
        <>
          <LoadingState label="Loading secret references…" />
          <Skeleton lines={4} label="Loading secret references" />
        </>
      ) : error && !secretsLoad.hasLoaded ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view secrets"
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "Secrets are unavailable"
                : "Could not load secret references"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account is not allowed to list secret references. Ask an administrator for access."
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "Secret references could not be loaded because the AAA engine is unavailable. It may have stopped — use Restart engine on the Service Health page and try again."
                : "Secret references could not be loaded."
          }
          details={safeSecretError(error)}
          onRetry={() => void load()}
        />
      ) : (
        <>
          {!isDesignPreview && backendAvailable === false ? (
            <p className="form-note" role="note">
              The Rust AAA engine is unavailable, so no secret references
              exist yet. Install and configure the engine to create and store
              secrets with the vault; you can check service
              status on the Health page.
            </p>
          ) : null}
          <DataTable<SecretRef>
            columns={columns}
            rows={rows}
            rowKey={(r) => r.id}
            searchPlaceholder="Search secret references"
            searchText={(r) => `${r.name} ${r.kind} ${r.reference ?? ""}`}
            emptyTitle="No secret references yet"
            emptyDescription="No secret references have been created. Secrets are created and stored by the Rust engine vault (envelope encryption; degraded file-backed mode is shown honestly in Vault)."
            filters={[
              {
                key: "type",
                label: "Type",
                options: SECRET_TYPES,
                getValue: (r) => r.kind,
              },
            ]}
            selectable
            selectedKeys={selectedKeys}
            onSelectionChange={setSelectedKeys}
            selectionActions={
              <Button
                variant="danger"
                disabled={!canManage || selectedKeys.length === 0}
                title={canManage ? undefined : "Requires the secret:reference:manage permission."}
                onClick={() =>
                  setDeleteTarget(
                    rows.filter((r) => selectedKeys.includes(r.id)),
                  )
                }
              >
                Delete selected
              </Button>
            }
            loading={false}
          />
        </>
      )}
      {createOpen ? (
        <Dialog
          title="New secret reference"
          onClose={() => setCreateOpen(false)}
          size="large"
        >
          <SecretForm
            key="create"
            title="Create reference"
            initial={{ name: "", type: SECRET_TYPES[0], value: "", reference: "" }}
            onClose={() => setCreateOpen(false)}
            onSubmit={submitCreate}
          />
        </Dialog>
      ) : null}
      {rotateTarget ? (
        <Dialog
          title={`Rotate ${rotateTarget.name}`}
          onClose={() => setRotateTarget(null)}
          size="large"
        >
          <SecretForm
            key={`rotate-${rotateTarget.id}`}
            rotate
            title="Rotate secret"
            initial={{
              name: rotateTarget.name,
              type: rotateTarget.kind,
              value: "",
              reference: rotateTarget.reference ?? "",
            }}
            onClose={() => setRotateTarget(null)}
            onSubmit={(values) => void submitRotate(values)}
          />
        </Dialog>
      ) : null}
      <ConfirmDialog
        open={deleteTarget !== null}
        title="Delete secret reference?"
        description={deleteDescription()}
        confirmLabel="Delete"
        onConfirm={() => void runDelete()}
        onCancel={() => setDeleteTarget(null)}
      />
    </SecretsWorkspace>
  );
}
