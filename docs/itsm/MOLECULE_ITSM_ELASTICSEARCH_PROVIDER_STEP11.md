# Molecule ITSM — Elasticsearch Provider (Step 11)

**Status: implemented and verified against a loopback stub (2026-12-01).
Live-cluster verification is PENDING on the host — see §7.**

This is the Step 11 deliverable: the Elasticsearch provider behind
the Step 6 provider interface, Model B first. It extends the Step 5
event-stream consumer contract and the Step 6 FTS5 provider — it
does not rebuild either.

## 1. What was built

| Step 11 item (spec §20) | Where | Status |
|---|---|---|
| ES provider behind the Step 6 `SearchProvider` interface | `rust/src/elasticsearch.rs` (~2,000 lines), `rust/src/search.rs` (provider routing in `search_query`, mirror in `apply_record`, drain in `catch_up`) | Done |
| Event-driven indexing from the Step 5 outbox stream (idempotency by event id, replay from outbox, per-aggregate ordering) | `search.rs` `apply_event` → `apply_record` → `ElasticsearchProvider.index_document`; `sync_event_indexed` advances the ES last-indexed event id only when the record is actually in ES | Done, stub-tested |
| Versioned allow-list field mappings for ES, extending Step 6 mappings v1 | `es_mapping_json()` (`dynamic: strict`, 1 shard / 0 replicas, index `molecule_itsm_v1`, schema v1); `docs/itsm/MOLECULE_ITSM_SEARCH_MAPPINGS_V1.md` §7 | Done |
| S-19 rules for ES: secrets/tokens/passwords/keys never indexed under any setting; redaction fail-closed reusing Step 6 redaction; permission-aware results enforced in Rust; snippets rebuilt from the permitted record | `es_document_json()` (allow-list only); mirror path reuses `build_document` (which redacts); `search_query` re-fetches + re-validates every ES candidate in Rust before returning it | Done, stub-tested |
| D-10 degradation contract for real | `search_query` provider routing + `client_for_query` circuit breaker (30 s); `ES_DEGRADED_NOTICE` verbatim; `search.status` `degraded` + `degradationNotice` | Done, stub-tested |
| Index freshness observable | `health.list` `search-elasticsearch` entry; `search.status` ES block (state, per-type counts, last indexed event id, pending documents, last error, last probe, consecutive failures) | Done |
| Model B one-command local setup (pinned image, single node, loopback-only, dedicated volume, 4 GiB, explicit enable, never default-on) | `deploy/elasticsearch/docker-compose.yml` (ES 9.5.7) + `README.md` | Done as files; `docker compose up` **unverified** (no Docker in sandbox) |
| Model A operator-managed external path | `model: "a"` in configure; any https URL (plaintext non-loopback refused) | Done, stub-tested (closed-port probe → `unavailable`) |
| UI: status/health view shows ES state honestly; global search box surfaces the degradation notice | `src/renderer/pages/SearchStatus.tsx` (ES card + admin: configure/probe/rebuild/reconcile/disable), `Search.tsx` (D-10 banner), `GlobalSearchBox.tsx` (degraded badge) | Done, headless-verified (§6) |
| Typed IPC methods in apiVersion 1 | `search.elasticsearch.configure/getConfig/disable/probe/rebuild/reconcile` in `src/shared/ipc.ts` (`MoleculeApi` + types), preload pass-throughs, `api.ts` wrappers, `search.ts` normalizers | Done |
| Migration system (forward-only, checksummed) | Migration v13 (`search_elasticsearch_config/state`, `search_es_pending`, `search_es_doc_versions`, `elasticsearch` row in `search_schema_versions`) | Done, tested (fresh + v10→v13) |
| Audit every mutation | `search.elasticsearch.configure/disable/rebuild/reconcile` audited via the hash-chained audit | Done |
| Permissions per D-01 matrix | **No new permission** (Step 11 decision, recorded in the matrix note §3.10): all six ES methods require `search:admin` | Done, stub-tested |

## 2. ureq + rustls verification (conditional approval — condition met)

The user approved `ureq + rustls` conditionally on dependency
verification with proper cert validation (2026-12-01 ~11:54 IST).
Verification was performed FIRST in a throwaway crate
(`/tmp/ureq-verify`, outside the repo) before anything was added to
`rust/Cargo.toml`:

- Crate: `ureq = { version = "3", features = ["rustls"] }`,
  `serde_json`; cargo 1.100.0 / rustc 1.100.0.
- Resolved: **ureq 3.5.2 (MIT OR Apache-2.0)**, **rustls 0.23.46
  (Apache-2.0 OR ISC OR MIT)**, rustls-webpki 0.103.17 (ISC),
  **webpki-roots 1.0.12 (CDLA-Permissive-2.0)**, ring 0.17.14
  (Apache-2.0 AND ISC), ureq-proto 0.7.1. All permissive; no
  copyleft. 53 packages in the throwaway metadata.
