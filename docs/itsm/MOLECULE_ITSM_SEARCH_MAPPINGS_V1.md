# Molecule ITSM Search Mappings v1

**Version:** 1 · **Date:** 2026-12-01 · **Step:** ITSM Step 6 (SQLite FTS5)
**Engine:** `rust/src/search.rs` (`RECORD_TYPES`, `build_document`,
`redact_text`) · **Table:** `search_mappings` (migration v8, seeded at
v1) · **Governing decisions:** S-19, D-10
**Status:** implemented and verified (11 stdio integration tests in
`rust/tests/itsm_step6_tests.rs`, 53 unit tests in `search.rs`).

This is the versioned allow-list for what the search index may
contain. **A field not on the allow-list is never indexed.** A new
module or a new field means a mapping review first, then a version
bump — never silent drift. Mapping changes bump the mapping version
for that record type (`search.mappings.update`, `search:admin`,
audited); documents indexed under an older version are a visible
drift signal (`search.status` → `staleMappingRows`; `health.list`
`search-index` entry degrades until reindex/reconcile).

## 1. Field mappings v1

`textFields` are indexed as full text (title weight 10.0, body 1.0).
`filterFields` are stored on the companion `search_documents` row
and usable as query filters (never full-text searched).
`neverIndexed` is the explicit exclusion list for the type — fields
that exist on the record but must never reach the index.

### incident

| | |
|---|---|
| textFields | `title`, `description` |
| filterFields | `status` (lifecycle_state), `priority`, `category`, `service`, `assignee` (assignee_id), `created_at` |
| neverIndexed | `resolution_notes`, `tags_json`, `impact`, `urgency`, `sla_policy_id`, `configuration_item_id`, `reporter_id`, `assignment_group`, `watchers_json`, `custom_fields_json`, `deleted_at`, `deleted_by` |
| notes | Owner is the reporter. `resolution_notes` is excluded in v1 (free-text resolution write-ups may contain pasted credentials); re-adding it needs a mapping review + redaction fixture. |

### change

| | |
|---|---|
| textFields | `title`, `description` |
| filterFields | `type` (change_type), `risk` (risk_level), `status` (lifecycle_state), `configurationItemIds` |
| neverIndexed | `risk_assessment`, `impact_assessment`, `implementation_plan`, `verification_plan`, `backout_plan`, `steps_json`, `template_id`, `requester_id`, `scheduled_start`, `scheduled_end`, `window_timezone`, `deleted_at`, `deleted_by` |
| notes | Plans/assessments/steps are excluded in v1 (long free text, often pasted from tickets with credentials). Owner is the requester; category is the change type. |

### problem

| | |
|---|---|
| textFields | `title`, `description`, `root_cause`, `workaround` |
| filterFields | `status` (lifecycle_state), `cause_category`, `owner` (owner_id), `created_at` |
| neverIndexed | `known_error` (INTEGER flag, not text — the known-error *text* is `root_cause`/`workaround`), `resolution_notes`, `trend_notes`, `impact_assessment`, `fix_change_id`, `investigation_team_json`, `deleted_at`, `deleted_by` |
| notes | Engine defect found by the Step 6 integration tests: `build_problem` originally read `known_error` as TEXT and every problem delivery failed (`Invalid column type Integer at index: 4`), so problems were never indexed. Fixed in the same step (commit `97694fa`); the integration suite now covers problems. |

### request

| | |
|---|---|
| textFields | `title`, `description`, `catalog_item_name` (looked up from `catalog_item_id`; the id itself is not text) |
| filterFields | `status` (lifecycle_state), `request_type`, `assignee` (assignee_id), `catalog_item_id`, `created_at` |
| neverIndexed | `requested_fields_json`, `fulfilment_evidence`, `cost`, `requested_for_id`, `approval_instance_id`, `deleted_at`, `deleted_by` |
| notes | `requested_fields_json` is excluded in v1 (arbitrary requester-supplied JSON, may contain credentials). |

### cmdb (CI)

| | |
|---|---|
| textFields | `name` (display_name, else name), `description`, safe scalar CI attributes, relationship names (both directions) |
| filterFields | `status`, `ci_class`, `site`, `criticality`, `owner` (owner_id), `created_at` |
| neverIndexed | `attributes_json.*secret*`, `attributes_json.*password*`, `attributes_json.*token*`, `attributes_json.*private*`, `attributes_json.*key*`, `attributes_json` (whole-blob), `deleted_at`, `deleted_by` |
| notes | Attributes are indexed per-key, never as a blob: an attribute whose key matches a secret-like glob is dropped before indexing. Relationship names are indexed (e.g. the name of a CI this CI depends on); relationship metadata is not. |

