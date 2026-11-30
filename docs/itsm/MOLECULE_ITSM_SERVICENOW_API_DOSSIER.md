# Molecule ITSM — ServiceNow API Dossier

| Field | Value |
|---|---|
| Platform | ServiceNow (ServiceNow AI Platform / Now Platform) |
| Track | B1 — external ITSM API research, platform 1 of 4 |
| Review date | 2026-12-01 |
| Researcher | Track B1 subagent (read-only web research) |
| Status | **Research complete for core Table/Attachment/Change/Catalog APIs; PARTIALLY INCOMPLETE** — see §19. No tenant test performed; nothing in this dossier was verified against a live ServiceNow instance. |
| API version reviewed | **Brazil** release API Reference (current docs at review time, updated 2026-09-10). Table API v1/v2; Change Management API (`sn_chg_rest`); Service Catalog API (`sn_sc`); Attachment API v1. |

> **Reading rule for this dossier.** Every claim carries a source URL, an access date (2026-12-01) and a confidence tag. **Verified** = read on an official ServiceNow page during this review. **Corroborated** = stated on an official page and consistent with independent secondary sources. **Unverified / INCOMPLETE** = not found on an official page in this review; do not build on it without a tenant test. No endpoint in this dossier is invented: endpoints listed as "verified" were read verbatim from the sources below; anything else is explicitly labelled.

## 1. Vendor / product / deployment

- **Vendor:** ServiceNow, Inc. **Product:** ServiceNow AI Platform (Now Platform), ITSM application (Incident, Problem, Change, Service Catalog, CMDB, Knowledge).
- **Deployment model:** Multi-instance SaaS. Each customer gets a dedicated instance at `https://<instance>.service-now.com`. There is no shared multi-tenant API host; the instance subdomain is part of every base URL. On-premises ServiceNow does not exist as a supported deployment for current releases (self-hosted legacy installs are out of scope; not verified in this review — see §19).
- **Releases:** Named releases (… Washington DC, Xanadu, Yokohama, Zurich, Australia, **Brazil**). The docs site defaults to the latest release; API behaviour (notably Table API v1 vs v2 empty-result handling) differs by endpoint version, not only by platform release. An adapter must record both the instance release and the endpoint version it pins.
- **Editions / licensing:** ITSM modules are licensed per application (ITSM, ITOM, CSM, HRSD, etc.). Which tables/APIs exist on an instance depends on installed applications and plugins (e.g. Change Management API requires the Change application; Service Catalog API requires Service Catalog). The Table API itself is part of the platform.
- **Source:** ServiceNow docs, Brazil API Reference, "REST API reference" (accessed 2026-12-01).

## 2. Official source links (all accessed 2026-12-01)

| # | Source | URL |
|---|---|---|
| S1 | Table API — Brazil API Reference | https://www.servicenow.com/docs/r/api-reference/rest-apis/c_TableAPI.html |
| S2 | REST API reference (full API index) | https://www.servicenow.com/docs/r/api-reference/rest-apis/api-rest.html |
| S3 | Attachment API — Brazil API Reference | https://www.servicenow.com/docs/r/api-reference/rest-apis/c_AttachmentAPI.html |
| S4 | REST API Explorer tutorial (get started) | https://www.servicenow.com/docs/r/api-reference/rest-api-explorer/t_GetStartedCreateInt.html (task-supplied; page body not re-fetched in this review — see §19) |
| S5 | Change Management API — Brazil API Reference (linked from S2 index) | https://www.servicenow.com/docs/_Pp_t_JFmnGVlQ29FUCJwA#change-management-api (index entry verified; full endpoint table **not** fetched — see §19) |
| S6 | Service Catalog API — Brazil API Reference (linked from S2 index) | index entry verified via S2; full endpoint table **not** fetched — see §19 |
| S7 | CMDB Instance / CMDB Meta / CMDB Data Ingestion APIs — Brazil API Reference | index entries verified via S2; full endpoint tables **not** fetched — see §19 |
| S8 | Import Set API — Brazil API Reference | index entry verified via S2; full endpoint table **not** fetched — see §19 |
| S9 | Knowledge Management API — Brazil API Reference | index entry verified via S2; full endpoint table **not** fetched — see §19 |

Secondary (non-official, used only for corroboration, never as sole evidence for a verified endpoint): NowSpectrum Table API reference; Oblytech Table API endpoint format; Fibric ServiceNow listing (rate-limit behaviour); Knit 2026 integration guide (webhook model); ml-connector ServiceNow pages (polling model).

## 3. API version and lifecycle

