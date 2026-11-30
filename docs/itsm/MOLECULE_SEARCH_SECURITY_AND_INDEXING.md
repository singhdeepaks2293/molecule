# Molecule Search Security and Indexing

> **Status: RESEARCH AND DOCUMENTATION ONLY — NOT IMPLEMENTED.**
> This document is architecture for a future, separately approved
> phase. No indexer, redaction rule, outbox, or search security
> control described here exists in Molecule today. Nothing here
> claims search is built or that any record is indexed.
>
> Evidence labels: `[VERIFIED]` checked against the current repo;
> `[ASSUMPTION]` working assumption; `[RECOMMENDATION]` design
> recommendation; `[UNRESOLVED]` open decision;
> `[PENDING DOSSIER]` depends on the parallel Elasticsearch doc
> (`MOLECULE_ELASTICSEARCH_INTEGRATION.md`), which landed in
> `docs/itsm/` while this document set was being written; its
> verified facts have since been incorporated where cited (§4.3,
> §8). Anything still marked this way could not be verified even
> against the delivered dossier.

## 1. Purpose

Search is the most dangerous read path Molecule will add: an index
is a copy of operational data, optimised for finding things, and a
copy can leak what the original would not show. This document
defines how indexing is secured — what is indexed, what is
redacted, who may see what, how the index stays faithful to the
system of record, and how failures are handled — so that search
can never become a permission bypass or a secret leak.

## 2. Verified baseline `[VERIFIED]`

- System of record: single SQLite `molecule.db` (WAL, `0600`),
  Rust engine authoritative; 13 permissions engine-enforced;
  sessions opaque/revocable; audit hash-chained, no secrets in
  audit records.
- Secrets: AES-256-GCM; values returned once at creation, never
  listed; secret-store health honestly reports `degraded` on the
  `0600` key-file fallback.
- No search, no index, no outbox, no indexing worker exists.
- Current UI table filtering is client-side over engine-returned
  lists; it is not search and has no index to leak.

## 3. Threat model

`[RECOMMENDATION]` Assume:

