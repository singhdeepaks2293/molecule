# Molecule ITSM Adapter Dossier — Freshservice

- **Platform:** Freshservice (Freshworks) — Service Desk API v2
- **Track:** B2 (external ITSM API research, platforms 5–8)
- **Review date:** 2026-12-01
- **Reviewer role:** Research only — no code, no tenant testing performed
- **Overall confidence:** HIGH (official API index fully read; rate limits corroborated by
  multiple independent sources citing the official docs)
- **API version reviewed:** v2 (current). v1 deprecated May 2023.

> Conventions: **Verified** = read in an official Freshworks document on 2026-12-01.
> **Secondary** = reported by a non-Freshworks source; corroboration only. **Unknown** = not
> found in any source read; resolve by tenant test. No endpoint in this dossier is invented.

## 1. Vendor / product / deployment

- **Vendor:** Freshworks. **Product:** Freshservice — cloud ITSM (SaaS only; no on-premise).
- **Flavours (verified, official support article):** Freshservice (ITSM), Freshservice for
  Business Teams / FSBT (HR/Finance/Facilities workspaces), Freshservice IT Asset Management
  (ITAM), Freshservice for MSPs (multi-client; "Workspace" = "Client", "Requester" =
  "Contact", underlying attribute remains `workspace_id`).
- **Deployment:** multi-tenant SaaS; the tenant is addressed by subdomain
  (`{domain}.freshservice.com`) with regional variants (see §14).

## 2. Official source links (all accessed 2026-12-01)

| # | Source | URL |
|---|--------|-----|
| 1 | API documentation portal v2 (official — full index read) | https://api.freshservice.com/v2/ |
| 2 | Working with APIs in Freshservice (official support) | https://support.freshservice.com/support/solutions/articles/50000012704-working-with-apis-in-freshservice |

The official portal is a single-page index: its section bodies (Introduction, Authentication,
Rate limit, Errors, Pagination, Best Practices) are listed but their prose was not returned
by the text fetch, so claims about those sections are corroborated from secondary sources
that quote the official docs, and are labelled as such below. The **endpoint index itself
was fully read** (all resource groups, ~1,460 lines).

Secondary sources citing the official docs: Airbyte Freshservice connector docs
(`docs.airbyte.com/integrations/sources/freshservice`), Exalate rate-limit docs
(`docs.exalate.com/docs/freshservice-rate-limits`), Truto 2026 engineering guide,
MigrateX (facts checked 1 Oct 2026 against the Freshservice API docs), Fluency manual,
Stitchflow user-management guide, Activepieces 2026 guide.

## 3. API version and lifecycle

- **Current:** v2, plain JSON over HTTPS, standard REST CRUD (verified — portal index and
  support article).
- **v1 deprecated May 2023** (secondary, Truto/MigrateX); Freshworks advised migration to v2.
  The adapter must use v2 only.
- **Lifecycle risk:** LOW. v2 is the actively documented surface; the portal lists a
  Changelog and "What's New?" section (contents not captured in this review).

## 4. Authentication and scopes

- **Method (verified — official support article says "Authenticate using your API key";
  mechanics corroborated by every secondary source):** HTTP **Basic Auth** with the agent's
  **API key as the username** and any non-empty string (conventionally `X`) as the password:
  `Authorization: Basic base64("<api_key>:X")`. The key is found under the agent's Profile
  Settings (captcha verification to reveal, per Activepieces — secondary).
- **Identity model:** the key inherits the permissions of the agent who generated it.
  Integrations should use a dedicated service-account agent key, not a human's key.
  There is no scope list: authorisation = the generating agent's role/permissions.
- **OAuth 2.0 — UNRESOLVED/CONFLICTING:** Truto states Freshservice "does not use OAuth 2.0
  for standard API access"; Activepieces states the API "requires either a profile-based API
  key or a registered OAuth 2.0 application"; Truto also notes "in some plans and regions API
  key usage may be restricted and replaced with OAuth 2.0 or Service Accounts". The official
  portal's Authentication section was not captured. **Do not assume either way** — the tenant
  test must determine which auth the target account accepts. Default assumption for the
  adapter: API-key Basic Auth.
- **Integration users (secondary, Fluency):** free integration-user slots — 5 on Starter and
  Growth, 20 on Pro and Enterprise; not available to MSP accounts. Confirm in tenant.
