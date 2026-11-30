# Molecule ITSM Adapter Dossier — OpenText Service Management (SMAX)

- **Platform:** OpenText Service Management, formerly Micro Focus Service Management
  Automation X (SMAX)
- **Track:** B2 (external ITSM API research, platforms 5–8)
- **Review date:** 2026-12-01
- **Reviewer role:** Research only — no code, no tenant testing performed
- **Overall confidence:** MEDIUM (current official API documentation was found and read, but
  it is version-fragmented and several pages could only be verified via search-indexed
  content; see §19)
- **API version reviewed:** EMS REST API as documented for OpenText Service Management
  2022.11 (docs updated 16 Feb 2025); docs portal also lists versions 2017.11–26.4.
  **Research is NOT marked incomplete** — the official documentation was located and
  verified — but its coverage is partial (see §19).

> Conventions: **Verified** = read in an official OpenText/Micro Focus document on
> 2026-12-01. **Secondary** = reported by a non-vendor source. **Unknown** = not found in any
> source read; resolve by tenant test. No endpoint in this dossier is invented, and no
> private/undocumented endpoint is presented as supported.

## 1. Vendor / product / deployment

- **Vendor:** OpenText (acquired Micro Focus, 2023). **Product:** OpenText Service Management
  ("SMAX" in older branding; docs still use "Service Management Automation X" and the
  `docs.microfocus.com` domain).
- **What it is:** SaaS/on-premise ITSM + ITAM + enterprise service management suite, built on
  a generic **entity** model (Entity Management Service, EMS). Records are entities such as
  `Incident`, `Request`, `Device`, `Person`; fields and relationships are defined per entity
  in tenant metadata.
- **Deployment models:** multi-tenant SaaS (tenant identified by a numeric tenant ID in the
  URL) and on-premise/suite deployments; the API surface is the same EMS surface in both,
  with hosting-specific base URLs. The docs portal lists versions from 2017.11 through 26.4,
  which signals material version-to-version differences (see §15).

## 2. Official source links (all accessed 2026-12-01)

| # | Source | URL |
|---|--------|-----|
| 1 | Overview of the REST API (official) | https://docs.microfocus.com/ITSMA/2018.02/NG/SM_X/Content/8000_DeveloperGuide/ApiRESTIntro.htm |
| 2 | Authentication endpoint service, 2022.11 (official, updated 16 Feb 2025) | https://docs.microfocus.com/doc/423/2022.11/apirestauth |
| 3 | REST API queries, 2022.11 (official) | https://docs.microfocus.com/doc/423/2022.11/queryproperties |
| 4 | Record bulk update and collection APIs, 2022.11 (official — content via search index; direct fetch returned the portal version nav only) | https://docs.microfocus.com/doc/423/2022.11/bulkupdate |
| 5 | Comments API (official) | https://docs.microfocus.com/ITSMA/2018.02/NG/SM_X/Content/8000_DeveloperGuide/ApiRESTComments.htm |
| 6 | How to connect to the REST API, 2021.05 (official; referenced by community/n8n reports) | https://docs.microfocus.com/doc/423/2021.05/connecttorestapi |
| 7 | Enable Google Analytics (official — verifies the cookie-auth pattern, 24.1) | https://docs.microfocus.com/doc/423/24.1/enablega |
| 8 | Integration Engine / Integration Hub (official, 2023.05) | https://docs.microfocus.com/doc/179/2023.05/integrationhub |

Secondary sources cited only where labelled: Axonius SMAX adapter docs
(`docs.axonius.com/docs/opentext-service-management`), Palo Alto Cortex XSOAR SMAX
integration (`xsoar.pan.dev`), Fortinet FortiSOAR SMAX connector docs
(`docs.fortinet.com`), Cyware SMAX app docs, OpenText Marketplace OO SMAX Content Pack,
Fast Lane SMAX Integration Management course outline (module 5 lists the REST API topics),
OpenText community discussions.

**Access note (honest):** the `docs.microfocus.com/doc/423/2022.11/...` pages sometimes
render only the documentation-portal version navigation to the text fetcher (e.g. the
bulk-update page). Their content was verified through the search index, which returned the
full page text. This is a fetcher limitation, not a documentation absence — but it is why
confidence is MEDIUM rather than HIGH, and why §19 requires re-verification against a live
tenant and the current docs set (26.x).

