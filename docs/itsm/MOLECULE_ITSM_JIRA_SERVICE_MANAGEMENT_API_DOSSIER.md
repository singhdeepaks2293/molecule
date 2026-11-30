# Molecule ITSM — Jira Service Management API Dossier

| Field | Value |
|---|---|
| Platform | Jira Service Management Cloud (Atlassian) — on the Jira Cloud platform |
| Track | B1 — external ITSM API research, platform 3 of 4 |
| Review date | 2026-12-01 |
| Researcher | Track B1 subagent (read-only web research) |
| Status | **Research complete for the JSM Cloud REST API + Jira Cloud Platform API v3 core; PARTIALLY INCOMPLETE** for Assets/CMDB detail, Data Center specifics, and SLA-config APIs — see §19. No tenant test performed; nothing was verified against a live Atlassian site. |
| API versions reviewed | Jira Service Management Cloud REST API (`/rest/servicedeskapi/`, unversioned per-resource); Jira Cloud Platform REST API **v3** (`/rest/api/3/`); OAuth 2.0 (3LO) scopes page last updated **2026-11-29** (per developer.atlassian.com). |

> **Reading rule.** Claims carry a source URL, access date (2026-12-01) and confidence. **Verified** = read on an official Atlassian page during this review. **Corroborated** = consistent across official docs and independent sources. **Unverified / INCOMPLETE** = not found on an official page in this review. Endpoints marked "verified" were read verbatim from the sources below.
>
> **Key structural fact:** JSM Cloud has **two** REST APIs that must be used together. The **JSM API** (`/rest/servicedeskapi/`) is the customer-request view (service desks, request types, requests, approvals, SLA, customers, organisations). The **Jira platform API v3** (`/rest/api/3/`) is the issue view (issues, JQL search, fields, transitions, comments, attachments, worklogs, users, projects, workflows, webhooks). A "request" in JSM *is* a Jira issue; the two APIs address the same record through different shapes.

## 1. Vendor / product / deployment

- **Vendor:** Atlassian. **Product:** Jira Service Management Cloud, built on the Jira Cloud platform. Each customer site is `https://<site>.atlassian.net` with a `cloudId` for OAuth-routed calls.
- **Deployment models:**
  - **Cloud (primary for this dossier):** `/rest/servicedeskapi/` + `/rest/api/3/`; auth via OAuth 2.0 (3LO), Forge/Connect scopes, or API-token Basic auth.
  - **Data Center (self-hosted):** JSM REST API exists but is versioned with the product (e.g. JSM 5.17 referenced in secondary sources); platform API is **v2** (`/rest/api/2/`) with wiki-markup rich text, and auth uses **personal access tokens**. Data Center specifics were **not** verified on an official page in this review — see §19. The adapter should treat Cloud as v1 scope and Data Center as a separate, later verification.
- **Editions:** JSM Cloud is licensed per agent; customers are free (unlicensed portal users). **Assets (CMDB)** requires a JSM Premium/Enterprise plan (or was a separate add-on historically) — see §15. SLA/approvals require a JSM subscription (they are not in plain Jira Software).
- **Service-desk types (verified, J1):** Public (sign-up), Open (any system user), Closed (associated users only). This gates who can raise requests and therefore what the adapter can do as a given identity.

## 2. Official source links (all accessed 2026-12-01)

| # | Source | URL |
|---|---|---|
| J1 | JSM Cloud REST API — intro | https://developer.atlassian.com/cloud/jira/service-desk/rest/intro/ |
| J2 | JSM Cloud REST API — Request API group | https://developer.atlassian.com/cloud/jira/service-desk/rest/api-group-request/ |
| J3 | Jira Cloud Platform REST API v3 — reference index | https://developer.atlassian.com/cloud/jira/platform/rest/v3/ (task-supplied; index body **not** re-fetched — see §19) |
| J4 | JSM scopes for OAuth 2.0 (3LO) and Forge apps (last updated 2026-11-29) | https://developer.atlassian.com/cloud/jira/service-desk/scopes-for-oauth-2-3LO-and-forge-apps/ (via search result) |
| J5 | OAuth 2.0 (3LO) apps | https://developer.atlassian.com/cloud/confluence/oauth-2-3lo-apps/ (via search result; Jira 3LO flow described there) |
| J6 | Jira Cloud webhooks | https://developer.atlassian.com/cloud/jira/software/webhooks/ (via search result) |
| J7 | Jira Cloud platform — rate limiting / cost budgets (developer docs) | No single official URL captured verbatim in this review — see §10/§19 (INCOMPLETE) |

Secondary (corroboration only): Atlassian Python API JSM docs; Fibric JSM listing; Prismatic JSM connector docs (scope list); Nucleus Jira Cloud prerequisites (scope list incl. Assets); OpenCode Jira API skill (search migration, webhooks, rate limits); Runxbuild Jira REST guide.

## 3. API version and lifecycle

