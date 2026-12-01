# Molecule ITSM — OpenSearch Evaluation (Step 11, bundling gate)

**Status: evaluation delivered; sign-off NOT given.** This document is
the (a) deliverable of the standing bundling gate (user 2026-12-01
04:23–04:24 IST): ES Model B cannot ship until licence sign-off +
OpenSearch evaluation. The final licence sign-off is recorded as
open decision **OPEN-11-1** — this document recommends; it does not
decide.

**Research date:** 2026-12-01. Versions verified against public
sources on that date (release notes / Docker Hub tags /
endoflife.date): Elasticsearch **9.5.7** (released 2026-11-23),
OpenSearch **3.10.1** (released 2026-11-24).

## 1. What the provider actually needs from the cluster

The Molecule ES provider (`rust/src/elasticsearch.rs`) speaks only
this subset of the REST API — nothing else is required, and nothing
else is assumed:

| Operation | Call | Notes |
|---|---|---|
| Cluster info | `GET /` | `version.number` recorded, never trusted for licence decisions |
| Cluster health | `GET /_cluster/health` | used by probe + health view |
| Index exists / create | `GET /{index}`, `PUT /{index}` with mappings | `dynamic: strict`, 1 shard / 0 replicas |
| Index delete | `DELETE /{index}` | rebuild path; 404 = already gone |
| Bulk index | `POST /_bulk` (NDJSON) | per-item `errors` handling; failed ids only, never content |
| Single delete | `DELETE /{index}/_doc/{id}` | 404 = already gone |
| Search | `POST /{index}/_search` | `multi_match` (phrase + term, `fuzziness: AUTO`), term filters, `_source: false`, size cap |
| Count by type | `POST /{index}/_search` size 0 + terms agg on `record_type` | 404 = all-zero counts |
| List docs | `POST /{index}/_search` size 10000, `_source` = `record_type`/`molecule_id`/`record_version` | reconcile input |
| Delete by query | `POST /{index}/_delete_by_query` | per-type rebuild scope |

No cluster administration, no index templates, no ingest pipelines,
no ML, no security-admin APIs, no snapshot APIs. Field/document-level
security and audit logging are **paid tiers in Elasticsearch** and
are **not used** — permissions are enforced in Rust, in the engine,
for both providers (see §4).

## 2. Licence

| | Elasticsearch 9.5.7 (default distribution) | OpenSearch 3.10.1 |
|---|---|---|
| Licence | **Elastic License 2.0** (ELv2) — not an OSI licence | **Apache License 2.0** throughout |
| Source availability | Source is published under a triple licence (ELv2 / SSPL / AGPLv3) for the free portions; the default distribution ships under ELv2 | Fully Apache 2.0; no paid feature tier in the engine |
| Last Apache 2.0 ES | 7.10.2 — unsupported since 2022, not a viable pin | n/a (fork of ES 7.10.2) |
| What ELv2 forbids | Offering the software **as a managed service** to third parties, and circumventing licence keys / removing licence features | Nothing relevant to this deployment |
| What this deployment is | A local, single-node, loopback-only teaching deployment, run by the user on their own host, not offered as a service to anyone | Same deployment, no licence question at all |
| AGPLv3 option | Newer ES versions also offer an AGPLv3 build; the Model B compose pins the **default distribution** (ELv2), not the AGPL build | n/a |

**Licence reading for this deployment:** running Elasticsearch 9.5.7
under ELv2 locally, single-node, loopback-only, for the user's own
learning, is within what ELv2 permits — it is not a managed-service
offering. That is a licence *analysis*, not sign-off: the user still
has to accept the ELv2 terms for their deployment. The full analysis
is `MOLECULE_ELASTICSEARCH_LICENCE_ANALYSIS.md`.

## 3. API compatibility (for exactly the calls in §1)

OpenSearch is a fork of Elasticsearch 7.10.2 and has kept wire
compatibility for the core index/search APIs. For the §1 subset:

- `GET /`, `/_cluster/health`, index CRUD, `_bulk`, `_doc` CRUD,
  `_search` with `multi_match` / term filters / terms aggregations,
  `_delete_by_query` — all exist in OpenSearch 3.x with the same
  request shapes the provider sends.