## 3. API version and lifecycle

- **Current API family:** the **EMS REST API** (Entity Management Service), plus the separate
  **Comments API**, **Manage Persons API**, **Analytics REST API**, **Case Exchange API** and
  **Encryption domain API** (verified list in the Overview page).
- **Versioning:** the API is versioned by the **product release** (2022.11, 2023.05, 24.x,
  25.x, 26.x), not by a URI version number. The docs portal lists 2017.11–26.4 side by side.
- **Deprecation (verified):** the old authentication API
  `/auth/authentication-endpoint/authenticate/login` is **deprecated**; the Access-Token API
  `/auth/authentication-endpoint/authenticate/token` is the recommended replacement
  (auth page, updated 16 Feb 2025).
- **Support statement (verified, Overview page):** "Only the public APIs documented in this
  section are supported. No other APIs are supported in Service Management." The adapter
  must not use undocumented endpoints (including any browser-observed UI calls).
- **Lifecycle risk:** MEDIUM. The EMS surface is stable across many releases, but auth and
  entity behaviour have changed between releases, and the newest docs set (26.x) was not
  fully readable in this review.

## 4. Authentication and scopes

- **Step 1 — obtain a token (verified, official auth page):**
  `POST /auth/authentication-endpoint/authenticate/token?TENANTID=<tenant-id>` with JSON body
  `{"login": "<user>@<domain>", "password": "<password>"}`. The response body contains the
  token (a long opaque string). If authenticating with an **integration user**, the
  `?TENANTID=` query part may be omitted — the system supplies the tenant ID associated
  with that user.
- **Step 2 — use the token (verified, official Enable-GA doc and "How to connect" doc):**
  send it as a **Cookie header**: `Cookie: SMAX_AUTH_TOKEN=<token>`. This is unusual and
  easy to get wrong: it is a cookie, not an `Authorization: Bearer` header, for EMS calls.
  (One community report confirms the same cookie works in Postman; an n8n user hit 401s
  only because of a wrong host in the second call, not because of the cookie mechanism.)
  The token-exempt calls are "get sample data model" and "get sample topology query" per an
  OMi doc — that doc is for a different product (OMi/RTSM), so do not rely on it for SMAX.
- **Token lifetime: Unknown.** No expiry/refresh statement was found in the pages read.
  Tenant test must measure it (and whether re-authentication mid-sync is required).
- **No API keys, no OAuth:** no API-key or OAuth flow is documented for EMS. Authentication
  is username/password (+ integration users) exchanged for a token.
- **Authorisation:** the token carries the authenticating user's SMAX roles/permissions,
  including record-type permissions (e.g. a distinct **Comments** permission is required to
  update/delete comments — verified, Comments API page) and data-domain scoping
  (`DataDomains` field seen on `PersonGroup`). There is no scope list to request.
- **Case Exchange authorisation (secondary, Axonius):** access is restricted to the
  **Authorized User** of each configured External System — for GET calls the authenticated
  user must match the Authorized User for the system URL parameter; for POST calls it must
  match the Authorized User defined in the `ExternalSystem` record's `ext_properties`.
  Only tenant administrators can create/update External System records. **Integration users
  cannot access the EMS API directly and must use the Case Exchange API** (Axonius).
- **Secret handling:** username/password and the session token are bearer-equivalent; the
  token must live in the OS credential store / Rust secret store and be refreshed without
  ever reaching the renderer or logs.

## 5. Endpoint inventory (verified endpoints only)

Base: `https://<serverAddress>/rest/<tenant-id>/...` for EMS; `https://<serverAddress>/auth/...`
for authentication. `<tenant-id>` is numeric (e.g. `123456` in examples); the docs say to
find it by right-clicking the **Launch** button for the product in MyAccount and copying the
link address (the number after `TENANTID=`).