- **JSM Cloud REST API:** no separate version number; it is versioned with the JSM Cloud service itself (continuously deployed). Resources live under `/rest/servicedeskapi/<resource>`. **Verified (J1).** Some methods are **experimental** and require the `X-ExperimentalApi: opt-in` header; without it they return **412**. Experimental methods "may change without notice". **Verified (J1).** The adapter must record which operations it uses are experimental and pin behaviour accordingly.
- **Jira Cloud Platform API v3:** current version is **v3**; v2 is deprecated for Cloud. v3 differs from v2 in one material way: rich-text fields (`description`, comment `body`, textarea custom fields) use **Atlassian Document Format (ADF)** JSON, not strings/wiki markup. **Corroborated** (multiple secondary sources + Atlassian docs generally; the v3 index J3 was not re-fetched, so this is corroborated, not strictly verified in this review).
- **Search migration (breaking, recent):** the legacy `GET/POST /rest/api/3/search` (offset `startAt`, `total`) was **deprecated and fully shut down through October 2025**. The replacement is **`POST /rest/api/3/search/jql`** with token pagination (`nextPageToken`), no `total`, `fields` defaulting to `id` only, and `maxResults` default 50. **Corroborated by multiple secondary sources (OpenCode, Kurry, Runxbuild) — the official v3 search page was not re-fetched, so treat as corroborated; tenant test (F5) must confirm.** Any adapter code written against the old `/search` will fail. `POST /rest/api/3/search/approximate-count` gives a count for the same JQL.
- **Createmeta migration:** the old all-in-one `GET /rest/api/3/issue/createmeta` is deprecated; use `GET /rest/api/3/issue/createmeta/{projectIdOrKey}/issuetypes` and `…/issuetypes/{issueTypeId}`. **Corroborated.**
- **Lifecycle:** Atlassian announces deprecations on developer.atlassian.com with removal windows; the adapter should subscribe to the Jira Cloud changelog. No fixed support calendar was verified (INCOMPLETE).

## 4. Authentication and scopes

| Method | Verified? | Notes |
|---|---|---|
| OAuth 2.0 (3LO) — authorization-code grants | Yes (J1, J5) | **Recommended for integrations that are not Forge/Connect apps.** URIs: `https://api.atlassian.com/ex/jira/<cloudId>/rest/servicedeskapi/<resource>`. Requires a developer-console app; token URL `https://auth.atlassian.com/oauth/token`; authorize URL `https://auth.atlassian.com/authorize?audience=api.atlassian.com&prompt=consent`. |
| Forge apps | Yes (J1) | REST scopes; URIs `https://<site-url>/rest/servicedeskapi/<resource>`. |
| Connect apps | Yes (J1) | JWT built into Connect libraries; scopes or user impersonation. |
| Basic auth (email + API token) | Yes (J1) | For personal scripts/bots/ad-hoc calls. URIs `https://<site-url>/rest/servicedeskapi/<resource>`. **Not for distributable apps** — Atlassian policy: apps that collect API tokens or instruct customers to create individual 3LO apps do not comply with cloud-app security requirements (J5). |
| API token | Corroborated | Created per Atlassian account; password auth stopped working for Cloud in 2019. |

- **Scopes are the authorisation model** (unlike ServiceNow/BMC role-only models), **and** JSM permissions also apply — "Jira Service Management permissions also control access to data and aren't overridden by scopes" (J4). Both layers must pass.
- **Classic scopes (verified, J4):** Atlassian recommends classic scopes where available.
  - `read:servicedesk-request` — view request data incl. approvals, attachments, comments, participants, status/transitions; read service desks + request types.
  - `write:servicedesk-request` — create/edit requests incl. comments, attachments, approve, share, subscribe, transition.
  - `manage:servicedesk-customer` — manage customers and organisations.
  - `read:jira-work` — view issue data, search, attachments, worklogs. `write:jira-work` — create/manage issues.
  - `read:jira-user` — view user profiles (incl. email addresses, avatars).
  - `manage:jira-project`, `manage:jira-configuration`, `manage:jira-webhook` (webhooks — corroborated).
- **Granular scopes (verified in outline, J4):** use only when classic scopes cannot be used — e.g. `read:request:jira-service-management`, `read:customer:jira-service-management`, `read:organization:jira-service-management`, `read:servicedesk:jira-service-management`, `read:cmdb-object:jira` (Assets objects), `read:cmdb-schema:jira`, `read:cmdb-type:jira`, `read:cmdb-attribute:jira` (full granular Assets list per Prismatic/Nucleus — **corroborated**, full official list not fetched).
- **Minimum scope set for a Molecule adapter (recommendation):** `read:servicedesk-request`, `write:servicedesk-request`, `manage:servicedesk-customer` (only if customer/org sync is in scope), `read:jira-work`, `write:jira-work`, `read:jira-user`, `offline_access` (refresh), plus `read:cmdb-object:jira` (and schema/type/attribute reads) only if Assets is in scope. Exact set to be confirmed by fixture F2.
- **Token/identity notes:** users are identified by opaque `accountId`, not username (privacy). `GET /rest/api/3/myself` returns the caller's `accountId` (corroborated). Email addresses are only visible with `read:jira-user` and the user's privacy settings.
- **cloudId discovery:** for 3LO calls, the `cloudId` comes from the accessible-resources endpoint after auth (corroborated).

## 5. Endpoint inventory — verified endpoints only

### 5.1 JSM Cloud REST API (`/rest/servicedeskapi/`) — VERIFIED (J1, J2)

Base (Forge/Connect/Basic): `https://<site-url>/rest/servicedeskapi/`; (3LO): `https://api.atlassian.com/ex/jira/<cloudId>/rest/servicedeskapi/`.

