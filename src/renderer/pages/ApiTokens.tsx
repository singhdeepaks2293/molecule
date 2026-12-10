import { useCallback, useEffect, useState } from "react";
import { Badge, Button, Card, TextField, type BadgeTone } from "../components/primitives";
import { ConfirmDialog, EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { getApi } from "../lib/api";
import { useToast } from "../lib/toast";

/**
 * #34 API token management (Settings > API Tokens).
 * Self-mint for any signed-in user; `api:admin` additionally sees
 * all users' tokens, can cross-revoke, release quarantine, set
 * policy, and control the Git transport posture (T2: enabled flag
 * + time-boxed plaintext acknowledgement). The secret is shown
 * once at creation and never again. The REST surface (/api/v1)
 * is T3 and does not exist yet — the panel says so plainly.
 */

type AnyObj = Record<string, any>;

function banner(tone: "warning" | "danger" | "info"): React.CSSProperties {
  return {
    border: "1px solid var(--surface-border)",
    borderLeft: `4px solid var(--${tone === "info" ? "accent" : tone})`,
    background: "var(--surface)",
    color: "var(--ink)",
    padding: "var(--space-3)",
    borderRadius: "var(--radius-md, 8px)",
    marginBottom: "var(--space-3)",
  };
}

function statusTone(status: string): BadgeTone {
  switch (status) {
    case "active": return "ok";
    case "quarantined": return "warning";
    case "revoked": case "expired": return "muted";
    default: return "info";
  }
}

function fmtWhen(iso: any): string {
  if (!iso) return "never";
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? String(iso) : d.toLocaleString();
}

export function ApiTokensPanel() {
  const toast = useToast();
  const [data, setData] = useState<AnyObj | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [showAll, setShowAll] = useState(false);
  const [name, setName] = useState("");
  const [expiryDays, setExpiryDays] = useState("90");
  const [repos, setRepos] = useState("");
  const [scopes, setScopes] = useState<Set<string>>(new Set());
  const [created, setCreated] = useState<AnyObj | null>(null);
  const [busy, setBusy] = useState(false);
  const [revokeId, setRevokeId] = useState<string | null>(null);
  const [policyForm, setPolicyForm] = useState<Record<string, string>>({});
  const [postureData, setPostureData] = useState<AnyObj | null>(null);
  const [postureError, setPostureError] = useState<string | null>(null);
  const [ackDays, setAckDays] = useState("7");
  const [ackCidr, setAckCidr] = useState("");
  const [postureBusy, setPostureBusy] = useState(false);

  const loadPosture = useCallback(async () => {
    let res;
    try {
      res = await getApi().getApiPosture({});
    } catch {
      res = null;
    }
    if (!res?.ok || !res.data) {
      setPostureData(null);
      setPostureError("Git transport posture could not be loaded from the engine.");
      return;
    }
    setPostureError(null);
    setPostureData(res.data);
  }, []);

  const load = useCallback(async (all: boolean) => {
    setLoading(true);
    const [res] = await Promise.all([
      getApi().listApiTokens(all ? { all: true } : {}),
      loadPosture(),
    ]);
    setLoading(false);
    if (!res.ok) {
      setError("Could not load API tokens from the engine.");
      return;
    }
    setError(null);
    setData(res.data);
    const p = res.data?.policy ?? {};
    setPolicyForm({
      maxExpiryDays: String(p.maxExpiryDays ?? 365),
      maxTokensPerUser: String(p.maxTokensPerUser ?? 20),
      rateReadPerMin: String(p.rateReadPerMin ?? 600),
      rateRunPerMin: String(p.rateRunPerMin ?? 120),
      rateGitPerMin: String(p.rateGitPerMin ?? 60),
    });
  }, [loadPosture]);

  useEffect(() => { void load(showAll); }, [load, showAll]);

  const grantableForMe: string[] = data?.grantableForMe ?? [];
  const tokens: AnyObj[] = data?.tokens ?? [];
  const isAdmin = data?.isApiAdmin === true || postureData?.isApiAdmin === true;
  const gitPosture: AnyObj | null = postureData?.posture?.git ?? null;
  const ackLive =
    typeof gitPosture?.ackExpiresAt === "string" &&
    Date.parse(gitPosture.ackExpiresAt) > Date.now();

  const apiPosture: AnyObj | null = postureData?.posture?.api ?? null;
  const apiAckLive = typeof apiPosture?.ackExpiresAt === "string" && Date.parse(apiPosture.ackExpiresAt) > Date.now();
  async function setPosture(params: AnyObj, okMsg: string, surface = "git") {
    setPostureBusy(true);
    const res = await getApi().setApiPosture({ surface, ...params });
    setPostureBusy(false);
    if (!res.ok) {
      toast.error(res.error?.message ?? "Posture update was refused.");
      return;
    }
    toast.success(okMsg);
    void loadPosture();
  }

  async function acknowledgePlaintext() {
    const days = Number(ackDays);
    if (!Number.isInteger(days) || days < 1 || days > 30) {
      toast.error("Plaintext acknowledgement must be 1–30 days.");
      return;
    }
    await setPosture(
      {
        ackPlaintextDays: days,
        ...(ackCidr.trim() ? { ackCidr: ackCidr.trim() } : {}),
      },
      `Plain HTTP Git access acknowledged for ${days} day(s).`,
    );
    setAckCidr("");
  }

  async function create() {
    setBusy(true);
    const res = await getApi().createApiToken({
      name: name.trim(),
      scopes: [...scopes],
      expiryDays: Number(expiryDays) || undefined,
      repoAllowlist: repos.split(",").map((r) => r.trim()).filter(Boolean),
    });
    setBusy(false);
    if (!res.ok) {
      toast.error(res.error?.message ?? "Token creation was refused.");
      return;
    }
    setCreated(res.data);
    setName("");
    setScopes(new Set());
    setRepos("");
    void load(showAll);
  }

  async function revoke(id: string) {
    const res = await getApi().revokeApiToken({ id });
    setRevokeId(null);
    if (!res.ok) toast.error(res.error?.message ?? "Revoke was refused.");
    else toast.success("Token revoked — it stops working immediately.");
    void load(showAll);
  }

  async function release(id: string) {
    const res = await getApi().releaseApiTokenQuarantine({ id });
    if (!res.ok) toast.error(res.error?.message ?? "Release was refused.");
    else toast.success("Token released from quarantine.");
    void load(showAll);
  }

  async function savePolicy() {
    const body: Record<string, number> = {};
    for (const [k, v] of Object.entries(policyForm)) body[k] = Number(v);
    const res = await getApi().setApiTokenPolicy(body);
    if (!res.ok) toast.error(res.error?.message ?? "Policy update was refused.");
    else toast.success("Token policy updated (tightening only).");
    void load(showAll);
  }

  if (loading && !data) return <LoadingState label="Loading API tokens…" />;
  if (error && !data) return <ErrorState title="API tokens unavailable" description={error} onRetry={() => void load(showAll)} />;

  return (
    <div>
      <div role="alert" style={banner("warning")}>
        Tokens authenticate <strong>Git smart HTTP</strong> (clone / fetch /
        push) when an administrator has enabled that surface below; the
        REST API (<span className="mono">/api/v1</span>) when enabled below (meta/health in T3). Over <strong>plain HTTP on a LAN, tokens are sniffable by
        anyone on the segment</strong> — use loopback or a reverse-proxy
        HTTPS origin, or a time-boxed plaintext acknowledgement. A token is
        shown <strong>once</strong>; only its hash is stored.
      </div>

      <Card>
        <h3>Git transport posture</h3>
        {postureError || !gitPosture ? (
          <p role="status">
            {postureError ?? "Git transport posture is unavailable — its state is unknown, not disabled."}{" "}
            <Button onClick={() => void loadPosture()}>Retry</Button>
          </p>
        ) : (
          <>
            <p>
              Git smart HTTP is{" "}
              <Badge tone={gitPosture.enabled ? "ok" : "muted"}>
                {gitPosture.enabled ? "enabled" : "disabled"}
              </Badge>{" "}
              {postureData?.httpFlagSet === false ? (
                <>
                  and the deployment master switch (
                  <span className="mono">MOLECULE_GIT_HTTP_ENABLED</span>) is
                  off, so transport stays off regardless of this posture
                  until an operator sets it.
                </>
              ) : null}
            </p>
            {ackLive ? (
              <div role="alert" style={banner("warning")}>
                <strong>Plaintext HTTP acknowledged</strong> until{" "}
                {fmtWhen(gitPosture.ackExpiresAt)}
                {gitPosture.ackCidr ? (
                  <> for source CIDR <span className="mono">{gitPosture.ackCidr}</span></>
                ) : (
                  <> for any source address</>
                )}
                {gitPosture.ackBy ? <> (by {gitPosture.ackBy})</> : null}.
                Tokens sent over plain HTTP in this window can be sniffed
                on the segment.
              </div>
            ) : (
              <p>
                No live plaintext acknowledgement: non-loopback plain-HTTP
                Git access is refused (HTTPS via a trusted reverse proxy
                and loopback still work when enabled).
              </p>
            )}
            {isAdmin ? (
              <>
                <div style={{ display: "flex", gap: "var(--space-2)", flexWrap: "wrap", marginBottom: "var(--space-3)" }}>
                  {gitPosture.enabled ? (
                    <Button variant="danger" loading={postureBusy}
                      onClick={() => void setPosture({ enabled: false }, "Git transport disabled.")}>
                      Disable Git transport
                    </Button>
                  ) : (
                    <Button variant="primary" loading={postureBusy}
                      onClick={() => void setPosture({ enabled: true }, "Git transport enabled.")}>
                      Enable Git transport
                    </Button>
                  )}
                  {ackLive ? (
                    <Button loading={postureBusy}
                      onClick={() => void setPosture({ revokeAck: true }, "Plaintext acknowledgement revoked.")}>
                      Revoke plaintext acknowledgement
                    </Button>
                  ) : null}
                </div>
                <TextField id="ack-days" label="Acknowledge plaintext HTTP for (days, max 30)"
                  value={ackDays} onChange={(e) => setAckDays(e.target.value)} />
                <TextField id="ack-cidr" label="Restrict acknowledgement to source CIDR (optional)"
                  value={ackCidr} onChange={(e) => setAckCidr(e.target.value)}
                  hint="e.g. 192.168.1.0/24. Empty acknowledges any source address — prefer a CIDR." />
                <Button loading={postureBusy}
                  onClick={() => void acknowledgePlaintext()}>
                  Acknowledge plaintext HTTP
                </Button>
              </>
            ) : (
              <p>Only an api:admin can change this posture.</p>
            )}
          </>
        )}
      </Card>

      <Card>
        <h3>REST API posture</h3>
        {!apiPosture ? <p role="status">REST API posture is unavailable — unknown, not disabled.</p> : (<>
          <p>Public API <span className="mono">/api/v1</span> is <Badge tone={apiPosture.enabled ? "ok" : "muted"}>{apiPosture.enabled ? "enabled" : "disabled"}</Badge> (reads + script/check run-start; workflow start and ITSM writes are not in v1).</p>
          {apiAckLive ? <div role="alert" style={banner("warning")}><strong>Plaintext HTTP acknowledged</strong> until {fmtWhen(apiPosture.ackExpiresAt)}{apiPosture.ackCidr ? <> for CIDR <span className="mono">{apiPosture.ackCidr}</span></> : " for any source"}. Bearer tokens are sniffable on the segment.</div>
          : <p>No live plaintext acknowledgement: non-loopback plain-HTTP API access is refused.</p>}
          <p>API docs: <a href="/api/v1/openapi.yaml" target="_blank" rel="noreferrer">OpenAPI (authenticated, when enabled)</a> · <span className="mono">GET /api/v1/meta</span> lists routes/scopes/limits. Run-start requires an <span className="mono">Idempotency-Key</span> header.</p>
          {isAdmin ? <div style={{display:"flex",gap:"var(--space-2)",flexWrap:"wrap"}}>
            {apiPosture.enabled
              ? <Button variant="danger" loading={postureBusy} onClick={() => void setPosture({enabled:false},"REST API disabled.","api")}>Disable REST API</Button>
              : <Button variant="primary" loading={postureBusy} onClick={() => void setPosture({enabled:true},"REST API enabled.","api")}>Enable REST API</Button>}
            {apiAckLive
              ? <Button loading={postureBusy} onClick={() => void setPosture({revokeAck:true},"API plaintext acknowledgement revoked.","api")}>Revoke API ack</Button>
              : <Button loading={postureBusy} onClick={() => void setPosture({ackPlaintextDays:30},"API plaintext acknowledged 30 days.","api")}>Acknowledge API plaintext 30d</Button>}
          </div> : <p>Only an api:admin can change this posture.</p>}
        </>)}
      </Card>

      {created ? (
        <div role="alert" style={banner("info")}>
          <strong>Copy this token now — it will not be shown again.</strong>
          <div className="mono" style={{ wordBreak: "break-all", margin: "var(--space-2) 0" }}>
            {created.token}
          </div>
          <Button onClick={() => {
            void navigator.clipboard?.writeText(String(created.token));
            toast.success("Token copied.");
          }}>Copy token</Button>{" "}
          <Button onClick={() => setCreated(null)}>I have saved it</Button>
        </div>
      ) : null}

      <Card>
        <h3>Create a token</h3>
        <p>
          Scopes are limited to what your own role allows (read/run plus
          git:write). Expiry is mandatory — default 90 days, maximum{" "}
          {data?.policy?.maxExpiryDays ?? 365} days.
        </p>
        <TextField id="token-name" label="Name" value={name}
          onChange={(e) => setName(e.target.value)} placeholder="e.g. ci-git" />
        <TextField id="token-expiry" label="Expiry (days)" value={expiryDays}
          onChange={(e) => setExpiryDays(e.target.value)} />
        <TextField id="token-repos" label="Repo allowlist (optional, comma-separated slugs)"
          value={repos} onChange={(e) => setRepos(e.target.value)}
          hint="Empty means all repositories the scope allows." />
        <fieldset style={{ border: "none", padding: 0, margin: "var(--space-3) 0" }}>
          <legend>Scopes</legend>
          {grantableForMe.length === 0 ? (
            <p>Your role holds no token-grantable scopes.</p>
          ) : grantableForMe.map((scope) => (
            <label key={scope} style={{ display: "inline-flex", gap: 6, marginRight: 14, marginBottom: 6 }}>
              <input type="checkbox" checked={scopes.has(scope)}
                onChange={(e) => {
                  const next = new Set(scopes);
                  if (e.target.checked) next.add(scope); else next.delete(scope);
                  setScopes(next);
                }} />
              <span className="mono">{scope}</span>
            </label>
          ))}
        </fieldset>
        <Button variant="primary" loading={busy}
          disabled={!name.trim() || scopes.size === 0}
          onClick={() => void create()}>
          Create token
        </Button>
      </Card>

      <Card>
        <h3>{showAll ? "All users' tokens" : "Your tokens"}</h3>
        {isAdmin ? (
          <label style={{ display: "inline-flex", gap: 6, marginBottom: 8 }}>
            <input type="checkbox" checked={showAll}
              onChange={(e) => setShowAll(e.target.checked)} />
            Show all users (api:admin)
          </label>
        ) : null}
        {tokens.length === 0 ? (
          <EmptyState title="No tokens yet"
            description="Create one above. It authenticates Git smart HTTP when that surface is enabled; the REST API is not available yet." />
        ) : tokens.map((t) => (
          <div key={t.id} style={{
            display: "flex", gap: "var(--space-2)", alignItems: "center",
            flexWrap: "wrap", padding: "6px 0",
            borderBottom: "1px solid var(--surface-border)",
          }}>
            <strong>{t.name}</strong>
            <span className="mono">mol_{t.prefix}_…</span>
            <Badge tone={statusTone(t.status)}>{t.status}</Badge>
            {t.expiringSoon ? <Badge tone="warning">expires in {t.daysToExpiry}d</Badge> : null}
            {t.neverUsed ? <Badge tone="info">never used</Badge> : null}
            {t.stale && t.status === "active" ? <Badge tone="warning">stale</Badge> : null}
            <span>owner {t.ownerUsername}</span>
            <span className="mono">{(t.scopes ?? []).join(", ")}</span>
            <span>expires {fmtWhen(t.expiresAt)}</span>
            <span>last used {fmtWhen(t.lastUsedAt)}</span>
            {t.status === "quarantined" && isAdmin ? (
              <Button onClick={() => void release(t.id)}>Release quarantine</Button>
            ) : null}
            {t.status !== "revoked" ? (
              <Button variant="danger" onClick={() => setRevokeId(t.id)}>Revoke</Button>
            ) : null}
          </div>
        ))}
      </Card>

      {isAdmin ? (
        <Card>
          <h3>Token policy (api:admin)</h3>
          <p>Policy can only tighten the plan bounds, never widen them.</p>
          {([
            ["maxExpiryDays", "Max expiry (days, ≤365)"],
            ["maxTokensPerUser", "Max active tokens per user (≤20)"],
            ["rateReadPerMin", "Read rate /min (≤600)"],
            ["rateRunPerMin", "Run-start rate /min (≤120)"],
            ["rateGitPerMin", "Git rate /min (≤60)"],
          ] as const).map(([key, label]) => (
            <TextField key={key} id={`policy-${key}`} label={label}
              value={policyForm[key] ?? ""}
              onChange={(e) => setPolicyForm({ ...policyForm, [key]: e.target.value })} />
          ))}
          <Button variant="primary" onClick={() => void savePolicy()}>Save policy</Button>
        </Card>
      ) : null}

      <ConfirmDialog
        open={revokeId !== null}
        title="Revoke this token?"
        description="Revocation is immediate: the next request using it fails. This cannot be undone — create a new token instead."
        confirmLabel="Revoke token"
        onCancel={() => setRevokeId(null)}
        onConfirm={() => { if (revokeId) void revoke(revokeId); }}
      />
    </div>
  );
}
