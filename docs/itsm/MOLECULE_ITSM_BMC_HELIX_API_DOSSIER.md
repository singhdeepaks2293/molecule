# Molecule ITSM — BMC Helix API Dossier

| Field | Value |
|---|---|
| Platform | BMC Helix ITSM (formerly BMC Remedy ITSM / AR System) + BMC Helix CMDB |
| Track | B1 — external ITSM API research, platform 2 of 4 |
| Review date | 2026-12-01 |
| Researcher | Track B1 subagent (read-only web research) |
| Status | **Research complete for the platform (AR System) REST API core; PARTIALLY INCOMPLETE** for the Simplified REST API endpoint catalogue, CMDB REST detail, webhooks, and rate limits — see §19. No tenant test performed; nothing was verified against a live Helix tenant. |
| API versions reviewed | Helix ITSM **26.2** docs (platform REST API endpoints page, docs.helixops.ai); Simplified REST API **v2** (`/api/com.bmc.dsm.itsm.itsm-rest-api/v2/`); AR System REST API **v1** (`/api/arsys/v1/`); Helix CMDB **23.3** REST API overview (docs.bmc.com). |

> **Reading rule.** Claims carry a source URL, access date (2026-12-01) and confidence. **Verified** = read on an official BMC/Helix page during this review. **Corroborated** = official-adjacent (BMC Community, BMC docs for a different release) and consistent. **Unverified / INCOMPLETE** = not found on an official page in this review. No endpoint is invented: "verified" endpoints were read verbatim from the sources below.
>
> **The single most important fact about Helix:** there are **three different REST APIs** that are easily confused. They are kept strictly separate in this dossier (§3). Most third-party integrations use the **platform (AR System) REST API**; the **Simplified REST API** is a smaller, friendlier facade over the same data; the **CMDB REST API** is a separate surface again.

## 1. Vendor / product / deployment

- **Vendor:** BMC Software. **Products:** BMC Helix ITSM (incident, problem, change, service request, work order, task, asset, service catalog/SRM, knowledge) built on **BMC Helix Innovation Suite / AR System**; **BMC Helix CMDB** (Atrium CMDB lineage) for CIs and relationships.
- **Deployment models (verified in substance):**
  - **BMC Helix SaaS (multi-tenant cloud):** REST host `https://<tenant>-restapi.onbmc.com` (corroborated by BMC Community + Coreflux docs; the `-restapi.onbmc.com` pattern appears in official BMC pages for the SaaS host). Innovation Suite server URL is the base for the Simplified REST API.
  - **On-premises:** customer AR System server at `http(s)://<server>:<port>` (port 8008 appears in official examples; actual port is deployment-specific). Plain HTTP answers **403** except for `/api/about` and `/api/version` (corroborated).
- **Releases:** Versioned by year/release (21.3, 22.x, 23.x, 26.2 …). Docs are published per release on docs.bmc.com / docs.helixops.ai; the platform-REST page reviewed here is the **26.2** tree, the simplified-REST auth page is also 26.2, and the CMDB overview reviewed is **23.3** (docs.bmc.com). Behaviour differs by release; record the tenant's release at connect time.
- **Licensing:** AR System users need a **fixed or floating licence**; functional access is by ITSM **permissions** (Incident, Change, Problem, Asset …) plus a **People record** (`CTM:People`) with support company/group for creating records (corroborated). Unlicensed or permission-less users get auth success but operation failures — the adapter must distinguish these.

## 2. Official source links (all accessed 2026-12-01)

| # | Source | URL |
|---|---|---|
| B1 | Endpoints in the platform REST API (Helix ITSM 26.2) | https://docs.helixops.ai/bin/Service-Management/IT-Service-Management/BMC-Helix-ITSM/itsm262/Developing/Integrating-third-party-applications-with-BMC-Helix-ITSM-by-using-the-platform-REST-API/Endpoints-in-the-platform-REST-API/ |
| B2 | Access and authentication for the simplified REST API (26.2) | https://docs.helixops.ai/bin/Service-Management/IT-Service-Management/BMC-Helix-ITSM/itsm262/Developing/Integrating-third-party-applications-with-BMC-Helix-ITSM-by-using-the-simplified-REST-API/Access-and-authentication-for-the-simplified-REST-API/ |
| B3 | Overview of the platform REST API (Helix ITSM 22.1, docs.helixops.ai) | https://docs.helixops.ai/bin/Service-Management/IT-Service-Management/BMC-Helix-ITSM/itsm221/Developing/Integrating-third-party-applications-with-BMC-Helix-ITSM-by-using-the-platform-REST-API/Overview-of-the-platform-REST-API/ (via search result; body quoted in §4–§5) |
| B4 | BMC Helix CMDB API architecture (23.3) | https://docs.helixops.ai/bin/Service-Management/IT-Service-Management/BMC-Helix-CMDB/ac233/Developing/BMC-Helix-CMDB-API-architecture/ (task-supplied; body **not** fetched — see §19) |
| B5 | Overview of the REST API — BMC Helix CMDB (23.3, docs.bmc.com) | https://docs.bmc.com/docs/ac233/overview-of-the-rest-api-1236622323.html (via search result) |
| B6 | Example: simplified REST API — retrieve/update work notes (23.3, docs.bmc.com) | https://docs.bmc.com/xwiki/bin/view/Service-Management/IT-Service-Management/BMC-Helix-ITSM/itsm233/Developing/Integrating-third-party-applications-with-BMC-Helix-ITSM-by-using-the-simplified-REST-API/Learning-about-the-simplified-REST-API/Example-of-using-the-simplified-REST-API-to-retrieve-and-update-work-notes/ (via search result) |
| B7 | Endpoints in the simplified REST API (26.2) — linked from B2 | URL not captured verbatim in this review (see §19) |
| B8 | Roles and permissions / REST API authorization (26.2) — linked from B2 | URLs not captured verbatim in this review (see §19) |