- **Secret handling:** the API key is a long-lived bearer-equivalent secret; store in the OS
  credential store / Rust secret store, never in logs or the renderer.

## 5. Endpoint inventory (verified — read from the official v2 index)

Base: `https://{domain}.freshservice.com/api/v2/` (regional variants in §14).

| Resource group | Verified endpoints (from official index) |
|---|---|
| Tickets (incidents + service requests in one object; `type` distinguishes) | Create / View / Filter / List / Update / Move / Delete / Delete Attachment / Restore / Create Child Ticket / List all Ticket Fields / Get Ticket Activity; Time Entries (create/view/list/update/delete); Create a Source; Service Request (create, create child, requested items view/update, add catalog item); Approvals (request, list, view, remind, cancel; approval groups create/update/list/cancel; update approval chain rule); Promote/demote major incident; Tasks (create/view/list/update/delete); CSAT response |
| Conversations (replies + notes) | Create Reply / Create Note / Update / Delete / Delete Attachment / List all |
| Problems | Create / View / List / Update / Move / Delete / Restore / List all Problem Fields; Notes; Time Entries; Tasks |
| Changes | Create / View / List / Update / List all Change Fields / Move / Delete; Approvals (list/view/remind/cancel; approval groups; update chain rule); Notes; Time Entries; Tasks |
| Releases | Create / View / Update / Move / Delete / Filter / List / Restore / View all Release Fields; Notes; Time Entries; Tasks |
| CABs | Create / List / View / Update / Delete |
| Workspace / Client | Create / View / List / Filter Primary Workspace / Filter Clients / Update / Delete / List all Client Fields |
| Approvals (global) | List all Approvals |
| Requesters / Contacts | Create / View / List / Filter / List all Fields / Update / Deactivate / Forget / Convert to Agent / Merge / Reactivate / User Assignment History |
| Users (Agents) | Create / View / List / Filter / Update / Deactivate / Forget / Reactivate / Convert to Requester / List all Agent Fields / User Assignment History |
| Agent Roles | View a Role / List all Roles |
| Agent Groups | Create / View / List / Update / Delete |
| Requester Groups | Create / View / List / Update / Delete / Add/Delete member / List members |
| Locations, Products, Vendors | Full CRUD + List (+ Filter for Locations) |
| Alerts | View / Filter / View Logs / Acknowledge / Resolve / Suppress / Unsuppress / Delete; Alert Notes CRUD |
| Assets (ITSM) | Create / View / List / Search / Filter / Update / Delete / Restore / Delete Permanently / Move; Components; Associated Requests; Associated Contracts; Relationships (bulk create, view, list account-wide, list per asset, bulk delete, list relationship types); Assignment History |
| Assets (Freshservice ITAM) | Create / View list / View / Update / Update by ID / Delete / Create-or-update custom field |
| Purchase Order | Create / List / Move / View / Update / Delete |
| Asset Types | Create / View / List / Update / Delete / List all Fields of an Asset Type |
| Software (+ models, installations, lifecycle) | Software CRUD, Licenses, Users (bulk add/view/move/list/update/remove), Installations (add/list/remove), Relationships; Software models + license keys; Software installations (incl. bulk); Software lifecycle |
| Contracts | List contract types / List fields of a contract type / View / List / Move / Create / Create with associated assets / Create with attachment / Update / Submit for approval / Approve / Reject / List associated assets / List attachments |
| Departments | Create / View / List / Filter / Update / Delete / List all Department Fields |
| Business Hours | View one / View list |
| Maintenance Windows | Create / List / View / Update / Delete |
| Projects (Legacy + NewGen) + Project Tasks | Full CRUD, Archive/Restore, Templates, Members, Associations, Notes, Attachments; Task types/fields, Priorities, Statuses, Versions, Sprints, Memberships |
| Solution (knowledge) Category / Folder / Article | Category CRUD + Restore + Permanently Delete; Folder CRUD (+ approval, sub-folders); Article CRUD, secondary-language article, create with attachment, create from external URL, search, send to approval, publish, bulk restore |
| Service Catalog | Service Item view/list/search/create (+ agent-group visibilities, shared fields)/update/delete; Service Category list; Shared fields create/update/delete/retrieve/archive/unarchive |
| Announcements, Onboarding, Offboarding, Journeys | Announcements CRUD; Onboarding/Offboarding form fields + request CRUD + tickets; Journeys configs/requests/activities |
| On-call management | Schedules, shifts, overrides, calendar events (view/export incl. .ical), who-is-oncall, escalation policies |
| Custom Objects | List / Show / Create record / List records / Update record / Delete record |
| Post-Incident Reports | Templates create/get/list/enable/set-primary/export/delete |
| SLA Policies | **View List of SLAs only** (read-only) |
| Canned Responses, Audit Logs | Folders + responses (read); Audit Logs list + export |
| Attachments | Download Attachment; Download Purchase Order and Contracts Attachment |
| Collaborate | Email (trigger for major incident, with attachment, retrieve by ID, retrieve related); Zoom (trigger meeting, retrieve related) |
| Status page | Incidents, Incident Updates, Maintenance, Maintenance Updates, Statuses, List status pages, Publishable services, Service components, Subscriber management |
| Delegation | Create / Update / View / Delete |
| Devices, Resources, Lifecycle events, Physical subtypes | Device CRUD + custom field; Cloud resource update/list/view/delete + custom field; Resource relationships list/delete; Cloud infrastructure details; Lifecycle events CRUD |