| Operation | Method + path (verified) | Notes |
|---|---|---|
| Authenticate (token) | `POST /auth/authentication-endpoint/authenticate/token?TENANTID=<tenant-id>` | Body `{"login","password"}` |
| Authenticate (deprecated) | `POST /auth/authentication-endpoint/authenticate/login` | Deprecated — do not use |
| Get single record | `GET /rest/<tenant-id>/ems/<EntityType>/<id>?layout=<fields>` | e.g. `/ems/Device/123456`, `/ems/Incident/11704` |
| Query a collection | `GET /rest/<tenant-id>/ems/<EntityType>?filter=…&layout=…&size=…&skip=…&order_by=…&meta=totalCount` | See §10 |
| Bulk create / update | `POST /rest/<tenant-id>/ems/bulk` | Body: `operation` (CREATE/UPDATE) + `records` + `relationships` arrays |
| Add single comment | `POST /rest/<tenant-id>/collaboration/comments/<EntityType>/<EntityId>` | Body has a `Body` property; response includes generated comment ID |
| Add multiple comments | `POST /rest/<tenant-id>/collaboration/comments/bulk/<EntityType>/<EntityId>` | No data returned |
| Get comments | `GET /rest/<tenant-id>/collaboration/comments/<EntityType>/<EntityId>[?PrivacyType=PUBLIC]` | Array of comments |
| Get comments (anonymous agent info) | `GET /rest/<tenant-id>/collaboration/comments/<EntityType>/<EntityId>/WithAnonymousAgentInfo` | |
| Get single comment | `GET /rest/<tenant-id>/collaboration/comments/<EntityType>/<EntityId>/<CommentId>` | |
| Update comment | `PUT /rest/<tenant-id>/collaboration/comments/<EntityType>/<EntityId>/<CommentId>` | Requires Comments permission |
| Delete comment | `DELETE /rest/<tenant-id>/collaboration/comments/<EntityType>/<EntityId>/<CommentId>` | Requires Comments permission; also listed as "Delete Comment API" in the SIM course |
| Manage persons | (endpoints exist per Overview; paths not captured) | Create/update/delete users; create/update contacts; "Additional User Data" |
| Analytics REST API | (exists per Overview; paths not captured) | Reporting services |
| Case Exchange API | (exists per Overview/Axonius; paths **not verified** — do not guess) | Exchange records with an external system |
| Encryption domain API | (exists per Overview; paths not captured) | Manage encryption domains |

**Entity types verified by name in sources read:** `Incident`, `Request`, `Device`,
`Person`, `PersonGroup`, `User`, `Contract` (secondary — Cyware bulk-action values),
`Group` (community discussion about deleting a group record via EMS, with the warning that
it is "not officially supported"). **Entity-type names are case-sensitive** (verified,
FortiSOAR docs).
**NOT verified as EMS entity types:** `Problem`, `Change`, `Task`, knowledge articles,
service-catalog offerings, SLA policies. The CloudSlang content pack and the XSOAR
integration both expose **only Incidents and Requests** as first-class folders/commands,
which is weak evidence that Problem/Change may not be EMS-addressable in the same way —
but it is not proof of absence. **Treat Problem/Change/Task as Unknown; the tenant test
must attempt `GET /rest/<tenant-id>/ems/Problem` etc. and record the result rather than
assuming.**
**NOT verified:** any DELETE for a single record via EMS (bulk supports CREATE/UPDATE only
per the docs text read; the CloudSlang pack lists `delete_incident`/`delete_entities`, so a
delete mechanism exists, but its exact contract was not read — tenant-test), any attachment
upload endpoint, any SLA/knowledge/catalog endpoint, any workflow-transition or approval
endpoint.

## 6. Object and field schemas

