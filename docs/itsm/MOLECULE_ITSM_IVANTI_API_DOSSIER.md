# Molecule ITSM Adapter Dossier — Ivanti Neurons for ITSM

- **Platform:** Ivanti Neurons for ITSM (formerly Ivanti Service Manager / HEAT Service Management)
- **Track:** B2 (external ITSM API research, platforms 5–8)
- **Review date:** 2026-12-01
- **Reviewer role:** Research only — no code, no tenant testing performed
- **Overall confidence:** HIGH (official documentation directly read and current)
- **API version reviewed:** REST API (OData-based business-object API) + REST API V2 (`odatav2`); docs published 2026-07-14, updated 2026-10-27

> Conventions used in this dossier: **Verified** = read in an official Ivanti document on 2026-12-01.
> **Secondary** = reported by a non-Ivanti source; treat as corroboration only. **Unknown** = not
> found in any source read; must be resolved by a tenant test before the adapter relies on it.
> Nothing in this dossier invents an endpoint. Endpoints not listed here were not verified.

## 1. Vendor / product / deployment

- **Vendor:** Ivanti. **Product:** Ivanti Neurons for ITSM (Cloud and on-premise/"Premise").
- **What it is:** ITSM suite (incident, problem, change, service request, tasks, CMDB/asset,
  knowledge, SLA) built on a generic **business-object** model. Almost everything the API
  exposes is a "business object" (out-of-the-box or customer-defined), addressed by name.
- **Deployment models:** Cloud (multi-tenant, tenant URL such as `https://{tenant}.ivanticloud.com`
  or `https://xyz.api-example.com` in docs examples) and on-premise. The REST API exists in
  both, but behaviour differs in places (see §15).
- **Related product names that appear in sources:** Service Manager, ISM, HEAT. The docs hub
  (`docs.ivanti.com`) is the current canonical location; older content lives at
  `help.ivanti.com/ht/help/en_US/ISM/...` (2023/2025/2026 version paths).

## 2. Official source links (all accessed 2026-12-01)

| # | Source | URL |
|---|--------|-----|
| 1 | REST API index (official, current) | https://docs.ivanti.com/neurons-for-itsm/admin-user-help/enu/latest/rest-api |
| 2 | Structure of the API URL (official) | https://docs.ivanti.com/neurons-for-itsm/admin-user-help/enu/latest/structure-of-the-api-url |
| 3 | Metadata API (official) | https://docs.ivanti.com/neurons-for-itsm/admin-user-help/enu/latest/metadata |
| 4 | Quick Actions (official) | https://docs.ivanti.com/neurons-for-itsm/admin-user-help/enu/latest/quick-actions |
| 5 | Attachment (official) | https://docs.ivanti.com/neurons-for-itsm/admin-user-help/enu/latest/attachment |
| 6 | Working with Webhooks (official) | https://docs.ivanti.com/neurons-for-itsm/admin-user-help/enu/latest/working-with-webhooks |
| 7 | Supported APIs (Ivanti help, 2023) — task-supplied starting point | https://help.ivanti.com/ht/help/en_us/ism/2023/Admin-User/Content/Configure/API/Supported_APIs.htm |
| 8 | Developer docs (Ivanti help) — task-supplied starting point | https://help.ivanti.com/ht/help/en_us/ism/2026/Admin-User/Content/Configure/DEVELOP.htm |
| 9 | Throttling settings (official help) | https://help.ivanti.com/ht/help/en_us/ism/2023/installanddeploy/content/install_deploy_guide/Throttling_Config.htm |
| 10 | Ivanti Neurons APIs hub (official) | https://docs.ivanti.com/neurons-api |

Secondary sources cited only where labelled: Ivanti support hub article 000051273 (extended
business objects), Ivanti forums (rate-limit article), Ivanti Neurons ITSM Connector Guide
(`docs.ivanti.com/rbvm-help/ivanti-neurons-for-itsm-connector-guide`), Serval integration docs
(`docs.serval.com/sections/integrations/ivanti-itsm`).

## 3. API version and lifecycle

- **Current API:** the OData business-object REST API. No numeric version is published for
  the v1 surface; it is identified by the path `/api/odata/businessobject/`.