- **Endpoint versioning:** Most `/api/now/*` APIs accept an optional version segment: `/api/now/{api_version}/table/{tableName}` (e.g. `v1`, `v2`); omitting it uses the latest version on that instance. **Verified (S1).** Available versions are listed per instance in the REST API Explorer — an adapter must not assume a version exists on a given tenant.
- **Behavioural difference v1 vs v2 (Table API GET list):** v1 returns **404 with no results** on a valid query matching nothing; v2 returns **200 with an empty array**. **Verified (S1).** This is a real adapter hazard: a v1 "no rows" looks like an error.
- **Platform releases:** Docs are published per named release; the current docs at review time are **Brazil**, updated 2026-09-10 (S1, S2, S3). ServiceNow deprecates older releases on its published support lifecycle; the exact end-of-support dates for Brazil and earlier releases were **not** verified in this review (INCOMPLETE).
- **Lifecycle recommendation (not a vendor fact):** pin an explicit endpoint version (v2 for Table API) and record the instance release at connect time; never rely on "latest" silently changing behaviour.
- **No public OpenAPI/Swagger for the whole platform** was found in this review; the REST API Explorer on the instance itself is the authoritative per-tenant endpoint catalogue. **Confidence: medium** (consistent across S1 and secondary sources; not confirmed on an official "no OpenAPI" page).

## 4. Authentication and scopes

| Method | Verified? | Notes |
|---|---|---|
| HTTP Basic Auth (username/password per request) | Yes (S1 cURL examples use `--user 'username':'password'`) | Works; widely described as legacy / not recommended for production. Sends credentials on every call. |
| OAuth 2.0 — authorization code / resource-owner password grants via Application Registry; token endpoint `POST /oauth_token.do` | Corroborated | Token sent as `Authorization: Bearer <token>`. Requires the OAuth 2.0 plugin and an "OAuth API endpoint for external clients" record created by an admin. Client-credentials grant supported since Washington DC but **disabled by default** (system property `glide.oauth.inbound.client.credential.grant_type.enabled`) — corroborated by secondary sources only; **not** verified on an official page in this review. |
| API key / token-based auth | Corroborated only | Requires the `com.glide.tokenbased_auth` plugin; not verified on an official page in this review. |
| Mutual TLS | Mentioned in secondary sources only | **Unverified.** |

- **Scopes:** ServiceNow OAuth does **not** use Atlassian-style granular scopes. Authorization is by **user roles + table ACLs + REST API ACLs**: the calling user's roles decide which tables/fields/operations are visible, and the Table API enforces the same ACLs as the UI. **Verified in substance (S1: "The calling user must have sufficient roles to access the data in the table specified in the request").**
- **REST API ACLs:** There are base REST API ACLs; secondary sources state the Table API base ACLs are deactivated by default and must be enabled by an admin. **Unverified on an official page — tenant test required.**
- **Token lifetime / refresh:** Not verified on an official page in this review (INCOMPLETE). Do not assume a lifetime; read `expires_in` from the token response at runtime.
- **MFA / SSO:** Instance SSO (SAML/OIDC) governs interactive login; machine-to-machine integrations use a dedicated **Internal Integration User** (service account) — recommended practice per secondary sources, **not** verified on an official page.

## 5. Endpoint inventory — verified endpoints only

Base: `https://<instance>.service-now.com`. All paths below were read verbatim from S1/S3 or from the S2 index (index entries confirm the API exists; method/path detail for index-only APIs is marked accordingly).

### 5.1 Table API — VERIFIED (S1)

| Method | Path | Purpose |
|---|---|---|
| GET | `/api/now/table/{tableName}` | List records (filter, paginate, field-select) |
| GET | `/api/now/table/{tableName}/{sys_id}` | Get one record |
| POST | `/api/now/table/{tableName}` | Create one record |
| PUT | `/api/now/table/{tableName}/{sys_id}` | Replace a record |
| PATCH | `/api/now/table/{tableName}/{sys_id}` | Partial update (name-value pairs) |
| DELETE | `/api/now/table/{tableName}/{sys_id}` | Delete a record |
| (versioned forms) | `/api/now/v1/table/…`, `/api/now/v2/table/…` | Same operations pinned to v1/v2 |

Key tables (names verified as examples in S1/S2 and secondary sources; field sets are per-tenant — see §7):
`incident`, `problem`, `change_request`, `change_task`, `sc_request`, `sc_req_item`, `sc_task`, `cmdb_ci`, `cmdb_ci_server`, `sys_user`, `sys_user_group`, `kb_knowledge`, `asset`, `task`, `sys_attachment` (via Attachment API, not Table API, for binaries).

### 5.2 Attachment API — VERIFIED (S3 + search result from developer.servicenow.com)

