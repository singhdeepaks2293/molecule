# Molecule — Elasticsearch Integration

| Field | Value |
|---|---|
| Track | C — Laya compatibility + Elasticsearch + ML runtime research |
| Status | **Research and documentation only. No code, no installs, no downloads were performed.** |
| Access date | 2026-12-01 |
| Primary sources | Elastic licensing FAQ (https://www.elastic.co/pricing/faq/licensing), Elastic documentation (elastic.co/docs, elastic.co/guide), Docker Hub `elasticsearch` image page, version/EOL trackers (secondary — flagged where used) |
| Design invariants (from the brief) | Elasticsearch is **never** the authoritative source — **SQLite is**. Indexing is durable/recoverable via the outbox. An Elasticsearch outage must **not** block login, incident, change, or approval. Queries are permission-aware with source-record revalidation. Secrets are redacted. Deletion/retention propagates. Index health and reconciliation are designed in. |

## How to read this document

Every material claim carries **Source** and **Confidence** (High / Medium / Low), as in the companion Laya dossier.
**High** = Elastic's own FAQ/documentation or the Docker Hub official image page, read 2026-12-01.
**Medium** = credible third-party summary quoting Elastic, not re-verified against Elastic in this pass.
**Low / Unverified** = could not be verified from an official source in this pass; do not rely on it without a fresh check.
Sections 1–6 are verified facts; §7 is design (recommendations, labelled as such); §8 is the ML-runtime section the brief asked for; §9 lists unresolved decisions.

---

## 0. Executive summary

1. **Licence verdict: the current Elasticsearch is triple-licensed source (ELv2 / SSPL / AGPLv3) but the default distribution you actually download and run is Elastic License 2.0.** The last Apache 2.0 Elasticsearch is 7.10.2 (2021). ELv2 is free to use, including commercial use and embedding inside your own application, but it **forbids offering Elasticsearch to third parties as a hosted or managed service**. Molecule is a local desktop app, not an Elasticsearch-as-a-service offering, so running the default distribution locally is within the ELv2 terms as Elastic describes them — but bundling decisions and any future hosted variant need a licence review. If an OSI-approved licence is required for the code Molecule ships, the AGPLv3 source option (free portions only, from 8.16) is the route, with AGPL network-copyleft consequences if Molecule modified ES and offered it over a network (it does not).
2. **Current version at access date: 9.5.7** (released 2026-11-23, per version tracker and Docker Hub tags 9.5.7 / 9.4.10 / 8.19.26). The 9.x line is current; 8.19.x is the maintained previous line. Pin an exact patch version; do not float on `latest` (the Docker image does not even publish a `latest` tag).
3. **Elasticsearch is heavy for a lightweight desktop app.** It is a JVM service: bundled OpenJDK, automatic heap sizing, heap ≤ 50% of available RAM, `vm.max_map_count` and file-descriptor requirements. Elastic publishes **no universal production RAM/CPU minimum**; the 1 GB figure seen in tutorials is a Docker *development* container limit, not a production minimum. A realistic local-desktop budget for a small ITSM corpus is a 2–4 GB container (1 GB heap) at the low end, 4–8 GB comfortable — these are Molecule estimates, not vendor specs (§4).
4. **Security is on by default and free in Basic** (TLS on transport + HTTP, auto-generated CA/certificates, native auth, RBAC, API keys). The features Molecule would most want for multi-tenant safety — **field/document-level security and audit logging — are Platinum/Enterprise (paid)**, so Molecule must enforce permissions in its own Rust layer and revalidate against SQLite (§7), never by relying on Elasticsearch's paid row/column controls.
5. **Recommendation (§7.9): treat Elasticsearch as a separately-managed external service first; offer an optional local deployment (pinned Docker image, loopback-only, single node) second; never bundle it as a mandatory or default-on component of the Molecule installer.** The SQLite FTS5 provider stays the default. The Elasticsearch provider is opt-in, degrades cleanly, and is swappable — and OpenSearch (Apache 2.0) should be evaluated as the permissively-licensed alternative before any bundling commitment (unresolved, §9).

---

## 1. Version, history, and support lifecycle

| Item | Finding | Source / Confidence |
|---|---|---|
| Latest release at access date | **9.5.7**, released 2026-11-23; 9.4.10 and 8.19.26 released the same day | versionlog.com/elasticsearch (secondary) + Docker Hub official image tags `8.19.26`, `9.4.10`, `9.5.7` — **Medium** (two secondaries agree; Elastic's own release page not opened) |
| Current major line | 9.x (9.0 GA 2025-04-15, on Apache Lucene 10) | Secondary histories; **Medium** |
| Previous maintained line | 8.19.x (8.19.0 2025-07-29) | Same; **Medium** |
| 7.17 status | End of maintenance 2025-04-15; end of support 2026-01-15 (i.e. **already unsupported** at access date) | Secondary EOL tables; **Medium — verify against Elastic's Product End of Life page before citing** |
| 9.x support horizon | "Maintained to at least 15 October 2027" (9.x); 8.x end of maintenance 2027-01-15, end of support 2027-07-15 | osseva.io comparison (secondary, quoting Elastic policy) — **Medium** |
| Maintenance policy (Elastic) | Each major is maintained for the longer of 30 months from GA or 18 months after the next major's GA, plus 6 months' support; within the window, the two most recent minors of the current major and the final minor of the previous major are maintained | osseva.io (secondary) — **Medium** |
| Upgrade rule (major) | **Full cluster restart required across major versions; rolling upgrades are not supported across major versions.** No downgrade after upgrade starts; snapshot before upgrading; if an upgrade cannot be completed, restore from a snapshot. | Elastic Docs, "Full cluster restart upgrade" + "Upgrade Elasticsearch" — **High** |
| Upgrade rule (minor/patch) | Rolling upgrade, one node at a time, is the recommended path within a major; running more than two versions in a cluster is not supported; mixed-version clusters are valid only during a rolling upgrade. | Elastic Docs, "Upgrade Elasticsearch" — **High** |
| Upgrade path to 9.x | To 9.0.x: must be on **8.18.x**. To 9.1.0 or later: must be on **8.19.x**. Out-of-order releases: you may only upgrade to a version released *after* your current version, even if the number is higher (e.g. 9.0.5 → 9.1.0 not allowed because 9.1.0 predates 9.0.5). | Elastic Docs, "Deployment, cluster, and orchestrator upgrades" — **High** |
| Breaking changes | Can occur in major upgrades and occasionally in minor/patch releases; Elastic advises reviewing breaking changes and using the Upgrade Assistant for major upgrades, and testing in a non-production environment first. | Elastic Docs, "Prepare to upgrade Elasticsearch" — **High** |
| Client compatibility | Elastic's official clients (from 7.14) verify the server identifies as Elasticsearch and refuse to connect otherwise — relevant if OpenSearch is ever substituted (§9). Clients themselves are Apache 2.0. | Secondary (acemq.com) — **Medium** |

**Molecule consequence:** a single-node local deployment sidesteps rolling-upgrade complexity (a full restart *is* the upgrade), but the "no downgrade, snapshot first" rule still applies. Molecule's upgrade procedure for the optional ES deployment must be: stop indexing → snapshot (or simply rebuild the index from SQLite via the outbox — see §7) → replace the pinned image → start → verify → reconcile. Because the index is always rebuildable from SQLite, Molecule never needs ES snapshot/restore for data safety — only for speed of recovery.

---

## 2. Licence — the verdict

### 2.1 Timeline (verified against Elastic's own FAQ)

| Period | Source code | Default distribution |
|---|---|---|
| 2010 – Jan 2021 (up to 7.10.2) | Apache 2.0 (open-source portions; X-Pack proprietary) | Elastic License (since 2018) for the distribution |
| Jan 2021, from 7.11 | Dual: **SSPL 1.0 or Elastic License 2.0** | **Elastic License 2.0**; no Apache 2.0 distribution produced |
| 29 Aug 2024 announcement, effective before 8.16 GA | Triple: **SSPL 1.0, Elastic License v2, or AGPLv3** (AGPLv3 for the *free portions* only) | **Still Elastic License 2.0** |

Source: Elastic, "FAQ on Software Licensing" (elastic.co/pricing/faq/licensing), read 2026-12-01 — **High**. Corroborated by Wikipedia ("Elasticsearch") and the LICENSEWARE wiki — Medium.

Elastic's own words (FAQ): *"Our releases will continue to be under the Elastic License"*; *"If you download and use our default distribution of Elasticsearch and Kibana, nothing changes for you"*; *"Our default distribution continues to be open source under the Elastic License 2.0"* (Elastic uses "open source" loosely here — ELv2 is **not** OSI-approved; only the AGPLv3 option is).

### 2.2 What each licence means in practice

| Licence | Status | Key terms relevant to Molecule |
|---|---|---|
| **Elastic License 2.0 (ELv2)** — the default distribution | Source-available, **not** OSI-approved | Applies to the distribution and to source for free *and paid* features. Permissive in intent ("as permissive as possible, while protecting our products and brand against abuse"). **Hard limit: "You may not provide the software to third parties as a hosted or managed service, where the service provides users with access to any substantial set of the features or functionality of the software."** No copyleft. Paid features in `x-pack` are ELv2-only (they are not available under SSPL/AGPL). |
| **SSPL 1.0** | Source-available, not OSI-approved (MongoDB-originated) | Free use/modification/redistribution, with the requirement that if you provide the product *as a service* to others, you must publicly release modifications *and* the source of your management layers under SSPL. |
| **AGPLv3** | **OSI-approved open source** | Free use/modification/redistribution of the *free portions* of the source; if you modify the source and offer it over a network, you must make the modified source available under AGPLv3. This is the only OSI-approved option, and it covers only the free portions — paid `x-pack` features remain ELv2-only. |
| **Apache 2.0** | OSI-approved | Applies to: Elasticsearch **≤ 7.10.2 only**; Elastic's **client libraries** (all current versions); Beats, Logstash, Elastic Common Schema. **No current Elasticsearch release is Apache 2.0.** |

### 2.3 The questions the brief asked, answered

- **Which licence applies to which version?** ≤ 7.10.2: Apache 2.0 (source) — but 7.17 is already end-of-support, so pinning an Apache-2.0 Elasticsearch means running an unsupported, unpatched version; not viable. 7.11–8.15: ELv2/SSPL at the distributor's choice, default distribution ELv2. ≥ 8.16 / 9.x: ELv2/SSPL/AGPLv3 for the free source portions; **default distribution ELv2**. (High — Elastic FAQ.)
- **Redistribution / bundling conditions?** Elastic's FAQ, "I build an application that embeds and redistributes Elasticsearch": *"If you are using our distributions — nothing changes for you. You may freely use Elasticsearch inside your SaaS or self-managed application, and redistribute it with your application, as long as you're following the limitations in ELv2."* And: *"You can use our default distribution or develop applications on top of it for free, under the Elastic License. This source-available license does not contain any copyleft provisions and the default functionality is free of charge."* (High — Elastic FAQ.) The binding limitation is the hosted/managed-service prohibition above, plus the ELv2 text itself (trademark/brand protections). **This is not legal advice; the ELv2 text must be read before any bundling decision.**
- **Commercial-use implications?** The default distribution is **free to download and run, commercial use included** (secondary pricing summaries agree; Elastic FAQ: SaaS-backend use is unaffected). No licence fee for Basic-tier use. Paid features/support require a subscription (see §5). Molecule's use — a local desktop app that optionally talks to a local ES node — is commercial use of the *distribution*, which ELv2 permits; it is not "providing Elasticsearch as a hosted/managed service" to third parties. If Molecule ever offered a hosted/multi-tenant service *of Elasticsearch itself*, that would cross the ELv2 line.
- **Bundling/distribution requirements?** Under ELv2 (default distribution): redistribute the distribution with its licence/notices, follow ELv2's limitations, do not present the bundled service as an Elastic-hosted offering, and respect the "Elasticsearch" trademark (registered trademark of Elastic N.V.). Under AGPLv3 (if Molecule built from source under that option): source-availability obligations attach to modified ES source offered over a network. **Molecule should not modify Elasticsearch source.** If Molecule ships ES at all, it should ship the unmodified default distribution (ELv2) or an unmodified official Docker image, with the licence file included and the version pinned.
- **What about the "Elasticsearch is open source again" headlines?** True only in the narrow sense that an OSI-approved option (AGPLv3) exists for the free source portions since 2024. The thing most people actually download and run — the default distribution — is still ELv2, still source-available, still not OSI-approved. Do not describe Molecule's Elasticsearch integration as "open source Elasticsearch" without that qualification.

### 2.4 Licence recommendation

- **For a separately-managed external service (recommended, §7.9):** licence risk is minimal — the user/operator obtains Elasticsearch under ELv2 themselves; Molecule only speaks HTTP to it. No redistribution by Molecule at all.
- **For an optional local deployment (Docker image, pinned version):** acceptable under ELv2 as Elastic describes it, provided Molecule (a) ships the unmodified official image, (b) includes/pins the ELv2 licence, (c) never exposes the node as a service to third parties (loopback-only by default), and (d) gets a licence review before release. Record the decision and the ELv2 text in the repo.
- **Do not** build Molecule's search on the assumption that Elasticsearch is Apache 2.0, and do not pin 7.10.2 to recover Apache 2.0 — it is end-of-life.
- **Evaluate OpenSearch** (Apache 2.0, Linux Foundation, forked from 7.10.2) as the permissively-licensed alternative before committing to Elasticsearch bundling. It is a real option, not a drop-in replacement (five years of API divergence; Elastic clients refuse non-Elasticsearch servers). Unresolved — §9.

---

## 3. Supported OS, architectures, and distribution formats

| Item | Finding | Source / Confidence |
|---|---|---|
| Install packages | Linux/macOS `tar.gz`; Windows `.zip`; `deb` (Debian/Ubuntu); `rpm` (RHEL/CentOS/SLES/openSUSE/Fedora); MSI on Windows; Homebrew tap on macOS | Elastic Docs, "Install Elasticsearch" — **High** |
| Docker | Official images from the Elastic Docker Registry (`docker.elastic.co/elasticsearch/elasticsearch`) and Docker Hub official image; **supported architectures `amd64`, `arm64v8`**; supported tags at access date include `8.19.26`, `9.4.10`, `9.5.7`; **`latest` tag is not supported** — a specific version tag is required | Docker Hub `elasticsearch` official image page — **High**; Elastic install docs — High |
| Kubernetes | Elastic Cloud on Kubernetes (ECK) for managing the stack on Kubernetes | Elastic install docs — High (not relevant to Molecule's desktop scope; listed for completeness) |
| JVM | **Bundled OpenJDK in every distribution; Elastic strongly recommends using the bundled JVM** in all installations. No separate Java install to pin. | Elastic install docs — **High** |
| Support matrix | The matrix of officially supported OS/JVM combinations is in the Elastic Support Matrix; ES "is tested on the listed platforms, but it is possible that it will work on other platforms too" | Elastic install docs — **High** (matrix itself not opened in this pass — **verify the Fedora/Windows/macOS versions Molecule targets against the matrix at implementation time**) |
| Wolfi variant | A Wolfi-based image variant (`elasticsearch-wolfi`) exists, needing Docker 20.10.10+ | Secondary (ithub.directory) — **Low** |
| `start-local` | Elastic's `start-local` script (`curl … | sh`) spins up ES + Kibana in Docker for local dev — **development only, not a deployment model** | Secondary — Low; noted only to warn against using it as the Molecule deployment path |

**Molecule consequence:** the only distribution format Molecule should consider for the optional local deployment is the **official Docker image with a pinned version tag** (amd64 + arm64 cover Molecule's Electron targets). Native packages (deb/rpm/MSI) are an operator choice for the separately-managed case, not something Molecule installs.

---

## 4. JVM and memory requirements

### 4.1 What Elastic actually says

| Item | Finding | Source / Confidence |
|---|---|---|
| Bundled JVM | Bundled OpenJDK; use the bundled JVM; do not swap in your own | Elastic install docs — **High** |
| Heap sizing default | **Automatic heap sizing** (since 7.11): ES sets heap from node roles + total memory; Elastic recommends the default for most production environments | Elastic Docs, "JVM settings" / "Set the JVM heap size" — **High** |
| Heap rule 1 | Set `-Xms` = `-Xmx` (equal), **no more than 50% of the memory available to the node/container**. ES needs off-heap memory (network buffers, OS filesystem cache, JVM itself); it is normal for the process to use more than `-Xmx`. In containers, "total memory" means memory *visible to the container*, not host memory. | Elastic Docs, "JVM settings" — **High** |
| Heap rule 2 | Do not exceed the compressed-ordinary-object-pointers threshold: **26 GB is safe on most systems** (up to ~30 GB on some) | Same — **High** |
| Heap override mechanism | Custom `*.options` file in `config/jvm.options.d/` (or `/etc/elasticsearch/jvm.options.d/` for packages); do **not** modify the root `jvm.options`; `ES_JAVA_OPTS` overrides everything but is for testing/dev | Elastic Docs, "JVM settings" — **High** |
| Default heap if unset (older docs) | 1 GB min/max in older guidance (the auto-sizing default supersedes this on current versions) | Elastic 6.8/7.x heap docs (secondary in search) — **Low; do not rely on it for 9.x** |
| Kernel / OS limits | `vm.max_map_count`: recommended **1048576**; bootstrap-check floor **262144**. File descriptors: `nofile` hard limit **≥ 65,535**. Swap behaviour and `memlock` also matter. | Secondary guides quoting Elastic (markaicode, karakoram) — **Medium** (values agree across sources; re-verify against Elastic's bootstrap-check docs at implementation) |
| **Universal production minimum** | **Elastic publishes no single universal production CPU/RAM/disk minimum.** Sizing is workload-specific (heap, filesystem cache, shard/index size, indexing rate, search load, ML features). | Secondary analysis (shop.zimaspace.com) summarising Elastic's docs — **Medium**, and consistent with the absence of such a table in the Elastic docs opened |
| Docker dev figure (often misquoted) | The official single-node Docker *development/test* tutorial uses a **1 GB container limit**. That is a tutorial limit, **not** a production minimum and not a sizing recommendation. Docker Desktop examples ask for ≥ 4 GB allocated to Docker. ML features (e.g. ELSER) need more; Elastic's example uses a 6 GB container. | Secondary (shop.zimaspace.com) — **Medium** |
| Disk | No universal minimum verified; third-party hosting notes cite 5 GB persistent as a floor for a node on managed platforms (not an Elastic figure). SSD/NVMe recommended for production. | **Low — do not quote as an Elastic requirement** |

### 4.2 Realistic budgets for a local desktop deployment (Molecule estimates — not vendor specs)

These are reasoned budgets for Molecule's ITSM corpus (incidents/changes/problems/requests/knowledge — tens of thousands of small documents, not log analytics). They must be validated by measurement before being promised to users.

| Profile | Container memory limit | Heap (`-Xms`/`-Xmx`) | What it supports | Notes |
|---|---|---|---|---|
| Minimum viable (single user, small corpus) | 2 GiB | 1 GiB | One small index set, interactive search, background indexing that can lag and catch up | Expect slow cold starts and GC pressure under concurrent indexing + search. **This is a floor, not a recommendation.** |
| Recommended local default | 4 GiB | 2 GiB | Comfortable interactive search + background indexing for a single-user ITSM corpus | Leaves ~2 GiB for filesystem cache + off-heap, per the 50% rule |
| Comfortable / large corpus | 8 GiB | 4 GiB | Large knowledge base, heavier aggregations, concurrent users on one machine | Only if the host can spare it; Molecule is lightweight-first, so this should be opt-in |
| Do-not-do | < 1 GiB container, or heap > 50% of container | — | — | Below the Docker tutorial's own dev limit; heap above 50% starves the filesystem cache ES depends on |

Additional costs to budget: the JVM process RSS exceeds heap (off-heap + code cache); disk for the index (roughly 1–1.5× the SQLite source size for text-heavy ITSM data is a planning guess, **unverified** — measure it); and the Electron app + Rust engine + SQLite on top. **On an 8 GB host, a 4 GiB ES container plus the rest of Molecule is already tight — this is the strongest practical argument for keeping ES off by default.**

---

## 5. Security configuration

| Item | Finding | Source / Confidence |
|---|---|---|
| Security on by default | Since **8.0 (2022)**, security is on by default: TLS on transport (port 9300) and HTTP (port 9200), auto-generated CA + node certificates into `config/certs/`, built-in users created, `elastic` superuser password + Kibana enrollment token printed once on first start | Elastic Docs (via secondary summaries — irurueta, micropyramid, codezup) — **Medium** (multiple secondaries agree, all citing Elastic; the Elastic security-basic-setup page itself was not opened in this pass — **verify against it at implementation**) |
| TLS layers | Transport TLS (`xpack.security.transport.ssl`, `verification_mode: certificate` by default; `full` also checks hostnames) and HTTP TLS (`xpack.security.http.ssl`); auto-generated CA valid 3 years (per one verified run against 9.5.5) | Same secondaries — **Medium** |
| Enrollment tokens | `bin/elasticsearch-create-enrollment-token -s node|kibana`; token is a base64 blob carrying CA fingerprint + one-time key; Kibana token valid 30 minutes (per vendor install docs) | Same — **Medium** |
| Built-in users | `elastic` (superuser, bootstrap only — stop using it day-to-day), `kibana_system` (Kibana-to-ES, not for login); passwords settable via `elasticsearch-reset-password` | Same — **Medium** |
| Auth realms (Basic/free) | Native + file realms (implicit); API keys for service-to-service | Same — **Medium** |
| RBAC (Basic/free) | Roles = sets of cluster + index privileges; assigned to users directly or via role mappings | Same — **Medium** |
| Secure settings | Keystore for secrets (`elasticsearch-keystore`) | Same — **Medium** |
| **Paid (Platinum/Enterprise)** | **Field- and document-level security; audit logging; IP filtering; SSO (SAML, OIDC, Kerberos, JWT); LDAP/Active Directory/PKI realms; token service; attribute-based access control; cross-cluster replication; anomaly detection / ELSER ML; searchable snapshots; alerting (email/Slack/webhook)** | Elastic self-managed pricing page (elastic.co/pricing/self-managed) + secondary pricing summaries — **Medium-High** (pricing page confirms Platinum = "SSO, LDAP/AD, field/document-level security, audit logging"; Enterprise adds the rest) |
| Subscription note | Basic is free and never expires; a 30-day trial of all paid features is available once per major version. **Platinum is for existing customers only** (new buyers needing paid features buy Enterprise, quote-only) | Secondary pricing summary (ivinco.com, Oct 2026) — **Medium** |
| Audit logging | Platinum/Enterprise only — Molecule cannot rely on ES-side audit logging; its own Rust audit hash-chain remains the audit record (§7) | Same — **Medium** |

**Molecule security rules that follow (design, §7):**

1. Never disable security (`xpack.security.enabled: false`) and never bind a Molecule ES node to anything but loopback. The pre-8.0 pattern of an open port-9200 node with no password is the single most common ES incident in the wild.
2. Molecule connects with a **dedicated, least-privilege API key or native user** (index + search on the Molecule indices only), never the `elastic` superuser, and stores that credential in the OS credential store / Molecule secret store — never in a config file, never in the index.
3. The auto-generated CA certificate must be pinned/trusted explicitly by Molecule's ES client (fingerprint pinning), not by disabling TLS verification.
4. Because field/document-level security is **paid**, permission enforcement lives in Molecule's Rust layer (§7.4). ES sees only the documents a query is allowed to see because Molecule filters *before* querying (tenant/role terms in the query) *and* revalidates every hit against SQLite *after* querying.

---

## 6. Upgrade and compatibility policy

Covered in §1 (version table). Additional points:

- **Client/server compatibility:** use an ES client matching the server major version; Elastic clients refuse non-Elasticsearch servers (relevant to the OpenSearch alternative). For Molecule's Rust engine, the client is Molecule's own HTTP code against the ES REST API — pin the API surface Molecule uses (index, bulk, search, delete-by-query, index health) and test it against the pinned server version. The REST API is versioned by the server; there is no separate client-library compatibility matrix for a hand-rolled HTTP client, but breaking changes in minor releases are possible (§1).
- **Index compatibility:** indices created on an older major may need reindexing on a newer major; because Molecule can rebuild any index from SQLite via the outbox, the safe procedure is always "rebuild", never "migrate in place".
- **Kibana:** not in scope. Molecule does not ship Kibana; the ES provider is a headless search backend. (If an operator wants Kibana for debugging, that is their separately-managed choice; Kibana upgrades require downtime, per Elastic.)
- **EOL discipline:** track Elastic's Product End of Life dates for the pinned line; when the pinned line approaches end of maintenance, plan a re-pin + rebuild + re-verify cycle. Do not let the pinned version drift into unsupported territory silently — record the EOL date next to the pin.

---

## 7. Design: the optional Elasticsearch provider

This section is **design** (recommendations for the architect), not verified fact. It implements the brief's invariants. No code is specified here beyond interface-level descriptions.

### 7.1 Position in the architecture

```
SQLite (authoritative) ──► Outbox (durable, in SQLite) ──► Indexer ──► Elasticsearch (derived, disposable)
                                  ▲                                                              │
                                  └── Reconciliation / replay (rebuild from SQLite) ◄─────────────┘
User ──► Rust engine (auth, RBAC, audit) ──► Search provider (FTS5 default | ES optional) ──► results
                                              ▲ revalidates every hit against SQLite before returning
```

- **SQLite is the only authoritative source.** Elasticsearch holds a *derived copy* of searchable text plus the minimum metadata needed to rank and filter. It holds no record that SQLite does not hold, and no write ever goes to ES first.
- **The FTS5 provider is the default.** ES is an alternative `SearchProvider` behind the same interface (the brief's "SQLite FTS5 default, optional Elasticsearch"). A Molecule installation with no ES configured behaves identically to today.
- **ES is never on the write path's critical path and never on the auth path.** Login, incident create, change approval, and every authoritative mutation complete against SQLite first and return to the user without waiting for ES.

### 7.2 Indexing: durable and recoverable via the outbox

- Every authoritative mutation that affects searchable content writes an **outbox row in the same SQLite transaction** as the mutation itself (same pattern as the shared event infrastructure's SQLite outbox). The outbox row records: source table, record id, record version, operation (upsert/delete), and a monotonically increasing sequence number. If the SQLite transaction commits, the outbox entry exists; if it rolls back, it does not. There is no window in which SQLite has data ES was never told about *durably* — at worst, ES is behind, never diverged silently.
- A background **indexer worker** (in the Rust engine, or a separate engine thread — architect's choice) drains the outbox in sequence order, in small batches, and marks rows applied only after ES acknowledges the bulk request. On failure it retries with backoff, leaves the outbox rows pending, and surfaces indexer health (§7.7). It never blocks the user-facing request that produced the outbox row.
- **Crash recovery:** on engine start, the indexer resumes from the oldest unapplied outbox row. No in-memory queue is trusted.
- **Full rebuild:** a "rebuild index" operation truncates/recreates the ES indices and replays the entire searchable corpus from SQLite (paged, batched, resumable). This is the recovery procedure for index corruption, version upgrades, mapping changes, and reconciliation failures. It must be runnable by an admin without data loss, because the data lives in SQLite.
- **At-least-once delivery + idempotent application:** outbox delivery is at-least-once (a crash between ES-acknowledge and outbox-mark can redeliver). ES document ids must be deterministic (`<entity-type>:<record-id>`, with the record version in the document) so redelivery is an idempotent overwrite, and the indexer must ignore (not resurrect) deletes that arrive out of order — e.g. by comparing record versions, or by applying outbox rows strictly in sequence order per record.

### 7.3 Outage behaviour — ES must never block core flows

| Situation | Required behaviour |
|---|---|
| ES down at engine start | Engine starts normally. Search provider reports ES unavailable; search falls back to FTS5 (or reports "search unavailable" for ES-only features, if any are ever added — none should be). Login/incident/change/approval all work. |
| ES goes down mid-session | In-flight searches fail over to FTS5 (or fail soft with a clear message). Mutations keep working; outbox rows accumulate. Indexer retries in the background. |
| ES slow / timing out | Every ES call has a short timeout and a circuit breaker (consecutive failures → open the breaker, stop calling ES, serve FTS5). No user-facing request waits on ES beyond the timeout budget. |
| ES returns an error for a single document/batch | Log it, dead-letter the outbox row(s) after N retries with the error attached, keep indexing everything else. A single bad document must not stall the whole outbox. |
| ES disk full / index read-only | Indexer stops, alerts, keeps outbox rows pending. Reads may still work; writes to ES are not required for any core flow. |
| ES process killed / data directory lost | Rebuild from SQLite (§7.2). No data loss, because ES held only derived data. |

**Design rule:** any code path that *requires* ES to return before a core flow completes is a bug. Code review should treat "ES call on the login/incident/approval path" as a defect.

### 7.4 Permission-aware queries with source-record revalidation

Because field/document-level security is a paid ES feature (§5), Molecule enforces permissions itself, in two layers:

1. **Query-time filtering (defence in depth, not the guarantee).** The search request includes the caller's tenant/scope and role-derived filters as ES query terms (e.g. only indices/tenants the caller may see). This reduces leakage and improves relevance, but it is *not* trusted as the enforcement point — a mapping or filter bug must not become a data leak.
2. **Source-record revalidation (the guarantee).** Every hit returned by ES is resolved against SQLite by id, and Molecule's own RBAC check runs on the authoritative SQLite record (same permission evaluation as a direct record read). Hits that fail revalidation are dropped *silently from the result set* (not returned, not counted, not revealed by their absence — the total/count must reflect the post-revalidation set, so a caller cannot probe for the existence of records they cannot see). Only revalidated records are returned, and the returned payload is built from SQLite, not from the ES document — so a stale or tampered ES document can never inject content into a response.
3. **No ES-side authorisation decisions.** ES roles/API keys are coarse (index-level). The ES credential Molecule uses has the minimum index privileges to do its job; it is not the enforcement point for user permissions.

### 7.5 Redaction of secrets

- **Never index secrets.** The indexer allow-lists fields per entity (title, description, status, category, tags, timestamps, ids). Fields that can contain secrets — passwords, tokens, API keys, credential material, session data, private notes fields flagged sensitive — are excluded from the indexed document *by construction* (the indexer builds the ES document from an explicit field list, never by serialising a whole record).
- **Defence in depth:** a redaction pass runs over indexed text for known secret patterns before sending to ES (the exact pattern set is an implementation detail for the build phase; the design requirement is that the pass exists and is tested). If in doubt, exclude the field.
- **Transport + storage:** ES traffic is TLS (§5); the ES data directory is on the same host protections as SQLite (0600-equivalent, host-user-only access). ES's own audit logging is paid (§5) — access to the ES node is itself audited through Molecule's audit trail (who enabled ES, who rebuilt, who queried — the *fact* of the search, not the content, in the Molecule audit log).

### 7.6 Deletion and retention propagation

- A delete (or retention expiry) of a source record writes an outbox `delete` row in the same SQLite transaction. The indexer applies it as an ES document delete (or delete-by-query for cascades, with the record id as the key — never a broad query a bug could widen).
- **Tombstone handling:** because outbox delivery is at-least-once and ordering matters, a delete must win over any earlier upsert for the same record, even if redelivered. Apply outbox rows per record in sequence order, or carry the record version in the ES document and refuse to apply an upsert older than the latest applied version/delete.
- **Retention:** when a retention policy purges records from SQLite, the same outbox mechanism deletes them from ES. There must be no path that purges SQLite but leaves the text searchable in ES.
- **Reconciliation (§7.7) is the backstop** for any delete that was missed (e.g. ES was down for longer than the outbox retention, or a delete was dead-lettered).

### 7.7 Index health and reconciliation

- **Health signals:** cluster health (`green`/`yellow`/`red`), index document counts, oldest unapplied outbox row age, indexer error rate, last successful reconciliation time. Expose these in the Molecule health screen (the existing health UI pattern) — a red ES is a *warning*, never a fatal error.
- **Reconciliation job (periodic + on-demand):** compares the ES index against SQLite for a sample (or, for small corpora, the whole set): count per entity type, plus a checksum/sample of ids. Mismatches produce outbox-equivalent repair actions (re-index missing, delete orphaned). Orphaned ES documents (id not in SQLite) are deleted; missing documents are re-indexed. Reconciliation must be idempotent and safe to run while the indexer is active.
- **Mapping/index versioning:** the ES index name or mapping carries a version (e.g. `molecule_itsm_v1`). A mapping change means creating a new versioned index, rebuilding into it, and alias-swapping — never an in-place mapping mutation on a live index. The version is recorded alongside the pinned ES version (§1).
- **What "healthy" means:** green cluster, outbox lag under the configured threshold, reconciliation clean within the last interval. Anything else is degraded, and degraded ES still never blocks core flows (§7.3).

### 7.8 Index design (sketch — decisions for the build phase)

- **One index per entity family** (incidents, changes, problems, requests, knowledge articles) *or* one combined index with an `entity_type` field — the trade-off (per-entity mappings and retention vs fewer indices to manage) is an implementation decision. Either way: deterministic document ids, explicit mappings (no dynamic mapping surprises — disable dynamic mapping or map strictly), and an explicit allow-listed field set (§7.5).
- **Text analysis:** default standard analyzer is sufficient for the first version; language-specific analyzers are a later optimisation, not a launch requirement.
- **No parent/child joins, no scripts, no ingest pipelines in v1.** Keep the ES usage to the smallest surface that delivers ranked full-text search: index, bulk, search, delete, health. Every additional ES feature is a compatibility and upgrade liability.
- **Search semantics:** the provider returns ranked hits; Molecule revalidates and renders from SQLite (§7.4). Pagination must be stable across revalidation (revalidate a page-plus-margin, or re-query — the exact technique is implementation detail; the requirement is that a user never sees a page shrink because hits were dropped after the fact without the count reflecting it).

### 7.9 Deployment models — comparison and recommendation

| Model | Description | Pros | Cons |
|---|---|---|---|
| **A. Separately-managed external service (recommended first)** | The operator runs ES themselves (their own host, Docker host, or Elastic Cloud) and gives Molecule a URL + credential. Molecule only configures the connection. | No redistribution by Molecule (cleanest licence position, §2.4); no installer weight; operator controls resources/upgrades; matches Molecule's lightweight posture; ES can live on a different host with real resources. | Requires the operator to run ES (setup burden); network between Molecule and ES must be secured (TLS + auth + firewall); a remote ES is a network dependency for search (but never for core flows — §7.3). |
| **B. Optional local deployment (recommended second, opt-in)** | Molecule offers a one-command optional setup (pinned official Docker image, single node, loopback-only, dedicated data volume, 4 GiB default budget per §4.2) that the user explicitly enables. Disabled by default; never part of the default install. | Single-machine simplicity; no network dependency; operator still owns the data directory and can inspect it. | Molecule now ships a Docker dependency for this path (Docker must be present — it is not a Molecule prerequisite today); ~2–4 GiB RAM cost on the user's machine; Molecule owns the upgrade/re-pin procedure; ELv2 bundling needs the licence review (§2.4). |
| **C. Bundled by default in the Molecule installer** | ES ships inside every Molecule install and starts with it. | Zero setup for search. | **Not recommended:** violates the lightweight/offline-first posture (JVM + GBs of RAM for every user, including those who never search); makes Python look light by comparison; turns Molecule into an ES distributor (licence, trademark, and support burden); a broken ES could be mistaken for a broken Molecule. |
| **D. Elastic Cloud (hosted)** | Operator uses Elastic Cloud; Molecule connects over the internet. | No local resources; Elastic manages upgrades/backups. | Paid; sends ITSM text (potentially sensitive) to a third party — conflicts with local-first/offline-first and with the audit posture; requires a data-processing decision the user has not made. **Not recommended as a Molecule-endorsed path.** |

**Recommendation:** **Model A first** (external service, configured by the operator, documented with a connection checklist: URL, TLS fingerprint, least-privilege API key, pinned version). **Model B second** (optional local Docker deployment, explicit opt-in, loopback-only, pinned image, documented resource budget and upgrade procedure). **Do not do Model C.** Model D only if the user explicitly asks for it, with the data-residency implications stated.

### 7.10 Rollout gates (before the ES provider ships)

1. Pinned ES version + EOL date recorded; licence review (ELv2) complete.
2. FTS5 provider passes the same search test suite as the ES provider (parity gate — ES must not become the only tested path).
3. Outage drill: kill ES mid-session; login/incident/change/approval all complete; search falls back; outbox drains on restart.
4. Permission drill: a user who cannot see a record cannot find it via search (including via counts/facets), verified against SQLite revalidation.
5. Deletion drill: delete a record, confirm it is unsearchable after the indexer drains, and after a full rebuild.
6. Secret drill: index a record containing a planted test secret; confirm the secret is absent from the ES document (query the index directly).
7. Rebuild drill: drop the ES indices, rebuild from SQLite, confirm counts match and reconciliation is clean.
8. Resource measurement: cold start time, steady-state RSS, index size on disk for a representative corpus — recorded, not guessed.

---

## 8. ML runtime — ONNX Runtime compatibility with Rust (`ort`), footprint, redistribution, and Python-free inference

This section is included because the intelligence track (Laya dossier) depends on it: the recommended Laya path runs a classic checkpoint under ONNX Runtime from Rust.

### 8.1 The `ort` crate — verified facts

| Item | Finding | Source / Confidence |
|---|---|---|
| What it is | `ort` is a safe Rust wrapper around Microsoft's **ONNX Runtime** (C++ inference engine), the continuation of the inactive `onnxruntime-rs` crate. Maintained by pyke (pykeio), published on crates.io as `ort`. | crates.io / docs summaries (ai-tldr.dev, ml-rust.github.io) — **Medium** (secondary summaries; the `ort` repo/docs themselves were not opened in this pass — **verify the version and features against docs.rs/crates.io at implementation**) |
| Latest version | **2.0.0-rc.15** (published 2026-10-19 per one tracker; 2026-11-22 per another; last commit 2026-11-30). **2.0 has been in release candidates since 2024 with no stable release on crates.io** — pin an exact RC (e.g. `ort = "=2.0.0-rc.15"`), never a floating `2.0`. | arewelearningyet.com; ml-rust.github.io — **Medium** (two trackers agree on rc.15; exact publish dates differ — re-verify) |
| Licence (crate) | **MIT OR Apache-2.0** (dual) | Same trackers — **Medium** |
| Licence (native runtime) | **ONNX Runtime itself is MIT** (Microsoft) | Same; corroborated by an independent spike report (reprise repo) that verified `ort`/`ort-sys` 2.0.0-rc.10 = MIT OR Apache-2.0 and ONNX Runtime 1.22.0 = MIT — **Medium** |
| ONNX Runtime version behind `ort` 2.0.0-rc.15 | **1.31** per ml-rust ("safe Rust wrapper for ONNX Runtime 1.31"); the `ort-sys` downloader in one pinned workspace used 1.31.0 while the app's release config pinned Microsoft's 1.28.0 — **the two can differ; pin and record both** | ml-rust.github.io; lib.rs `anr-ort` notes — **Medium** |
| API shape | `Environment` (one per process; owns memory pools/threading) → `SessionBuilder` → `Session` (loaded model) → `Tensor`/`inputs!` → `session.run(...)` → extract tensors. Sessions cannot outlive their environment (borrow-checked). | rustfaq.org "How to Run ONNX Models in Rust" — **Medium** |
| Execution providers | Enabled by Cargo features (CUDA, TensorRT, CoreML, DirectML, OpenVINO, QNN, ROCm, WebGPU); registered in priority order with automatic fallback to CPU. CPU is always the final fallback. | ai-tldr.dev; ml-rust.github.io — **Medium** |
| Linking / binary acquisition (default) | Default `download-binaries` feature **downloads a precompiled ONNX Runtime at build time from pyke's CDN** into the Cargo cache and links it statically (one measured case: 97.8 MB `libonnxruntime.a`, resulting binary +~22 MB, self-contained with no runtime `.so` beyond libstdc++/libgcc). Alternatives: `load-dynamic` (load the shared library at runtime, swap runtime without rebuilding), `pkg-config`, or build from source. | Independent spike report (reprise, measured from `ort-sys` build log) + ai-tldr.dev — **Medium** (measured once, on one version — re-measure for the pinned version) |
| Alternative pure-Rust backends | `ort` supports alternative backends implementing the same C API: **ort-tract** (Sonos tract) and **ort-candle** (Hugging Face candle), plus ort-web (browser/WASM). These avoid linking C++ ONNX Runtime entirely. | ai-tldr.dev — **Medium** |
| No-Python verdict | **Yes — local inference without Python installed is feasible.** The serving path is Rust + ONNX Runtime (+ tokenizer). Python is needed only *before* runtime, to export a model to ONNX (e.g. Laya's `tools/export_onnx.py`, or `torch.onnx.export`). This is exactly the pattern used by the independent `rs-infer` project (single Rust binary, "no Python runtime in the serving path") and by Ultralytics' Rust YOLO inference ("no Python or PyTorch runtime required"). | rs-infer (mariusbrt.com); Ultralytics inference README; rustfaq — **Medium-High** (convergent evidence) |
| Footprint (runtime) | Binary impact ~+22 MB for a statically-linked ONNX Runtime (one measured case); model memory is the model itself (Laya classic: ~0.6–0.8 GB fp16 weights; ONNX fp32 exports 1.3–1.7 GB per graph — see Laya dossier §8.3). Peak RSS is dominated by the model + activations, not by `ort`. No universal `ort` memory figure exists — measure with the actual model. | Spike report (measured) — **Medium** for the +22 MB figure; model figures per Laya dossier |
| Redistribution | `ort` (MIT OR Apache-2.0) + ONNX Runtime (MIT) are permissively licensed; redistributing a binary that statically links ONNX Runtime is permitted under MIT terms (include the licence/notices). The **build-time download from pyke's CDN** is a supply-chain consideration: the build fetches a precompiled binary from a third-party CDN by default. For a security-critical build, prefer `load-dynamic` with a vendored, hash-verified ONNX Runtime, or build from source, and record the choice. The **models** have their own licences (Laya weights: Apache 2.0 — Laya dossier §12) and must be checked separately. | Licences per trackers (Medium); CDN/supply-chain point is an **assessment** |
| Training | `ort` also exposes a training feature, but Molecule does not need it — inference only. | ai-tldr.dev — Medium |

### 8.2 Acceptable model formats (for the intelligence track)

| Format | Verdict for Molecule | Notes |
|---|---|---|
| **ONNX (`.onnx`)** | **Primary and only initially-accepted format** | The interchange standard; produced by `torch.onnx.export` / Laya's `tools/export_onnx.py`; consumed by `ort` with no Python at runtime. Laya community exports use opset 18; pin the opset the pinned `ort`/ONNX Runtime supports and verify parity (logit deltas ~1e-5–1e-6 in community verifications). |
| **safetensors** (native weights) | Acceptable as a *source* artifact, not as a runtime format for `ort` | The format checkpoints ship in (Laya). The runtime path converts safetensors → ONNX once, at build/export time. Do not load safetensors directly in the engine unless a pure-Rust loader (e.g. candle) is adopted. |
| **GGUF / llama.cpp formats** | Not accepted for this track | Different runtime family (llama.cpp); Laya's GGUF-adjacent exports (ggmlc) are a third-party experiment, not upstream. Do not introduce a second inference runtime. |
| **PyTorch checkpoints (`.pt` / `.bin`)** | Not accepted at runtime | Require PyTorch/Python. Export to ONNX at build time instead. |
| **candle-native (Hugging Face models loaded directly)** | Possible future alternative | Hugging Face's `candle` is pure Rust (MIT OR Apache-2.0), no C++ runtime, ~+2 MB binary impact in one measured case. It is a credible *alternative to `ort`* if the C++ dependency becomes a problem — but it is a different runtime with different model coverage, and Laya's ONNX path is already upstream-supported. **Do not adopt both; pick `ort` first, keep candle as the documented fallback.** |

### 8.3 What this means for the Laya recommendation

The Laya dossier's Option A (direct Rust via `laya-onnx` + ONNX Runtime) is feasible **because** `ort` exists and is Python-free at runtime. The chain is: Laya checkpoint (Apache 2.0) → one-time ONNX export (build time, Python) → `model.onnx` + tokenizer → `ort` session in the Rust engine → typed answers. The two version pins that matter most are the `ort` RC and the ONNX Runtime version it downloads; both must be recorded next to the Laya version and checkpoint revision. The `ort` 2.0 release-candidate status (no stable release since 2024) is a maintenance risk to record, not a blocker — but it is a reason to pin exactly and to re-check for a stable release at implementation time.

---

## 9. Unresolved decisions

| # | Decision | Notes |
|---|---|---|
| D1 | Elasticsearch vs OpenSearch as the optional search backend | OpenSearch (Apache 2.0, Linux Foundation, forked from ES 7.10.2) removes the ELv2 question entirely, but is not a drop-in replacement (API drift since 2021; Elastic clients refuse it; Molecule's hand-rolled HTTP client would need testing against both). Evaluate before any bundling commitment; the provider interface (§7.1) should not assume Elasticsearch-specific APIs beyond the small surface in §7.8. |
| D2 | Pinned Elasticsearch version + EOL date | 9.5.7 is the latest verified in this pass (secondary sources). Re-verify against Elastic's release/EOL pages at implementation; record the pin + EOL next to the code. |
| D3 | Model A vs Model B rollout order (external-first vs local-Docker-first) | This dossier recommends A first, B second (§7.9). The coordinator may reverse it if the target users cannot run ES themselves. |
| D4 | Resource budget to promise users (§4.2) | The 2 GiB / 4 GiB figures are Molecule estimates. Measure cold start, RSS, and index size on a representative corpus before publishing them. |
| D5 | Docker as a prerequisite for Model B | Molecule is lightweight/Electron-first; requiring Docker for optional search is a real cost. Alternative: native tar.gz deployment managed by Molecule (more code, no Docker dependency). Decide at build time. |
| D6 | Search parity scope: which queries/filters must FTS5 and ES both support? | The provider interface must define the common denominator; ES-only features (if any) must be explicitly excluded or clearly labelled, or FTS5 users get a second-class product. |
| D7 | Licence review sign-off for any bundling (ELv2 text, trademark) | Required before Model B or any redistribution (§2.4). Not a technical decision. |
| D8 | `ort` RC pin + ONNX Runtime version + supply-chain choice (download-binaries vs vendored `load-dynamic` vs build-from-source) | §8.1. Build-time decision with security implications. |
| D9 | Whether the ES provider is in scope for the current phase at all | Sequencing decision for the coordinator; FTS5 covers the default case. |

---

## 10. What could not be verified

- The exact latest Elasticsearch patch from Elastic's own release page (9.5.7 from secondary trackers + Docker Hub tags only).
- EOL dates for 9.x/8.x (secondary EOL tables; verify against Elastic's Product End of Life page).
- The Elastic security-basic-setup page itself (security-on-by-default details taken from convergent secondaries, not the primary page).
- The Elastic Support Matrix entries for Molecule's target OS versions (Fedora/Windows/macOS).
- Any measured resource figure on Molecule-representative hardware or corpus (no installs/runs were performed — forbidden for this track).
- The exact `ort` 2.0.0-rc.15 publish date (trackers disagree) and the `ort` repo's own current README (secondary summaries only).
- The ELv2 licence text itself (FAQ summaries only — the full text must be read before bundling).
- Whether Elastic's "30-day trial once per major version" or Platinum-availability statements are current (secondary pricing summaries, Oct 2026).

---

## 11. Source list

| # | Source | URL | Accessed | What it established |
|---|---|---|---|---|
| S1 | Elastic licensing FAQ | https://www.elastic.co/pricing/faq/licensing | 2026-12-01 | Triple licence, default distribution ELv2, redistribution wording, AGPL/SSPL/ELv2 history |
| S2 | Elastic Docs — Install Elasticsearch | https://www.elastic.co/docs/deploy-manage/deploy/self-managed/installing-elasticsearch | 2026-12-01 (via search) | Package formats, Docker, bundled JDK, support matrix pointer |
| S3 | Elastic Docs — JVM settings / heap size | https://www.elastic.co/docs/reference/elasticsearch/jvm-settings | 2026-12-01 (via search) | Auto heap sizing, 50% rule, 26 GB compressed-oops, `jvm.options.d/` |
| S4 | Elastic Docs — Upgrade (deployment/cluster) | https://www.elastic.co/docs/deploy-manage/upgrade | 2026-12-01 (via search) | Upgrade paths, 8.18/8.19 gates, out-of-order rule |
| S5 | Elastic Docs — Upgrade Elasticsearch (rolling/full restart) | https://docs-demo.elastic.dev/docs/deploy-manage/upgrade/deployment-or-cluster/elasticsearch | 2026-12-01 (via search) | Rolling vs full restart, no downgrade, snapshot-first |
| S6 | Elastic Docs — Prepare to upgrade | https://www.elastic.co/docs/deploy-manage/upgrade/prepare-to-upgrade | 2026-12-01 (via search) | Breaking changes, snapshot, Upgrade Assistant |
| S7 | Elastic self-managed pricing | https://www.elastic.co/pricing/self-managed | 2026-12-01 (via search) | Platinum: SSO/LDAP/FLS/DLS/audit logging; Enterprise additions |
| S8 | Docker Hub — `elasticsearch` official image | https://hub.docker.com/_/elasticsearch | 2026-12-01 (via search) | Tags 8.19.26/9.4.10/9.5.7; arch amd64/arm64v8; no `latest` tag |
| S9 | Version/EOL tracker | https://versionlog.com/elasticsearch/ | 2026-12-01 (via search) | 9.5.7 released 2026-11-23; line EOL table |
| S10 | Elasticsearch vs OpenSearch (osseva) | https://www.osseva.io/blog/elasticsearch-vs-opensearch | 2026-12-01 (via search) | Licence history, 9.x EOL 2027-10-15, maintenance policy |
| S11 | Elastic licensing wiki (LICENSEWARE) | https://wiki.licenseware.io/wiki/elastic-licensing/ | 2026-12-01 (via search) | Licence timeline table, ELv2 managed-service limit |
| S12 | Wikipedia — Elasticsearch | https://en.wikipedia.org/wiki/ElasticSearch | 2026-12-01 (via search) | Triple licence, 2021 relicense, AGPL 2024 |
| S13 | ES security summaries (3 sources agreeing) | https://www.irurueta.com/database/elasticsearch/security.html ; https://codezup.com/elasticsearch-security-best-practices-production/ ; https://micropyramid.com/blog/securing-elastic-search-instance-with-shield/ | 2026-12-01 (via search) | Security-on-by-default, TLS, realms, RBAC, paid-tier split |
| S14 | ES pricing summary (Oct 2026) | https://www.ivinco.com/blog/elasticsearch-pricing | 2026-12-01 (via search) | Basic free, Platinum existing-only, Enterprise quote-only, feature tiers |
| S15 | ES hardware/sizing analysis | http://shop.zimaspace.com/pages/elasticsearch-hardware-requirements | 2026-12-01 (via search) | No universal minimum; 1 GB is a Docker dev limit, not production |
| S16 | `ort` crate trackers | https://www.arewelearningyet.com/inference/ ; https://ml-rust.github.io/topics/run-models/ | 2026-12-01 (via search) | ort 2.0.0-rc.15, MIT OR Apache-2.0, ONNX Runtime 1.31 |
| S17 | `ort` explainer | https://ai-tldr.dev/tools/ort-rust/ | 2026-12-01 (via search) | Wrapper role, EPs, download-binaries, alternative backends |
| S18 | ONNX in Rust how-to | https://qa.rustfaq.org/en/how-to-run-onnx-models-in-rust/ | 2026-12-01 (via search) | Environment/Session/Tensor API shape |
| S19 | `ort` measured spike report | https://github.com/marvinbaudach/reprise/blob/HEAD/docs/research/stem-separation-runtime.md | 2026-12-01 (via search) | Build-time 97.8 MB static lib, +22 MB binary, MIT licences, RC status |
| S20 | Rust inference server (rs-infer) | https://www.mariusbrt.com/work/rs-infer | 2026-12-01 (via search) | No Python at serving path; ort + YAML model config |
| S21 | Ultralytics Rust inference | https://github.com/ultralytics/inference/blob/main/README.md | 2026-12-01 (via search) | No Python/PyTorch runtime required; ONNX models |

*No source code was written or modified, and nothing was installed or downloaded, in producing this document.*