| Method | Path | Purpose | Scope (classic) |
|---|---|---|---|
| GET | `/request` | List customer requests for the calling user (chronological by latest activity; supports `searchTerm`, `requestOwnership`, `requestStatus`, `approvalStatus`, `organizationId`, `serviceDeskId`, `requestTypeId`, `expand`, `start`, `limit`) | `read:servicedesk-request` |
| GET | `/request/{issueIdOrKey}` | Get one customer request | `read:servicedesk-request` |
| POST | `/request` | Create a customer request | `write:servicedesk-request` |
| POST | `/request/validate` | Validate a create payload (corroborated — in J2 group; **not** re-read in full) | `write:servicedesk-request` |
| GET | `/request/{issueIdOrKey}/status` | Get request status | `read:servicedesk-request` |
| GET/POST | `/request/{issueIdOrKey}/comment` | List / add a comment (`public` flag: customer-visible vs internal) | read / write `servicedesk-request` |
| GET | `/request/{issueIdOrKey}/comment/{commentId}` etc. | Comment detail (group listing; detail not re-read) | read |
| GET | `/request/{issueIdOrKey}/sla` | SLA info for a request (agent only) | `read:servicedesk-request` |
| GET | `/request/{issueIdOrKey}/sla/{slaMetricId}` | One SLA metric | `read:servicedesk-request` |
| GET | `/request/{issueIdOrKey}/approval` | List approvals on a request | `read:servicedesk-request` |
| GET | `/request/{issueIdOrKey}/approval/{approvalId}` | One approval | `read:servicedesk-request` |
| POST | `/request/{issueIdOrKey}/approval/{approvalId}` | Answer a pending approval (`decision`: approve/decline) | `write:servicedesk-request` |
| GET/POST | `/request/{issueIdOrKey}/transition` | List available transitions / perform a transition | read / write `servicedesk-request` |
| GET/POST/DELETE | `/request/{issueIdOrKey}/participant` | List / add / remove participants | read / write |
| POST/DELETE | `/request/{issueIdOrKey}/subscription` (subscribe/unsubscribe) | Watch a request | write |
| GET | `/servicedesk` | List service desks | `read:servicedesk-request` |
| GET | `/servicedesk/{serviceDeskId}` | One service desk (also accepts project key / `projectKey:` / `projectId:` / `serviceDeskId:` identifiers — verified J1) | read |
| GET | `/servicedesk/{serviceDeskId}/requesttype` | Request types for a desk | read |
| GET | `/servicedesk/{serviceDeskId}/requesttype/{requestTypeId}` | One request type | read |
| GET | `/servicedesk/{serviceDeskId}/requesttype/{requestTypeId}/field` | Request-type fields (create form) | read |
| GET | `/servicedesk/{serviceDeskId}/queue` | Queues for a desk | read |
| GET | `/servicedesk/{serviceDeskId}/queue/{queueId}/issue` | Issues in a queue | read |
| GET/POST | `/servicedesk/{serviceDeskId}/queue` (create queue) | Queue management (existence in group; detail not re-read) | — |
| GET | `/organization` (+ `/{organizationId}`, `/…/user`, `/…/servicedesk`) | Organisations, members, desks | `manage:servicedesk-customer` (read orgs) |
| GET/POST/DELETE | `/customer` (+ `/{accountId}`) | Customers (create is **experimental** — requires `X-ExperimentalApi: opt-in`) | `manage:servicedesk-customer` |
| GET | `/request/{issueIdOrKey}/attachment` (+ `/{attachmentId}`) | Attachments on a request | read |
| GET | `/servicedesk/{serviceDeskId}/sla/metrics` | SLA metric configuration for a desk (agent/internal endpoint — **corroborated** via Python API docs; treat as Supported but not tested) | — |

Notes: J2 is a 4,627-line reference; the table above lists the operations confirmed present in the group. A handful of group members (validate, queue-create, SLA-metrics) are marked corroborated where the full operation text was not re-read. The full J2 page should be re-read operation-by-operation during adapter build (see §19).

### 5.2 Jira Cloud Platform API v3 (`/rest/api/3/`) — CORROBORATED (J3 index not re-fetched)

The following are the standard v3 paths, consistent across the official v3 reference, the Python API docs, and multiple secondary sources. They are **corroborated, not verified in this review** (J3 body not fetched). Tenant test F5–F8 must confirm each before the adapter depends on it.