| Method | Path | Purpose |
|---|---|---|
| GET | `/api/now/attachment` (v1: `/api/now/v1/attachment`) | List attachment metadata (queryable with `sysparm_query`) |
| GET | `/api/now/attachment/{sys_id}` | Get one attachment's metadata |
| GET | `/api/now/attachment/{sys_id}/file` | Download the binary |
| POST | `/api/now/attachment/file?table_name={t}&table_sys_id={id}&file_name={name}` | Upload one binary file as raw request body |
| POST | `/api/now/attachment/upload` | Upload one multipart/form-data file (`table_name`, `table_sys_id` in form body, file last) |
| DELETE | `/api/now/attachment/{sys_id}` | Delete an attachment |
| DELETE | `/api/now/attachment/{sys_id}/attributes`, `…/attributes/{attribute_key}` | Delete attachment attributes (existence verified from S3 search excerpt; semantics not read in full — low confidence) |

Notes: one file per request; the API respects instance limits on file size and allowed types (S3). Creating attachments requires whatever roles govern `sys_attachment` records (S3).

### 5.3 Change Management API (`sn_chg_rest`) — PARTIALLY VERIFIED

- Existence and purpose verified via S2 index: "provides endpoints that enable third-party application integration with the ServiceNow Change Management process."
- Paths reported consistently by secondary sources and community posts: `POST /api/sn_chg_rest/change/normal`, `POST /api/sn_chg_rest/change/standard/{template_sys_id}`, `POST /api/sn_chg_rest/change/emergency`. **These paths are CORROBORATED, not verified on an official page in this review** — the full Change Management API page (S5) was not fetched. Treat as **Supported but not tested** until a tenant read confirms them. The Table API on `change_request` is the verified fallback for change CRUD.
- Known quirk (community, corroborated): the documented `PATCH /api/sn_chg_rest/v1/change` example is reported wrong by users; `POST /api/sn_chg_rest/change/normal` with `requested_by` + `short_description` is the working pattern. **Low confidence; tenant test required.**

### 5.4 Service Catalog API (`sn_sc`) — PARTIALLY VERIFIED

- Existence verified via S2 index (Service Catalog API listed among REST APIs; the index page fetched here lists it — exact anchor not re-read, see §19).
- Paths reported consistently by secondary sources: `GET /api/sn_sc/servicecatalog/items/{sys_id}` (read item + variables), `POST /api/sn_sc/servicecatalog/items/{sys_id}/order_now` (creates REQ + RITM), plus cart/producer/guide operations. **CORROBORATED only — not verified on an official page in this review.** The Table API on `sc_request` / `sc_req_item` / `sc_task` is the verified fallback for reading requests.
- Ordering requires first reading the item to learn its variable names; variables are per-item and per-tenant.

### 5.5 CMDB APIs — EXISTENCE VERIFIED, DETAIL INCOMPLETE

From S2 index (verified): **CMDB Instance API** ("create, read, update, and delete operations on existing CMDB tables; only one record at a time"), **CMDB Meta API** ("obtain meta data on a CMDB class"), **CMDB Data Ingestion API** ("batch ingestion of an array of objects into an Import Set table"), **CI Lifecycle Management API** ("manipulate CI operational states and apply CI actions"). Secondary sources report `POST /api/now/identifyreconcile` (create/update CIs through identification rules; `/query` reports only). **IdentifyReconcile is CORROBORATED only.** Full method/path tables were not fetched (INCOMPLETE).

### 5.6 Import Set API — EXISTENCE VERIFIED, DETAIL INCOMPLETE

Listed in S2 index. Secondary sources report `POST /api/now/import/{staging_table}` and `POST /api/now/import/{staging_table}/insertMultiple`. **CORROBORATED only.** Bulk-load path for the adapter; tenant test required before use.

### 5.7 Aggregate API — EXISTENCE VERIFIED

S2: "compute aggregate statistics about existing table and column data" (`/api/now/stats/{table}`). Method/path detail not fetched (INCOMPLETE).

### 5.8 Batch API — EXISTENCE VERIFIED

S2: "send a single request containing multiple REST API calls, and returns a stream of response payloads." Detail not fetched (INCOMPLETE).

### 5.9 Knowledge Management API — EXISTENCE VERIFIED, DETAIL INCOMPLETE

Listed in S2 index. No endpoint detail fetched (INCOMPLETE). Table API on `kb_knowledge` is the verified fallback for reads.

### 5.10 Scripted REST APIs — VERIFIED (concept)

