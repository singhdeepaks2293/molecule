# Molecule ITSM Adapter Dossier — SolarWinds Service Desk

- **Platform:** SolarWinds Service Desk (SWSD), formerly Samanage (acquired 2019)
- **Track:** B2 (external ITSM API research, platforms 5–8)
- **Review date:** 2026-12-01
- **Reviewer role:** Research only — no code, no tenant testing performed
- **Overall confidence:** HIGH–MEDIUM (official API reference fully read; pagination and
  several write operations could not be verified from that reference — see §19)
- **API version reviewed:** v2.1 (Accept header `application/vnd.samanage.v2.1+json`);
  updates history in the reference runs to 12 Jan 2025. **Do not reverse-engineer private
  endpoints:** every endpoint below comes from the published reference at
  `apidoc.samanage.com` or from SolarWinds' own documentation site.

> Conventions: **Verified** = read in an official SolarWinds document on 2026-12-01.
> **Secondary** = reported by a non-SolarWinds source. **Unknown** = not found in any source
> read; resolve by tenant test. No endpoint in this dossier is invented.

## 1. Vendor / product / deployment

- **Vendor:** SolarWinds. **Product:** SolarWinds Service Desk (SWSD) — cloud ITSM SaaS.
- **Lineage matters:** the product was built as **Samanage**; the API still uses the Samanage
  domain, Samanage header names, Samanage media types and Samanage resource naming. All
  current documentation lives at `apidoc.samanage.com` and
  `documentation.solarwinds.com/.../swsd/...`. Do not confuse SWSD with SolarWinds **Web Help
  Desk (WHD)**, a different product with its own REST API guide (the WHD API was unavailable
  in version 2026.2.1 — irrelevant here, but a common search-result trap).
- **Deployment:** cloud SaaS on independent regional stacks (US / EU / APJ) that do not share
  data. Enterprise Service Management (ESM) adds multi-service-provider tenants, each with
  its own token.

## 2. Official source links (all accessed 2026-12-01)

| # | Source | URL |
|---|--------|-----|
| 1 | SolarWinds Service Desk API reference (official — full text read, 23,545 lines; crawled 2026-11-24) | https://apidoc.samanage.com/ |
| 2 | Token authentication for API integration (official SolarWinds docs) | https://documentation.solarwinds.com/en/success_center/swsd/content/completeguidetoswsd/token-authentication-for-api-integration.htm |
| 3 | Program the REST API — Web Help Desk (official; included only to distinguish WHD from SWSD) | https://documentation.solarwinds.com/en/success_center/whd/content/helpdeskprogrammingrestapi.htm |

Secondary sources cited only where labelled: ClonePartner SWSD export guide, Swimlane
SWSD authentication guide (`docs.swimlane.com`), Ampersand provider guide, PostHog SWSD
source docs, THWACK community answer on custom-field metadata, Skatterbrainz PowerShell
module (`github.com/Skatterbrainz/SolarWinds.ServiceDesk`), PanoramicData `SolarWinds.Api`
NuGet package (community .NET client with an OpenAPI document).

## 3. API version and lifecycle

- **Current version: 2.1** (verified). Clients must send the version in the `Accept` header,
  e.g. `application/vnd.samanage.v2.1+json` or `…v2.1+xml`. **If no `Accept` header is
  specified the API defaults to 2.1.** Requesting an unsupported version returns
  **406 Not Acceptable** (verified).
- **Formats:** JSON or XML, selected by the `Accept` header and the `.json`/`.xml` suffix
  (e.g. `/incidents.json`). Create/update bodies are wrapped: JSON
  `{"incident": {"field_to_update": "content"}}`, XML `<incident>…</incident>`; clear a
  field by sending an empty value (verified).
- **Updates history (verified, in-reference):** latest entry 12 Jan 2025 (service statistics
  in change `layout=long`); earlier entries include group assignment (Dec 2024), `layout`
  documentation (Sep 2024), incident `updated_at` filtering (Mar 2023). The reference is
  maintained but the newest platform features may lag it.
- **Lifecycle risk:** LOW–MEDIUM. v2.1 is the documented current version with no deprecation
  notice in the reference; the risk is documentation completeness (see §19), not version churn.