**Notes on the inventory:** endpoint *names* are verified from the official index; HTTP
methods, exact paths and request/response shapes for individual endpoints were not captured
(the portal renders them per-section and the fetch returned the index only). The standard
v2 pattern is `GET/POST/PUT/DELETE /api/v2/{resource}[/{id}]` with JSON envelopes
(`{"tickets": [...]}`, `{"conversations": [...]}` — secondary, corroborated by the MCP
client write-up). The tenant test must confirm method/path per endpoint before the adapter
calls it.
**No dedicated endpoint found for:** generic workflow transitions (status is changed via
ticket/problem/change update), SLA *policy* management beyond list, or webhook subscription
(see §9).

## 6. Object and field schemas

- **Ticket (verified in outline):** single object for incidents and service requests;
  `type` field distinguishes them (secondary, ClonePartner/Truto). Key fields per secondary
  sources quoting the docs: `subject`, `status`, `urgency`, `priority` (1–4, Low→Urgent),
  `impact` (1–3), `category`, `group_id`, `responder_id`/`agent`, `requester_id`,
  `workspace_id`, `due_by`, `fr_due_by`, `custom_fields`, `tags`, `source`, `created_at`,
  `updated_at`. **Field names beyond the index are secondary — confirm against the
  "List all Ticket Fields" endpoint in the tenant.**
- **Field discovery (verified — endpoints exist):** "List all Ticket Fields", "List all
  Problem Fields", "List all Change Fields", "List all Release Fields", "List all Agent
  Fields", "List all Requester/Contact Fields", "List all Department Fields", "List all
  Fields of an Asset Type", "List all fields of a contract type". The adapter must call
  these at connect time rather than hard-coding fields.
- **Envelopes:** list responses wrap arrays in a named key (`tickets`, `problems`, …);
  single-object responses wrap in the singular key (secondary).

## 7. Custom-field discovery

- **Supported and verified (endpoints exist):** custom fields on tickets, problems, changes,
  releases and assets (secondary, ClonePartner; the field-list endpoints above are the
  discovery mechanism). Values travel in a flat `custom_fields` JSON object (key–value) on
  the record (secondary). The ITAM asset and device/resource APIs expose an explicit
  "Create or update custom field" operation (verified in index).
- **Custom Objects API (verified in index):** fully generic custom-object records
  (list/show/create/list-records/update/delete) — the adapter can map tenant custom objects
  through this, with per-object field discovery via the records themselves.
- **Caveat (secondary):** custom-field writes are type-checked server-side; a string into a
  date/number field, or a dropdown value not in the dictionary, is rejected. The adapter
  must validate against the discovered field definitions before sending.

## 8. Workflow and approval model

- **Transitions:** no transition endpoint; lifecycle is driven by updating `status` (and
  related fields) on the ticket/problem/change/release, subject to server-side rules —
  e.g. a ticket cannot be resolved until every `required_for_closure` field is populated
  (secondary, tenant-specific MCP write-up). The adapter must surface closure-validation
  failures as field errors, not generic failures.