S1 notes scripted REST APIs carry additional version information on the Scripted REST Service form; any instance may define custom endpoints under `/api/{namespace}/{api}/{resource}`. These are **per-tenant custom APIs, not a vendor contract** — an adapter must never assume a scripted endpoint exists. Their presence is a tenant capability to discover, not a platform guarantee.

### 5.11 User Administration / other APIs

S2 lists many further APIs (Account, Case, CI Lifecycle, etc.). None beyond §§5.1–5.10 was examined. **Out of scope for this dossier; do not assume coverage.**

## 6. Object and field schemas

- **Identity:** Every record's primary key is `sys_id` (32-char hex string). Human numbers (`number`: `INC0001234`, `CHG…`, `PRB…`, `REQ…`, `RITM…`) are display identifiers, not keys. **Verified (S1 examples).**
- **Envelope:** Table API responses wrap records in `{"result": […]}` (single) / `{"result": [{…}]}` (list). **Verified (S1).**
- **Standard fields (present on task tables; verified as field names in S1/S3 examples and secondary sources — exact per-tenant presence varies):** `sys_id`, `number`, `short_description`, `description`, `state`, `priority`, `urgency`, `impact`, `category`, `subcategory`, `caller_id`, `assigned_to`, `assignment_group`, `opened_at`, `sys_created_on`, `sys_updated_on`, `sys_created_by`, `sys_updated_by`, `active`, `work_notes`, `comments`, `close_notes`, `resolution_code` / `close_code`. Choice fields store numeric DB values (e.g. incident `state=7` is Closed) with display values available via `sysparm_display_value` (see §9). **Confidence: high for the field names; medium that any given tenant exposes all of them unchanged** — customisation is the norm.
- **Reference fields:** Returned as a `sys_id` by default; with `sysparm_display_value=all` both value and display value are returned; with `sysparm_exclude_reference_link=false` (default) reference fields include Table API links. **Verified (S1).**
- **Dates:** DB values in UTC; display values in the user's timezone. **Verified (S1).**
- **No fixed schema contract:** Tables are extensible per tenant (custom fields, custom tables, custom choice values). An adapter must treat the schema as discovered per tenant (see §7), never hard-coded.
- **Comments / work notes:** On task tables these are fields (`comments`, `work_notes`), not separate sub-resources via the Table API; appending is done by updating the field (each update appends a journal entry). The dedicated journal tables (`sys_journal_field`) exist but were not verified as an API surface in this review. **Confidence: medium.**

## 7. Custom-field discovery

- **Mechanism (verified):** The Table API itself is schema-agnostic — any field on a table, including custom fields, is readable/writable through the same endpoints if the caller has access. `sysparm_fields` selects fields; invalid fields are silently ignored (S1). There is **no dedicated "list custom fields" REST endpoint** in the verified surface.
- **Discovery paths (corroborated / recommended, not verified as a single official procedure):**
  1. `GET /api/now/table/{table}?sysparm_limit=1` and inspect returned keys (works but only shows populated fields on that row; empty custom fields may be absent).
  2. Table dictionary via Table API on `sys_dictionary` (table definition rows) — reported by secondary sources; **not verified on an official page in this review**.
  3. REST API Explorer on the tenant (S1) — interactive, per-tenant, authoritative for that tenant.
  4. CMDB Meta API for CI classes (§5.5).
- **Implication:** The adapter must support an explicit per-tenant field-discovery step and preserve unknown fields verbatim (round-trip), since custom fields are the rule, not the exception. **This is a Molecule requirement, and the ServiceNow API supports it via the generic Table API.**

## 8. Workflow and approval model

- **Workflow is server-side and state-driven.** Incident/problem/change state machines live in the instance (workflows, Flow Designer flows, business rules, approvals). The REST API does **not** expose a generic "list available transitions" operation (unlike Jira). State changes are performed by writing the `state` field (and related fields such as `approval`, `work_notes`) via Table API PATCH/PUT; server-side logic then validates, fires approvals, or rejects the change. **Confidence: high** (consistent across S1, S2, secondary sources; no "transitions" endpoint appears in the official REST index).
- **Approvals:** Approval records live in `sysapproval_approver` (and `sysapproval_group`) tables, readable/writable via the Table API (corroborated; table names from secondary sources — **not** verified on an official page in this review). There is no verified dedicated "answer approval" REST endpoint in the examined surface; approving is done by updating the approval record's `state` (`approved`/`rejected`) via Table API, subject to ACLs and server-side rules. **Tenant test required.**
- **Change workflow:** Normal / standard / emergency change types with distinct creation paths (§5.3); change tasks (`change_task`) track implementation steps; CAB approval is a server-side workflow, not an API resource. **Confidence: medium.**
- **SLA:** SLA definitions and breach state live in `task_sla` / `contract_sla` tables (corroborated, not verified officially). No dedicated SLA REST API was found in the examined index. SLA data is therefore **readable via Table API only if the tables/ACLs permit; SLA configuration is not API-manageable** as far as this review could establish (INCOMPLETE — tenant test required).
- **Adapter consequence:** The adapter cannot enumerate "legal next states" from the API. It must either (a) write state fields and surface server rejections honestly, or (b) discover the tenant's state model out-of-band. It must never present a transition as available unless the tenant confirmed it.