- **No published fixed schema.** Fields are per-entity and per-tenant, selected with the
  **`layout`** parameter: either a comma-separated field list
  (`?layout=Id,Name,GroupType,Upn,Status,AssignmentStrategy,DataDomains`) or `FULL_LAYOUT`.
  The bulk-update doc's example Incident layout lists ~40 fields, including (verified):
  `Id`, `DisplayLabel`, `Name`, `Description`, `Status`, `Priority`, `Urgency`, `Category`,
  `ImpactScope`, `PhaseId`, `ProcessId`, `LastUpdateTime`, `EmsCreationTime`, `CreatedBy…`,
  `OwnedByPerson`, `AssignedPerson`, `AssignedGroup`, `ServiceDeskGroup`, `RecordedByPerson`,
  `RequestedByPerson`, `SolvedByPerson`, `ClosedByPerson`, `SolvedTime`, `CloseTime`,
  `ExpectedResolutionTime`, `NextTargetTime`, `RegisteredForActualService`,
  `RegisteredForLocation`, `Solution`, `ProblemCandidate`, `KnowledgeCandidate`,
  `MajorIncident`, `Escalated`, `Active`, `IsDeleted`, `GlobalId`, `ExternalProcessReference`,
  `IncidentAttachments`, `UserOptions`, `UserOptionsType`, `AllStakeholders`,
  `ExplicitStakeholders`, `FirstTouch`, `CompletionCode`, and workflow-plan fields
  `TasksExecutionPlanClassify`, `TasksExecutionPlanInitialSupport`,
  `TasksExecutionPlanEscalate`, `TasksExecutionPlanValidate`, `TasksWorkspace`,
  `TasksInternalData`.
- **Special field types (verified, SIM course module 5):** enumerations, entity links,
  date/time, images. Related-record properties can be retrieved in one query
  (`OwnedByPerson.Name`, `OwnedByPerson.Email` — verified in the queries doc).
- **Invalid characters (verified, Overview):** control characters 0x0–0x8, 0xB–0xC,
  0xE–0x1F, 0xD8–0xDFFF, 0xFFFE–0xFFFF and anything after 0x110000 are invalid in REST
  call field values. The adapter must sanitise or reject such input.
- **Schema discovery: partial/Unknown.** No `$metadata`/`describe` endpoint was found.
  Discovery in practice is: (a) request records with a broad `layout` and read the returned
  keys; (b) the "get sample data model" call mentioned in OMi docs (different product —
  do not rely on it); (c) tenant Studio metadata (UI-side). The adapter must therefore
  treat the field set as discovered-at-runtime and persist it per tenant.

## 7. Custom-field discovery

- **Partially verified.** Custom fields are ordinary entity fields in SMAX (custom
  applications / custom entities are created in Studio); they appear in `layout` results
  like any other field. There is no dedicated custom-field discovery endpoint found.
- **Implication:** discovery = fetch a sample record with `FULL_LAYOUT` (or a wide layout)
  and diff the returned keys against the known standard set; custom entities are addressed
  by their entity-type name like standard ones (assumption — tenant-test).
- **Unknown:** whether custom entities support the bulk API and the Comments API identically
  to standard entities.

## 8. Workflow and approval model

- **Workflow (in-product, not API-verified):** SMAX records run Studio workflows; the
  Incident field set includes `PhaseId`, `ProcessId` and `TasksExecutionPlan*` fields, and
  status values such as `Ready` are used in filters (verified in XSOAR docs). There is **no
  documented workflow-transition endpoint** in the sources read — transitions happen by
  updating fields (e.g. `Status`) through EMS, subject to server-side workflow rules and
  the record **locking system** (verified as a topic: "Locking system", "Get Lock Status" —
  secondary Cyware lists lock/unlock user actions; record locking affects concurrent EMS
  updates and must be handled, not ignored).
- **Approvals: Unknown.** No approvals endpoint was found. The integrations matrix mentions
  approving approvals **via email** as an SMAX capability — that is not an API. Do not claim
  approval support.
- **Tasks: Unknown as an API surface.** `TasksExecutionPlan*` fields exist on Incident, but
  no standalone Task entity/endpoint was verified.

## 9. Webhooks and polling

- **Outbound webhooks (SMAX → Molecule): no native webhook subscription API found.**
  Outbound push is achieved inside the tenant via the **Integration Engine / Integration
  Studio**: an admin configures an endpoint (e.g. "Rest Executor 2.0"), an integration with
  a Generic connector, and a scenario/rule that sends a POST to an external URL when a
  business rule fires (verified in community reports — a user successfully sent Discord
  webhook messages this way on 2022.11). This is admin configuration, not something the
  adapter can subscribe to over the API, and "it isn't possible to directly send a request
  to the Integration Engine" (verified, Integration Engine doc). The **Case Exchange**
  framework is the vendor's built-in two-way sync mechanism (ACTIVE–ACTIVE, ACTIVE–PASSIVE,
  ACTIVE–SEMI-ACTIVE modes — verified), but it is configured between SMAX and a peer system,
  not a generic webhook feed for Molecule.
