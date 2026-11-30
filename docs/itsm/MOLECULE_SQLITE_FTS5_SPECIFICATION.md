# Molecule SQLite FTS5 Specification

> **Status: RESEARCH AND DOCUMENTATION ONLY — NOT IMPLEMENTED.**
> This document specifies the SQLite FTS5 search implementation
> for a future, separately approved phase. No FTS5 table, trigger,
> tokenizer configuration, or search code described here exists in
> Molecule today. Illustrative SQL/JSON is documentation only —
> not a migration and not code to run.
>
> Evidence labels: `[VERIFIED]` checked against the current repo;
> `[ASSUMPTION]` working assumption; `[RECOMMENDATION]` design
> recommendation; `[UNRESOLVED]` open decision.
> Note: this document deliberately makes no claim that depends on
> the Laya or Elasticsearch dossiers.

## 1. Purpose

This is the build specification for the default search provider:
SQLite FTS5. It pins down schema design, tokenizers, the
triggers-vs-worker decision, ranking, prefix/phrase handling,
incremental vs. rebuild behaviour, and retention — so that the
implementation phase has no ambiguity left that could silently
change search semantics.

## 2. Verified baseline `[VERIFIED]`

- System of record: single SQLite file `molecule.db` (WAL, `0600`,
  dir `0700`), owned by the Rust engine, via `rusqlite 0.43`
  (bundled SQLite).
- The bundled SQLite in `rusqlite 0.43` includes FTS5 (FTS5 is
  part of SQLite's standard build; the bundled feature builds
  SQLite from source). `[ASSUMPTION]` The exact SQLite version
  bundled by `rusqlite 0.43` in this repo supports FTS5 with the
  `unicode61` tokenizer and the `trigram` tokenizer — to be
  confirmed by a one-line check (`SELECT sqlite_version()` and a
  smoke FTS5 table) at implementation time. If FTS5 were
  unavailable in the bundled build, the fallback is a
  separately-built SQLite or the external-content approach — but
  no such problem is expected, and this document does not design
  for it beyond this note.
- No search, FTS5 table, trigger, or index exists today.
- The indexing worker and outbox are specified in
  `MOLECULE_SEARCH_PROVIDER_ARCHITECTURE.md` §5; this document
  specifies the FTS5 side of that pipeline.
- Audit is hash-chained; permissions are engine-enforced (13).

## 3. Schema design

### 3.1 One FTS5 table or one per record type?

`[RECOMMENDATION]` **One FTS5 table for all searchable documents**
(`search_documents_fts`), with filterable columns for record type
and facets, plus a companion content table holding the authoritative
reference (not the indexed text). Rationale: a single query can
rank across record types for global search; per-type filtering is
a column predicate; administration (rebuild, reconciliation) is one
operation. The alternative (one FTS5 table per record type) gives
per-type ranking tuning but multiplies administration and makes
global ranking across types ill-defined.

Illustrative schema (documentation only):

```sql
-- Companion table: one row per indexed document (the source of
-- truth for "what is indexed, at which version").
CREATE TABLE IF NOT EXISTS search_documents (
    molecule_id   TEXT NOT NULL,      -- stable Molecule ID, e.g. INC-0001
    record_type   TEXT NOT NULL,      -- incident | change | problem | ...
    record_version INTEGER NOT NULL,  -- source record version at index time
    title         TEXT NOT NULL,
    body          TEXT NOT NULL,      -- normalised, redacted text
    status        TEXT,
    severity      TEXT,
    priority      TEXT,
    service       TEXT,
    assignee      TEXT,
    actor         TEXT,
    workspace     TEXT,
    source_platform TEXT,
    created_at    TEXT NOT NULL,      -- ISO-8601 UTC
    updated_at    TEXT NOT NULL,
    indexed_at    TEXT NOT NULL,
    schema_version INTEGER NOT NULL,  -- mapping version that produced this row
    PRIMARY KEY (molecule_id)
);

-- FTS5 virtual table over the searchable text.
-- content= / contentless design decision: see §3.2.
CREATE VIRTUAL TABLE IF NOT EXISTS search_documents_fts USING fts5(
    title,
    body,
    record_type UNINDEXED,
    status UNINDEXED,
    severity UNINDEXED,
    priority UNINDEXED,
    service UNINDEXED,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3 4'
);
```