Secondary (corroboration only): BMC Community "BMC Helix / Remedy REST API and Record Management"; Coreflux BMC Helix ITSM connector docs; Stitchflow Remedy user-management guide; ClonePartner Helix export guide; Automize Remedy integration help.

## 3. The three REST APIs — do not conflate them

| API | Base path | Auth | What it is | When to use it |
|---|---|---|---|---|
| **Platform REST API (AR System REST API)** | `/api/arsys/v1/` (+ `/api/jwt/*` for login) | AR-JWT (`Authorization: AR-JWT <token>`) from `POST /api/jwt/login` | Generic form/entry API over the AR System: every ITSM object is an *entry on a form*. Full power, full complexity. | **Primary adapter surface.** All CRUD, queries, attachments, associations, field metadata. |
| **Simplified REST API** | `/api/com.bmc.dsm.itsm.itsm-rest-api/v2/` (+ Innovation Suite auth `/api/rx/authentication/loginrequest`) | OAuth 2.0 via BMC Helix Single Sign-On (RSSO); opaque/JWT token, cookie-based session | Opinionated facade with ticket-shaped resources (`/incident`, `/change`, `/problem`, `/worknote/…`); hides form names. | Friendlier for simple ticket + work-note flows; **smaller surface** — not every platform operation exists here. |
| **BMC Helix CMDB REST API** | CMDB-specific base (see §5.5) | AR-JWT / Innovation Suite auth (per CMDB docs) | CI/relationship/class/attribute CRUD, Find Objects, Graph Walk, Query by Path, change-feed ("retrieve the changed CIs"). | CMDB/CI sync; separate from ITSM ticket APIs. |

- **Also seen in the wild (not a fourth official API for ITSM):** `/api/jsonapi/v1.0` (Automize) and the Telco TMF621 trouble-ticket API (`/api/com.bmc.dsm.netops-extensions/v1/troubleTicket`, docs.bmc.com) — the latter is a **Telco Extensions** product surface, not core ITSM. Both are **out of scope / unverified** for this dossier.
- **Version note:** The platform REST API is versioned in the path as `v1` (`/api/arsys/v1/`). No v2 of the AR REST API was found in this review. The Simplified REST API is at `v2` in its path. Do not mix the two version numbers.

## 4. Authentication and scopes

### 4.1 Platform (AR System) REST API — VERIFIED (B3 + B1)

- **Login:** `POST /api/jwt/login`, `Content-Type: application/x-www-form-urlencoded`, body `username=<user>&password=<password>&authString=<optional>`. Response body is the **raw JWT as plain text, not JSON**. **Verified (B3).**
- **Use:** `Authorization: AR-JWT <token>` on every subsequent call. **Verified (B3).**
- **Lifetime:** a single JWT is **valid for one hour** by default; configurable server-side (reported range 1 minute–12 hours in secondary sources — **unverified**). The same token works across multiple AR System servers in the same server group. **Verified (B3, one-hour default).**
- **Logout:** `POST /api/jwt/logout` (corroborated; releases the server-side session — recommended, not optional for hygiene).
- **No password / blank password:** if a blank password is supplied, Helix does not cross-reference the password (B3). The adapter must never send a blank password.
- **Multi-tenancy header:** for multi-tenant SaaS, include `x-ar-provider` to specify tenant context (secondary source — **unverified** on an official page in this review).
- **HTTPS:** plain HTTP is refused (403) except `/api/about` and `/api/version` (corroborated).
- **Scopes:** there are **no OAuth scopes** on this API. Authorisation is by AR System **user + licence + form/field permissions** (see §13). A token proves identity; what it can do is decided per form/field on the server.

### 4.2 Simplified REST API — VERIFIED in outline (B2)

- **Scheme:** OAuth 2.0 via **BMC Helix Single Sign-On (RSSO)**; tokens are provided by Helix Innovation Suite; a token is an **opaque string** associated with one ITSM user (local or LDAP). **Verified (B2).**
- **Login example (verified, B2):** `POST <Innovation Suite server URL>/api/rx/authentication/loginrequest`, headers `Accept: application/json`, `X-Requested-By: XMLHttpRequest`, `Content-Type: application/json;charset=UTF-8`, body `{"userName": "user", "password": "userpassword", "locale": "en-us"}` (locale optional). Response: a cookie + an encoded JWT in the response body. **A new token is generated for each user request; validity depends on idle timeout and absolute timeout (configurable).** **Verified (B2).**
- **Token handling warning (verified, B2):** "Protect the API token as securely as a password. If the token is leaked, then delete the user to prevent unauthorized access."
- **Permissions:** during authentication a permission check decides whether the user may perform the requested action; the user must hold the required Helix ITSM permission. **Verified (B2).**
- **What was NOT verified:** the exact header/cookie the Simplified API expects on subsequent calls (cookie vs `Authorization` bearer), token refresh mechanics, and the RSSO authorization-code flow for third-party apps. **INCOMPLETE — tenant test required before building on the Simplified API.**