### knowledge

| | |
|---|---|
| textFields | `title`, `body`, `tags` (full text) |
| filterFields | `status` (state), `category`, `visibility`, `author` (author_id), `created_at` |
| neverIndexed | `reviewer_id`, `deleted_at`, `deleted_by` |
| notes | Indexed from the article's **current revision** only; older revisions are not indexed. Drafts are indexed (visibility is a filter, not an index gate — read permission still applies at query time). |

### audit

| | |
|---|---|
| textFields | `action`, `actor`, `record reference` (resource) |
| filterFields | `status` (action), `assignee` (actor), `owner` (actor), `created_at` |
| neverIndexed | `reason`, `prev_hash`, `hash`, `payload` (audit rows have no payload column; if one is ever added it is never indexed) |
| notes | Audit rows have **no events**: they are indexed by a sweep in the same catch-up (`search_index_state.last_audit_rowid` is the high-water mark). Documented deviation from pure event-driven indexing. The indexed body is `"<actor> <resource>"` only. |

### user

| | |
|---|---|
| textFields | `display_name`, `username` |
| filterFields | `status`, `created_at` |
| neverIndexed | `password_hash`, `mfa_secret_enc`, `recovery_codes_json`, `roles_json`, `last_login_at`, `status` (value — the filter above is the lifecycle string only) |
| notes | Display name + username ONLY. No credential material of any kind. Users are indexed from `molecule.security.user_created` / `user_updated` events (verified to exist in the Step 5 registry and to be emitted). There is **no** `molecule.security.user_deleted` event — no `users.delete` method exists — so a deleted user can only leave the index via reconcile/backfill, not via an event. |

### device (AAA client)

| | |
|---|---|
| textFields | `name`, `service`, `address` |
| filterFields | `status` (`enabled` / `disabled`), `service`, `created_at` |
| neverIndexed | `secret_enc`, `updated_at` |
| notes | Indexed from `molecule.network.aaa_client_changed` events (verified emitted by client add/update/disable/rotate). The client secret is never read by the indexer. The earlier "missing client events" gap note is closed: the event exists. |

### secret

| | |
|---|---|
| textFields | `name`, `kind`, `reference` |
| filterFields | `status` (`active`), `kind`, `created_at` |
| neverIndexed | `value_enc`, `id` (the UUID is the record id, not text) |
| notes | **Metadata only, never values.** The indexer never reads `value_enc`. Record id in search results is the secret's engine UUID; `number` is null. Indexed from `molecule.security.secret_created` / `secret_deleted` events. |

### role

| | |
|---|---|
| textFields | `name`, `description` |
| filterFields | `status` (`builtin` / `custom`), `created_at` |
| neverIndexed | `permissions` (the permission list is not searchable text) |
| notes | Indexed from `molecule.security.role_created` / `role_updated` / `role_deleted` events. Record id is the role name. |

## 2. What is NOT indexed, and why

| Excluded | Reason |
|---|---|
| Sessions | Ephemeral, no stable record: a session has no durable id to key a document by, and its content is a token. Indexing it would put credential material in the index. |
| Auth policies / AAA policies / auth settings | Settings, not records: they have no per-record lifecycle, no stable id, and no user-facing search use. Policy *changes* are visible through the audit trail (action/actor/reference only). |
| Event payloads (outbox) | The indexer re-fetches the authoritative record on every event and never trusts the outbox payload as content. Payloads may contain redacted-but-sensitive data; they are not index input. |
| Any field not listed in §1 | Not on the allow-list, never indexed. |

## 3. Redaction pattern list v1

Redaction is **fail-closed** (`redact_text` in `search.rs`,
`REDACTION_VERSION = 1`). Text is redacted before indexing;
a redaction failure is a TERMINAL delivery outcome — the event
dead-letters immediately and the record is never indexed
unredacted. Replacements are the literal string `[REDACTED]`;
redacted content is absent from the index, not masked. Indexing
errors log record ID + type + reason only — never record content.