- **Anomaly recorded:** the `createAttachment` example in the reference uses
  `Accept: application/vnd.samanage.v1.3+xml` — an older version string for that one
  operation. Do not generalise from it; tenant-test which Accept version attachments accept.

## 4. Authentication and scopes

- **Method (verified, official reference + token doc):** token-based. An administrator
  generates a **JSON Web Token** from their own user detail page: Setup → Users & Groups →
  Users → open the user → Actions → **Generate JSON Web Token**. Only someone with a Service
  Desk **administrator licence** can generate a token, and a user can create/view **only
  their own** token. Copy it immediately; it is hidden after initial view.
- **How the token is sent (verified):** in the **custom header**
  `X-Samanage-Authorization: Bearer <token>` — NOT the standard `Authorization` header.
  Example from the reference:
  `curl -H "X-Samanage-Authorization: Bearer <token>" -H "Accept: application/vnd.samanage.v2.1+json" https://api.samanage.com/incidents.json`
- **Token properties (verified):** the token inherits the generating user's permissions;
  it survives an email-address change or password reset; it becomes invalid if the admin
  **re-generates** the token (all previously generated tokens become invalid), if it is
  reset/deleted, or if the user is disabled. For ESM customers, API calls go to
  `api.samanage.com` and a **separate token is needed per service provider/organisation**.
- **No OAuth, no scopes:** no OAuth flow or scope list is documented. Authorisation = the
  token-holding user's role. Practical consequence: the token is normally tied to an
  administrator-licensed identity, so least-privilege depends entirely on that user's role
  in the tenant — verify in the tenant rather than assuming a read-only service account
  can hold a token (third-party guides flag this as unconfirmed).
- **Failure signal (verified):** failed authentication returns **401 Unauthorized**.
- **Secret handling:** the JWT is a bearer-equivalent secret; store in the OS credential
  store / Rust secret store; never log it or send it to any host other than the tenant's
  regional API host.

## 5. Endpoint inventory (verified endpoints only)

Base URLs (verified): US `https://api.samanage.com`, EU `https://apieu.samanage.com`, APJ
`https://apiau.samanage.com`. Entry point (verified): `GET /api.json` returns the list of
available services with `name`/`href` pairs; the reference advises starting there so URL
changes do not break clients.

The reference is organised per resource with `get{Resource}ById`, `get{Resource}s`,
`create{Resource}`, `update{Resource}`-style operations. **Heading enumeration verified
the following get-by-id + list operations** (all under the `X-Samanage-Authorization` header):

| Resource | Verified list/get operations (from reference headings) |
|---|---|
| Incident | `getIncidentById`, `getIncidents` (+ `createIncident` read in full) |
| Problem | `getProblemById`, `getProblems` |
| Change | `getChangeById`, `getChanges` |
| Change Catalog | `getChangeCatalogById`, `getChangeCatalogs` |
| Release | `getReleaseById`, `getRelease` (list) |
| Solution (knowledge) | `getSolutionById`, `getSolutions` |
| Catalog Item | `getCatalogItemById`, `getCatalogItems` |
| Configuration Item (CI) | `getConfigurationItemById`, `getConfigurationItems` |
| User | `getUserById`, `getUsers` |
| Site | `getSiteById`, `getSites` |
| Department | `getDepartmentById`, `getDepartments` |
| Role | `getRoleById`, `getRoles` |
| Group | `getGroupById`, `getGroups` |
| Category | `getCategoryById`, `getCategories` |
| Hardware | `getHardwareById`, `getHardwares` |
| Warranties | `getWarranties` |
| Mobile Device | `getMobileById`, `getMobiles` |
| Other Asset | `getAssetById`, `getAssets` |
| Software | `getSoftwareById`, `getSoftwares` |
| Printer | `getPrinterById`, `getPrinters` |
| Contract | `getContractById`, `getContracts` |
| Purchase Order | `getPurchaseOrderById`, `getCPurchaseOrders` |
| Vendor | `getVendorById`, `getVendors` |
| Time Track (worklog) | `getTimeTracks` |
| Audit | `getAudits`, `getAuditById` |
| Risk | `getRisks` |
| Attachment | `createAttachment` (verified; see §11) |

