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
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { AaaWorkspace } from "./AaaWorkspace";
import { useToast } from "../lib/toast";
import {
  combineValidators,
  matchesPattern,
  required,
  useForm,
  useUnsavedChanges,
} from "../lib/forms";
import type { AaaClient, AddClientResponse, ApiError, ApiResult } from "../../shared/ipc";

/**
 * Device clients (spec §14): network devices (NAS clients) allowed to
 * send TACACS+ or RADIUS requests to Molecule's protocol services.
 * Clients are registered with the engine (`aaa.tacacs.*` /
 * `aaa.radius.*`). The engine returns a shared secret exactly once —
 * at creation, or a freshly generated one at rotation — and never
 * again: the page shows it once in a dialog and then forgets it. The
 * protocol servers themselves are NOT implemented in Phase C — this
 * page is the client registry only.
 */
type DeviceClient = AaaClient & {
  /** Protocol derived from the engine's `service` field. */
  protocol: "tacacs" | "radius";
  lastRequestAt?: string | null;
};

function toDeviceClient(client: AaaClient): DeviceClient {
  return { ...client, protocol: client.service };
}

/**
 * Design-preview-only client rows, for demonstrating table search, sort,
 * filters, column visibility and selection. Synthetic data, used ONLY
 * when VITE_DESIGN_PREVIEW=1. Secret references are references only —
 * no passwords or secrets appear here.
 */
const PREVIEW_CLIENTS: DeviceClient[] = [
  { id: "preview-client-1", name: "preview-sw-access-01", address: "10.0.1.11", service: "tacacs", protocol: "tacacs", enabled: true, secretConfigured: true, createdAt: "2026-11-30T09:00:00Z", updatedAt: "2026-11-30T09:00:00Z", lastRequestAt: "2026-12-01T00:41:02.000Z" },
  { id: "preview-client-2", name: "preview-rtr-edge-01", address: "10.0.0.1", service: "tacacs", protocol: "tacacs", enabled: true, secretConfigured: true, createdAt: "2026-11-30T09:00:00Z", updatedAt: "2026-11-30T09:00:00Z", lastRequestAt: "2026-12-01T00:38:19.000Z" },
  { id: "preview-client-3", name: "preview-ap-floor1-01", address: "10.0.2.21", service: "radius", protocol: "radius", enabled: true, secretConfigured: true, createdAt: "2026-11-30T09:00:00Z", updatedAt: "2026-11-30T09:00:00Z", lastRequestAt: "2026-12-01T00:40:47.000Z" },
  { id: "preview-client-4", name: "preview-vpn-gw-01", address: "10.0.0.5", service: "radius", protocol: "radius", enabled: true, secretConfigured: true, createdAt: "2026-11-30T09:00:00Z", updatedAt: "2026-11-30T09:00:00Z", lastRequestAt: "2026-12-01T00:35:11.000Z" },
  { id: "preview-client-5", name: "preview-sw-access-02", address: "10.0.1.12", service: "radius", protocol: "radius", enabled: false, secretConfigured: false, createdAt: "2026-11-30T09:00:00Z", updatedAt: "2026-11-30T09:00:00Z", lastRequestAt: null },
  { id: "preview-client-6", name: "preview-fw-dmz-01", address: "10.0.3.1", service: "tacacs", protocol: "tacacs", enabled: true, secretConfigured: true, createdAt: "2026-11-30T09:00:00Z", updatedAt: "2026-11-30T09:00:00Z", lastRequestAt: "2026-12-01T00:29:03.000Z" },
];

const IPV4_PATTERN =
  /^(?:(?:25[0-5]|2[0-4][0-9]|[01]?[0-9][0-9]?)\.){3}(?:25[0-5]|2[0-4][0-9]|[01]?[0-9][0-9]?)$/;
const HOSTNAME_PATTERN =
  /^[a-zA-Z0-9](?:[a-zA-Z0-9-]*[a-zA-Z0-9])?(?:\.[a-zA-Z0-9](?:[a-zA-Z0-9-]*[a-zA-Z0-9])?)*$/;

/**
 * A-D4: a dotted-numeric string must be a valid IPv4 address — the
 * old combined pattern let the hostname alternative swallow
 * `999.999.999.999`. Anything made only of digits and dots is held
 * to the IPv4 rule; other values must be a valid hostname.
 */
const validateClientAddress = (value: string): string | undefined => {
  if (value === "") return undefined;
  if (/^[0-9.]+$/.test(value)) {
    return IPV4_PATTERN.test(value)
      ? undefined
      : "Enter a valid IP address or hostname.";
  }
  return HOSTNAME_PATTERN.test(value)
    ? undefined
    : "Enter a valid IP address or hostname.";
};