- Differences that do **not** affect the provider: OpenSearch's
  `_search` response carries the same `hits.hits[]._id` the provider
  reads; error shapes for 404/429/5xx are the same status codes the
  provider branches on; `fuzziness: AUTO` and `match_phrase` behave
  the same for the provider's queries.
- Differences that **do** matter, and are handled: the cluster-info
  `version.number` will read `3.10.1` (recorded, never used for a
  licence decision); OpenSearch's default security plugin requires
  the same API-key/Basic auth the provider already sends; the
  OpenSearch compose uses its own initial-admin-password variable.
- **Not verified live:** no Docker in the sandbox, so the provider
  was tested only against a loopback stub mimicking the ES REST API.
  Live OpenSearch verification (compose up, real indexing, real
  degrade behaviour) is a host step — see the Step 11 doc §7.

## 4. Version currency

| | Elasticsearch | OpenSearch |
|---|---|---|
| Current (2026-12-01) | **9.5.7** (2026-11-23); 9.x maintained to at least 2027-10-15; 8.19 EOL 2027-07-15; 9.0–9.3 EOL | **3.10.1** (2026-11-24); 3.x is the current line; 2.x (latest 2.19.8, also 2026-11-24) is maintenance-only and ends when 4.0 ships |
| Next | 9.6 announced 2026-11-23 for serverless; self-managed expected early December 2026 — not a self-managed release at research date, so the pin stays 9.5.7 | 3.10.x patch line current |
| Engine | Apache Lucene 10 (9.x) | Apache Lucene 10 (since 3.0, 2025-04/05) |
| Governance | Elastic (single vendor) | OpenSearch Software Foundation (Linux Foundation project since 2024-09-16) |

Both are current. Neither is a stale pin.

## 5. Operational fit (one-command local setup)

| | Elasticsearch 9.5.7 | OpenSearch 3.10.1 |
|---|---|---|
| One-command setup | `docker compose up -d` (single node, `discovery.type=single-node`) | identical shape |
| Loopback-only | `127.0.0.1:9200:9200` | identical |
| Security on by default | yes (ES 8+/9.x); TLS on, API key required — the provider requires an API key and refuses unauthenticated clusters | yes (security plugin on); same auth shape |
| Memory budget | 4 GiB container / 2 GiB heap (S-18 provisional — unmeasured in sandbox) | identical budget in the alternative compose |
| Dedicated volume | yes | yes |
| Operational risk | Single vendor; licence terms could change again (they did in 2021) | Community-governed; Apache 2.0 cannot be re-licensed away from the project |

## 6. Recommendation

**Keep Elasticsearch 9.5.7 pinned as the user's confirmed choice
for Model B, with OpenSearch 3.10.1 shipped alongside as the
licence-clean alternative — and ask the user to sign off on one of
the two before Model B ships (OPEN-11-1).**

Reasoning:

1. The user already confirmed Elasticsearch as the Step 11 choice
   (master spec §20 Step 11; S-17 as amended 2026-12-01 04:24 IST —
   Model B first). Switching the default now would override a
   confirmed decision without being asked.
2. For this deployment — local, single-node, loopback-only, not a
   managed service — ELv2 permits what Molecule does. The licence
   risk is real but bounded: it is a terms-acceptance question for
   the user, not a technical blocker.
3. OpenSearch 3.10.1 is a genuine, current, Apache 2.0 alternative
   that covers the provider's exact API subset, with identical
   operational shape. If the user prefers zero licence friction,
   switching Model B to OpenSearch is a compose-file + base-URL
   change, not a provider rewrite — the provider was deliberately
   kept to the compatible subset so the switch stays cheap.
4. Either way, permissions stay enforced in Rust: neither path
   depends on the paid field/document-level security tier, so the
   choice does not change the security model.

## 7. Open decision — OPEN-11-1 (licence sign-off)

**Question for the user:** sign off on one of:

- **(a)** Ship Model B with **Elasticsearch 9.5.7** under the
  **Elastic License 2.0** (default distribution), accepting ELv2
  for this local teaching deployment; or
- **(b)** Switch Model B to **OpenSearch 3.10.1** under the
  **Apache License 2.0**, making the OpenSearch compose the pinned
  default.

Until the user picks (a) or (b), Model B is **not shipped/approved**,
even though the code, compose files, and docs are delivered. The
provider itself is licence-agnostic (it speaks the compatible REST
subset) and works with either once configured.
