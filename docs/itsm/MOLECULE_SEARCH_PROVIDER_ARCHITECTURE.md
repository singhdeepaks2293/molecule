# Molecule Search Provider Architecture

> **Status: RESEARCH AND DOCUMENTATION ONLY — NOT IMPLEMENTED.**
> This document is architecture for a future, separately approved
> phase. No search provider, search API, index, or search UI
> described here exists in Molecule today. Nothing here claims
> search is built, tested, or available.
>
> Evidence labels: `[VERIFIED]` checked against the current repo;
> `[ASSUMPTION]` working assumption; `[RECOMMENDATION]` design
> recommendation; `[UNRESOLVED]` open decision;
> `[PENDING DOSSIER]` depends on the parallel Elasticsearch doc
> (`MOLECULE_ELASTICSEARCH_INTEGRATION.md`). It landed in
> `docs/itsm/` while this document set was being written and its
> verified facts have since been incorporated where cited
> (§4.3, §11); anything still marked this way could not be
> verified even against the delivered dossier.

## 1. Purpose

Molecule needs one search: a single Search API that every module
uses — incidents, changes, problems, requests, CMDB, knowledge,
audit, users, devices, secrets metadata — backed by a provider
that can be swapped without touching the modules. The local
default is SQLite FTS5. An advanced/enterprise profile may use
Elasticsearch. The architecture's job is to make that swap safe:
providers are never authoritative, search never bypasses
permissions, and an Elasticsearch outage never blocks Molecule.

## 2. Verified baseline `[VERIFIED]`

- System of record: single SQLite file `molecule.db` (WAL, `0600`),
  owned by the Rust engine. All authoritative reads come from it.
- Engine authority: 13 permissions, engine-enforced; sessions
  opaque and revocable; audit hash-chained.
- No search exists: no FTS5 tables, no search API, no index, no
  search UI. Current table filtering in the UI is client-side over
  lists the engine returns (see README Phase B).
- **No event outbox exists yet.** The indexing architecture in §5
  depends on an outbox that the shared event infrastructure track
  must deliver; until it exists, indexing cannot be built as
  specified here. This document specifies the consumer contract
  the outbox must satisfy, it does not build the outbox.
- No Elasticsearch is installed, configured, or licensed in this
  repo. Version/licence facts are now established by the delivered
  dossier `MOLECULE_ELASTICSEARCH_INTEGRATION.md` (see §4.3).

## 3. Principles

1. **One Search API.** All modules use the shared Search API. No
   module calls Elasticsearch (or FTS5) directly — ever. A module
   that queries an index directly is a defect.