| Method | Path | Purpose |
|---|---|---|
| POST | `/rest/api/3/issue` | Create an issue |
| GET | `/rest/api/3/issue/{idOrKey}` (`?fields=`, `?expand=`) | Get an issue |
| PUT | `/rest/api/3/issue/{idOrKey}` | Edit an issue |
| DELETE | `/rest/api/3/issue/{idOrKey}` | Delete an issue |
| POST | `/rest/api/3/search/jql` | JQL search (token pagination; replaces legacy `/search`) |
| POST | `/rest/api/3/search/approximate-count` | Count for a JQL |
| GET | `/rest/api/3/issue/createmeta/{projectIdOrKey}/issuetypes[/{issueTypeId}]` | Create metadata (required + custom fields per issue type) |
| GET | `/rest/api/3/issue/{idOrKey}/editmeta` | Edit metadata |
| GET/POST | `/rest/api/3/issue/{idOrKey}/transitions` | List / perform workflow transitions |
| GET/POST | `/rest/api/3/issue/{idOrKey}/comment` (+ `PUT/DELETE …/comment/{id}`) | Comments (ADF bodies) |
| POST | `/rest/api/3/issue/{idOrKey}/attachments` (multipart, `X-Atlassian-Token: no-check`) | Upload attachment |
| GET | `/rest/api/3/issue/{idOrKey}` / attachment content URLs | Download attachment content |
| GET/POST | `/rest/api/3/issue/{idOrKey}/worklog` | Worklogs |
| GET | `/rest/api/3/field` (+ `/field/search`) | All fields incl. custom fields |
| GET | `/rest/api/3/project`, `/rest/api/3/project/{key}` | Projects |
| GET | `/rest/api/3/user/search`, `/rest/api/3/user` | User lookup (by `accountId`/query) |
| GET | `/rest/api/3/myself` | Current user |
| GET | `/rest/api/3/issue/{idOrKey}/changelog` | Change history (incremental-sync aid) |
| GET/POST/DELETE | `/rest/api/3/webhook` (+ `PUT /rest/api/3/webhook/refresh`) | Dynamic webhooks (OAuth/Connect only; expire ~30 days) |
| POST | `/rest/api/3/issue/bulkfetch` | Bulk fetch |
| GET | `/rest/api/3/issuetype`, `/rest/api/3/priority`, `/rest/api/3/status` | Metadata lists |

### 5.3 Assets / CMDB (JSM Assets) — NOT VERIFIED in this review