Notes:

- `UNINDEXED` columns are stored and filterable but not
  tokenised — they are facet/filter fields, not search text.
- `title` and `body` are the only tokenised columns. Column
  weighting (title > body) is applied at query time via the
  `bm25` column-weight parameters, not by duplicating text.
- The FTS5 table's rowid is aligned with `search_documents`
  (same rowid) so the two can be joined without a second lookup —
  `[UNRESOLVED]` whether to use `content=` external-content mode
  or a standalone FTS5 table synced by the worker; see §3.2.

### 3.2 External-content vs. standalone FTS5 table

Two designs, with a recommendation:

| Design | How it works | Pros | Cons |
|---|---|---|---|
| **A. External content** (`content='search_documents'`, `content_rowid='rowid'`) | FTS5 reads its text from `search_documents`; triggers keep it in sync | Single source of text; FTS5 never diverges from the companion table by construction | Trigger-based sync is the mechanism (§4) — and the outbox/worker design says indexing goes through the worker, not triggers; mixing the two is confusing |
| **B. Standalone FTS5 + worker sync (recommended)** | The indexing worker writes both `search_documents` and the FTS5 table in one transaction | One indexing path (the worker) for both providers; no triggers; the worker is the single writer; rebuild is "delete + re-insert via worker" | The worker must keep the two in sync — mitigated by writing both in the same transaction and by reconciliation (§7) |

`[RECOMMENDATION]` Design B. It keeps exactly one indexing
mechanism (the worker) for FTS5 and Elasticsearch alike, which is
the architecture doc's core invariant. Design A is documented here
so the choice is explicit and reviewable, not because it is
planned.

### 3.3 Stable Molecule IDs

`[RECOMMENDATION]` Every indexed document is keyed by the
record's stable Molecule ID (the same ID the UI, audit, and API
use — e.g. `INC-0001`). The FTS5 rowid is an internal
implementation detail and is never exposed outside the engine.
Search results return the Molecule ID; the engine re-fetches the
authoritative record by that ID (see provider architecture doc
§7). No search result may carry a rowid, a SQLite-internal
identifier, or a provider-native document ID as its identity.

### 3.4 Schema / mapping versioning

`[RECOMMENDATION]` `schema_version` on every row is the version of
the per-record-type mapping that produced the document. A mapping
change (new field, changed tokenisation, changed redaction) bumps
the version; rows on an old version are re-indexed by
reconciliation/rebuild (§7), not left to drift. The current mapping
version per record type is recorded in a small metadata table
(`search_schema_versions`), so health can report "N documents on
old schema version" as a drift signal.

## 4. Triggers vs. worker (decision)

`[RECOMMENDATION]` **Worker, not triggers.** No SQLite triggers
sync the FTS5 table from domain tables.

Rationale:

1. The provider architecture (§5) already requires an outbox +
   worker so that FTS5 and Elasticsearch share one indexing path.
   Triggers would create a second, FTS5-only path that bypasses
   redaction, authorization metadata, version checks, retry, and
   dead-letter handling — every guarantee the architecture doc
   makes.
2. Triggers run inside the domain transaction: a slow or failing
   trigger slows or fails the user's write. The worker decouples
   indexing latency from write latency (with lag metrics making
   the decoupling visible).
3. Redaction cannot be a trigger's job: redaction rules are
   versioned, tested logic in Rust, not SQL string functions.
4. Deletion/retention propagation, reconciliation, and rebuild all
   need a worker anyway; triggers would duplicate that logic.

The only trigger-adjacent mechanism permitted is none. If a future
phase wants synchronous indexing for a specific low-volume class,
it must justify it against this section and keep the worker as the
reconciliation authority.

## 5. Tokenizers

`[RECOMMENDATION]`

- **Default tokenizer: `unicode61`** with `remove_diacritics 2`
  (diacritics removed for search, so "café" matches "cafe").
  Rationale: correct Unicode word segmentation for the Latin-
  script text Molecule handles (English-first, with European
  names/terms), no extra dependencies, well-understood behaviour.
