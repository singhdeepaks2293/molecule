//! ITSM Step 8 — external platform adapters (Track E, D-12 order).
//!
//! Implements the 8 platform adapters on top of the Step 7 framework
//! (`rust/src/itsm_step7.rs`): the registry, per-instance connections,
//! typed connection tests, versioned mappings, the inbound-only poller,
//! the review queue, and the error taxonomy all stay in Step 7. This
//! module adds only what is per-platform: the adapter profile
//! (auth method(s), list/test paths, pagination, record envelope,
//! flattening, error-code mapping, capability declarations, default
//! incident mapping), the platform list-source for the poller, and
//! the two read-only IPC methods `integration.adapter.profile` and
//! `integration.adapter.defaultMapping`.
//!
//! Rules enforced here (all engine-side, never UI-only):
//!
//! * **D-12 order.** 1 ServiceNow, 2 BMC Helix, 3 Jira Service
//!   Management, 4 ManageEngine ServiceDesk Plus, 5 Ivanti Neurons,
//!   6 Freshservice, 7 OpenText SMAX, 8 SolarWinds Service Desk.
//! * **SMAX is gated, not built (S-08).** No version floor can be
//!   pinned from verified docs: the EMS REST API is versioned by
//!   product release (2022.11, 2023.05, 24.x, 25.x, 26.x), not by a
//!   URI version, and no version endpoint exists to refuse below at
//!   connect time. A web re-check on 2026-12-01 confirmed EMS docs
//!   across releases (docs.microfocus.com 2022.11 bulk/query pages)
//!   with no pinnable API version. SMAX therefore stays registered
//!   `not-implemented` with the gate reason recorded; that is the
//!   correct Step 8 outcome, not a failure to hide. Its profile
//!   carries the dossier capability states for display only.
//! * **S-06 (Helix) is conditional.** First profile: Helix ITSM SaaS
//!   26.2 platform REST API + CMDB 23.3 read. If the user's estate is
//!   not SaaS 26.2, the first profile switches and the 26.2 findings
//!   become `supported_untested` until a tenant test.
//! * **S-07 (Jira) is conditional.** Jira Cloud only in v1. Data
//!   Center is gated on the estate + a separate DC verification pass
//!   and is not built here.
//! * **Dossier "verified (docs)" is `supported_untested` on a real
//!   instance** (adapter framework §3.2). Only a live probe against
//!   *this* instance promotes `incidents.read` to
//!   `supported_verified`. Nothing here is live-tested: no tenant
//!   exists, no credentials exist, no real platform is reachable.
//! * **Polling/outbound-only (D-13).** No webhook listener ships.
//!   Jira's verified dynamic-webhook API is noted in the profile;
//!   polling stays the default.
//! * **No numeric quota is coded against any platform.** Documented
//!   limits (Ivanti 100,000 calls/24 h; SolarWinds Advanced
//!   1,000/min, Premier 1,500/min; Freshservice plan tables) are
//!   recorded in the profile notes as information, never enforced.
//!   Rate limiting honours 429 + `Retry-After` with backoff. The
//!   only per-platform numeric behaviour is the 429 backoff default
//!   when no `Retry-After` is sent: 300 s for ManageEngine (dossier
//!   guidance — a 5-minute lock is claimed in secondary sources),
//!   60 s elsewhere.
//! * **No TLS client crate (OPEN-7-1).** `https:` is still refused
//!   by the Step 7 transport; every verifiable connection runs
//!   against a loopback stub in tests. Nothing here connects to a
//!   real tenant.
//! * **S-01/S-03/S-04/S-05 apply unchanged.** Default mappings are
//!   inbound-only, external-owned, never route writes into
//!   approval/execution/verification state, and carry no attachment
//!   payloads (references only, never fetched in Step 8).
//! * **Default mappings are starting templates, not verified
//!   schemas.** Field names, choice values, and statuses are
//!   per-tenant on every platform; the tenant test must confirm them
//!   (each dossier's fixtures). Unmapped enum values are flagged,
//!   never guessed.
//! * **No secrets in events, logs, or audit.** Auth values live only
//!   in the engine secret store; profiles carry header shapes and
//!   secret *forms* (e.g. `user:password`, `apikey:X`), never values.

use serde_json::{json, Value};

use crate::{
    engine::Engine,
    error::ApiError,
    itsm,
    itsm_step7::{AdapterError, DEFAULT_RETRY_AFTER_SECS},
};

// ---------------------------------------------------------------------------
// Profile data
// ---------------------------------------------------------------------------

/// One auth method a platform accepts: the engine method name, the
/// wire shape (display only — never a value), the secret form the
/// operator must store, and the dossier basis.
pub struct AuthMethodDef {
    pub method: &'static str,
    pub header: &'static str,
    pub secret_form: &'static str,
    pub notes: &'static str,
}

/// One capability declaration: spec §6.2 state + dossier basis.
/// `limits` lists the limits on the capability (there is no `partial`
/// state in §6.2).
pub struct CapabilityDecl {
    pub capability: &'static str,
    pub state: &'static str,
    pub basis: &'static str,
    pub limits: &'static [&'static str],
}

/// How the platform pages its incident list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaginationKind {
    /// `?{limit_param}={size}&{offset_param}={page * size}`
    OffsetLimit {
        limit_param: &'static str,
        offset_param: &'static str,
    },
    /// `?start={page * size}&limit={size}`
    StartLimit,
    /// ManageEngine `input_data` JSON: `row_count` + 1-based
    /// `start_index`.
    StartIndexRowCount,
    /// OData `?$top={size}&$skip={page * size}`
    TopSkip,
    /// `?page={page + 1}&per_page={size}` (1-based page)
    PagePerPage,
}

/// How a raw list record is flattened before the Step 7 mapping runs.
/// The Step 7 normalizer reads top-level keys only, so nested
/// platform shapes are lifted here. Original keys are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlattenKind {
    /// Flat already.
    None,
    /// `id` from `sys_id`; `updatedAt` from `sys_updated_on`.
    Servicenow,
    /// Entries carry a `values` map of display-label fields; merge
    /// it into the top level. `id` from the entry id / `Request ID` /
    /// `Incident Number`; `updatedAt` from `Last Modified Date`.
    HelixValues,
    /// JSM request shape: `id` from `issueKey`, `title` from
    /// `summary`, `status` from `currentStatus.status`, `reporter`
    /// from `reporter.displayName`, `description` from the
    /// `requestFieldValues` entry labelled `Description`,
    /// `updatedAt` from `currentStatus.statusDate`.
    JiraRequest,
    /// `updatedAt` from `modified_time` / `last_updated_time`
    /// (epoch millis) else `created_time`.
    Manageengine,
    /// `id` from `RecID`.
    IvantiRecId,
    /// `title` from `name`, `category` from `category.name`,
    /// `updatedAt` from `updated_at`.
    Solarwinds,
}

/// A per-platform adapter profile. All strings are `&'static str` so
/// profiles are plain data: no I/O, no secrets, no tenant state.
pub struct AdapterProfile {
    pub key: &'static str,
    pub name: &'static str,
    pub adapter_version: &'static str,
    pub api_versions: &'static [&'static str],
    pub min_api_version: &'static str,
    /// `true` when the adapter ships in Step 8; `false` for SMAX
    /// (gated — see `gate_reason`).
    pub implemented: bool,
    pub gate_reason: Option<&'static str>,
    pub auth_methods: &'static [AuthMethodDef],
    /// Header name used by the `api-key` method, when the platform
    /// does not use `X-Api-Key` (ManageEngine: `authtoken`).
    pub api_key_header: Option<&'static str>,
    /// Incident list path, without any query string.
    pub list_path: &'static str,
    /// Connection-test path (a list call with page size 1).
    pub test_path: &'static str,
    pub pagination: PaginationKind,
    pub page_size: usize,
    /// Record-array envelope keys, tried in order; a top-level JSON
    /// array is always accepted first.
    pub envelope_keys: &'static [&'static str],
    pub flatten: FlattenKind,
    /// Extra `Accept` header value for list/test calls, when the
    /// platform versions via `Accept` (SolarWinds v2.1).
    pub accept_header: Option<&'static str>,
    /// 429 backoff default when the platform sends no `Retry-After`.
    pub default_retry_after_secs: u64,
    pub error_notes: &'static str,
    pub rate_limit_notes: &'static str,
    pub capabilities: &'static [CapabilityDecl],
    /// Dossier capability states for a gated adapter (display only).
    pub dossier_capabilities: &'static [CapabilityDecl],
    pub conditions: &'static str,
    pub dossier_basis: &'static str,
    pub confidence: &'static str,
}

const NO_CAPS: &[CapabilityDecl] = &[];

// --- ServiceNow (D-12 #1) -------------------------------------------------
const SNOW_AUTH: &[AuthMethodDef] = &[
    AuthMethodDef {
        method: "basic",
        header: "Authorization: Basic base64(user:password)",
        secret_form: "user:password",
        notes: "Verified in the Table API docs (S1 cURL examples). Legacy / not recommended for production by the vendor.",
    },
    AuthMethodDef {
        method: "bearer",
        header: "Authorization: Bearer <token>",
        secret_form: "OAuth 2.0 access token from POST /oauth_token.do",
        notes: "Corroborated. Requires the OAuth 2.0 plugin + an Application Registry record. Client-credentials grant disabled by default.",
    },
];

const SNOW_CAPS: &[CapabilityDecl] = &[
    CapabilityDecl { capability: "incidents.read", state: "supported_untested", basis: "Table API verified in official docs (S1); not probed on this instance", limits: &[] },
    CapabilityDecl { capability: "incidents.write", state: "supported_untested", basis: "Table API verified in official docs (S1); not probed on this instance", limits: &[] },
    CapabilityDecl { capability: "changes.read", state: "supported_untested", basis: "Table API verified in official docs (S1)", limits: &[] },
    CapabilityDecl { capability: "changes.write", state: "supported_untested", basis: "Table API verified in official docs (S1); sn_chg_rest paths corroborated only", limits: &["sn_chg_rest paths corroborated, not verified"] },
    CapabilityDecl { capability: "problems.read", state: "supported_untested", basis: "Table API verified in official docs (S1)", limits: &[] },
    CapabilityDecl { capability: "problems.write", state: "supported_untested", basis: "Table API verified in official docs (S1)", limits: &[] },
    CapabilityDecl { capability: "requests.read", state: "supported_untested", basis: "Table API on sc_request / sc_req_item (S1)", limits: &[] },
    CapabilityDecl { capability: "requests.write", state: "supported_untested", basis: "sn_sc order paths corroborated only", limits: &["sn_sc paths corroborated, not verified"] },
    CapabilityDecl { capability: "cmdb.read", state: "supported_untested", basis: "Table API on cmdb_ci (S1); IdentifyReconcile corroborated", limits: &[] },
    CapabilityDecl { capability: "cmdb.write", state: "supported_untested", basis: "CMDB Instance API existence verified; detail incomplete", limits: &["CMDB write paths not fetched"] },
    CapabilityDecl { capability: "comments", state: "supported_untested", basis: "Task-table comments / work_notes fields (S1); journal tables unverified", limits: &[] },
    CapabilityDecl { capability: "worklogs", state: "unknown", basis: "No verified worklog sub-resource in the examined surface", limits: &[] },
    CapabilityDecl { capability: "attachments", state: "supported_untested", basis: "Attachment API verified in official docs (S3)", limits: &[] },
    CapabilityDecl { capability: "webhooks", state: "unsupported", basis: "No API-registerable outbound webhook (dossier §9); push needs tenant-side Business Rule + Outbound REST Message", limits: &[] },
    CapabilityDecl { capability: "incremental_poll", state: "supported_untested", basis: "sys_updated_on watermark + ORDERBY (S1 components verified); no delete feed", limits: &["no delete feed"] },
    CapabilityDecl { capability: "bulk_import", state: "supported_untested", basis: "Import Set API existence verified; paths corroborated", limits: &["Import Set paths corroborated, not verified"] },
    CapabilityDecl { capability: "bulk_export", state: "unknown", basis: "No bulk-export path verified", limits: &[] },
    CapabilityDecl { capability: "sla.read", state: "unknown", basis: "No dedicated SLA API found; task_sla table read unconfirmed", limits: &[] },
    CapabilityDecl { capability: "approvals.read", state: "supported_untested", basis: "sysapproval_approver table names unconfirmed officially", limits: &["approval table names unconfirmed"] },
    CapabilityDecl { capability: "approvals.write", state: "unknown", basis: "No dedicated approval-answer endpoint verified", limits: &[] },
    CapabilityDecl { capability: "knowledge.read", state: "supported_untested", basis: "Table API on kb_knowledge (S1 generic table access)", limits: &[] },
    CapabilityDecl { capability: "users.read", state: "supported_untested", basis: "Table API on sys_user (S1)", limits: &[] },
    CapabilityDecl { capability: "groups.read", state: "supported_untested", basis: "Table API on sys_user_group (S1)", limits: &[] },
];