export function DeviceClientsPage() {
  const { notify } = useToast();
  const [backendAvailable, setBackendAvailable] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [editing, setEditing] = useState<DeviceClient | null>(null);
  const [disableTarget, setDisableTarget] = useState<DeviceClient | null>(null);
  const [disableTargets, setDisableTargets] = useState<DeviceClient[]>([]);
  const [rotateTarget, setRotateTarget] = useState<DeviceClient | null>(null);
  const [selectedKeys, setSelectedKeys] = useState<string[]>([]);
  /** A secret returned exactly once (add / rotate). Shown once in a
   *  dialog, then forgotten — never stored in the table or logs. */
  const [shownSecret, setShownSecret] = useState<{ name: string; secret: string } | null>(null);

  const [realRows, setRealRows] = useState<DeviceClient[]>([]);
  const [previewRows, setPreviewRows] = useState<DeviceClient[]>(
    isDesignPreview ? PREVIEW_CLIENTS : [],
  );

  /** Backend-driven permission: the engine enforces `service:admin`. */
  const canManage = isDesignPreview || hasPermission("service:admin");

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, tacacsRes, radiusRes] = await Promise.all([
      api.getStatus(),
      api.listTacacsClients(),
      api.listRadiusClients(),
    ]);
    if (!statusRes.ok) {
      setError(statusRes.error);
    } else {
      setBackendAvailable(statusRes.data.backendAvailable);
      if (!tacacsRes.ok) setError(tacacsRes.error);
      else if (!radiusRes.ok) setError(radiusRes.error);
      else setRealRows([...tacacsRes.data, ...radiusRes.data].map(toDeviceClient));
    }
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const form = useForm({
    initialValues: { name: "", address: "", protocol: "tacacs", secret: "" },
    fields: {
      name: { label: "Client name", id: "client-name" },
      address: { label: "Address", id: "client-address" },
      protocol: { label: "Protocol", id: "client-protocol" },
      secret: { label: "Shared secret", id: "client-secret" },
    },
    validators: {
      name: combineValidators(required(), matchesPattern(/^[A-Za-z0-9][A-Za-z0-9._-]*$/, "Use letters, digits, dots, hyphens or underscores.")),
      address: combineValidators(required(), validateClientAddress),
      // No validator: the secret is optional at creation (the engine
      // generates one and returns it once) and never edited here —
      // use Rotate secret for that.
    },
    onSubmit: async (values) => {
      const protocol = values.protocol as "tacacs" | "radius";
      if (isDesignPreview) {
        // The secret value is never stored or displayed again: clear it
        // on submit.
        form.resetForm();
        setDialogOpen(false);
        setEditing(null);
        notify("success", "Preview only — no backend change was made");
        return;
      }
      const api = getApi();
      let res: ApiResult<AaaClient> | ApiResult<AddClientResponse>;
      let createdSecret: string | undefined;
      if (editing) {
        res =
          protocol === "tacacs"
            ? await api.updateTacacsClient({ id: editing.id, name: values.name, address: values.address })
            : await api.updateRadiusClient({ id: editing.id, name: values.name, address: values.address });
      } else {
        const addRes =
          protocol === "tacacs"
            ? await api.addTacacsClient({ name: values.name, address: values.address, protocol, sharedSecret: values.secret.trim() || undefined })
            : await api.addRadiusClient({ name: values.name, address: values.address, protocol, sharedSecret: values.secret.trim() || undefined });
        res = addRes;
        // The engine returns the secret exactly once, at creation.
        if (addRes.ok) createdSecret = addRes.data.secret;
      }
      // The secret value is never stored or displayed again: clear it
      // on submit, whatever the outcome.
      form.resetForm();
      setDialogOpen(false);
      setEditing(null);
      if (!res.ok) {
        notify("error", res.error.message);
        return;
      }
      if (createdSecret) {
        setShownSecret({ name: res.data.name, secret: createdSecret });
      }
      notify("success", editing ? `Client ${res.data.name} updated.` : `Client ${res.data.name} added.`);
      await load();
    },
  });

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

  const openEdit = (client: DeviceClient) => {
    form.setValues({
      name: client.name,
      address: client.address,
      protocol: client.protocol,
      secret: "",
    });
    setEditing(client);
    setDialogOpen(true);
  };

  const rows = isDesignPreview ? previewRows : realRows;

  const columns: Column<DeviceClient>[] = [
    { key: "name", header: "Client", sortable: true, sortValue: (r) => r.name, render: (r) => <span className="mono">{r.name}</span> },
    { key: "address", header: "Address", render: (r) => <span className="mono">{r.address}</span>, sortable: true, sortValue: (r) => r.address },
    { key: "protocol", header: "Protocol", render: (r) => r.protocol.toUpperCase() },
    { key: "secretConfigured", header: "Shared secret", hideable: true, render: (r) => (r.secretConfigured ? "Configured (write-only)" : "Not configured") },
    {
      key: "status",
      header: "Status",
      render: (r) => (
        <Badge tone={r.enabled ? "ok" : "muted"}>{r.enabled ? "enabled" : "disabled"}</Badge>
      ),
    },
    { key: "created", header: "Created", hideable: true, render: (r) => new Date(r.createdAt).toLocaleString(), sortable: true, sortValue: (r) => r.createdAt },
    {
      key: "actions",
      header: "Actions",
      render: (r) => (
        <>
          <Button disabled={!canManage} title={canManage ? undefined : "Requires the service:admin permission."} onClick={() => openEdit(r)}>Edit</Button>{" "}
          <Button disabled={!canManage} title={canManage ? undefined : "Requires the service:admin permission."} onClick={() => setRotateTarget(r)}>Rotate secret</Button>{" "}
          <Button
            variant={r.enabled ? "danger" : "secondary"}
            disabled={!canManage}
            title={canManage ? undefined : "Requires the service:admin permission."}
            onClick={() => setDisableTarget(r)}
          >
            {r.enabled ? "Disable" : "Enable"}
          </Button>
        </>
      ),
    },
  ];

  return (
    <AaaWorkspace active="clients">
      <PageHeader drawingNo="MOL-DC-001"
        title="Device clients"
        description="Network devices (NAS clients) allowed to send TACACS+ or RADIUS requests to Molecule's protocol services."
        actions={
          <>
            <Button onClick={() => void load()}>Refresh</Button>{" "}
            <Button variant="primary" disabled={!canManage} title={canManage ? undefined : "Requires the service:admin permission."} onClick={openAdd}>Add client</Button>
          </>
        }
      />
      {isDesignPreview ? (
        <div className="preview-banner" role="note">
          Design preview data — not real operational data
        </div>
      ) : null}
      {loading ? (
        <LoadingState label="Loading device clients…" />
      ) : error !== null ? (
        error.code === "PERMISSION_DENIED" ? (
          <ErrorState
            title="You do not have permission to view device clients"
            description="Your account is not allowed to read device client data. Ask an administrator to grant the required permission."
            onRetry={() => void load()}
          />
        ) : (
          <ErrorState
            title="Could not load device clients"
            description="Device client data could not be loaded from the local backend."
            onRetry={() => void load()}
          />
        )
      ) : (
        <>
          {!backendAvailable ? (
            <p className="form-note" role="status">
              The Rust AAA engine is unavailable, so no clients are
              registered. Client registration, secret rotation and
              enable/disable all require the engine — nothing here creates or
              changes a client.
            </p>
          ) : null}
          <DataTable<DeviceClient>
            columns={columns}
            rows={rows}
            rowKey={(r) => r.id}
            searchPlaceholder="Search clients"
            searchText={(r) => `${r.name} ${r.address} ${r.protocol}`}
            emptyTitle="No device clients yet"
            emptyDescription="No devices have been registered as TACACS+ or RADIUS clients. Clients are registered by the Rust AAA engine."
            filters={[
              {
                key: "protocol",
                label: "Protocol",
                options: ["tacacs", "radius"],
                getValue: (r) => r.protocol,
              },
              {
                key: "status",
                label: "Status",
                options: ["enabled", "disabled"],
                getValue: (r) => (r.enabled ? "enabled" : "disabled"),
              },
            ]}
            selectable
            selectedKeys={selectedKeys}
            onSelectionChange={setSelectedKeys}
            selectionActions={
              <Button
                variant="danger"
                disabled={!canManage}
                onClick={() => {
                  const targets = rows.filter((r) => selectedKeys.includes(r.id));
                  if (targets.length === 0) return;
                  setDisableTargets(targets);
                  setDisableTarget(targets[0]);
                }}
              >
                Disable selected
              </Button>
            }
            loading={loading}
          />
        </>
      )}

      {dialogOpen ? (
        <Dialog
          title={editing ? `Edit client ${editing.name}` : "Add device client"}
          onClose={() => unsaved.requestLeave(closeDialog)}
          actions={
            <>
              <Button onClick={() => unsaved.requestLeave(closeDialog)}>Cancel</Button>
              <Button variant="primary" type="submit" form="client-form" loading={form.isSubmitting}>
                {editing ? "Save changes" : "Add client"}
              </Button>
            </>
          }
        >
          <form id="client-form" onSubmit={form.handleSubmit} noValidate>
            <ValidationSummary errors={form.errorList} />
            <TextField label="Client name" required {...form.fieldProps("name")} />
            <TextField
              label="Address"
              hint="IP address or hostname of the device"
              required
              {...form.fieldProps("address")}
            />
            <Select
              label="Protocol"
              options={[
                { value: "tacacs", label: "TACACS+" },
                { value: "radius", label: "RADIUS" },
              ]}
              {...form.fieldProps("protocol")}
            />
            {editing ? null : (
              <TextField
                label="Shared secret (optional)"
                type="password"
                hint="Write-only: leave blank and the engine generates one and shows it exactly once. A secret you enter here is never displayed, listed or read back again."
                {...form.fieldProps("secret")}
              />
            )}
            <p className="form-note">
              {isDesignPreview
                ? "Design preview: saving updates the preview rows only. No backend change is made."
                : "The shared secret is stored by the engine and never displayed again, except once when it is created or rotated."}
            </p>
          </form>
        </Dialog>
      ) : null}

      <ConfirmDialog
        open={unsaved.hasPendingNavigation}
        title="Discard changes?"
        description="You have unsaved changes to this client. Leaving will discard them."
        confirmLabel="Discard changes"
        onConfirm={unsaved.confirmLeave}
        onCancel={unsaved.cancelLeave}
      />

      <ConfirmDialog
        open={disableTarget !== null}
        title={
          disableTarget?.enabled
            ? `Disable client ${disableTarget?.name}?`
            : `Enable client ${disableTarget?.name}?`
        }
        description={
          disableTarget?.enabled
            ? "The client will be disabled in the registry. The protocol servers are not implemented, so no live authentication is running either way."
            : "The client will be enabled in the registry — configured only: the protocol servers are not implemented, so nothing starts listening."
        }
        confirmLabel={disableTarget?.enabled ? "Disable client" : "Enable client"}
        onConfirm={() => void (async () => {
          const targets = disableTargets.length > 0 ? disableTargets : disableTarget ? [disableTarget] : [];
          setDisableTarget(null);
          setDisableTargets([]);
          setSelectedKeys([]);
          if (isDesignPreview) {
            setPreviewRows((prev) =>
              prev.map((c) =>
                targets.some((t) => t.id === c.id)
                  ? { ...c, enabled: !(disableTarget?.enabled ?? true) }
                  : c,
              ),
            );
            notify("success", "Preview only — no backend change was made");
            return;
          }
          const api = getApi();
          for (const target of targets) {
            const res = target.enabled
              ? target.protocol === "tacacs"
                ? await api.disableTacacsClient(target.id)
                : await api.disableRadiusClient(target.id)
              : target.protocol === "tacacs"
                ? await api.updateTacacsClient({ id: target.id, enabled: true })
                : await api.updateRadiusClient({ id: target.id, enabled: true });
            if (!res.ok) {
              notify("error", res.error.message);
              return;
            }
          }
          notify("success", targets.length > 1 ? `${targets.length} clients updated.` : `Client ${targets[0]?.name ?? ""} updated.`);
          await load();
        })()}
        onCancel={() => {
          setDisableTarget(null);
          setDisableTargets([]);
        }}
      />

      {rotateTarget !== null ? (
        <Dialog
          title={`Rotate secret for ${rotateTarget.name}?`}
          onClose={() => setRotateTarget(null)}
          actions={
            <>
              <Button onClick={() => setRotateTarget(null)}>Cancel</Button>
              <Button
                variant="primary"
                onClick={() => void (async () => {
                  const target = rotateTarget;
                  setRotateTarget(null);
                  if (isDesignPreview) {
                    notify("success", "Preview only — no backend change was made");
                    return;
                  }
                  const api = getApi();
                  // The engine generates the new secret itself and
                  // returns it exactly once.
                  const res =
                    target.protocol === "tacacs"
                      ? await api.rotateTacacsClientSecret(target.id)
                      : await api.rotateRadiusClientSecret(target.id);
                  if (!res.ok) {
                    notify("error", res.error.message);
                    return;
                  }
                  setShownSecret({ name: target.name, secret: res.data.secret });
                  notify("success", `Shared secret rotated for ${target.name}. The old secret stops working immediately.`);
                  await load();
                })()}
              >
                Rotate secret
              </Button>
            </>
          }
        >
          <p className="form-note" style={{ marginTop: 0 }}>
            Rotating the secret replaces the stored shared secret with a
            new one generated by the engine. The old secret stops working
            immediately, so the device must be updated with the new one.
            The new secret is shown once, right after rotation, and never
            again.
          </p>
        </Dialog>
      ) : null}

      {shownSecret ? (
        <Dialog
          title={`Shared secret for ${shownSecret.name}`}
          onClose={() => setShownSecret(null)}
          actions={
            <Button variant="primary" onClick={() => setShownSecret(null)}>
              I have saved it
            </Button>
          }
        >
          <p className="form-note" role="status" style={{ marginTop: 0 }}>
            This secret is shown once, now only. Save it on the device —
            it can never be shown again.
          </p>
          <p>
            <span className="mono" style={{ wordBreak: "break-all" }}>{shownSecret.secret}</span>
          </p>
        </Dialog>
      ) : null}
    </AaaWorkspace>
  );
}