| # | Pattern | Behaviour |
|---|---|---|
| R1 | PEM blocks (`-----BEGIN … PRIVATE KEY-----` … `-----END …-----`) | Whole block replaced. An unterminated `BEGIN` (no matching `END`) is a **failure** (Terminal), not a partial redact. |
| R2 | `key = value` / `key: value` for keys `password`, `passwd`, `pwd`, `token`, `api_key`, `apikey`, `api-key`, `secret`, `auth`, `access_token`, `refresh_token`, `client_secret`, `private_key`, `session_token`, `bearer` | The value (quoted or bare, to end of line / whitespace / `,` / `;`) is replaced; the key name is kept so the field stays searchable by name. Earliest match wins across all keys (a later key must not shadow an earlier secret — defect found by the unit tests). |
| R3 | `Bearer <token>` (any case) | Token replaced. Covers bare mentions; `Authorization: Bearer …` is already covered by R2. |
| R4 | API-key prefixes with ≥ 8 trailing token chars: `AKIA…` (AWS), `ghp_`/`gho_`/`ghu_`/`ghs_`/`ghr_`/`github_pat_…` (GitHub), `sk-`/`sk_live_`/`sk_test_` (OpenAI/Stripe-shaped), `xoxb-`/`xoxp-`/`xoxa-`/`xoxr-`/`xoxs-` (Slack), `AIza…` (Google), `SG.…` (SendGrid) | Whole token replaced. |
| R5 | High-entropy tokens: runs of ≥ 20 characters with ≥ 3 of 4 character classes (lower, upper, digit, symbol) and containing both a letter and a digit | Replaced. Ordinary long words (single-class) are not touched. |
| R6 | TOTP / recovery-code shapes: lines mentioning `totp`/`otp`/`recovery code` with a 6-digit code, or grouped codes (`XXXX-XXXX-XXXX…`) | The code is replaced; the surrounding words stay. |

**Fixtures in the test suite** (unit tests in `search.rs`,
integration tests in `rust/tests/itsm_step6_tests.rs`): a realistic
secret pasted into a ticket description (`password=…`,
`AKIA…` token) is never searchable by value and never appears in
snippets; an unterminated PEM block dead-letters the
`search-indexer` delivery (visible in `events.dlq.list`).

**Known limits (v1, not defects):** redaction is pattern-based,
not a secret scanner — a novel secret shape with no matching
pattern is not caught by R1–R6 (the allow-list in §1 is the
primary defence: only listed fields are indexed at all). The
pattern list is versioned; adding a pattern bumps
`REDACTION_VERSION` and is recorded in `search.status`.

## 4. Schema / versioning

- `search_mappings` (migration v8): one row per record type —
  `record_type` (PK), `mapping_version`, `text_fields_json`,
  `filter_fields_json`, `never_indexed_json`, `updated_at`,
  `updated_by`. Seeded at v1 for all 11 types.
- `search_schema_versions`: `provider = 'fts5'`, `schema_version = 1`,
  tokenizer `unicode61 remove_diacritics 2`, `prefix = '2 3 4'`,
  BM25 title weight 10.0 / body 1.0.
- `search_documents.schema_version` is the mapping version the
  document was indexed under. `schema_version != mapping_version`
  is the stale-drift signal (`staleMappingRows` in status/health).
- FTS5 table `search_documents_fts` (Design B): one FTS5 table +
  companion `search_documents`; standalone FTS5 + worker sync; **no
  SQLite triggers**. FTS5 rowid is aligned with the companion table;
  rowids are never exposed (results carry the engine record id +
  human number). Bundled SQLite version is reported in
  `search.status` (`sqliteVersion`, verified `3.54.1` in the sandbox
  smoke test).

## 5. Future modules (TODO, not indexed data)

| Module | Status |
|---|---|
| Network (devices, links, topologies) | Not indexed in v1. Needs a mapping review + allow-list before any network record is indexed. |
| Security (findings, policies) | Not indexed in v1. Same gate as network. |
| SLA policies / calendars | Not standalone documents in v1 (per consumer contract §5.1: SLA state is searchable via the owning record). A standalone SLA mapping needs a review. |
| Approvals | Approval metadata only via the audit rule (action/actor/record reference, never payloads). No standalone approval documents in v1. |
| Tasks (fulfilment tasks) | Not indexed in v1. `itsm.task.*` events are in the §5.1 subscription table but have no v1 mapping; indexing tasks needs a mapping review. |
| Catalog items | Catalog item *names* are indexed as part of request documents (§1, request). No standalone catalog documents in v1. |

## 6. Decisions recorded here (Step 6)

- **D-10 fallback** (consumer contract §5.1): ES primary when
  configured, FTS5 fallback with a visible "search degraded —
  Elasticsearch unavailable" notice; never serve stale ES results
  as current; both indexes maintained while ES is configured.
  Step 6 implements the FTS5 side only — the ES provider is a stub
  honestly reporting `not-configured` (Step 11).
