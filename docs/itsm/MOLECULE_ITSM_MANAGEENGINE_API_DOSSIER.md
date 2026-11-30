# Molecule ITSM — ManageEngine ServiceDesk Plus API Dossier

| Field | Value |
|---|---|
| Platform | ManageEngine ServiceDesk Plus (SDP) — Cloud (SDP On-Demand) and On-Premises |
| Track | B1 — external ITSM API research, platform 4 of 4 |
| Review date | 2026-12-01 |
| Researcher | Track B1 subagent (read-only web research) |
| Status | **Research complete for the Cloud v3 auth/scopes/pagination shape; PARTIALLY INCOMPLETE** — the Cloud v3 endpoint reference pages returned only introductory text when fetched, so most endpoint paths below are corroborated from secondary sources, not verified on official pages. The on-premises v3 reference was not fetched in full. No tenant test performed. See §19. |
| API versions reviewed | **REST API v3** (current standard; v1 deprecated — see §3). Cloud: Zoho OAuth 2.0. On-premises: technician API key (`TECHNICIAN_KEY` / authtoken). |

> **Reading rule.** Claims carry a source URL, access date (2026-12-01) and confidence. **Verified** = read on an official ManageEngine page during this review. **Corroborated** = consistent across ManageEngine pages and independent sources. **Unverified / INCOMPLETE** = not found on an official page in this review. Because the official v3 reference pages fetched here returned only intro text, **most endpoint paths in §5 are CORROBORATED, not verified** — this is stated per row, and §17 fixtures exist precisely to convert them to verified.
>
> **The single most important fact about SDP:** **Cloud and on-premises are different APIs in practice** — different auth (Zoho OAuth 2.0 vs API key), different base URLs (Zoho data-centre domains vs `http(s)://<server>:<port>`), and partially different module coverage. An adapter must treat them as two deployment targets sharing a v3 *shape*, not one API.

## 1. Vendor / product / deployment

- **Vendor:** ManageEngine (Zoho Corporation). **Product:** ServiceDesk Plus — ITSM (requests/incidents, problems, changes, assets/CMDB, solutions/knowledge, projects, tasks, service catalog/templates, SLAs, approvals).
- **Deployment models:**
  - **Cloud (ServiceDesk Plus Cloud / SDP On-Demand):** hosted on Zoho data centres; API base URL depends on the tenant's **data centre** (US/EU/IN/AU/JP/CA/… — see §4); auth via Zoho OAuth 2.0.
  - **On-premises:** customer server at `http(s)://<servername>:<port>`; API v3; auth via per-technician API key. The **in-app API documentation** (Admin → General Settings → API → Documentation) is the authoritative per-build reference — it reflects the exact build's endpoints (corroborated; build 14700/14.7 cited in secondary sources).
- **Editions:** Free / Standard / Professional / Enterprise (on-prem); Cloud plans vary. Module availability (e.g. Projects, Change workflows, CMDB depth) depends on edition. Exact edition→API mapping was **not** verified in this review (INCOMPLETE).
- **Portals:** Cloud tenants have a **portal** (URL name); several Cloud endpoints are portal-scoped (`/app/<portal>/api/v3/…` in secondary sources — corroborated, not verified officially).

## 2. Official source links (all accessed 2026-12-01)

| # | Source | URL |
|---|---|---|
| M1 | ServiceDesk Plus Cloud API v3 documentation (intro) | https://www.manageengine.com/products/service-desk/sdpop-v3-api/ — fetched: only Introduction + Authentication/API-Key sections returned (29 lines). **The endpoint reference itself did not render.** |
| M2 | SDP Cloud V3 API reference (index) | https://www.manageengine.com/products/service-desk/sdpod-v3-api/SDPOD-V3-API.html — fetched: only Introduction (11 lines). **Endpoint pages did not render.** |
| M3 | OAuth 2.0 — REST API — User Guide (Cloud) | https://www.manageengine.com/ca/products/service-desk/sdpod-v3-api/getting-started/oauth-2.0.html (via search result; scopes + data-centre table quoted in §4) |
| M4 | Introduction — v1 vs v3 API (Cloud/on-prem help) | https://www.manageengine.com/products/service-desk/help/apiv1vsv3.html (via search result; v1/v3 differences quoted in §3) |
| M5 | On-premises REST API guide (help.servicedeskplus.com) | https://help.servicedeskplus.com/api/rest-api.html (via secondary source; **not** fetched in this review — see §19) |
| M6 | On-premises CMDB API introduction | https://help.servicedeskplus.com/api/cmdb/cmdb_api_intro.html (via secondary source; **not** fetched — see §19) |
| M7 | Cloud V3 API — Requests module (reference page) | https://www.manageengine.com/products/service-desk/sdpod-v3-api/requests/request.html (via secondary source; **not** fetched — see §19) |

