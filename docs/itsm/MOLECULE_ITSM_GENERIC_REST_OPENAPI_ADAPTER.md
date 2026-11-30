# Molecule ITSM — Generic REST / OpenAPI Adapter (Track E)

> **Status: RESEARCH AND DOCUMENTATION ONLY — NOT IMPLEMENTED.**
> No generic adapter, OpenAPI importer, or connector-definition store
> exists in the repo today. This document specifies how a generic adapter
> for arbitrary REST APIs *should* be built when the future integration
> phase is approved. It is the most security-sensitive adapter in the
> framework: it turns user-supplied API descriptions into live network
> calls, so its safety rules are constraints, not suggestions.
>
> Labelling: **[VERIFIED]** checked against the current repo;
> **[ASSUMPTION]** adopted premise; **[RECOMMENDATION]** proposal;
> **[UNRESOLVED]** needs a decision. All JSON is illustrative.
>
> Companion: `MOLECULE_ITSM_ADAPTER_FRAMEWORK.md` (framework, SDK
> surface, capability states, Rust §15.1), `MOLECULE_ITSM_CANONICAL_NORMALIZATION.md`
> (mappings), `MOLECULE_ITSM_SYNCHRONIZATION_ENGINE.md` (sync behaviour).

## 1. What the generic adapter is — and is not

