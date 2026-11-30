# Molecule ITSM — Adapter Framework (Track E)

> **Status: RESEARCH AND DOCUMENTATION ONLY — NOT IMPLEMENTED.**
> No adapter, adapter SDK, capability registry, or integration instance
> exists in the repo today. Vendor device adapters are explicitly out of
> scope for the current phase, and no ITSM adapter has been built. This
> document specifies the framework a future approved phase should build
> adapters *inside*, so ten adapters do not become ten different
> architectures.
>
> Labelling: **[VERIFIED]** checked against the current repo;
> **[ASSUMPTION]** adopted premise; **[RECOMMENDATION]** proposal;
> **[UNRESOLVED]** needs a decision. All JSON / interface sketches are
> illustrative documentation, not code.
>
> Companion: `MOLECULE_ITSM_GENERIC_REST_OPENAPI_ADAPTER.md` (the generic
> adapter in detail), `MOLECULE_ITSM_SYNCHRONIZATION_ENGINE.md` (what
> drives adapters), `MOLECULE_ITSM_CANONICAL_NORMALIZATION.md` (mappings).

## 1. Scope: ten platforms [RECOMMENDATION]

The framework covers ten adapter targets. **[ASSUMPTION]** The list is
reconstructed from the commissioning task (external ITSM adapters named
in the master spec: ServiceNow, BMC Helix, Jira Service Management,
ManageEngine, Ivanti, Freshservice, OpenText SMAX, SolarWinds, plus the
generic REST/OpenAPI adapter) with the tenth being the **future custom
SDK** (user-built adapters). The coordinator should confirm this list
against the master spec §6 before plan approval — if the spec names a
different tenth platform, this list is wrong and must be corrected, not
defended.

| # | Platform | Notes |
|---|---|---|
| 1 | **ServiceNow** | Reference ITSM platform; table API + webhooks; richest capability set. Expect the deepest mapping work (priority/state semantics). |
| 2 | **BMC Helix** | Helix ITSM (Remedy lineage); REST API; Smart IT concepts map to canonical fields with care. |
| 3 | **Jira Service Management** | Jira Cloud/Server APIs; issue-type → aggregate mapping is configuration, not assumption (a Jira "Incident" is not automatically a Molecule incident). |
| 4 | **ManageEngine ServiceDesk Plus** | REST API; on-prem/cloud variants differ — the adapter must declare which deployment it supports. |
| 5 | **Ivanti Neurons for ITSM** | REST API; tenant-scoped. |
| 6 | **Freshservice** | REST API; simpler model — a good second adapter after ServiceNow, not a reason to under-design the framework. |
| 7 | **OpenText SMAX** | REST API; service-catalogue concepts need explicit mapping. |
| 8 | **SolarWinds Service Desk** | REST API (formerly Samanage lineage); discovery/CMDB overlap needs care (see §7). |
| 9 | **Generic REST / OpenAPI** | Any REST API described by OpenAPI — see the dedicated doc. The framework treats it as a first-class adapter, not a hack. |
| 10 | **Custom SDK (future)** | A supported path for user/partner-built adapters implementing the SDK surface (§5). No custom adapter ships in the first phase; the SDK surface is designed now so first-party adapters do not accidentally depend on internals a custom adapter cannot use. |

**Multiple instances per product [RECOMMENDATION]:** each platform may
have several configured instances (e.g. ServiceNow prod + ServiceNow
dev; two Jira sites). Instances are independent: separate credentials
(secret references, never values in config), separate direction/
ownership/mappings, separate health, separate rate limits, separate
sync state. An instance failure never affects another instance, and
disabling one instance never disables the product.

**Out of scope for this framework (do not smuggle in):** vendor *device*
adapters (IOS/IOS-XE/NX-OS/EOS/Junos/Fortinet/Palo Alto device CLI/API
adapters) — explicitly out of scope for the current Molecule phase
**[VERIFIED]**; the ITSM adapter framework must not depend on them, and
device execution stays behind approval → execution → verification.
TACACS+/RADIUS protocol servers are likewise not adapters in this sense
**[VERIFIED]** — they are protocol servers, `not-implemented`, and this
framework does not pretend otherwise.