**Create/update/delete:** `createIncident` was read in full (request/response samples). For
the other resources, create/update operations are implied by the reference's per-resource
operation groups but were **not individually enumerated in this review** — the heading
search only confirmed the `get*` operations. Record create/update/delete for non-incident
resources as **Supported but not tested** until the tenant test enumerates them from the
live OpenAPI document (a downloadable OpenAPI specification link exists on the reference
front page — fetch it in the tenant phase).
**Not found in the reference (searched the full 23,545-line text):**
- The word **"webhook" occurs zero times** — no webhook/subscription API is documented.
- No standalone **Task** operation headings (`getTask*` — none). Tasks appear only as
  embedded link arrays in `layout=long` incident payloads (see §6).
- No standalone **comment** operation headings. Comments appear only inside `layout=long`
  payloads.
- No standalone **service-request** resource headings. Service requests surface as incidents
  with `"is_service_request": false/true`, and catalog items have a "Service Request fields
  to fill" section (ordering a catalog item). A third-party guide claims a
  `/service_requests.json` endpoint — **this conflicts with the reference as read and is
  unresolved**; tenant-test before using it.
- No SLA-policy, approval-decision, or knowledge-search endpoints beyond the resources above.

## 6. Object and field schemas

- **Incident schema (verified — full short + long samples read):** `id`, `number`, `name`,
  `description`, `description_no_html`, `state` (e.g. `New`), `priority` (e.g. `High`),
  `category` {`id`, `name`, `default_tags`, `parent_id`, `default_assignee_id`,
  `default_group_assignee_id`, `deleted`}, `sub_category` (same shape), `assignee`
  {`group_id`, `is_user`, `id`, `name`, `email`, `avatar`}, `group_assignee` {`id`, `name`,
  `disabled`, `is_user`, `avatar`, `reports_to`, `type`, `send_notifications`, `memberships`},
  `requester`/`created_by`/`resolved_by` (user objects with `role`, `group_ids`,
  `available_for_assignment`, `custom_fields_values`), `created_at`, `updated_at`, `due_at`,
  `sla_violations` [{`id`, `name`, `sla_id`, `sla_type` (e.g. `not_commented`), `resolved`,
  `time_delay`, `time_units`, `assignee`, `group_assignee`}], `number_of_comments`,
  `user_saw_all_comments`, `is_service_request`, `resolution_description`,
  `resolution_code`, `customer_satisfaction_survey_sent_at`,
  `customer_satisfaction_survey_completed_at`, `custom_fields_values`, `site`, `department`,
  `cc`, `origin` (e.g. `api`), `price`.
- **`layout` parameter (verified):** `?layout=short` (default; general data) or
  `?layout=long` (adds comments, attachments, service statistics, and linked records).
  Applies to changes, contracts, hardwares, incidents, other assets, problems, solutions.
- **Linked records in `layout=long` (verified):** embedded arrays of `{id, …}` links for
  `releases`, `problems`, `incidents`, `changes`, `tasks`, `time_tracks`, `solutions`,
  `assets`, `mobiles`, `other_assets`, `configuration_items`, `discovery_hardware`,
  `purchase_orders`. These are the relationship model: IDs to be resolved with further calls.
- **Create-incident body (verified):** `site_id`, `department_id`, `description`, `state_id`,
  `assignee` {`email`} or `group_assignee` {`name`}, `requester` {`email`}, `priority`,
  `category` {`name`}, `subcategory` {`name`}, `due_at`, `tag_list` /
  `add_to_tag_list` / `remove_from_tag_list`, `custom_fields_values_attributes`,
  `custom_fields_values`, plus link arrays (`incidents`, `problems`, `changes`, `solutions`,
  `releases`, `purchase_orders`, `configuration_items`, `configuration_item_ids`, `cc`).
  Creating an incident requires a **registered requester email** (secondary, Onvo).
  Incident creation supports all incident states (verified, updates history Jun 2024).
- **Field discovery:** there is **no** `/describe`/`editmeta`-style endpoint (verified gap —
  THWACK community answer confirms: no single metadata endpoint returns system + custom
  fields). The documented practice is a **sample-record fetch** (`GET …/incidents.json?per_page=1&layout=long`
  is the community-reported pattern; `per_page` itself was **not** found in the official
  reference text — see §10) plus `GET /custom_fields` for custom fields (§7).
