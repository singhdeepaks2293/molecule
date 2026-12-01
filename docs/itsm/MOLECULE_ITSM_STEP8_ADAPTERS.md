# Molecule ITSM — Step 8: External Adapters (8 Platform Adapters)

Status: **implemented** (2026-12-01). Builds on the Step 7 adapter framework
(`MOLECULE_ITSM_ADAPTER_FRAMEWORK.md`); it does not rebuild it. Step 7's
registry, per-instance connections, typed connection tests, versioned
mappings, inbound-only poller, review queue, and error taxonomy are reused
unchanged. Step 8 adds only per-platform data and logic in
`rust/src/itsm_step8.rs`, plus two read-only IPC methods and Integrations UI.

## What Step 8 does not do

- **No live tenant connections.** No credentials exist and no real platform
  is reachable. Connection testing runs only against a local loopback stub
  in tests. Nothing in the per-platform dossiers is verified against a live
  tenant; dossier confidence varies (ManageEngine lowest, low-medium).
- **No TLS client crate (OPEN-7-1, still open).** `https:` is still refused
  by the Step 7 transport, so real (non-loopback) platform connections
  cannot work yet. Adding a TLS/HTTP client crate is a user decision under
  the no-dependency-without-approval policy; no crate was added in Step 8.
- **No webhook listener ships** (D-13, polling/outbound-only by default).
  The Step 7 security design exists; a listener is opt-in and needs its own
  commissioning. Jira's verified dynamic-webhook API is noted in its
  profile; polling stays the default.
- **No numeric quota is coded against any platform.** The research found no
  codable quota for any of them. Documented limits are recorded as
  informational notes in the profiles and are never enforced. The only
  per-platform numeric behaviour is the 429 backoff default when no
  `Retry-After` header is present: 300 s for ManageEngine (dossier
  guidance), 60 s elsewhere.
- **Poller stays incidents-only.** Step 7's scope limit is kept; if an
  adapter needs another aggregate to be meaningful, that is recorded as an
  open item, not silently built. (See "Open items" below.)

## D-12 order and registry state (migration v10)

| # | Adapter | Key | Floor (S-08) | State |
|---|---------|-----|--------------|-------|
| 1 | ServiceNow | `servicenow` | Table API v2 | implemented 1.0.0 |
| 2 | BMC Helix | `helix` | Platform REST 26.2 / CMDB 23.3 read | implemented 1.0.0 |
| 3 | Jira Service Management | `jira` | Cloud platform v3 + JSM Cloud REST | implemented 1.0.0 |
| 4 | ManageEngine ServiceDesk Plus | `manageengine` | v3 | implemented 1.0.0 |
| 5 | Ivanti Neurons | `ivanti` | OData + REST V2 (`odatav2`) | implemented 1.0.0 |
| 6 | Freshservice | `freshservice` | v2 | implemented 1.0.0 |
| 7 | OpenText SMAX | `smax` | — (gated) | **not-implemented, gated (S-08)** |
| 8 | SolarWinds Service Desk | `solarwinds` | v2.1 (Accept header) | implemented 1.0.0 |

Migration v10 (`rust/src/migrations.rs`, `MIGRATION_V10_SQL`) flips the
seven adapters to `implemented`/`1.0.0` with new notes and updates the SMAX
note with the gate reason. SMAX stays `not-implemented`. `generic-rest`
(Step 7) and the custom-SDK entry are untouched. A fresh database migrates
v1–v10; a Step 7 database (v9) migrates to v10 with existing instances and
mappings intact (covered by `v9_db_upgrades_to_v10_flipping_seven_adapters`).

## SMAX gating (S-08) — a correct outcome, not a failure

An attempt was made to pin the SMAX version from verified documentation
(2026-12-01, web research): EMS REST API docs exist across releases
(docs.microfocus.com 2022.11 bulk/query pages), but the API is versioned by
product release (2022.11, 2023.05, 24.x, 25.x, 26.x), not by a URI version,
and there is no version endpoint. No version could be pinned from verified
docs, so SMAX stays registered `not-implemented`/`gated` with the reason
recorded in its profile and registry note, and
`integration.adapter.defaultMapping` for `smax` returns a typed
`unsupported` error naming the S-08 gate. Its dossier capability states are
still carried in the profile (`dossierCapabilities`) for display only.