- **Approvals (verified — endpoints exist):** ticket/service-request approvals (request, list,
  view, remind, cancel), approval groups (create/update/list/cancel), approval-chain-rule
  update; change approvals (same set); contract approval (submit/approve/reject); solution
  article approval (send to approval, publish). CABs are a separate resource (CRUD).
  Approval *decisions* are therefore API-supported; the exact approve/reject call shape for
  ticket approvals was not captured — tenant-test.
- **Major incidents:** promote/demote endpoints verified in the index.
- **Service requests:** create + requested-items view/update + add-catalog-item endpoints
  verified in the index; the catalogue itself is the Service Catalog group (§5).

## 9. Webhooks and polling

- **Outbound webhooks (Freshservice → Molecule): supported, but NOT via a programmatic
  subscription API.** Webhooks are configured in the UI through **Workflow Automator /
  automation rules** as HTTP actions on ticket/agent/requester events (secondary: Truto,
  Stitchflow). Event names reported by Stitchflow: `ticket.created`, `ticket.updated`,
  `agent.created`, `agent.updated`, `requester.created`, `requester.updated` — secondary,
  and the full event catalogue was not verified. Molecule cannot create or manage these
  subscriptions over the REST API; a tenant admin must configure the Workflow Automator rule
  pointing at Molecule's receiver. Webhook retry behaviour for Freshservice was not verified
  (a Freshsales doc quotes 1 h then 2 days of retries — that is a *different product* and
  must not be cited for Freshservice).
- **Polling (verified mechanism):** list endpoints with `updated_since` (and `order_by` /
  `order_type`) support incremental sync (secondary, corroborated across guides; the
  `updated_since` parameter is the standard incremental-sync mechanism for tickets/changes).
  The adapter's primary change detection is polling; webhooks are an optional,
  admin-configured accelerator, never a requirement.

## 10. Pagination and rate limits

- **Pagination (secondary, consistent across all sources):** offset-based `page` (from 1) +
  `per_page`; default 30, maximum 100. No cursor. Avoid pages above 500 (official docs warn
  these are performance-intensive — secondary quoting official docs).
- **Filter-endpoint cap (secondary):** `/api/v2/tickets/filter` returns max 30 per page and
  max 10 pages (300 results); for bulk extraction use the list endpoint with
  `updated_since` windows instead.
- **List Tickets default window (secondary):** returns only tickets created in the last
  30 days by default — always pass an explicit time window for sync.
- **Rate limits (secondary, multiple independent sources quoting the official docs;
  consensus):**

  | Plan | Overall (req/min) | List All Tickets/Requesters/Assets (req/min) | Create/View/Update Ticket (req/min) |
  |---|---|---|---|
  | Starter | 100 | 40 | 50 |
  | Growth | 200 | 70 | 80 |
  | Pro | 400 | 120 | 140 |
  | Enterprise | 500 | 140 | 160 |

  Limits are **account-wide** (not per key/IP), per minute; even invalid requests count.
  Add-on packs on Pro/Enterprise raise the overall limit to 1,000 / 2,000 req/min. MSP Core
  follows Growth limits.
- **Conflict recorded:** Stitchflow's table says 50/100/200/400 overall. That conflicts with
  Airbyte, Exalate, Truto, MigrateX and Fluency (all 100/200/400/500, several explicitly
  citing the official docs as of Oct 2026). The dossier reports the consensus figures and
  flags the conflict; the tenant test must read the live `X-RateLimit-Total` header.
- **Rate-limit headers (secondary, consistent):** `X-RateLimit-Total`,
  `X-RateLimit-Remaining`, `X-RateLimit-Used-CurrentRequest`; on 429 a `Retry-After`
  header (seconds).

## 11. Attachments / comments / worklogs

- **Attachments (verified — endpoints exist; limits secondary):** create with attachment is
  supported on tickets, contracts and solution articles; delete-ticket-attachment and
  delete-conversation-attachment endpoints exist; download endpoints exist. Reported limit:
  **40 MB per ticket** (MigrateX, citing official docs — secondary). Attachment upload is
  multipart on create; the exact field name was not captured — tenant-test.
- **Comments / work notes (verified — endpoints exist):** Conversations = public replies +
  private notes on a ticket (`POST /api/v2/tickets/{id}/reply`, `/notes`, list/update/delete);
  Notes on problems/changes/releases; Alert Notes; Project-task Notes. The ticket list can
  include conversations in one call via `?include=` (secondary, Activepieces).