// --- BMC Helix (D-12 #2) ---------------------------------------------------
const HELIX_AUTH: &[AuthMethodDef] = &[AuthMethodDef {
    method: "ar-jwt",
    header: "Authorization: AR-JWT <token>",
    secret_form: "AR-JWT token from POST /api/jwt/login (operator-obtained in v1)",
    notes: "Platform REST API auth, verified (B3). Token valid 1 hour by default. In-engine login + refresh is NOT built in Step 8 (OPEN-8-1): the operator obtains the token and stores it as an engine secret, and re-stores it before expiry. Simplified REST v2 (RSSO OAuth) is not implemented in v1.",
}];

const HELIX_CAPS: &[CapabilityDecl] = &[
    CapabilityDecl { capability: "incidents.read", state: "supported_untested", basis: "HPD:IncidentInterface search/read verified (B1)", limits: &[] },
    CapabilityDecl { capability: "incidents.write", state: "supported_untested", basis: "HPD:IncidentInterface_Create verified (B1)", limits: &[] },
    CapabilityDecl { capability: "changes.read", state: "supported_untested", basis: "CHG:ChangeInterface form listed; operation detail corroborated", limits: &[] },
    CapabilityDecl { capability: "changes.write", state: "supported_untested", basis: "CHG:ChangeInterface_Create verified (B1)", limits: &[] },
    CapabilityDecl { capability: "problems.read", state: "supported_untested", basis: "PBM:Problem Investigation form listed; operation detail corroborated", limits: &[] },
    CapabilityDecl { capability: "problems.write", state: "supported_untested", basis: "PBM:ProblemInterface_Create verified (B1)", limits: &[] },
    CapabilityDecl { capability: "requests.read", state: "supported_untested", basis: "SRM:Request data form corroborated; catalogue browsing unknown", limits: &["catalogue browsing unknown"] },
    CapabilityDecl { capability: "requests.write", state: "supported_untested", basis: "SRM:RequestInterface_Create verified (B1)", limits: &[] },
    CapabilityDecl { capability: "cmdb.read", state: "supported_untested", basis: "CMDB 23.3 read (S-06 first profile); dedicated CMDB REST paths not fetched", limits: &["CMDB REST paths not fetched"] },
    CapabilityDecl { capability: "cmdb.write", state: "supported_untested", basis: "CMDB REST capabilities verified (B5); paths not fetched", limits: &["CMDB REST paths not fetched"] },
    CapabilityDecl { capability: "comments", state: "supported_untested", basis: "Work notes first-class: HPD:WorkLog + simplified /worknote verified (B1/B6)", limits: &[] },
    CapabilityDecl { capability: "worklogs", state: "supported_untested", basis: "WorkLog forms + mergeEntry verified (B1)", limits: &[] },
    CapabilityDecl { capability: "attachments", state: "supported_untested", basis: "Attachment download verified (B3); upload not verified", limits: &["upload unverified"] },
    CapabilityDecl { capability: "webhooks", state: "unknown", basis: "No ITSM webhook found; CMDB subscribe-for-notification mechanics unfetched", limits: &[] },
    CapabilityDecl { capability: "incremental_poll", state: "supported_untested", basis: "q qualification on modified date (primitives verified); modified-date field name per form unconfirmed", limits: &["modified-date field name unconfirmed"] },
    CapabilityDecl { capability: "bulk_import", state: "unknown", basis: "No bulk-import path verified", limits: &[] },
    CapabilityDecl { capability: "bulk_export", state: "unknown", basis: "No bulk-export path verified", limits: &[] },
    CapabilityDecl { capability: "sla.read", state: "unknown", basis: "No SLA endpoint verified", limits: &[] },
    CapabilityDecl { capability: "approvals.read", state: "unknown", basis: "No approval-answer endpoint verified", limits: &[] },
    CapabilityDecl { capability: "approvals.write", state: "unknown", basis: "No approval-answer endpoint verified", limits: &[] },
    CapabilityDecl { capability: "knowledge.read", state: "unknown", basis: "No knowledge-specific interface form verified", limits: &[] },
    CapabilityDecl { capability: "users.read", state: "supported_untested", basis: "CTM:People / User forms corroborated", limits: &["corroborated only"] },
    CapabilityDecl { capability: "groups.read", state: "supported_untested", basis: "People/group forms corroborated", limits: &["corroborated only"] },
];

// --- Jira Service Management (D-12 #3) --------------------------------------
const JIRA_AUTH: &[AuthMethodDef] = &[
    AuthMethodDef {
        method: "basic",
        header: "Authorization: Basic base64(email:api-token)",
        secret_form: "email:api-token",
        notes: "Verified (J1). For personal scripts/bots/ad-hoc calls; not for distributable apps per Atlassian policy.",
    },
    AuthMethodDef {
        method: "bearer",
        header: "Authorization: Bearer <token>",
        secret_form: "OAuth 2.0 3LO access token (api.atlassian.com/ex/jira/<cloudId>)",
        notes: "Verified (J1/J5). Recommended for integrations that are not Forge/Connect apps. cloudId comes from the accessible-resources endpoint after auth.",
    },
];

const JIRA_CAPS: &[CapabilityDecl] = &[
    CapabilityDecl { capability: "incidents.read", state: "supported_untested", basis: "JSM request / Jira issue verified (J2/J1); issue-type → aggregate mapping is per-site configuration", limits: &["issue-type mapping is per-site configuration"] },
    CapabilityDecl { capability: "incidents.write", state: "supported_untested", basis: "JSM request create + platform issue create (J2; v3 corroborated)", limits: &[] },
    CapabilityDecl { capability: "changes.read", state: "supported_untested", basis: "No native change object; mapping is per-site issue/request type", limits: &["no native change object"] },
    CapabilityDecl { capability: "changes.write", state: "supported_untested", basis: "No native change object; mapping is per-site issue/request type", limits: &["no native change object"] },
    CapabilityDecl { capability: "problems.read", state: "supported_untested", basis: "Same as change — per-site issue/request type", limits: &["no native problem object"] },
    CapabilityDecl { capability: "problems.write", state: "supported_untested", basis: "Same as change — per-site issue/request type", limits: &["no native problem object"] },
    CapabilityDecl { capability: "requests.read", state: "supported_untested", basis: "JSM Cloud REST verified (J2)", limits: &[] },
    CapabilityDecl { capability: "requests.write", state: "supported_untested", basis: "JSM Cloud REST verified (J2)", limits: &[] },
    CapabilityDecl { capability: "cmdb.read", state: "unknown", basis: "Assets scopes exist; API paths unverified", limits: &[] },
    CapabilityDecl { capability: "cmdb.write", state: "unknown", basis: "Assets scopes exist; API paths unverified", limits: &[] },
    CapabilityDecl { capability: "comments", state: "supported_untested", basis: "JSM comment ops verified (J2); public/internal split via public flag", limits: &[] },
    CapabilityDecl { capability: "worklogs", state: "supported_untested", basis: "Platform worklog ops corroborated", limits: &["corroborated only"] },
    CapabilityDecl { capability: "attachments", state: "supported_untested", basis: "JSM list verified (J2); platform upload corroborated", limits: &["upload corroborated only"] },
    CapabilityDecl { capability: "webhooks", state: "supported_untested", basis: "Admin + dynamic webhook APIs verified (J6); NO listener ships in this build (D-13) — polling stays the default", limits: &["no listener ships; polling default"] },
    CapabilityDecl { capability: "incremental_poll", state: "supported_untested", basis: "JQL updated >= + changelog; legacy /search migration corroborated (matrix C13)", limits: &["search migration corroborated, not verified"] },
    CapabilityDecl { capability: "bulk_import", state: "unknown", basis: "No bulk-import path verified (bulkfetch is read)", limits: &[] },
    CapabilityDecl { capability: "bulk_export", state: "unknown", basis: "No bulk-export path verified", limits: &[] },
    CapabilityDecl { capability: "sla.read", state: "supported_untested", basis: "…/sla operations verified (J2)", limits: &[] },
    CapabilityDecl { capability: "approvals.read", state: "supported_untested", basis: "Approval list/one verified (J2 group)", limits: &[] },
    CapabilityDecl { capability: "approvals.write", state: "supported_untested", basis: "Approval answer op verified (J2 group); decision payload shape to confirm in tenant test", limits: &["decision payload shape to confirm"] },
    CapabilityDecl { capability: "knowledge.read", state: "unknown", basis: "JSM knowledge is Confluence-backed; separate API, out of scope", limits: &[] },
    CapabilityDecl { capability: "users.read", state: "supported_untested", basis: "myself / user search (J1; platform corroborated)", limits: &[] },
    CapabilityDecl { capability: "groups.read", state: "supported_untested", basis: "Organisations + members verified (J2)", limits: &[] },
];

// --- ManageEngine ServiceDesk Plus (D-12 #4) -------------------------------
const ME_AUTH: &[AuthMethodDef] = &[
    AuthMethodDef {
        method: "api-key",
        header: "authtoken: <key>",
        secret_form: "on-prem authtoken (per-technician API key)",
        notes: "Verified (M1) for on-premises. Whether Cloud accepts authtoken is UNVERIFIED and contradictory across sources (matrix §20) — tenant test F1/F2 decides.",
    },
    AuthMethodDef {
        method: "bearer",
        header: "Authorization: Bearer <token>",
        secret_form: "Zoho OAuth 2.0 access token (Cloud)",
        notes: "Verified in outline (M3). Token response returns api_domain — the correct API base URL for the data centre; never hard-code a data-centre domain. Scopes SDPOnDemand.<module>.<operation>.",
    },
];

const ME_CAPS: &[CapabilityDecl] = &[
    CapabilityDecl { capability: "incidents.read", state: "supported_untested", basis: "Corroborated paths only — lowest-confidence dossier; no endpoint path verified on an official page", limits: &["corroborated only"] },
    CapabilityDecl { capability: "incidents.write", state: "supported_untested", basis: "Corroborated paths only", limits: &["corroborated only"] },
    CapabilityDecl { capability: "changes.read", state: "supported_untested", basis: "Corroborated; status update requires a comment", limits: &["corroborated only"] },
    CapabilityDecl { capability: "changes.write", state: "supported_untested", basis: "Corroborated; status update requires a comment", limits: &["corroborated only"] },
    CapabilityDecl { capability: "problems.read", state: "supported_untested", basis: "Corroborated paths only", limits: &["corroborated only"] },
    CapabilityDecl { capability: "problems.write", state: "supported_untested", basis: "Corroborated paths only", limits: &["corroborated only"] },
    CapabilityDecl { capability: "requests.read", state: "supported_untested", basis: "Requests are incidents + service requests in one object; templates corroborated", limits: &["corroborated only"] },
    CapabilityDecl { capability: "requests.write", state: "supported_untested", basis: "Templates corroborated; template API unverified", limits: &["corroborated only"] },
    CapabilityDecl { capability: "cmdb.read", state: "supported_untested", basis: "On-prem CMDB API exists (M6, unfetched); Cloud CMDB path unconfirmed", limits: &["Cloud CMDB path unconfirmed"] },
    CapabilityDecl { capability: "cmdb.write", state: "unknown", basis: "No CMDB write path confirmed", limits: &[] },
    CapabilityDecl { capability: "comments", state: "supported_untested", basis: "Notes per request/problem/change with show_to_requester split (corroborated)", limits: &["corroborated only"] },
    CapabilityDecl { capability: "worklogs", state: "supported_untested", basis: "Work-log sub-paths corroborated; pluralisation unconfirmed", limits: &["sub-path pluralisation unconfirmed"] },
    CapabilityDecl { capability: "attachments", state: "supported_untested", basis: "List/upload/delete corroborated; upload mechanics unverified", limits: &["upload mechanics unverified"] },
    CapabilityDecl { capability: "webhooks", state: "supported_untested", basis: "UI-configured Custom Actions webhooks (corroborated product feature); no subscription API", limits: &["admin UI setup only; no API"] },
    CapabilityDecl { capability: "incremental_poll", state: "supported_untested", basis: "search_criteria + pagination corroborated; watermark field unconfirmed", limits: &["watermark field unconfirmed"] },
    CapabilityDecl { capability: "bulk_import", state: "unknown", basis: "No bulk-import path verified", limits: &[] },
    CapabilityDecl { capability: "bulk_export", state: "unknown", basis: "No bulk-export path verified", limits: &[] },
    CapabilityDecl { capability: "sla.read", state: "supported_untested", basis: "SLA read per request corroborated", limits: &["corroborated only"] },
    CapabilityDecl { capability: "approvals.read", state: "unknown", basis: "No approval API endpoint verified or corroborated with a path", limits: &[] },
    CapabilityDecl { capability: "approvals.write", state: "unknown", basis: "No approval API endpoint verified or corroborated with a path", limits: &[] },
    CapabilityDecl { capability: "knowledge.read", state: "supported_untested", basis: "Solutions corroborated", limits: &["corroborated only"] },
    CapabilityDecl { capability: "users.read", state: "supported_untested", basis: "Technicians / requesters corroborated", limits: &["corroborated only"] },
    CapabilityDecl { capability: "groups.read", state: "supported_untested", basis: "Support groups via admin lookups (corroborated, on-prem)", limits: &["corroborated only"] },
];