## 9. Webhooks and polling

- **No native outbound webhook registration.** ServiceNow exposes **no API-registerable outbound webhook**: there is no endpoint to subscribe a URL to record events. **Corroborated by multiple secondary sources (Knit, ml-connector, Mobius); no official page stating this negatively was found, so this is CORROBORATED, not strictly verified — but no webhook-subscription endpoint appears anywhere in the official REST index (S2).**
- **Push is possible only by tenant-side configuration:** a ServiceNow admin creates a **Business Rule** (fires on insert/update) + an **Outbound REST Message** pointing at the receiver's URL. That setup lives on the instance, is not API-registerable, and requires admin cooperation. **Corroborated.**
- **Polling is the default integration pattern:** `GET /api/now/table/{table}?sysparm_query=sys_updated_on>{last_seen}^ORDERBYsys_updated_on` with `sysparm_limit`/`sysparm_offset`. **Pattern verified in its components (S1 query syntax, ORDERBY, limit/offset); the pattern as a whole is standard practice, corroborated.**
- **Incremental-sync notes:** `sys_updated_on` is the change watermark; `sys_created_on` the creation watermark. Deletes are **not** visible via `sys_updated_on` polling — a deleted record simply stops appearing. There is no verified "delete feed" / tombstone API in the examined surface; audit/deletion detection requires the audit tables (`sys_audit`, `sys_audit_delete`) via Table API, which was **not** verified in this review (INCOMPLETE). Overlap the poll window (re-read the last N minutes) to cover clock skew and in-flight updates; dedupe on `sys_id` + `sys_updated_on`.
- **Event Management / em_event, Alarm APIs** exist (S2) for inbound event ingestion, not for subscribing to ITSM record changes. Out of scope.

## 10. Pagination and rate limits

- **Pagination (verified, S1):** `sysparm_limit` (default **10000**, applied *before* ACL evaluation — so a caller may receive fewer rows than the limit if ACLs filter rows; reorder/compensate), `sysparm_offset` (default 0; advance by `offset+limit` until a short page). `sysparm_no_count` skips the `select count(*)`; response headers carry pagination metadata unless `sysparm_suppress_pagination_header=true`. **Verified (S1).**
- **Practical guidance (recommendation, not vendor fact):** page in small chunks (e.g. 100–250) despite the 10 000 default — large limits hurt instance performance (S1 warns "Unusually large sysparm_limit values can impact system performance").
- **Rate limits (corroborated, per-instance):** ServiceNow rate limits are **configured per instance by the tenant admin** via rate-limit rules (`sysratelimitrules` table) — per user, per role, or all users, counted per hour; a single-user rule overrides role rules, which override all-user rules; counts commit every 30 s; over-limit returns **429 with `Retry-After` and `X-RateLimit-Rule`** headers. **Corroborated by secondary sources (Fibric); not verified on an official page in this review.** There is **no published global numeric limit** to code against. The adapter must read 429/`Retry-After` at runtime and back off; it must never assume a fixed quota.
- **Attachment API rate limit:** the CSM Attachment API defaults to 500/hour for unauthenticated/`snc_external` users (found in S3 search excerpt). The core Attachment API's limit was not verified (INCOMPLETE).

## 11. Attachments / comments / worklogs

- **Attachments:** §5.2 (verified). One file per request; metadata listable/queryable; binary via `/file`. Size/type limits are instance properties (not verified numerically — INCOMPLETE).
- **Comments / work notes:** Task-table fields (§6); each PATCH appends a journal entry. Reading the full journal history requires the journal tables — not verified (INCOMPLETE).
- **Worklogs:** No separate "worklog" REST resource was found in the examined surface. Time-worked data on tasks is normally a field/table (`task_time_worked`, `time_worked`) — **not verified**. Treat worklog read/write as **Unknown** pending tenant test; do not map Molecule worklogs to a ServiceNow endpoint without verification.

## 12. Error taxonomy and retry rules