- **Dates:** the reference lists accepted input date formats (e.g. `January 21, 2015`,
  `21/1/2015`, `2015-1-21`); output timestamps are ISO-8601 with offsets.

## 7. Custom-field discovery

- **Custom fields (verified mechanism, community-confirmed):** custom fields are managed as
  separate entities and retrieved via `GET https://api.samanage.com/custom_fields.xml`
  (or `.json`) with `?scope=[Entity]` (e.g. `Incident`, `Change`, `Problem`) — reported in a
  THWACK answer (secondary). It returns name, `field_type` (boolean, date, selection…),
  whether required, and dropdown options.
- **Setting values (verified, reference General Concepts):** XML
  `<incident><custom_fields_values><custom_fields_value><name>…</name><value>…</value></custom_fields_value></custom_fields_values></incident>`;
  JSON `{"incident": {"custom_fields_values": {"custom_fields_value": [{"name": "…", "value": "…"}]}}}`.
  Response values carry `custom_field_id`, `name`, `value`, `options`, `type_name` and, for
  user-typed fields, a nested `user` object (verified in the incident sample).
- **System fields:** no metadata endpoint; discover by sample-record fetch (see §6). The
  adapter must persist the discovered field list per tenant.

## 8. Workflow and approval model

- **Transitions:** state is a writable field (`state`/`state_id`); there is no transition
  endpoint in the reference. Workflow behaviour (which states are legal, required fields)
  is tenant configuration — verify per state in the tenant test.
- **Approvals (partially verified):** approval data is embedded in payloads, not a standalone
  API: `approvers` arrays and `approval_levels_attributes` (with `approver_ids` and
  `approval_condition`) appear on release/change/purchase-order/contract samples; change
  catalogues and changes carry `"state": "Approved"`. Purchase orders support
  `?edit_mode=true` for multiple approval levels (verified in the reference). No
  approve/reject endpoint was found — approval *decisions* via the API are **Unknown**;
  approval *history* is partially available via an `audit_archives` parameter (secondary,
  ClonePartner — unverified against the reference).
- **Change catalogues:** a distinct resource (`getChangeCatalogById(s)`) — the change
  template/catalogue model. Its relationship to change creation must be confirmed in the
  tenant test.

## 9. Webhooks and polling

- **Outbound webhooks (SWSD → Molecule): Unsupported in the documented API.** The word
  "webhook" does not occur anywhere in the official 23,545-line reference. No event
  subscription, callback registration, or push API is documented. (Product-side notification
  rules/automation exist in the SWSD UI, but no API for Molecule to subscribe through was
  found; do not claim otherwise.)
- **Polling is the only verified change-detection path.** Incremental filters (verified):
  - `?updated={days}` — last X days, options 1–90 or 365; `?updated={hours}h` — last X
    hours, 1–23.
  - Custom ranges (ISO 8601 UTC): `updated_from` / `updated_to`, `created_from` /
    `created_to` (verified with examples, e.g.
    `incidents.json?updated_from='2023-11-29T08:00'&updated_to='2023-11-30T08:00'`).
  - The older `updated_custom_gte`/`updated_custom_lte` form is **deprecated** (verified).
  - Field filters by query parameter with wildcards, e.g.
    `hardwares.xml?ip_address=123.456*`, `other_assets.json?asset_id=…` (verified).
- **Audit as a change source (verified):** `getAudits` lists audit records for the last
  **90 days max** (`created` parameter, ≤ 90); `getAuditById` takes `id` + `object_type`
  (e.g. `incidents`). Audit entries carry `message` ("State changed from New to On Hold"),
  `action`, `source_type`, `source_id`, `user`, `site`, `department`, `note`.

## 10. Pagination and rate limits

- **Pagination: NOT documented in the official reference as read.** The `getIncidents`
  query parameters listed are only the `updated_at` filter and `layout`. No `page`,
  `per_page`, `limit` or `offset` parameter, and no "Pagination" section, appears in the
  reference text. The community .NET client (`SolarWinds.Api`) uses `Page`/`PerPage`
  request fields (secondary), and the THWACK sample-record pattern uses `?per_page=1`
  (secondary) — both suggest the server honours paging parameters, but **neither is
  verified against the official reference**. The tenant test must establish the real
  paging parameters, default page size and maximum before the adapter pages any list.
  Until then, record pagination as **Unknown (unverified in official docs)**.