### 4.3 CMDB REST API auth

Per CMDB docs (B5, search excerpt): REST interface supported since 9.1.04.002. Auth detail not fetched. **INCOMPLETE.**

## 5. Endpoint inventory — verified endpoints only

Base (platform API): `https://<tenant>-restapi.onbmc.com` (SaaS) or `http(s)://<server>:<port>` (on-prem). All `/api/arsys/v1/…` paths below are **verified** from B1/B3; Simplified paths are verified from B6 or B2 as noted.

### 5.1 Platform REST API — generic entry operations (VERIFIED, B3)

| Method | Path | Purpose |
|---|---|---|
| POST | `/api/jwt/login` | Obtain AR-JWT (form-encoded) |
| POST | `/api/jwt/logout` | Invalidate token (corroborated) |
| GET | `/api/about`, `/api/version` | Server info without credentials |
| GET | `/api/arsys/v1/entry/{formName}` | List/search entries on a form (`q`, `fields`, `limit`, `offset`, `sort`) |
| GET | `/api/arsys/v1/entry/{formName}/{entryId}` | Get one entry (entryId = Request ID, the numeric padded key) |
| POST | `/api/arsys/v1/entry/{formName}` | Create an entry |
| PUT | `/api/arsys/v1/entry/{formName}/{entryId}` | Modify an entry |
| DELETE | `/api/arsys/v1/entry/{formName}/{entryId}` | Delete an entry |
| POST | `/api/arsys/v1/mergeEntry/{formName}` | Merge/create-or-update with qualification + mergeOptions (used for work logs, B1) |
| GET | `/api/arsys/v1/entry/{formName}/{entryId}/attach/{fieldName}` | Download an attachment from an attachment field |
| GET | `/api/arsys/v1/entry/{formName}/{entryId}/assoc/{associationName}` | List associated entries |
| GET | `/api/arsys/v1/fields/{formName}/{fieldId}` | Fetch field metadata |
| GET | `/api/arsys/v1/menu/{menuName}?menu_criteria=…`, `/api/arsys/v1/menu/expand` | Fetch menu (picklist) metadata |

Common query parameters (verified, B3/secondary): `q` (qualification, e.g. `q='Status'="Assigned"` — note: lowercase `q` filters; uppercase `Q` is reported to return all rows — **corroborated, treat as a hazard**), `fields=values(Field A,Field B)`, `limit`, `offset`, `sort` (e.g. `sort=Create Date.asc`).

### 5.2 Platform REST API — ITSM interface forms (VERIFIED, B1)

Interface forms are the supported integration surface; data forms are the underlying storage. Use interface forms for writes.

| Interface form | Purpose | Verified operation in B1 |
|---|---|---|
| `HPD:IncidentInterface_Create` | Create an incident | `POST /api/arsys/v1/entry/HPD:IncidentInterface_Create?fields=values(Incident Number)` |
| `HPD:IncidentInterface` | Search/read/update an incident | `PUT /api/arsys/v1/entry/HPD:IncidentInterface/{requestId}` (resolve example) |
| `HPD:Help Desk` | Incident data form (read) | `GET /api/arsys/v1/entry/HPD:Help Desk` |
| `HPD:WorkLog` | Incident work info | `POST /api/arsys/v1/mergeEntry/HPD:WorkLog` |
| `PBM:ProblemInterface_Create` | Create problem / known error / solution (via `z1D_Action`: `PROBLEM` / `KNOWNERROR` / `SOLUTION`) | POST (verified) |
| `PBM:Problem Investigation` | Search/read/update a problem | (form listed; operation detail corroborated) |
| `PBM:Investigation WorkLog` | Problem work info | (form listed in BMC Community; **corroborated**) |
| `CHG:ChangeInterface_Create` | Create a change request (`z1D_Action: CREATE`) | POST (verified) |
| `CHG:ChangeInterface` | Search/read/update a change | (form listed; operation detail corroborated) |
| `CHG:Infrastructure Change` | Change data form (read) | (form listed; corroborated) |
| `CHG:WorkLog` | Change work info | (form listed in B1 table) |
| `CHG:Associations` | Associate a CI to a change | (form listed in B1 table; operation detail **not** verified) |
| `SRM:RequestInterface_Create` | Create a service request | POST (verified; `Source Keyword` values IM/WO/CM/blank) |
| `SRM:Request` | Service-request data form | (corroborated) |
| `WOI:WorkOrderInterface_Create` / `WOI:WorkOrderInterface` / `WOI:WorkOrder` / `WOI:WorkInfo` | Work orders | BMC Community list — **corroborated** |
| `TMS:TaskInterface` / `TMS:Task` | Tasks + work info | B1 table lists `TMS:TaskInterface` for task updates; task-create example uses `POST …/entry/TMS:Task` (verified in B1) |
| `CTM:People` | People (user identity) | Corroborated (create/update people via this form) |
| `User` | AR System user records (auth/licence state) | Corroborated |
| `BMC.CORE:BMC_BaseElement` | CMDB CIs via AR API | Corroborated (export guide) |
| `AST:Asset` | Assets | Corroborated |