## Capability states

Dossier "verified (docs)" maps to `supported_untested` on a real instance
(framework §3.2). Only a live probe against *this* instance promotes
`incidents.read` to `supported_verified` — the engine does that in
`capabilities_discover` when the test-path probe succeeds (probe Ok
promotes only `incidents.read`; permission-denied / temporarily-unavailable
outcomes promote nothing). Nothing is live-tested in Step 8.

## Per-adapter profiles

Profiles are static data in `rust/src/itsm_step8.rs`
(`AdapterProfile`, `profile(key)`), exposed read-only via
`integration.adapter.profile`. Each profile carries: auth methods (header
shape + secret form, never values), list/test paths, pagination kind and
page size, envelope keys, Accept header override, default 429 retry,
error notes, rate-limit notes, capability declarations (state + dossier
basis + limits), conditions, dossier basis, and confidence.

### 1. ServiceNow (`servicenow`, v2) — confidence medium-high

- Auth: `basic` (`user:password`, verified) + `bearer` (OAuth, corroborated).
- List: `GET /api/now/v2/table/incident`, `sysparm_limit`/`sysparm_offset`,
  page 100, envelope `{"result": [...]}`. Flatten: `id` ← `sys_id`,
  `updatedAt` ← `sys_updated_on`. Test path:
  `/api/now/v2/table/incident?sysparm_limit=1`.
- Default incident mapping: `short_description`→title, `description`,
  `priority` enum {1:critical, 2:high, 3:medium, 4:low, 5:low},
  `state` enum {1:new, 2:in-progress, 3:pending, 6:resolved, 7:closed,
  8:cancelled}, `category`, `sys_created_on`→createdAt,
  `sys_updated_on`→updatedAt, `number`→extension `servicenow.number`.
- Errors: v1 returns an empty list as 404, v2 as 200 + `[]` (floor is v2);
  429 honours `Retry-After` and `X-RateLimit-Rule`. Webhooks
  `unsupported` (no API-registerable webhook).

### 2. BMC Helix (`helix`, 26.2) — S-06 conditional

- Auth: `ar-jwt` only (`Authorization: AR-JWT <token>`).
- List: `GET /api/arsys/v1/entry/HPD%3AIncidentInterface`, `limit`/`offset`,
  page 100, envelope `{"entries": [...]}`. Flatten merges the `values`
  map (display-label fields); `id` ← entry id / `Request ID` /
  `Incident Number`; `updatedAt` ← `Last Modified Date`. Test path same
  with `?limit=1`.
- Default incident mapping: `Description`→title+description, `Impact`
  enum {1-Extensive/Widespread:critical, 2-Significant/Large:high,
  3-Moderate/Limited:medium, 4-Minor/Localized:low}, `Status` enum
  {New:new, Assigned:triaged, In Progress:in-progress, Pending:pending,
  Resolved:resolved, Closed:closed, Cancelled:cancelled},
  `Last Modified Date`→updatedAt, `Incident Number`→extension
  `helix.incident_number`.
- Hazards: uppercase `Q` returns all rows (lowercase `q` filters);
  wrong/missing `z1D_Action` creates the wrong object. Webhooks `unknown`
  (ITSM); CMDB subscribe mechanics unfetched.
- **S-06 conditional:** the first profile is Helix ITSM SaaS 26.2 platform
  REST API + CMDB 23.3 read, resolved conditional on the user's actual
  estate (unknown). If the estate is not SaaS 26.2, the profile switches
  and the 26.2 findings become `supported_untested` until a tenant test.
- **OPEN-8-1 (new):** the AR-JWT token is operator-obtained
  (POST `/api/jwt/login`, 1 h default lifetime) and stored as an engine
  secret; in-engine login and refresh are NOT built in Step 8. Simplified
  REST v2 (RSSO OAuth) is not implemented in v1.