// --- Ivanti Neurons for ITSM (D-12 #5) --------------------------------------
const IVANTI_AUTH: &[AuthMethodDef] = &[AuthMethodDef {
    method: "rest-api-key",
    header: "Authorization: rest_api_key=<reference-id>",
    secret_form: "API key Reference ID",
    notes: "Verified (official + corroborated). The key acts with its configured On Behalf Of user + In Role role; if either is missing the API returns an invalid-session/auth-token error. No OAuth 2.0 / scopes for this API.",
}];

const IVANTI_CAPS: &[CapabilityDecl] = &[
    CapabilityDecl { capability: "incidents.read", state: "supported_untested", basis: "Business-object CRUD verified in official docs", limits: &[] },
    CapabilityDecl { capability: "incidents.write", state: "supported_untested", basis: "Business-object CRUD verified in official docs", limits: &[] },
    CapabilityDecl { capability: "changes.read", state: "supported_untested", basis: "Business-object CRUD (Connector Guide creates changes)", limits: &[] },
    CapabilityDecl { capability: "changes.write", state: "supported_untested", basis: "Business-object CRUD (Connector Guide creates changes)", limits: &[] },
    CapabilityDecl { capability: "problems.read", state: "supported_untested", basis: "Business-object CRUD; quick-action example names problem", limits: &[] },
    CapabilityDecl { capability: "problems.write", state: "supported_untested", basis: "Business-object CRUD; quick-action example names problem", limits: &[] },
    CapabilityDecl { capability: "requests.read", state: "supported_untested", basis: "Business-object API + legacy Integration Web Service; exact object name / offering flow unverified", limits: &["service-request object name unverified"] },
    CapabilityDecl { capability: "requests.write", state: "supported_untested", basis: "Business-object API + legacy Integration Web Service; exact object name / offering flow unverified", limits: &["service-request object name unverified"] },
    CapabilityDecl { capability: "cmdb.read", state: "supported_untested", basis: "CI#CIs business object per secondary docs; not in official pages read", limits: &["secondary docs only"] },
    CapabilityDecl { capability: "cmdb.write", state: "supported_untested", basis: "CI#CIs business object per secondary docs; not in official pages read", limits: &["secondary docs only"] },
    CapabilityDecl { capability: "comments", state: "supported_untested", basis: "Journal business objects + $Ref link verified (Connector Guide)", limits: &[] },
    CapabilityDecl { capability: "worklogs", state: "unknown", basis: "No time-entry endpoint in the REST API index", limits: &[] },
    CapabilityDecl { capability: "attachments", state: "supported_untested", basis: "Upload/list/delete endpoints verified (Connector Guide)", limits: &[] },
    CapabilityDecl { capability: "webhooks", state: "unsupported", basis: "Documented webhooks are inbound-only (Ivanti → Molecule is not supported via a public subscription API)", limits: &[] },
    CapabilityDecl { capability: "incremental_poll", state: "supported_untested", basis: "$filter/$orderby polling; no delta feed; timestamp field tenant-dependent", limits: &["timestamp field tenant-dependent"] },
    CapabilityDecl { capability: "bulk_import", state: "unknown", basis: "No bulk-import path verified", limits: &[] },
    CapabilityDecl { capability: "bulk_export", state: "unknown", basis: "No bulk-export path verified", limits: &[] },
    CapabilityDecl { capability: "sla.read", state: "unknown", basis: "No SLA endpoint found; SLA fields may exist on records", limits: &[] },
    CapabilityDecl { capability: "approvals.read", state: "unknown", basis: "No approvals endpoint found", limits: &[] },
    CapabilityDecl { capability: "approvals.write", state: "unknown", basis: "No approvals endpoint found", limits: &[] },
    CapabilityDecl { capability: "knowledge.read", state: "unknown", basis: "No knowledge endpoint found in pages read", limits: &[] },
    CapabilityDecl { capability: "users.read", state: "supported_untested", basis: "employees object verified by name; groups not verified", limits: &["groups not verified by name"] },
    CapabilityDecl { capability: "groups.read", state: "supported_untested", basis: "Employees object verified; group lookup corroborated", limits: &["corroborated only"] },
];

// --- Freshservice (D-12 #6) -------------------------------------------------
const FRESH_AUTH: &[AuthMethodDef] = &[AuthMethodDef {
    method: "basic",
    header: "Authorization: Basic base64(apikey:X)",
    secret_form: "apikey:X",
    notes: "Verified: API key as the username, any non-empty string (conventionally X) as the password. OAuth 2.0 is UNRESOLVED/CONFLICTING across sources — do not assume it; tenant test decides.",
}];

const FRESH_CAPS: &[CapabilityDecl] = &[
    CapabilityDecl { capability: "incidents.read", state: "supported_untested", basis: "Tickets endpoints verified in the official v2 index (names; methods/paths not captured per endpoint)", limits: &[] },
    CapabilityDecl { capability: "incidents.write", state: "supported_untested", basis: "Tickets endpoints verified in the official v2 index", limits: &[] },
    CapabilityDecl { capability: "changes.read", state: "supported_untested", basis: "Changes + approvals + CABs verified in the official v2 index", limits: &[] },
    CapabilityDecl { capability: "changes.write", state: "supported_untested", basis: "Changes + approvals + CABs verified in the official v2 index", limits: &[] },
    CapabilityDecl { capability: "problems.read", state: "supported_untested", basis: "Problems endpoints verified in the official v2 index", limits: &[] },
    CapabilityDecl { capability: "problems.write", state: "supported_untested", basis: "Problems endpoints verified in the official v2 index", limits: &[] },
    CapabilityDecl { capability: "requests.read", state: "supported_untested", basis: "Service Request + requested items + catalog verified in the official v2 index", limits: &[] },
    CapabilityDecl { capability: "requests.write", state: "supported_untested", basis: "Service Request + requested items + catalog verified in the official v2 index", limits: &[] },
    CapabilityDecl { capability: "cmdb.read", state: "supported_untested", basis: "Assets, asset types, components, relationships, software, devices verified in the official v2 index", limits: &[] },
    CapabilityDecl { capability: "cmdb.write", state: "supported_untested", basis: "Assets CRUD verified in the official v2 index", limits: &[] },
    CapabilityDecl { capability: "comments", state: "supported_untested", basis: "Conversations (replies + notes) verified in the official v2 index", limits: &[] },
    CapabilityDecl { capability: "worklogs", state: "supported_untested", basis: "Time Entries verified in the official v2 index", limits: &[] },
    CapabilityDecl { capability: "attachments", state: "supported_untested", basis: "Create-with-attachment, delete, download verified in the official v2 index", limits: &[] },
    CapabilityDecl { capability: "webhooks", state: "supported_untested", basis: "Outbound via Workflow Automator (UI-configured); no subscription API", limits: &["admin UI setup only; no API"] },
    CapabilityDecl { capability: "incremental_poll", state: "supported_untested", basis: "updated_since + pagination (secondary, corroborated); verify per resource in tenant", limits: &["verify per resource in tenant"] },
    CapabilityDecl { capability: "bulk_import", state: "unknown", basis: "No bulk-import path verified", limits: &[] },
    CapabilityDecl { capability: "bulk_export", state: "unknown", basis: "No bulk-export path verified", limits: &[] },
    CapabilityDecl { capability: "sla.read", state: "supported_untested", basis: "SLA Policies list-only (read); per-ticket SLA fields not captured", limits: &["policies list-only"] },
    CapabilityDecl { capability: "approvals.read", state: "supported_untested", basis: "Ticket/change/contract/solution approval endpoints verified in the official v2 index", limits: &[] },
    CapabilityDecl { capability: "approvals.write", state: "supported_untested", basis: "Approval endpoints verified in the index; exact approve/reject call shape to confirm in tenant test", limits: &["approve/reject call shape to confirm"] },
    CapabilityDecl { capability: "knowledge.read", state: "supported_untested", basis: "Solution categories/folders/articles incl. search + publish verified in the official v2 index", limits: &[] },
    CapabilityDecl { capability: "users.read", state: "supported_untested", basis: "Agents, requesters, agent/requester groups, roles verified in the official v2 index", limits: &[] },
    CapabilityDecl { capability: "groups.read", state: "supported_untested", basis: "Agent groups + requester groups verified in the official v2 index", limits: &[] },
];

// --- OpenText SMAX (D-12 #7, GATED) -----------------------------------------
const SMAX_DOSSIER_CAPS: &[CapabilityDecl] = &[
    CapabilityDecl { capability: "incidents.read", state: "supported_untested", basis: "EMS get/query/bulk + Comments API, official docs (dossier §16) — adapter gated, not probed", limits: &[] },
    CapabilityDecl { capability: "incidents.write", state: "supported_untested", basis: "EMS bulk CREATE/UPDATE, official docs (dossier §16) — adapter gated, not probed", limits: &[] },
    CapabilityDecl { capability: "changes.read", state: "unknown", basis: "No Change entity/endpoint verified in sources read", limits: &[] },
    CapabilityDecl { capability: "changes.write", state: "unknown", basis: "No Change entity/endpoint verified in sources read", limits: &[] },
    CapabilityDecl { capability: "problems.read", state: "unknown", basis: "No Problem entity/endpoint verified in sources read", limits: &[] },
    CapabilityDecl { capability: "problems.write", state: "unknown", basis: "No Problem entity/endpoint verified in sources read", limits: &[] },
    CapabilityDecl { capability: "requests.read", state: "supported_untested", basis: "EMS entity Request (CloudSlang/XSOAR), official docs pattern — adapter gated", limits: &[] },
    CapabilityDecl { capability: "requests.write", state: "supported_untested", basis: "EMS bulk CREATE/UPDATE pattern — adapter gated", limits: &[] },
    CapabilityDecl { capability: "cmdb.read", state: "supported_untested", basis: "Device entity verified; CI relationships via EMS related-record queries (pattern verified, CI specifics not)", limits: &["CI specifics not verified"] },
    CapabilityDecl { capability: "cmdb.write", state: "unknown", basis: "No CMDB write contract verified", limits: &[] },
    CapabilityDecl { capability: "comments", state: "supported_untested", basis: "Full Comments API, official docs — adapter gated", limits: &[] },
    CapabilityDecl { capability: "worklogs", state: "unknown", basis: "No time-entry endpoint found in the sources read", limits: &[] },
    CapabilityDecl { capability: "attachments", state: "unknown", basis: "IncidentAttachments field exists; upload/download contract not verified", limits: &[] },
    CapabilityDecl { capability: "webhooks", state: "unsupported", basis: "Only admin-configured Integration Studio push; no subscription API", limits: &[] },
    CapabilityDecl { capability: "incremental_poll", state: "supported_untested", basis: "filter on LastUpdateTime + size/skip; datetime filter syntax to confirm", limits: &["datetime filter syntax to confirm"] },
    CapabilityDecl { capability: "bulk_import", state: "supported_untested", basis: "EMS bulk CREATE/UPDATE, official docs — adapter gated", limits: &[] },
    CapabilityDecl { capability: "bulk_export", state: "unknown", basis: "No bulk-export path verified", limits: &[] },
    CapabilityDecl { capability: "sla.read", state: "unknown", basis: "Only NextTargetTime / ExpectedResolutionTime fields; no SLA endpoint verified", limits: &[] },
    CapabilityDecl { capability: "approvals.read", state: "unknown", basis: "No approvals endpoint found", limits: &[] },
    CapabilityDecl { capability: "approvals.write", state: "unknown", basis: "No approvals endpoint found", limits: &[] },
    CapabilityDecl { capability: "knowledge.read", state: "unknown", basis: "Only KnowledgeCandidate field on Incident; no KB endpoint verified", limits: &[] },
    CapabilityDecl { capability: "users.read", state: "supported_untested", basis: "Person / PersonGroup / User entities verified by name; Manage Persons API paths not captured", limits: &["Manage Persons paths not captured"] },
    CapabilityDecl { capability: "groups.read", state: "supported_untested", basis: "PersonGroup entity verified by name", limits: &[] },
];