**Worked examples verified in B1:** incident create (fields `First_Name`, `Last_Name`, `Description`, `Impact`, `Urgency`, `Status`, `Reported Source`, `Service_Type`); change create (`First Name`, `Last Name`, `Description`, `Impact`, `Urgency`, `Risk Level`, `Status: Draft`, `Company`, `Change Type`, `Change Timing`, `z1D_Action: CREATE`); problem create incl. known-error variant; service-request create (`TitleInstanceID`, `OfferingTitle`, `Short Description`, `Status: Submitted`); task create linked to an incident (`RootRequestName`/`RootRequestID`/`RootRequestInstanceID`, `RootRequestFormName: HPD:Help Desk`); incident work-log create via `mergeEntry` with `mergeOptions` + `qualification` on `Incident Number`; incident resolve via PUT (`Status: Resolved`, `Status_Reason`, `Resolution`).

### 5.3 Simplified REST API — VERIFIED in part (B2, B6)

| Method | Path | Purpose | Evidence |
|---|---|---|---|
| POST | `/api/rx/authentication/loginrequest` | Login (Innovation Suite) | B2 — verified |
| GET | `/api/com.bmc.dsm.itsm.itsm-rest-api/v2/worknote/{incident\|problem\|change}/{ID}?startIndex=&pageSize=` | Retrieve work notes for a ticket | B6 — verified |
| POST | `/api/com.bmc.dsm.itsm.itsm-rest-api/v2/worknote/{incident\|problem\|change}/{ID}` | Add a work note to a ticket | B6 — verified |
| (other) | `/api/com.bmc.dsm.itsm.itsm-rest-api/v2/…` | Incident/change/problem search, create, update; attachments; associations | **NOT verified** — the "Endpoints in the simplified REST API" page (B7) was not fetched. **INCOMPLETE.** Do not list further simplified endpoints as verified. |

Required headers for simplified work-note calls (verified, B6): `X-Requested-By: XMLHttpRequest`, `Content-Type: application/json`.

### 5.4 Knowledge / service catalog (platform API)

- **Knowledge:** no knowledge-specific interface form or simplified endpoint was verified in this review. Knowledge articles in Helix ITSM live in the Knowledge Management application (RKM forms); access via generic entry operations is **corroborated, not verified**. State: **Unknown**.
- **Service catalog / SRM:** `SRM:RequestInterface_Create` verified (§5.2). Catalogue *browsing* (offerings, `TitleInstanceID` discovery) was not verified — the `TitleInstanceID` in the B1 example is an opaque instance ID the caller must obtain out-of-band. **Supported but not tested** for request creation; **Unknown** for catalogue discovery.

### 5.5 CMDB REST API — EXISTENCE VERIFIED, DETAIL INCOMPLETE (B5)

Verified capabilities (B5 search excerpt, docs.bmc.com, CMDB 23.3):
- Create/search/update/retrieve CIs; create/retrieve/update/delete **class**, **attribute**, **instance** (metadata).
- Query via **Find Objects** (simple qualification), **Graph Walk** (service-model traversal, e.g. all computer systems related to a financial service), **Query by Path** (complex qualification, e.g. computer systems in Austin hosted with Red Hat Linux).
- Create and run **AI jobs**; **subscribe for notification**; **retrieve the changed CIs** for a given transaction ID (an incremental-sync primitive — see §9).
- Full endpoint paths were **not** fetched (B4 body not fetched). **INCOMPLETE — do not quote CMDB endpoint paths from this dossier.**
- **CDM mapping (verified, docs.helixops.ai):** root host → `BMC_ComputerSystem` (attributes incl. `Name`, `HostName`, `ShortDescription`, `Description`, `CapabilityList`, `Domain`, `ComponentAliases`); OS → `BMC_OperatingSystem`; processors → `BMC_Processor`; NICs → `BMC_NetworkPort` / `BMC_IPEndpoint` / `BMC_LANEndpoint`. Relationships: `BMC_Dependency` (e.g. `STORAGEUSE`, `BACKENDSTORAGEUSE`, `NETWORKLINK`), `BMC_HostedSystemComponents` (`SYSTEMHARDWARE`, `SYSTEMOS`), `BMC_Component` (`HARDWARECONTAINMENT`, `HARDWAREUSE`). These are **model facts**, not API paths.

## 6. Object and field schemas

