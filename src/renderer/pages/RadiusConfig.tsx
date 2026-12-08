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
import { ErrorState, LoadingState } from "../components/feedback";
import { getApi, hasPermission, isDesignPreview, PREVIEW_RADIUS_CONFIG } from "../lib/api";
import { AaaSecondary, AaaWorkspace } from "./AaaWorkspace";
import { useToast } from "../lib/toast";
import {
  combineValidators,
  matchesPattern,
  required,
  useForm,
  useNavGuard,
  useUnsavedChanges,
  type Validator,
} from "../lib/forms";
import type { ApiError, RadiusConfig } from "../../shared/ipc";

/**
 * RADIUS configuration (spec §13).
 *
 * The engine stores one flat config record (`aaa.radius.getConfig` /
 * `setConfig`): enabled, ports, timeout, retries and the server-group
 * list. Those are the only fields this page edits. The protocol server
 * itself is NOT implemented in Phase C — the page shows that
 * capability as not-implemented with an explanation, never as running.
 * EAP / 802.1X is not implemented either, so no EAP controls are
 * exposed. Client registration lives on the Device clients page.
 *
 * Transport security: plain RADIUS runs over UDP and its shared secret
 * protects only the password attribute — it is NOT end-to-end
 * encryption. RadSec (RADIUS over TLS) is a separate transport and is
 * not interchangeable with plain UDP RADIUS.
 */

const wholeNumber = (label: string, min: number, max: number): Validator =>
  combineValidators(
    required(`${label} is required.`),
    matchesPattern(/^\d+$/, "Enter a whole number."),
    (value: string) => {
      const n = Number(value);
      if (value !== "" && (Number.isNaN(n) || n < min || n > max)) {
        return `Enter a number between ${min} and ${max}.`;
      }
      return undefined;
    },
  );

type ConfigFormValues = {
  enabled: string;
  port: string;
  authPort: string;
  accountingPort: string;
  timeoutSeconds: string;
  retries: string;
  serverGroups: string;
};

function formFromConfig(config: RadiusConfig): ConfigFormValues {
  return {
    enabled: config.enabled ? "enabled" : "disabled",
    port: String(config.port),
    authPort: String(config.authPort),
    accountingPort: String(config.accountingPort),
    timeoutSeconds: String(config.timeoutSeconds),
    retries: String(config.retries),
    serverGroups: config.serverGroups.join("\n"),
  };
}