- Assets is the JSM CMDB: object schemas, object types, attributes, objects, references. OAuth scopes `read:cmdb-object:jira` / `write:cmdb-object:jira` / `delete:cmdb-object:jira`, `read:cmdb-schema:jira`, `read:cmdb-type:jira`, `read:cmdb-attribute:jira` exist (corroborated via Prismatic/Nucleus scope lists). The Assets REST API base (`/rest/assets/…` or `/rest/api/3/assets/…` — path **not confirmed**) and its endpoint inventory were **not** verified on an official page in this review. **State: Unknown — do not quote Assets paths from this dossier.** Assets requires a qualifying JSM plan (Premium/Enterprise per Atlassian's edition pages — corroborated, not verified here).

### 5.4 Knowledge (Confluence-backed)

- JSM knowledge is Confluence-backed; there is no knowledge endpoint inside the JSM REST API verified in this review. Confluence REST API is a separate product API, out of scope for this dossier. State: **Unknown / out of scope** — a knowledge capability would need a separate Confluence dossier.

## 6. Object and field schemas

- **Request (JSM shape, verified J2):** `issueId`, `issueKey` (e.g. `HELPDESK-1`), `requestTypeId`, `serviceDeskId`, `summary`, `reporter` (account object: `accountId`, `emailAddress`, `displayName`, `active`, `timeZone`), `requestFieldValues[]` (`fieldId`, `label`, `value`, `renderedValue`), `currentStatus` (`status`, `statusCategory` — `NEW`/`INDETERMINATE`/`DONE`, `statusDate`), `_links` (jiraRest, web, agent, self), `_expands` (participant, status, sla, requestType, serviceDesk, attachment, action, comment). Dates carry `epochMillis`, `friendly`, `iso8601`, `jira` forms. **Verified (J2 example).**
- **Issue (platform shape):** `key`, `fields` map (summary, status, assignee, reporter, priority, issuetype, created, updated, custom fields as `customfield_NNNNN`), `changelog`. Custom fields appear as `customfield_<id>`; their meaning comes from `GET /rest/api/3/field`. **Corroborated.**
- **ADF:** v3 rich text (`description`, comment `body`, textarea custom fields) must be ADF JSON, not a string. Sending a plain string is a 400. **Corroborated.**
- **Field input formats (verified, J1):** summary (single-line string), description (multi-line), components (by `name`), duedate (`YYYY-MM-DD`), labels (string array), checkbox/date-picker/datetime-picker/labels/number/radio custom fields with per-type shapes (by `value` or `id`, ISO-8601 datetimes).
- **Request-type fields:** each request type declares its fields (`GET …/requesttype/{id}/field`); create payloads use `requestFieldValues` with those `fieldId`s. The same underlying issue may require different fields per request type — discover per type, never hard-code.
- **No fixed schema contract:** custom fields, request types, statuses, and SLA metrics are per-site. The adapter must discover per site (§7).

## 7. Custom-field discovery

- **Verified/ corroborated mechanisms:**
  1. `GET /rest/api/3/field` — all fields incl. custom (`custom: true`, `id: customfield_NNNNN`, `name`, `schema` with type). **Corroborated.**
  2. `GET /rest/api/3/issue/createmeta/{project}/issuetypes/{issueTypeId}` — required/allowed fields per issue type. **Corroborated.**
  3. `GET /rest/servicedeskapi/servicedesk/{id}/requesttype/{id}/field` — request-type form fields. **Verified as an operation in the J2 group (detail not re-read).**
  4. `GET /rest/api/3/issue/{key}/editmeta` — editable fields for an existing issue. **Corroborated.**
- **Implication:** the adapter resolves field names → IDs per site at connect time and preserves unknown `customfield_*` values verbatim in the raw payload.

## 8. Workflow and approval model

- **Workflow (verified in structure):** JSM requests move through the underlying Jira workflow. Available transitions are **discoverable**: `GET /rest/servicedeskapi/request/{key}/transition` (JSM view) or `GET /rest/api/3/issue/{key}/transitions` (platform view); perform with POST carrying the transition `id`. **Transition IDs differ per workflow — always look them up, never hard-code.** (Corroborated; the JSM transition operations are in the J2 group.)
- **Status model:** `currentStatus.status` (display name) + `statusCategory` (NEW / INDETERMINATE / DONE). Categories are stable; display names are per-site.
- **Approvals (verified operations, J2 group):** `GET …/approval` (list), `GET …/approval/{approvalId}` (one), `POST …/approval/{approvalId}` with a decision to answer. Approvers, pending/final state, and decision values come from the approval object. **The exact decision payload shape (`{"decision": "approve"}` vs alternatives) was not re-read in full — tenant test F9 must confirm.** Approval configuration (who approves, when) is admin UI, not API.
- **SLA (verified operations):** `GET …/sla` (agent only) and `GET …/sla/{slaMetricId}` return metric state (goal, elapsed, breach state). SLA *configuration* (metrics, goals, calendars) is admin UI; the metric-config endpoint is corroborated only (§5.1). SLA JQL functions exist (`breached()`, `completed()`, `paused()`, `approved()`, `approver()`, `myApproval()`, `myPendingApproval()`) for search — verified via Atlassian Support JQL docs (search result).
- **Queues:** agents triage via queues (`GET …/queue`, `GET …/queue/{id}/issue`). Queues are JQL-backed; the adapter can read them but queue *definition* is admin UI.

## 9. Webhooks and polling

- **Webhooks — VERIFIED as a capability (J6 + J1):** Jira Cloud supports webhooks (user-defined HTTPS callbacks) so a remote app need not poll. Two kinds:
  - **Admin webhooks:** created in Jira Administration or via `POST /rest/webhooks/1.0/webhook`; JQL filter optional; a secret enables `X-Hub-Signature: sha256=<HMAC>` verification. Require Jira admin permission.
  - **Dynamic webhooks:** registered via `POST /rest/api/3/webhook` (OAuth/Connect apps only; **not** available to Basic-auth/API-token integrations); **expire after 30 days** — refresh with `PUT /rest/api/3/webhook/refresh` on a schedule. Filtered by JQL.
- **Events (verified, J6):** issue created/updated/deleted, comment created/updated/deleted, and others (full list in J6 — not re-read in full). Payloads carry the issue/comment; the receiver fetches full state afterwards.
- **Retry policy (verified, J6):** on failure (408/409/425/429/5xx) Jira retries **up to 5 times** with randomised back-off of 5–15 minutes between attempts; dedupe on `X-Atlassian-Webhook-Identifier` (stable across retries; `X-Atlassian-Webhook-Retry` carries the count). After 30 minutes without success, delivery drops to one attempt per webhook until a success is recorded. Failed webhooks are retrievable via "Get failed webhooks".
- **Receiver duties (verified, J6):** respond 2xx fast, process asynchronously, expect traffic spikes on bulk operations.
- **Polling fallback:** JQL search (`POST /rest/api/3/search/jql`, `updated >= "<ts>" ORDER BY updated ASC`, `nextPageToken`) or JSM `GET /request` ordered by latest activity; `GET …/issue/{key}/changelog` for per-issue history. **Polling shape corroborated; webhook mechanics verified.**
- **Molecule fit (note):** Molecule is local-first; a webhook receiver needs a reachable HTTPS endpoint, which a purely local Electron app does not have. Webhooks are therefore a **deployment-dependent** capability (usable only where the user exposes a receiver), while polling works everywhere. This is an architecture decision, not a vendor limitation — see §20.

## 10. Pagination and rate limits

- **JSM API pagination (verified, J1):** `start` / `limit` / `size` / `isLastPage` envelope with `values[]`; `_links.next` / `prev` URLs. Per-method maximum limits are "an implementation detail and may be changed" — request more than the max and the page is capped (detectable when `size < limit` and `isLastPage: false`). **Verified (J1).**
- **Platform v3 search pagination (corroborated):** `nextPageToken` (opaque), `maxResults` default 50, cap typically 100; no `total` (use `approximate-count`).
- **Rate limits (corroborated; official numbers NOT verified):** Atlassian meters by **cost budgets** (points per call by complexity), not a fixed request count, with separate per-second burst limits and per-issue write limits (reported: 20 writes per issue per 2 s, 100 per 30 s — secondary only). Budgets differ by auth type (user / app / app+user / anonymous). Exact limits are **not published** ("computation logic evolves continuously"). On 429, Atlassian returns `Retry-After`, `X-RateLimit-Reset`, `X-RateLimit-NearLimit` (<20% budget left), and (per recent secondary sources) `RateLimit-Reason`; OAuth/Connect/Forge apps also have points-based hourly quotas (reported enforced since 2026-03-02 — **unverified**). Recommended concurrency: 5 simultaneous (browser), 10 (backend) — secondary only. **The adapter must implement 429 + `Retry-After` + exponential back-off with jitter, and must never assume a numeric quota.**
- **Official rate-limit page (J7) not captured:** the exact Atlassian "rate limiting" doc URL was not verified in this review (INCOMPLETE).

## 11. Attachments / comments / worklogs

- **Attachments (verified in outline, J1/J2):** JSM `GET …/request/{key}/attachment` lists request attachments; platform `POST /rest/api/3/issue/{key}/attachments` uploads multipart with mandatory `X-Atlassian-Token: no-check` header (else XSRF-blocked). Download via the attachment `content` URL. **Upload path corroborated; list path verified in the J2 group.**
- **Comments (verified operations):** JSM `GET/POST …/request/{key}/comment` with a `public` flag separating customer-visible from internal comments — **this is the JSM-native public/internal split and is verified as a parameter**. Platform comments use ADF bodies. Comment *editing/deletion* via platform API (corroborated).
- **Worklogs (corroborated):** platform `GET/POST /rest/api/3/issue/{key}/worklog` (+ per-worklog PUT/DELETE). No worklog operation exists in the JSM API itself; use the platform API. Time-tracking fields (`timeestimate`, `timespent`) are issue fields. **Tenant test F8 must confirm.**

## 12. Error taxonomy and retry rules

- **Verified (J1) — JSM API status codes:** 200 (GET/PUT success), 201 (created), 204 (actioned-or-already-so, e.g. removing a non-member returns 204), 400 (invalid request), 401 (not logged in — re-login and retry), 403 (no permission), 404 (path params match no object), 412 (experimental method without `X-ExperimentalApi: opt-in`). Error body: `{"errorMessage": "…", "i18nErrorMessage": {"i18nKey": "…", "parameters": []}}`. **Verified (J1).**
- **Platform v3 errors (corroborated):** same HTTP semantics plus 429 (rate limit — honour `Retry-After`), 410 (removed endpoint — notably the old `/search`, which now returns 410/400), 413 (payload too large).
- **Retry rules (recommendation):** 429 → wait `Retry-After`, exponential back-off + jitter, cap retries, retry only idempotent calls; 401 → refresh/re-auth once; 400/403/404/412 → do not retry (fix the call); 5xx → retry GETs, re-read before retrying POST creates (no idempotency key in either API — dedupe by key/JQL re-read). 204 on a remove is success, not an error.

## 13. Required permissions

- **Two layers (verified, J4):** OAuth scopes (§4) **and** JSM/Jira permissions. Scopes never override permissions.
- **Permissions (verified in outline, J1):** "Permission to access the specified service desk" (request reads); agent-only for SLA reads; Jira admin for webhook registration; project permissions (Browse Projects, Create Issues, Edit Issues, Transition Issues, Add Comments, etc.) govern the platform API. Full permission names are in Atlassian Support "Permissions overview" (linked from J1, not fetched — INCOMPLETE).
- **Roles:** JSM distinguishes **agents** (licensed, work queues/SLA/approvals), **customers** (portal, own requests only — list responses are filtered to requests they created, were created on their behalf, or participate in; verified J2), and **admins**. An adapter acting as a customer sees a filtered world — it must authenticate as an **agent** (or admin) for full sync. **Verified (J2 response limitations).**
- **Adapter rule:** least-privilege scopes + an agent account with Browse/Create/Edit/Transition/Comment on the target projects; record the exact permission set from the tenant test.

## 14. Privacy and data residency

- **Data residency:** Atlassian Cloud sites are pinned to a region (e.g. US, EU, Australia, Germany) chosen at site creation; data stays in that region. The API exposes no residency selector; the site URL + `cloudId` *is* the boundary. Specific region list and migration behaviour were not verified in this review (INCOMPLETE — refer to Atlassian's data-residency documentation and the tenant's site settings).
- **PII:** issues/requests contain reporter/customer names, email addresses, free text. Email visibility is gated by `read:jira-user` **and** user privacy settings — the adapter must handle missing emails gracefully, not fail. `accountId` is the stable, privacy-safe identifier; never key records on email or display name.
- **Webhooks and PII:** webhook payloads contain issue data; a receiver must treat them as PII-bearing and verify `X-Hub-Signature` where a secret is configured.
- **Audit:** issue `changelog` is API-readable (corroborated); admin audit logs are a separate admin surface, not verified here.

## 15. Edition caveats

- **Assets/CMDB requires a qualifying plan** (Premium/Enterprise in current Atlassian packaging — corroborated; exact current packaging not verified). On lower plans the Assets scopes/APIs will return errors or be absent — the adapter must probe and report **Not configured** / **Permission denied** distinctly.
- **JSM vs Jira Software:** SLA, approvals, queues, request types, customers/organisations exist only with a JSM subscription. A site with Jira Software only will 404/403 those resources.
- **Data Center:** different API versions (platform v2, wiki markup), different auth (PATs), different rate limits, and a product-versioned JSM API. **Out of scope for v1; separate verification required.**
- **Experimental methods:** customer creation and other operations are experimental; they may change without notice and need the opt-in header (J1). The adapter must isolate experimental calls and fail honestly if Atlassian changes them.

## 16. Unsupported features (for Molecule's capability model)

- **No native "problem" or "change" object in JSM Cloud.** Problems/changes are modelled as **issue types / request types** per site (e.g. a "Problem" issue type in a JSM project, or a change request type with an approval). There is no `POST /problem` or `POST /change` endpoint. Mapping Molecule's problem/change model onto JSM is a **per-site configuration mapping**, not a fixed API mapping — and a site without those issue/request types cannot represent them. **Confidence: high** (no problem/change resource appears in the JSM API reference; JSM's own model is request-type-driven).
- **No catalogue-order API separate from request creation** — "ordering" a catalogue item *is* creating a request of that request type. No distinct catalog-browsing API beyond request types was verified.
- **No SLA-configuration API verified** (read-only SLA state; config is admin UI).
- **No knowledge API inside JSM** (§5.4) — Confluence is separate.
- **No delete feed** — deletions surface via webhooks (`jira:issue_deleted`) or by absence in search; no tombstone list was verified.
- **No idempotency key** in either API.
- **Dynamic webhooks unavailable to Basic-auth/API-token integrations** (OAuth/Connect only) and expire after 30 days (§9).