Secondary (corroboration only): Sim.ai SDP integration docs (31 operations, scopes, pagination, tasks-scope gap); D3 Security SDP docs (rate-limit note, scopes); ClonePartner migration guide (per-operation rate limits — **treat with caution, see §10**); FlowTux SDP export notes; TaskCall SDP integration guide (webhooks); Glama SDP MCP server (141 tools incl. SLA/worklog/attachment tools).

## 3. API version and lifecycle

- **v3 is the current standard; v1 is deprecated.** On-prem build 14.7 (build 14700) uses v3 as the standard for all modules; v1 APIs "have been deprecated in recent versions" (secondary source summarising ManageEngine help). **Corroborated, not verified on a fetched official page.**
- **v1 → v3 breaking differences (verified, M4):** v3 enforces **strict validation** (v1 was liberal); v3 keys are **strictly lowercase** (v1 input case-insensitive, output always upper-case); v3 uses **`null`** for no-value (v1 used `"-1"` or similar sentinels for dates); v3 date input is a **long (epoch millis)** value alone (v1 accepted `"dd MMM yyyy, HH:mm:ss"`); v3 represents additional/custom fields grouped under **`udf_fields`** as `UDF_<columnaliasid>` (e.g. `UDF_301`, `UDF_302`) rather than `UDF_CHAR1`/`UDF_LONG1`. **Verified (M4).** An adapter written against v1 conventions will fail against v3.
- **Versioning in the path:** `/api/v3/<module>`. No minor-version segment was verified.
- **Lifecycle/support dates:** no end-of-support or deprecation timetable for v1/v3 was verified (INCOMPLETE). The in-app docs (on-prem) or the Cloud reference (M2) are the per-tenant authority.

## 4. Authentication and scopes

### 4.1 Cloud — Zoho OAuth 2.0 (VERIFIED in outline, M3 + M1/M2)

- **Flow:** register an OAuth app in the **Zoho API Console**; obtain an access token via a Zoho OAuth 2.0 flow; the token response returns **`api_domain`** — the correct API base URL for the user's data centre. **Verified (M3).**
- **Scopes (verified, M3):** format `SDPOnDemand.<module>.<operation>` — service name, scope name, operation type. Module scopes (verified table in M3): **Requests** (`SDPOnDemand.requests.ALL/CREATE/READ/UPDATE/DELETE`), **Problems** (`…problems.ALL/CREATE/READ/UPDATE/DELETE`), **Changes** (`…changes.ALL/CREATE/UPDATE/READ/DELETE`), **Projects** (scope group listed; individual operations **not** quoted — INCOMPLETE). Further groups (Assets, Solutions, Tasks, …) exist in the full scope table; the complete list was **not** captured in this review — see §19. Sim.ai's scope list (corroborated) adds `SDPOnDemand.assets.*` and `SDPOnDemand.solutions.*`; it also notes the standalone **Tasks module has no published `tasks` scope entry**, so requesting one would put an unverified scope on the consent screen — **corroborated, and a real adapter hazard**.
- **Data-centre base URLs (verified, M3):** the token's `api_domain` decides. Published examples: US → `https://www.servicedeskplus.ca` (sic — the M3 table's US example domain is `servicedeskplus.ca`; the commonly cited US domain is `https://sdpondemand.manageengine.com`); EU → `https://sdpondemand.manageengine.eu`; IN → (table truncated in the fetched excerpt — **INCOMPLETE**). **Do not hard-code a data-centre domain: read `api_domain` from the token response at runtime.** Secondary sources list US/EU/IN/AU/JP/CA/SA/UK/CN/AE data centres (corroborated).
- **Portal:** Cloud calls may be portal-scoped (`/app/<portal>/api/v3/…`); leave the portal empty to use the account default (corroborated via Sim.ai).
- **Token lifetime/refresh:** Zoho access tokens are short-lived with refresh tokens; exact SDP Cloud lifetimes were **not** verified in this review (INCOMPLETE — follow Zoho OAuth 2.0 documentation, referenced by M3).

### 4.2 On-premises — API key (VERIFIED, M1)