- **Polling (verified mechanism):** EMS collection queries with `filter`, `size`, `skip`,
  `order_by`, `meta=totalCount`. Incremental sync can filter on `LastUpdateTime` (a verified
  Incident field) — the exact filter syntax for datetime comparison must be confirmed from
  the collection query protocol in the tenant test. There is no documented delta feed,
  `updated_since` parameter, or change-tracking endpoint.
- **Inbound to SMAX:** the EMS API itself is the inbound path; the Integration Engine can
  also pull from external systems on a schedule (ACTIVE–PASSIVE mode).

## 10. Pagination and rate limits

- **Pagination (verified):** `size` (max records to return) and `skip` (records to skip)
  query parameters; `meta=totalCount` returns the total. Example from the community
  (verified working query): `…/ems/PersonGroup?filter=…&layout=Id,Name,…&meta=totalCount&size=250&skip=0`.
- **Page-size cap: Unknown.** `size=250` is attested in a working example; no maximum is
  stated in the sources read. Do not assume 250 is the max — tenant-test with increasing
  sizes and honour short pages.
- **Filter language (verified in outline):** the REST API collection query protocol
  supports operators including `in(...)`, `startswith(...)`, `=` comparisons, related-record
  paths (`OwnedByPerson.Name`), many-to-many properties, grouped/aggregated queries, and
  query-language extensions. Special characters in values must be URL-encoded (`&` → `%26`,
  space → `%20`, `'` → `%27` — verified in community answers). The full operator list was
  not captured — tenant-test against the protocol doc.
- **Rate limits: Unknown.** No rate-limit statement was found in the official docs read.
  The adapter must implement conservative concurrency and back-off regardless, and the
  tenant test must probe for 429 behaviour.

## 11. Attachments / comments / worklogs

- **Comments (verified, full CRUD):** see §5 table. Privacy filtering via
  `?PrivacyType=PUBLIC`; anonymous-agent variant exists. Comments permission required for
  update/delete.
- **Attachments (Unknown):** the `IncidentAttachments` field appears in Incident layouts,
  and a community discussion describes uploading a file to SMAX via REST (with a filename
  encoding workaround for Cyrillic names), but the upload endpoint, its method, size limits
  and download path were **not** verified in official docs read. Do not implement attachment
  upload/download until a tenant test pins the contract. Record the capability as Unknown.
- **Worklogs / time entries (Unknown):** no time-entry endpoint was found in the sources
  read. Time may be tracked inside workflow/task fields; unproven.

## 12. Error taxonomy and retry rules

- **Verified signals:** `401` on bad/missing token (community/n8n reports; the token flow
  itself implies it). Record locking can reject concurrent updates (locking system is a
  documented EMS topic). Deleting a group record via EMS is "not officially supported" and
  risks data-consistency issues (verified, community answer from an OpenText participant) —
  the adapter must never attempt deletes of records the docs do not support deleting.
- **Not verified:** the error-body JSON shape, a status-code table, 429/503 behaviour,
  validation-error format, or whether bulk operations are atomic/partial (the bulk doc
  describes a job-status JSON structure — "Get job status" — implying asynchronous bulk
  processing, but its contract was not captured). **Retry rules are therefore adapter policy,
  not vendor fact:** never retry 401 without re-authenticating; re-authenticate on 401 and
  retry once; treat 429/503 (if observed) as retryable with back-off; never blindly retry a
  bulk CREATE.
- **Bulk job status (partial):** a "Get job status JSON structure" exists per the SIM course
  outline; its endpoint was not verified — tenant-test.

## 13. Required permissions

- The authenticating user (or integration user) needs SMAX roles granting read/create/update
  on each entity type the adapter touches, plus **Comments** permission for comment
  update/delete (verified). For Case Exchange, the Authorized User of the External System
  governs (secondary, Axonius) and only tenant admins manage External Systems.
- **Tenant-test requirement:** enumerate the integration user's effective permissions per
  entity in the tenant; map failures to "Permission denied" per capability.

## 14. Privacy and data residency

- **Unknown from sources read.** No region, data-residency, GDPR or retention statement was
  found in the API docs reviewed. The tenant is identified by numeric ID and the base URL is
  tenant-specific, but where data resides (SaaS region vs on-premise) must come from the
  tenant's contract, not the API docs. Do not assert a residency claim.