- **Verified (S1/S3):** DELETE success = **204** (no body). Attachment upload success = **201**. Table API v1 empty list = **404**; v2 = **200 + `[]`** (§3). General REST status-code page exists ("REST API HTTP response codes", linked from S1) but was **not** fetched in this review — the full taxonomy below is therefore **partially verified**.
- **Status codes encountered in verified docs:** 200 (GET/PUT/PATCH success), 201 (create/upload), 204 (delete), 404 (v1 empty list; also missing record), 401 (bad credentials), 403 (insufficient roles/ACL — corroborated). 429 rate-limit behaviour is corroborated (§10).
- **Error body shape:** Not verified from an official page in this review (INCOMPLETE). Secondary sources report `{"error": {"message": …, "detail": …}, "status": "failure"}` for Table API errors. **Do not rely on this shape until tenant-tested.**
- **Retry rules (recommendation grounded in verified/corroborated facts):** retry 429 only after `Retry-After` elapses, with exponential back-off and jitter; retry 5xx / network errors idempotently for GETs; **never blind-retry POST creates** (no verified idempotency key exists — see §13) — instead re-read by a client-supplied correlation field before re-creating. 400/401/403 are not retryable without a fix (bad request / re-auth / permissions). 404 on a v1 list GET means "no rows", not an error — handle by version (§3).

## 13. Required permissions

- **Caller identity:** a dedicated integration user with the minimum roles for the tables touched. **Verified principle (S1):** "The calling user must have sufficient roles to access the data in the table."
- **Roles (corroborated, not verified officially — exact role names are per-application and per-tenant):** `itil` (incident/problem/change read/write), `change_manager` / `sn_change_write` family, `catalog_admin` / `sn_sc` roles for catalog, `asset` for CMDB, `knowledge` / `kb` roles for knowledge, `rest_service` / `web_service_admin` / `rest_api_explorer` for API use and exploration. **Tenant test required to confirm the exact role set; do not hard-code role names into the adapter.**
- **Table-level controls:** "Allow access to this table via web services" checkbox on the table's Application Access settings gates Table API access per table (corroborated by community/official-wiki excerpts; not re-verified on a current official page). CRUD application-access flags (Can read/create/…) do **not** apply to web-service requests (same source). ACLs still apply.
- **No idempotency key:** No verified idempotency-key mechanism exists for Table API creates. Dedupe must be client-side (correlation ID in a field + pre-read). **Confidence: medium-high** (no such mechanism appears in S1/S2).

## 14. Privacy and data residency

- **Data residency:** The instance is provisioned in a ServiceNow cloud region/datacentre chosen at purchase; data stays in that instance's region. The API itself exposes no residency selector — the instance URL *is* the residency boundary. **Corroborated (general ServiceNow cloud model); specific region list and data-processing terms were not verified in this review (INCOMPLETE — refer to the tenant's ServiceNow order / DPA).**
- **PII in scope:** Incidents/requests routinely contain caller identity, contact details and free-text descriptions. The Table API returns all fields the caller can see, including PII, with no field-level redaction switch verified in this review. The adapter must treat every payload as potentially containing PII, store only what Molecule needs, and honour the tenant's retention rules. Encrypted fields return encrypted DB values unless `sysparm_display_value` is used with the right encryption context (S1) — **do not request display values for encrypted fields without a tenant decision**.
- **Domain separation:** `sysparm_query_no_domain` controls whether cross-domain records are included; available only to admins or holders of the `query_no_domain_table_api` role (verified, S1). Multi-domain tenants need an explicit decision on which domains the adapter may see.
- **Audit:** All API access is attributable to the integration user; server-side audit exists but its API exposure was not verified (INCOMPLETE).

## 15. Edition caveats

- APIs/tables depend on installed applications and plugins; a tenant without Change Management, Service Catalog, or CMDB licensed/installed will not have those tables or scoped APIs. The adapter must probe for table/API availability at connect time and report **Not configured** rather than failing obscurely.
- Scoped applications (`sn_chg_rest`, `sn_sc`) can be customised or replaced per tenant; their endpoints may differ or be absent. The Table API is the stable fallback.
- PDI (Personal Developer Instance) vs production: same APIs, different data and rate-limit rules; tenant tests should run against a non-production instance first.

## 16. Unsupported features (for Molecule's capability model)

- **No API-registerable outbound webhooks** (§9) — push sync requires tenant-side Business Rule + Outbound REST Message.
- **No generic "list transitions" / workflow-introspection endpoint** (§8).
- **No verified dedicated approval-answer endpoint** (§8) — approvals via Table API on approval tables, tenant-dependent.
- **No verified SLA management API** (§8) — SLA read via tables at best.
- **No verified worklog sub-resource** (§11).
- **No verified bulk create via Table API** (one record per POST); bulk goes via Import Set API (§5.6, corroborated) or Batch API (§5.8, existence only).
- **No verified idempotency key** (§13).
- **No verified delete feed / tombstones** (§9).

