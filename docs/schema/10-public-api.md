# Public API + API tokens (issue #34, plan v2, schema v40)

One token system, two consumers: Git smart HTTP (#78 S2, Basic
auth `username:mol_…`, **live in T2, default OFF**) and the public
REST API `/api/v1` (Bearer, T3+, not yet). T1 = token core,
T2 = Git transport, T3 = API substrate, T4 = read resources,
T5 = run-start writes.

## Token format & storage (§6.1)

`mol_<prefix>_<secret>` — prefix 16 hex chars stored clear for
lookup/display, secret 256-bit hex shown **once** at creation, stored
as `SHA-256(salt:secret)` with a per-token 128-bit salt,
constant-time compare, never logged, never in a URL, never in
audit/events (audit carries token id + prefix + scopes + expiry
only — never secret, hash or salt).

Migration **v37** (additive): `api_tokens`, `api_token_policy`
singleton, `api_posture` (surfaces `api`/`git` seeded disabled).
Permission `api:admin` Admin-only (68 → 69). Rollback below v37:
tables absent, all tokens stop authenticating; re-upgrade from a
pre-v37 backup starts with zero tokens — no resurrection.

## Grantable scopes (§6.3, deny-by-default)

Rust const `TOKEN_GRANTABLE_PERMISSIONS` in `rust/src/tokens.rs` —
exactly **23** scopes, read/run plus `git:write`/`sot:write` as the
write exceptions (`sot:admin` never grantable, #83 T1):

`aaa.intent:read`, `device:backup:read`, `itsm.incident:read`,
`itsm.change:read`, `itsm.problem:read`, `itsm.request:read`,
`itsm.cmdb:read`, `itsm.catalog:read`, `itsm.sla:read`,
`itsm.knowledge:read`, `itsm.approval:read`, `events:read`,
`workflow:read`, `relay:read`, `checks:read`, `qapp:read`,
`qapp:run`, `assurance:read`, `assurance:run`, `git:read`,
`sot:read`, `sot:write`,
`git:write`.

Anything unlisted is denied at mint (422 naming the scope) and
treated as absent at verify — including all `*:admin`, `audit:read`,
`secret:reference:read`, `vault:*`, `update:admin`, `git:admin`,
`api:admin` itself, and permissions added later. Adding a scope =
reviewed plan version + const + docs in one commit.

## Lifecycle (§6.2, §6.4–6.6)

- **Self-mint**: any signed-in user, session only, own tokens,
  scopes ⊆ allowlist ∩ own live permissions. **`api:admin`** is
  narrow: list/revoke others' tokens, mint for service accounts
  (explicit `serviceAccount=true` attestation, created-by recorded;
  human users self-mint), set policy (tighten-only), posture,
  quarantine release. `api:admin` confers no data access.
- **Expiry mandatory**: default 90 d, max 365 d (policy may shorten).
  No never-expires. Expired/revoked/quarantined/unknown/bad-secret
  are indistinguishable to the caller (`invalid token`).
- **Revocation immediate.** Rotation = create-new/revoke-old.
- **Owner-intersect at every verify**: effective scopes = stored ∩
  allowlist ∩ owner's *live* role permissions; owner demoted ⇒
  token shrinks; owner disabled/deleted ⇒ token dead. Approver (no
  git permission) cannot mint a usable git token.
- **Quarantine**: a token whose stored instance id differs from the
  running instance (restored/cloned DB) is quarantined on verify,
  denied, releasable only by `api:admin`. Malformed hash/salt
  denies, never guess-verifies.
- **Limits**: max 20 active tokens/user (policy may lower), name
  ≤ 80 chars, repo allowlist ≤ 100. Rate substrate: in-memory
  fixed-window buckets 600 read / 120 run / 60 git per minute per
  token (policy may lower); `RATE_LIMITED` error. Restart resets
  throughput buckets.
- **Durable auth-failure lockout** (v39 `api_auth_failures`): 20
  verify failures for one (source, prefix) within 15 min locks
  that pair for 15 min — correct secret also refused, same
  oracle-free `invalid token`; failures while locked never extend
  the lock; a success clears the row; restart does not reset it.
  Prefix only is stored, never secret/hash. Sweep prunes stale rows.
- **Cleanup sweep** (`api.token.sweep`, api:admin): wipe hash/salt
  of revoked/expired tokens after 30 d, purge tombstones after 1 y,
  expire plaintext acks; aggregate-count audit.
- Last-used tracked at minute granularity; GUI flags never-used,
  stale (>90 d) and expiring-soon (≤14 d) tokens.

## RPC surface (internal, session-only management)

| Method | Who | Notes |
|---|---|---|
| `api.token.create` | session (self; api:admin + serviceAccount for others) | returns token once + warning |
| `api.token.list` | session (own; `all:true` api:admin) | metadata only, grantable scopes, policy, posture |
| `api.token.revoke` / `revokeAll` | owner or api:admin | immediate |
| `api.token.releaseQuarantine` | api:admin | re-homes instance id |
| `api.token.policy.get` / `set` | session / api:admin | set is tighten-only |
| `api.token.sweep` | api:admin | §6.6 cleanup |
| `api.token.verify` | **internal only** | see below |

Token auth is refused on session surfaces by construction (a
`mol_…` value never matches a session hash), so a token can never
mint, manage or widen tokens. Session auth will be refused on
`/api/v1` and git endpoints when those transports land (T2/T3).

`api.token.verify` is the engine-side verification path for T2/T3
(username binding, required-scope and repo-allowlist checks, rate
bucket, audit actor `api-token:<id>`). In T1 it is session-gated so
the web bridge cannot be used as a token oracle; **T2 must give the
web tier its own internal authentication before calling verify
without a session**, and must not expose verify on any public
surface.

## Transport posture (not enabled in T1)

Defaults: API disabled, loopback bind; Git HTTP flag off. LAN use
requires reverse-proxy HTTPS (preferred) or the expiring (≤30 d),
per-surface, audited plaintext acknowledgement of plan §5.3 —
tokens over plain HTTP on a LAN are sniffable by anyone on the
segment. The GUI token panel carries this warning permanently.

## T3 API substrate (schema v40)

`GET /api/v1/meta|health|openapi.yaml` only (resources T4/T5).
Web bridge forwards `/api/v1/*` over dedicated api Unix socket
(`MOLECULE_API_RPC_SOCKET`, Docker `/run/molecule-app/api.sock`);
only `api.http.request` exists there, browser RPC cannot call it.
Rust route table + NEVER list in `rust/src/public_api.rs`;
hand-authored `docs/schema/openapi.yaml` embedded, bijection test.
Posture: `api` surface disabled by default, separate enable +
plaintext ack (≤30d, optional CIDR) like git; master switch
`MOLECULE_API_HTTP_ENABLED` (compose ships 1, posture off).
Bearer token verified in-engine, rate/audit per call, requestId
echoed. Error envelope `{error:{code,message,requestId}}`, body
cap 1 MiB. Cursor pagination + ETag=`expectedVersion` helpers
(limit 50/200, If-Match missing 428/mismatch 412/wildcard 422)
ready for T4/T5. Migration v40 `api_idempotency` dedicated
retained-result replay table (24h, claim/complete/abandon,
reuse 422, in-flight 409); sweep prunes expired.

## T4 read resources

Curated GET-only routes (scope in OpenAPI `x-required-scope`, all
from the 23-scope allowlist; missing scope 403, NEVER routes 404):
`git/repos[/{id}[/refs]]` (git:read, repo allowlist honoured,
404-oracle), `devices[/{id}]` + `itsm/cmdb/cis[/{id}]`
(itsm.cmdb:read), `scripts[/{id}[/runs]]` (qapp:read),
`checks/packs` (checks:read), `checks/definitions[/{id}]` +
`checks/runs[/{id}]` (assurance:read), `workflows[/{id}]` +
`workflow-runs[/{id}]` (workflow:read),
`itsm/incidents|changes|problems|requests[/{id}]` (matching
itsm.*:read), `events` (events:read, ids/type/entity only — no
payload). Lists use cursor pagination `{items,nextCursor}`
(limit 50 default/200 max, unknown query 422); details carry
`ETag: "<version>"`. Projections are safe-column allowlists in
`public_api.rs` SPECS plus recursive scrub of secret-named JSON
keys — no credential/vault/audit/token data is routable.

## T5 run-start writes

Only two mutating routes in v1, both run-start, both
published-version-only (a token never bypasses publish/approval
gates or test-runs drafts; actor permissions = token scopes, not
the owner's full role):

- `POST /api/v1/scripts/{id}/runs` (`qapp:run`) body
  `{version?, input?}` — unknown fields 422.
- `POST /api/v1/checks/runs` (`assurance:run` **and**
  `itsm.cmdb:read`) body `{definitionId, version?, target?,
  baseline?}`.

`Idempotency-Key` header is **required**: retained-result replay
for 24 h (`Idempotency-Replayed: true`, never re-executes), same
key + different body 422 `IDEMPOTENCY_KEY_REUSE`, in-flight
duplicate 409 + `Retry-After`; validation/permission failures are
not retained. Optional `If-Match: "<currentVersion>"` pins the
definition version (mismatch 412, wildcard/weak 422). Success is
201 with the scrubbed run record; every start/replay/denial is
audited as `api-token:<id>` with route template + requestId, no
body/secret/hash. Run bucket rate limit applies.

Not in v1: workflow start/signal/cancel (no `workflow:run` scope
is grantable), ITSM writes, definition publish, git repo
create/delete via token. `git:write`/`sot:write` are the write scopes (SoT CRUD in 11-sot.md);
run scopes start published work only. Examples:

```bash
curl -H "Authorization: Bearer $TOKEN" -H "Idempotency-Key: $(uuidgen)" \
  -d '{"input":{"n":21}}' http://127.0.0.1:7689/api/v1/scripts/double-it/runs
curl -H "Authorization: Bearer $TOKEN" -H "Idempotency-Key: $(uuidgen)" \
  -d '{"definitionId":"device-up"}' http://127.0.0.1:7689/api/v1/checks/runs
```