## 17. Test fixtures

Proposed, not executed — no tenant exists for this review.

| # | Fixture | Call | Expect |
|---|---|---|---|
| F1 | Auth — API token | `GET /rest/api/3/myself` (Basic, email+token) | 200 + `accountId` |
| F2 | Auth — 3LO scopes | Complete 3LO flow with the §4 scope set; call each API group | Record which scopes the consent screen granted; confirm `cloudId` routing |
| F3 | Service desks + request types | `GET /rest/servicedeskapi/servicedesk`, then `…/requesttype`, then `…/requesttype/{id}/field` | Desks/types/fields enumerated; required fields recorded |
| F4 | Request lifecycle | `POST /rest/servicedeskapi/request` → `GET …/request/{key}` → `POST …/comment` (public + internal) → `GET …/comment` | Request created; both comment visibilities distinct |
| F5 | Search migration | `POST /rest/api/3/search/jql` with bounded JQL, `fields`, `nextPageToken` paging; also `POST …/search/approximate-count` | Pages via token; no `total`; confirm legacy `GET /search` returns 410/400 |
| F6 | Transitions | `GET /rest/api/3/issue/{key}/transitions` → `POST` with discovered id | Status changes; confirm IDs are per-workflow |
| F7 | Approvals | `GET …/request/{key}/approval` → `POST …/approval/{id}` with decision | Confirm decision payload shape + approver rules |
| F8 | SLA + worklog | `GET …/request/{key}/sla`; `GET/POST /rest/api/3/issue/{key}/worklog` | SLA metrics returned (agent); worklog round-trips |
| F9 | Attachments | `POST /rest/api/3/issue/{key}/attachments` (multipart + `X-Atlassian-Token: no-check`) → `GET …/request/{key}/attachment` | Upload 201; listed on the request |
| F10 | Customers/orgs | `GET /rest/servicedeskapi/organization`, `…/customer` | Confirm `manage:servicedesk-customer` behaviour |
| F11 | Webhooks | `POST /rest/api/3/webhook` (3LO) with JQL filter; trigger an issue event; check receiver + `X-Atlassian-Webhook-Identifier` dedupe; wait 30 days or call refresh | Events received; refresh extends expiry |
| F12 | Rate limit | Burst calls until 429 (non-prod) | Record `Retry-After` / `X-RateLimit-*` / `RateLimit-Reason` headers |
| F13 | Customer-visibility check | Same `GET /request` as a customer identity | List filtered to own/participating requests (J2) |
| F14 | Custom-field discovery | `GET /rest/api/3/field` + createmeta for the test project | `customfield_*` map recorded; ADF body accepted for description |
| F15 | Assets probe | Attempt Assets object read with `read:cmdb-object:jira` | Record: works / 403 / 404 / plan-gated; capture exact Assets base path from the tenant's docs |
| F16 | Problem/change mapping | Inspect the site's issue/request types for Problem/Change types | Record which types exist and their workflows — or their absence |