- **Rate limits (verified, reference Limitations section):** per-minute, by plan —
  **Advanced: 1,000 calls/min; Premier: 1,500 calls/min**. No lower plan is listed, which
  corroborates the secondary claim that **API access requires an Advanced or Premier plan**
  (ClonePartner). If the tenant is on a lower plan, the adapter must report the API as
  "Not configured" (plan), not attempt calls.
- **429 behaviour: not stated in the reference.** No `Retry-After` documentation was found.
  Treat 429 as retryable with back-off as adapter policy, not vendor fact, and confirm in
  the tenant test.

## 11. Attachments / comments / worklogs

- **Attachments (verified — create only):** `createAttachment` —
  `POST https://api.samanage.com/attachments.xml/json` (sic — the reference's own example
  mixes suffixes), multipart form: `file[attachable_type]=PARENT_OBJECT_TYPE`,
  `file[attachable_id]=PARENT_OBJECT_ID`, `file[attachment]=@/PATH/TO/FILE`, with
  `Accept: application/vnd.samanage.v1.3+xml`. Attachments also appear in `layout=long`
  payloads (`attachments`, `number_of_attachments`, `shared_attachments`,
  `number_of_shared_attachments` — verified in solution samples). **Download and delete
  endpoints were not found in the reference** — Unknown. Size limits were not found — Unknown.
- **Comments / work notes (embedded only):** comments are returned inside `layout=long`
  (`number_of_comments`, and comment content in the long payload); there is no standalone
  comment create/read endpoint in the reference. Adding a comment is presumably done by
  updating the record — **unverified**; tenant-test. Do not claim a comments API.
- **Worklogs (verified — read):** `getTimeTracks` exists as a standalone operation;
  `time_tracks` link arrays appear in long incident payloads. Create/update for time tracks
  was not enumerated — Supported but not tested.

## 12. Error taxonomy and retry rules

- **Verified signals:** `401 Unauthorized` (authentication failure); `406 Not Acceptable`
  (unsupported API version). That is the complete error list stated in the reference's
  General Concepts.
- **Not verified:** 400/403/404/429 bodies, validation-error format, rate-limit response
  headers, or any error taxonomy section. The reference's Updates History and operation
  docs give no error samples.
- **Retry rules (adapter policy, not vendor fact):** 401 → do not retry without a new token
  (token may have been regenerated or the user disabled); 406 → do not retry (fix the
  Accept header); 429/5xx (if observed) → back off and retry; never retry a create without
  first checking whether the record was created (no idempotency key is documented).

## 13. Required permissions

- The token carries the generating **user's role**; there is no API scope. Token generation
  itself requires an **administrator licence**. The practical minimum is a dedicated
  admin-licensed service identity whose role grants read on the objects the adapter syncs
  and write only where mutation is required. Whether a non-admin, read-only user can hold a
  working token is **unconfirmed** in SolarWinds' own docs (third-party guides flag this
  explicitly) — tenant-test before promising least-privilege.
- **Tenant-test requirement:** enumerate which resources return 401/403 for the configured
  token and report them per capability as "Permission denied".

## 14. Privacy and data residency

- **Residency (verified):** regional base URLs — US `api.samanage.com`, EU
  `apieu.samanage.com`, APJ `apiau.samanage.com`. Regional stacks do not share data; the
  adapter must be configured with the tenant's region and never guess it.
  (Note: one secondary source writes the EU host as `api.eu.samanage.com`; the official
  reference says `apieu.samanage.com` — **trust the official reference**.)
- **ESM (verified):** each service provider has its own token and its own browsing URL; API
  calls go to `api.samanage.com` with the provider-specific token.
- **Privacy:** no GDPR/erasure endpoint was found in the reference; user records expose
  `email`, `phone`, `mobile_phone`, `last_login` — treat all user payloads as PII and sync
  only mapped fields. Retention/audit window: audits are available for the last 90 days only.

## 15. Edition caveats