## 2. Instance model [RECOMMENDATION]

Every configured integration is an **instance** with this identity
(all fields required unless marked optional):

```jsonc
// ILLUSTRATIVE
{
  "instance_id": "inst_snow_prod_01",   // stable, unique, never reused after delete
  "vendor": "servicenow",               // platform key from §1
  "product": "ServiceNow ITSM",
  "deployment": "cloud",                // cloud | on-prem | hybrid (per platform)
  "api_family": "table-api",            // which API surface the adapter uses
  "api_version": "v2",                  // version of the external API, as the adapter knows it
  "profile": "itsm-core",               // named capability/mapping profile (optional)
  "adapter_version": "1.4.0",           // version of THIS adapter implementation
  "display_name": "ServiceNow Production",
  "enabled": true,
  "config": { /* per-adapter config, validated against its config schema (§5) */ },
  "auth_ref": "secret://…",             // reference only — never a credential value
  "direction_defaults": { /* see Synchronization doc §2.2 */ },
  "created_by": "…", "created_at": "…", "updated_at": "…"
}
```

Rules:

- `instance_id` is stable across adapter upgrades; renaming a display
  name never changes identity (correlation records point at
  `instance_id`).
- `adapter_version` is recorded on every sync run and event the instance
  produces, so a regression can be attributed to an adapter version.
- Deleting an instance tombstones it (correlations become `disabled`
  with reason; credentials are revoked/deleted per the secret lifecycle)
  — it never silently orphans correlation records that later re-import
  as "new".
- Configuration changes are versioned and audited (who changed what,
  when); a config change that alters direction or ownership requires the
  same authorization as a direction change (Synchronization doc §2.2).

## 3. Capability discovery and the 7 capability states [RECOMMENDATION]

An adapter must be able to say, per capability, what it can actually
do *against this instance, right now* — discovered, not assumed from
the vendor's marketing. Discovery runs at connect time, on demand
("test connection"), and periodically (or when the platform reports a
version change).

### 3.1 Capability dimensions (proposed)

`incidents.read/write`, `changes.read/write`, `problems.read/write`,
`requests.read/write`, `cmdb.read/write`, `comments`, `worklogs`,
`attachments`, `webhooks`, `incremental_poll`, `bulk_import`,
`bulk_export`, `sla.read`, `approvals.read/write`, `knowledge.read`,
`users.read`, `groups.read`. The exact list is frozen at plan approval;
adapters declare the subset they implement, and discovery confirms the
subset against the live instance.

### 3.2 The 7 states (spec §6.2, verbatim)