## 18. Capability states (spec §6.2)

"Supported and verified" = verified in official documentation during this review, **not** live-tested. No capability below is live-tested.

| Capability | State | Basis |
|---|---|---|
| Incident (as JSM request / Jira issue) | Supported and verified (docs) | J2 + J1 |
| Change | Supported but not tested | §16 — no native change object; mapping is per-site issue/request type |
| Problem | Supported but not tested | §16 — same as change |
| Request (create/read/list) | Supported and verified (docs) | J2 |
| Tasks (sub-tasks / issue links / child issues) | Supported but not tested | Platform API sub-task/issue-link operations — corroborated only |
| CMDB / CI (Assets) | Unknown | §5.3 — scopes exist; API paths unverified |
| Catalog (request types as catalogue) | Supported and verified (docs) | J2 — request types enumerated |
| Knowledge | Unknown | §5.4 — Confluence separate |
| SLA (read state) | Supported and verified (docs) | J2 — `…/sla` operations |
| SLA (configure) | Unsupported | §8 — admin UI only (as far as verified) |
| User / group lookup | Supported and verified (docs) | J1/J2 (myself/user search corroborated for platform) |
| Comments / work notes (public + internal) | Supported and verified (docs) | J2 comment ops; worklogs corroborated (§11) |
| Attachments | Supported and verified (docs) | J1/J2 (list verified; upload corroborated) |
| Relationships (issue links, participants) | Supported but not tested | Participants verified (J2); issue links corroborated |
| Workflow transitions (enumerate + execute) | Supported and verified (docs) | J2 transition ops + J1 |
| Approvals (list + answer) | Supported and verified (docs) | J2 approval ops (decision payload shape to confirm, F7) |
| Custom schema discovery | Supported and verified (docs) | §7 (field + createmeta + request-type fields) |
| Webhooks (admin + dynamic) | Supported and verified (docs) | J6 |
| Incremental polling (JQL `updated >=`, changelog) | Supported but not tested | §9 — search migration corroborated, not re-verified officially |
| Delete detection | Unknown | §16 — webhook event only; no feed verified |