- **Mechanism (verified, M1):** "The REST API authenticates users using **API Key**, thus eliminating the need for users to separately log into ServiceDesk Plus." Every user with login permission can generate an **authtoken**, with or without an expiry date. A technician with the **SDAdmin** role can generate the authtoken for other users. The authtoken is sent in the **request header as `authtoken`**. If the user's login credentials are disabled, the corresponding authtoken is deleted. **Verified (M1).**
- **Generation (verified, M1):** Admin → Technicians/Users → Edit user (or Add New User with login permission) → Generate link under "API key details" → choose an expiry timeframe or retain perpetually; Re-generate if one exists.
- **Header name:** `authtoken` (M1) — also reported as `TECHNICIAN_KEY` in secondary sources for on-prem calls. **The M1-verified name is `authtoken`; `TECHNICIAN_KEY` is corroborated as an alias/older name. Tenant test F2 must confirm which the target build accepts.**
- **Scopes:** none — authorisation is by the technician's **role and permissions** in SDP (see §13). The key inherits the user.
- **Note the M1/M2 scope confusion:** M1's fetched text describes API-key auth on a page titled "Cloud API v3 documentation". Secondary sources are unanimous that **Cloud uses Zoho OAuth 2.0** and **on-premises uses the API key**; M1's API-key section most plausibly documents the on-premises flow (or a legacy Cloud flow). **This is a flagged inconsistency in the official pages as fetched — tenant test F1/F2 must establish the truth per deployment. Do not assume M1's API-key flow works against Cloud.**

### 4.3 Cloud — API key (legacy?)

- Some secondary sources describe generating an API key for Cloud technicians (Admin → Technicians → API Key Details). Whether Cloud still accepts `authtoken` alongside Zoho OAuth is **unverified and contradictory across sources** — see §4.2 note. Treat as **Unknown** until F1/F2.

## 5. Endpoint inventory — corroborated endpoints (NOT verified on official pages)

**Status warning:** M1/M2 returned only intro text, so the endpoint paths below come from secondary sources that cite ManageEngine's own reference (Sim.ai, D3, ClonePartner, FlowTux, Glama, CopyProgramming). They are **corroborated, not verified**. Each row is labelled. **Do not present any §5 path as officially verified.** The pattern is uniform and the sources agree with each other; tenant fixtures F3–F10 exist to confirm them.

Base (Cloud): `https://<api_domain>/api/v3/` or `https://<api_domain>/app/<portal>/api/v3/` (portal form corroborated). Base (on-prem): `http(s)://<servername>:<port>/api/v3/`.

**Call shape (corroborated):** write operations send an **`input_data`** JSON parameter (form-encoded or JSON body depending on module/edition); list operations paginate via `list_info` (`row_count`, `start_index`) inside `input_data`. Response envelope: `{"response_status": {"status": "success", …}, "<module>": […], "list_info": {"row_count":…, "start_index":…, "has_more_rows":…}}` (corroborated shape — confirm in F3).

| Method | Path | Purpose | Evidence |
|---|---|---|---|
| GET | `/api/v3/requests` | List requests (incidents + service requests) | Corroborated |
| GET | `/api/v3/requests/{id}` | Get one request | Corroborated |
| POST | `/api/v3/requests` | Create a request (requires `subject`) | Corroborated |
| PUT | `/api/v3/requests/{id}` | Update a request | Corroborated |
| DELETE | `/api/v3/requests/{id}` | Delete a request | Corroborated |
| GET/POST | `/api/v3/requests/{id}/notes` | List / add notes (`show_to_requester` separates internal vs visible) | Corroborated |
| GET/POST | `/api/v3/requests/{id}/worklogs` (also reported as `/worklog`) | List / add work logs | Corroborated (exact pluralisation **unconfirmed** — F6) |
| GET/POST/DELETE | `/api/v3/requests/{id}/attachments` | List / upload / delete attachments | Corroborated (Glama tools) |
| GET | `/api/v3/requests/{id}/history` | Activity history | Corroborated (Glama) |
| GET/PUT | `/api/v3/requests/{id}/sla` (also `…/sla_details`) | Get / update SLA info | Corroborated (Glama; exact path unconfirmed — F6) |
| POST | `/api/v3/requests/{id}/close`, `/…/assign`, `/…/pickup`, `/…/reply` | Close / assign / pick up / reply | Corroborated (on-prem ops list) |
| GET | `/api/v3/requests/{id}/resolutions`, `…/conversations`, `…/notifications` | Resolutions, conversations, notifications | Corroborated (on-prem ops list; Cloud coverage unconfirmed) |
| GET | `/api/v3/problems` (+ `/{id}`, POST/PUT/DELETE) | Problems (requires `title`) | Corroborated |
| GET/POST | `/api/v3/problems/{id}/notes` | Problem notes | Corroborated |
| GET | `/api/v3/changes` (+ `/{id}`, POST/PUT/DELETE) | Changes (requires `title`, `stage`, `status`; **status update requires a comment** — corroborated) | Corroborated |
| GET/POST | `/api/v3/changes/{id}/notes` | Change notes | Corroborated |
| GET | `/api/v3/assets` (+ `/{id}`, POST/PUT/DELETE) | Assets (requires `name` + existing `product`) | Corroborated |
| GET | `/api/v3/cmdb` / `/api/v3/cmdb/cis` | CMDB CIs | **Unverified** — on-prem CMDB API exists (M6, unfetched); Cloud CMDB paths not confirmed |
| GET | `/api/v3/solutions` (+ `/{id}`, POST/PUT/DELETE) | Knowledge solutions (requires `title`, `content`, existing `topic`; `is_public` ignored until approval status is Approved) | Corroborated |
| GET | `/api/v3/users` / `/api/v3/technicians` / `/api/v3/requesters` | Users / technicians / requesters | Corroborated (on-prem lists technicians/requesters; Cloud paths unconfirmed) |
| GET | `/api/v3/tasks` | Tasks (standalone) | **Corroborated as documented, but no `tasks` OAuth scope is published (see §4.1) — treat as Unknown for Cloud OAuth** |
| GET | `/api/v3/projects` | Projects | Corroborated (scope group exists, M3) |
| GET | `/api/v3/admin/…` (categories, subcategories, items, status, levels, modes, urgency, priority, templates, support groups) | Admin lookup entities | Corroborated (on-prem) |