## 17. Test fixtures

Fixtures below are **proposed, not executed** — no tenant exists for this review. Each fixture names the exact call and the expected observable, so a future tenant test can be run mechanically.

| # | Fixture | Call | Expect |
|---|---|---|---|
| F1 | Auth — Basic | `GET /api/now/table/incident?sysparm_limit=1` with Basic auth | 200 + `{"result":[…]}` |
| F2 | Auth — OAuth | `POST /oauth_token.do` (grant per tenant), then F1 with Bearer | 200; record token lifetime |
| F3 | Version behaviour | Same list query on `/api/now/v1/table/incident` and `/api/now/v2/table/incident` with a filter matching nothing | v1: 404; v2: 200 + `[]` |
| F4 | Incident create/read/update | POST incident → GET by `sys_id` → PATCH `state`/`work_notes` → GET | `number` assigned; `sys_id` stable; journal appended |
| F5 | Pagination + ACL interaction | List with `sysparm_limit=2`, walk `offset`; compare row counts | Short pages; note any ACL-shortened pages |
| F6 | Incremental poll | `sysparm_query=sys_updated_on>{T}^ORDERBYsys_updated_on` twice | Second call returns only newer rows; no duplicates after dedupe |
| F7 | Change via `sn_chg_rest` | `POST /api/sn_chg_rest/change/normal` | Confirm path exists (404 vs 201/400 distinguishes "endpoint absent" from "bad payload") |
| F8 | Catalog order | `GET /api/sn_sc/servicecatalog/items/{id}` then `order_now` | REQ + RITM created; record variable names |
| F9 | Attachment round-trip | POST `/api/now/attachment/file` → GET metadata → GET `/file` → DELETE | Binary identical; metadata fields recorded |
| F10 | CMDB read | `GET /api/now/table/cmdb_ci?sysparm_limit=1` and IdentifyReconcile `/query` | Confirm which CMDB path the tenant supports |
| F11 | Approval | Read `sysapproval_approver` for a test approval; update `state` | Confirm approval mutation path + required role |
| F12 | Rate limit | Burst list calls until 429 (non-prod only) | Record `Retry-After` / `X-RateLimit-Rule` presence |
| F13 | Forbidden table | `GET /api/now/table/{restricted}` with least-privilege user | 403 (or empty) — record exact behaviour for the Permission-denied state |
| F14 | Unknown field | GET with `sysparm_fields=number,nonexistent_field_xyz` | Invalid field ignored (per S1) — confirm |

## 18. Capability states (spec §6.2)

States: Supported and verified / Supported but not tested / Unsupported / Permission denied / Not configured / Temporarily unavailable / Unknown. "Supported and verified" here means *verified in official documentation during this review* — **not** verified against a live tenant. No capability below is live-tested.

| Capability | State | Basis |
|---|---|---|
| Incident (CRUD via Table API) | Supported and verified (docs) | S1 |
| Change (CRUD via Table API) | Supported and verified (docs) | S1 |
| Change (via `sn_chg_rest`) | Supported but not tested | §5.3 — corroborated paths |
| Problem (CRUD via Table API) | Supported and verified (docs) | S1 |
| Request (read via Table API `sc_request`/`sc_req_item`) | Supported and verified (docs) | S1 |
| Request (order via `sn_sc`) | Supported but not tested | §5.4 — corroborated paths |
| Tasks (`task`, `change_task`, `sc_task`) | Supported and verified (docs) | S1 (generic table access) |
| CMDB / CI (read via Table API) | Supported and verified (docs) | S1 |
| CMDB (IdentifyReconcile / CMDB Instance API) | Supported but not tested | §5.5 |
| Catalog (read items) | Supported but not tested | §5.4 |
| Knowledge (read via Table API `kb_knowledge`) | Supported and verified (docs) | S1 (generic table access) |
| Knowledge (dedicated KM API) | Unknown | §5.9 — existence only |
| SLA | Unknown | §8 — no dedicated API found; table read unconfirmed |
| User / group lookup (`sys_user`, `sys_user_group`) | Supported and verified (docs) | S1 (generic table access) |
| Comments / work notes (field append) | Supported and verified (docs) | §6 |
| Attachments | Supported and verified (docs) | S3 |
| Relationships (CI relations, task links) | Supported but not tested | Reference fields via Table API; dedicated relationship API not verified |
| Workflow transitions (enumerate) | Unsupported | §8 — no such endpoint |
| Workflow transitions (execute by writing state) | Supported but not tested | §8 — server-side validation; tenant-dependent |
| Approvals (read) | Supported but not tested | §8 — table names unconfirmed officially |
| Approvals (answer) | Unknown | §8 — no dedicated endpoint verified |
| Custom schema discovery | Supported but not tested | §7 — generic Table API + dictionary; no dedicated endpoint |
| Webhooks (API-registered) | Unsupported | §9 |
| Incremental polling (`sys_updated_on`) | Supported and verified (docs) | §9 — components verified in S1 |
| Delete detection | Unknown | §9 — no tombstone feed verified |