// --- SolarWinds Service Desk (D-12 #8) --------------------------------------
const SW_AUTH: &[AuthMethodDef] = &[AuthMethodDef {
    method: "samanage",
    header: "X-Samanage-Authorization: Bearer <token>",
    secret_form: "JSON Web Token generated from the admin user's detail page",
    notes: "Verified (official reference + token doc). NOT the standard Authorization header. Token inherits the generating user's permissions; invalid if re-generated, reset/deleted, or the user is disabled. No OAuth, no scopes.",
}];

const SW_CAPS: &[CapabilityDecl] = &[
    CapabilityDecl { capability: "incidents.read", state: "supported_untested", basis: "get/list/create read in full (official reference)", limits: &[] },
    CapabilityDecl { capability: "incidents.write", state: "supported_untested", basis: "createIncident read in full (official reference)", limits: &[] },
    CapabilityDecl { capability: "changes.read", state: "supported_untested", basis: "get/list verified; create/update not enumerated", limits: &["create/update not enumerated"] },
    CapabilityDecl { capability: "changes.write", state: "supported_untested", basis: "get/list verified; create/update not enumerated", limits: &["create/update not enumerated"] },
    CapabilityDecl { capability: "problems.read", state: "supported_untested", basis: "get/list verified; create/update not enumerated", limits: &["create/update not enumerated"] },
    CapabilityDecl { capability: "problems.write", state: "supported_untested", basis: "get/list verified; create/update not enumerated", limits: &["create/update not enumerated"] },
    CapabilityDecl { capability: "requests.read", state: "supported_untested", basis: "Via incidents (is_service_request) + catalog items; standalone endpoint conflicts with reference — unresolved", limits: &["standalone endpoint unresolved"] },
    CapabilityDecl { capability: "requests.write", state: "supported_untested", basis: "Via incidents + catalog items; ordering flow not verified", limits: &["ordering flow not verified"] },
    CapabilityDecl { capability: "cmdb.read", state: "supported_untested", basis: "CIs, hardwares, mobiles, other assets, printers, software get/list verified", limits: &[] },
    CapabilityDecl { capability: "cmdb.write", state: "supported_untested", basis: "CIs/assets get/list verified; create/update not enumerated", limits: &["create/update not enumerated"] },
    CapabilityDecl { capability: "comments", state: "supported_untested", basis: "Embedded in layout=long only; no standalone endpoint found", limits: &["embedded only"] },
    CapabilityDecl { capability: "worklogs", state: "supported_untested", basis: "getTimeTracks read verified; create/update not enumerated", limits: &["create/update not enumerated"] },
    CapabilityDecl { capability: "attachments", state: "supported_untested", basis: "createAttachment verified; download/delete not found in reference", limits: &["download/delete not found"] },
    CapabilityDecl { capability: "webhooks", state: "unsupported", basis: "Zero 'webhook' matches in the official reference", limits: &[] },
    CapabilityDecl { capability: "incremental_poll", state: "supported_untested", basis: "updated / updated_from–updated_to / created_from–created_to filters, official reference", limits: &[] },
    CapabilityDecl { capability: "bulk_import", state: "unknown", basis: "No bulk-import path verified", limits: &[] },
    CapabilityDecl { capability: "bulk_export", state: "unknown", basis: "No bulk-export path verified", limits: &[] },
    CapabilityDecl { capability: "sla.read", state: "supported_untested", basis: "sla_violations on incidents (read-only view); no SLA policy API found", limits: &["read-only view"] },
    CapabilityDecl { capability: "approvals.read", state: "unknown", basis: "Approver data embedded in payloads; no decision endpoint found", limits: &[] },
    CapabilityDecl { capability: "approvals.write", state: "unknown", basis: "No approval decision endpoint found", limits: &[] },
    CapabilityDecl { capability: "knowledge.read", state: "supported_untested", basis: "Solutions get/list verified; create/search not enumerated", limits: &["create/search not enumerated"] },
    CapabilityDecl { capability: "users.read", state: "supported_untested", basis: "Users, sites, departments, roles, groups get/list verified", limits: &[] },
    CapabilityDecl { capability: "groups.read", state: "supported_untested", basis: "Groups get/list verified", limits: &[] },
];