- **Plan gating (verified in outline, secondary in detail):** the reference lists limits
  only for Advanced (1,000/min) and Premier (1,500/min). API access on lower plans is not
  documented; treat as unavailable unless the tenant proves otherwise.
- **Feature gaps reported by secondary sources (unverified against the reference, record
  as secondary):** Task Management v2 has no API support; automation rules, SLA policies
  and service-catalog workflows cannot be exported via the API; CI relationship trees need
  recursive calls; visual CI maps cannot be exported. Confirm or refute in the tenant test
  rather than asserting them as fact.
- **Version note:** the reference's newest dated entry is Jan 2025; the platform has had
  2025/2026 releases since. The tenant test must check the live OpenAPI document for
  newer operations.

## 16. Capability states (spec §6.2)

| Capability | State | Basis |
|---|---|---|
| Incident | Supported and verified | get/list/create read in full, official reference |
| Change | Supported but not tested | get/list verified; create/update not enumerated; catalogs verified |
| Problem | Supported but not tested | get/list verified; create/update not enumerated |
| Request | Supported but not tested | Via incidents (`is_service_request`) + catalog items; standalone endpoint conflicts with reference — unresolved |
| Tasks | Unknown | No task endpoint in reference; tasks only as embedded links in long payloads |
| CMDB / CI | Supported but not tested | CIs, hardwares, mobiles, other assets, printers, software — get/list verified |
| Catalog | Supported but not tested | Catalog items + change catalogs get/list verified; ordering flow not verified |
| Knowledge | Supported but not tested | Solutions get/list verified; create/search not enumerated |
| SLA | Supported but not tested | `sla_violations` on incidents (read-only view); no SLA policy API found |
| User / group lookup | Supported and verified | Users, sites, departments, roles, groups get/list verified |
| Comments / work notes | Supported but not tested | Embedded in `layout=long` only; no standalone endpoint found |
| Attachments | Supported but not tested | Create verified; download/delete not found in reference |
| Relationships | Supported but not tested | Embedded link arrays in long payloads; link-by-ID on create (incident) |
| Workflow transitions | Supported but not tested | Via state field update; no transition endpoint |
| Approvals | Unknown | Approver data embedded in payloads; no decision endpoint found |
| Custom schema discovery | Supported but not tested | `custom_fields?scope=` (secondary) + sample-record fetch; no describe endpoint (verified gap) |
| Webhooks | Unsupported | Zero "webhook" matches in the official reference |
| Incremental polling | Supported and verified | `updated` / `updated_from`–`updated_to` / `created_from`–`created_to` filters, official reference |

## 17. Unsupported features (do not build)

- Webhook/event subscription of any kind (not in the documented API).
- A standalone comments, tasks, or service-requests API (not in the reference as read).
- Attachment download/delete until the tenant test finds the contract.
- Approval decisions via the API (no endpoint found).
- Any endpoint observed only in the product UI or a third-party client — including
  `/service_requests.json` and `?per_page=` paging — until verified against the tenant's
  live API. **Do not reverse-engineer private endpoints.**

## 18. Test fixtures (from documentation examples — no live data)

- Entry: `GET https://api.samanage.com/api.json` → `[{"name":"Computers List","href":"https://api.samanage.com/hardwares.json"}, {"name":"Helpdesk Incidents List","href":"https://api.samanage.com/incidents.json"}, …]`
- Incident list: `GET https://api.samanage.com/incidents.json` with
  `Accept: application/vnd.samanage.v2.1+json` and `X-Samanage-Authorization: Bearer <token>`
- Incremental: `GET …/incidents.json?updated_from='2023-11-29T08:00'&updated_to='2023-11-30T08:00'`
- Long layout: `GET …/incidents.json?layout=long`
- Example incident in docs: `id` 10000, `number` 1000, state `New`, priority `High`,
  category Facilities / Equipment; requester/assignee "John Doe" (docs example data).
- Attachment: `POST /attachments.xml/json`, multipart `file[attachable_type]`,
  `file[attachable_id]`, `file[attachment]`.
- **Note:** the reference prints one long example JWT; it is not reproduced here because
  it is a documentation example, not a usable credential, and tokens must never be copied
  between systems.

## 19. Confidence and tenant-test requirements