- **Worklogs (verified — endpoints exist):** Time Entries on tickets, problems, changes and
  releases (create/view/list/update/delete). CSAT responses are a separate ticket sub-resource.

## 12. Error taxonomy and retry rules

- **Verified signals:** HTTP status codes are the taxonomy — the portal has a dedicated
  Errors section (contents not captured). Secondary consensus: `400` bad request (e.g. wrong
  primary key — updating an asset by internal ID instead of `display_id` returns 404;
  missing required fields on update returns 400), `401` bad/unknown API key, `403`
  `access_denied` (wrong Basic-auth shape — key-as-password form returns 403 on some
  accounts; key-as-username is the accepted form), `404` unknown/deactivated resource,
  `429` with `Retry-After`.
- **Retry rules (secondary, consistent):** 429 → wait `Retry-After` seconds, then retry with
  back-off; do not retry 400/401/403/404 without fixing the request. Note the rate-limit
  budget is shared account-wide, so retries must be conservative.
- **Unknown:** the exact error-body JSON shape (portal Errors section not captured) —
  tenant-test must capture one 400/401/404/429 body each.

## 13. Required permissions

- The API key carries the generating **agent's** role/permissions; there is no separate API
  scope. Minimum viable setup: a dedicated agent (or integration user where available) with
  read on tickets/problems/changes/releases/assets/requesters/agents/groups/catalog/solutions
  and write only on the objects the adapter must mutate. Ticket create/update/delete, note
  and approval actions each require the corresponding agent permission in the tenant.
- **Tenant-test requirement:** the adapter's connection check must enumerate which resource
  groups return 403 for the configured key and report them as "Permission denied" per
  capability, not as a generic connection failure.

## 14. Privacy and data residency

- **Residency (secondary, Activepieces):** regional base URLs — US
  `https://{domain}.freshservice.com/api/v2/`, EU `https://{domain}.eu.freshservice.com/api/v2/`,
  India `https://{domain}.in.freshservice.com/api/v2/`. Sending a request to the wrong
  regional domain fails. Confirm the tenant's region before hard-coding a base URL.
- **Privacy (verified — endpoints exist):** "Forget a Requester/Contact" and "Forget an
  Agent" endpoints (GDPR erasure); "Deactivate" vs "Forget" are distinct operations.
  Audit Logs API (list + export) supports the audit trail.
- **PII note:** tickets, requesters and agents carry PII by design; sync only mapped fields.

## 15. Edition caveats

- **Plan gating (secondary, MigrateX/pricing):** problems, changes, releases and major
  incident management are Pro+; sandbox and audit logs are Enterprise. Starter/Growth
  tenants will return errors or empty results for those groups — the adapter must map that
  to "Not configured" (plan), not to a bug.
- **MSP flavour:** terminology differs (Client/Contact); some endpoints (e.g. integration
  users) are unavailable to MSP accounts.
- **FSBT flavour:** same API, workspace-scoped; `workspace_id` scoping matters on every
  ticket/requester call.

## 16. Capability states (spec §6.2)

| Capability | State | Basis |
|---|---|---|
| Incident | Supported and verified | Tickets endpoints, official index |
| Change | Supported and verified | Changes + approvals + CABs, official index |
| Problem | Supported and verified | Problems endpoints, official index |
| Request | Supported and verified | Service Request + requested items + catalog, official index |
| Tasks | Supported and verified | Task CRUD on tickets/problems/changes/releases/projects |
| CMDB / CI | Supported and verified | Assets, asset types, components, relationships, software, devices, resources |
| Catalog | Supported and verified | Service Catalog items/categories/shared fields, official index |
| Knowledge | Supported and verified | Solution categories/folders/articles incl. search + publish |
| SLA | Supported but not tested | SLA Policies list-only (read); per-ticket SLA fields not captured |
| User / group lookup | Supported and verified | Agents, requesters, agent/requester groups, roles, departments |
| Comments / work notes | Supported and verified | Conversations, notes, time entries |
| Attachments | Supported and verified | Create-with-attachment, delete, download endpoints |
| Relationships | Supported and verified | Asset relationships + associations endpoints |
| Workflow transitions | Supported but not tested | Via status update; closure validation rules are tenant-specific |
| Approvals | Supported and verified | Ticket/change/contract/solution approval endpoints |
| Custom schema discovery | Supported and verified | Per-resource "List all … Fields" endpoints + Custom Objects API |
| Webhooks | Supported but not tested | Outbound via Workflow Automator (UI-configured, no subscription API); inbound none |
| Incremental polling | Supported but not tested | `updated_since` + pagination; verify per resource in tenant |