## 19. Confidence and tenant-test requirements

- **Overall confidence: MEDIUM-HIGH for the Table/Attachment core; MEDIUM for Change/Catalog/CMDB; LOW for SLA, approvals, worklogs, rate-limit numbers, OAuth client-credentials details.**
- **What could not be verified in this review (INCOMPLETE — do not build on these without a tenant test):**
  1. Full endpoint tables for Change Management, Service Catalog, CMDB Instance/Meta/Ingestion, Import Set, Aggregate, Batch, and Knowledge APIs (index entries verified; detail not fetched — S4/S5/S6/S7/S8/S9).
  2. The REST API Explorer tutorial page (S4) body — task-supplied link, not re-fetched.
  3. Exact OAuth grant support, token lifetimes, and client-credentials enablement on a current release.
  4. Numeric rate limits (per-instance config; no global numbers exist to verify).
  5. Full error-body shape and full HTTP status taxonomy (status-code page linked from S1, not fetched).
  6. Approval record table names and mutation semantics; SLA tables; worklog storage; journal-table API access; delete/audit feed.
  7. Data-residency region list, DPA terms, and release end-of-support dates.
  8. Anything requiring a live instance: all §17 fixtures are unexecuted.
- **Tenant-test requirements (minimum, before the adapter is called "supported"):** a non-production instance with ITSM + Change + Catalog installed; an integration user with documented roles; fixtures F1–F14 executed and their outputs pasted into the test record; the instance release and endpoint versions recorded; rate-limit headers observed (F12); the webhook decision (polling-only vs tenant Business Rule) recorded in writing by the tenant admin.

## 20. Verified facts / assumptions / recommendations / unresolved decisions

- **Verified facts:** Table API six operations + v1/v2 empty-result difference + `sysparm_*` parameters + default limit 10 000 (S1); Attachment API six operations + one-file-per-request + size/type limits respected (S3); existence of Change, Catalog, CMDB, Import Set, Aggregate, Batch, Knowledge APIs (S2 index); role/ACL-gated access (S1); domain-separation parameter + role gate (S1); `sysparm_display_value` semantics incl. encrypted/reference fields (S1).
- **Assumptions (flagged, not facts):** that `sn_chg_rest`/`sn_sc` paths from secondary sources match current official docs; that approval/SLA/worklog table names from secondary sources are correct; that rate-limit rules behave as Fibric describes; that no global OpenAPI catalogue exists.
- **Recommendations:** pin Table API v2; page small; poll on `sys_updated_on` with overlap + dedupe; use a dedicated integration user; treat schema as per-tenant discovered; preserve unknown fields; never blind-retry creates; default to polling-only and treat tenant-side push as an optional, separately-approved setup.
- **Unresolved decisions (for the parent/coordinator, not this dossier):** whether Molecule supports tenant-side Business Rule push at all; whether the adapter ships Change/Catalog via scoped APIs or Table API only in v1; how SLA is represented given no verified API; whether approval answering is in scope for v1.

## 21. Implications for adapter design (short)

- **Transport:** per-instance base URL; pin endpoint versions; OAuth 2.0 Bearer preferred, Basic only for dev/test.
- **Sync:** poll `sys_updated_on` per table with persisted watermark + overlap; no webhook subscription to implement; deletes need an explicit strategy (audit tables or full re-list) — do not silently treat absence as deletion.
- **Schema:** generic table driver + per-tenant field discovery; store raw payloads so unknown/custom fields survive round-trips; never hard-code choice values (e.g. incident state numbers) — resolve display values per tenant.
- **Writes:** state changes are field writes validated server-side; surface server rejections verbatim with the capability state `Permission denied` / `Temporarily unavailable` as appropriate; never fake a successful transition.
- **Errors:** map 429 via `Retry-After`; treat v1-404-on-empty-list as empty, not error; distinguish auth (401), forbidden (403), and missing-endpoint (404 on a scoped API) so the UI can show the right state.
- **Secrets:** tokens/credentials in the OS credential store via the Rust engine; never in SQLite plaintext, never logged.