- **Prefix indexes**: `prefix = '2 3 4'` — enables prefix queries
  (`term*`) for tokens of length ≥ 2. Cost: larger index; the
  trade-off is accepted because prefix search is a headline
  global-search behaviour ("type `bg` → `bgp`"). Prefix lengths
  below 2 are not indexed (single-character prefixes are noise).
- **Trigram tokenizer**: not the default. It is the fallback if
  substring (infix) search is later required; it roughly triples
  index size and changes ranking behaviour, so adopting it is a
  separate decision with a measured size/latency report.
  `[UNRESOLVED]` Whether any use case needs infix search at all —
  default assumption: no.
- **Case**: FTS5 `unicode61` is case-insensitive for ASCII by
  default; no custom case handling.
- **Stop words**: none configured initially (FTS5 has no default
  stop-word list for `unicode61`). `[UNRESOLVED]` Whether a small
  stop-word list is wanted for ranking quality — to be decided
  from real query logs, not in advance.

## 6. Ranking, prefix, and phrase handling

### 6.1 Ranking: BM25

`[RECOMMENDATION]` Ranking is FTS5 `bm25()` with column weights
favouring title over body. Illustrative query shape
(documentation only):

```sql
SELECT d.molecule_id, d.record_type, d.title,
       bm25(search_documents_fts, 10.0, 1.0) AS rank
FROM search_documents_fts
JOIN search_documents d ON d.rowid = search_documents_fts.rowid
WHERE search_documents_fts MATCH ?
  AND d.record_type IN (...)
ORDER BY rank
LIMIT ?;
```

- Weights (`10.0` for title, `1.0` for body in the illustration)
  are configuration, tuned from real usage, and recorded with the
  schema version — not hardcoded silently in the query builder.
- `bm25()` returns a negative number where more negative is more
  relevant; the Search API normalises this into a provider-native
  relevance score for display ordering only. The score is **never**
  presented to the user as a percentage, a confidence, or a
  quality claim — it is a ranking key.
- Cross-type ranking uses the same BM25 space (one table, §3.1),
  so a strong title match in a knowledge article can outrank a
  weak body match in an incident. That is intended global-search
  behaviour; per-type views re-rank within the type.

### 6.2 Prefix handling

