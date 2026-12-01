# Elasticsearch Model B — one-command local setup (Step 11)

Model B is the local, single-node Elasticsearch that Molecule's
Elasticsearch provider talks to. It is **opt-in and never default-on**:
starting the container does not enable Elasticsearch search in
Molecule, and Molecule works fully on SQLite FTS5 with the container
stopped.

> **Bundling gate (OPEN-11-1, standing):** Model B cannot ship until
> the user signs off on the licence. The compose files in this
> directory are the deliverable; they are **not** a shipped/approved
> deployment. See
> `docs/itsm/MOLECULE_ELASTICSEARCH_LICENCE_ANALYSIS.md` and
> `docs/itsm/MOLECULE_OPENSEARCH_EVALUATION.md`.

## Pinned versions

| File | Image | Version | Licence |
|---|---|---|---|
| `docker-compose.yml` | `docker.elastic.co/elasticsearch/elasticsearch` | **9.5.7** (released 2026-11-23) | Elastic License 2.0 (not OSI) |
| `docker-compose.opensearch.yml` | `opensearchproject/opensearch` | **3.10.1** (released 2026-11-24) | Apache License 2.0 |

## Start (host only — Docker is not available in the sandbox)

```sh
cd deploy/elasticsearch
# Elasticsearch path (default distribution, ELv2):
ELASTIC_PASSWORD='<a strong password>' docker compose up -d
# — or the OpenSearch path (Apache 2.0):
OPENSEARCH_INITIAL_ADMIN_PASSWORD='<a strong password>' \
  docker compose -f docker-compose.opensearch.yml up -d
```

Check the node answers on loopback only:

```sh
curl -k -u elastic:<password> https://127.0.0.1:9200/
curl -k -u elastic:<password> https://127.0.0.1:9200/_cluster/health
```

## Wire Molecule to it (explicit enable)

1. Create an API key on the cluster (see the Elasticsearch docs for
   `POST /_security/api_key`; give it only `create_index`, `index`,
   `delete`, `read` on the `molecule_itsm_v1` index).
2. In Molecule, store the API-key value as a secret
   (`aaa.secrets.create`, kind `api-key` — the value is encrypted in
   the engine secret store; only the secret id is recorded in the ES
   config).
3. As an Admin, configure the provider (Search Index page, or
   `search.elasticsearch.configure`):
   - model: `b` (local) — or `a` for an operator-managed external
     cluster (any http(s) URL; Model B loopback rules do not apply).
   - baseUrl: `https://127.0.0.1:9200` (Model B; TLS on by default
     in ES 8+/9.x — plain `http://` to a non-loopback host is refused,
     and a Model B URL must be loopback).
   - apiKeySecretId: the secret id from step 2.
   - indexName: `molecule_itsm_v1` (default).
4. Probe (`search.elasticsearch.probe`) — the status page must show
   `available` and the cluster version before any record is indexed.
5. Rebuild (`search.elasticsearch.rebuild`) to index the existing
   records; afterwards `search.status` shows per-type ES counts and
   the last indexed event id.

## Stop / remove

```sh
docker compose down            # stops the node, keeps the data volume
docker compose down -v         # also deletes the indexed data
                               # (records live in SQLite; the index rebuilds)
```

## What is unverified in the sandbox

Docker is not available in this sandbox (`docker: command not found`),
so **none of this was run here**: the compose files were validated
only as YAML (image pinned, loopback-only bind, dedicated volume,
4 GiB limit all present). Live verification — `docker compose up`,
real indexing, real degrade behaviour, cold-start / RSS / index-size
measurements (S-18) — is a host step; the exact host steps are in
`docs/itsm/MOLECULE_ITSM_ELASTICSEARCH_PROVIDER_STEP11.md` §7.
