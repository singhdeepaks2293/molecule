# Molecule ITSM — Elasticsearch Licence Analysis (Step 11)

**Research date:** 2026-12-01. This is the (b) deliverable of the
standing bundling gate (user 2026-12-01 04:23–04:24 IST). It is an
analysis, not sign-off — the final sign-off is open decision
**OPEN-11-1** (see `MOLECULE_OPENSEARCH_EVALUATION.md` §7).

## 1. Exact distribution + licence + version pinned by Model B

| Item | Value |
|---|---|
| Distribution | Elasticsearch **default distribution** (official image) |
| Image | `docker.elastic.co/elasticsearch/elasticsearch:9.5.7` |
| Version | **9.5.7**, released 2026-11-23 (current at research date; 9.x maintained to at least 2027-10-15) |
| Licence of the distribution | **Elastic License 2.0 (ELv2)** — not an OSI-approved licence |
| Source licence | Source is published under a triple licence (ELv2 / SSPL / AGPLv3) for the free portions; the default distribution ships under ELv2 |
| AGPLv3 option | Newer ES versions also offer an AGPLv3 build; Model B pins the **default distribution**, not the AGPL build |
| Last Apache 2.0 Elasticsearch | **7.10.2** — unsupported since 2022; not a viable pin |

## 2. What ELv2 permits and forbids — for this deployment

**The deployment:** a local, single-node, loopback-only Elasticsearch
on the user's own host, used by Molecule (a local teaching platform)
to index the user's own ITSM records. It is not offered as a service
to anyone, not resold, not hosted for third parties.

- **Permitted:** running the software, using it to provide services
  to yourself / your own organisation, modifying it for internal use.
- **Forbidden (the material restriction):** providing the software
  **as a managed service** to third parties — i.e. offering
  Elasticsearch itself (or a service substantially based on it) to
  others on a hosted basis — and circumventing licence keys or
  removing licence/subscription features.
- **Reading for this deployment:** a local teaching deployment run by
  the user for the user's own learning is within what ELv2 permits.
  It is not a managed-service offering. This reading is the
  analysis; the user must still accept the ELv2 terms for their own
  deployment (OPEN-11-1).

**History note (why the gate exists):** Elastic re-licensed
Elasticsearch from Apache 2.0 to ELv2/SSPL in 2021 (version 7.11+).
That is why the last Apache 2.0 version is 7.10.2, why OpenSearch
was forked from 7.10.2, and why a licence sign-off is required
before Model B ships — the licence of the pinned distribution is a
vendor licence, not an open-source licence, and a single vendor can
change its terms again.

## 3. What is NOT in the free tier — and why Molecule does not need it

Field/document-level security and audit logging are **paid tiers**
in Elasticsearch (part of the subscription features). Molecule does
not use them, on either distribution:

- **Permissions are enforced in Rust, in the engine** — for both
  providers. `search.query` re-fetches every candidate from SQLite
  and re-validates the caller's `:read` permission per record class
  before returning it; snippets are rebuilt from the permitted
  record only. An ES index that contained a record the caller may
  not read can never leak it through search, because the ES result
  is only ever a *candidate list* — the authoritative permission
  decision happens in Rust, on the SQLite record.
- **Audit logging is Molecule's own hash-chained audit** (`audit`
  table), not the cluster's. Every ES mutation (`configure`,
  `disable`, `rebuild`, `reconcile`, probe failures) is audited by
  the engine.
- **Secrets are never in the index.** The S-19 rules hold for ES
  exactly as for FTS5: secrets/tokens/passwords/keys are never
  indexed under any setting; redaction is fail-closed and reuses the
  Step 6 redaction; the API key is stored only as an encrypted
  secret reference, never in the ES config table, never in logs or
  events.

Because the security model does not depend on any paid cluster
feature, the licence choice (ELv2 vs Apache 2.0) does not change
Molecule's security posture.

## 4. The alternative, for the sign-off

OpenSearch **3.10.1** (released 2026-11-24) is Apache License 2.0
throughout, governed by the OpenSearch Software Foundation (Linux
Foundation project since 2024-09-16), with no paid feature tier in
the engine. It covers the exact REST subset the provider uses (see
the evaluation doc §1/§3). The alternative compose is
`deploy/elasticsearch/docker-compose.opensearch.yml`.

## 5. Sign-off requested (OPEN-11-1)

The user is asked to pick one of:

- **(a)** Ship Model B with Elasticsearch 9.5.7 under ELv2, accepting
  the Elastic License 2.0 terms for this local teaching deployment; or
- **(b)** Switch Model B to OpenSearch 3.10.1 under Apache 2.0.

Until the user picks, Model B is **not shipped/approved**, even though
the provider, compose files, and docs are delivered and verified
against a stub. The provider is licence-agnostic and works with
either once configured.