- **Everything is an entry on a form.** There is no fixed ticket JSON schema: fields are **named, tenant-customisable labels** (e.g. `First_Name`, `Last_Name`, `Description`, `Impact`, `Urgency`, `Status`, `Status_Reason`, `Service_Type`, `Reported Source`, `Company`, `Assigned Group`). **Verified (B1 examples).**
- **Identity:** entries are addressed by **Request ID** (numeric, padded — the URL key) and carry a human number (`Incident Number` like `INC000000000701`, `Problem Investigation ID`, `Infrastructure Change ID`). Display numbers are returned via `fields=values(Incident Number)`. **Verified (B1).**
- **Field values are display strings, not codes:** `Impact: "1-Extensive/Widespread"`, `Urgency: "1-Critical"`, `Status: "Assigned"` / `"Resolved"`, `Service_Type: "User Service Restoration"`. Choice/menu values are **tenant-configurable** — never hard-code them. Menus are discoverable via `/api/arsys/v1/menu/…` (§5.1). **Verified in the examples; the "never hard-code" rule is a recommendation.**
- **Envelope:** create returns `201 + Location` with `values` carrying requested fields; list returns entries with a `values` map. Exact envelope keys for list responses were not fully verified (INCOMPLETE — record from tenant test).
- **Dates:** example `Target Resolution Date: "2021-03-24T18:30:00.000+0000"` — ISO-8601 with millis and offset. **Verified (B1).**
- **Control fields:** `z1D_Action` drives the operation on interface forms (`CREATE`, `PROBLEM`, `KNOWNERROR`, `SOLUTION`). Omitting or mis-setting it is a known failure mode. **Verified (B1).**
- **No fixed schema contract:** tenants customise forms/fields heavily. Field discovery is via `/api/arsys/v1/fields/{formName}/{fieldId}` and by reading entries (see §7).

## 7. Custom-field discovery

- **Verified mechanism:** `GET /api/arsys/v1/fields/{formName}/{fieldId}` fetches field metadata (B3). Generic entry reads return whatever fields exist on the form, including custom fields, when requested via `fields=values(…)`.
- **Recommended discovery procedure (not a verified single official procedure):** (1) list forms' fields via the fields endpoint; (2) read one entry with no `fields` filter and record all returned keys; (3) read menu metadata for choice fields. All three are verified primitives; their composition as a procedure is a recommendation.
- **Caveat (corroborated):** field *labels* in `values` are display names; the same logical field can be renamed per tenant. The adapter must map by discovered label and preserve unknown fields verbatim.

## 8. Workflow and approval model

- **Workflow is server-side (AR System workflow / ITSM process).** State changes are field writes (`Status`, `Status_Reason`, `Resolution`) on the interface form; the server validates and advances or rejects. There is **no verified "list available transitions" endpoint** in either REST API. **Confidence: high** (no such operation appears in B1/B3/B6; the platform API is form-centric).
- **Change workflow:** `CHG:ChangeInterface_Create` with `Status: Draft`, `Change Type`, `Change Timing`, `Risk Level`; status progression (`Draft` → review → approval → implementation → closed) is server-side. Approval of changes is governed by the tenant's approval process; **no approval-answer endpoint was verified** in this review. Approvals in Helix ITSM are typically `AP:…` approval records / ITSM approval engine — **not verified; Unknown**.
- **Task workflow:** `TMS:Task` with `TaskType` (`Manual` in the verified example), `Status: Pending`, linked to a root request via `RootRequestName`/`RootRequestID`/`RootRequestInstanceID`/`RootRequestFormName`. **Verified (B1).**
- **SLA:** no SLA endpoint was verified in either REST API in this review. SLA data in Helix ITSM is computed by the SLA engine against `SLM:…` forms (corroborated, not verified). State: **Unknown** — do not claim SLA support.
- **Adapter consequence:** as with ServiceNow, the adapter writes state fields and surfaces server rejections honestly; it cannot enumerate legal transitions from the API.

## 9. Webhooks and polling

- **Outbound webhooks (push):** No API-registerable outbound webhook for ITSM record changes was found in the reviewed official pages. The CMDB REST API supports **"subscribe for notification"** (B5) — a subscription primitive for CMDB changes, whose mechanics (callback registration, payload, renewal) were **not** fetched (INCOMPLETE). Whether an equivalent exists for ITSM tickets is **Unknown**. Do not claim webhook support for incidents/changes/problems.
- **Polling (the working pattern):** `GET /api/arsys/v1/entry/{form}?q='Modified Date'>"<ts>"&sort=…&limit=&offset=` — the `q` qualification supports date comparisons; the canonical "last modified" field name is tenant/form-specific (commonly `Last Modified Date` / `Modified Date` — **not verified as a field name in this review**; confirm per form from field metadata). Overlap the window and dedupe on Request ID + modified timestamp.
- **CMDB incremental sync (verified capability, detail incomplete):** "Retrieve the changed CIs for a given transaction ID" (B5) — a transaction-ID-based change feed exists for CMDB. Endpoint path and transaction-ID acquisition were not fetched (INCOMPLETE).
- **Deletes:** no tombstone/delete-feed mechanism was verified for ITSM forms. A record that disappears from list results may have been deleted or may have become invisible to the caller (permissions). Treat as **Unknown**; do not infer deletion from absence without a tenant-confirmed mechanism.

## 10. Pagination and rate limits

