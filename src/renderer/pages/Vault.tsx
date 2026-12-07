import { useCallback, useEffect, useState } from "react";
import { Badge, Button, Card, PageHeader, TextField } from "../components/primitives";
import { getApi, hasPermission } from "../lib/api";
import { useToast } from "../lib/toast";

/**
 * Vault (issue #36, plan §3.8): Admin-only status, metadata list,
 * create/rotate/revoke/delete, bindings editor, audit trail.
 * Values and wrapped DEKs are never displayed — the engine never
 * returns them. Destroyed means destroyed (logically): material
 * is unrecoverable through vault interfaces and the live DB; no
 * claim of physical erasure from all media is made.
 */
export function VaultPage() {
  const api = getApi();
  const toast = useToast();
  const canAdmin = hasPermission("vault:admin");
  const [status, setStatus] = useState<any>(null);
  const [secrets, setSecrets] = useState<any[]>([]);
  const [bindings, setBindings] = useState<any[]>([]);
  const [audit, setAudit] = useState<any>(null);
  const [name, setName] = useState("");
  const [kind, setKind] = useState("generic");
  const [value, setValue] = useState("");
  const [bindSecret, setBindSecret] = useState("");
  const [bindType, setBindType] = useState("integration");
  const [bindId, setBindId] = useState("");

  const refresh = useCallback(async () => {
    const [st, sec, bind, aud] = await Promise.all([
      api.vaultStatus(),
      api.vaultListSecrets(),
      api.vaultListBindings(),
      canAdmin ? api.vaultAuditList({ limit: 50 }) : Promise.resolve(null),
    ]);
    if (st?.ok) setStatus(st.data);
    if (sec?.ok) setSecrets(sec.data ?? []);
    if (bind?.ok) setBindings(bind.data ?? []);
    if (aud?.ok) setAudit(aud.data);
  }, [api, canAdmin]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const act = async (label: string, p: Promise<any>) => {
    const res = await p;
    if (res?.ok) {
      toast.success(label);
      setValue("");
      await refresh();
    } else {
      toast.error(res?.error?.message ?? `${label} failed`);
    }
  };

  return (
    <div>
      <PageHeader
        title="Vault"
        description="Envelope-encrypted secrets with consumer bindings. Values are never displayed, not even once. Lose the KEK, lose the secrets — there is no escrow by default."
      />
      {status?.degraded && (
        <Card>
          <Badge tone="warning">Degraded</Badge>{" "}
          File-backed KEK (0600 key file, deployment class {status.deploymentClass}).
          An attacker with both the database and the key file can decrypt all
          secrets. Acknowledgement does not make this equivalent to an
          OS-backed key store.
          {status.degradedAcknowledgedBy ? (
            <span> Acknowledged by {status.degradedAcknowledgedBy}.</span>
          ) : (
            canAdmin && (
              <Button onClick={() => void act("Degraded mode acknowledged", api.vaultDegradedAcknowledge())}>
                Acknowledge degraded mode
              </Button>
            )
          )}
        </Card>
      )}
      <Card>
        <h3>Status</h3>
        {status ? (
          <ul>
            <li>State: {status.state} — {status.detail}</li>
            <li>Secrets: {status.secretCount}; KEK versions: {status.kekVersionCount}; KEK age: {status.kekAgeDays}d</li>
            <li>Last KEK rotation: {status.lastRotationAt ?? "never"}</li>
            <li>Audit mode: {status.auditMode}; releases enabled: {String(status.releasesEnabled)}</li>
            <li>Binding migration: {status.bindingMigration?.state} (enforcement {String(status.bindingMigration?.enforcement)})</li>
            <li>Recorded attempts: {status.recordedAttemptCount}; open attempts: {status.openAttempts}; pending outcomes: {status.pendingOutcomes}</li>
            {(status.healthNotes ?? []).map((n: string) => (
              <li key={n}>Health: {n}</li>
            ))}
          </ul>
        ) : (
          <p>Loading…</p>
        )}
        {canAdmin && (
          <Button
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
      <Card>
        <h3>Secrets (metadata only)</h3>
        <ul>
          {secrets.map((s) => (
            <li key={s.id}>
              {s.name} ({s.kind}) — {s.status}, version {s.currentVersionNo ?? "—"},
              bindings {s.bindingCount}
              {canAdmin && (
                <>
                  {" "}
                  <Button onClick={() => void act("Test complete", api.vaultTestSecret({ id: s.id }))}>Test</Button>
                  <Button onClick={() => void act("Revoked", api.vaultRevokeSecret({ id: s.id }))}>Revoke</Button>
                  <Button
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
        {canAdmin && (
          <div>
            <TextField label="Name" value={name} onChange={(e: any) => setName(e.target.value)} />
            <TextField label="Kind" value={kind} onChange={(e: any) => setKind(e.target.value)} />
            <TextField
              label="Value (never displayed again)"
              type="password"
              value={value}
              onChange={(e: any) => setValue(e.target.value)}
            />
            <Button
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
        <ul>
          {bindings.map((b) => (
            <li key={b.id}>
              {b.secretId} → {b.consumerType}:{b.consumerId}
              {canAdmin && (
                <Button
                  onClick={() =>
                    void act("Unbound", api.vaultUnbind({ secretId: b.secretId, consumerType: b.consumerType, consumerId: b.consumerId }))
                  }
                >
                  Unbind
                </Button>
              )}
            </li>
          ))}
        </ul>
        {canAdmin && (
          <div>
            <TextField label="Secret id" value={bindSecret} onChange={(e: any) => setBindSecret(e.target.value)} />
            <TextField label="Consumer type" value={bindType} onChange={(e: any) => setBindType(e.target.value)} />
            <TextField label="Consumer id" value={bindId} onChange={(e: any) => setBindId(e.target.value)} />
            <Button
              onClick={() =>
                void act("Bound", api.vaultBind({ secretId: bindSecret, consumerType: bindType, consumerId: bindId }))
              }
            >
              Bind
            </Button>
          </div>
        )}
      </Card>
      {canAdmin && audit && (
        <Card>
          <h3>Audit trail</h3>
          <p>{audit.guarantee}</p>
          <ul>
            {(audit.attempts ?? []).map((a: any) => (
              <li key={a.attemptId}>
                {a.attemptedAt} {a.principal} {a.consumerType}:{a.consumerId}{" "}
                {a.authorizationResult} → {a.outcome ?? "open"}
              </li>
            ))}
          </ul>
        </Card>
      )}
    </div>
  );
}