- **REST API V2** (`/api/odatav2/businessobject/...`) is documented on the same index page
  (verified). Its stated improvement is **nested filters using brackets** for complex logical
  grouping; each parsed filter rule carries `FieldName`, `Value`, `Join` (AND/OR),
  `BracketLevel`, `IsClosingBracket`. No deprecation of v1 is stated on the pages read.
- **Docs currency:** the `latest` docs set was published 2026-07-14 and updated 2026-10-27
  (per page footers). The hub article on extended objects lists applicability up to
  Cloud 2026.2.0.
- **Lifecycle risk:** LOW for the business-object surface — it is the documented, current
  integration surface. The older SOAP/"Integration Web Service" (`Working with the Ivanti
  Integration Web Service`, help.ivanti.com) still exists for service-request submission
  (`SubmitRequest`, `GetRequestData`, etc.) but is a separate, legacy surface; the adapter
  should not mix the two without a tenant decision.

## 4. Authentication and scopes

- **Method (verified, official + corroborated):** a **REST API key**. An administrator creates
  a key group and a key under Configuration → Security Controls → API Keys; the credential
  used on the wire is the key's **Reference ID**, sent as:
  `Authorization: rest_api_key=<Reference ID>` (verified in Ivanti hub article "Invalid
  Session Key or Authentication Token", and in the Serval and SmartTile integration docs).
- **Identity model:** when creating the key, **On Behalf Of** (user) and **In Role** (role) must
  be configured; the key acts with that user's/role's permissions. If either is missing the
  API returns an invalid-session/auth-token error (verified, hub article).
- **No OAuth 2.0 / scopes:** no OAuth flow or scope list is documented for this API in any
  source read. Authorisation is entirely the RBAC of the "On Behalf Of" user/role.
  (Do not assume a scope model exists.)
- **Session/login flow:** the URL-structure page states a separate fixed path for log-in and
  log-out APIs, `/api/rest/authentication`. Its request/response contract was **not** read in
  this review — Unknown; the API-key flow is the documented machine-to-machine path and is
  what third-party connectors use.
- **Key properties (secondary):** the key is static and does not expire (Serval docs). Treat
  as secondary — confirm in the tenant, and plan rotation as an operational procedure.
- **Secret handling implication:** the Reference ID is a bearer-equivalent secret. Molecule
  must store it in the OS credential store / Rust secret store, never in logs or the renderer.

## 5. Endpoint inventory (verified endpoints only)

Base: `{tenant url}/api/odata/businessobject/` (v1) or `{tenant url}/api/odatav2/businessobject/` (v2).
`{business object name}` is plural and suffixed with "s" (verified: metadata and quick-action
pages both state this). `{business object unique key}` is the **RecID**.

| Operation | Method + path (verified) | Notes |
|---|---|---|
| List business objects | `GET /api/odata/businessobject/{plural}` | `$top`, `$skip`, `$filter`, `$orderby`, `$search` |
| Get one | `GET /api/odata/businessobject/{plural}('{RecID}')` | RecID example in docs: `02818A8426C9402E8DFE7C8D3132F783` |
| Create | `POST /api/odata/businessobject/{plural}` | Out-of-the-box or custom objects |
| Update | `PATCH /api/odata/businessobject/{plural}('{RecID}')` | Per REST API index ("Update Business Object") |
| Delete | `DELETE /api/odata/businessobject/{plural}('{RecID}')` | Per REST API index |
| Search by keyword / saved search | `GET …?$search=Printer` / saved-search function | Per REST API index ("Search") |
| Get related objects | Relationship APIs (`$Ref` links) | Link / get-related / delete-related |
| Link related objects | `PATCH …/incidents('{RecID}')/IncidentContainsJournal('{journalRecID}')/$Ref` | Verified in the RBVM Connector Guide |
| Metadata (fields, relationships, templates, quick actions, saved searches) | `GET /api/odata/{plural}/$metadata` | Note: **no** `/businessobject/` segment in this path (verified) |
| Quick action (close, clone, resolve…) | `POST /api/odata/businessobject/{plural}('{RecID}')/{quick action name}` | Quick-action ID/name from Metadata API |
| Apply template | Per REST API index ("Templates") | Exact path not captured in pages read — tenant-test |
| Upload attachment | `POST /api/rest/Attachment` | Verified in Connector Guide |
| Get attachments | `GET /api/odata/businessobject/attachments?$filter=ParentLink_RecID eq '{RecID}'` | Verified in Connector Guide |
| Delete attachment | `POST /api/rest/Attachment?ID={attachment_id}` | Verified in Connector Guide (POST, not DELETE) |
| Form definition | `POST /api/rest/FormMetaData/GetFormDefinition/{tickettype}` | Verified in Connector Guide |
| Validate form fields | `POST /api/rest/FormMetaData/ValidateBusinessObject/{tickettype}/Insert` | Verified in Connector Guide |
| Validated field values | `POST /api/rest/FormMetaData/GetValidatedFieldValues/{tickettype}` | Verified in Connector Guide |
| Webhook (inbound) | Tenant-configured ITSM endpoint (see §10) | Inbound only |

**Business objects named in official sources:** `incidents`, `changes`, `alerts`, `employees`,
`problems` (quick-action page), `journals`, `journal__emails`, `journal__notes`,
`task__assignments`, `attachments`, `CI#CIs` (configuration items, per third-party
integration docs — secondary). Service requests are created/read through the business-object
API and the legacy Integration Web Service (`SubmitRequest`); the exact plural business-object
name for service requests was **not** verified in the pages read — tenant-test via `$metadata`
discovery.
**Extended objects (verified, hub article 000051273):** a dot in the UI name becomes a double
underscore in the API, and the second part is pluralised: `Task.Assignment` →
`task__assignments`; `Journal.Email` → `journal__emails`; journals themselves →
`journals`. One third-party doc uses `journal__notess` for Journal.Notes — the pluralisation
rule is inconsistent across sources; resolve against the tenant's `$metadata`, never hard-code.
**NOT verified:** any dedicated endpoint for approvals, SLA policies, knowledge articles, or
service-catalog items in the REST API index. They may exist as business objects (discoverable
via `$metadata`), but no endpoint was read — see capability table (§16).

## 6. Object and field schemas

- **No fixed schema is published.** Fields are tenant-defined: the authoritative schema source
  is the **Metadata API** (`$metadata`), which returns OData `Property` elements (fields),
  `NavigationProperty` (relationships), `Actions` (templates and quick actions) and `Function`
  (saved searches) — verified mapping table on the Metadata page.
- **Key fields seen in examples (verified):** `RecID` (unique key), `Status`, `Owner`
  (filter example: `$filter=Status eq 'Active'`, `$filter=owner eq 'JClerk'`), `Category`,
  `Service`, `Priority`, `ProfileLink` (tenant-required create fields vary; SmartTile doc,
  secondary). Incident create commonly requires tenant-specific fields — the adapter must
  fetch the form definition (`GetFormDefinition`) and validate (`ValidateBusinessObject`)
  rather than assuming a fixed required-field set.
- **Field discovery procedure (verified):** `GET /api/odata/{plural}/$metadata` per object,
  plus `POST /api/rest/FormMetaData/GetFormDefinition/{type}` for the create form.
- **Unknown fields:** the OData payload returns whatever fields the object has; preserving
  unknown fields on round-trip is feasible because update is a PATCH of named fields, but
  whether PATCH silently drops unrecognised fields was not verified — tenant-test.

## 7. Custom-field discovery

- **Supported and verified in principle:** customer-defined business objects can be created
  via the API ("Create out-of-the-box or custom business objects"), and custom fields on
  standard objects are ordinary `Property` elements in `$metadata`.
- **Discovery mechanism:** `$metadata` per object + `GetFormDefinition` / `GetValidatedFieldValues`.
  There is no separate "custom fields" endpoint; custom vs standard is not distinguished in
  the metadata — the adapter must treat all discovered fields uniformly and persist the
  tenant's field list for mapping.
- **Assumption (unverified):** custom objects follow the same plural-name + RecID convention.
  Tenant-test before relying on it.

## 8. Workflow and approval model

- **Workflow transitions:** there is **no generic "transition" endpoint**. Status changes are
  performed either by PATCHing the `Status` field (subject to business rules) or by invoking
  a **quick action** (close / clone / resolve / tenant-defined actions) — verified. Which
  mechanism a given tenant requires is tenant-specific: quick-action names come from
  `$metadata` (`Actions` element).
- **Approvals:** no approvals endpoint appears in the REST API index or in any page read.
  Approvals in Ivanti are workflow/business-rule driven (approval tasks/steps inside the
  record lifecycle). **Capability: Unknown** — the adapter must not claim approval
  submission/decision support until a tenant test finds the backing business object or quick
  action (likely an approval task object or a quick action; unproven).
- **Service requests:** submission path is the legacy Integration Web Service
  (`SubmitRequest`, `GetRequestData`, `FetchServiceReqValidationListData`) per help.ivanti.com,
  and/or the business-object API. The REST-API-only path for a full request-offering flow
  (categories → templates → submit → requested items) was **not** verified end-to-end.

## 9. Webhooks and polling

- **Outbound webhooks (Ivanti → Molecule): NOT supported via a public subscription API.**
  The documented "Working with Webhooks" feature (minimum version **2023.4**, administrator
  role) is **inbound only**: third-party tools send JSON/XML messages to an ITSM endpoint;
  the ITSM REST API validates the webhook/URL, format-type header vs body, and a per-system
  webhook size limit, then parses the payload via JSON/XML Modifiers in Actions. Authentication
  for this release is API-key only. Molecule therefore cannot subscribe to Ivanti push events
  through any documented API.
- **Polling is the only verified change-detection path:** OData queries with `$filter` on
  status/owner/updated fields, `$orderby`, `$top`/`$skip`. Whether a reliable
  `LastModified`-style timestamp field exists on every object is tenant-dependent (field
  names come from `$metadata`) — tenant-test. No `$delta`/change-feed, no `updated_since`
  parameter, no ETag/conditional-GET documentation was found.
- **Outbound notification alternatives (not API-subscribable):** business rules / workflow
  actions and the Ivanti Neurons iPaaS. Both are admin-configured inside the tenant, not
  something the adapter can set up over the REST API.

## 10. Pagination and rate limits

- **Pagination (verified mechanism):** OData `$top` / `$skip` (examples: `?$top=10`,
  `?$skip={n}&$top=100` in the Connector Guide). `$filter`, `$orderby`, `$search` verified.
- **Page-size cap (conflicting secondary sources — unresolved):** one secondary guide states
  500 rows max per page (50 for some database queries); another states ITSM OData queries are
  capped at 100 records per request. **The official pages read state no numeric cap.**
  Do not hard-code either number; the adapter must honour the server's actual page size and
  treat a short page as end-of-data, and the tenant test must determine the cap.
- **Rate limit (official help + forums, verified as Ivanti-published):** **100,000 API calls
  per 24-hour rolling window** (window starts at the first request, not midnight). Exceeding
  it slows responses / drops transactions ("Api Rate Limits Exceeded For This Interval").
  Applies to Cloud; on-premise throttling is configurable (web.config outbound parameters)
  and capacity-dependent.
- **Per-minute limit:** none documented for the ITSM REST API (the 150 req/min figure in some
  secondary guides is for Neurons Patch Management, not ITSM — do not reuse it).

## 11. Attachments / comments / worklogs

- **Attachments (verified):** upload via `POST /api/rest/Attachment`; list via the
  `attachments` business object filtered by `ParentLink_RecID`; delete via
  `POST /api/rest/Attachment?ID={id}`. The Attachment page notes web-script updates are
  limited to the `ATTACHDESC` field; other fields need the listed APIs (cloud) or an
  appserver config change (on-premise). **Size limits: not found — Unknown.**
- **Comments / work notes:** journal entries are business objects — `journals` for the Journal
  object, `journal__emails` / `journal__notes` for extensions — linked to a parent via
  `ParentLink_RecID` and via the relationship call
  `PATCH …/incidents('{id}')/IncidentContainsJournal('{journalId}')/$Ref` (verified in the
  Connector Guide). Public vs private note distinction is a journal field/category concern,
  not a separate endpoint — tenant-test.
- **Worklogs / time entries:** no time-entry endpoint appears in the REST API index or pages
  read. **Unknown** — likely a business object if the tenant uses it; discover via `$metadata`.

## 12. Error taxonomy and retry rules

- **Verified error signals:** `401`-class "Invalid Session Key or Authentication Token"
  (wrong/misplaced key, or On Behalf Of / In Role not configured — hub article); `429`
  (Rate Limited) and `503` (Service Unavailable) named on the Ivanti Neurons APIs hub page
  ("APIs can return statuses such as 429 or 503 as server-side per tenant cloud capacity can
  change over time"); throttling message "Api Rate Limits Exceeded For This Interval"
  (forums, Ivanti-published).
- **Not verified:** the OData error-body shape, a full status-code table, whether `429`
  carries `Retry-After`, and validation-error format for `ValidateBusinessObject` failures.
  The hub page's explicit advice — "Customers using Ivanti REST APIs must design all
  integration code to handle HTTP return codes" — is the only official retry guidance found.
- **Recommended (adapter design, not vendor fact):** treat 429/503 as retryable with
  exponential back-off and jitter; treat 401 as non-retryable (re-authentication is a
  configuration fix, not a retry); never retry a create without an idempotency check, because
  no idempotency key is documented — check for the record by a tenant-defined unique field
  before re-POSTing.

## 13. Required permissions

- The API key's **On Behalf Of user** and **In Role** role define everything the adapter can
  do; the key itself carries no scopes. Minimum viable setup is a dedicated integration user
  whose role grants create/read/update on exactly the business objects the adapter touches
  (Incident, Journal/Notes, and any others), plus API-key administration to create the key.
  The Connector Guide states the ITSM user needs "create, read, and write permissions to the
  specific project" for ticket creation — the same principle applies per business object.
- **Tenant-test requirement:** enumerate the role's permissions per object in the tenant; the
  adapter must surface a clear "Permission denied" state when a call fails for authorisation
  rather than retrying.

## 14. Privacy and data residency

- **Unknown from sources read.** No data-residency, region, GDPR or retention statement was
  found in the API pages reviewed. The tenant URL is region-specific by construction
  (tenant host), but which regions exist and where data resides must be confirmed from the
  tenant's contract / Ivanti trust documentation, not from the API docs. Do not assert a
  residency claim.
- **PII note:** business objects routinely contain requester/employee PII (Employee object,
  owner, requester). The adapter must treat all record payloads as PII-bearing and apply
  Molecule's normal minimisation (sync only mapped fields, keep unknown fields only if the
  tenant mapping requires them).

## 15. Edition caveats

- **Cloud vs on-premise:** attachment field updates beyond `ATTACHDESC` need an appserver
  config change on-premise (verified); webhooks require ≥ 2023.4 (verified); throttling on
  cloud is the fixed 100k/day rule, on-premise it is administrator-configurable.
- **Version differences:** REST API V2 (nested filters) is the newer surface; older tenants
  may only have v1. Extended-object naming (double underscore) applies across the versions
  listed in hub article 000051273 (Cloud 2023.1–2026.2, Premise equivalents).
- **Licensing:** API access requires the ITSM licence and an API key group; no per-endpoint
  edition gating was found in the pages read.

## 16. Capability states (spec §6.2)

| Capability | State | Basis |
|---|---|---|
| Incident | Supported and verified | CRUD + search + quick actions, official docs |
| Change | Supported and verified | Business-object CRUD (Connector Guide creates changes) |
| Problem | Supported and verified | Business-object CRUD; quick-action example names problem |
| Request (service request) | Supported but not tested | Business-object API + legacy Integration Web Service; exact object name / offering flow unverified |
| Tasks | Supported but not tested | `task__assignments` extended object verified by name; task lifecycle not verified |
| CMDB / CI | Supported but not tested | `CI#CIs` business object per secondary docs; not in official pages read |
| Catalog | Unknown | No catalog endpoint in REST API index; may be business objects |
| Knowledge | Unknown | No knowledge endpoint found in pages read |
| SLA | Unknown | No SLA endpoint found; SLA fields may exist on records |
| User / group lookup | Supported but not tested | `employees` object verified by name; groups not verified |
| Comments / work notes | Supported and verified | Journal business objects + `$Ref` link, Connector Guide |
| Attachments | Supported and verified | Upload/list/delete endpoints verified |
| Relationships | Supported and verified | Relationship APIs + `$Ref`, verified |
| Workflow transitions | Supported but not tested | Via quick actions / status PATCH; per-tenant action names |
| Approvals | Unknown | No approvals endpoint found |
| Custom schema discovery | Supported and verified | `$metadata` + FormMetaData endpoints, verified |
| Webhooks (outbound to Molecule) | Unsupported | Documented webhooks are inbound-only |
| Incremental polling | Supported but not tested | `$filter`/`$orderby` polling; no delta feed; timestamp field tenant-dependent |

## 17. Unsupported features (do not build)

- Outbound webhook/event subscription over the public API (inbound-only feature).
- OAuth 2.0 / scoped tokens for the ITSM REST API (no such mechanism documented).
- A generic workflow-transition or approvals API (use quick actions / status fields instead).
- Any fixed incident/change schema — fields are tenant-defined; hard-coding field names
  (beyond `RecID`) will break on renamed/customised tenants.

## 18. Test fixtures (from documentation examples — no live data)

- Tenant placeholder: `https://xyz.api-example.com`
- Example RecID: `02818A8426C9402E8DFE7C8D3132F783`
- Example queries: `/api/odata/businessobject/incidents?$top=10`;
  `?$filter=Status eq 'Active'`; `?$filter=owner eq 'JClerk'`; `?$search=Printer`
- Example V2 path: `https://xyz.api-example.com/api/odatav2/businessobject/Employees`
- Auth header: `Authorization: rest_api_key=<Reference ID>`

## 19. Confidence and tenant-test requirements

- **Confidence: HIGH** for the core surface (CRUD, search, relationships, metadata,
  quick actions, attachments, API-key auth, 100k/day limit, inbound-only webhooks).
- **Must be resolved by a tenant test before adapter build claims completeness:**
  1. Exact plural business-object names for service request, problem, task, CI, group,
     knowledge, SLA and approval objects in the target tenant (via `$metadata` crawl).
  2. Page-size cap actually enforced (100 vs 500 conflict) and `$top` behaviour.
  3. Whether `PATCH Status` alone transitions records or a quick action is required, per object.
  4. Approval model: find the backing object/quick action or confirm it is API-inaccessible.
  5. Attachment size limits; time-entry/worklog object existence; SLA/knowledge/catalog objects.
  6. The `/api/rest/authentication` login/logout contract, if the adapter ever needs it
     (prefer API key; do not use session auth unless the tenant requires it).
  7. Error-body shape and presence/absence of `Retry-After` on 429.
- **Assumptions recorded:** tenant field names differ per tenant (verified in principle);
  API keys do not expire (secondary — confirm); `PATCH` of unknown fields is unproven.

## 20. Implications for adapter design (research only — no implementation)

- Drive everything from `$metadata` + `GetFormDefinition` at connect time; cache the
  tenant's object/field/action catalogue in SQLite and re-discover on schema errors.
- Model every Ivanti record as a generic business object keyed by `RecID`, with the
  plural object name as the type discriminator; never assume a fixed schema.
- Use quick actions (discovered by name) for lifecycle transitions; fall back to status PATCH
  only where the tenant test proves it works.
- Poll with `$filter` + `$orderby` + `$top`/`$skip`; persist a per-object high-water mark on a
  tenant-confirmed timestamp field; budget against the 100k/day tenant-wide quota and
  surface quota exhaustion as "Temporarily unavailable", not as a data error.
- Webhooks: do not offer Ivanti push in the adapter; record the capability as Unsupported
  with the reason (inbound-only) in the UI.
- Preserve unknown fields verbatim in the local record (the OData payload is the source of
  truth); never fake success for approvals, SLA or knowledge operations the API does not expose.

## 21. Distinguish: verified / assumed / recommended / unresolved

- **Verified:** §4 auth header and key model; §5 endpoint inventory; §6 metadata mapping;
  §9 inbound-only webhooks; §10 100k/day limit and OData pagination params; §11 attachments
  and journals; §12 401/429/503 signals.
- **Assumed:** API keys are static/non-expiring (secondary); custom objects follow the same
  naming convention; PATCH can transition status (tenant-dependent).
- **Recommended:** metadata-driven design, quick-action transitions, quota budgeting (§20).
- **Unresolved:** approvals, SLA, knowledge, catalog, worklogs, page-size cap, error-body
  shape, login/logout contract, data residency — all listed in §19 as tenant tests.