- **Pagination (verified primitives, B3/secondary):** `limit` + `offset` on entry lists; `startIndex` + `pageSize` on simplified work-note reads (B6). Default/max `limit` values were **not** verified on an official page (secondary sources use 200 in examples; do not treat 200 as a documented maximum). Sort via `sort=<Field>.asc|.desc`.
- **Rate limits:** **No published global REST rate limit was found.** Secondary sources report throttling is driven by mid-tier thread pools (default 8 concurrent REST workers per process) rather than a numeric quota, and that the AR REST API has no global rate limit. **Unverified on an official page — INCOMPLETE.** The adapter must still implement concurrency caps (small, e.g. ≤4 in flight), honour 429/503 if returned, and back off exponentially; it must not assume a quota it can budget against.
- **Token expiry as a pseudo-limit:** the 1-hour JWT (platform API) and the idle/absolute timeouts (simplified API) bound session length, not call rate. Re-login before expiry; never cache a token past its lifetime.

## 11. Attachments / comments / worklogs

- **Attachments (verified primitive):** `GET /api/arsys/v1/entry/{formName}/{entryId}/attach/{fieldName}` returns raw binary for an attachment field (B3; corroborated by the export guide: "no batch download endpoint — one request per attachment"). Attachment *metadata* arrives with the entry; file content needs the second call. Upload path (POST/PUT with attachment bytes) was **not** verified on an official page in this review (INCOMPLETE — secondary sources describe multipart/attachment-field writes; tenant test required).
- **Comments / work notes:** **Work notes are a first-class concept** — `HPD:WorkLog`, `CHG:WorkLog`, `PBM:Investigation WorkLog` forms (platform API) and the simplified `/worknote/{type}/{ID}` GET/POST (B6, verified). Work-note type values include `General Information` (verified example). "Comments" as a distinct customer-visible vs internal distinction exists in the ITSM UI (Work Info vs. customer communications); the API-level distinction was **not** verified (INCOMPLETE).
- **Worklogs:** the WorkLog forms *are* the worklog surface (§5.2). Creating via `mergeEntry` with `mergeOptions` (`workflowEnabled`, `associationsEnabled`, `mergeType: DUP_NEW_ID`, `multimatchOption`) + `qualification` is verified in the B1 example. Time-spent fields inside a work log were not verified field-by-field (INCOMPLETE).

## 12. Error taxonomy and retry rules

- **What was verified:** almost nothing about error bodies. The official pages reviewed give success examples only. The following is therefore **corroborated/low-confidence** and must be confirmed by tenant test: AR REST errors return HTTP 4xx/5xx with a JSON body describing the AR error (message + error number); auth failures return 401; missing form/entry returns 404; permission failures return 403 (or 401 depending on layer).
- **Known hazards (corroborated):** uppercase `Q` instead of lowercase `q` silently returns all rows (BMC Community); `z1D_Action` wrong/missing causes silent wrong-object creation (e.g. a solution instead of a problem); `mergeEntry` with wrong `qualification` can match multiple entries (`multimatchOption` governs this).
- **Retry rules (recommendation):** re-login on 401 (token expired) once, then fail; never blind-retry POST creates (no verified idempotency key — re-read by human number first); back off on 429/503/5xx with jitter; treat 400 as a payload/qualification error, not retryable. Record the exact error body from the tenant test before finalising the taxonomy.

## 13. Required permissions

- **Verified principle (B2):** "During authentication, a permission check decides if the user is allowed to perform the requested action. The user must have the required permission in BMC Helix ITSM to perform the operation."
- **Permissions (functional, per application):** Incident / Change / Problem / Asset / Service Request permissions, plus a People record with support company and group (corroborated). Exact permission names are defined per tenant in ITSM administration; **no canonical list was verified on an official page in this review** (the "Roles and permissions" page linked from B2 was not fetched — INCOMPLETE).
- **Licence:** AR System fixed or floating licence required for the integration user (corroborated).
- **Adapter rule:** the integration user must be least-privilege per the tenant's permission model; the adapter must surface permission failures as `Permission denied` with the form + operation named, never as a generic error.

## 14. Privacy and data residency