### 3. Jira Service Management (`jira`, v3, Cloud only) — S-07 conditional

- Auth: `basic` (`email:api-token`) + `bearer` (OAuth 3LO).
- List: `GET /rest/servicedeskapi/request`, `start`/`limit`, page size 50,
  envelope `{"values": [...], "isLastPage": bool}`. Flatten: `id` ←
  `issueKey`, `title` ← `summary`, `status` ←
  `currentStatus.status`, `reporter` ← `reporter.displayName`,
  `description` ← `requestFieldValues` entry labelled `Description`,
  `updatedAt` ← `currentStatus.statusDate`. Test path
  `/rest/servicedeskapi/request?limit=1`.
- Default incident mapping: `title`, `description`, `status` enum
  {Open:new, Waiting for support:triaged, In Progress:in-progress,
  Pending:pending, Resolved:resolved, Closed:closed,
  Cancelled:cancelled}, `reporter`, `updatedAt`, `issueKey`→extension
  `jira.issue_key`.
- Errors: 401/403/404/412; 429 honours `Retry-After`; old `/search`
  returns 410 (search migration corroborated, not verified). Approvals
  read/write `supported_untested` (decision payload shape to confirm).
  Webhooks `supported_untested` (verified API; no listener ships).
- **S-07 conditional:** Jira Cloud only in v1. Data Center is gated on
  the estate plus a separate DC verification pass; it is not built.

### 4. ManageEngine ServiceDesk Plus (`manageengine`, v3) — lowest confidence

- Auth: `api-key` (header `authtoken`, on-prem verified; Cloud acceptance
  unverified/contradictory — tenant test F1/F2 decides) + `bearer` (Zoho
  OAuth, Cloud; the token returns `api_domain`, never hard-code a
  data-centre domain).
- List: `GET /api/v3/requests` with `input_data` JSON (`list_info`
  `row_count`/`start_index`, 1-based), page 100, envelope
  `{"requests": [...], "list_info": {"has_more_rows": bool}}`. Flatten:
  `updatedAt` ← `modified_time`/`last_updated_time` (epoch millis) else
  `created_time`. Test path with `row_count:1`.
- Default incident mapping: `subject`→title, `description`, `priority`
  enum {Critical:critical, Urgent:critical, High:high, Medium:medium,
  Low:low}, `status` enum {Open:new, In Progress:in-progress, On
  Hold:pending, Resolved:resolved, Closed:closed, Cancelled:cancelled},
  `category`, `created_time`→createdAt, `updatedAt`.
- 429 default backoff 300 s (dossier guidance). Every endpoint path is
  corroborated only; this is the lowest-confidence dossier (low-medium).

### 5. Ivanti Neurons (`ivanti`, `odatav2`)

- Auth: `rest-api-key` (`Authorization: rest_api_key=<reference-id>`; the
  key acts with the configured On Behalf Of user + In Role).
- List: `GET /api/odatav2/businessobject/incidents`, OData `$top`/`$skip`,
  page 100, envelope `{"value": [...]}`. Flatten: `id` ← `RecID`. Test
  path `?$top=1`.
- Default incident mapping (starting template — field names are
  tenant-defined, confirm against `$metadata`): `Subject`→title,
  `Description`, `Priority` enum {Critical:critical, High:high,
  Medium:medium, Low:low}, `Status` enum {New:new, Active:in-progress,
  Pending:pending, Resolved:resolved, Closed:closed,
  Cancelled:cancelled}, `Category`.
- Documented limit 100,000 calls/24 h recorded, NOT enforced. Webhooks
  `unsupported` (documented webhooks are inbound-only).

### 6. Freshservice (`freshservice`, v2)

- Auth: `basic` only, secret form `apikey:X` (API key as username, `X`
  as password).
- List: `GET /api/v2/tickets`, `page`/`per_page`, page 100, envelope
  `{"tickets": [...]}`. No flattening. Test path `?per_page=1`.
