import { useCallback, useEffect, useRef, useState } from "react";
import { Badge, Button, Card, PageHeader, TextField } from "../components/primitives";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import type { ApiError, ApiResult } from "../../shared/ipc";
import {
  VaultSecondary,
  VaultStaleBanner,
  VaultWorkspace,
  safeVaultError,
} from "./VaultWorkspace";

/**
 * Vault (issue #36, plan §3.8; workspace #72): status,
 * metadata list, create/rotate/revoke/delete, bindings
 * editor, audit trail. Values and wrapped DEKs are never
 * displayed — the engine never returns them. Destroyed
 * means destroyed (logically): material is unrecoverable
 * through vault interfaces and the live DB; no claim of
 * physical erasure from all media is made.
 *
 * Each source (status, secrets, bindings, audit) loads
 * independently: a failed refresh keeps that source's
 * last-good data labelled stale, a failed first load is
 * unavailable — never empty or zero. Raw engine error
 * messages are never rendered.
 */

interface Source<T> {
  data: T | null;
  error: ApiError | null;
  staleSince: string | null;
  hasLoaded: boolean;
  loadedAt: string | null;
}

const emptySource = <T,>(): Source<T> => ({
  data: null,
  error: null,
  staleSince: null,
  hasLoaded: false,
  loadedAt: null,
});

const INVALID: ApiError = { code: "UNKNOWN", message: "Invalid vault response" };

function applySource<T>(
  prev: Source<T>,
  res: ApiResult<any> | null,
  valid: (data: any) => data is T,
): Source<T> {
  if (res?.ok && valid(res.data)) {
    return {
      data: res.data,
      error: null,
      staleSince: null,
      hasLoaded: true,
      loadedAt: new Date().toLocaleString(),
    };
  }
  const error = res && !res.ok ? res.error : INVALID;
  if (prev.hasLoaded) {
    // Keep last-good data, labelled stale — never presented
    // as current, never zeroed.
    return { ...prev, error, staleSince: prev.loadedAt };
  }
  return { ...prev, error };
}

const isRecord = (d: any): d is Record<string, any> =>
  typeof d === "object" && d !== null && !Array.isArray(d);
const isArray = (d: any): d is any[] => Array.isArray(d);

function num(value: unknown): string {
  return typeof value === "number" && Number.isFinite(value)
    ? String(value)
    : "unknown";
}

function text(value: unknown): string {
  return typeof value === "string" && value ? value : "unknown";
}