- **Data residency:** SaaS tenants are hosted in a BMC Helix cloud region chosen at purchase; the `-restapi.onbmc.com` host *is* the residency boundary. No region list, DPA, or residency API was verified in this review (INCOMPLETE — refer to the tenant's BMC order/DPA).
- **PII:** tickets contain requester names, contact details, free text. The platform API returns all fields the caller can see. The adapter must treat payloads as PII-bearing, store only what Molecule needs, and never log tokens or passwords (B2 warns tokens must be protected "as securely as a password").
- **Multi-tenancy:** `x-ar-provider` header (unverified, §4.1). Tenant isolation is server-side; the adapter must never assume it can see another tenant's data and must record the tenant host at connect time.
- **Audit:** AR System audit exists server-side; no API exposure was verified (INCOMPLETE).

## 15. Edition caveats

- **SaaS vs on-premises:** same API families, different hosts, ports, TLS, and token behaviour; on-prem releases vary (9.1.04+ for CMDB REST; AR REST is older). The adapter must record deployment type + release at connect time.
- **Simplified vs platform:** the Simplified API is a subset; anything it lacks must fall back to the platform API. Do not present the Simplified API as the full surface.
- **Modules are separately licensed/installed:** SRM (service requests), Knowledge, Asset/CMDB, and Change may be absent on a tenant. Probe per form and report **Not configured**.
- **Release drift:** docs reviewed span 22.1–26.2 (platform) and 23.3 (CMDB/simplified examples). Endpoint behaviour may differ across those releases; the 26.2 pages are the newest reviewed.

## 16. Unsupported features (for Molecule's capability model)

- **No verified API-registerable outbound webhook for ITSM tickets** (§9); CMDB notification subscription exists as a capability but its mechanics are unverified.
- **No verified "list transitions" endpoint** (§8).
- **No verified approval-answer endpoint** (§8).
- **No verified SLA endpoint** (§8).
- **No verified knowledge-article API** (§5.4).
- **No verified attachment-upload endpoint** (§11) — download is verified; upload is not.
- **No verified bulk-create endpoint** (one entry per POST; `mergeEntry` is upsert-per-entry, not bulk).
- **No verified idempotency key.**
- **No verified delete feed for ITSM forms.**

## 17. Test fixtures

Proposed, not executed — no tenant exists for this review.

| # | Fixture | Call | Expect |
|---|---|---|---|
| F1 | Platform login | `POST /api/jwt/login` (form-encoded) | Raw JWT text; record lifetime (expect ~1 h) |
| F2 | Server info (no auth) | `GET /api/about`, `GET /api/version` | 200 without token (HTTP vs HTTPS behaviour noted) |
| F3 | Incident create | `POST /api/arsys/v1/entry/HPD:IncidentInterface_Create?fields=values(Incident Number)` with B1 example body | 201 + Incident Number |
| F4 | Incident read/update | `GET /api/arsys/v1/entry/HPD:IncidentInterface?q='Incident Number'="INC…"`; `PUT …/HPD:IncidentInterface/{id}` resolve | Read returns entry; PUT sets Resolved + Resolution |
| F5 | Work log | `POST /api/arsys/v1/mergeEntry/HPD:WorkLog` (B1 example) | Work log associated to the incident |
| F6 | Change create | `POST …/CHG:ChangeInterface_Create` (B1 example) | Change created, Draft |
| F7 | Problem create (3 variants) | `POST …/PBM:ProblemInterface_Create` with `z1D_Action` PROBLEM / KNOWNERROR / SOLUTION | Three distinct object types |
| F8 | Service request create | `POST …/SRM:RequestInterface_Create` (B1 example) | Request created; record how `TitleInstanceID` is obtained |
| F9 | Task create | `POST …/entry/TMS:Task` linked to F3 incident | Task linked via RootRequest* fields |
| F10 | Field metadata | `GET /api/arsys/v1/fields/HPD:IncidentInterface/{fieldId}`; menu fetch | Field + menu shapes recorded |
| F11 | Attachment download | `GET /api/arsys/v1/entry/HPD:Help Desk/{id}/attach/{field}` | Binary returned; record field name used |
| F12 | Attachment upload attempt | Tenant-documented upload call | Confirm or refute upload support; record exact call |
| F13 | Simplified login + work note | `POST /api/rx/authentication/loginrequest`, then GET/POST `/api/com.bmc.dsm.itsm.itsm-rest-api/v2/worknote/incident/{ID}` | Work notes listed/added; record auth header or cookie used |
| F14 | Pagination + qualification | List with `limit`/`offset`, `q` filters, `sort`; repeat with `Q` | Confirm `q` vs `Q` hazard; record default `limit` |
| F15 | CMDB read | CMDB Find Objects / Graph Walk per B5 (path from tenant docs) | CI returned; record exact endpoint path |
| F16 | CMDB changed-CIs feed | "Retrieve the changed CIs" for a transaction ID | Confirm feed mechanics |
| F17 | Forbidden form | List a form the user lacks permission for | Record exact status/body for Permission-denied |
| F18 | Token expiry | Wait past 1 h (or use a short-lived token) then call | 401; re-login recovers |

## 18. Capability states (spec §6.2)

"Supported and verified" = verified in official documentation during this review, **not** live-tested. No capability below is live-tested.

| Capability | State | Basis |
|---|---|---|
| Incident | Supported and verified (docs) | B1 — create/read/update + work log |
| Change | Supported and verified (docs) | B1 — create/update |
| Problem | Supported and verified (docs) | B1 — create (incl. known error / solution) |
| Request (service request create) | Supported and verified (docs) | B1 — `SRM:RequestInterface_Create` |
| Request (catalogue discovery) | Unknown | §5.4 |
| Tasks | Supported and verified (docs) | B1 — `TMS:Task` create |
| CMDB / CI (via AR API `BMC_BaseElement`) | Supported but not tested | Corroborated only |
| CMDB (dedicated CMDB REST: Find/Graph Walk/Path, changed-CIs) | Supported but not tested | B5 — capability verified, paths not fetched |
| Catalog | Supported but not tested | §5.4 — request create verified; browsing unknown |
| Knowledge | Unknown | §5.4 |
| SLA | Unknown | §8 |
| User / group lookup (`CTM:People`, `User`, `Group`) | Supported but not tested | Corroborated only |
| Comments / work notes | Supported and verified (docs) | B1 (platform) + B6 (simplified) |
| Attachments (download) | Supported and verified (docs) | B3 |
| Attachments (upload) | Unknown | §11 |
| Relationships (CI↔change via `CHG:Associations`; entry `assoc`) | Supported but not tested | B1 form listed; `assoc` endpoint verified generically |
| Workflow transitions (enumerate) | Unsupported | §8 — no such endpoint |
| Workflow transitions (execute by writing Status) | Supported but not tested | §8 |
| Approvals | Unknown | §8 |
| Custom schema discovery | Supported and verified (docs) | §7 — fields endpoint verified |
| Webhooks (ITSM tickets) | Unknown | §9 — none found; absence not proven |
| Webhooks (CMDB notification subscription) | Supported but not tested | B5 — capability listed, mechanics unfetched |
| Incremental polling (`q` on modified date) | Supported but not tested | §9 — primitives verified, field name unconfirmed |
| Incremental polling (CMDB changed-CIs by transaction ID) | Supported but not tested | B5 |
| Delete detection | Unknown | §9 |

## 19. Confidence and tenant-test requirements

- **Overall confidence: MEDIUM-HIGH for the platform REST API incident/change/problem/task/work-log core (B1 is detailed and example-rich); MEDIUM for auth (two schemes, one per API); LOW for the Simplified REST API beyond work notes, for CMDB REST paths, for SLA/approvals/knowledge, and for rate limits.**
- **What could not be verified (INCOMPLETE):**
  1. "Endpoints in the simplified REST API" page (B7) — full simplified catalogue unknown; only work-note endpoints verified.
  2. "Roles and permissions" / "REST API authorization" pages (B8) — exact permission names unknown.
  3. CMDB REST API architecture page (B4) body — no CMDB endpoint path quoted in this dossier.
  4. Simplified API subsequent-call auth (cookie vs header), token refresh, RSSO code flow.
  5. Attachment upload; knowledge API; SLA; approvals; catalogue discovery.
  6. Rate limits / concurrency limits (no official numbers found).
  7. Error-body taxonomy (no official error documentation read).
  8. Data-residency regions, DPA, release support dates.
  9. All §17 fixtures unexecuted (no tenant).
- **Tenant-test requirements (minimum):** a non-production Helix tenant (record SaaS vs on-prem + release); an integration user with a licence + documented ITSM permissions + People record; fixtures F1–F18 executed with outputs pasted into the test record; the exact simplified-API auth mechanics recorded (F13); the CMDB endpoint paths copied from the tenant's own CMDB docs (F15–F16); the polling watermark field name confirmed per form (F14).

## 20. Verified facts / assumptions / recommendations / unresolved decisions

- **Verified facts:** three-API split (§3); AR-JWT login shape, raw-text token, 1-hour default, `AR-JWT` header (B3); generic entry CRUD + `mergeEntry` + attach + assoc + fields + menu endpoints (B3); interface-form table with worked create/update/work-log examples (B1); simplified login request shape + token-as-password warning (B2); simplified work-note GET/POST paths + headers (B6); CMDB capabilities incl. Find Objects / Graph Walk / Query by Path / changed-CIs / notification subscription (B5); CDM class/relationship model (docs.helixops.ai).
- **Assumptions (flagged):** SaaS host pattern `<tenant>-restapi.onbmc.com`; `x-ar-provider` header; `q` vs `Q` hazard; thread-pool throttling model; permission/licence model details; `TitleInstanceID` acquisition.
- **Recommendations:** build the adapter on the **platform (AR) REST API first**; treat the Simplified API as an optional convenience for work notes only after F13 passes; never hard-code choice values or field labels — discover per tenant; use interface forms for writes, never data forms; re-login proactively before the 1-hour JWT expiry; cap concurrency low; poll with overlap + dedupe.
- **Unresolved decisions (for parent/coordinator):** whether the Simplified API is in scope at all for v1; whether CMDB sync uses the dedicated CMDB REST API or the AR API's `BMC_BaseElement` form; how SLA/approvals/knowledge are represented given no verified API (likely: honest `Unsupported`/`Unknown` states in v1).

## 21. Implications for adapter design (short)

- **Transport:** per-tenant base URL (SaaS `-restapi.onbmc.com` vs on-prem host:port); AR-JWT with proactive refresh (~50 min); Simplified API (if used) is a separate auth session — do not share tokens across the two APIs.
- **Data model:** form-centric driver — every operation is (form, entryId, values-map); field labels are data, not code; `z1D_Action` is part of the write contract for interface forms; preserve unknown fields verbatim.
- **Sync:** poll `q`-qualified entry lists per form with a persisted watermark; CMDB separately via the changed-CIs feed once its path is confirmed; no webhook receiver to build for ITSM tickets in v1.
- **Writes:** one entry per call; work logs via `mergeEntry` with explicit `mergeOptions`; state changes are field writes validated server-side — surface rejections verbatim, never fake success.
- **Errors:** expect 401 on expiry (re-login once); treat the `q`/`Q` and `z1D_Action` hazards as adapter-level guards (validate before sending); record the tenant's exact error bodies during testing before freezing the taxonomy.
- **Secrets:** AR-JWT + passwords in the OS credential store via the Rust engine; never in SQLite plaintext, never logged; logout on shutdown.
