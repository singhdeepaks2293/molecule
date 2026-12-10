# Adapters (#83 T3)

Typed adapter connections — not a generic iPaaS. Nav **Adapters**
with a tab per type: NetBox, Nautobot, GitHub, GitLab, Jira,
ServiceNow, AWX, Custom API. Each tab: connection fields
(baseUrl, vaultRef, authScheme, healthPath, allowPrivateNetwork,
allowInsecureHttp, enabled), authenticated health check, last
sync, bindings, sync runs, drift conflicts.

## Permissions / scopes

`adapter:read` (all built-in roles), `adapter:write` (Admin,
Operator; create/update/health/sync/conflict resolve),
`adapter:admin` (Admin; delete + setting the private-network /
insecure-http flags). Token scope: `adapter:read` only —
write/admin are never token-grantable, so a token can never
trigger outbound requests. REST: `GET /api/v1/adapters`,
`GET /api/v1/adapters/{id}` (adapter:read). Schema v44,
79 permissions, 12 `adapter.*` RPC methods.

## Credentials (vault refs only)

`vaultRef` is a vault secret **id**, bound to consumer
`adapter:<id>` on create/update and resolved at request time
through the vault (`system:adapter` principal). Plaintext
credential fields are refused (unknown-field + secret scan);
values are never stored on the adapter row, returned, or logged.
Auth schemes per type: token / bearer / private-token / api-key /
basic (stored `user:password`) / none (custom only).

## SSRF policy

http/https only; no URL credentials, query or fragment in
baseUrl; redirects never followed; 5 MiB response cap; health
path must be a relative path. Link-local (incl. cloud metadata
169.254.169.254), multicast and unspecified addresses are always
refused. Private/loopback/CGNAT targets need
`allowPrivateNetwork` (adapter:admin); plaintext http to a
non-loopback host needs `allowInsecureHttp` (adapter:admin).
Hostnames are resolved and **every** address checked before each
request; NetBox pagination `next` must stay on the configured
origin. Residual risk, documented not hidden: DNS could rebind
between the check and the connect (TOCTOU) — the check narrows
but does not eliminate that window. `proxyUrl` is refused in T3
rather than silently ignored.

## Health

Authenticated GET of the type's health path (NetBox/Nautobot
`/api/status/`, GitHub `/rate_limit`, GitLab `/api/v4/version`,
Jira `/rest/api/3/myself`, ServiceNow sys_user limit=1, AWX
`/api/v2/ping/`, Custom: configured path). Status is
unknown until first check (never fake-green), then
healthy/unhealthy with timestamp + message. Editing connection
fields resets health to unknown.

## Custom API: health only

T3 custom adapters do exactly one thing: GET the configured
health path. Non-GET methods and generic request execution are
refused. Constrained custom reads are a later slice.

## NetBox read sync

`adapter.sync` (NetBox only in T3; other types refuse honestly)
fetches vrfs/sites/vlans/devices/interfaces/prefixes/IPs
(paginated, caps 50 pages / 10000 items) **before** applying
anything — a fetch failure changes nothing and marks nothing
missing. Apply: binding → natural-key match → **draft** import.
External values land in the SoT sidecar
(`sot_observed_values` source=external + provenance); desired
state is never overwritten. Drift on non-draft entities becomes
an open conflict: **accept** writes the external value into
desired (sot:write, version-checked), **keep** retains desired.
Bindings not seen in a complete sync become `missing` (entity
untouched). No writeback to NetBox in T3. Sync runs record
seen/createdDraft/matched/conflicts/missing/skipped + errors.

Gaps: Nautobot/GitHub/GitLab/Jira/ServiceNow/AWX are
connection+health only; no scheduled sync; no proxy support.