**Modules reported present in the on-prem v3 API but with Cloud coverage unconfirmed:** service catalog / request templates, approvals (change approval workflow), tasks. **Do not assume Cloud parity — F10 probes each.**

## 6. Object and field schemas

- **Request (corroborated):** `id`, `subject`, `description`, `requester` (name/email), `technician`, `group`, `category`, `subcategory`, `item`, `status`, `priority`, `urgency`, `level`, `mode`, `created_time`, `due_by_time`, `resolved_time`, `closed_time`, `is_overdue`, `closure_info`, `udf_fields` (custom fields), `requesttemplate`. Lookup fields use **names or email addresses** (e.g. technician by email), not IDs (corroborated via Sim.ai). Dates are **long (epoch millis)** in v3 (verified, M4). `is_overdue` exists in v3 (verified, M4).
- **Change (corroborated):** `title`, `stage`, `status`, plus a mandatory **status comment** on status updates.
- **Problem (corroborated):** `title`, `description`, `status`, `priority`, `category`.
- **Asset (corroborated):** `name`, `product` (must exist), `category`, `serial_number`, etc.
- **Solution (corroborated):** `title`, `content`, `topic` (must exist), `is_public`, approval status.
- **Envelope:** list responses carry `list_info` (`row_count`, `start_index`, `has_more_rows`, total count when requested) — corroborated (§10).
- **No fixed schema contract:** categories, statuses, priorities, templates, and custom (`udf_fields`) fields are per-tenant. The adapter must discover per tenant (§7) and preserve unknown fields.

## 7. Custom-field discovery

- **Verified mechanism (M4):** v3 groups all additional (custom) fields under **`udf_fields`**, keyed as **`UDF_<columnaliasid>`** (e.g. `UDF_301`, `UDF_302`). ManageEngine states it will "provide the option to get the UDF column alias key from the UI itself" — i.e. the alias→meaning mapping is a UI concern, not an API discovery endpoint (as fetched). **Verified (M4).**
- **Discovery in practice (corroborated, not verified as an official procedure):** read a record with populated custom fields and record the `UDF_*` keys; resolve meanings from the tenant's UI/admin (field configuration shows the column alias); use request templates (`requesttemplate`) to learn which fields a template requires. **There is no verified "list custom fields with meanings" endpoint in this review.** The adapter must therefore carry a per-tenant UDF alias map supplied at setup (or captured from a sample record) and preserve unknown `UDF_*` keys verbatim.
- **Templates:** request templates define required fields per request type; template discovery endpoints were not verified (INCOMPLETE).

## 8. Workflow and approval model