- User input ending in an explicit prefix intent (or the global
  search box's "as-you-type" mode) is translated to `term*`
  queries against the prefix index (§5). Prefix queries are
  bounded: at most the configured number of prefix terms per query
  (suggestion: 5), and prefix terms shorter than 2 characters are
  not expanded.
- Prefix expansion happens in the Rust query builder, not by
  string-concatenating user input into MATCH syntax (see §6.4).

### 6.3 Phrase handling

- Quoted user input (`"bgp flap"`) becomes an FTS5 phrase query
  (`"bgp flap"` in MATCH syntax), matching the tokens adjacently
  and in order.
- Unquoted multi-word input is an implicit AND of terms by
  default (all terms must match), with an explicit OR available in
  advanced search. `[UNRESOLVED]` Whether the global box defaults
  to AND or to BM25-ranked OR — recommendation: AND for precision
  in a small corpus, revisited from query logs.

### 6.4 Query construction (injection safety)

`[RECOMMENDATION]` User input is **never** interpolated into MATCH
syntax. The Rust query builder parses user input into a structured
query (terms, phrases, prefix flags, field filters), validates
each term (length, characters, token count), and binds the
constructed MATCH string as a parameter. FTS5 MATCH syntax
characters in user input (`"`, `*`, `^`, `(`, `)`, `:`, `OR`,
`AND`, `NOT`, `NEAR`) are treated as literal text unless the
advanced-search UI explicitly constructs that operator. This is
the same discipline as prepared statements for SQL: the query
structure comes from code, only the terms come from the user.

## 7. Incremental vs. rebuild

### 7.1 Incremental (normal operation)

- The worker processes outbox events one by one (§5 of the
  architecture doc): insert / update (delete + insert, keyed by
  Molecule ID) / delete, each in a transaction that also marks
  the outbox row processed.
- Updates are version-aware: an event for record version N is
  applied only if the indexed version is < N; otherwise it is a
  no-op (out-of-order delivery is harmless).
- Incremental indexing is the only path in normal operation.
  There is no direct write to the FTS5 table from any module.

### 7.2 Rebuild (recovery / migration)

`[RECOMMENDATION]` Rebuild procedure:

1. Admin triggers a rebuild (audited, with confirmation) per
   provider (FTS5) and optionally per record type.
2. The worker (or a rebuild job using the same worker code)
   reads authoritative records in ID order, in batches
   (suggestion: 500/batch — `[UNRESOLVED]`), normalises/redacts
   each, and writes the FTS5 table.
3. Strategy: build into a shadow FTS5 table, then swap (rename)
   under a brief write lock, so reads keep working during the
   rebuild; on failure the old index stays live. For the small
   corpora Molecule expects, an in-place delete-and-reinsert is
   acceptable as a fallback — the choice is recorded at
   implementation time.
4. Progress is reported (records processed / total, ETA from
   batch timings); the rebuild is resumable from its last batch
   on interruption.
5. After a rebuild, reconciliation (§7.3) runs and must report
   zero drift before the rebuild is marked complete.
6. `OPTIMIZE`: after a large rebuild, run `INSERT INTO
   search_documents_fts(search_documents_fts) VALUES('optimize')`
   to merge b-tree segments; `optimize` is also run periodically
   (suggestion: nightly or after N thousand writes — the exact
   trigger is an implementation-time tuning decision, recorded
   with the schema version).

### 7.3 Reconciliation

- Periodic (suggestion: daily) and on-demand: compare
  `search_documents` (molecule_id + record_version) with the
  authoritative record set; re-queue missing/stale rows through
  the worker; remove rows whose record no longer exists.
- Reconciliation also verifies FTS5 integrity
  (`integrity-check` on the FTS5 table) and reports the result in
  index health.

## 8. Retention

`[RECOMMENDATION]` FTS5 retention follows the source record:

- When a source record is deleted (or its retention expires), the
  outbox `delete` event removes its FTS5 row (§6.5 of the
  architecture doc). The index must not retain deleted records.
- `search_documents` companion rows are deleted with the FTS5 row
  (same transaction).
- Processed outbox rows are retained for a bounded period
  (suggestion: 7 days) for lag/reprocessing observability, then
  pruned by a maintenance job.
- No separate FTS5 retention clock: retention is a property of
  the source record's module policy, and the index inherits it.
  `[UNRESOLVED]` Whether search history / saved searches have
  their own retention (per-user data; suggestion: user-deletable,
  pruned after 90 days of inactivity).

## 9. Performance and size (expectations, not guarantees)

`[ASSUMPTION]` Molecule corpora are small (thousands to low tens
of thousands of searchable records per deployment). On that
assumption:

- FTS5 with `prefix='2 3 4'` is expected to be a small multiple
  of the source text size; exact size must be measured at
  implementation time on a representative corpus and recorded.
- Query latency target (to be validated, not promised): p95 < 100 ms
  for global search on a representative corpus on a reference host.
- The worker's indexing throughput target: sustained outbox drain
  faster than the write rate that produced it, with lag (§6.4 of
  the architecture doc) as the observable proof.
- If measurement contradicts these expectations, the response is
  to report the measurement and revisit the tokenizer/prefix
  choices — not to silently adopt a heavier provider.

## 10. Open decisions

1. `content=` external-content vs. standalone table — recommended
   standalone (§3.2); confirm at implementation time.
2. Trigram/infix search: not by default (§5).
3. Stop-word list: none initially (§5).
4. Global-box default: AND vs. ranked OR (§6.3).
5. Rebuild batch size and shadow-vs-in-place strategy (§7.2).
6. `optimize` trigger (§7.2).
7. Search-history retention (§8).
8. Confirm bundled SQLite FTS5 availability by smoke test (§2).

## 11. Document control

- Author: Track F — research/documentation only. Date: 2026-12-01.
- Baseline: no FTS5 exists; `rusqlite 0.43` (bundled) in the repo.
- Companions: `MOLECULE_SEARCH_PROVIDER_ARCHITECTURE.md`,
  `MOLECULE_SEARCH_SECURITY_AND_INDEXING.md`.