**Is:** a first-class adapter (§1, #9 in the Adapter Framework doc)
that lets Molecule integrate with a REST API that has no dedicated
adapter, by importing that API's OpenAPI description, letting the user
select which endpoints and fields participate, and mapping them to
canonical ITSM records — under the same pipeline (normalization),
direction/ownership, conflict, loop-prevention, and audit rules as
every other adapter. Nothing about "generic" exempts it from those rules.

**Is not:**

- A general-purpose HTTP client, webhook sender, or scripting
  environment. It may call only the endpoints the user explicitly
  allowed, for the operations the capability model permits.
- A code-execution engine. OpenAPI is **descriptive input, not trusted
  code**: it describes endpoints; it never instructs Molecule to run
  anything, and nothing embedded in an OpenAPI document (examples,
  descriptions, extensions like `x-…` fields) is executed, evaluated,
  or treated as an instruction.
- A way to reach arbitrary internal hosts. Outbound calls are confined
  by allowlists (see §4).

## 2. Trusted OpenAPI import [RECOMMENDATION]

Importing an OpenAPI document is a privileged, deliberate act — not a
paste-and-go:

1. **User confirmation before remote retrieval.** Fetching an OpenAPI
   document from a URL is itself a network call to a user-named host.
   The UI must show the exact URL, require explicit confirmation, and
   record who confirmed it, before any fetch happens. Pasting a
   document (file upload / text paste) is the preferred path for
   untrusted sources; URL fetch is the convenience path, not the default.
   **[UNRESOLVED]** Whether URL fetch is enabled by default or behind
   an explicit opt-in — recommendation: opt-in per instance, default off.
2. **Schema parsing and validation.** The document must parse as valid
   OpenAPI 3.x (version declared; 2.0/Swagger documents are either
   converted by an explicit, validated step or refused — recommendation:
   refuse 2.0 initially, **[UNRESOLVED]**). Validation includes:
   schema conformance, resolvable `$ref`s (no remote `$ref` fetching
   without the same confirmation as §2.1 — remote refs are a classic
   SSRF/exfiltration vector), no duplicate operation IDs that collide,
   and size limits (recommendation: 5 MiB document cap, **[UNRESOLVED]**).
   A document that fails validation is rejected with the specific
   errors, not partially imported.
3. **Allowlist-first endpoint selection.** After validation, the user
   selects — explicitly, per operation — which endpoints the connector
   may call, and for what (read incident / create incident / …). The
   default selection is **none**. There is no "import all endpoints"
   button. Each selected endpoint records its method, path, and the
   capability it serves; unselected endpoints are unreachable by the
   connector, full stop.
4. **Versioned connector definitions.** The import result is a
   **connector definition**: `{ openapi_hash, openapi_version,
   selected_endpoints[], field_mappings, auth_config_ref,
   pagination, rate_limits, version, created_by, created_at }`,
   stored versioned in SQLite. Changing the OpenAPI document, the
   endpoint selection, or the mappings creates a **new version**; the
   old version stays available (rollback) and stays attached to the
   sync runs that used it. A connector definition is configuration, and
   changing it is audited like any other config change.
5. **Connection test.** Before the connector is enabled, a test call
   (read-only, against a user-chosen safe endpoint — typically the
   API's root/health or a single-record read) must succeed, and the
   result is a typed report (status, latency, auth outcome, capability
   probe results), not a bare boolean. A connector that has never
   passed a connection test cannot sync.
6. **Dry-run previews.** Before the first real sync (and on demand
   thereafter), the connector can show: the exact request it *would*
   send (method, URL, headers redacted, body) and the exact canonical
   record the response *would* produce — without sending anything or
   writing anything. Dry-run is mandatory before enabling outbound
   writes for a new connector definition version.

## 3. Field mappings, pagination, rate limits [RECOMMENDATION]

- **Field mappings** use the same mapping-definition shape as every
  adapter (Normalization doc §3.2): source path → canonical field,
  enum maps, required-field policy, state-axis mapping, ownership.
  The OpenAPI schema *informs* the mapping UI (field names, types,
  enums the schema declares) but the mapping is authored and approved
  by the user — the schema never auto-creates a mapping that writes
  data. Auto-suggested mappings (name-similarity) are suggestions the
  user confirms field by field; an unconfirmed suggestion maps nothing.
- **Pagination:** the connector declares, per selected operation, how
  the API paginates (offset/limit, cursor/next-token, page number, or
  Link headers — whichever the OpenAPI + user configuration says), with
  a page-size cap and a max-pages-per-run cap (recommendation: 100
  pages/run default, **[UNRESOLVED]**). A response that paginates
  differently from the declaration is a terminal error for that run,
  not a cue to guess a new pagination scheme mid-run.
- **Rate limits:** per-connector limits configured from the API's
  documented limits (or conservative defaults where undocumented:
  recommendation 60 req/min, **[UNRESOLVED]**), enforced by the sync
  engine (Adapter Framework §5.7), with `Retry-After` honoured.
  The connector surfaces the API's rate-limit headers where they exist.
- **Webhook verification:** if the API offers webhooks, the connector
  declares the verification method (HMAC signature header, shared
  secret via the secret store, timestamp window) in the connector
  definition; unverifiable webhooks are rejected (Normalization doc
  §5, steps 1–2). A connector with no verifiable webhook mechanism
  uses polling only, and says so in its capability state.

## 4. Security — the non-negotiable rules [RECOMMENDATION]

### 4.1 SSRF protection

The generic adapter is an SSRF machine if built naively (user names a
URL → server fetches it). Defences, all required, layered:

- **Outbound host allowlist.** Every connector definition carries an
  explicit allowlist of hosts (and, where the API needs it, ports) it
  may call. Calls to any other host are refused before DNS resolution.
  The allowlist is part of the audited connector definition; changing
  it creates a new version. Wildcards: recommendation — no wildcards
  in the first phase (**[UNRESOLVED]**; if ever allowed, only
  `*.example.com`-style suffix matches, never `*`).
- **No private/loopback/link-local targets.** Even an allowlisted
  hostname that resolves to a private, loopback, link-local, or
  metadata-service address (e.g. cloud metadata `169.254.169.254`) is
  refused. DNS is resolved by the engine and the *resolved address*
  is checked, not just the hostname string — and resolution is
  re-checked at connect time (DNS rebinding: resolve → validate →
  connect to the validated address, with a short TTL discipline).
  **[UNRESOLVED]** Exact blocked ranges (recommendation: RFC 1918,
  loopback, link-local incl. `169.254.0.0/16`, ULA, multicast,
  unspecified — the standard private/reserved set).
- **Redirect restrictions.** Redirects are followed only to allowlisted
  hosts, max 3 hops (recommendation, **[UNRESOLVED]**), and never from
  HTTPS to HTTP. A redirect to a non-allowlisted host is a terminal
  error, not a followed hop. Redirects on non-idempotent methods
  (POST/PUT/PATCH/DELETE) are not followed automatically.
- **No credentials in URLs.** Credentials go in headers (or the secret
  store), never in query strings or URL paths (which land in logs).

### 4.2 TLS, size, and timeout limits

- **TLS validation is mandatory and non-configurable in the UI.**
  Certificate validation cannot be disabled per connector, per
  instance, or by an "ignore TLS errors" checkbox. A connector that
  needs a private CA declares the CA (stored as a trusted-root
  reference, admin-approved); self-signed certificates without a
  declared CA are refused. This is a deliberate break from tools that
  offer "insecure mode" — Molecule's threat model (local-first,
  security-first, AAA authority) does not admit it.
- **Size limits:** response bodies capped (recommendation: 10 MiB per
  response, **[UNRESOLVED]**); oversize responses are a terminal error,
  not a truncated parse. Request bodies capped by the same discipline
  as event payloads (256 KiB soft cap; larger content by reference).
- **Timeouts:** connect 10 s, read 30 s defaults (per-connector
  override within a cap); every call cancellable (§5.10 of the Adapter
  Framework doc).

### 4.3 Least-privilege auth and write permissions

- **Least-privilege auth:** the connector uses the weakest credential
  that can do its selected operations (read-only credential for a
  read-only connector). The connector definition records which
  operations need write auth, and a read-only connector definition
  cannot be granted write credentials — the config schema refuses it.
- **Explicit write/delete permissions:** outbound writes and (especially)
  outbound deletes are separate, explicit grants in the connector
  definition (`allow_write: bool`, `allow_delete: bool`, both default
  `false`). A connector without `allow_write` cannot send a mutating
  request even if the mapping and direction would otherwise permit it;
  the sync engine enforces this before the adapter is invoked.
  Deletes additionally require the instance-level confirmation rule
  (Synchronization doc §4).
- **No unrestricted arbitrary HTTP.** There is no "custom request"
  feature, no free-form URL field at sync time, and no way for a
  workflow, a mapping, or an event payload to inject a URL, method, or
  header into a connector call. The callable surface is exactly the
  selected endpoints in the current connector-definition version.

### 4.4 OpenAPI is descriptive input, not trusted code

- Nothing in an OpenAPI document is executed: no `x-` extension is
  evaluated, no example value is run, no script, expression, or
  template language embedded in a description is interpreted. Field
  mappings are data (paths + enum tables), evaluated by the engine's
  own mapping code — never by evaluating a string from the document.
- OpenAPI documents are stored as data, rendered as data (escaped in
  the UI), and never used to generate code that is then executed.
  If a future phase wants code generation from OpenAPI, that is a
  separate proposal with its own security review — not an implication
  of this document.
- A malicious or malformed OpenAPI document (billion-laughs-style
  `$ref` expansion, deeply nested schemas, enormous enums) must fail
  validation within bounded time/memory (parser limits: nesting depth,
  total nodes — recommendation: depth 50, nodes 100k, **[UNRESOLVED]**),
  not hang the engine.

## 5. Connector-definition lifecycle [RECOMMENDATION]

1. **Draft** — imported + validated, endpoints selected, mappings
   drafted. Cannot sync.
2. **Tested** — connection test passed (read-only probe). Still cannot
   sync until mappings + direction + ownership are approved.
3. **Active** — approved and enabled; syncs per its direction/
   ownership. Each sync run records the definition version used.
4. **Superseded** — a newer version exists; in-flight runs finish on
   the old version, new runs use the new one.
5. **Disabled** — operator-disabled; all traffic stops (inbound
   rejected-with-explanation, outbound held); re-enable requires a
   fresh connection test if the definition changed while disabled.
6. **Retired** — tombstoned; correlations become `disabled` with reason
   (§2 of the Adapter Framework doc); credentials revoked per the
   secret lifecycle.

Versioning rule: any change to endpoints, mappings, allowlist, auth,
or write/delete grants creates a new version. Cosmetic changes
(display name) do not. The version history is the audit trail for
"what was this connector allowed to do, when".

## 6. Error handling and observability [RECOMMENDATION]

- Errors are typed per the Adapter Framework §5.4 taxonomy
  (`RateLimited { retry_after }`, `AuthFailed`, `Validation`,
  `UnsupportedCapability`, `Transient`, `Terminal`, `Timeout`).
  An OpenAPI validation failure, an allowlist refusal, a TLS failure,
  and a redirect refusal are all `Terminal` for that operation (retry
  will not help) and are reported with the specific reason — never as
  a generic "request failed".
- Every outbound call is logged structurally (method, host — never full
  URL with query params that might carry identifiers — status, latency,
  attempt), never with request/response bodies that might contain
  personal data or credentials. Bodies are available only in a
  redacted dry-run preview, on demand, to an authorized user.
- Health: per-connector health entry in the existing `health.list`
  pattern, with capability states (§3 of the Adapter Framework doc)
  and last-test / last-sync timestamps.

## 7. Unresolved decisions (consolidated)

1. URL fetch of OpenAPI documents: opt-in per instance (recommended)
   vs. enabled by default; default posture.
2. OpenAPI 2.0/Swagger: refuse (recommended) vs. convert.
3. Document size cap (5 MiB proposed), response cap (10 MiB proposed),
   pagination/rate-limit defaults, redirect hop cap (3 proposed),
   parser limits (depth 50 / nodes 100k proposed).
4. Wildcards in host allowlists: none in phase 1 (recommended) vs.
   suffix wildcards.
5. Exact blocked address ranges for SSRF (standard private/reserved
   set proposed).
6. Private-CA trust model: how a private CA is declared and approved.
7. Whether the generic adapter ships in the first integration phase or
   after the first dedicated adapter proves the framework (recommendation:
   after ServiceNow — the generic adapter's safety surface deserves a
   proven framework underneath it, not a simultaneous debut).

## 8. Sources

- **[VERIFIED]** `README.md`, `docs/phase-c-contract.md`,
  `src/shared/ipc.ts` (permissions, `ApiError`, `ServiceState`),
  `rust/Cargo.toml` — read 2026-12-01.
- Master spec §§6–7, 15.1 as summarized in the commissioning task
  (full spec text not in repo).