- **Confidence: HIGH** for auth (custom header, JWT generation, regional hosts, v2.1
  versioning, 401/406), the endpoint inventory of get/list operations, the incident schema,
  the layout model, incremental filters, rate limits, audits, and the absence of webhooks
  (zero matches in the full reference text is strong evidence of absence from the
  documented API).
- **Confidence: MEDIUM** for write operations beyond incident create, and **LOW (Unknown)**
  for pagination parameters, attachment download/delete, comments/tasks writes, approval
  decisions, and the service-requests endpoint.
- **Tenant tests required (in order):**
  1. Download the live OpenAPI specification from the reference front page and enumerate
     create/update/delete operations per resource (do not rely on this dossier's heading
     search alone).
  2. Establish paging: try `page`/`per_page` on a list, record default/max page size and
     total-count signalling (headers or body).
  3. Confirm plan (Advanced/Premier) and read the live rate-limit behaviour, including
     what a 429 response looks like (status, headers, body).
  4. Resolve the `/service_requests.json` conflict: probe it and the
     `is_service_request` filter; record which works.
  5. Probe tasks: whether incident tasks are readable/writable via any documented path
     (and record the PowerShell module's paths only if the live API confirms them).
  6. Probe comments: how a comment/note is added to an incident/problem/change via the API.
  7. Probe attachments end-to-end: upload (Accept version), download, delete, size limits.
  8. Probe approvals: whether a decision can be posted, or whether approvals are
     read-only/embedded.
  9. Confirm custom-field discovery (`/custom_fields?scope=`) against the live API.
  10. Confirm token behaviour: expiry (if any), regeneration invalidation, and whether a
      non-admin identity can hold a working token.
- **Assumptions recorded:** `page`/`per_page` probably work (secondary only — not assumed
  true); create/update/delete follow the incident pattern for other resources (not
  enumerated — not assumed true).

## 20. Implications for adapter design (research only — no implementation)

- Build the client around the **published reference + live OpenAPI document**, not around
  third-party clients: enumerate operations from the tenant's OpenAPI spec at connect time.
- Authenticate with `X-Samanage-Authorization: Bearer <token>` (never the standard
  `Authorization` header) and pin the `Accept: application/vnd.samanage.v2.1+json` header;
  treat 406 as a configuration error, not a retryable failure.
- Poll with the verified incremental filters (`updated_from`/`updated_to`,
  `created_from`/`created_to`, `updated={days|hours}`); persist a per-resource high-water
  mark; use the audits endpoint (90-day window) as a secondary change signal for state
  transitions.
- Always request `layout=long` when relationships, comments, attachments or SLA violations
  are needed — `short` omits them — and resolve the embedded link-ID arrays with
  follow-up calls; cache aggressively because every link costs quota.
- Budget against the plan limit (1,000/1,500 per minute) centrally; surface quota
  exhaustion as "Temporarily unavailable".
- No webhooks: the adapter must be polling-only for SWSD, and the UI must record webhooks
  as Unsupported with the reason (absent from the documented API).
- Preserve unknown fields verbatim (especially the whole `custom_fields_values` array and
  embedded link arrays); never fake success for tasks, comments, approvals, attachment
  download/delete, or service-request operations that the tenant test has not verified.

## 21. Distinguish: verified / assumed / recommended / unresolved

- **Verified:** v2.1 + Accept-header versioning + 406; JWT generation path and custom header;
  regional hosts; entry point `/api.json`; get/list inventory (§5); incident schema and
  `layout` model; custom-field value format; incremental filters; 1,000/1,500 per-minute
  limits; audits 90-day window; attachment create; zero webhook mentions; no describe
  endpoint (gap confirmed by vendor community).
- **Assumed:** nothing material is assumed — paging, non-incident writes, tasks/comments
  writes, approval decisions and `/service_requests.json` are all explicitly Unknown.
- **Recommended:** OpenAPI-driven enumeration, `layout=long` reads, audit-assisted polling,
  quota budgeting (§20).
- **Unresolved:** pagination parameters and page sizes; create/update/delete per resource
  beyond incidents; tasks; comments write path; attachment download/delete and size limits;
  approval decisions; `/service_requests.json` conflict; token expiry and non-admin tokens;
  429 shape — all §19 tenant tests.