## 17. Unsupported features (do not build)

- Programmatic webhook subscription/management (UI-only in Workflow Automator).
- v1 API usage (deprecated May 2023).
- SLA policy create/update/delete (list-only in v2).
- Assuming OAuth 2.0 works for server-to-server calls (unresolved — see §4).
- Deep pagination past page 500 and filter queries past 300 results (documented caps).

## 18. Test fixtures (from documentation — no live data)

- Base URL pattern: `https://{domain}.freshservice.com/api/v2/tickets`
- Auth header: `Authorization: Basic base64("<api_key>:X")`
- Pagination: `GET /api/v2/tickets?page=1&per_page=100&updated_since=2026-11-01T00:00:00Z`
- Rate-limit headers to assert in tenant test: `X-RateLimit-Total`, `X-RateLimit-Remaining`,
  `X-RateLimit-Used-CurrentRequest`, `Retry-After` on 429.
- Filter cap to assert: `/api/v2/tickets/filter` ≤ 30/page, ≤ 10 pages.

## 19. Confidence and tenant-test requirements

- **Confidence: HIGH** for the endpoint inventory, auth shape, pagination model and rate
  limits (consensus); **MEDIUM** for per-endpoint method/path/shape and the OAuth question,
  because the portal's prose sections were not captured in the text fetch.
- **Tenant tests required before the adapter claims completeness:**
  1. Confirm auth form accepted (key-as-username vs key-as-password) and whether OAuth or
     service accounts are enforced on the target plan/region.
  2. Confirm region/base URL; confirm `X-RateLimit-Total` matches the plan table.
  3. Capture one success + one 400/401/403/404/429 body per core resource to pin the error
     envelope.
  4. Verify `updated_since` incremental behaviour per resource (tickets, problems, changes,
     assets, solutions) and the 30-day default window on list-tickets.
  5. Verify ticket `type` values, `required_for_closure` behaviour, approval approve/reject
     call shape, attachment upload field/size limit, and `?include=` conversation embedding.
  6. Verify Workflow Automator webhook event catalogue and payload shape if push is wanted;
     confirm no subscription API exists on the tenant.
  7. Verify plan gating: which groups 403/empty on the tenant's actual plan.
- **Assumptions recorded:** standard REST method/path pattern (secondary); field names in §6
  (secondary — verify via field-list endpoints); 40 MB attachment limit (secondary).

## 20. Implications for adapter design (research only — no implementation)

- Treat Freshservice as the most complete v2 surface in this track: one client can cover
  tickets, problems, changes, releases, assets, catalog, knowledge and approvals, but each
  resource needs its field list fetched at connect time and cached.
- Incremental sync: `updated_since` windows + `page`/`per_page=100`; never use the filter
  endpoint for bulk sync (300-result cap); never page past 500.
- Budget the account-wide per-minute quota centrally (all Molecule traffic + any other
  integration share one bucket); honour `Retry-After` on 429 and back off rather than
  retrying aggressively; surface quota exhaustion as "Temporarily unavailable".
- Webhooks are an optional, admin-configured accelerator only — the adapter must work
  correctly on polling alone and must record Freshservice push as "Not configured" until a
  tenant admin creates the Workflow Automator rule.
- Never fake success for SLA policy writes, v1 calls, or approval actions whose call shape
  was not tenant-verified; preserve unknown fields (including the whole `custom_fields`
  object) verbatim in SQLite.

## 21. Distinguish: verified / assumed / recommended / unresolved

- **Verified:** v2 index inventory (§5); support-article coverage statement; SLA list-only;
  field-list and Custom Objects endpoints; approval/CAB/contract endpoints.
- **Assumed:** Basic-auth mechanics, pagination defaults, rate-limit numbers and headers,
  error-code meanings, regional domains, 40 MB limit (all secondary, mutually consistent).
- **Recommended:** metadata-driven fields, `updated_since` polling, quota budgeting (§20).
- **Unresolved:** OAuth vs API key on some plans/regions; per-endpoint method/path/shape;
  error-body envelope; full webhook event catalogue and retry policy; exact ticket field
  names — all §19 tenant tests.