- Default incident mapping: `subject`→title, `description`, `priority`
  enum {1:low, 2:medium, 3:high, 4:critical}, `status` enum {2:new,
  3:pending, 4:resolved, 5:closed}, `category`, `created_at`,
  `updated_at`.
- Rate limits are plan-based (Starter 100 → Enterprise 500 req/min,
  secondary consensus, one conflicting source) — recorded, NOT coded.
  OAuth 2.0 is unresolved/conflicting; do not assume it.

### 7. OpenText SMAX (`smax`) — gated

See "SMAX gating" above. No API versions, no floor, no auth methods, no
list/test path, no default mapping. Auth would be a cookie token
(`Cookie: SMAX_AUTH_TOKEN=<token>`) from
POST `/auth/authentication-endpoint/authenticate/token` — not implemented
until a version pin lands.

### 8. SolarWinds Service Desk (`solarwinds`, v2.1)

- Auth: `samanage` (`X-Samanage-Authorization: Bearer <token>` — NOT the
  standard Authorization header). Version via Accept header
  `application/vnd.samanage.v2.1+json` (defaults to 2.1 without it).
- List: `GET /incidents.json`, `page`/`per_page`, page 100, envelope
  `{"incidents": [...]}` (top-level array also accepted). Flatten:
  `title` ← `name`, `category` ← `category.name`, `updatedAt` ←
  `updated_at`. Test path `?per_page=1`.
- Default incident mapping: `title`, `description`, `priority` enum
  {Low:low, Medium:medium, High:high, Critical:critical}, `state` enum
  {New:new, In Progress:in-progress, Pending:pending, Resolved:resolved,
  Closed:closed, Cancelled:cancelled}, `category`, `updatedAt`,
  `number`→extension `solarwinds.number`.
- Error special: **406 → `version_unsupported`**, never retried.
  Pagination params are unverified in official docs (secondary only).
  Rate limits Advanced 1,000/min, Premier 1,500/min recorded, NOT coded.
  Webhooks `unsupported` (zero "webhook" matches in the 23,545-line
  reference).

## Default mappings

`integration.adapter.defaultMapping` returns the default incident mapping
for an adapter (incident only; other aggregates and SMAX return a typed
`unsupported`). Default mappings are **starting templates, not verified
schemas** — field names, choice values, and statuses are per-tenant; a
tenant test must confirm them; unmapped enum values are flagged, never
guessed. All fields are inbound + external-owned; no field targets
approval, execution, or verification state (S-01/S-03 enforced — the unit
tests assert this for every default mapping). The Integrations page offers
"Load <adapter> default incident mapping" in the mapping dialog, which
fills the draft; the user still validates and activates it through the
existing mapping methods.

## Engine wiring (Step 7 framework, extended)

`rust/src/itsm_step7.rs` (platform branches, generic path untouched):

- `instance_create` validates `authMethod` against the profile: allowed
  methods globally are `api-key`, `bearer`, `basic`, `ar-jwt`,
  `rest-api-key`, `samanage`; per-adapter restricted; generic-rest keeps
  `api-key`/`bearer`/`basic`. `platform_auth_header` additionally refuses
  any method not in the profile (defence in depth).
- `instance_test_connection` uses the profile default test path and Accept
  override for platform instances.
- `capabilities_discover` probes `base + profile.test_path` via
  `http_request_accept`; discovered capabilities now carry limits and the
  INSERT stores serialized limits.
- `sync_run` uses `list_url(profile, base, page)` and advances via
  `has_more_pages` (Jira uses `isLastPage`; ManageEngine uses
  `list_info.has_more_rows`; others use the short-page heuristic
  `got >= page_size`); per-page requests use the profile Accept header;
  429 retry uses the profile default; non-2xx uses `platform_http_error`
  (SolarWinds 406 → `version_unsupported`); records via
  `extract_platform_records` (envelope + flatten per platform).
- Every adapter operation goes through engine domain operations and emits
  Step 5 outbox events; every mutation is audited.