- **Catch-up freshness:** `search.query` runs a bounded synchronous
  catch-up (pending search-consumer deliveries, cap 200/call;
  audit sweep, cap 200; backfill batch, cap 500) before the FTS5
  query and returns the remaining `lag`. Lag counts outbox rows
  with no `dispatched` search-indexer delivery (deliveries are
  created lazily, so counting deliveries alone reads 0 for
  emitted-but-undispatched events); dead-lettered events stay
  counted.
- **Audit sweep deviation:** audit rows have no events, so they are
  indexed by a sweep, not by the event stream. Documented deviation
  from pure event-driven indexing.
- **Sessions / auth policies not indexed** (§2, with reasons).
- **Client events gap closed:** `molecule.network.aaa_client_changed`
  exists and is emitted; no sweep gap for clients.
- **User-deleted gap (open):** no `molecule.security.user_deleted`
  event exists (no `users.delete` method). A deleted user leaves
  the index only via reconcile/backfill.
- **`itsm.incident.sla_breached` SUPERSEDED** in migration v8
  (`superseded_by = 'itsm.sla.breached'`), closing the Step 5
  registered-but-never-emitted alias.
- **Reindex is in-place** (delete scope + re-insert) in v1, not the
  FTS5 spec's shadow-table swap; recorded as a future optimisation
  for large corpora. It is audited, `search:admin`-gated,
  resumable, and verified by a post-rebuild reconciliation that
  must report zero remaining drift before completion.
- **Reconcile counts are repair counts:** `missing` / `stale` /
  `removed` count records found and repaired; `drift` is the
  *remaining* drift after repair (0 = consistent). A reconcile
  reporting `missing: 1, drift: 0` means one record was missing
  and was re-indexed — healthy, not an open defect.
- **Backfill redaction failures** are skipped (the record stays
  unindexed) and left as reconcile drift — visible, not silent.
  Neither reindex nor reconcile aborts on one poison record: the
  record is counted in `failed` (reconcile) / `skipped` (reindex)
  and in remaining `drift`, the run completes with status
  `completed-with-drift`, and the other records are still indexed
  (coordinator verification fix, 2026-12-01; regression test
  `poison_record_does_not_abort_reindex_or_reconcile`).
- **Audit sweep failures** advance the high-water mark past the
  failed row; the row stays unindexed until reconcile flags it
  (recorded as a Step 6 open item, not silent).

## 7. Elasticsearch mappings (Step 11 — extends v1, does not rebuild it)

The ES provider (`rust/src/elasticsearch.rs`, `es_mapping_json()`)
indexes exactly the same v1 allow-list as §1 — same fields, same
§2 exclusions, same §3 redaction (fail-closed, reusing Step 6
redaction). The ES mapping is the v1 allow-list translated to ES
types, in the versioned index `molecule_itsm_v1` (schema v1,
recorded in `search_schema_versions` under provider
`elasticsearch`).

- `dynamic: strict` at the mappings root (unknown fields are
  rejected, never silently indexed); `filters` is an `object` with
  `dynamic: false`.
- 1 shard / 0 replicas (single-node local deployment).
- Types: `molecule_id`, `source_id`, `record_type`, `status`,
  `assignee`, `owner`, `category` are `keyword`; `record_version`,
  `mapping_version` are `long`; `title`, `body` are `text`;
  `created_at`, `updated_at` are `date`.
- Doc id is `<record_type>:<molecule_id>` (deterministic,
  idempotent redelivery).
- Query shape (no prefix clause — see §8): phrases →
  `multi_match` type `phrase` on `title^10`/`body`; bare terms →
  one `multi_match` (`operator: and`, `fuzziness: AUTO`); filters
  as term filters + a `terms` filter on `record_type`; `_source:
  false` on search (candidates only — snippets and permissions are
  resolved in Rust from SQLite).

## 8. Parity differences, ES v1 vs FTS5 (Step 11, honest)

- **Prefix search has no ES v1 equivalent.** FTS5 `term*` prefix
  matching is not reproduced: `es_search_body` never builds a
  `prefix` query (unit test `es_search_body_has_no_prefix_clause`
  enforces this). A prefix query against ES returns nothing for
  the prefix term; against FTS5 it matches. Documented, not a bug.
- **Fuzzy matching is ES-only** (`fuzziness: AUTO`); FTS5 has
  none. Real-ES fuzzy behaviour is unverified (stub-approximated
  as exact substring in the Step 11 tests; live-cluster host step).
- **Ranking weights are the same** (title 10 / body 1) in both
  providers; the stub approximates ES scoring as title 10 / body 1.
- **A mapping change means a new index version + rebuild**, never
  an in-place mapping mutation (same rule as §4).