2. **Providers are never authoritative.** The index is a finding
   aid. The authoritative record is always re-fetched from SQLite
   (or from the module's authoritative store) and permissions are
   revalidated before protected content is shown (see §7).
3. **Local default.** SQLite FTS5 is the default provider. It
   works offline, with no extra service, on every Molecule install.
4. **Elasticsearch is optional.** It is an advanced/enterprise
   profile choice, never a requirement, never the default. Molecule
   installs, runs, logs in, and manages incidents/changes/
   approvals with Elasticsearch absent, stopped, or broken.
5. **Permission-aware at every layer.** Indexing records
   authorization metadata; queries are permission-filtered; results
   are revalidated at display time. Search must never be the hole
   through which a Read-Only user reads something they may not.
6. **No secrets in any index.** Passwords, tokens, secrets, and
   private keys are never indexed (see the security/indexing
   companion doc). An index that contains a secret is a data
   incident.
7. **Durable, idempotent, reconcilable indexing.** Indexing is a
   queue with retries, a dead-letter path, version-aware updates,
   and a reconciliation/rebuild path — not a fire-and-forget
   trigger.

## 4. Provider abstraction

### 4.1 The Search Provider interface

`[RECOMMENDATION]` Every provider implements the same interface,
in Rust, behind the engine's JSON-RPC boundary:

- `providerId`, `providerVersion`, `capabilities()` — what the
  provider supports (prefix search, phrase search, faceting,
  ranking model, per-field search, fuzzy matching, languages).
- `index(document) / update(document) / delete(documentId)` —
  idempotent upserts/deletes, version-aware (see §6).
- `search(query) → ranked results` — results carry the stable
  Molecule ID, record type, relevance score (provider-native,
  never presented as a calibrated probability), snippet with
  match highlights, and the indexed version.
- `health() → available / degraded / unavailable` with lag metrics
  (see §6.4) and a reason.
- `reconcile()` / `rebuild()` — administrative operations (§6.5).

### 4.2 SQLiteSearchProvider (default)

- Backed by SQLite FTS5 in the same `molecule.db` (or a companion
  search database — see the FTS5 specification doc for the schema
  decision and its trade-offs).
- Full specification: `MOLECULE_SQLITE_FTS5_SPECIFICATION.md`.
- Capabilities: tokenised full-text search, prefix and phrase
  queries, BM25 ranking, per-module record-type filtering. No
  separate service, no network, no extra licence.
- Limits (honest): single-node, single-writer characteristics of
  SQLite; no distributed search; ranking is BM25, not
  learning-to-rank. These limits are acceptable for the local-first
  product and are the reason the Elasticsearch profile exists —
  not a reason to over-engineer the default.

### 4.3 ElasticsearchSearchProvider (optional, advanced/enterprise)

- Backed by an external Elasticsearch cluster (self-hosted by the
  operator, or an operator-managed service — never a Molecule-
  bundled cloud dependency).
- Version and licence (delivered dossier
  `MOLECULE_ELASTICSEARCH_INTEGRATION.md`, verified 2026-12-01):
  current version **9.5.7** (released 2026-11-23); 9.x is the
  current line, 8.19.x the maintained previous line; pin an exact
  patch version, never `latest` (the Docker image publishes no
  `latest` tag). Licence: the default distribution is **Elastic
  License 2.0** (source-available, not OSI-approved; source is
  triple-licensed ELv2 / SSPL / AGPLv3 for the free portions). The
  last Apache 2.0 Elasticsearch is 7.10.2 (2021, unsupported — do
  not pin it to recover Apache 2.0). ELv2 permits commercial use
  and embedding/redistribution inside Molecule's own application,
  but **forbids offering Elasticsearch to third parties as a hosted
  or managed service**; bundling needs a licence review, and the
  ELv2 text must be read before any bundling decision. **OpenSearch
  (Apache 2.0) is the permissively-licensed alternative to evaluate
  before any bundling commitment** — not a drop-in replacement
  (API drift since the 7.10.2 fork; Elastic clients refuse
  non-Elasticsearch servers). This is research, not legal advice.
- Footprint (dossier §4, Molecule estimates not vendor specs): a
  JVM service with bundled OpenJDK; heap ≤ 50% of available RAM;
  `vm.max_map_count` floor 262144, file descriptors ≥ 65,535.
  Realistic local-desktop budget: 2 GiB container (1 GiB heap) at
  the low end, 4 GiB recommended, 8 GiB comfortable. On an 8 GB
  host a 4 GiB ES container plus the rest of Molecule is already
  tight — the strongest practical argument for keeping ES off by
  default. Dossier recommendation (§7.9): separately-managed
  external service first; optional local deployment (pinned Docker
  image, loopback-only, single node) second; never bundled as a
  mandatory or default-on component of the Molecule installer.
- The provider translates the Search API into Elasticsearch
  queries and translates results back into the provider-
  independent result shape. It must not expose Elasticsearch-
  specific query syntax to modules or to the UI search box.
- Mapping/schema versioning: index mappings are versioned
  alongside the provider; a mapping change is a versioned
  migration with reindexing, not an in-place edit.
- Secure transport/auth: TLS to the cluster and authentication
  (API key or basic auth over TLS, per operator configuration) are
  mandatory where the cluster is not loopback-local; credentials
  are engine secrets (AES-256-GCM), never in config files in
  plaintext and never in the renderer. `[UNRESOLVED]` The exact
  auth methods supported in the first Elasticsearch profile.
- `[RECOMMENDATION]` The Elasticsearch provider must degrade to
  the SQLite provider (or to "search unavailable, records still
  browsable by list") on cluster failure — see §7. It must never
  fail a login, incident creation, change, or approval because
  search is down.

### 4.4 Provider selection and fallback

`[RECOMMENDATION]` Provider selection is deployment
configuration, changeable only by an authorised admin, audited,
and visible in health/UI:

- Default: `sqlite-fts5`. No configuration needed.
- Advanced profile: `elasticsearch`, with connection settings.
- Fallback rule: if the configured provider is unhealthy, the
  Search API reports search degraded/unavailable for that
  provider and (where configured) falls back to the SQLite
  provider for queries — with the fallback visible in the UI
  ("showing SQLite results — Elasticsearch unavailable"), never
  silent. Fallback never changes which records are authoritative
  and never widens permissions.
- `[UNRESOLVED]` Whether fallback is automatic or requires the
  operator to enable it per deployment. Recommendation: automatic
  fallback to SQLite for reads, with a visible indicator, since
  the SQLite index is maintained alongside (see §5.4).

## 5. Indexing architecture

```
Domain transaction (SQLite, engine)
        │  commit
        ▼
   Event Outbox (SQLite table, same transaction)
        │  (shared event infrastructure — NOT YET BUILT)
        ▼
   Indexing Worker (Rust, in/near the engine)
        │  read outbox row → fetch authoritative record
        │  → normalise → redact → attach authz metadata
        ▼
   ┌──────────────────┬──────────────────────┐
   │ FTS5 index       │ Elasticsearch index  │
   │ (default)        │ (optional profile)   │
   └────────┬─────────┴──────────┬───────────┘
            ▼                    ▼
        Search API (Rust, permission-aware)
            ▼
        UI (global / advanced search)
```

### 5.1 Domain transaction → outbox

`[RECOMMENDATION]` The outbox is the contract between domain
writes and indexing:

- Every domain write that affects searchable data also writes an
  outbox row **in the same SQLite transaction** as the domain
  change. If the transaction rolls back, no outbox row exists; if
  it commits, the outbox row exists. There is no window in which a
  record changes without an indexing event.
- Outbox row: event ID, record type + stable Molecule ID, record
  version, operation (`create` / `update` / `delete`), timestamp,
  actor (for audit correlation, not for indexing decisions).
- The outbox is append-only until processed; processed rows are
  marked (not deleted immediately) so lag and reprocessing are
  observable. Retention of processed rows is bounded (suggestion:
  7 days, configurable).
- `[ASSUMPTION]` The outbox is delivered by the shared event
  infrastructure track (SQLite outbox, optional Kafka). This
  document assumes the SQLite outbox; Kafka, if adopted, is a
  transport for the same events and does not change the indexing
  contract.

### 5.2 Indexing worker

`[RECOMMENDATION]` A worker (in the engine process or a supervised
sidecar — `[UNRESOLVED]`, same decision family as the inference
hosting question) that:

1. Claims outbox rows in order (with a lease/claim marker so two
   workers cannot double-process, and so a crashed worker's rows
   are reclaimable).
2. Re-fetches the authoritative record from SQLite by ID (never
   trusts the outbox payload as the record content).
3. Normalises the record into a search document per the
   per-record-type mapping (see the security/indexing companion
   doc for the mapping rules).
4. Redacts secrets/credentials (same redaction rules as §6 of the
   security doc; redaction failure → the document is not indexed
   and the event goes to dead-letter, never indexed unredacted).
5. Attaches authorization metadata (which roles/permissions may
   see this record — as data, used for pre-filtering; the
   authoritative check still happens at query/display time, §7).
6. Upserts (or deletes) the document in each configured provider,
   version-aware (§6).
7. Marks the outbox row processed (or failed, with retry count).

### 5.3 Normalization / redaction / authorization metadata

- **Normalization**: field selection per record type, text
  extraction, tokenisation rules, language handling (default:
  the FTS5 tokenizer configured per the FTS5 spec doc). Dates,
  enums, and numeric fields are stored as filterable fields, not
  only as text.
- **Redaction**: deterministic, tested redaction (see companion
  doc). Secrets are excluded from the document entirely — not
  masked in the index, *absent*.
- **Authorization metadata**: the document carries the record's
  visibility basis (owning module, required permission(s), owning
  workspace/tenant where applicable). This enables provider-side
  pre-filtering; it is not the authorisation decision (§7).

### 5.4 Dual-write note

`[RECOMMENDATION]` When the Elasticsearch profile is enabled, the
worker writes to **both** providers (FTS5 as the always-on local
index, Elasticsearch as the advanced index), so fallback (§4.4)
is possible without a rebuild. The cost is double indexing work;
the benefit is that losing Elasticsearch never loses search. If
dual-write is judged too costly at implementation time, the
fallback is "search unavailable" rather than a silent downgrade
— the decision is recorded, not assumed.
`[UNRESOLVED]` Dual-write vs. single-write in the Elasticsearch
profile.

## 6. Indexing guarantees

### 6.1 Durable indexing queue

The outbox is the queue: it is SQLite, transactional, and survives
engine restarts. There is no in-memory-only indexing queue whose
contents vanish on crash.

### 6.2 Idempotent indexing

`[RECOMMENDATION]` Indexing the same event twice has the same
effect as indexing it once: upserts are keyed by stable Molecule
ID + record version, and a reprocessed event with the same version
is a no-op. The worker may safely reprocess after a crash.

### 6.3 Retry and dead-letter

- Transient provider failure → retry with bounded backoff
  (suggestion: up to 5 attempts over ~15 minutes, then dead-letter).
- Permanent failure (validation/redaction failure, unknown record
  type, schema mismatch) → dead-letter immediately, with the
  reason recorded. Dead-lettered events are visible in index
  health/UI, reprocessable by an admin after the cause is fixed,
  and never silently dropped.
- A poison event (one that always fails) must not block the queue
  behind it: the worker skips it to dead-letter and continues.

### 6.4 Version-aware updates and index health / lag

- Every indexed document carries the source record version. An
  update for an older version than the indexed one is ignored
  (out-of-order delivery is harmless). A delete for a version is
  honoured only if no newer version has been indexed since.
- **Index health** reports per provider: documents indexed,
  outbox depth (unprocessed rows), oldest unprocessed event age
  (lag), dead-letter count, last successful indexing time, last
  reconciliation result. Lag beyond a threshold (suggestion:
  5 minutes or 100 rows — `[UNRESOLVED]`) surfaces as a health
  warning, not a silent drift.

### 6.5 Deletion / retention propagation, reconciliation, rebuild

- **Deletion**: a domain delete writes an outbox `delete` event;
  the worker deletes the document from each provider. A retention
  expiry is a delete event, not a quiet TTL — the index must not
  retain what the system of record has deleted.
- **Reconciliation**: a periodic (and on-demand) job compares the
  authoritative record set with the index (by ID + version) and
  repairs drift: missing documents are re-queued, stale documents
  are removed, version mismatches are re-indexed. Reconciliation
  results are recorded and visible in index health.
- **Rebuild**: a full rebuild (re-index from authoritative records)
  is an audited admin operation, runnable per provider and per
  record type, with progress reporting. It is the recovery path
  after index corruption, mapping changes, or provider replacement.
- **Schema/mapping versioning**: index schema (FTS5) and mapping
  (Elasticsearch) versions are recorded per provider; a version
  change triggers a rebuild (or a reindex) as a planned operation,
  with the old index serving reads until the new one is ready
  where the provider supports it.

## 7. Query path and permission-awareness

`[RECOMMENDATION]` The query path is where search safety is
decided, in three layers:

1. **Provider-side pre-filter**: the query includes the caller's
   authorization metadata filter, so the provider returns only
   candidates the caller might see. This is a performance and
   hygiene filter, not the security boundary.
2. **Engine re-fetch**: for each candidate, the engine re-fetches
   the authoritative record from SQLite by stable Molecule ID.
   If the record is gone, changed, or its version differs from
   the indexed version, the candidate is dropped (or refreshed)
   — the index never overrides the system of record.
3. **Permission revalidation**: the engine checks the caller's
   permission for the record (same check as a direct read) before
   including it in results. A candidate the caller may not read
   is dropped silently (no "N hidden results" leak that reveals
   the existence of records — `[UNRESOLVED]` whether the count of
   hidden results is shown; recommendation: not shown).

Search results therefore contain only records the caller may read,
at the version the system of record holds now. Snippets are built
from the re-fetched record's permitted fields, not from raw index
content, so a snippet cannot leak a field the caller may not see.

## 8. Searchable data classes

`[RECOMMENDATION]` Searchable, per module (exact field lists are
per-record-type mappings in the companion doc):

| Class | Examples | Notes |
|---|---|---|
| Incidents | title, description, category, service, status, priority | Full text + filters |
| Changes | title, description, type, risk, status, CIs | Full text + filters |
| Problems | title, description, known-error text | Full text + filters |
| Requests | title, description, catalog item | Full text + filters |
| CMDB / CIs | name, type, attributes, relationships (names) | Text + attribute filters |
| Knowledge | title, body, tags | Full text; the highest-value class |
| Audit | action, actor, record reference | Filterable; text search on action/actor only — never on payloads that might contain sensitive data |
| Users | display name, username | Directory-style search; no credential fields |
| Devices / clients | hostname, address, client name | From the AAA client registry |
| Secrets | **metadata only** (name, description, references) | **Never secret values** |

**Never searchable**: secret values, tokens, passwords, private
keys, TOTP seeds, recovery codes, session tokens, credential
material pasted into any record (redacted at indexing, §5.3).

## 9. Search UI

`[RECOMMENDATION]` (Detailed UI design is a later phase; the
contract the UI must satisfy:)

- **Global search**: one box, all permitted record types, ranked
  results with type icons, snippets, and record links. Shows the
  active provider and a degraded/fallback indicator when
  applicable.
- **Advanced search**: per-field filters — module/record type,
  date range, status, severity, priority, user (actor/assignee),
  device, service, source platform, workspace — combined with
  full-text terms. Filters are permission-aware (a filter value
  the caller may not see returns no results for it).
- **Search history**: per-user recent searches (stored locally
  per user, not shared). **Saved searches**: named, per-user (and
  optionally shared with a role, by an admin); a saved search
  re-runs with the *current* caller's permissions, so sharing a
  saved search never shares access to records.
- **Provider configuration**: active provider, connection status,
  fallback state (admin-only controls).
- **Index management / health**: outbox depth, lag, dead-letter
  count, last reconciliation, rebuild controls (admin-only, with
  confirmation and audit).
- **Permissions**: search respects the caller's permissions
  throughout (§7); the UI never offers a filter or a saved search
  that would imply access the caller lacks.
- **Retention / reconciliation**: retention status per class and
  reconciliation controls, as in §6.5.

## 10. Risks and trade-offs

| Risk / trade-off | Response |
|---|---|
| Index as a permission bypass | Three-layer query path (§7); revalidation before display |
| Index as a secret leak | Redaction at indexing; secrets absent, not masked; tested fixtures |
| Elasticsearch outage blocks work | Providers never authoritative; ITSM works without search; fallback to FTS5 |
| Stale index misleads | Version-aware updates; lag metrics; reconciliation; re-fetch at query time |
| Dual-write cost | §5.4 decision; fallback value vs. indexing cost |
| Outbox not yet built | Indexing cannot ship as specified until the outbox lands; do not build a parallel ad-hoc trigger path |

## 11. Open decisions

1. Indexing worker hosting: in-engine vs. sidecar (§5.2).
2. Fallback automatic vs. operator-enabled (§4.4).
3. Dual-write vs. single-write in the Elasticsearch profile (§5.4).
4. Lag warning thresholds (§6.4).
5. Whether hidden-result counts are shown (§7).
6. Elasticsearch auth methods in the first profile (§4.3).
7. Elasticsearch version, licence, and mapping/compatibility facts:
   resolved in outline by the delivered dossier (§4.3). Still open:
   OpenSearch-vs-Elasticsearch evaluation, the pinned version's
   re-verification against Elastic's release/EOL pages at
   implementation time, and the exact auth methods (§4.3).

## 12. Document control

- Author: Track F — research/documentation only. Date: 2026-12-01.
- Baseline: no search, no outbox; SQLite + engine authority as verified.
- Companions: `MOLECULE_SQLITE_FTS5_SPECIFICATION.md`,
  `MOLECULE_SEARCH_SECURITY_AND_INDEXING.md`.