- Behaviour, all PASS: plain HTTP GET against a loopback stub (200,
  body containing `9.5.7`); HTTPS to the plain-HTTP stub refused (no
  plaintext fallback); **self-signed certificate refused** via
  `openssl s_server` — `io: invalid peer certificate:
  Other(OtherError(CaUsedAsEndEntity))`.
- Conclusion: standard CA validation via webpki roots, no insecure
  defaults, no TLS pinning (D-14). The condition is demonstrably
  met, so the crate was added, pinned exactly:
  `ureq = { version = "=3.5.2", features = ["rustls"] }` in
  `rust/Cargo.toml` (do not float without re-running the
  verification).

## 3. Design decisions worth knowing

- **SQLite is authoritative, always.** FTS5 is never replaced: ES
  is the primary query path only when configured and reachable;
  every write mirrors to both. A rebuild/reconcile can always
  restore ES from SQLite.
- **ES results are candidates only.** `search.query` takes ES
  candidate ids, re-fetches each record from SQLite, re-validates
  the caller's `:read` permission per record class, and rebuilds
  snippets from the permitted record. The cluster never decides
  what a caller may see — this is why the paid field/document-level
  security tier is not needed (see the licence analysis).
- **Version guard, deletes win.** `search_es_doc_versions` records
  the indexed version per document. An older upsert never
  overwrites a newer indexed version; a delete with a version >=
  the stored version wins; a stale delete is skipped. Redelivery
  is idempotent by doc id (`<record_type>:<molecule_id>`).
- **Pending queue never silently drops.** A failed mirror queues
  the doc with exponential backoff (cap 300 s, 10 attempts, then
  it stays pending with its last error, visible in status and
  repairable by rebuild/reconcile). A successful probe resets
  pending rows to due immediately (Step 11 fix — recovery stalled
  on a backoff computed while the cluster was down).
- **Counts stay fresh without network.** After every successful
  mirror op, the cached per-type counts are recomputed from the
  version table (Step 11 fix — they previously only refreshed on
  probe/rebuild and went stale after ordinary mirroring).
- **Reconcile bug fixed in-step:** `reconcile_es` stored the
  molecule id in `expected_meta` but `build_document` looks records
  up by source id — numbered records (incident `INC-000001` vs
  UUID) were counted missing but never re-indexed. Now stores the
  source id (caught by `reconcile_repairs_missing_and_orphaned_docs`).
- **Circuit breaker.** After an ES failure, queries skip the live
  attempt for 30 s (half-open after) and fall back to FTS5 with the
  D-10 notice. A successful probe clears it.
- **Health is cached state, never network.** `health_json` /
  `search.status` never call the cluster; only `configure` /
  `probe` / `rebuild` / `reconcile` do live I/O.
- **API key handling.** The key value lives only in the engine
  secret store (AES-256-GCM); the ES config table holds the secret
  id reference. The value is used for one `Authorization: ApiKey`
  header per request and is never stored, logged, or returned
  (verified: no config/probe response and no stub-stored doc
  contains it).
- **URL validation.** `validate_base_url` refuses non-http(s),
  userinfo, path, query/fragment, plaintext HTTP to non-loopback,
  and any non-loopback URL for Model B. Plain `http://` is allowed
  only to loopback (the stub and a plain local node); a real ES 8+/
  9.x node uses https with its CA — the provider validates against
  the standard webpki roots.

## 4. Honest parity differences (ES v1 vs FTS5)

| Feature | FTS5 | Elasticsearch v1 |
|---|---|---|
| Prefix search (`quok` → `quokka…`) | yes (`term*`) | **no** — `es_search_body` builds only `multi_match` term/phrase queries; no `prefix` clause is ever constructed (unit test `es_search_body_has_no_prefix_clause` enforces this) |
| Fuzzy matching | no | yes (`fuzziness: AUTO`) — **stub-approximated** as exact substring in tests; real-ES fuzzy behaviour is **unverified** (needs a live cluster) |
| Phrase search | yes | yes (`match_phrase`) — stub-tested |
| Typo tolerance | no | yes in real ES (see fuzzy row) |
| Ranking | BM25 (title 10 / body 1) | BM25 (title^10 / body, same weights) — stub-approximated as title 10 / body 1 scoring |
| Filters (status/assignee/owner/category/date/type) | yes | yes — stub-tested |
| Snippets | from permitted record | from permitted record (same code path) |

## 5. Bundling gate + open decisions