## 19. Confidence and tenant-test requirements

- **Overall confidence: HIGH for the JSM Cloud REST API request/approval/SLA/comment/transition surface (J1/J2 read in full); MEDIUM for the platform v3 surface (J3 index not re-fetched — paths corroborated, including the breaking search migration); LOW for Assets/CMDB, Data Center, SLA configuration, and numeric rate limits.**
- **What could not be verified (INCOMPLETE):**
  1. Jira Cloud Platform API v3 reference index (J3) body — v3 paths in §5.2 are corroborated, not re-verified.
  2. Full J2 operation list — a few group members (validate, queue-create, SLA-metrics) were not re-read in full.
  3. Assets REST API base path and endpoint inventory (J5.3) — the largest gap in this dossier.
  4. Official rate-limit documentation page (J7) — no authoritative URL captured.
  5. Data Center API (platform v2, JSM product-versioned API, PAT auth) — entirely unverified.
  6. Exact approval-decision payload values; exact webhook event catalogue (J6 not re-read in full); queue-definition APIs.
  7. Data-residency region list; current Assets plan packaging; permission-name catalogue (Atlassian Support pages linked from J1, not fetched).
  8. All §17 fixtures unexecuted (no tenant).
- **Tenant-test requirements (minimum):** a non-production JSM Cloud site (record plan: Standard/Premium/Enterprise); an agent account; a 3LO app with the §4 scope set (or API token for the read-only fixtures); fixtures F1–F16 executed with outputs pasted into the test record; the search-migration behaviour confirmed (F5); the Assets probe outcome recorded (F15); the problem/change type mapping recorded (F16); webhook viability for Molecule's deployment model decided in writing (§20).

## 20. Verified facts / assumptions / recommendations / unresolved decisions

- **Verified facts:** two-API structure + base URLs per auth type (J1); JSM pagination envelope + per-method caps (J1); experimental-header + 412 rule (J1); JSM status-code taxonomy + error body (J1); request object shape incl. `_expands`, `currentStatus`, `requestFieldValues` (J2); service-desk identifier aliases (J1); scopes incl. classic-vs-granular + "scopes don't override permissions" (J4); webhook retry/dedupe mechanics (J6); customer-visibility filtering on `GET /request` (J2); field input formats (J1).
- **Assumptions (flagged):** v3 paths and the search-migration details (corroborated, J3 unfetched); Assets scopes/paths; rate-limit numbers; per-issue write limits; 3LO token/authorize URLs (from Prismatic, corroborated).
- **Recommendations:** build on the **JSM API for request-shaped work** and the **platform v3 API for issue-shaped work** (search, fields, transitions, worklogs, changelog); always discover transitions/fields per site; use ADF for rich text; page JQL search by `nextPageToken`; prefer polling as the default sync (webhooks only where a reachable receiver exists); authenticate as an agent, never as a customer, for sync.
- **Unresolved decisions (for parent/coordinator):** whether Molecule ships a webhook receiver at all given the local-first deployment (polling-only v1 is the honest default); whether problem/change are represented via per-site issue-type mapping in v1 or marked `Unsupported` until a site mapping exists; whether Assets is in scope for v1 given the unverified API and plan-gating; whether Data Center is ever in scope.

## 21. Implications for adapter design (short)

- **Transport:** site URL + `cloudId` routing for 3LO; Bearer (3LO) or Basic (API token, dev/test only); `X-ExperimentalApi: opt-in` only for the experimental calls the adapter knowingly uses; `X-Atlassian-Token: no-check` on multipart uploads.
- **Sync:** default to JQL polling (`updated >=` watermark + `nextPageToken`, overlap + dedupe on `key` + `updated`); optional webhook receiver only where deployable, with `X-Atlassian-Webhook-Identifier` dedupe, 30-day dynamic-webhook refresh, and fast-2xx + async processing; deletions via webhook event or re-list diff — never infer from a single absent page.
- **Schema:** per-site discovery (fields, createmeta, request-type fields); `accountId` as the user key; preserve unknown `customfield_*` values; ADF for rich text, with a plain-text→ADF conversion that is explicit and lossless for the text the adapter itself writes.
- **Writes:** transitions by discovered ID; approvals by discovered approval ID with the tenant-confirmed decision payload; comments with explicit `public` flag (default internal — never leak an internal note to a customer by default); never fake a transition or approval.
- **Errors:** map 412 to "experimental method not opted-in / changed"; 429 via `Retry-After` + back-off; 204 on remove = success; 404 on a scoped resource = missing-or-no-access (report distinctly).
- **Secrets:** OAuth tokens (with `offline_access` refresh) or API tokens in the OS credential store via the Rust engine; never in SQLite plaintext, never logged; re-auth on 401 once, then surface.