- **Workflow is server-side, stage/status-driven.** Changes move through **stages** (`stage` + `status` fields); requests through **status** values defined per tenant (statuses are admin entities, §5). The API surface found in this review has **no "list available transitions" endpoint** — state changes are field writes (`status` + mandatory status comment for changes). **Confidence: medium** (no transitions endpoint appears in any source reviewed; absence is not proven).
- **Approvals:** change approval workflows exist in the product (multi-stage, CAB-style in Enterprise). **No approval API endpoint was verified or corroborated with a path in this review.** State: **Unknown** — do not claim approval answering. (Glama's 141-tool list was not enumerated per tool in this review; an approvals tool may exist there — **unverified**.)
- **SLA:** SLA details are readable per request (`get_request_sla_details`, corroborated via Glama) and updatable (`update_request_sla`, corroborated). SLA *definition* (policies, escalation) is admin UI. **Supported but not tested** for read; configuration **Unknown**.
- **Tasks:** standalone tasks exist as a module; their workflow (association to requests/problems/changes) was not verified (INCOMPLETE).
- **Adapter consequence:** write status/stage fields, surface server rejections verbatim, never present a transition as available without tenant confirmation.

## 9. Webhooks and polling

- **Webhooks — corroborated (product feature, not API-registered):** SDP supports **Custom Actions → Webhooks** configured in the UI (Setup → Automation → Custom Actions → Webhooks → New Webhook): name, URL, applies-to (e.g. Requests), method POST, JSON body with `${field}` placeholders (e.g. `${id}`, `${requester}`, `${subject}`, `${priority}`). A "Save & Test" action exists. **Corroborated via TaskCall's integration guide (a third-party doc describing the SDP UI). No official ManageEngine webhook doc was fetched in this review — INCOMPLETE.** There is **no verified API to create/list webhooks**; webhook setup is a manual UI step by a tenant admin, like ServiceNow's Business Rule pattern.
- **Notification rules / business rules** can trigger webhooks on create/update/resolve (corroborated via TaskCall guide: a notification rule is created after the webhook). Exact trigger catalogue (which events, which modules) was not verified.
- **Polling (the default pattern):** list endpoints with `search_criteria` server-side filtering (text, numeric, date comparisons — corroborated via Sim.ai), sorted e.g. by `due_by_time`; page with `start_index`/`row_count` until `has_more_rows` is false. **Incremental sync needs a timestamp field** — the canonical "last updated" field name was not verified in this review (candidates: `modified_time`/`last_updated_time` — **unconfirmed**). Fixture F5 must establish the watermark field and whether it is filterable via `search_criteria`. Overlap + dedupe on `id` + watermark.
- **Deletes:** no delete feed was found; absence from a list is not proof of deletion. **Unknown.**

## 10. Pagination and rate limits

- **Pagination (corroborated, consistent across sources):** `list_info` with `row_count` (max **100** per page; default **10** — always set explicitly) and `start_index`; `has_more_rows` tells the caller to continue; request total count explicitly when needed (`include_total_count`-style flag, corroborated). **Not verified on a fetched official page — M1/M2 did not render the relevant sections.**
- **Rate limits — CONFLICTING evidence, handle with care:**
  - ClonePartner (secondary, citing `pitstop.manageengine.com`): per-operation limits for Cloud — request create 15 calls/10 s, update 30/min, delete 30/min, GET 60/min, close 30/min, with a **5-minute lock period** on exceeding, and **no `Retry-After` header** (implement a 310 s wait). **This is a secondary claim about a ManageEngine page that was not fetched in this review. Treat as LOW confidence / unverified.**
  - FlowTux (secondary, checked 2026-11-16): "ManageEngine publishes no API rate limits" for Cloud/on-prem; separately, an August 2026 release note says downloading **>20 attachments one-by-one in a short period returns Too Many Requests**. **Conflicts with ClonePartner.**
  - D3 Security (secondary): "enforces API rate limits, though currently, specific thresholds are not publicly documented"; conservative guidance <30 requests/min.
  - **Dossier position:** **rate limits are UNVERIFIED.** Do not code ClonePartner's numbers as fact. The adapter must: page at `row_count=100`, keep concurrency low (1–2 in flight), honour 429/`Too Many Requests` with long back-off (≥300 s) and jitter, and measure the tenant's real limits during testing (F11). Record the outcome; do not ship a claimed quota.
- **Attachment throttle (corroborated, release-note level):** >20 single attachment downloads in a short period → 429 (FlowTux, citing Aug 2026 release notes). Batch attachment fetching accordingly (fetch only for open/recent records; space downloads out).

## 11. Attachments / comments / worklogs

- **Attachments (corroborated):** list/upload/delete per request (Glama tools `get_request_attachments`, `add_request_attachment`, `delete_request_attachment`); >20 rapid single downloads → 429 (§10). Exact upload mechanics (multipart vs base64 in `input_data`) were **not** verified (INCOMPLETE — F7).
- **Comments/notes (corroborated):** notes per request/problem/change (`…/{id}/notes`); each note has **`show_to_requester`**, separating internal notes from requester-visible ones (verified in FlowTux's notes, citing ManageEngine docs). Conversations (email threads) exist as a separate concept (`…/conversations` — corroborated, on-prem list).
- **Worklogs (corroborated):** get/add/update work-log entries per request (Glama tools). Exact path pluralisation and time-spent field names **unconfirmed** (F6).
- **Resolutions (corroborated):** add/edit/get resolutions per request (on-prem ops list). Cloud coverage unconfirmed.

## 12. Error taxonomy and retry rules

- **What was verified:** nothing about error bodies — M1/M2 did not render error documentation. The following is **corroborated/low-confidence** and must be confirmed by tenant test: responses carry `response_status: {"status": "success"|"failed", "status_code": …, "messages": […]}`; failures include a message list. HTTP codes follow REST conventions (400 validation, 401 auth, 403 forbidden, 404 missing, 429 throttled).
- **Strict validation (verified, M4):** v3 rejects bad keys (case-sensitive lowercase), bad types, and missing mandatory fields — expect 400s where v1 was liberal. The adapter must validate payloads against the tenant's discovered schema before sending.
- **Retry rules (recommendation):** on 429, back off ≥300 s (per the unverified 5-minute lock claim, err on the long side) with jitter and reduce concurrency; do not retry 400/401/403 without a fix; re-auth (Cloud: refresh Zoho token; on-prem: check key validity/expiry) on 401; never blind-retry POST creates — re-read by a client-supplied correlation before re-creating (no idempotency key was found in any source — **unverified absence**).

## 13. Required permissions

- **Cloud:** OAuth **scopes** (§4.1) **and** the authorising user's SDP role/permissions. The `ALL` scope for a module grants all operations the user can perform in that module (verified, M3: "Group/Module scope provides complete access to all functions the user can perform on the particular module").
- **On-premises:** the API key inherits the **technician's role** (SDAdmin can generate keys for others — verified, M1). Least-privilege = a dedicated technician account with only the needed module permissions.
- **Adapter rule:** request the minimum scopes (READ before CREATE/UPDATE/DELETE; never `ALL` unless the deployment needs it); surface 403s as `Permission denied` naming the module + operation. The exact SDP roles needed per operation were not verified (INCOMPLETE — record from tenant test).

## 14. Privacy and data residency

- **Data residency (Cloud):** the tenant's Zoho **data centre** (US/EU/IN/…) is the residency boundary; `api_domain` from the token response identifies it (§4.1). No region list beyond the M3 table fragment was verified; DPA terms not verified (INCOMPLETE — refer to the tenant's Zoho/ManageEngine order and DPA).
- **On-premises:** data stays on the customer's server; residency is the customer's infrastructure.
- **PII:** requests contain requester identity, contact details, free text, attachments. The API returns all fields the caller can see. Treat payloads as PII-bearing; store only what Molecule needs; never log tokens/keys (on-prem keys are perpetual unless an expiry is set — a leaked perpetual key is a standing credential; prefer expiring keys and rotation).
- **Audit:** SDP has audit logs; API exposure was not verified (INCOMPLETE).

## 15. Edition caveats

- **Cloud vs on-premises is the primary split** (§1, §4, §5). Never assume an endpoint verified on one works on the other.
- **Edition-gated modules:** Projects, advanced Change workflows, CMDB depth, and service-catalog features depend on edition (Standard/Professional/Enterprise). The adapter must probe per module and report **Not configured** rather than failing.
- **Build-gated (on-prem):** the in-app API docs reflect the exact build; endpoints vary by build. Record the tenant's build number at connect time.
- **v1 deprecation:** v1 is deprecated; do not build new integrations on v1 (corroborated).

## 16. Unsupported features (for Molecule's capability model)

- **No verified API to create/list webhooks** (§9) — webhook setup is manual UI configuration.
- **No verified approval-answer endpoint** (§8).
- **No verified "list transitions" endpoint** (§8).
- **No verified CMDB REST paths for Cloud** (§5) — on-prem CMDB API exists (M6, unfetched).
- **No published `tasks` OAuth scope for Cloud** (§4.1) — standalone Tasks via Cloud OAuth is effectively unverified/unsupported until ManageEngine publishes a scope.
- **No verified SLA-configuration API** (§8).
- **No verified delete feed** (§9).
- **No verified idempotency key** (§12).
- **Knowledge:** solutions API is corroborated (§5); a dedicated knowledge-search/approval workflow API was not verified.
- **Catalogue:** request templates exist; a distinct service-catalogue browsing API was not verified.

## 17. Test fixtures

Proposed, not executed — no tenant exists for this review. Cloud and on-prem fixtures are separated because they are different targets.

| # | Fixture | Call | Expect |
|---|---|---|---|
| F1 | Cloud auth | Zoho OAuth flow; record `api_domain`, scopes granted, token lifetime | `api_domain` matches a known data-centre domain; scopes as requested |
| F2 | On-prem auth | `GET /api/v3/requests` with `authtoken` header; repeat with `TECHNICIAN_KEY` | Record which header name the build accepts; confirm key expiry behaviour |
| F3 | List + pagination | `GET /api/v3/requests` with `list_info {row_count: 100, start_index: 0}`; walk until `has_more_rows` false | Envelope + `list_info` shape recorded; default `row_count` confirmed (10?) |
| F4 | Request lifecycle | POST request (`subject` only, minimal) → GET by id → PUT status → GET | Required-field errors recorded; status values enumerated |
| F5 | Incremental poll | List with `search_criteria` on the watermark field (candidate names tried in order); sort by it | Watermark field name + filterability confirmed; duplicates handled |
| F6 | Notes / worklogs / SLA | POST note (`show_to_requester` true/false) → GET notes; POST worklog → GET; GET SLA details | Exact sub-paths (`notes`/`worklogs`/`sla`) confirmed; visibility split confirmed |
| F7 | Attachments | Upload one file → list → download → delete; then 25 rapid single downloads | Upload mechanics recorded; 429 threshold observed (or not) |
| F8 | Problems + changes | POST problem (`title`); POST change (`title`/`stage`/`status`); PUT change status **without** comment, then **with** comment | Confirm "status update requires a comment" rule; stage/status values recorded |
| F9 | Assets + solutions | POST asset (`name` + existing `product`); POST solution (`title`/`content`/existing `topic`) | Confirm required lookups; confirm `is_public`-until-Approved rule |
| F10 | Module probe | GET each of `/api/v3/{tasks,projects,cmdb,solutions,users,technicians,requesters,admin/…}` | Record per-module: works / 403 / 404 / scope error — Cloud and on-prem separately |
| F11 | Rate limit | Burst GETs (non-prod) until 429; record headers, lock duration | Real limit + `Retry-After` presence (or absence) recorded; resolves the §10 conflict |
| F12 | UDF discovery | Read a record with populated custom fields; inspect `udf_fields` | `UDF_<alias>` keys recorded; alias→meaning resolved from tenant UI |
| F13 | v3 strictness | Send a v1-style payload (upper-case keys, `"-1"` date) | Confirm 400 (strict validation) |
| F14 | Webhook (manual) | Admin creates Custom Action webhook (UI) for Requests → trigger a request event | Payload shape + `${field}` substitution recorded; confirm no API exists to manage it |
| F15 | Forbidden scope | Call a module outside granted scopes (Cloud) / a role the technician lacks (on-prem) | Record exact status/body for Permission-denied |

## 18. Capability states (spec §6.2)

"Supported and verified" = verified in official documentation during this review, **not** live-tested. Because M1/M2 did not render endpoint detail, **no endpoint capability below is "Supported and verified" on endpoint evidence** — the highest honest rating for endpoint capabilities is "Supported but not tested" (corroborated). The two exceptions are auth (M1) and v3 strictness/UDF shape (M4), which were read on official pages.

| Capability | State | Basis |
|---|---|---|
| Incident / request (CRUD) | Supported but not tested | §5 — corroborated paths; v3 shape verified (M4) |
| Change | Supported but not tested | §5 — corroborated; status-comment rule corroborated |
| Problem | Supported but not tested | §5 — corroborated |
| Request (service request via template) | Supported but not tested | Templates corroborated; template API unverified |
| Tasks (standalone) | Unknown | §5 — documented but no Cloud OAuth scope published |
| CMDB / CI (on-prem) | Supported but not tested | M6 exists (unfetched); paths unverified |
| CMDB / CI (Cloud) | Unknown | §5 — no Cloud CMDB path confirmed |
| Catalog (request templates) | Supported but not tested | Templates corroborated; browsing API unverified |
| Knowledge (solutions) | Supported but not tested | §5 — corroborated |
| SLA (read per request) | Supported but not tested | §8/§11 — corroborated |
| SLA (configure) | Unknown | §8 |
| User / group lookup (technicians, requesters) | Supported but not tested | §5 — corroborated |
| Comments / work notes (`show_to_requester` split) | Supported but not tested | §11 — corroborated |
| Attachments | Supported but not tested | §11 — corroborated; upload mechanics unverified |
| Relationships (request↔asset/CI links) | Unknown | No relationship endpoint confirmed |
| Workflow transitions (enumerate) | Unsupported | §8 — no such endpoint found (absence not proven) |
| Workflow transitions (execute by writing status/stage) | Supported but not tested | §8 |
| Approvals | Unknown | §8 |
| Custom schema discovery (`udf_fields` shape) | Supported and verified (docs) | M4 — grouping + `UDF_<alias>` shape verified; alias→meaning mapping is UI-side |
| Webhooks (UI-configured) | Supported but not tested | §9 — corroborated product feature |
| Webhooks (API-managed) | Unsupported | §9 — no API found |
| Incremental polling (`search_criteria` + watermark) | Supported but not tested | §9 — primitives corroborated; watermark field unconfirmed |
| Delete detection | Unknown | §9 |

## 19. Confidence and tenant-test requirements

- **Overall confidence: LOW-MEDIUM — the lowest of the four dossiers, driven by the official reference pages not rendering.** Auth (on-prem key, M1) and v3 strictness/UDF shape (M4) are verified; Cloud OAuth scopes and data-centre routing (M3) are verified in outline; **every endpoint path is corroborated only**. The dossier is honest about this: nothing in §5 should be treated as verified until F3–F10 pass.
- **What could not be verified (INCOMPLETE):**
  1. The Cloud v3 endpoint reference (M2) and Requests module page (M7) — bodies did not render / were not fetched. This is the central gap.
  2. The on-premises REST API guide (M5) and CMDB API intro (M6) — not fetched.
  3. The complete Cloud OAuth scope table (Projects onward; Assets/Solutions/Tasks entries) — only Requests/Problems/Changes (+ Projects group name) captured from M3.
  4. Whether Cloud accepts `authtoken` (M1's API-key section vs the OAuth consensus) — contradictory sources.
  5. Rate limits — directly conflicting secondary claims (ClonePartner numbers vs "publishes no limits"); no official numbers captured.
  6. Error-body shape; watermark field name; attachment upload mechanics; sub-path pluralisation (`worklogs` vs `worklog`, `sla` vs `sla_details`); webhook trigger catalogue; approval endpoints; edition→API mapping; token lifetimes.
  7. Data-residency region list beyond the M3 fragment; DPA terms.
  8. All §17 fixtures unexecuted (no tenant).
- **Tenant-test requirements (minimum, and stricter than the other platforms because of the evidence gap):** one Cloud tenant **and** (if on-prem is in scope) one on-prem build, each non-production; record deployment type, data centre / build number, and the exact reference pages used (in-app docs for on-prem; the Cloud reference as rendered in the tenant's browser); execute F1–F15 with raw request/response pairs pasted into the test record; resolve the §10 rate-limit conflict empirically (F11) and the §4 auth contradiction (F1/F2) before any adapter code is written; do not mark any SDP capability "Supported" in Molecule until its fixture passes.

## 20. Verified facts / assumptions / recommendations / unresolved decisions

- **Verified facts:** on-prem API-key mechanism, header name `authtoken`, SDAdmin generation, key deletion on credential disable (M1); v1→v3 strictness, lowercase keys, `null` no-values, long dates, `udf_fields` + `UDF_<columnaliasid>` (M4); Cloud OAuth scope format + Requests/Problems/Changes scope tables + `api_domain` routing (M3); Cloud API "performs all operations that you do with our web client" (M2 intro).
- **Assumptions (flagged):** every §5 endpoint path (corroborated, not verified); the `input_data`/`list_info` call shape; the US data-centre domain; the 5-minute rate-limit lock; the >20-attachment throttle; the Tasks-scope gap; the manual-webhook UI flow; the change status-comment rule.
- **Recommendations:** treat Cloud and on-prem as **two adapter targets** with a shared v3-shaped core; always set `row_count=100` explicitly; keep concurrency at 1–2 and back off ≥300 s on 429; carry a per-tenant UDF alias map from setup; validate payloads client-side against the strict v3 rules before sending; default to polling; treat UI-configured webhooks as an optional, admin-owned setup, never as an API feature.
- **Unresolved decisions (for parent/coordinator):** whether SDP is in scope for v1 at all given the evidence gap (the honest options are: (a) fund a tenant test first, then decide; (b) mark SDP `Unknown`/deferred in v1); whether on-prem is in scope alongside Cloud; whether the Tasks module is excluded from Cloud OAuth scope in v1; how the rate-limit conflict is resolved (empirically, F11).

## 21. Implications for adapter design (short)

- **Transport:** two targets — Cloud (Zoho OAuth 2.0, `api_domain`-derived base, portal-scoped paths) vs on-prem (per-technician `authtoken` header, host:port base, in-app docs as authority). Never share auth code paths between them beyond the v3 call shape.
- **Sync:** poll list endpoints with `search_criteria` on a tenant-confirmed watermark field, `row_count=100`, `start_index` paging until `has_more_rows` is false; overlap + dedupe on `id` + watermark; webhooks only via admin-configured UI custom actions (no API to manage them).
- **Schema:** v3-strict payloads (lowercase keys, `null` for empty, epoch-millis dates); custom fields under `udf_fields` as `UDF_<alias>` with a per-tenant alias map; preserve unknown fields verbatim; lookups by name/email, not ID.
- **Writes:** minimal required fields per module (`subject` / `title` / `title`+`stage`+`status` / `name`+`product` / `title`+`content`+`topic`); change status updates must include a status comment; surface strict-validation 400s verbatim with the offending field named.
- **Errors:** expect strict 400s; treat 429 as a long (≥300 s) back-off with concurrency reduction; re-auth on 401 (Zoho refresh / key check); never blind-retry creates.
- **Secrets:** Zoho refresh tokens and on-prem API keys (prefer expiring keys) in the OS credential store via the Rust engine; never in SQLite plaintext, never logged; rotate/re-generate on suspected leak (M1: regenerate link exists for this).