| Threat | Example |
|---|---|
| Index as permission bypass | A Read-Only user searches and finds an incident (or a snippet) they may not read |
| Index as secret leak | A password/token pasted into a ticket description is indexed and returned in a snippet |
| Stale index misleads | A deleted or restricted record still appears in results |
| Snippet leak | A snippet shows a field (e.g. an assignee's note, a device address) the caller may not see |
| Saved-search sharing | A shared saved search exposes records to users who may not read them |
| Index tampering | Index content is modified to hide records or to inject false results |
| Outbox poisoning | A crafted domain event causes the indexer to index attacker-chosen content |
| Elasticsearch exposure | The optional cluster is reachable without auth/TLS, or its index is read directly, bypassing Molecule |
| Log leakage | Indexing errors log record content including secrets |

## 4. What is indexed, and what is never indexed

### 4.1 Per-record-type mappings (field allow-lists)

`[RECOMMENDATION]` Each record type has a versioned mapping that
names exactly which fields are indexed, as text and as filters.
Fields not on the allow-list are not indexed — the mapping is
allow-list-only, so a new field is unsearchable until its mapping
is reviewed and versioned. Illustrative mapping shape
(documentation only):

```json
{
  "recordType": "incident",
  "mappingVersion": 2,
  "textFields": ["title", "description"],
  "filterFields": ["status", "severity", "priority", "service", "assignee", "created_at"],
  "neverIndexed": ["reporter_credentials", "internal_notes_restricted"]
}
```

The full per-type field lists are specified at implementation time
with the module owners; the classes are fixed in the provider
architecture doc §8 (incidents, changes, problems, requests, CMDB,
knowledge, audit action/actor only, users directory fields,
devices/clients, secrets metadata only).

### 4.2 Never indexed (absolute)

- Passwords, tokens, session tokens, API keys, TOTP seeds,
  recovery codes, private keys, shared secrets (TACACS+/RADIUS
  client secrets), and any credential material.
- Secret *values* — secrets are searchable by metadata only
  (name, description, references), never by value.
- Any field the mapping marks `neverIndexed`, and any field not
  on the mapping's allow-list.
- Raw audit payloads that might contain sensitive data (audit is
  searchable on action/actor/record reference only).

### 4.3 Redaction

`[RECOMMENDATION]` Redaction is a Rust function applied to every
text field before indexing, with:

- **Pattern rules**: known secret shapes (e.g. `AKIA…`-style keys
  are not Molecule's, but generic high-entropy token patterns,
  `password = …`, `token: …`, PEM blocks, `Bearer …`) are removed
  or replaced with a placeholder. The pattern list is versioned,
  tested with fixtures (including realistic secrets pasted into
  ticket text), and reviewed at mapping-version changes.
- **Fail-closed**: if redaction fails (error, timeout, or an
  unparseable field), the document is **not indexed** and the
  event goes to dead-letter with the reason. It is never indexed
  unredacted "to keep search working".
- **Redaction is not masking in the index**: redacted content is
  absent from the document, not present-but-hidden. There is no
  query that can retrieve it from the index.
- **Logging**: indexing errors log the record ID, record type,
  and reason — never the record content.
- **Testing**: redaction fixtures (a corpus of ticket texts
  containing realistic secrets in varied formats) are part of
  the implementation's test suite; a redaction regression fails
  the build.

`[UNRESOLVED]` The exact pattern list and its maintenance owner —
to be defined with the mapping versions at implementation time.

## 5. Authorization metadata and permission-aware search

### 5.1 What the index carries

`[RECOMMENDATION]` Each indexed document carries authorization
metadata: the record's owning module, the permission(s) required
to read it, and the workspace/tenant scope where applicable. This
metadata is used for provider-side pre-filtering (§5.2) and is
kept current by version-aware re-indexing when a record's
visibility changes (a visibility change is a domain event that
produces an outbox row like any other update).

### 5.2 Three-layer enforcement (normative)

Search safety is enforced in three layers; no layer alone is the
boundary:

1. **Provider-side pre-filter.** The query sent to FTS5 or
   Elasticsearch includes the caller's authorization filter, so
   the provider returns only candidates the caller might see.
   This is performance/hygiene, not security.
2. **Engine re-fetch.** For each candidate, the engine re-fetches
   the authoritative record from SQLite by stable Molecule ID. If
   the record is gone, its version differs, or it has moved out
   of the caller's scope, the candidate is dropped.
3. **Permission revalidation.** The engine applies the same
   permission check as a direct read of that record, for the
   caller's session, before including it in results. This is the
   security boundary, and it is identical code to the direct-read
   check — not a parallel reimplementation.

`[RECOMMENDATION]` Results therefore contain only records the
caller may read, at the version the system of record holds now.
A candidate that fails layer 2 or 3 is dropped silently; the
response does not disclose how many results were hidden
(`[UNRESOLVED]` — recommendation: not disclosed, so result counts
cannot be used to probe for hidden records).

### 5.3 Snippets

`[RECOMMENDATION]` Snippets are built from the re-fetched
authoritative record's *permitted* fields, not from raw index
content. A snippet may show only fields the caller may read; a
field the caller may not see contributes no snippet text, even if
it matched the query. Snippet length is bounded, and snippet
construction escapes content for display (no HTML/JS from index
content is executed).

### 5.4 Saved searches and history

- **History**: per-user, private by default, stored per user in
  the engine; a user sees only their own history.
- **Saved searches**: named, per-user by default. Sharing a saved
  search with a role (admin action) shares the *query*, not
  access: every run re-evaluates permissions for the current
  caller (§5.2). A shared saved search that matches records the
  runner may not read returns only the records they may read.
- Saved-search definitions themselves must not contain secrets;
  a saved search containing credential-like text is refused at
  save time (validated like any other user input).

## 6. Indexing pipeline (security view)

```
Domain transaction → Outbox (same txn) → Worker
  → re-fetch authoritative record → normalise (allow-list)
  → redact (fail-closed) → attach authz metadata
  → version-aware upsert/delete per provider → mark processed
```

`[RECOMMENDATION]` Security properties of the pipeline:

- **Same-transaction outbox**: no record change without an
  indexing event; no indexing event without the record change
  (§5.1 of the provider architecture doc).
- **Worker re-fetches**: the worker never trusts the outbox
  payload as record content; it reads the authoritative record.
  A poisoned outbox row can at most cause a re-fetch of a real
  record.
- **Single writer**: only the indexing worker writes the indexes.
  Modules, the renderer, and admin tools never write index rows
  directly.
- **Idempotency**: same event twice = same effect (keyed by
  Molecule ID + record version).
- **Version-aware**: older versions never overwrite newer ones;
  deletes honour version ordering.
- **Retry / dead-letter**: transient failure → bounded retry with
  backoff; permanent failure (incl. redaction failure) →
  dead-letter immediately, visible in health, reprocessable by an
  admin, never silently dropped; a poison event never blocks the
  queue.
- **Durable queue**: the outbox is SQLite and survives restarts;
  there is no in-memory-only indexing queue.

## 7. Deletion, retention, and reconciliation

`[RECOMMENDATION]`

- **Deletion propagation**: a domain delete (or retention expiry)
  writes an outbox `delete` event; the worker deletes the document
  from every provider. The index must not retain what the system
  of record has deleted — verified by reconciliation, not assumed.
- **Retention**: index retention inherits the source record's
  module retention policy. There is no separate index retention
  clock that could keep a deleted record searchable.
- **Reconciliation**: periodic (suggestion: daily) and on-demand
  comparison of the authoritative record set vs. the index (by ID
  + version); repairs drift (re-queue missing, remove stale,
  re-index mismatched). Results are recorded and visible in index
  health.
- **Rebuild**: full rebuild is an audited admin operation, per
  provider and per record type, with progress reporting, resumable,
  and verified by a post-rebuild reconciliation reporting zero
  drift (see the FTS5 spec doc §7.2 for the FTS5 procedure).
- **Schema/mapping versioning**: index schema (FTS5) and mapping
  (Elasticsearch) versions are recorded; a version change triggers
  a planned rebuild/reindex; rows on an old version are a visible
  drift signal in health.

## 8. Elasticsearch-specific security

`[RECOMMENDATION]` (Applies only in the optional Elasticsearch
profile. Version/licence facts per the delivered dossier
`MOLECULE_ELASTICSEARCH_INTEGRATION.md` — see §8 below and the
provider architecture doc §4.3.)

- **Security tiers**: security is on by default and free in Basic
  (TLS on transport + HTTP, auto-generated CA/certificates, native
  auth, RBAC, API keys — per the dossier §5). The features Molecule
  would most want for multi-tenant safety — **field/document-level
  security and audit logging — are Platinum/Enterprise (paid)**,
  so Molecule must enforce permissions in its own Rust layer and
  revalidate against SQLite (§5.2), never by relying on
  Elasticsearch's paid row/column controls.
- **Never authoritative**: Elasticsearch holds a copy for search
  only. All reads of protected content go through the engine's
  re-fetch + revalidation (§5.2); Elasticsearch is never queried
  directly by a module, the renderer, or a user.
- **Transport**: TLS to the cluster where the cluster is not
  loopback-local; plaintext to a remote cluster is refused.
- **Authentication**: the cluster requires authentication (API key
  or basic auth over TLS, per operator configuration). Credentials
  are engine secrets (AES-256-GCM, once-only display), never in
  config files in plaintext, never in the renderer, never in logs.
- **Network exposure**: the cluster must not be exposed beyond
  what the operator intends; the Molecule documentation must state
  the required network posture (loopback or a private network
  segment with auth + TLS) and must not present an unauthenticated
  open cluster as a supported configuration.
- **Index isolation**: Molecule's indices are namespaced
  (suggestion: `molecule-*` prefix) and the credentials Molecule
  uses have only the privileges the provider needs (index/read on
  those indices), not cluster-admin.
- **Outage**: cluster failure degrades search (fallback to FTS5
  where configured, or "search unavailable") and never blocks
  login, incident, change, or approval (§7 of the provider
  architecture doc).
- **Deletion in Elasticsearch**: deletes propagate via the worker
  like any other provider; a cluster that cannot confirm a delete
  is a reconciliation finding, not a silent success.

## 9. Index integrity and audit

`[RECOMMENDATION]`

- **FTS5 integrity**: periodic `integrity-check` on the FTS5
  table, reported in index health (see FTS5 spec doc §7.3).
- **Tamper visibility**: the index is not the audit log and is
  not hash-chained; tampering with the index is detected by
  reconciliation (index vs. authoritative records), not by a
  chain. A reconciliation finding of unexplained drift is a
  security-relevant event and is audited.
- **Audited operations**: provider enable/disable and routing
  changes; mapping/schema version changes; rebuilds;
  reconciliation runs with drift found; dead-letter reprocessing;
  redaction-pattern changes. Audit records carry IDs, versions,
  and reasons — never record content or secrets.
- **No secrets in audit**: indexing audit entries follow the
  existing rule (no secrets in any audit record).

## 10. Search UI — security requirements

`[RECOMMENDATION]`

- Global and advanced search show the active provider and a
  degraded/fallback indicator when applicable.
- Filters (module/record type, date, status, severity, priority,
  user, device, service, source platform, workspace) are
  permission-aware: a filter value the caller may not see yields
  no results for it, and the UI does not enumerate values the
  caller may not see (e.g. a user filter dropdown lists only users
  the caller may list).
- The UI never offers a control that implies access the caller
  lacks, and never displays a result count that includes records
  the caller may not read.
- Index management, provider configuration, rebuild, and
  dead-letter reprocessing are admin-only, confirmed, and audited.

## 11. Risks and trade-offs

| Risk | Response in this design |
|---|---|
| Secret pasted into a ticket gets indexed | Allow-list + fail-closed redaction + fixtures; secrets absent, not masked |
| Search bypasses permissions | Three-layer enforcement; revalidation is the boundary; snippets from permitted fields only |
| Stale index shows deleted/restricted records | Version-aware updates; re-fetch at query time; reconciliation; deletion propagation |
| Elasticsearch as a bypass | Never authoritative; no direct access; TLS + auth; namespaced indices; least privilege |
| Poison event blocks indexing | Dead-letter + skip; queue continues |
| Redaction list goes stale | Versioned patterns; fixtures; review at mapping changes |

## 12. Open decisions

1. Exact redaction pattern list and owner (§4.3).
2. Whether hidden-result counts are disclosed (§5.2).
3. Reconciliation cadence and lag thresholds (with the provider
   architecture doc §6.4).
4. Elasticsearch auth methods in the first profile (§8).
5. Elasticsearch version, licence, and compatibility facts:
   resolved in outline by the delivered dossier (§8). Still open:
   OpenSearch-vs-Elasticsearch evaluation and the pinned version's
   re-verification at implementation time.

## 13. Document control

- Author: Track F — research/documentation only. Date: 2026-12-01.
- Baseline: no search/index/outbox exists; engine authority, audit,
  and secrets handling as verified.
- Companions: `MOLECULE_SEARCH_PROVIDER_ARCHITECTURE.md`,
  `MOLECULE_SQLITE_FTS5_SPECIFICATION.md`.