- **OPEN-11-1 (licence sign-off) — OPEN, needs the user.** Pick
  (a) ship Model B with Elasticsearch 9.5.7 under ELv2, or (b)
  switch Model B to OpenSearch 3.10.1 under Apache 2.0. Full
  evaluation: `MOLECULE_OPENSEARCH_EVALUATION.md` (recommends
  keeping ES 9.5.7 pinned as the user's confirmed choice, with
  OpenSearch alongside as the licence-clean alternative).
  Licence analysis: `MOLECULE_ELASTICSEARCH_LICENCE_ANALYSIS.md`.
  Until the user picks, Model B is **not shipped/approved**.
- **OPEN-11-2 (live-cluster verification) — OPEN, needs the host.**
  See §7.

## 6. How to verify (what was run here)

```
cd rust && cargo test --release        # 210 tests, 0 failed
# (85 unit incl. 6 new ES unit tests + 125 integration incl. 10 new Step 11 tests)
cargo clippy --release --all-targets   # clean
cargo fmt --check                      # clean
npm run typecheck && npm run build     # clean
node scripts/step11-verify.mjs         # engine stdio checklist + headless
                                       # Electron CDP, screenshots to
                                       # docs/screenshots/step11/
```

Step 11 integration tests (`rust/tests/itsm_step11_tests.rs`, 10
tests, loopback stub mimicking the ES REST API): status honesty,
configure/probe, index on create/update/delete, both indexes
maintained, rebuild identical incl. per-type scope,
permission-aware results via ES, redaction fail-closed, ranking /
snippets / filters parity, degrade + recover, configure validation
+ `search:admin` gating, reconcile repairs drift.

## 7. Host steps — live-cluster verification (PENDING, not run here)

Docker is not available in this sandbox, so none of this was run
here. On the Fedora host:

```sh
cd ~/workspace/molecule/deploy/elasticsearch   # or the deployed copy
ELASTIC_PASSWORD='<a strong password>' docker compose up -d
curl -k -u elastic:<password> https://127.0.0.1:9200/
curl -k -u elastic:<password> https://127.0.0.1:9200/_cluster/health
# In Molecule (Admin): Secrets → create an API key secret for the
# cluster (POST /_security/api_key, scoped to molecule_itsm_v1),
# then Search Index → Configure Elasticsearch (Model B,
# https://127.0.0.1:9200, the secret id) → Probe (must show
# available + version 9.5.7) → Rebuild ES index → search for a
# known incident title (provider must read "Elasticsearch").
# Degrade check: docker compose stop → search again (must show the
# D-10 notice, provider FTS5, correct results) → docker compose up
# → Probe → search again (provider Elasticsearch, no stale results).
# S-18 measurements (all UNMEASURED in the sandbox — record before
# publishing any figure): cold-start time of `docker compose up`
# to green health; container RSS at idle and after indexing the
# full corpus; index size on disk (`docker compose exec
# elasticsearch du -sh /usr/share/elasticsearch/data`).
docker compose down        # stops the node, keeps the data volume
docker compose down -v     # also deletes the indexed data
```

## 8. Files changed

- `rust/Cargo.toml`, `rust/Cargo.lock` (ureq 3.5.2 + rustls)
- `rust/src/main.rs` (`mod elasticsearch`)
- `rust/src/migrations.rs` (v13 + tests)
- `rust/src/elasticsearch.rs` (provider, config, mirror, drain,
  rebuild, reconcile, six handlers, unit tests)
- `rust/src/search.rs` (provider routing, mirror wiring, ES
  candidates, degraded/degradationNotice in responses)
- `rust/src/handlers.rs` (six method dispatches, health entry)
- `rust/tests/itsm_step11_tests.rs` (10 integration tests + stub)
- `src/shared/ipc.ts`, `src/preload/preload.ts`,
  `src/renderer/lib/api.ts`, `src/renderer/lib/search.ts`,
  `src/renderer/pages/Search.tsx`,
  `src/renderer/pages/SearchStatus.tsx`,
  `src/renderer/components/GlobalSearchBox.tsx`
- `deploy/elasticsearch/docker-compose.yml`,
  `docker-compose.opensearch.yml`, `README.md`
- `docs/itsm/MOLECULE_OPENSEARCH_EVALUATION.md`,
  `MOLECULE_ELASTICSEARCH_LICENCE_ANALYSIS.md`,
  `MOLECULE_ITSM_ELASTICSEARCH_PROVIDER_STEP11.md` (this file),
  `MOLECULE_ITSM_SEARCH_MAPPINGS_V1.md` §7
- `docs/phase-c-contract.md` (Step 11 section), `README.md`
  (Step 11 section), `docs/itsm/MOLECULE_ITSM_PERMISSION_MATRIX.md`
  (§3.10 note: no new permission)
- `scripts/step11-verify.mjs`, `docs/screenshots/step11/`