export function VaultPage() {
  const api = getApi();
  const toast = useToast();
  const canAdmin = hasPermission("vault:admin");
  const canRead = canAdmin || hasPermission("vault:use");
  const [status, setStatus] = useState<Source<Record<string, any>>>(emptySource);
  const [secrets, setSecrets] = useState<Source<any[]>>(emptySource);
  const [bindings, setBindings] = useState<Source<any[]>>(emptySource);
  const [audit, setAudit] = useState<Source<Record<string, any>>>(emptySource);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const seq = useRef(0);
  const [name, setName] = useState("");
  const [kind, setKind] = useState("generic");
  const [value, setValue] = useState("");
  const [bindSecret, setBindSecret] = useState("");
  const [bindType, setBindType] = useState("integration");
  const [bindId, setBindId] = useState("");

  const refresh = useCallback(async () => {
    const ticket = ++seq.current;
    setLoading(true);
    const settle = async (p: Promise<ApiResult<any>> | null) => {
      if (!p) return null;
      try {
        return await p;
      } catch {
        return { ok: false, error: INVALID } as ApiResult<any>;
      }
    };
    const [st, sec, bind, aud] = await Promise.all([
      settle(canRead ? api.vaultStatus() : null),
      settle(canRead ? api.vaultListSecrets() : null),
      settle(canAdmin ? api.vaultListBindings() : null),
      settle(canAdmin ? api.vaultAuditList({ limit: 50 }) : null),
    ]);
    if (ticket !== seq.current) return;
    if (canRead) {
      setStatus((prev) => applySource(prev, st, isRecord));
      setSecrets((prev) => applySource(prev, sec, isArray));
    }
    if (canAdmin) {
      setBindings((prev) => applySource(prev, bind, isArray));
      setAudit((prev) => applySource(prev, aud, isRecord));
    }
    setLoading(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [canAdmin, canRead]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const act = async (label: string, p: Promise<ApiResult<any>>) => {
    if (busy) return;
    setBusy(true);
    try {
      const res = await p;
      // The entered value is write-only: cleared after
      // submission whether it succeeded or failed.
      setValue("");
      if (res?.ok) {
        toast.success(label);
        await refresh();
      } else {
        toast.error(safeVaultError(res?.error));
      }
    } catch {
      setValue("");
      toast.error(safeVaultError(null));
    } finally {
      setBusy(false);
    }
  };

  const stale = [
    { label: "status", since: status.staleSince },
    { label: "secrets", since: secrets.staleSince },
    { label: "bindings", since: bindings.staleSince },
    { label: "audit", since: audit.staleSince },
  ].filter((s): s is { label: string; since: string } => !!s.since);

  const unavailable = (label: string, source: Source<any>) => (
    <p role="alert">
      {label} unavailable — {safeVaultError(source.error)}. This is
      not an empty or zero reading.
    </p>
  );

  const st = status.data;

  return (
    <VaultWorkspace>
      <PageHeader
        title="Vault"
        description="Envelope-encrypted secrets with consumer bindings. Values are never displayed, not even once. Lose the KEK, lose the secrets — there is no escrow by default."
        actions={
          <Button onClick={() => void refresh()} loading={loading && status.hasLoaded}>
            Refresh
          </Button>
        }
      />
      <VaultStaleBanner stale={stale} />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview — no real vault data</Badge>
        </p>
      ) : null}
      {!canRead ? (
        <Card>
          <h3>Permission required</h3>
          <p>
            Vault status and secret metadata require `vault:use` or
            `vault:admin`, enforced by the engine. Nothing is shown
            without it — this is not an empty vault.
          </p>
        </Card>
      ) : (
        <>
          {st?.degraded && (
            <Card>
              <Badge tone="warning">Degraded</Badge>{" "}
              File-backed KEK (0600 key file, deployment class {text(st.deploymentClass)}).
              An attacker with both the database and the key file can decrypt all
              secrets. Acknowledgement does not make this equivalent to an
              OS-backed key store.
              {st.degradedAcknowledgedBy ? (
                <span> Acknowledged by {st.degradedAcknowledgedBy}.</span>
              ) : (
                canAdmin && (
                  <Button disabled={busy} onClick={() => void act("Degraded mode acknowledged", api.vaultDegradedAcknowledge())}>
                    Acknowledge degraded mode
                  </Button>
                )
              )}
            </Card>
          )}
          <Card>
            <h3>Status</h3>
            {st ? (
              <ul>
                <li>State: {text(st.state)}{typeof st.detail === "string" && st.detail ? ` — ${st.detail}` : ""}</li>
                <li>Secrets: {num(st.secretCount)}; KEK versions: {num(st.kekVersionCount)}; KEK age: {num(st.kekAgeDays)}d</li>
                <li>Last KEK rotation: {st.lastRotationAt ?? "never recorded"}</li>
                <li>Audit mode: {text(st.auditMode)}; releases enabled: {typeof st.releasesEnabled === "boolean" ? String(st.releasesEnabled) : "unknown"}</li>
                <li>Binding migration: {text(st.bindingMigration?.state)} (enforcement {typeof st.bindingMigration?.enforcement === "boolean" ? String(st.bindingMigration.enforcement) : "unknown"})</li>
                <li>Recorded attempts: {num(st.recordedAttemptCount)}; open attempts: {num(st.openAttempts)}; pending outcomes: {num(st.pendingOutcomes)}</li>
                {(Array.isArray(st.healthNotes) ? st.healthNotes : []).map((n: string) => (
                  <li key={n}>Health: {n}</li>
                ))}
              </ul>
            ) : loading && !status.hasLoaded ? (
              <p>Loading…</p>
            ) : (
              unavailable("Vault status", status)
            )}
            {canAdmin && (
              <Button
                disabled={busy}
                onClick={() => {
                  if (window.confirm("Rotate the KEK? Ensure a tested key backup exists first. Lose the KEK, lose the secrets.")) {
                    void act("KEK rotation complete", api.vaultKekRotate({ confirmed: true }));
                  }
                }}
              >
                Rotate KEK
              </Button>
            )}
          </Card>
          <VaultSecondary title="Envelope encryption, bindings, and recovery">
            <p>
              Each secret is encrypted under its own data key,
              wrapped by the KEK. A binding authorises one named
              consumer to use one secret; unbound consumers are
              refused, and every release attempt is audited
              before material is released. Revoking a secret
              stops future releases; deleting destroys the
              material logically. There is no value reveal and
              no escrow by default — a tested KEK backup is the
              recovery path.
            </p>
          </VaultSecondary>
          <Card>
            <h3>Secrets (metadata only)</h3>
            {secrets.data ? (
              secrets.data.length === 0 ? (
                <p>No secrets recorded.</p>
              ) : (
                <ul>
                  {secrets.data.map((s) => (
                    <li key={s.id}>
                      {text(s.name)} ({text(s.kind)}) — {text(s.status)}, version {s.currentVersionNo ?? "unknown"},
                      bindings {num(s.bindingCount)}
                      {canAdmin && (
                        <>
                          {" "}
                          <Button disabled={busy} onClick={() => void act("Test complete", api.vaultTestSecret({ id: s.id }))}>Test</Button>
                          <Button
                            disabled={busy}
                            onClick={() => {
                              if (window.confirm(`Revoke ${s.name}? Bound consumers will stop receiving it.`)) {
                                void act("Revoked", api.vaultRevokeSecret({ id: s.id }));
                              }
                            }}
                          >
                            Revoke
                          </Button>
                          <Button
                            disabled={busy}
                            onClick={() => {
                              if (window.confirm(`Delete ${s.name}? Material will be destroyed (logically).`)) {
                                void act("Deleted", api.vaultDeleteSecret({ id: s.id, confirmed: true }));
                              }
                            }}
                          >
                            Delete
                          </Button>
                        </>
                      )}
                    </li>
                  ))}
                </ul>
              )
            ) : loading && !secrets.hasLoaded ? (
              <p>Loading…</p>
            ) : (
              unavailable("Secret metadata", secrets)
            )}
            {canAdmin && (
              <div>
                <TextField label="Name" value={name} onChange={(e: any) => setName(e.target.value)} />
                <TextField label="Kind" value={kind} onChange={(e: any) => setKind(e.target.value)} />
                <TextField
                  label="Value (write-only, never displayed again)"
                  type="password"
                  value={value}
                  onChange={(e: any) => setValue(e.target.value)}
                />
                <Button
                  disabled={busy || !name || !value}
                  onClick={() =>
                    void act("Secret created", api.vaultCreateSecret({ name, kind, value }))
                  }
                >
                  Create secret
                </Button>
              </div>
            )}
          </Card>
          <Card>
            <h3>Bindings</h3>
            {!canAdmin ? (
              <p>
                Bindings require `vault:admin`, enforced by the
                engine. This is not an empty binding list.
              </p>
            ) : bindings.data ? (
              bindings.data.length === 0 ? (
                <p>No bindings recorded.</p>
              ) : (
                <ul>
                  {bindings.data.map((b) => (
                    <li key={b.id}>
                      {text(b.secretId)} → {text(b.consumerType)}:{text(b.consumerId)}
                      <Button
                        disabled={busy}
                        onClick={() => {
                          if (window.confirm(`Unbind ${b.consumerType}:${b.consumerId}? That consumer will stop receiving the secret.`)) {
                            void act("Unbound", api.vaultUnbind({ secretId: b.secretId, consumerType: b.consumerType, consumerId: b.consumerId }));
                          }
                        }}
                      >
                        Unbind
                      </Button>
                    </li>
                  ))}
                </ul>
              )
            ) : loading && !bindings.hasLoaded ? (
              <p>Loading…</p>
            ) : (
              unavailable("Bindings", bindings)
            )}
            {canAdmin && (
              <div>
                <TextField label="Secret id" value={bindSecret} onChange={(e: any) => setBindSecret(e.target.value)} />
                <TextField label="Consumer type" value={bindType} onChange={(e: any) => setBindType(e.target.value)} />
                <TextField label="Consumer id" value={bindId} onChange={(e: any) => setBindId(e.target.value)} />
                <Button
                  disabled={busy || !bindSecret || !bindId}
                  onClick={() =>
                    void act("Bound", api.vaultBind({ secretId: bindSecret, consumerType: bindType, consumerId: bindId }))
                  }
                >
                  Bind
                </Button>
              </div>
            )}
          </Card>
          {canAdmin && (
            <Card>
              <h3>Audit trail</h3>
              {audit.data ? (
                <>
                  <p>{text(audit.data.guarantee)}</p>
                  {Array.isArray(audit.data.attempts) && audit.data.attempts.length > 0 ? (
                    <ul>
                      {audit.data.attempts.map((a: any) => (
                        <li key={a.attemptId}>
                          {text(a.attemptedAt)} {text(a.principal)} {text(a.consumerType)}:{text(a.consumerId)}{" "}
                          {text(a.authorizationResult)} → {a.outcome ?? "open"}
                        </li>
                      ))}
                    </ul>
                  ) : (
                    <p>No release attempts in the latest 50.</p>
                  )}
                </>
              ) : loading && !audit.hasLoaded ? (
                <p>Loading…</p>
              ) : (
                unavailable("Audit trail", audit)
              )}
            </Card>
          )}
        </>
      )}
    </VaultWorkspace>
  );
}