/// The 8 platform profiles in D-12 order. SMAX (`smax`) is gated:
/// `implemented` is false and `gate_reason` is set.
pub fn profile(key: &str) -> Option<AdapterProfile> {
    Some(match key {
        "servicenow" => AdapterProfile {
            key: "servicenow",
            name: "ServiceNow",
            adapter_version: "1.0.0",
            api_versions: &["v2"],
            min_api_version: "v2",
            implemented: true,
            gate_reason: None,
            auth_methods: SNOW_AUTH,
            api_key_header: None,
            list_path: "/api/now/v2/table/incident",
            test_path: "/api/now/v2/table/incident?sysparm_limit=1",
            pagination: PaginationKind::OffsetLimit { limit_param: "sysparm_limit", offset_param: "sysparm_offset" },
            page_size: 100,
            envelope_keys: &["result"],
            flatten: FlattenKind::Servicenow,
            accept_header: None,
            default_retry_after_secs: DEFAULT_RETRY_AFTER_SECS,
            error_notes: "Table API v1 empty list = 404; v2 = 200 + []. Floor is v2, so a 404 on the list is a real not-found. 429 carries Retry-After + X-RateLimit-Rule. 401 bad credentials, 403 insufficient roles/ACL. No idempotency key for creates.",
            rate_limit_notes: "Rate limits are configured per instance by the tenant admin (sysratelimitrules); no published global numeric limit exists. No quota is coded; 429 + Retry-After is honoured at runtime.",
            capabilities: SNOW_CAPS,
            dossier_capabilities: NO_CAPS,
            conditions: "Pin Table API v2; record the instance release at connect time. Scoped APIs (sn_chg_rest, sn_sc) are tenant-customisable; the Table API is the stable fallback.",
            dossier_basis: "MOLECULE_ITSM_SERVICENOW_API_DOSSIER.md (reviewed 2026-12-01, Brazil release API Reference). Table/Attachment core MEDIUM-HIGH confidence; Change/Catalog/CMDB MEDIUM; SLA, approvals, worklogs LOW.",
            confidence: "medium-high (Table/Attachment core); medium (Change/Catalog/CMDB); low (SLA, approvals, worklogs)",
        },
        "helix" => AdapterProfile {
            key: "helix",
            name: "BMC Helix ITSM",
            adapter_version: "1.0.0",
            api_versions: &["26.2"],
            min_api_version: "26.2",
            implemented: true,
            gate_reason: None,
            auth_methods: HELIX_AUTH,
            api_key_header: None,
            list_path: "/api/arsys/v1/entry/HPD%3AIncidentInterface",
            test_path: "/api/arsys/v1/entry/HPD%3AIncidentInterface?limit=1",
            pagination: PaginationKind::OffsetLimit { limit_param: "limit", offset_param: "offset" },
            page_size: 100,
            envelope_keys: &["entries"],
            flatten: FlattenKind::HelixValues,
            accept_header: None,
            default_retry_after_secs: DEFAULT_RETRY_AFTER_SECS,
            error_notes: "Auth failures return 401; missing form/entry 404; permission failures 403 (or 401 by layer). Hazards: uppercase Q silently returns all rows (lowercase q filters); wrong/missing z1D_Action creates the wrong object. Error-body shape unconfirmed — tenant test required.",
            rate_limit_notes: "No published global REST rate limit found. Throttling is driven by mid-tier thread pools (default 8 concurrent REST workers per process) rather than a numeric quota (unverified on an official page). No quota is coded; concurrency stays small and 429/503 are honoured.",
            capabilities: HELIX_CAPS,
            dossier_capabilities: NO_CAPS,
            conditions: "S-06 RESOLVED–CONDITIONAL: first profile is Helix ITSM SaaS 26.2 platform REST API + CMDB 23.3 read. If the user's estate is not SaaS 26.2, this profile switches and the 26.2 findings become supported_untested until a tenant test. Simplified REST v2 is NOT implemented in v1.",
            dossier_basis: "MOLECULE_ITSM_BMC_HELIX_API_DOSSIER.md (reviewed 2026-12-01). Platform REST API verified (B1/B3); Simplified REST verified in outline (B2/B6); CMDB REST existence verified, paths not fetched (B5).",
            confidence: "medium-high (platform REST core); medium (Simplified); low (CMDB paths, error bodies)",
        },
        "jira" => AdapterProfile {
            key: "jira",
            name: "Jira Service Management",
            adapter_version: "1.0.0",
            api_versions: &["v3"],
            min_api_version: "v3",
            implemented: true,
            gate_reason: None,
            auth_methods: JIRA_AUTH,
            api_key_header: None,
            list_path: "/rest/servicedeskapi/request",
            test_path: "/rest/servicedeskapi/request?limit=1",
            pagination: PaginationKind::StartLimit,
            page_size: 50,
            envelope_keys: &["values"],
            flatten: FlattenKind::JiraRequest,
            accept_header: None,
            default_retry_after_secs: DEFAULT_RETRY_AFTER_SECS,
            error_notes: "JSM API: 200/201/204, 400 invalid, 401 not logged in (re-login and retry), 403 no permission, 404 no object, 412 experimental without X-ExperimentalApi opt-in. Error body: {errorMessage, i18nErrorMessage}. Platform v3: 429 honour Retry-After; 410 removed endpoint (old /search). No idempotency key in either API.",
            rate_limit_notes: "Atlassian meters by cost budgets (points per call), not a fixed request count, with per-second burst limits; exact limits are not published. No quota is coded; 429 + Retry-After + exponential back-off with jitter.",
            capabilities: JIRA_CAPS,
            dossier_capabilities: NO_CAPS,
            conditions: "S-07 RESOLVED–CONDITIONAL: Jira Cloud only in v1. Data Center is gated on the estate + a separate DC verification pass and is not built. JSM issue-type → aggregate mapping is per-site configuration, never assumed.",
            dossier_basis: "MOLECULE_ITSM_JIRA_SERVICE_MANAGEMENT_API_DOSSIER.md (reviewed 2026-12-01). JSM Cloud REST verified (J1/J2); platform v3 corroborated (J3 index not re-fetched); webhooks verified (J6).",
            confidence: "medium-high (JSM); medium (platform v3 search migration — matrix C13, corroborated not verified)",
        },
        "manageengine" => AdapterProfile {
            key: "manageengine",
            name: "ManageEngine ServiceDesk Plus",
            adapter_version: "1.0.0",
            api_versions: &["v3"],
            min_api_version: "v3",
            implemented: true,
            gate_reason: None,
            auth_methods: ME_AUTH,
            api_key_header: Some("authtoken"),
            list_path: "/api/v3/requests",
            test_path: "/api/v3/requests?input_data=%7B%22list_info%22%3A%7B%22row_count%22%3A1%2C%22start_index%22%3A1%7D%7D",
            pagination: PaginationKind::StartIndexRowCount,
            page_size: 100,
            envelope_keys: &["requests"],
            flatten: FlattenKind::Manageengine,
            accept_header: None,
            default_retry_after_secs: 300,
            error_notes: "Response envelope carries response_status {status, status_code, messages}. HTTP codes follow REST conventions (400/401/403/404/429). v3 rejects bad keys (case-sensitive lowercase), bad types, and missing mandatory fields. No idempotency key found. Rate-limit evidence is conflicting (matrix §20) — see rate_limit_notes.",
            rate_limit_notes: "UNVERIFIED and conflicting across secondary sources: one claims per-operation Cloud limits with a 5-minute lock and no Retry-After; another says ManageEngine publishes no API rate limits. No quota is coded. The adapter honours 429 with a long back-off (300 s default when no Retry-After is sent) and keeps concurrency at 1–2 in flight. The tenant test must measure the real limits (dossier fixture F11).",
            capabilities: ME_CAPS,
            dossier_capabilities: NO_CAPS,
            conditions: "Lowest-confidence dossier (low-medium). Every endpoint path is corroborated only — no endpoint path was verified on an official page. Cloud and on-premises are two targets, not one; the tenant test must establish the deployment, data centre / build number, and whether Cloud accepts authtoken (F1/F2) before any capability is called supported.",
            dossier_basis: "MOLECULE_ITSM_MANAGEENGINE_API_DOSSIER.md (reviewed 2026-12-01). Auth (on-prem key, M1) and v3 strictness/UDF shape (M4) verified; Cloud OAuth scopes + data-centre routing verified in outline (M3); all endpoint paths corroborated only.",
            confidence: "low-medium — weakest of the eight dossiers",
        },
        "ivanti" => AdapterProfile {
            key: "ivanti",
            name: "Ivanti Neurons for ITSM",
            adapter_version: "1.0.0",
            api_versions: &["odatav2", "v2"],
            min_api_version: "odatav2",
            implemented: true,
            gate_reason: None,
            auth_methods: IVANTI_AUTH,
            api_key_header: None,
            list_path: "/api/odatav2/businessobject/incidents",
            test_path: "/api/odatav2/businessobject/incidents?$top=1",
            pagination: PaginationKind::TopSkip,
            page_size: 100,
            envelope_keys: &["value"],
            flatten: FlattenKind::IvantiRecId,
            accept_header: None,
            default_retry_after_secs: DEFAULT_RETRY_AFTER_SECS,
            error_notes: "401-class 'Invalid Session Key or Authentication Token' (wrong/misplaced key, or On Behalf Of / In Role not configured). 429 Rate Limited and 503 Service Unavailable named on the Ivanti Neurons APIs hub page. OData error-body shape, full status table, and whether 429 carries Retry-After are NOT verified. Never retry a create without an idempotency check — no idempotency key is documented.",
            rate_limit_notes: "100,000 API calls per 24-hour rolling window (Ivanti-published, Cloud; on-premise throttling is configurable). Recorded as information only — NOT coded as an enforced quota. Per-minute limit: none documented for the ITSM REST API.",
            capabilities: IVANTI_CAPS,
            dossier_capabilities: NO_CAPS,
            conditions: "Field names are tenant-defined: the authoritative schema source is the Metadata API ($metadata). Default mapping field names (Subject, Description, Status, Priority, Category) are a starting template to confirm against the tenant's $metadata — never hard-coded as verified schema.",
            dossier_basis: "MOLECULE_ITSM_IVANTI_API_DOSSIER.md (reviewed 2026-12-01). OData v2 + REST V2 endpoints verified in official docs; auth verified (official + corroborated).",
            confidence: "medium-high (OData core); low (error bodies, approvals, SLA, knowledge)",
        },
        "freshservice" => AdapterProfile {
            key: "freshservice",
            name: "Freshservice",
            adapter_version: "1.0.0",
            api_versions: &["v2"],
            min_api_version: "v2",
            implemented: true,
            gate_reason: None,
            auth_methods: FRESH_AUTH,
            api_key_header: None,
            list_path: "/api/v2/tickets",
            test_path: "/api/v2/tickets?per_page=1",
            pagination: PaginationKind::PagePerPage,
            page_size: 100,
            envelope_keys: &["tickets"],
            flatten: FlattenKind::None,
            accept_header: None,
            default_retry_after_secs: DEFAULT_RETRY_AFTER_SECS,
            error_notes: "HTTP status codes are the taxonomy: 400 bad request, 401 bad/unknown API key, 403 access_denied (wrong Basic-auth shape — key-as-password returns 403 on some accounts; key-as-username is the accepted form), 404 unknown/deactivated resource, 429 with Retry-After. Exact error-body JSON shape unknown — tenant test must capture one 400/401/404/429 body each.",
            rate_limit_notes: "Plan-based limits are secondary consensus quoting the official docs (Starter 100, Growth 200, Pro 400, Enterprise 500 req/min; list endpoints lower) with one conflicting source (50/100/200/400). Recorded as information only — NOT coded. The tenant test must read the live X-RateLimit-Total header. List Tickets returns only the last 30 days by default — always pass an explicit time window for sync.",
            capabilities: FRESH_CAPS,
            dossier_capabilities: NO_CAPS,
            conditions: "Tickets are incidents + service requests in one object; `type` distinguishes them. Field names beyond the index are secondary — confirm against the 'List all Ticket Fields' endpoint in the tenant.",
            dossier_basis: "MOLECULE_ITSM_FRESHSERVICE_API_DOSSIER.md (reviewed 2026-12-01). Endpoint names verified from the official v2 index; methods/paths/shapes per endpoint not captured (index only).",
            confidence: "medium-high (endpoint inventory); medium (field schemas, rate limits — secondary consensus)",
        },
        "smax" => AdapterProfile {
            key: "smax",
            name: "OpenText SMAX",
            adapter_version: "0.0.0",
            api_versions: &[],
            min_api_version: "",
            implemented: false,
            gate_reason: Some("GATED (S-08): no version floor can be pinned from verified docs. The EMS REST API is versioned by product release (2022.11, 2023.05, 24.x, 25.x, 26.x), not by a URI version, and no version endpoint exists to refuse below at connect time. A web re-check on 2026-12-01 confirmed EMS REST API docs across releases (docs.microfocus.com 2022.11 bulk/query pages) with no pinnable API version. The adapter stays not-implemented until a version is pinned from verified docs + tenant test. Recorded capability states below are dossier findings for display only."),
            auth_methods: &[],
            api_key_header: None,
            list_path: "",
            test_path: "",
            pagination: PaginationKind::PagePerPage,
            page_size: 100,
            envelope_keys: &[],
            flatten: FlattenKind::None,
            accept_header: None,
            default_retry_after_secs: DEFAULT_RETRY_AFTER_SECS,
            error_notes: "Not applicable — adapter gated. Dossier notes: 401 on bad/missing token; record locking can reject concurrent updates; token lifetime unknown.",
            rate_limit_notes: "Unknown. No rate-limit statement was found in the official docs read.",
            capabilities: NO_CAPS,
            dossier_capabilities: SMAX_DOSSIER_CAPS,
            conditions: "GATED (S-08). Auth would be a cookie token (Cookie: SMAX_AUTH_TOKEN=<token>) from POST /auth/authentication-endpoint/authenticate/token — not implemented until the version pin lands. Integration users cannot access the EMS API directly and must use the Case Exchange API (secondary).",
            dossier_basis: "MOLECULE_ITSM_OPENTEXT_SMAX_API_DOSSIER.md (reviewed 2026-12-01). EMS get/query/bulk + Comments API verified in official docs; Problem/Change/Task as EMS entities unverified; attachments, SLA, knowledge, approvals Unknown.",
            confidence: "medium (EMS core); low (version pin — none exists)",
        },
        "solarwinds" => AdapterProfile {
            key: "solarwinds",
            name: "SolarWinds Service Desk",
            adapter_version: "1.0.0",
            api_versions: &["v2.1"],
            min_api_version: "v2.1",
            implemented: true,
            gate_reason: None,
            auth_methods: SW_AUTH,
            api_key_header: None,
            list_path: "/incidents.json",
            test_path: "/incidents.json?per_page=1",
            pagination: PaginationKind::PagePerPage,
            page_size: 100,
            envelope_keys: &["incidents"],
            flatten: FlattenKind::Solarwinds,
            accept_header: Some("application/vnd.samanage.v2.1+json"),
            default_retry_after_secs: DEFAULT_RETRY_AFTER_SECS,
            error_notes: "401 Unauthorized (authentication failure); 406 Not Acceptable (unsupported API version — mapped to version_unsupported, never retried). 400/403/404/429 bodies, validation-error format, and rate-limit response headers NOT verified. Never retry a create without first checking whether the record was created (no idempotency key documented).",
            rate_limit_notes: "Per-minute, by plan — Advanced: 1,000 calls/min; Premier: 1,500 calls/min (verified, reference Limitations section). API access requires an Advanced or Premier plan (corroborated); a lower plan must report 'Not configured' (plan), not attempt calls. Recorded as information only — NOT coded as an enforced quota. 429 behaviour not stated in the reference.",
            capabilities: SW_CAPS,
            dossier_capabilities: NO_CAPS,
            conditions: "Clients must send the version in the Accept header; if no Accept header is specified the API defaults to 2.1. Pagination parameters are NOT documented in the official reference (secondary only: Page/PerPage) — the tenant test must establish the real paging parameters before the adapter pages any list.",
            dossier_basis: "MOLECULE_ITSM_SOLARWINDS_API_DOSSIER.md (reviewed 2026-12-01). API v2.1 verified; incident get/list/create read in full; 23,545-line reference searched — zero 'webhook' matches.",
            confidence: "medium-high (incidents); medium (changes/problems/CMDB); low (pagination params, error bodies)",
        },
        _ => return None,
    })
}

/// Adapter keys in D-12 order.
/// D-12 order (spec §20 Step 8). The runtime registry order comes
/// from the migration v10 seed; this is the spec-order reference
/// asserted by the unit tests. (Dead in non-test builds.)
#[allow(dead_code)]
pub const D12_ORDER: &[&str] = &[
    "servicenow",
    "helix",
    "jira",
    "manageengine",
    "ivanti",
    "freshservice",
    "smax",
    "solarwinds",
];

// ---------------------------------------------------------------------------
// Auth headers (per adapter; secret values come only from the engine
// secret store and are never logged, stored, or returned)
// ---------------------------------------------------------------------------

/// Build the auth header for a platform instance from the stored
/// secret value. `method` was already validated against the profile
/// at instance-create time.
pub fn platform_auth_header(
    profile: &AdapterProfile,
    method: &str,
    secret: &str,
) -> Result<(String, String), AdapterError> {
    // Defence in depth: the method was validated against the profile
    // at instance-create time; refusing anything else here too means
    // a stored instance can never smuggle in an auth shape its
    // adapter does not support.
    if !profile.auth_methods.iter().any(|m| m.method == method) {
        return Err(AdapterError::Validation(format!(
            "Adapter '{}' does not support auth method '{method}'",
            profile.key
        )));
    }
    match method {
        "basic" => {
            if !secret.contains(':') {
                return Err(AdapterError::Validation(
                    "Basic-auth secret must have the form 'user:password' (ServiceNow), 'email:api-token' (Jira), or 'apikey:X' (Freshservice)".to_string(),
                ));
            }
            Ok((
                "Authorization".to_string(),
                format!("Basic {}", data_encoding::BASE64.encode(secret.as_bytes())),
            ))
        }
        "bearer" => Ok(("Authorization".to_string(), format!("Bearer {secret}"))),
        "api-key" => {
            let header = profile.api_key_header.unwrap_or("X-Api-Key");
            Ok((header.to_string(), secret.to_string()))
        }
        "ar-jwt" => Ok(("Authorization".to_string(), format!("AR-JWT {secret}"))),
        "rest-api-key" => Ok((
            "Authorization".to_string(),
            format!("rest_api_key={secret}"),
        )),
        "samanage" => Ok((
            "X-Samanage-Authorization".to_string(),
            format!("Bearer {secret}"),
        )),
        other => Err(AdapterError::Validation(format!(
            "Unknown auth method '{other}' for adapter '{}'",
            profile.key
        ))),
    }
}

// ---------------------------------------------------------------------------
// List URLs + pagination
// ---------------------------------------------------------------------------