**[CORRECTED 2026-12-01]** The state set below is spec §6.2 verbatim.
An earlier draft of this document proposed a different seven
(`supported / partial / unsupported / not_configured /
not_implemented / disabled / unknown`), aligned with the
`ServiceState` vocabulary in `src/shared/ipc.ts`. That proposal
was wrong: §6.2 defines its own seven capability states, and the
eight API dossiers already use them (each dossier's "Capability
states (spec §6.2)" section). `ServiceState` (`running / stopped /
degraded / unavailable / not-configured / not-implemented`) remains
the vocabulary for *service* health; it is not the capability
vocabulary. Do not implement against the old proposed names.

Identifiers are snake_case. Display names are the spec's words.

| # | State | Meaning | UI treatment |
|---|---|---|---|
| 1 | `supported_verified` | **Supported and verified.** The capability has been verified against *this instance* — by a live probe (e.g. a successful read, a confirmed endpoint) or by a tenant test recorded against this instance — and it works. | Enabled normally. The verification basis (probe/test, date, instance release) is recorded and shown. |
| 2 | `supported_untested` | **Supported but not tested on this instance.** The platform/API is known to support the capability (vendor documentation, another instance, or the dossier's docs-verified finding), but it has **not** been verified against this instance. | Enabled, flagged as untested on this instance. The user is told it is untested before first use; first successful use (or an explicit test) promotes it to `supported_verified`. It is never displayed as verified. |
| 3 | `unsupported` | **Unsupported by product/API.** The platform or the API surface cannot do this. This is a property of the product/API, not of the configuration and not of the operator's permissions. | Disabled with the reason. Attempting it returns structured `UnsupportedCapability`. |
| 4 | `permission_denied` | **Permission denied.** The capability exists and the adapter implements it, but the authenticated identity on this instance lacks the permission/role/ACL to use it. | Disabled with the exact missing permission/role named where the platform reports it, and how to grant it. **This is NOT `unsupported`:** the platform can do it; this identity may not. Re-check after a permission change — a permission grant can move this state to `supported_verified`/`supported_untested` without any code change. |
| 5 | `not_configured` | **Not configured.** The capability could work, but something required is not set up on this instance (missing mapping, missing webhook registration, missing feature enablement, missing required field). | Disabled with the specific missing configuration named. Configuring it can move the state to a supported state; no platform change is needed. |
| 6 | `temporarily_unavailable` | **Temporarily unavailable.** The capability is supported and configured, but it cannot be used right now: the platform is down, rate-limited, degraded, or a dependency (network, token service) is failing. This is **transient** — it is expected to clear on its own or after the outage. | Disabled with the transient reason and the last-good time; retried by the sync/health machinery per the retry policy. It is never recorded as a permanent property of the platform, and it must never be used to conclude the capability is unsupported. If it persists beyond the retry budget, health degrades and a human is alerted — the state itself does not change to `unsupported`. |
| 7 | `unknown` | **Unknown / not discoverable.** Discovery has not run, failed, returned no usable answer, or its result is stale — so Molecule does not know whether the capability works on this instance. | Disabled until discovery succeeds; `unknown` never renders as `supported` and never permits a write. |

Distinctions the spec demands (do not blur them):

- **Verified vs untested (`supported_verified` vs
  `supported_untested`).** "The vendor documents it" is
  `supported_untested` at best. Only a probe or tenant test against
  *this* instance earns `supported_verified`. The dossiers use
  "Supported and verified (docs)" to mean verified in official
  documentation during the review — **not** live-tested — so a
  dossier's "verified (docs)" finding maps to `supported_untested`
  for a real instance until that instance is probed or tenant-tested.
- **`permission_denied` is NOT `unsupported`.** Conflating them
  hides a fixable access problem behind a permanent-looking verdict
  and misleads the operator into abandoning a capability that a
  role grant would enable. The two states have different remedies
  (grant a permission vs. change platform/adapter) and must be
  recorded and displayed differently.
- **`temporarily_unavailable` is transient.** It describes *now*,
  not the platform. It must carry a timestamp and a retry, and it
  must not be persisted as a lasting capability verdict. A
  capability that is down today and up tomorrow passes through this
  state and back; a capability that is never available is
  `unsupported`, `permission_denied`, or `not_configured` — never
  permanently `temporarily_unavailable`.
- **Limits are not a state.** A capability that works with limits
  (read-only fields, no bulk, paginated only) is
  `supported_verified` or `supported_untested` **with its limits
  listed** in the capability record — there is no `partial` state
  in §6.2. Limits are data on the capability, not a seventh-and-a-
  half state.
- **Administrative disable is not a capability state.** Disabling
  an instance (policy or operator choice) is an instance-level
  control (§6 step 7): it pauses traffic and refuses operations
  with an instance-disabled reason. It does not rewrite the
  capability states, which keep their last discovered values so
  re-enabling the instance restores the known picture instead of
  forcing full re-discovery from `unknown`.
- **"Not implemented yet" is not a capability state either.** If
  the adapter does not implement a capability, record it as
  `unsupported` with the reason naming the adapter gap ("adapter
  does not implement X yet — roadmap"), not the platform. The
  Phase C TACACS+/RADIUS `not-implemented` treatment is a
  *service* state, not a capability state, and does not transfer.

Rules:

- Capability state is **per instance, per capability**, discovered live
  where possible (a cheap probe: e.g. read one record, check the
  webhook endpoint exists) and declared-with-evidence where a live
  probe is impossible (the adapter states what it attempted and what
  the platform answered).
- A capability whose state is anything other than
  `supported_verified` / `supported_untested` must refuse the
  operation with a typed `UnsupportedCapability` error (capability,
  state, reason, what *is* supported, how to enable it if
  applicable) — never a generic failure, never a fake success.
  `supported_untested` permits the operation (that is what
  "supported" means) but the UI flags it as untested on this
  instance, and its first failure attributable to the platform
  demotes it (to `permission_denied`, `temporarily_unavailable`,
  or `unsupported`, as the evidence dictates) rather than being
  retried as if verified.
- Capability changes emit `itsm.integration.capability_changed`
  (Catalogue doc §9) and are visible in instance health.

### 3.3 Mapping from the superseded proposed names (§6.2 correction, 2026-12-01)

| Old proposed name (superseded — do not use) | §6.2 name | Note |
|---|---|---|
| `supported` | `supported_verified` **or** `supported_untested` | Split: re-classify by evidence. "Discovered working" by a live probe/test → `supported_verified`; documented or seen elsewhere but not probed on this instance → `supported_untested`. Never map 1:1 to `supported_verified`. |
| `partial` | `supported_verified` / `supported_untested` **+ limits listed** | No `partial` state in §6.2. Record the limits on the capability record. |
| `unsupported` | `unsupported` | Unchanged. |
| `not_configured` | `not_configured` | Unchanged. |
| `not_implemented` | `unsupported` (reason: adapter gap) | No `not_implemented` capability state in §6.2. Keep the roadmap note in the reason, not the state. |
| `disabled` | *(no capability state)* — instance-level disable | Disabling is an instance control; capability states keep last discovered values. |
| `unknown` | `unknown` | Unchanged. |

## 4. Adapter SDK surface [RECOMMENDATION]

The SDK is the contract every adapter (first-party and custom) programs
against. It is deliberately **not one giant trait** forcing every
provider to implement every capability: it is a small core trait plus
opt-in capability traits, so a platform that cannot do attachments does
not have to stub an attachments method that lies about support.

### 4.1 Core (every adapter)

- **Identity** — `vendor`, `product`, `api_family`, `adapter_version`,
  supported `api_version`(s); a stable adapter key.
- **Compatibility profile** — which platform versions/deployments the
  adapter supports, and how it detects them (version endpoint, feature
  probe); unsupported platform versions are refused at connect time
  with a clear error, not discovered mid-sync.
- **Config schema** — a declarative (JSON-Schema-style) schema for the
  instance config: fields, types, required/optional, defaults, secrets
  marked as secret references. The UI renders the config form from the
  schema; the engine validates config against it before saving.
  Secrets are references (`secret://…`), never values, in config.
- **Secure auth provider** — how the adapter authenticates (OAuth2,
  API key, basic-over-TLS, mutual TLS where supported), token storage
  (secret store only), token refresh, and credential rotation hooks.
  The adapter never logs a credential, never puts one in an event, and
  never persists one outside the secret store.
- **Health checks** — liveness (can we reach the platform?) and
  readiness (can we do useful work — auth valid, required permissions
  present?) as separate checks, mapped to `ServiceState`.
- **Typed errors** — every failure is a typed error (see §6.3), never a
  bare string; retryable vs. terminal is part of the type.

### 4.2 Capability traits (opt-in, per capability)

An adapter implements only the traits its platform supports; the
capability registry (§3) is derived from which traits are implemented
+ live discovery:

- **CRUD / transitions (where supported)** — create/read/update per
  aggregate, with state-transition calls (not just field writes —
  transitions go through the platform's workflow, not around it).
- **Comments / worklogs / attachments** — add/list, with size/type
  limits declared; attachments travel by reference where possible,
  never embedded in events.
- **Webhook validation** — verify signatures, timestamp windows, replay
  protection; parse the platform's webhook envelope into the inbound
  pipeline's input (Normalization doc §5, steps 1–2).
- **Incremental polling** — cursor-based change feed (cursor type,
  watermark field, page size); full-list fallback declared explicitly.
- **Rate-limit / retry hints** — the adapter declares the platform's
  limits (requests/min, concurrency, bulk sizes) and surfaces
  `Retry-After` / quota headers to the sync engine, which enforces them.
- **Field/schema discovery** — list the platform's fields, types, and
  enum values for mapping (feeds the mapping UI; a mapping built on
  guessed field names is a defect).

### 4.3 What the SDK forbids

- No adapter writes canonical records, SQLite, the audit chain, or the
  outbox directly. Adapters produce *normalized-input* (or raw payloads
  for the pipeline) and return typed results; the engine persists.
- No adapter executes scripts, evaluates embedded code, or treats
  platform-provided data as code (see the Generic REST/OpenAPI doc for
  the OpenAPI case — the rule is general).
- No adapter holds credentials in memory longer than needed, and none
  caches a credential to disk outside the secret store.
- No adapter invents data: if the platform has no value, the adapter
  returns "absent", not a plausible-looking default.

## 5. Rust requirements (§15.1) [RECOMMENDATION]

These apply to the adapter framework and every adapter implementation
in Rust. They are design requirements for the future phase, not claims
about current code.

1. **Typed entities and IDs** — newtypes, not bare strings: `IncidentId`,
   `InstanceId`, `CorrelationId`, `EventId`. Parsing/validation at the
   boundary; the interior never re-validates.
2. **State machines** — lifecycle/approval/execution/verification/sync
   transitions as explicit, enumerated transitions (illegal transition =
   compile-time or typed-runtime error, never a silent write).
3. **Transactions** — domain write + outbox + audit in one SQLite
   transaction (Architecture doc §5.1); adapter operations that span
   systems use the outbox + idempotency keys, never distributed
   transactions (which do not exist here).
4. **Error taxonomy** — typed errors with at least: `Validation`,
   `PermissionDenied`, `UnsupportedCapability`, `NotFound`, `Conflict`,
   `RateLimited { retry_after }`, `Transient { source }`, `Terminal`,
   `AuthFailed`, `Timeout`. Every error maps to a user-safe message
   (no internals, no secrets) at the API boundary, mirroring the
   existing `ApiError` pattern in `src/shared/ipc.ts` [VERIFIED].
5. **Async clients** — HTTP clients are async with explicit timeouts;
   no unbounded blocking calls on the engine's request path. **[NOTE]**
   This interacts with the unresolved async-runtime decision
   (Architecture doc §11.1): the framework must not assume `tokio`
   until its adoption is approved; `async` here means "non-blocking
   with timeouts and cancellation", and the runtime choice is a
   plan-approval decision.
6. **Bounded concurrency** — per-instance concurrency caps (default
   recommendation: 4 in flight per instance), a global cap, and
   back-pressure (queue, don't spawn unbounded tasks).
7. **Per-instance rate limits** — token-bucket or equivalent per
   instance, configured from the adapter's declared limits (§4.2);
   limits are enforced in the engine, not trusted to the adapter.
8. **Retry** — exponential backoff + jitter, bounded, `Retry-After`
   honoured (Architecture doc §5.3); retry state is durable, not
   in-memory.
9. **Idempotency** — every outbound mutation carries a stable
   idempotency key; adapters must pass it through and record it.
10. **Cancellation / timeouts** — every outbound call has a timeout
    (default recommendation: 30 s connect/read, per-adapter override)
    and is cancellable (sync-run cancel, instance disable, shutdown);
    a cancelled operation is a recorded outcome, not a hung thread.
11. **Versioned serialization** — all persisted/ wire shapes are
    versioned (`serde`, explicit `#[serde]` renames, additive evolution
    only); unknown fields ignored on read.
12. **Structured logs / metrics** — `tracing`-style structured events
    (instance_id, capability, outcome, latency, attempt), never
    payloads or secrets; metrics per §9 of the Architecture doc.
13. **Fixture + mock-HTTP tests** — every adapter ships fixture
    recordings (sanitized: no credentials, no customer data) and
    mock-HTTP tests covering: happy path, each typed error, rate-limit
    handling, webhook signature failure, pagination, and the
    `UnsupportedCapability` paths. No adapter is accepted without a
    test that proves it refuses what it cannot do. Live-platform tests
    are opt-in, credentials-gated, and never run in CI by default.

## 6. Lifecycle: connect → discover → configure → sync → disable

1. **Add instance** — user supplies config (rendered from the config
   schema); engine validates; credentials stored as secret references.
2. **Test connection** — auth + reachability + platform-version probe;
   result is a typed report (what worked, what did not), not a boolean.
3. **Discover capabilities** — §3; results stored per instance.
4. **Configure mappings + direction + ownership** — mapping definition
   (Normalization doc §3.2), direction (Synchronization doc §2.2),
   ownership; each versioned and approved.
5. **Sync** — import first (one-way, reviewed), then synchronize
   (ongoing, per direction). Import before sync is the recommended
   order: syncing unreviewed data propagates errors both ways.
6. **Operate** — health, lag, DLQ, reconciliation, conflict review.
7. **Disable / delete** — disable pauses all traffic (inbound webhooks
   rejected-with-explanation, outbound queue held); delete tombstones
   the instance and its correlations (§2).

## 7. Cross-cutting concerns

- **CMDB overlap:** several platforms (notably SolarWinds, ServiceNow
  Discovery) have their own discovery/CMDB. The adapter must declare
  whether it is a CMDB *source* (emits `itsm.cmdb.ci_discovered`), a
  CMDB *consumer*, or neither — and discovery-originated CIs are
  labelled with their discovery source so a human can tell a discovered
  CI from a manually created one.
- **Attachments:** size/type limits per platform, declared in the
  capability profile; attachments are fetched on demand through
  authorized calls, never bulk-downloaded into events or the outbox.
- **Audit:** adapter operations that change data are audit-logged
  through the engine (actor = instance/service identity + the user who
  triggered it where applicable). Adapter-internal diagnostics are logs,
  not audit rows — the audit chain stays for security/domain decisions.
- **Performance:** adapters page (never "list all"), stream large
  imports in chunks, and respect the dispatcher's bounded batch sizes.
  A single instance must not starve others (per-instance caps, §5.6–5.7).

## 8. Unresolved decisions (consolidated)

1. Confirm the 10-platform list against master spec §6.
2. The 7 capability-state names are now spec §6.2 verbatim (§3.2,
   corrected 2026-12-01). Remaining work: re-classify any capability
   previously recorded under the superseded proposed names per the
   §3.3 mapping, and treat dossier "verified (docs)" findings as
   `supported_untested` for a real instance until probed/tested.
3. New `integration:admin` permission vs. `service:admin` (shared with
   Architecture/Sync docs).
4. Async runtime for Rust HTTP clients (`tokio` re-adoption or alternative).
5. Exact capability dimension list (§3.1).
6. Default per-instance concurrency/timeout numbers (§5).
7. Custom-SDK delivery shape (in-process Rust trait vs. out-of-process
   sidecar) — **[RECOMMENDATION]** in-process Rust trait first; a
   sidecar/WASM model is a later decision, not a first-phase commitment.

## 9. Sources

- **[VERIFIED]** `README.md`, `docs/phase-c-contract.md`,
  `src/shared/ipc.ts` (`ServiceState`, `ApiError`, permissions),
  `rust/Cargo.toml` (crate list; `tokio` NOT adopted) — read 2026-12-01.
- Master spec §§6, 15.1 as summarized in the commissioning task (full
  spec text not in repo).