export function RadiusConfigPage() {
  const { notify } = useToast();
  const [config, setConfig] = useState<RadiusConfig | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [backendAvailable, setBackendAvailable] = useState(true);

  /** Backend-driven permission: the engine enforces `service:admin`. */
  const canManage = isDesignPreview || hasPermission("service:admin");

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, configRes] = await Promise.all([
      api.getStatus(),
      api.getRadiusConfig(),
    ]);
    if (!statusRes.ok) {
      setError(statusRes.error);
    } else {
      setBackendAvailable(statusRes.data.backendAvailable);
      if (!configRes.ok) setError(configRes.error);
      else setConfig(configRes.data);
    }
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const form = useForm<ConfigFormValues>({
    initialValues: formFromConfig(PREVIEW_RADIUS_CONFIG),
    fields: {
      enabled: { label: "Service enabled", id: "radius-enabled" },
      port: { label: "Port", id: "radius-port" },
      authPort: { label: "Authentication port", id: "radius-auth-port" },
      accountingPort: { label: "Accounting port", id: "radius-acct-port" },
      timeoutSeconds: { label: "Timeout (seconds)", id: "radius-timeout" },
      retries: { label: "Retries", id: "radius-retries" },
      serverGroups: { label: "Server groups", id: "radius-groups" },
    },
    validators: {
      port: wholeNumber("Port", 1, 65535),
      authPort: wholeNumber("Authentication port", 1, 65535),
      accountingPort: wholeNumber("Accounting port", 1, 65535),
      timeoutSeconds: wholeNumber("Timeout", 1, 300),
      retries: wholeNumber("Retries", 0, 10),
    },
    onSubmit: async (values) => {
      if (isDesignPreview) {
        notify("error", "Design preview: configuration is not saved without a backend.");
        return;
      }
      const res = await getApi().setRadiusConfig({
        enabled: values.enabled === "enabled",
        port: Number(values.port),
        authPort: Number(values.authPort),
        accountingPort: Number(values.accountingPort),
        timeoutSeconds: Number(values.timeoutSeconds),
        retries: Number(values.retries),
        serverGroups: values.serverGroups
          .split("\n")
          .map((line) => line.trim())
          .filter((line) => line.length > 0),
      });
      if (!res.ok) {
        notify("error", res.error.message);
        return;
      }
      setConfig(res.data);
      // A-D3: re-baseline to the saved values so the form is clean
      // after a successful save.
      form.resetBaseline(formFromConfig(res.data));
      notify("success", "RADIUS configuration saved.");
    },
  });

  const unsaved = useUnsavedChanges(form.dirty);
  // A-D2: sidebar navigation away from a dirty form prompts first.
  useNavGuard(form.dirty);

  // Seed the form from the loaded engine config. A-D3: re-baseline
  // to the engine values, so a fresh load is clean (Reset disabled)
  // and Reset restores engine values, not preview defaults.
  useEffect(() => {
    if (!config) return;
    form.resetBaseline(formFromConfig(config));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [config]);

  const protocolServer = config?.protocolServer ?? "not-implemented";

  return (
    <AaaWorkspace active="radius" view="config">
      <PageHeader drawingNo="MOL-RC-001"
        title="RADIUS configuration"
        description="Service settings for Molecule's RADIUS service, stored by the Rust AAA engine."
        actions={<Button onClick={() => void load()}>Refresh</Button>}
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <p className="form-note" style={{ marginTop: 0, marginBottom: 16 }}>
        Protocol server:{" "}
        {protocolServer === "not-implemented" ? (
          <Badge tone="muted">Not implemented</Badge>
        ) : (
          <Badge tone="ok">{protocolServer}</Badge>
        )}{" "}
        — the RADIUS protocol server is not implemented in this phase.
        This page stores configuration and the client registry only; no
        live RADIUS requests are answered. EAP / 802.1X is also not
        implemented, so no EAP controls are exposed. Nothing here is
        simulated.
      </p>
      {loading ? (
        <LoadingState label="Loading RADIUS configuration…" />
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view RADIUS configuration"
              : "Could not load RADIUS configuration"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account is not allowed to read RADIUS configuration. Ask an administrator for access."
              : "The RADIUS configuration could not be loaded from the AAA engine."
          }
          onRetry={() => void load()}
        />
      ) : (
        <>
          {!isDesignPreview && !backendAvailable ? (
            <p className="form-note" role="note">
              The Rust AAA engine is unavailable, so no RADIUS
              configuration exists yet. Check service status on the Health
              page.
            </p>
          ) : null}
          <Card title="Service">
            <form onSubmit={form.handleSubmit} noValidate>
              <ValidationSummary errors={form.errorList} />
              <Select
                label="Configured enabled"
                hint="Whether RADIUS is enabled in stored configuration. The protocol server is not implemented, so this is configured, not running — enabling it records intent only and does not start a listener."
                options={[
                  { value: "enabled", label: "Enabled (configured only, not running)" },
                  { value: "disabled", label: "Disabled" },
                ]}
                disabled={form.isSubmitting || !canManage}
                {...form.fieldProps("enabled")}
              />
              <TextField
                label="Port"
                hint="Listening port (default 1812; mirrors the authentication port)."
                disabled={form.isSubmitting || !canManage}
                required
                {...form.fieldProps("port")}
              />
              <TextField
                label="Authentication port"
                hint="UDP port for Access-Request packets (default 1812)."
                disabled={form.isSubmitting || !canManage}
                required
                {...form.fieldProps("authPort")}
              />
              <TextField
                label="Accounting port"
                hint="UDP port for Accounting-Request packets (default 1813)."
                disabled={form.isSubmitting || !canManage}
                required
                {...form.fieldProps("accountingPort")}
              />
              <TextField
                label="Timeout (seconds)"
                hint="How long to wait for a server response."
                disabled={form.isSubmitting || !canManage}
                required
                {...form.fieldProps("timeoutSeconds")}
              />
              <TextField
                label="Retries"
                hint="How many times to retry a request before failing."
                disabled={form.isSubmitting || !canManage}
                required
                {...form.fieldProps("retries")}
              />
              <Textarea
                label="Server groups"
                hint="Server groups this service uses, one per line. Groups are defined on the Server groups page."
                rows={4}
                disabled={form.isSubmitting || !canManage}
                {...form.fieldProps("serverGroups")}
              />
              <div className="login-actions">
                <Button
                  variant="primary"
                  type="submit"
                  loading={form.isSubmitting}
                  disabled={!canManage}
                  title={canManage ? undefined : "Requires the service:admin permission."}
                >
                  Save RADIUS settings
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
          <div style={{ marginTop: 20 }}>
            <AaaSecondary title="UDP RADIUS vs RadSec">
              <p style={{ marginTop: 0, lineHeight: 1.6 }}>
                Plain RADIUS runs over UDP with a shared secret; RadSec runs
                RADIUS over TLS, with certificates instead of relying on the
                shared secret alone. They are separate transports: a client
                configured for one cannot talk to a server configured for the
                other. Neither is simulated — both require the Rust engine.
              </p>
            </AaaSecondary>
          </div>
        </>
      )}
    </AaaWorkspace>
  );
}