/// Incident list URL for `page` (0-based) at the profile's page size.
pub fn list_url(profile: &AdapterProfile, base_url: &str, page: usize) -> String {
    let base = base_url.trim_end_matches('/');
    let size = profile.page_size;
    let query = match profile.pagination {
        PaginationKind::OffsetLimit {
            limit_param,
            offset_param,
        } => format!("{limit_param}={size}&{offset_param}={}", page * size),
        PaginationKind::StartLimit => format!("start={}&limit={size}", page * size),
        PaginationKind::StartIndexRowCount => {
            // ManageEngine list_info: row_count + 1-based start_index,
            // carried inside an input_data JSON query parameter.
            let start = page * size + 1;
            format!(
                "input_data=%7B%22list_info%22%3A%7B%22row_count%22%3A{size}%2C%22start_index%22%3A{start}%7D%7D"
            )
        }
        PaginationKind::TopSkip => format!("$top={size}&$skip={}", page * size),
        PaginationKind::PagePerPage => format!("page={}&per_page={size}", page + 1),
    };
    format!("{}{}?{}", base, profile.list_path, query)
}

// ---------------------------------------------------------------------------
// Record extraction + flattening
// ---------------------------------------------------------------------------

fn get_str(obj: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key).and_then(|v| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

/// Flatten one raw platform record into the flat shape the Step 7
/// mapping reads (top-level keys only). Original keys are kept.
pub fn flatten_record(profile: &AdapterProfile, raw: &Value) -> Value {
    let mut obj = match raw.as_object() {
        Some(o) => o.clone(),
        None => return raw.clone(),
    };
    match profile.flatten {
        FlattenKind::None => {}
        FlattenKind::Servicenow => {
            if !obj.contains_key("id") {
                if let Some(v) = get_str(&obj, "sys_id") {
                    obj.insert("id".to_string(), Value::String(v));
                }
            }
            if !obj.contains_key("updatedAt") {
                if let Some(v) = get_str(&obj, "sys_updated_on") {
                    obj.insert("updatedAt".to_string(), Value::String(v));
                }
            }
        }
        FlattenKind::HelixValues => {
            if let Some(values) = obj.get("values").and_then(|v| v.as_object()).cloned() {
                for (k, v) in values {
                    obj.entry(k).or_insert(v);
                }
            }
            if !obj.contains_key("id") {
                let id = get_str(&obj, "Request ID").or_else(|| get_str(&obj, "Incident Number"));
                if let Some(id) = id {
                    obj.insert("id".to_string(), Value::String(id));
                }
            }
            if !obj.contains_key("updatedAt") {
                let ts =
                    get_str(&obj, "Last Modified Date").or_else(|| get_str(&obj, "Modified Date"));
                if let Some(ts) = ts {
                    obj.insert("updatedAt".to_string(), Value::String(ts));
                }
            }
        }
        FlattenKind::JiraRequest => {
            if !obj.contains_key("id") {
                if let Some(v) = get_str(&obj, "issueKey") {
                    obj.insert("id".to_string(), Value::String(v));
                }
            }
            if !obj.contains_key("title") {
                if let Some(v) = get_str(&obj, "summary") {
                    obj.insert("title".to_string(), Value::String(v));
                }
            }
            if let Some(status) = obj
                .get("currentStatus")
                .and_then(|v| v.as_object())
                .cloned()
            {
                if !obj.contains_key("status") {
                    if let Some(v) = get_str(&status, "status") {
                        obj.insert("status".to_string(), Value::String(v));
                    }
                }
                if !obj.contains_key("statusCategory") {
                    if let Some(v) = get_str(&status, "statusCategory") {
                        obj.insert("statusCategory".to_string(), Value::String(v));
                    }
                }
                if !obj.contains_key("updatedAt") {
                    if let Some(v) = get_str(&status, "statusDate") {
                        obj.insert("updatedAt".to_string(), Value::String(v));
                    }
                }
            }
            // `reporter` arrives as an account object; lift the
            // display name into the flat field (overwriting the
            // nested object — the mapping reads top-level keys only).
            if let Some(rep) = obj.get("reporter").and_then(|v| v.as_object()).cloned() {
                if let Some(v) = get_str(&rep, "displayName") {
                    obj.insert("reporter".to_string(), Value::String(v));
                }
            }
            // JSM requestFieldValues: [{fieldId, label, value,
            // renderedValue}]. The Description field becomes
            // `description`; anything else is left for the mapping's
            // extension keys.
            if !obj.contains_key("description") {
                if let Some(fields) = obj
                    .get("requestFieldValues")
                    .and_then(|v| v.as_array())
                    .cloned()
                {
                    for f in fields {
                        let fo = match f.as_object() {
                            Some(o) => o,
                            None => continue,
                        };
                        let is_desc = fo
                            .get("fieldId")
                            .and_then(|v| v.as_str())
                            .map(|s| s.eq_ignore_ascii_case("description"))
                            .unwrap_or(false)
                            || fo
                                .get("label")
                                .and_then(|v| v.as_str())
                                .map(|s| s.eq_ignore_ascii_case("description"))
                                .unwrap_or(false);
                        if is_desc {
                            let text = fo
                                .get("value")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string())
                                .or_else(|| {
                                    fo.get("renderedValue")
                                        .and_then(|v| v.as_str())
                                        .map(|s| s.to_string())
                                });
                            if let Some(text) = text {
                                obj.insert("description".to_string(), Value::String(text));
                            }
                            break;
                        }
                    }
                }
            }
        }
        FlattenKind::Manageengine => {
            if !obj.contains_key("updatedAt") {
                // Epoch-millis timestamps (v3 verified, M4).
                let ts = obj
                    .get("modified_time")
                    .or_else(|| obj.get("last_updated_time"))
                    .or_else(|| obj.get("created_time"))
                    .map(|v| match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    });
                if let Some(ts) = ts {
                    obj.insert("updatedAt".to_string(), Value::String(ts));
                }
            }
        }
        FlattenKind::IvantiRecId => {
            if !obj.contains_key("id") {
                if let Some(v) = get_str(&obj, "RecID") {
                    obj.insert("id".to_string(), Value::String(v));
                }
            }
        }
        FlattenKind::Solarwinds => {
            if !obj.contains_key("title") {
                if let Some(v) = get_str(&obj, "name") {
                    obj.insert("title".to_string(), Value::String(v));
                }
            }
            if let Some(cat) = obj.get("category").cloned() {
                match cat {
                    Value::Object(ref co) => {
                        if let Some(name) = get_str(co, "name") {
                            obj.insert("category".to_string(), Value::String(name));
                        }
                    }
                    Value::String(_) => {}
                    _ => {
                        obj.remove("category");
                    }
                }
            }
            if !obj.contains_key("updatedAt") {
                if let Some(v) = get_str(&obj, "updated_at") {
                    obj.insert("updatedAt".to_string(), Value::String(v));
                }
            }
        }
    }
    Value::Object(obj)
}

/// Extract + flatten the incident records from one list response.
pub fn extract_platform_records(
    profile: &AdapterProfile,
    body: &Value,
) -> Result<Vec<Value>, AdapterError> {
    let records: Vec<Value> = if let Some(arr) = body.as_array() {
        arr.clone()
    } else if let Some(obj) = body.as_object() {
        let mut found: Option<Vec<Value>> = None;
        for key in profile.envelope_keys {
            if let Some(arr) = obj.get(*key).and_then(|v| v.as_array()) {
                found = Some(arr.clone());
                break;
            }
        }
        match found {
            Some(r) => r,
            None => {
                return Err(AdapterError::Validation(format!(
                    "List response from '{}' has no record array (looked for {})",
                    profile.key,
                    profile.envelope_keys.join(", ")
                )))
            }
        }
    } else {
        return Err(AdapterError::Validation(format!(
            "List response from '{}' is neither an array nor an object",
            profile.key
        )));
    };
    Ok(records.iter().map(|r| flatten_record(profile, r)).collect())
}