## IPC methods (apiVersion 1)

| Method | Access | Notes |
|---|---|---|
| `integration.adapter.profile` | any signed-in user | Read-only profile for one adapter key. |
| `integration.adapter.defaultMapping` | any signed-in user | Default incident mapping; typed `unsupported` for SMAX / non-incident aggregates. |

Both are in `src/shared/ipc.ts` (`MoleculeMethod`,
`IntegrationAdapterProfile`, `IntegrationDefaultMapping`,
`IntegrationCapabilityDecl`), `src/preload/preload.ts`, and
`src/renderer/lib/api.ts`. No new permissions: the methods are read-only
and the data is public dossier material, not tenant data.

## UI (Integrations page)

- Adapters tab: honest state per adapter (`implemented` vs
  `not-implemented` with the SMAX gate reason), plus a per-adapter
  "View profile" panel (auth methods, list/test paths, pagination,
  capabilities with states, conditions, basis/confidence, rate-limit and
  error notes; SMAX shows its dossier capabilities for display only).
- Create-instance dialog: the auth-method list offers only the methods
  the selected adapter supports (loaded from its profile).
- Mapping dialog: "Load <adapter> default incident mapping" fills the
  draft from the profile template (platform adapters only).

## Decisions carried forward

S-01/S-03/S-04/S-05 apply unchanged (owner-wins, never-inbound fields,
attachments by reference, global LWW forbidden). S-02 manual review by
default; trusted auto-import stays an explicit audited Admin opt-in per
instance. D-14 standard CA validation, no TLS pinning. D-18 plaintext
HTTP loopback-only behind the explicit permission-gated setting. The
Step 7 scope limit (poller imports incidents only) is kept.

## Open items

- **OPEN-8-1** — Helix AR-JWT: in-engine login + refresh not built; the
  token is operator-obtained and stored as an engine secret. Needs a user
  decision if in-engine login is wanted (also: Simplified REST v2 / RSSO
  OAuth not implemented in v1).
- **OPEN-7-1** — still open: no TLS client crate; `https:` refused, so
  real platform connections cannot work yet. Crate pick is a user decision.
- **SMAX version pin** — still gated (S-08); needs a verified version pin
  from OpenText docs or a tenant's installed version.
- **S-06 / S-07 conditionals** — Helix SaaS 26.2 and Jira Cloud-only are
  conditional on the user's actual estate; a tenant test decides.
- **ManageEngine Cloud auth** — `authtoken` header acceptance on Cloud is
  unverified/contradictory; tenant test F1/F2 decides.
- **Jira approvals payload** — decision payload shape to confirm before
  approvals write is used (read is `supported_untested`).
- **Ivanti field names** — default mapping is a starting template;
  confirm against the tenant's `$metadata`.
- **SolarWinds pagination params** — unverified in official docs
  (secondary only); confirm on first live probe.

## Verification

- Rust unit tests: `cargo test --release` — `itsm_step8` module tests
  (11 tests: D-12 order + SMAX gated, S-08 floors, auth methods/headers,
  list URLs, extraction/flattening per dossier shape, `has_more_pages`,
  error mapping incl. ManageEngine 300 s default, default mappings,
  discovery promotion, no numeric quota coded) plus the full suite and
  the v10 migration tests (fresh DB v1–v10; v9→v10 upgrade with data
  intact; v10 re-run is a no-op).
- Stdio integration tests: `rust/tests/itsm_step8_tests.rs` — per adapter
  against a loopback stub mimicking each platform's auth/list shapes:
  registry state + version floor, connection test success / auth-failure /
  version-refusal, mapping validation (S-01/S-03), poller import of a stub
  incident as an external-owned read-only mirror (untrusted held →
  trusted import), Molecule edit of a mirror refused.
- Headless Electron checks: `scripts/step8-verify.mjs` (Part A engine
  checklist, Part B screenshots into `docs/screenshots/step8/`).
- `cargo clippy --release --all-targets`, `cargo fmt --check`,
  `npm run typecheck`, `npm run build`.