- **Scoping note (verified):** `DataDomains` on PersonGroup and per-record assignment fields
  indicate multi-domain scoping inside a tenant; the adapter must preserve and respect
  domain fields rather than flattening them away.

## 15. Edition caveats

- **Version spread is the main risk:** docs exist for 2017.11–26.4; the auth deprecation and
  Integration Engine capabilities differ by release (a community report notes "newer
  versions have new capabilities" vs 2022.05). The adapter must record the tenant's exact
  SMAX version at connect time and gate behaviour on it.
- **SaaS vs on-premise/suite:** base URLs and tenant-ID handling differ (MyAccount launch
  links for SaaS; direct host for on-premise). The Case Exchange / OPB (On-Premises Bridge)
  agent exists to reach systems behind a firewall — relevant only if the tenant uses it.
- **Suite vs standalone:** SMAX can run inside the SMA suite with UCMDB (SACM) integration;
  CMDB entities in that case may be UCMDB-backed, with a different API (UCMDB REST API) —
  out of scope for this dossier.

## 16. Capability states (spec §6.2)

| Capability | State | Basis |
|---|---|---|
| Incident | Supported and verified | EMS get/query/bulk + Comments API, official docs |
| Change | Unknown | No Change entity/endpoint verified in sources read |
| Problem | Unknown | No Problem entity/endpoint verified in sources read |
| Request | Supported and verified | EMS entity `Request` (CloudSlang/XSOAR), official docs pattern |
| Tasks | Unknown | `TasksExecutionPlan*` fields only; no Task endpoint verified |
| CMDB / CI | Supported but not tested | `Device` entity verified; CI relationships via EMS related-record queries (pattern verified, CI specifics not) |
| Catalog | Unknown | No catalog/offering endpoint verified |
| Knowledge | Unknown | Only `KnowledgeCandidate` field on Incident; no KB endpoint verified |
| SLA | Unknown | Only `NextTargetTime`/`ExpectedResolutionTime` fields; no SLA endpoint verified |
| User / group lookup | Supported but not tested | `Person`/`PersonGroup`/`User` entities verified by name; Manage Persons API exists (paths not captured) |
| Comments / work notes | Supported and verified | Full Comments API, official docs |
| Attachments | Unknown | Field exists; upload/download contract not verified |
| Relationships | Supported but not tested | Bulk `relationships` array + related-record queries, official docs |
| Workflow transitions | Supported but not tested | Via EMS field updates under workflow rules; no transition endpoint |
| Approvals | Unknown | No approvals endpoint found |
| Custom schema discovery | Supported but not tested | Via `layout`/`FULL_LAYOUT` sampling; no describe endpoint found |
| Webhooks (outbound to Molecule) | Unsupported (via API) | Only admin-configured Integration Studio push; no subscription API |
| Incremental polling | Supported but not tested | `filter` on `LastUpdateTime` + `size`/`skip`; datetime filter syntax to confirm |

## 17. Unsupported features (do not build)

- Any use of undocumented/private endpoints (the Overview page states only documented public
  APIs are supported).
- The deprecated `/authenticate/login` endpoint.
- Deletes of records the docs do not support deleting (e.g. groups — data-consistency risk).
- Case Exchange paths — **not** documented in the sources read; do not guess CES URLs.
- Outbound webhook subscription (admin-configured Integration Studio only).
- Approval, SLA-policy, knowledge and catalog operations until a tenant test proves the
  backing entities exist.

## 18. Test fixtures (from documentation examples — no live data)

- Auth: `POST /auth/authentication-endpoint/authenticate/token?TENANTID=<tenant-id>`,
  body `{"login":"demoUser@microfocus.com","password":"Password1"}` (docs example user —
  not a real credential).
- Cookie: `SMAX_AUTH_TOKEN=<token>` (token value is the opaque string returned by the
  auth call; the example token in the docs is not reproduced here).
- Query: `GET /rest/<tenant-id>/ems/PersonGroup?filter=Name='R%26D'&layout=Id,Name`
- Paged query: `GET /rest/<tenant-id>/ems/PersonGroup?…&meta=totalCount&size=250&skip=0`
- Single record: `GET /rest/<tenant-id>/ems/Incident/11704?layout=Id,Status,…`
- Comment: `POST /rest/<tenant-id>/collaboration/comments/Incident/<id>`

## 19. Confidence and tenant-test requirements

- **Confidence: MEDIUM.** The official documentation was located and the core EMS + auth +
  comments surfaces were verified from official pages, but: (a) the newest docs set (26.x)
  was not fully readable; (b) some 2022.11 pages only yielded content via the search index;
  (c) Problem/Change/Task/catalog/knowledge/SLA/attachment surfaces could not be verified
  at all from the sources read.
- **This dossier is therefore a verified-but-partial picture, not an incomplete-research
  verdict:** the official docs exist and were read; the gaps are gaps in the *docs as
  found*, and each is assigned a tenant test below rather than filled by guessing.
- **Tenant tests required (in order):**
  1. Confirm the tenant's exact SMAX version and re-read the matching docs set (26.x).
  2. Authenticate with an integration user; measure token lifetime and 401/re-auth behaviour.
  3. Probe entity existence: `GET /rest/<tenant-id>/ems/{Incident,Request,Problem,Change,Task}`
     with a minimal layout; record which return data vs errors.
  4. Determine the `size` cap, the datetime filter syntax for `LastUpdateTime`, and the
     error-body shape (capture one 400/401/404).
  5. Test bulk create/update + job-status polling on a non-production record.
  6. Test the Comments API end-to-end, including the Comments-permission failure case.
  7. Test attachment upload/download if the tenant needs it — find the contract first;
     do not ship attachment support on the community anecdote alone.
  8. Test record locking: concurrent update behaviour and lock error shape.
  9. Confirm whether Case Exchange is configured/needed, and if so obtain its documented
     endpoints from the tenant's own docs — do not guess CES paths.
  10. Confirm data residency/region from the tenant contract.
- **Assumptions recorded:** custom entities behave like standard ones under EMS (unproven);
  `FULL_LAYOUT` sampling is an acceptable schema-discovery method (unproven as complete);
  Problem/Change may exist as entities (unproven — hence Unknown, not assumed present).

## 20. Implications for adapter design (research only — no implementation)

- Treat SMAX as a **generic-entity** adapter: entity type + layout-driven fields, keyed by
  `Id`, with the tenant's entity catalogue discovered at connect time and cached in SQLite.
- Authenticate with the token endpoint, store the token as a cookie (`SMAX_AUTH_TOKEN`), and
  build re-authentication into the request path (401 → re-auth once → retry once); never
  persist the user's password beyond the initial exchange if it can be avoided, and never
  log the token.
- Prefer the **bulk API** for writes (the docs recommend it for performance) and poll bulk
  job status where the contract supports it; never assume bulk is atomic.
- Poll with `filter` + `size`/`skip` + `meta=totalCount`, keyed on `LastUpdateTime`; respect
  record locking (surface lock conflicts as "Temporarily unavailable", not as failures).
- Offer only what is verified: Incident, Request, Device/CI reads, relationships, comments.
  Present Problem, Change, Tasks, catalog, knowledge, SLA, approvals and attachments as
  **Unknown** in the UI until the tenant test promotes them — never fake success.
- Preserve unknown fields verbatim (the `layout` response is the record); sanitise control
  characters listed in §6 before sending values.

## 21. Distinguish: verified / assumed / recommended / unresolved

- **Verified:** EMS + auth + comments endpoints and shapes (§5); cookie auth (§4);
  deprecation of `/authenticate/login`; "only public APIs supported"; size/skip pagination;
  filter-language outline; invalid-character list; Integration Engine modes.
- **Assumed:** custom entities behave like standard ones; `FULL_LAYOUT` sampling discovers
  the schema adequately; integration users are the right auth principal for Molecule
  (recommended by the docs pattern, unproven in a tenant).
- **Recommended:** bulk writes, `LastUpdateTime` polling, lock-aware retries (§20).
- **Unresolved:** Problem/Change/Task/catalog/knowledge/SLA/attachment surfaces; token
  lifetime; size cap; error-body shape; bulk job-status contract; Case Exchange endpoints;
  data residency — all §19 tenant tests.