/// Whether the poller should fetch another page after this one.
pub fn has_more_pages(profile: &AdapterProfile, body: &Value, got: usize) -> bool {
    match profile.key {
        "jira" => {
            // JSM envelope: isLastPage false means more pages.
            body.get("isLastPage")
                .and_then(|v| v.as_bool())
                .map(|last| !last)
                .unwrap_or(false)
        }
        "manageengine" => {
            // list_info.has_more_rows.
            body.get("list_info")
                .and_then(|v| v.get("has_more_rows"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        }
        _ => got >= profile.page_size,
    }
}

// ---------------------------------------------------------------------------
// Error mapping (Step 7 taxonomy; per-adapter specials only)
// ---------------------------------------------------------------------------

/// Map an HTTP status from this platform into the Step 7 taxonomy.
/// SolarWinds 406 is a version error (unsupported API version),
/// never retried; 429 honours the platform's Retry-After, else the
/// profile default.
pub fn platform_http_error(
    profile: &AdapterProfile,
    status: u16,
    body_excerpt: &str,
    retry_after: Option<u64>,
) -> AdapterError {
    if profile.key == "solarwinds" && status == 406 {
        return AdapterError::Version(
            "SolarWinds returned 406 Not Acceptable: the requested API version (v2.1 via Accept header) is not supported by this tenant".to_string(),
        );
    }
    if status == 429 {
        return AdapterError::RateLimited {
            retry_after_secs: retry_after.unwrap_or(profile.default_retry_after_secs),
            message: format!(
                "Platform rate-limited the request (HTTP 429); backing off ({} default {} s)",
                profile.key, profile.default_retry_after_secs
            ),
        };
    }
    crate::itsm_step7::http_status_error(status, body_excerpt)
}

// ---------------------------------------------------------------------------
// Capability discovery (platform branch of capabilities.discover)
// ---------------------------------------------------------------------------

/// Outcome of the list-endpoint probe for one platform instance.
pub enum ProbeOutcome {
    /// 2xx from the list endpoint.
    Ok,
    /// 401/403 from the list endpoint.
    PermissionDenied(u16),
    /// 429 / 5xx / transport failure.
    TemporarilyUnavailable(String),
}

/// Declared capability states for a platform instance after a probe:
/// `(capability, state, basis, limits)`. A successful probe promotes
/// `incidents.read` to `supported_verified`; every other capability
/// keeps its dossier state (dossier "verified (docs)" is
/// `supported_untested` on a real instance until probed or
/// tenant-tested).
pub fn discovered_capabilities(
    profile: &AdapterProfile,
    probe: &ProbeOutcome,
) -> Vec<(String, String, String, Vec<String>)> {
    let mut out: Vec<(String, String, String, Vec<String>)> = Vec::new();
    for decl in profile.capabilities {
        let state = if decl.capability == "incidents.read" {
            match probe {
                ProbeOutcome::Ok => "supported_verified".to_string(),
                ProbeOutcome::PermissionDenied(_) => "permission_denied".to_string(),
                ProbeOutcome::TemporarilyUnavailable(_) => "temporarily_unavailable".to_string(),
            }
        } else {
            match probe {
                ProbeOutcome::PermissionDenied(_) => {
                    // Auth failed: nothing else was probed; keep the
                    // dossier state rather than inventing a verdict.
                    decl.state.to_string()
                }
                _ => decl.state.to_string(),
            }
        };
        let basis = if decl.capability == "incidents.read" {
            match probe {
                ProbeOutcome::Ok => "live probe against this instance".to_string(),
                ProbeOutcome::PermissionDenied(s) => {
                    format!("list probe returned HTTP {s}")
                }
                ProbeOutcome::TemporarilyUnavailable(m) => m.clone(),
            }
        } else {
            decl.basis.to_string()
        };
        out.push((
            decl.capability.to_string(),
            state,
            basis,
            decl.limits.iter().map(|s| s.to_string()).collect(),
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// Default incident mappings (starting templates, not verified schemas)
// ---------------------------------------------------------------------------

fn field(source: &str, canonical: &str, transform: &str) -> Value {
    json!({"source": source, "canonical": canonical, "transform": transform, "direction": "inbound", "owner": "external"})
}

fn enum_field(source: &str, canonical: &str, enum_map: Value) -> Value {
    json!({"source": source, "canonical": canonical, "transform": "enum", "enumMap": enum_map, "unmappedBehaviour": "flag", "direction": "inbound", "owner": "external"})
}

fn extension_field(source: &str, key: &str) -> Value {
    json!({"source": source, "canonical": "extensions", "extensionKey": key, "transform": "copy", "direction": "inbound", "owner": "external"})
}

/// The default incident mapping for an adapter, or `None` when the
/// adapter is gated (SMAX) or the aggregate is not `incident` (Step 8
/// ships incident default mappings only; other aggregates keep their
/// mappings defined and validated by hand).
pub fn default_mapping_definition(adapter_key: &str, aggregate: &str) -> Option<Value> {
    if aggregate != "incident" {
        return None;
    }
    let fields: Vec<Value> = match adapter_key {
        "servicenow" => vec![
            field("short_description", "title", "copy"),
            field("description", "description", "copy"),
            enum_field(
                "priority",
                "priority",
                json!({"1": "critical", "2": "high", "3": "medium", "4": "low", "5": "low"}),
            ),
            enum_field(
                "state",
                "lifecycleState",
                json!({"1": "new", "2": "in-progress", "3": "pending", "6": "resolved", "7": "closed", "8": "cancelled"}),
            ),
            field("category", "category", "copy"),
            field("sys_created_on", "createdAt", "copy"),
            field("sys_updated_on", "updatedAt", "copy"),
            extension_field("number", "servicenow.number"),
        ],
        "helix" => vec![
            field("Description", "title", "copy"),
            field("Description", "description", "copy"),
            enum_field(
                "Impact",
                "priority",
                json!({"1-Extensive/Widespread": "critical", "2-Significant/Large": "high", "3-Moderate/Limited": "medium", "4-Minor/Localized": "low"}),
            ),
            enum_field(
                "Status",
                "lifecycleState",
                json!({"New": "new", "Assigned": "triaged", "In Progress": "in-progress", "Pending": "pending", "Resolved": "resolved", "Closed": "closed", "Cancelled": "cancelled"}),
            ),
            field("Last Modified Date", "updatedAt", "copy"),
            extension_field("Incident Number", "helix.incident_number"),
        ],
        "jira" => vec![
            field("title", "title", "copy"),
            field("description", "description", "copy"),
            enum_field(
                "status",
                "lifecycleState",
                json!({"Open": "new", "Waiting for support": "triaged", "In Progress": "in-progress", "Pending": "pending", "Resolved": "resolved", "Closed": "closed", "Cancelled": "cancelled"}),
            ),
            field("reporter", "reporter", "copy"),
            field("updatedAt", "updatedAt", "copy"),
            extension_field("issueKey", "jira.issue_key"),
        ],
        "manageengine" => vec![
            field("subject", "title", "copy"),
            field("description", "description", "copy"),
            enum_field(
                "priority",
                "priority",
                json!({"Critical": "critical", "Urgent": "critical", "High": "high", "Medium": "medium", "Low": "low"}),
            ),
            enum_field(
                "status",
                "lifecycleState",
                json!({"Open": "new", "In Progress": "in-progress", "On Hold": "pending", "Resolved": "resolved", "Closed": "closed", "Cancelled": "cancelled"}),
            ),
            field("category", "category", "copy"),
            field("created_time", "createdAt", "copy"),
            field("updatedAt", "updatedAt", "copy"),
        ],
        "ivanti" => vec![
            field("Subject", "title", "copy"),
            field("Description", "description", "copy"),
            enum_field(
                "Priority",
                "priority",
                json!({"Critical": "critical", "High": "high", "Medium": "medium", "Low": "low"}),
            ),
            enum_field(
                "Status",
                "lifecycleState",
                json!({"New": "new", "Active": "in-progress", "Pending": "pending", "Resolved": "resolved", "Closed": "closed", "Cancelled": "cancelled"}),
            ),
            field("Category", "category", "copy"),
        ],
        "freshservice" => vec![
            field("subject", "title", "copy"),
            field("description", "description", "copy"),
            enum_field(
                "priority",
                "priority",
                json!({"1": "low", "2": "medium", "3": "high", "4": "critical"}),
            ),
            enum_field(
                "status",
                "lifecycleState",
                json!({"2": "new", "3": "pending", "4": "resolved", "5": "closed"}),
            ),
            field("category", "category", "copy"),
            field("created_at", "createdAt", "copy"),
            field("updated_at", "updatedAt", "copy"),
        ],
        "solarwinds" => vec![
            field("title", "title", "copy"),
            field("description", "description", "copy"),
            enum_field(
                "priority",
                "priority",
                json!({"Low": "low", "Medium": "medium", "High": "high", "Critical": "critical"}),
            ),
            enum_field(
                "state",
                "lifecycleState",
                json!({"New": "new", "In Progress": "in-progress", "Pending": "pending", "Resolved": "resolved", "Closed": "closed", "Cancelled": "cancelled"}),
            ),
            field("category", "category", "copy"),
            field("updatedAt", "updatedAt", "copy"),
            extension_field("number", "solarwinds.number"),
        ],
        _ => return None,
    };
    Some(json!({
        "aggregate": "incident",
        "requiredCanonical": ["title"],
        "fields": fields,
    }))
}

// ---------------------------------------------------------------------------
// Profile JSON (IPC shape) + handlers
// ---------------------------------------------------------------------------

fn caps_json(caps: &[CapabilityDecl]) -> Value {
    json!(caps
        .iter()
        .map(|c| json!({
            "capability": c.capability,
            "state": c.state,
            "basis": c.basis,
            "limits": c.limits,
        }))
        .collect::<Vec<_>>())
}

/// Full profile JSON for `integration.adapter.profile`.
pub fn profile_json(p: &AdapterProfile) -> Value {
    json!({
        "adapterKey": p.key,
        "name": p.name,
        "adapterVersion": p.adapter_version,
        "apiVersions": p.api_versions,
        "minApiVersion": p.min_api_version,
        "implementation": if p.implemented { "implemented" } else { "not-implemented" },
        "gated": !p.implemented,
        "gateReason": p.gate_reason,
        "authMethods": p.auth_methods.iter().map(|m| json!({
            "method": m.method,
            "header": m.header,
            "secretForm": m.secret_form,
            "notes": m.notes,
        })).collect::<Vec<_>>(),
        "listPath": p.list_path,
        "testPath": p.test_path,
        "pagination": match p.pagination {
            PaginationKind::OffsetLimit { limit_param, offset_param } => format!("offset-limit ({limit_param}/{offset_param})"),
            PaginationKind::StartLimit => "start/limit".to_string(),
            PaginationKind::StartIndexRowCount => "list_info row_count/start_index (input_data)".to_string(),
            PaginationKind::TopSkip => "OData $top/$skip".to_string(),
            PaginationKind::PagePerPage => "page/per_page".to_string(),
        },
        "pageSize": p.page_size,
        "envelopeKeys": p.envelope_keys,
        "acceptHeader": p.accept_header,
        "defaultRetryAfterSeconds": p.default_retry_after_secs,
        "errorNotes": p.error_notes,
        "rateLimitNotes": p.rate_limit_notes,
        "capabilities": caps_json(p.capabilities),
        "dossierCapabilities": caps_json(p.dossier_capabilities),
        "conditions": p.conditions,
        "dossierBasis": p.dossier_basis,
        "confidence": p.confidence,
    })
}

/// `integration.adapter.profile` — read-only; any signed-in user
/// (same as `integration.adapters.list`).
pub fn adapter_profile(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "integration.adapter.profile", None)?;
    let key = itsm::p_str(params, "adapterKey")?;
    let p = profile(key)
        .ok_or_else(|| ApiError::validation(format!("Unknown adapter '{key}': not registered")))?;
    Ok(profile_json(&p))
}

/// `integration.adapter.defaultMapping` — read-only; returns the
/// default incident mapping definition for the adapter so the caller
/// can create + activate it with the existing mapping methods.
/// Gated adapters (SMAX) and non-incident aggregates are refused
/// with a typed error, not an invented mapping.
pub fn adapter_default_mapping(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "integration.adapter.defaultMapping", None)?;
    let key = itsm::p_str(params, "adapterKey")?.to_string();
    let aggregate = itsm::p_opt_str(params, "aggregate").unwrap_or("incident");
    let p = profile(&key)
        .ok_or_else(|| ApiError::validation(format!("Unknown adapter '{key}': not registered")))?;
    if !p.implemented {
        return Err(ApiError::unsupported(format!(
            "Adapter '{key}' has no default mapping: {}",
            p.gate_reason.unwrap_or("gated")
        )));
    }
    match default_mapping_definition(&key, aggregate) {
        Some(definition) => Ok(json!({
            "adapterKey": key,
            "aggregate": aggregate,
            "definition": definition,
            "basis": p.dossier_basis,
            "confidence": p.confidence,
            "note": "Starting template, not a verified schema: field names, choice values, and statuses are per-tenant on every platform. Confirm them against the tenant (each dossier's fixtures) before trusting an import; unmapped enum values are flagged, never guessed.",
        })),
        None => Err(ApiError::unsupported(format!(
            "Step 8 ships default mappings for incidents only; aggregate '{aggregate}' has no default mapping for adapter '{key}'"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn registry_covers_d12_order_with_smax_gated() {
        assert_eq!(
            D12_ORDER,
            [
                "servicenow",
                "helix",
                "jira",
                "manageengine",
                "ivanti",
                "freshservice",
                "smax",
                "solarwinds",
            ]
        );
        for key in D12_ORDER {
            assert!(profile(key).is_some(), "{key} has no profile");
        }
        assert!(profile("generic-rest").is_none());
        assert!(profile("no-such-adapter").is_none());
        let implemented = D12_ORDER
            .iter()
            .filter(|k| profile(k).unwrap().implemented)
            .count();
        assert_eq!(implemented, 7);
        let smax = profile("smax").unwrap();
        assert!(!smax.implemented);
        assert!(smax.gate_reason.unwrap().contains("S-08"));
        assert_eq!(smax.min_api_version, "");
        assert!(smax.api_versions.is_empty());
    }

    #[test]
    fn version_floors_match_s08() {
        assert_eq!(profile("servicenow").unwrap().min_api_version, "v2");
        assert_eq!(profile("helix").unwrap().min_api_version, "26.2");
        assert_eq!(profile("jira").unwrap().min_api_version, "v3");
        assert_eq!(profile("manageengine").unwrap().min_api_version, "v3");
        assert_eq!(profile("ivanti").unwrap().min_api_version, "odatav2");
        assert_eq!(profile("freshservice").unwrap().min_api_version, "v2");
        assert_eq!(profile("solarwinds").unwrap().min_api_version, "v2.1");
    }

    #[test]
    fn auth_methods_match_dossiers() {
        let methods = |k: &str| {
            profile(k)
                .unwrap()
                .auth_methods
                .iter()
                .map(|m| m.method)
                .collect::<Vec<_>>()
        };
        assert_eq!(methods("servicenow"), vec!["basic", "bearer"]);
        assert_eq!(methods("helix"), vec!["ar-jwt"]);
        assert_eq!(methods("jira"), vec!["basic", "bearer"]);
        assert_eq!(methods("manageengine"), vec!["api-key", "bearer"]);
        assert_eq!(methods("ivanti"), vec!["rest-api-key"]);
        assert_eq!(methods("freshservice"), vec!["basic"]);
        assert_eq!(methods("solarwinds"), vec!["samanage"]);
        assert!(methods("smax").is_empty());
        assert_eq!(
            profile("manageengine").unwrap().api_key_header,
            Some("authtoken")
        );
        // SolarWinds versions via Accept.
        assert_eq!(
            profile("solarwinds").unwrap().accept_header,
            Some("application/vnd.samanage.v2.1+json")
        );
        assert!(profile("servicenow").unwrap().accept_header.is_none());
    }

    #[test]
    fn auth_headers_are_built_per_platform() {
        let snow = profile("servicenow").unwrap();
        let (k, v) = platform_auth_header(&snow, "basic", "alice:s3cret").unwrap();
        assert_eq!(k, "Authorization");
        assert!(v.starts_with("Basic "));
        assert!(platform_auth_header(&snow, "basic", "no-colon").is_err());
        let (k, v) = platform_auth_header(&snow, "bearer", "tok-1").unwrap();
        assert_eq!((k.as_str(), v.as_str()), ("Authorization", "Bearer tok-1"));

        let helix = profile("helix").unwrap();
        let (k, v) = platform_auth_header(&helix, "ar-jwt", "jwt-abc").unwrap();
        assert_eq!(
            (k.as_str(), v.as_str()),
            ("Authorization", "AR-JWT jwt-abc")
        );

        let me = profile("manageengine").unwrap();
        let (k, v) = platform_auth_header(&me, "api-key", "key-9").unwrap();
        assert_eq!((k.as_str(), v.as_str()), ("authtoken", "key-9"));

        let iv = profile("ivanti").unwrap();
        let (k, v) = platform_auth_header(&iv, "rest-api-key", "ref-7").unwrap();
        assert_eq!(
            (k.as_str(), v.as_str()),
            ("Authorization", "rest_api_key=ref-7")
        );

        let sw = profile("solarwinds").unwrap();
        let (k, v) = platform_auth_header(&sw, "samanage", "jwt-2").unwrap();
        assert_eq!(
            (k.as_str(), v.as_str()),
            ("X-Samanage-Authorization", "Bearer jwt-2")
        );
        assert!(platform_auth_header(&sw, "basic", "a:b").is_err());
    }

    #[test]
    fn list_urls_follow_each_platform_pagination() {
        let base = "http://127.0.0.1:9";
        let snow = profile("servicenow").unwrap();
        assert_eq!(
            list_url(&snow, base, 1),
            "http://127.0.0.1:9/api/now/v2/table/incident?sysparm_limit=100&sysparm_offset=100"
        );
        let helix = profile("helix").unwrap();
        assert_eq!(
            list_url(&helix, base, 0),
            "http://127.0.0.1:9/api/arsys/v1/entry/HPD%3AIncidentInterface?limit=100&offset=0"
        );
        let jira = profile("jira").unwrap();
        assert_eq!(
            list_url(&jira, base, 2),
            "http://127.0.0.1:9/rest/servicedeskapi/request?start=100&limit=50"
        );
        let me = profile("manageengine").unwrap();
        assert_eq!(
            list_url(&me, base, 1),
            "http://127.0.0.1:9/api/v3/requests?input_data=%7B%22list_info%22%3A%7B%22row_count%22%3A100%2C%22start_index%22%3A101%7D%7D"
        );
        let iv = profile("ivanti").unwrap();
        assert_eq!(
            list_url(&iv, base, 0),
            "http://127.0.0.1:9/api/odatav2/businessobject/incidents?$top=100&$skip=0"
        );
        let fr = profile("freshservice").unwrap();
        assert_eq!(
            list_url(&fr, base, 0),
            "http://127.0.0.1:9/api/v2/tickets?page=1&per_page=100"
        );
        let sw = profile("solarwinds").unwrap();
        assert_eq!(
            list_url(&sw, base, 1),
            "http://127.0.0.1:9/incidents.json?page=2&per_page=100"
        );
    }

    #[test]
    fn extraction_and_flattening_match_dossier_shapes() {
        // ServiceNow: {"result": [...]} with sys_id / sys_updated_on.
        let snow = profile("servicenow").unwrap();
        let recs = extract_platform_records(
            &snow,
            &json!({"result": [{"sys_id": "abc123", "number": "INC0001234", "short_description": "Down", "sys_updated_on": "2026-12-01 00:00:00"}]}),
        )
        .unwrap();
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0]["id"], "abc123");
        assert_eq!(recs[0]["updatedAt"], "2026-12-01 00:00:00");

        // Helix: {"entries": [{"id", "values": {...}}]}.
        let helix = profile("helix").unwrap();
        let recs = extract_platform_records(
            &helix,
            &json!({"entries": [{"id": "000000000000001", "values": {"Incident Number": "INC000000000701", "Description": "Printer down", "Status": "Assigned", "Last Modified Date": "2026-12-01T00:00:00.000+0000"}}]}),
        )
        .unwrap();
        assert_eq!(recs[0]["id"], "000000000000001");
        assert_eq!(recs[0]["Description"], "Printer down");
        assert_eq!(recs[0]["updatedAt"], "2026-12-01T00:00:00.000+0000");

        // Jira: {"values": [...]} with currentStatus + requestFieldValues.
        let jira = profile("jira").unwrap();
        let recs = extract_platform_records(
            &jira,
            &json!({"values": [{"issueKey": "HELPDESK-1", "summary": "VPN down", "currentStatus": {"status": "Open", "statusCategory": "NEW", "statusDate": "2026-12-01T00:00:00.000Z"}, "reporter": {"displayName": "Ada"}, "requestFieldValues": [{"fieldId": "description", "label": "Description", "value": "Tunnel drops."}]}], "isLastPage": true}),
        )
        .unwrap();
        assert_eq!(recs[0]["id"], "HELPDESK-1");
        assert_eq!(recs[0]["title"], "VPN down");
        assert_eq!(recs[0]["status"], "Open");
        assert_eq!(recs[0]["reporter"], "Ada");
        assert_eq!(recs[0]["description"], "Tunnel drops.");
        assert_eq!(recs[0]["updatedAt"], "2026-12-01T00:00:00.000Z");

        // ManageEngine: {"requests": [...], "list_info": {...}}.
        let me = profile("manageengine").unwrap();
        let recs = extract_platform_records(
            &me,
            &json!({"requests": [{"id": "7", "subject": "Mail down", "modified_time": 1796000000000i64}], "list_info": {"has_more_rows": false}}),
        )
        .unwrap();
        assert_eq!(recs[0]["updatedAt"], "1796000000000");

        // Ivanti: {"value": [...]} with RecID.
        let iv = profile("ivanti").unwrap();
        let recs = extract_platform_records(
            &iv,
            &json!({"value": [{"RecID": "02818A8426C9402E8DFE7C8D3132F783", "Status": "Active"}]}),
        )
        .unwrap();
        assert_eq!(recs[0]["id"], "02818A8426C9402E8DFE7C8D3132F783");

        // Freshservice: {"tickets": [...]} flat.
        let fr = profile("freshservice").unwrap();
        let recs = extract_platform_records(
            &fr,
            &json!({"tickets": [{"id": 42, "subject": "Wifi out"}]}),
        )
        .unwrap();
        assert_eq!(recs[0]["subject"], "Wifi out");

        // SolarWinds: {"incidents": [...]} with nested category.
        let sw = profile("solarwinds").unwrap();
        let recs = extract_platform_records(
            &sw,
            &json!({"incidents": [{"id": 5, "number": 101, "name": "DB slow", "category": {"id": 3, "name": "network.device-down"}, "updated_at": "2026-12-01T00:00:00Z"}]}),
        )
        .unwrap();
        assert_eq!(recs[0]["title"], "DB slow");
        assert_eq!(recs[0]["category"], "network.device-down");
        assert_eq!(recs[0]["updatedAt"], "2026-12-01T00:00:00Z");

        // A top-level array is accepted for any adapter.
        let recs = extract_platform_records(&sw, &json!([{"id": 1, "name": "x"}])).unwrap();
        assert_eq!(recs.len(), 1);
        // A body with no record array is a typed validation error.
        assert!(extract_platform_records(&sw, &json!({"nonsense": true})).is_err());
    }

    #[test]
    fn has_more_pages_uses_each_envelope() {
        let jira = profile("jira").unwrap();
        assert!(has_more_pages(&jira, &json!({"isLastPage": false}), 50));
        assert!(!has_more_pages(&jira, &json!({"isLastPage": true}), 50));
        let me = profile("manageengine").unwrap();
        assert!(has_more_pages(
            &me,
            &json!({"list_info": {"has_more_rows": true}}),
            100
        ));
        assert!(!has_more_pages(
            &me,
            &json!({"list_info": {"has_more_rows": false}}),
            100
        ));
        // Offset/page adapters: a full page means "maybe more", a short
        // page ends the run.
        let snow = profile("servicenow").unwrap();
        assert!(has_more_pages(&snow, &json!({"result": []}), 100));
        assert!(!has_more_pages(&snow, &json!({"result": []}), 3));
    }

    #[test]
    fn error_mapping_covers_the_platform_specials() {
        let sw = profile("solarwinds").unwrap();
        let e = platform_http_error(&sw, 406, "Not Acceptable", None);
        assert_eq!(e.code(), "version_unsupported");
        assert!(!e.retryable());
        // 429 honours Retry-After; without one, the profile default.
        let e = platform_http_error(&sw, 429, "", Some(12));
        assert_eq!(e.code(), "rate_limited");
        assert!(e.retryable());
        if let AdapterError::RateLimited {
            retry_after_secs, ..
        } = e
        {
            assert_eq!(retry_after_secs, 12);
        } else {
            panic!("expected RateLimited");
        }
        let me = profile("manageengine").unwrap();
        assert_eq!(me.default_retry_after_secs, 300);
        let e = platform_http_error(&me, 429, "", None);
        if let AdapterError::RateLimited {
            retry_after_secs, ..
        } = e
        {
            assert_eq!(retry_after_secs, 300);
        } else {
            panic!("expected RateLimited");
        }
        let snow = profile("servicenow").unwrap();
        let e = platform_http_error(&snow, 401, "", None);
        assert_eq!(e.code(), "auth_failed");
        let e = platform_http_error(&snow, 404, "", None);
        assert_eq!(e.code(), "not_found");
    }

    #[test]
    fn default_mappings_exist_for_seven_adapters_only() {
        for key in D12_ORDER {
            let def = default_mapping_definition(key, "incident");
            if *key == "smax" {
                assert!(def.is_none(), "SMAX must have no default mapping");
            } else {
                let def = def.unwrap_or_else(|| panic!("{key} needs a default incident mapping"));
                assert_eq!(def["aggregate"], "incident");
                assert!(!def["fields"].as_array().unwrap().is_empty());
                assert_eq!(def["requiredCanonical"], json!(["title"]));
                // Every field is inbound + external-owned (S-01/S-03),
                // and every non-extension canonical is a real canonical
                // incident field (a "status" here would fail mapping
                // validation at create time — the incident lifecycle
                // field is "lifecycleState").
                let allowed = crate::itsm_step7::canonical_fields("incident");
                for f in def["fields"].as_array().unwrap() {
                    assert_eq!(f["direction"], "inbound", "{key}: {}", f["source"]);
                    assert_eq!(f["owner"], "external", "{key}: {}", f["source"]);
                    assert_ne!(f["canonical"], "approvalState");
                    assert_ne!(f["canonical"], "executionState");
                    assert_ne!(f["canonical"], "verificationState");
                    let canonical = f["canonical"].as_str().unwrap();
                    if canonical == "extensions" {
                        let ext_key = f["extensionKey"].as_str().unwrap_or("");
                        assert!(
                            ext_key.starts_with(&format!("{key}.")),
                            "{key}: extension key '{ext_key}' must be namespaced '<platform>.<field>'"
                        );
                    } else {
                        assert!(
                            allowed.contains(&canonical),
                            "{key}: '{canonical}' is not a canonical incident field"
                        );
                    }
                }
            }
        }
        assert!(default_mapping_definition("servicenow", "change").is_none());
        assert!(default_mapping_definition("nope", "incident").is_none());
    }

    #[test]
    fn discovery_promotes_only_the_probed_read() {
        let snow = profile("servicenow").unwrap();
        let caps = discovered_capabilities(&snow, &ProbeOutcome::Ok);
        let read = caps
            .iter()
            .find(|(c, _, _, _)| c == "incidents.read")
            .unwrap();
        assert_eq!(read.1, "supported_verified");
        assert_eq!(read.2, "live probe against this instance");
        // Webhooks stay unsupported; dossier states are kept, never
        // upgraded by the probe.
        let wh = caps.iter().find(|(c, _, _, _)| c == "webhooks").unwrap();
        assert_eq!(wh.1, "unsupported");
        let denied = discovered_capabilities(&snow, &ProbeOutcome::PermissionDenied(403));
        let read = denied
            .iter()
            .find(|(c, _, _, _)| c == "incidents.read")
            .unwrap();
        assert_eq!(read.1, "permission_denied");
        let down = discovered_capabilities(
            &snow,
            &ProbeOutcome::TemporarilyUnavailable("probe rate-limited (HTTP 429)".to_string()),
        );
        let read = down
            .iter()
            .find(|(c, _, _, _)| c == "incidents.read")
            .unwrap();
        assert_eq!(read.1, "temporarily_unavailable");
    }

    #[test]
    fn no_numeric_quota_is_coded() {
        // Documented limits exist only as informational notes; the
        // profiles carry no enforced quota field at all.
        for key in D12_ORDER {
            let p = profile(key).unwrap();
            assert!(
                !p.rate_limit_notes.is_empty(),
                "{key} must record its rate-limit position"
            );
        }
        assert!(profile("ivanti")
            .unwrap()
            .rate_limit_notes
            .contains("NOT coded"));
        assert!(profile("solarwinds")
            .unwrap()
            .rate_limit_notes
            .contains("NOT coded"));
        assert!(profile("freshservice")
            .unwrap()
            .rate_limit_notes
            .contains("NOT coded"));
    }
}
