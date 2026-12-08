//! ITSM Step 11 — Elasticsearch provider (Model B first, Model A
//! supported) behind the Step 6 [`SearchProvider`] interface.
//!
//! Design (master spec §20 Step 11; governing docs:
//! `MOLECULE_ELASTICSEARCH_INTEGRATION.md` §7,
//! `MOLECULE_SEARCH_PROVIDER_ARCHITECTURE.md` §4–§7,
//! `MOLECULE_SEARCH_SECURITY_AND_INDEXING.md` §5/§8, S-17/S-18/S-19,
//! D-10):
//!
//! * SQLite stays authoritative. Elasticsearch holds a derived copy
//!   built ONLY from the Step 6 allow-list field mappings (v1,
//!   extended to ES — see `MOLECULE_ITSM_SEARCH_MAPPINGS_V1.md` §7).
//!   A field not on the allow-list is never sent to ES. All text is
//!   redacted by Step 6 `redact_text` (fail-closed) BEFORE it reaches
//!   this module; this module never re-reads a raw record, only the
//!   already-redacted [`SearchDocument`].
//! * Indexing is event-driven from the Step 5 outbox through the
//!   Step 6 `search-indexer` consumer (`apply_record` in `search.rs`
//!   mirrors every FTS5 write to ES). Delivery is at-least-once with
//!   idempotency by deterministic document id
//!   (`<record_type>:<molecule_id>`) + a per-document version guard
//!   (`search_es_doc_versions`): an older upsert never overwrites a
//!   newer one, and a delete wins over any earlier upsert.
//! * Dual-write (D-10): while ES is configured, BOTH indexes are
//!   maintained. An ES write failure never fails the FTS5 write and
//!   never poisons the `search-indexer` delivery queue: the document
//!   waits in `search_es_pending` with a retry/backoff schedule and
//!   is drained (bounded) by `search.query`'s catch-up. Pending rows
//!   are never silently dropped.
//! * Query path: ES primary when configured; on ANY ES failure the
//!   query falls back to FTS5 with `degraded: true` and the visible
//!   notice "search degraded — Elasticsearch unavailable" (D-10).
//!   Stale ES results are never served as current: there is no ES
//!   result cache anywhere, and every ES candidate is re-fetched
//!   from SQLite and permission-revalidated by the same three-layer
//!   path as FTS5 candidates. A circuit breaker (30 s) keeps a down
//!   cluster from adding a connection attempt to every query.
//! * Permissions are enforced in Rust, never in ES: field- and
//!   document-level security are paid ES tiers (Platinum/Enterprise),
//!   so the provider pre-filters by readable record type only and
//!   the engine revalidates every hit against SQLite
//!   (`search.rs` `search_query`). The ES credential is a least-
//!   privilege API key held as a secret REFERENCE
//!   (`api_key_secret_id` → engine secret store, AES-256-GCM); the
//!   value is never stored in config, never logged, never returned.
//! * Transport: `ureq` 3.5.2 + `rustls` (conditionally approved by
//!   the user 2026-12-01 on dependency verification — see the
//!   verification evidence in
//!   `docs/itsm/MOLECULE_ITSM_ELASTICSEARCH_PROVIDER_STEP11.md` §2:
//!   all permissive licences, standard CA validation via webpki
//!   roots, self-signed certificates refused, no insecure defaults,
//!   no TLS pinning per D-14). Plaintext HTTP is refused to any
//!   non-loopback host; Model B is loopback-only by definition.
//! * Freshness is observable: `search.status`'s `elasticsearch`
//!   block reports the cached last-known state (`not-configured` |
//!   `available` | `degraded` | `unavailable`), the last indexed
//!   event id, pending documents, the last error, the last probe
//!   time, and per-type document counts from the last live `_count`.
//!   The cached state is updated by live probes, query attempts,
//!   and drains — `search.status` itself never touches the network.
//! * BUNDLING GATE (standing, user 2026-12-01): Model B cannot ship
//!   until licence sign-off + the OpenSearch evaluation. This step
//!   delivers the provider, the evaluation, and the licence analysis,
//!   and records the sign-off as OPEN-11-1 — it does NOT present
//!   Model B as shipped or approved. Live-cluster behaviour is
//!   UNVERIFIED in the sandbox (no Docker here); the provider is
//!   tested against a loopback stub HTTP server mimicking the ES
//!   REST API, exactly as Steps 7/8 did for platform adapters.
//!
//! No Laya/ML, no external services beyond the configured ES node,
//! no fake availability/freshness/results, no secrets in the index,
//! logs, or events.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use std::time::Duration;

use crate::{
    engine::{now_str, Engine},
    error::ApiError,
    itsm::{p_opt_str, p_str},
    search::{
        build_document, Candidate, ParsedQuery, SearchDocument, SearchFilters, SearchIndexError,
        PERM_SEARCH_ADMIN, RECORD_TYPES,
    },
};

/// Pinned Elasticsearch version for the Model B one-command local
/// setup (verified current 2026-12-01: 9.5.7, released 2026-11-23;
/// 9.x maintained to at least 2027-10-15; 8.19 EOL 2027-07-15).
/// The Docker image publishes no `latest` tag — pin exactly.
pub const ES_PINNED_VERSION: &str = "9.5.7";
/// OpenSearch alternative evaluated in Step 11 (Apache 2.0):
/// latest 3.10.1, released 2026-11-24. See
/// `docs/itsm/MOLECULE_OPENSEARCH_EVALUATION.md`.
pub const ES_OPENSEARCH_ALTERNATIVE_VERSION: &str = "3.10.1";
/// Versioned ES index name. A mapping change means a new index
/// version + rebuild, never an in-place mapping mutation.
pub const ES_INDEX_NAME: &str = "molecule_itsm_v1";
/// ES mapping schema version (recorded in `search_schema_versions`
/// under provider `elasticsearch`).
pub const ES_SCHEMA_VERSION: i64 = 1;
/// D-10 degradation notice, verbatim (user decision 2026-12-01).
pub const ES_DEGRADED_NOTICE: &str = "search degraded — Elasticsearch unavailable";
/// Per-request timeouts: probes are short (a status/probe call must
/// not hang the UI); searches/indexing get a longer budget.
const ES_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const ES_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Circuit breaker: after an ES failure, queries skip the live
/// attempt and fall back immediately for this long, then half-open.
const ES_CIRCUIT_BREAKER_SECS: i64 = 30;
/// Max pending ES documents drained per `search.query` catch-up.
pub const ES_DRAIN_CAP: i64 = 50;
/// Backoff cap for pending-row retries (seconds).
const ES_MAX_BACKOFF_SECS: i64 = 300;
/// Bulk batch size for rebuild / reconcile.
const ES_BULK_BATCH: usize = 100;

/// One ES document reference from `list_docs`: (doc id, record
/// type, molecule id, indexed record version).
pub type EsDocRef = (String, String, String, Option<i64>);

/// One row of `search_elasticsearch_state`: (state, last probe at,
/// last error, last indexed event id, consecutive failures, counts
/// JSON).
pub type EsStateRowTuple = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
    Option<String>,
);

/// The ES provider configuration (one row, id = 1, in
/// `search_elasticsearch_config`). The API key is a secret
/// REFERENCE only — the value lives in the engine secret store.
#[derive(Debug, Clone)]
pub struct EsConfig {
    pub enabled: bool,
    pub model: String,
    pub base_url: String,
    pub api_key_secret_id: Option<String>,
    pub index_name: String,
}

impl Default for EsConfig {
    fn default() -> Self {
        EsConfig {
            enabled: false,
            model: "b".to_string(),
            base_url: String::new(),
            api_key_secret_id: None,
            index_name: ES_INDEX_NAME.to_string(),
        }
    }
}

/// What the query path may do with Elasticsearch right now.
pub enum EsQueryState {
    /// Not enabled / not configured: serve FTS5, no degradation.
    NotConfigured,
    /// Configured and (per the circuit breaker) worth trying.
    Available(EsClient),
    /// Configured but known-down (cached reason): serve FTS5 with
    /// the D-10 notice, without another connection attempt.
    Unavailable(String),
}

/// Outcome of mirroring one document to ES.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EsMirror {
    /// ES is not configured: nothing to do.
    NotConfigured,
    /// The document reached ES (or a newer version/delete already
    /// had — the effect is in place).
    Applied,
    /// Skipped by the version guard (an older upsert, or an upsert
    /// older than an applied delete). The index already holds the
    /// newer effect; skipping is correct, not a failure.
    Skipped,
    /// The ES write failed; the document waits in
    /// `search_es_pending` for the bounded drain. FTS5 is unaffected.
    Queued,
}

/// Errors from the ES HTTP layer. The message never carries record
/// content — only ids, status codes, and transport failures.
#[derive(Debug)]
pub enum EsError {
    Transport(String),
    Status(u16, String),
    Parse(String),
}

impl EsError {
    pub fn message(&self) -> String {
        match self {
            EsError::Transport(m) => format!("Elasticsearch transport error: {m}"),
            EsError::Status(code, detail) => {
                format!("Elasticsearch HTTP {code}: {detail}")
            }
            EsError::Parse(m) => format!("Elasticsearch response parse error: {m}"),
        }
    }

    /// 429 / 5xx / transport failures are retryable; 4xx (except
    /// 429) are mapping/validation failures and are terminal for
    /// that request. A 404 is handled by the caller where it is an
    /// expected "absent" (index/doc delete, index existence).
    pub fn is_retryable(&self) -> bool {
        match self {
            EsError::Transport(_) | EsError::Parse(_) => true,
            EsError::Status(code, _) => *code == 429 || *code >= 500,
        }
    }
}

impl From<EsError> for SearchIndexError {
    fn from(e: EsError) -> Self {
        if e.is_retryable() {
            SearchIndexError::Retryable(e.message())
        } else {
            SearchIndexError::Terminal(e.message())
        }
    }
}

impl From<EsError> for ApiError {
    fn from(e: EsError) -> Self {
        // ES failures surface as unknown errors; the message never
        // carries record content (see the redaction rules).
        ApiError::unknown(e.message())
    }
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// Load the ES configuration. A missing table/row (a database that
/// predates migration v13 — impossible after normal startup, which
/// always migrates) reads as "disabled", so search never fails for
/// want of an ES row; it is never an error to have no ES configured.
pub fn load_config(conn: &Connection) -> EsConfig {
    let row: Option<(i64, String, String, Option<String>, String)> = conn
        .query_row(
            "SELECT enabled, model, base_url, api_key_secret_id, index_name FROM search_elasticsearch_config WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .unwrap_or(None);
    match row {
        Some((enabled, model, base_url, api_key_secret_id, index_name)) => EsConfig {
            enabled: enabled != 0,
            model,
            base_url,
            api_key_secret_id,
            index_name,
        },
        None => EsConfig::default(),
    }
}

/// `true` when the provider is enabled with a base URL (the only
/// state in which the engine will attempt ES traffic).
pub fn es_configured(conn: &Connection) -> bool {
    let cfg = load_config(conn);
    cfg.enabled && !cfg.base_url.trim().is_empty()
}

/// Validate a base URL for `search.elasticsearch.configure`.
/// Returns the normalised URL (scheme + host[:port], no path, no
/// trailing slash). Refuses: non-http(s) schemes, userinfo, a path,
/// a query/fragment, plaintext HTTP to a non-loopback host
/// (security doc §8: plaintext to a remote cluster is refused), and
/// a non-loopback URL for Model B (loopback-only by definition).
pub fn validate_base_url(raw: &str, model: &str) -> Result<String, ApiError> {
    let url = raw.trim();
    if url.is_empty() {
        return Err(ApiError::validation(
            "baseUrl is required to enable Elasticsearch".to_string(),
        ));
    }
    let (scheme, rest) = url.split_once("://").ok_or_else(|| {
        ApiError::validation("baseUrl must start with http:// or https://".to_string())
    })?;
    if scheme != "http" && scheme != "https" {
        return Err(ApiError::validation(
            "baseUrl must use http:// or https://".to_string(),
        ));
    }
    if rest.contains('@') {
        return Err(ApiError::validation(
            "baseUrl must not contain credentials; use an API key secret instead".to_string(),
        ));
    }
    if rest.contains('?') || rest.contains('#') {
        return Err(ApiError::validation(
            "baseUrl must not contain a query string or fragment".to_string(),
        ));
    }
    let (hostport, path) = match rest.split_once('/') {
        Some((h, p)) => (h, p),
        None => (rest, ""),
    };
    if !path.is_empty() {
        return Err(ApiError::validation(
            "baseUrl must not contain a path — give the cluster root (e.g. http://127.0.0.1:9200)"
                .to_string(),
        ));
    }
    if hostport.is_empty() {
        return Err(ApiError::validation("baseUrl has no host".to_string()));
    }
    let host = hostport
        .rsplit_once(':')
        .map(|(h, _)| h)
        .unwrap_or(hostport)
        .trim_matches(|c| c == '[' || c == ']');
    if host.is_empty() {
        return Err(ApiError::validation("baseUrl has no host".to_string()));
    }
    let loopback = host == "localhost" || host == "127.0.0.1" || host == "::1";
    if scheme == "http" && !loopback {
        return Err(ApiError::validation(
            "Plaintext HTTP to a non-loopback Elasticsearch cluster is refused; use https:// with TLS".to_string(),
        ));
    }
    if model == "b" && !loopback {
        return Err(ApiError::validation(
            "Model B (one-command local setup) is loopback-only; a remote URL needs Model A (operator-managed external)".to_string(),
        ));
    }
    Ok(format!("{scheme}://{hostport}"))
}

/// Read the configured API key value from the engine secret store.
/// The value is used to build one `Authorization: ApiKey` header
/// and is never stored, logged, or returned.
fn read_api_key(engine: &Engine, secret_id: &str) -> Result<zeroize::Zeroizing<String>, ApiError> {
    // Vault Phase 1: resolved through the vault with the
    // elasticsearch consumer identity; binding checked at use.
    let bytes = crate::vault::resolve(
        engine,
        &crate::vault::ResolveRequest {
            principal: "system:search",
            consumer_type: "elasticsearch",
            consumer_id: "1",
            secret_ref: secret_id,
            by_name: false,
            lease_id: None,
            production_integration: false,
        },
    )
    .map_err(|_| ApiError::validation("API key secret could not be resolved".to_string()))?;
    let text = String::from_utf8(bytes.to_vec())
        .map_err(|_| ApiError::validation("API key secret is not valid UTF-8 text".to_string()))?;
    Ok(zeroize::Zeroizing::new(text))
}

// ---------------------------------------------------------------------------
// HTTP client (ureq + rustls — see the module docs for the
// conditional-approval verification evidence)
// ---------------------------------------------------------------------------

/// A live Elasticsearch client: base URL + optional API key + a
/// `ureq` agent. TLS is the `rustls` default (webpki roots,
/// standard CA validation, no custom verifier, no pinning — D-14);
/// there is no code path that disables verification.
pub struct EsClient {
    base_url: String,
    api_key: Option<zeroize::Zeroizing<String>>,
    agent: ureq::Agent,
}

impl EsClient {
    /// Build a client for an enabled configuration. Returns `None`
    /// when ES is not configured (disabled or no base URL). The API
    /// key is required: ES 8+/9.x ships security-on-by-default, and
    /// an unauthenticated cluster is an unsupported configuration
    /// (security doc §8).
    pub fn from_config(engine: &Engine, cfg: &EsConfig) -> Result<Option<EsClient>, ApiError> {
        if !cfg.enabled || cfg.base_url.trim().is_empty() {
            return Ok(None);
        }
        let secret_id = cfg.api_key_secret_id.as_deref().ok_or_else(|| {
            ApiError::validation(
                "Elasticsearch is enabled but has no API key secret configured; store one via secrets.create and set it with search.elasticsearch.configure".to_string(),
            )
        })?;
        let api_key = read_api_key(engine, secret_id)?;
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(ES_REQUEST_TIMEOUT))
            .build()
            .new_agent();
        Ok(Some(EsClient {
            base_url: cfg.base_url.trim_end_matches('/').to_string(),
            api_key: Some(api_key),
            agent,
        }))
    }

    /// Shorten the global timeout (mirror path, #79: one document
    /// must not hold the single-threaded engine for 10s x2 against a
    /// down cluster; failures queue for the bounded drain).
    fn with_timeout(mut self, timeout: Duration) -> Self {
        self.agent = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .build()
            .new_agent();
        self
    }

    /// Build a short-timeout client for probes.
    fn probe_agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(ES_PROBE_TIMEOUT))
            .build()
            .new_agent()
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
        content_type: &str,
    ) -> Result<Value, EsError> {
        self.request_with_agent(&self.agent, method, path, body, content_type)
    }

    fn request_with_agent(
        &self,
        agent: &ureq::Agent,
        method: &str,
        path: &str,
        body: Option<&str>,
        content_type: &str,
    ) -> Result<Value, EsError> {
        let url = format!("{}{}", self.base_url, path);
        let auth = self.api_key.as_ref().map(|key| format!("ApiKey {}", **key));
        // ureq 3 types GET/DELETE builders (`WithoutBody`) differently
        // from PUT/POST builders (`WithBody`), so each method builds
        // its own request; the header set is the same everywhere.
        let result = match method {
            "GET" => {
                let mut req = agent.get(&url);
                if let Some(a) = &auth {
                    req = req.header("Authorization", a);
                }
                req.header("Accept", "application/json").call()
            }
            "DELETE" => {
                let mut req = agent.delete(&url);
                if let Some(a) = &auth {
                    req = req.header("Authorization", a);
                }
                req.header("Accept", "application/json").call()
            }
            "PUT" => {
                let mut req = agent.put(&url);
                if let Some(a) = &auth {
                    req = req.header("Authorization", a);
                }
                let req = req.header("Accept", "application/json");
                match body {
                    Some(b) => req.header("Content-Type", content_type).send(b),
                    None => req.send(""),
                }
            }
            "POST" => {
                let mut req = agent.post(&url);
                if let Some(a) = &auth {
                    req = req.header("Authorization", a);
                }
                let req = req.header("Accept", "application/json");
                match body {
                    Some(b) => req.header("Content-Type", content_type).send(b),
                    None => req.send(""),
                }
            }
            _ => return Err(EsError::Transport(format!("unsupported method {method}"))),
        };
        match result {
            Ok(mut res) => {
                let status = res.status().as_u16();
                if !(200..300).contains(&status) {
                    return Err(EsError::Status(status, "unexpected status".to_string()));
                }
                let text = res
                    .body_mut()
                    .read_to_string()
                    .map_err(|e| EsError::Transport(format!("reading response body: {e}")))?;
                if text.trim().is_empty() {
                    return Ok(Value::Null);
                }
                serde_json::from_str(&text)
                    .map_err(|e| EsError::Parse(format!("invalid JSON from {method} {path}: {e}")))
            }
            Err(ureq::Error::StatusCode(code)) => {
                Err(EsError::Status(code, "HTTP error status".to_string()))
            }
            Err(e) => Err(EsError::Transport(e.to_string())),
        }
    }

    /// `GET /` — cluster info. A 200 with a `version.number` is the
    /// "this is a live Elasticsearch-compatible node" signal; the
    /// version is recorded (never trusted for licence decisions —
    /// those live in the docs).
    pub fn probe(&self) -> Result<Value, EsError> {
        let agent = Self::probe_agent();
        self.request_with_agent(&agent, "GET", "/", None, "application/json")
    }

    /// `GET /_cluster/health` (no timeout beyond the probe budget).
    pub fn cluster_health(&self) -> Result<Value, EsError> {
        let agent = Self::probe_agent();
        self.request_with_agent(&agent, "GET", "/_cluster/health", None, "application/json")
    }

    /// Create the versioned index with the v1 mapping if it does
    /// not exist yet. Mapping changes are a new index version +
    /// rebuild, never an in-place mutation.
    pub fn ensure_index(&self) -> Result<(), EsError> {
        match self.request(
            "GET",
            &format!("/{}", ES_INDEX_NAME),
            None,
            "application/json",
        ) {
            Ok(_) => Ok(()),
            Err(EsError::Status(404, _)) => {
                self.request(
                    "PUT",
                    &format!("/{}", ES_INDEX_NAME),
                    Some(&es_mapping_json()),
                    "application/json",
                )?;
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Delete the versioned index (404 = already gone, not an
    /// error). The data lives in SQLite; the index is rebuildable.
    pub fn delete_index(&self) -> Result<(), EsError> {
        match self.request(
            "DELETE",
            &format!("/{}", ES_INDEX_NAME),
            None,
            "application/json",
        ) {
            Ok(_) => Ok(()),
            Err(EsError::Status(404, _)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// `POST /_bulk` with NDJSON index actions. An `errors: true`
    /// response reports only the failed document ids (never content).
    pub fn bulk_upsert(&self, docs: &[SearchDocument]) -> Result<(), EsError> {
        if docs.is_empty() {
            return Ok(());
        }
        let mut ndjson = String::new();
        for doc in docs {
            ndjson.push_str(&format!(
                "{{\"index\":{{\"_index\":\"{ES_INDEX_NAME}\",\"_id\":\"{}\"}}}}\n",
                es_doc_id(&doc.record_type, &doc.molecule_id)
            ));
            ndjson.push_str(&serde_json::to_string(&es_document_json(doc)).map_err(|e| {
                EsError::Parse(format!("serialising document {}: {e}", doc.molecule_id))
            })?);
            ndjson.push('\n');
        }
        let res = self.request("POST", "/_bulk", Some(&ndjson), "application/x-ndjson")?;
        if res.get("errors").and_then(|v| v.as_bool()) == Some(true) {
            let mut failed: Vec<String> = Vec::new();
            if let Some(items) = res.get("items").and_then(|v| v.as_array()) {
                for item in items {
                    if let Some(index) = item.get("index") {
                        let status = index.get("status").and_then(|v| v.as_i64()).unwrap_or(0);
                        if !(200..300).contains(&status) {
                            if let Some(id) = index.get("_id").and_then(|v| v.as_str()) {
                                failed.push(id.to_string());
                            }
                        }
                    }
                }
            }
            return Err(EsError::Status(
                500,
                format!(
                    "bulk index reported errors for {} document(s): {}",
                    failed.len(),
                    failed.join(",")
                ),
            ));
        }
        Ok(())
    }

    /// `DELETE /{index}/_doc/{id}` (404 = already gone).
    pub fn delete_doc(&self, doc_id: &str) -> Result<(), EsError> {
        let encoded = doc_id.replace(':', "%3A");
        match self.request(
            "DELETE",
            &format!("/{ES_INDEX_NAME}/_doc/{encoded}"),
            None,
            "application/json",
        ) {
            Ok(_) => Ok(()),
            Err(EsError::Status(404, _)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// `POST /{index}/_search` — the provider pre-filter layer.
    /// `multi_match` over `title^10` + `body` (operator AND,
    /// `fuzziness: AUTO` for the typo-tolerant matching S-19 asks
    /// for), quoted phrases as `match_phrase`, plus term filters for
    /// the readable record types and the caller's filters. Returns
    /// candidates ordered by ES score (best first). No snippet or
    /// record content is taken from ES — snippets are rebuilt from
    /// the re-fetched SQLite record by `search_query`.
    pub fn search(
        &self,
        parsed: &ParsedQuery,
        record_types: &[String],
        filters: &SearchFilters,
        size: usize,
    ) -> Result<Vec<Candidate>, EsError> {
        if parsed.terms.is_empty() || record_types.is_empty() {
            return Ok(Vec::new());
        }
        let body = es_search_body(parsed, record_types, filters, size);
        let res = self.request(
            "POST",
            &format!("/{ES_INDEX_NAME}/_search"),
            Some(&serde_json::to_string(&body).map_err(|e| EsError::Parse(e.to_string()))?),
            "application/json",
        )?;
        let mut out = Vec::new();
        if let Some(hits) = res
            .get("hits")
            .and_then(|h| h.get("hits"))
            .and_then(|h| h.as_array())
        {
            for hit in hits {
                let id = hit.get("_id").and_then(|v| v.as_str()).unwrap_or("");
                let (record_type, molecule_id) = match id.split_once(':') {
                    Some((t, m)) => (t.to_string(), m.to_string()),
                    None => continue,
                };
                let rank = hit.get("_score").and_then(|v| v.as_f64()).unwrap_or(0.0);
                out.push(Candidate {
                    molecule_id,
                    record_type,
                    rank,
                });
            }
        }
        Ok(out)
    }

    /// Per-type document counts via one `_search` with a `terms`
    /// aggregation (size 0). A missing index (404) means zero
    /// documents, not an error.
    pub fn count_by_type(&self) -> Result<Map<String, Value>, EsError> {
        let body = json!({
            "size": 0,
            "aggs": {"by_type": {"terms": {"field": "record_type", "size": 32}}}
        });
        let res = match self.request(
            "POST",
            &format!("/{ES_INDEX_NAME}/_search"),
            Some(&serde_json::to_string(&body).map_err(|e| EsError::Parse(e.to_string()))?),
            "application/json",
        ) {
            Ok(v) => v,
            Err(EsError::Status(404, _)) => return Ok(empty_counts()),
            Err(e) => return Err(e),
        };
        let mut counts = empty_counts();
        if let Some(buckets) = res
            .get("aggregations")
            .and_then(|a| a.get("by_type"))
            .and_then(|b| b.get("buckets"))
            .and_then(|b| b.as_array())
        {
            for bucket in buckets {
                if let (Some(key), Some(n)) = (
                    bucket.get("key").and_then(|v| v.as_str()),
                    bucket.get("doc_count").and_then(|v| v.as_i64()),
                ) {
                    counts.insert(key.to_string(), json!(n));
                }
            }
        }
        Ok(counts)
    }

    /// Every document id in the index with its record type and
    /// indexed version (for reconcile). A missing index is empty.
    pub fn list_docs(&self) -> Result<Vec<EsDocRef>, EsError> {
        let body = json!({
            "size": 10000,
            "_source": ["record_type", "molecule_id", "record_version"],
            "query": {"match_all": {}}
        });
        let res = match self.request(
            "POST",
            &format!("/{ES_INDEX_NAME}/_search"),
            Some(&serde_json::to_string(&body).map_err(|e| EsError::Parse(e.to_string()))?),
            "application/json",
        ) {
            Ok(v) => v,
            Err(EsError::Status(404, _)) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut out = Vec::new();
        if let Some(hits) = res
            .get("hits")
            .and_then(|h| h.get("hits"))
            .and_then(|h| h.as_array())
        {
            for hit in hits {
                let id = hit.get("_id").and_then(|v| v.as_str()).unwrap_or("");
                let src = hit.get("_source");
                let record_type = src
                    .and_then(|s| s.get("record_type"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let molecule_id = src
                    .and_then(|s| s.get("molecule_id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let version = src
                    .and_then(|s| s.get("record_version"))
                    .and_then(|v| v.as_i64());
                if !id.is_empty() {
                    out.push((id.to_string(), record_type, molecule_id, version));
                }
            }
        }
        Ok(out)
    }
}

fn empty_counts() -> Map<String, Value> {
    let mut counts = Map::new();
    for t in RECORD_TYPES {
        counts.insert(t.to_string(), json!(0));
    }
    counts
}

/// Deterministic ES document id: `<record_type>:<molecule_id>`.
/// Redelivery of the same event is an idempotent overwrite.
pub fn es_doc_id(record_type: &str, molecule_id: &str) -> String {
    format!("{record_type}:{molecule_id}")
}

/// The ES document for one (already redacted) [`SearchDocument`].
/// ONLY allow-listed fields: the Step 6 v1 mappings, extended to ES
/// (mappings doc §7). The `filters` object carries the companion
/// filter fields as structured data (`dynamic: false` in the mapping
/// — unknown keys are stored, never indexed as text).
pub fn es_document_json(doc: &SearchDocument) -> Value {
    let filters: Value =
        serde_json::from_str(&doc.filters_json).unwrap_or(Value::Object(Map::new()));
    json!({
        "molecule_id": doc.molecule_id,
        "source_id": doc.source_id,
        "record_type": doc.record_type,
        "record_version": doc.record_version,
        "title": doc.title,
        "body": doc.body,
        "status": doc.status,
        "assignee": doc.assignee,
        "owner": doc.owner,
        "category": doc.category,
        "filters": filters,
        "created_at": doc.created_at,
        "updated_at": doc.updated_at,
        "mapping_version": doc.schema_version,
    })
}

/// The v1 index mapping for `molecule_itsm_v1`: `dynamic: strict`
/// (no surprise fields — a field not in the mapping is refused, not
/// silently indexed), single shard / zero replicas (single-node
/// local deployment), standard analyzer, title boosted at query
/// time (not in the mapping — the boost lives in the query, next to
/// the FTS5 BM25 weights, so it stays visible in one place).
pub fn es_mapping_json() -> String {
    serde_json::to_string(&json!({
        "settings": {"number_of_shards": 1, "number_of_replicas": 0},
        "mappings": {
            "dynamic": "strict",
            "properties": {
                "molecule_id": {"type": "keyword"},
                "source_id": {"type": "keyword"},
                "record_type": {"type": "keyword"},
                "record_version": {"type": "long"},
                "title": {"type": "text"},
                "body": {"type": "text"},
                "status": {"type": "keyword"},
                "assignee": {"type": "keyword"},
                "owner": {"type": "keyword"},
                "category": {"type": "keyword"},
                "filters": {"type": "object", "dynamic": false},
                "created_at": {"type": "date"},
                "updated_at": {"type": "date"},
                "mapping_version": {"type": "long"}
            }
        }
    }))
    .unwrap_or_else(|_| "{}".to_string())
}

/// Build the ES `_search` body for a parsed query. Phrases from the
/// user's quoted input become `match_phrase` clauses (adjacency, in
/// order — the FTS5 phrase semantics); bare terms become one
/// `multi_match` (operator AND, `fuzziness: AUTO`). Filters are term
/// filters on the keyword fields. The query structure comes from
/// code; only the terms come from the user (same discipline as the
/// FTS5 query builder — user input is never interpolated into query
/// syntax).
pub fn es_search_body(
    parsed: &ParsedQuery,
    record_types: &[String],
    filters: &SearchFilters,
    size: usize,
) -> Value {
    let mut must: Vec<Value> = Vec::new();
    for phrase in &parsed.phrases {
        if phrase.trim().is_empty() {
            continue;
        }
        must.push(json!({
            "multi_match": {
                "query": phrase,
                "fields": ["title^10", "body"],
                "type": "phrase"
            }
        }));
    }
    if !parsed.terms.is_empty() {
        must.push(json!({
            "multi_match": {
                "query": parsed.terms.join(" "),
                "fields": ["title^10", "body"],
                "operator": "and",
                "fuzziness": "AUTO"
            }
        }));
    }
    let mut filter: Vec<Value> = vec![json!({"terms": {"record_type": record_types}})];
    if let Some(state) = &filters.state {
        filter.push(json!({"term": {"status": state}}));
    }
    if let Some(assignee) = &filters.assignee {
        filter.push(json!({"term": {"assignee": assignee}}));
    }
    if let Some(owner) = &filters.owner {
        filter.push(json!({"term": {"owner": owner}}));
    }
    if let Some(category) = &filters.category {
        filter.push(json!({"term": {"category": category}}));
    }
    if filters.date_from.is_some() || filters.date_to.is_some() {
        let mut range = Map::new();
        if let Some(from) = &filters.date_from {
            range.insert("gte".to_string(), json!(from));
        }
        if let Some(to) = &filters.date_to {
            range.insert("lte".to_string(), json!(to));
        }
        filter.push(json!({"range": {"created_at": range}}));
    }
    json!({
        "size": size,
        "_source": false,
        "query": {"bool": {"must": must, "filter": filter}}
    })
}

// ---------------------------------------------------------------------------
// Cached state (search_elasticsearch_state) — what search.status
// reports. Updated ONLY by live observations (probe, query attempt,
// drain, rebuild, reconcile); search.status never touches the
// network, so the shell header's status read stays fast.
// ---------------------------------------------------------------------------

struct EsStateRow {
    state: String,
    last_probe_at: Option<String>,
    last_error: Option<String>,
    last_indexed_event_id: Option<String>,
    consecutive_failures: i64,
    counts_json: Option<String>,
}

fn read_state(conn: &Connection) -> EsStateRow {
    let row: Option<EsStateRowTuple> =
        conn.query_row(
            "SELECT state, last_probe_at, last_error, last_indexed_event_id, consecutive_failures, counts_json FROM search_elasticsearch_state WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .optional()
        .unwrap_or(None);
    match row {
        Some((
            state,
            last_probe_at,
            last_error,
            last_indexed_event_id,
            consecutive_failures,
            counts_json,
        )) => EsStateRow {
            state,
            last_probe_at,
            last_error,
            last_indexed_event_id,
            consecutive_failures,
            counts_json,
        },
        None => EsStateRow {
            state: "not-configured".to_string(),
            last_probe_at: None,
            last_error: None,
            last_indexed_event_id: None,
            consecutive_failures: 0,
            counts_json: None,
        },
    }
}

fn write_state(
    conn: &Connection,
    state: &str,
    last_probe_at: Option<&str>,
    last_error: Option<&str>,
    consecutive_failures: i64,
    counts_json: Option<&str>,
) {
    let _ = conn.execute(
        "UPDATE search_elasticsearch_state SET state = ?1, last_probe_at = COALESCE(?2, last_probe_at), last_error = ?3, consecutive_failures = ?4, counts_json = COALESCE(?5, counts_json), updated_at = ?6 WHERE id = 1",
        params![state, last_probe_at, last_error, consecutive_failures, counts_json, now_str()],
    );
}

fn set_last_indexed_event(conn: &Connection, event_id: &str) {
    let _ = conn.execute(
        "UPDATE search_elasticsearch_state SET last_indexed_event_id = ?1, updated_at = ?2 WHERE id = 1",
        params![event_id, now_str()],
    );
}

/// The `elasticsearch` block of `search.status` (+ the health
/// entry detail). Cached state only — no network. Counts are the
/// last live `_count` (null when never probed); the ES mapping
/// version is the Step 6 v1 allow-list version, shared with FTS5.
pub fn health_json(conn: &Connection) -> Value {
    let cfg = load_config(conn);
    let row = read_state(conn);
    let pending = pending_count(conn);
    if !cfg.enabled || cfg.base_url.trim().is_empty() {
        return json!({
            "state": "not-configured",
            "note": "Elasticsearch is not configured (Step 11 provider not configured). Search is served by the local SQLite FTS5 provider; nothing is sent to an external cluster. Configure it from Search Index (Admin) — Model B one-command local setup or Model A operator-managed external.",
            "model": null,
            "baseUrl": null,
            "indexName": ES_INDEX_NAME,
            "apiKeyConfigured": false,
            "lastIndexedEventId": null,
            "pendingDocuments": pending,
            "lastError": null,
            "lastProbeAt": null,
            "consecutiveFailures": 0,
            "counts": null,
            "schemaVersion": ES_SCHEMA_VERSION,
            "pinnedVersion": ES_PINNED_VERSION,
            "bundlingGate": "Model B cannot ship until licence sign-off + OpenSearch evaluation (OPEN-11-1).",
        });
    }
    let state = if row.state == "available" && pending > 0 {
        "degraded"
    } else {
        row.state.as_str()
    };
    let note = match state {
        "available" => "Elasticsearch is reachable and the index is up to date.".to_string(),
        "degraded" => format!(
            "Elasticsearch is reachable but {pending} document(s) are waiting to be indexed (pending queue)."
        ),
        "unavailable" => format!(
            "Elasticsearch is configured but unreachable — search falls back to SQLite FTS5 with a visible notice. Last error: {}.",
            row.last_error.as_deref().unwrap_or("unknown")
        ),
        _ => "Elasticsearch state unknown.".to_string(),
    };
    let counts: Value = match &row.counts_json {
        Some(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        None => Value::Null,
    };
    json!({
        "state": state,
        "note": note,
        "model": cfg.model,
        "baseUrl": cfg.base_url,
        "indexName": cfg.index_name,
        "apiKeyConfigured": cfg.api_key_secret_id.as_deref().map(|s| !s.is_empty()).unwrap_or(false),
        "lastIndexedEventId": row.last_indexed_event_id,
        "pendingDocuments": pending,
        "lastError": row.last_error,
        "lastProbeAt": row.last_probe_at,
        "consecutiveFailures": row.consecutive_failures,
        "counts": counts,
        "schemaVersion": ES_SCHEMA_VERSION,
        "pinnedVersion": ES_PINNED_VERSION,
        "bundlingGate": "Model B cannot ship until licence sign-off + OpenSearch evaluation (OPEN-11-1).",
    })
}

/// `health.list` entry for the ES provider.
pub fn health_entry(conn: &Connection) -> Value {
    let h = health_json(conn);
    let state = h["state"].as_str().unwrap_or("not-configured");
    let (ui_state, detail) = match state {
        "not-configured" => (
            "not-configured",
            "Elasticsearch is not configured; search is served by SQLite FTS5.".to_string(),
        ),
        "available" => (
            "running",
            "Elasticsearch is reachable; the search index is up to date.".to_string(),
        ),
        "degraded" => (
            "degraded",
            format!(
                "Elasticsearch is reachable but {} document(s) are waiting to be indexed.",
                h["pendingDocuments"].as_i64().unwrap_or(0)
            ),
        ),
        "unavailable" => (
            "degraded",
            format!(
                "Elasticsearch is unreachable — search falls back to SQLite FTS5. Last error: {}.",
                h["lastError"].as_str().unwrap_or("unknown")
            ),
        ),
        _ => ("degraded", "Elasticsearch state unknown.".to_string()),
    };
    json!({
        "service": "search-elasticsearch",
        "state": ui_state,
        "detail": detail,
        "lastCheckedAt": now_str(),
    })
}

/// Record a successful live observation: state available (or
/// degraded while the pending queue is non-empty), failures reset,
/// last error cleared, counts refreshed when supplied.
fn note_probe_success(conn: &Connection, counts: Option<Map<String, Value>>) {
    let counts_json = counts.map(|c| serde_json::to_string(&Value::Object(c)).unwrap_or_default());
    let state = if pending_count(conn) > 0 {
        "degraded"
    } else {
        "available"
    };
    write_state(
        conn,
        state,
        Some(&now_str()),
        None,
        0,
        counts_json.as_deref(),
    );
    // A successful probe is evidence the cluster is back: pending
    // rows become due immediately instead of waiting out a backoff
    // computed while the cluster was down (Step 11 fix — the
    // degrade/recover test showed recovery stalling on the backoff).
    let _ = conn.execute(
        "UPDATE search_es_pending SET next_retry_at = ?1",
        params![now_str()],
    );
}

/// Recompute the cached per-type ES counts from the local version
/// table (`search_es_doc_versions`) — the authoritative record of
/// what the cluster holds, advanced only on successful mirror ops.
/// Called after every successful mirror upsert/delete so
/// `search.status` per-type counts stay fresh without a network
/// round-trip (`health_json` must never do network I/O). Without
/// this, counts only refreshed on probe/rebuild and went stale
/// after ordinary mirroring (Step 11 fix).
fn refresh_counts_from_versions(conn: &Connection) {
    let mut counts = empty_counts();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT record_type, COUNT(*) FROM search_es_doc_versions WHERE deleted = 0 GROUP BY record_type",
    ) {
        if let Ok(rows) =
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        {
            for row in rows.flatten() {
                counts.insert(row.0, json!(row.1));
            }
        }
    }
    let counts_json = serde_json::to_string(&Value::Object(counts)).unwrap_or_default();
    let _ = conn.execute(
        "UPDATE search_elasticsearch_state SET counts_json = ?1 WHERE id = 1",
        params![counts_json],
    );
}

/// Record a failed live observation: state unavailable, failure
/// count +1, last error kept (it is the operator's diagnostic, and
/// it never contains record content — only transport/status text).
fn note_probe_failure(conn: &Connection, reason: &str) {
    let row = read_state(conn);
    write_state(
        conn,
        "unavailable",
        Some(&now_str()),
        Some(reason),
        row.consecutive_failures + 1,
        None,
    );
}

// ---------------------------------------------------------------------------
// Dual-write mirror (called from search.rs apply_record)
// ---------------------------------------------------------------------------

/// Documents waiting for ES (dual-write queue). Never silently
/// dropped; visible in `search.status` and health.
pub fn pending_count(conn: &Connection) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM search_es_pending", [], |r| r.get(0))
        .unwrap_or(0)
}

fn stored_version(conn: &Connection, molecule_id: &str) -> Option<(Option<i64>, bool)> {
    conn.query_row(
        "SELECT record_version, deleted FROM search_es_doc_versions WHERE molecule_id = ?1",
        params![molecule_id],
        |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, i64>(1)? != 0)),
    )
    .optional()
    .unwrap_or(None)
}

fn set_stored_version(
    conn: &Connection,
    molecule_id: &str,
    record_type: &str,
    version: Option<i64>,
    deleted: bool,
) {
    let _ = conn.execute(
        "INSERT INTO search_es_doc_versions(molecule_id, record_type, record_version, deleted, updated_at) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(molecule_id) DO UPDATE SET record_type = excluded.record_type, record_version = excluded.record_version, deleted = excluded.deleted, updated_at = excluded.updated_at",
        params![molecule_id, record_type, version, if deleted { 1 } else { 0 }, now_str()],
    );
}

fn queue_pending(conn: &Connection, molecule_id: &str, record_type: &str, op: &str, reason: &str) {
    let _ = conn.execute(
        "INSERT INTO search_es_pending(molecule_id, record_type, op, attempts, last_error, next_retry_at, created_at) VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6) ON CONFLICT(molecule_id, record_type) DO UPDATE SET op = excluded.op, last_error = excluded.last_error, next_retry_at = excluded.next_retry_at",
        params![molecule_id, record_type, op, reason, now_str(), now_str()],
    );
}

/// #79: is the ES circuit breaker open (recent failure)? The
/// mirror path used to ignore the breaker the query path honours,
/// so every indexed document paid a full network timeout against a
/// down cluster — a 668-document reindex became an apparent hang.
/// While open, mirror writes queue immediately with no network.
fn circuit_open(conn: &Connection) -> bool {
    let row = read_state(conn);
    if row.state != "unavailable" {
        return false;
    }
    match &row.last_probe_at {
        Some(last) => chrono::DateTime::parse_from_rfc3339(last)
            .map(|ts| {
                chrono::Utc::now()
                    .signed_duration_since(ts.with_timezone(&chrono::Utc))
                    .num_seconds()
                    < ES_CIRCUIT_BREAKER_SECS
            })
            .unwrap_or(false),
        None => false,
    }
}

/// Mirror one upsert to ES. FTS5 has already been written by the
/// caller; this never fails the caller's write — on transport
/// failure the document is queued for the bounded drain.
pub fn mirror_upsert(engine: &Engine, doc: &SearchDocument) -> Result<EsMirror, SearchIndexError> {
    let conn = &engine.conn;
    if !es_configured(conn) {
        return Ok(EsMirror::NotConfigured);
    }
    // Version guard: an older upsert never overwrites a newer
    // indexed version, and never resurrects an applied delete.
    if let Some((stored, deleted)) = stored_version(conn, &doc.molecule_id) {
        if deleted {
            if let (Some(new_v), Some(old_v)) = (doc.record_version, stored) {
                if new_v <= old_v {
                    return Ok(EsMirror::Skipped);
                }
            } else if doc.record_version.is_none() {
                return Ok(EsMirror::Skipped);
            }
        } else if let (Some(new_v), Some(old_v)) = (doc.record_version, stored) {
            if new_v <= old_v {
                return Ok(EsMirror::Skipped);
            }
        }
    }
    if circuit_open(conn) {
        queue_pending(
            conn,
            &doc.molecule_id,
            &doc.record_type,
            "upsert",
            "Elasticsearch circuit breaker open (recent failure); queued without network attempt",
        );
        return Ok(EsMirror::Queued);
    }
    let client = match client_for_mirror(engine, conn)? {
        Some(c) => c,
        None => return Ok(EsMirror::NotConfigured),
    };
    match client
        .ensure_index()
        .and_then(|()| client.bulk_upsert(std::slice::from_ref(doc)))
    {
        Ok(()) => {
            set_stored_version(
                conn,
                &doc.molecule_id,
                &doc.record_type,
                doc.record_version,
                false,
            );
            let _ = conn.execute(
                "DELETE FROM search_es_pending WHERE molecule_id = ?1",
                params![doc.molecule_id],
            );
            refresh_counts_from_versions(conn);
            Ok(EsMirror::Applied)
        }
        Err(e) => {
            queue_pending(
                conn,
                &doc.molecule_id,
                &doc.record_type,
                "upsert",
                &e.message(),
            );
            note_probe_failure(conn, &e.message());
            Ok(EsMirror::Queued)
        }
    }
}

/// Mirror one delete to ES. `record_version` is the version of the
/// record being deleted (from the FTS5 companion row, read before
/// the FTS5 delete); a delete only wins over upserts at or below
/// that version. `None` means "delete unconditionally" (used by the
/// provider-interface delete, where no version is known).
pub fn mirror_delete(
    engine: &Engine,
    molecule_id: &str,
    record_type: &str,
    record_version: Option<i64>,
) -> Result<EsMirror, SearchIndexError> {
    let conn = &engine.conn;
    if !es_configured(conn) {
        return Ok(EsMirror::NotConfigured);
    }
    if let Some((stored, deleted)) = stored_version(conn, molecule_id) {
        if deleted {
            return Ok(EsMirror::Skipped);
        }
        if let (Some(del_v), Some(old_v)) = (record_version, stored) {
            if del_v < old_v {
                // A newer version is already indexed; this stale
                // delete must not remove it.
                return Ok(EsMirror::Skipped);
            }
        }
    }
    if circuit_open(conn) {
        queue_pending(
            conn,
            molecule_id,
            record_type,
            "delete",
            "Elasticsearch circuit breaker open (recent failure); queued without network attempt",
        );
        return Ok(EsMirror::Queued);
    }
    let client = match client_for_mirror(engine, conn)? {
        Some(c) => c,
        None => return Ok(EsMirror::NotConfigured),
    };
    let doc_id = es_doc_id(record_type, molecule_id);
    match client.delete_doc(&doc_id) {
        Ok(()) => {
            set_stored_version(conn, molecule_id, record_type, record_version, true);
            let _ = conn.execute(
                "DELETE FROM search_es_pending WHERE molecule_id = ?1",
                params![molecule_id],
            );
            refresh_counts_from_versions(conn);
            Ok(EsMirror::Applied)
        }
        Err(e) => {
            queue_pending(conn, molecule_id, record_type, "delete", &e.message());
            note_probe_failure(conn, &e.message());
            Ok(EsMirror::Queued)
        }
    }
}

/// Build a client for the mirror path. A missing/unreadable API key
/// secret is a configuration failure: queue nothing silently —
/// return `Ok(None)` (mirror skipped) and record the reason, so the
/// operator sees it in `search.status` instead of a silent gap.
/// (The configure path validates the secret exists, so this is the
/// "secret deleted after configure" guard.)
fn client_for_mirror(
    engine: &Engine,
    conn: &Connection,
) -> Result<Option<EsClient>, SearchIndexError> {
    let cfg = load_config(conn);
    match EsClient::from_config(engine, &cfg) {
        Ok(c) => Ok(c.map(|client| client.with_timeout(Duration::from_secs(2)))),
        Err(e) => {
            note_probe_failure(conn, &e.message);
            Ok(None)
        }
    }
}

/// Drain the pending queue (bounded): rebuild each queued document
/// from SQLite (never trust a stored payload — there is none) and
/// apply it. Returns the remaining pending count. A failure
/// increments attempts with exponential backoff (cap 300 s); after
/// 10 attempts the row stays pending with the last error — visible,
/// never dropped, repairable by reconcile/rebuild.
pub fn drain_pending(engine: &Engine, cap: i64) -> Result<i64, SearchIndexError> {
    drain_pending_deadline(engine, cap, None)
}

/// Deadline-bounded drain (#79): checks before each queued document.
pub fn drain_pending_deadline(
    engine: &Engine,
    cap: i64,
    deadline: Option<std::time::Instant>,
) -> Result<i64, SearchIndexError> {
    let conn = &engine.conn;
    let rows: Vec<(String, String, String, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT molecule_id, record_type, op, attempts FROM search_es_pending WHERE next_retry_at <= ?1 ORDER BY created_at ASC LIMIT ?2",
        )?;
        let now = now_str();
        let mapped = stmt.query_map(params![now, cap], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in mapped {
            out.push(r?);
        }
        out
    };
    for (molecule_id, record_type, op, attempts) in rows {
        if deadline.is_some_and(|d| std::time::Instant::now() >= d) {
            break;
        }
        // Resolve the source id for the rebuild: the FTS5 companion
        // row knows it while the record exists; for a deleted
        // record the delete op needs no rebuild.
        let result: Result<EsMirror, SearchIndexError> = if op == "delete" {
            mirror_delete(engine, &molecule_id, &record_type, None)
        } else {
            let source_id: Option<String> = conn
                .query_row(
                    "SELECT source_id FROM search_documents WHERE molecule_id = ?1",
                    params![molecule_id],
                    |r| r.get(0),
                )
                .optional()?;
            match source_id {
                Some(source_id) => match build_document(conn, &record_type, &source_id)? {
                    Some(doc) => mirror_upsert(engine, &doc),
                    // Record gone since queueing: the upsert
                    // becomes a delete.
                    None => mirror_delete(engine, &molecule_id, &record_type, None),
                },
                // No companion row and no source id: nothing to
                // rebuild — drop the stale queue row (the record
                // never existed in FTS5 either).
                None => {
                    conn.execute(
                        "DELETE FROM search_es_pending WHERE molecule_id = ?1",
                        params![molecule_id],
                    )?;
                    Ok(EsMirror::Applied)
                }
            }
        };
        match result {
            Ok(EsMirror::Applied) | Ok(EsMirror::Skipped) | Ok(EsMirror::NotConfigured) => {}
            Ok(EsMirror::Queued) => {
                // mirror_* already re-queued with the fresh error;
                // bump attempts + backoff here.
                let backoff =
                    std::cmp::min(1_i64 << std::cmp::min(attempts, 8), ES_MAX_BACKOFF_SECS);
                let next = chrono::Utc::now() + chrono::Duration::seconds(backoff);
                let _ = conn.execute(
                    "UPDATE search_es_pending SET attempts = ?1, next_retry_at = ?2 WHERE molecule_id = ?3",
                    params![attempts + 1, next.format("%Y-%m-%dT%H:%M:%SZ").to_string(), molecule_id],
                );
            }
            Err(e) => {
                let backoff =
                    std::cmp::min(1_i64 << std::cmp::min(attempts, 8), ES_MAX_BACKOFF_SECS);
                let next = chrono::Utc::now() + chrono::Duration::seconds(backoff);
                let _ = conn.execute(
                    "UPDATE search_es_pending SET attempts = ?1, last_error = ?2, next_retry_at = ?3 WHERE molecule_id = ?4",
                    params![attempts + 1, e.message(), next.format("%Y-%m-%dT%H:%M:%SZ").to_string(), molecule_id],
                );
            }
        }
    }
    Ok(pending_count(conn))
}

/// After an event is applied to FTS5, record it as indexed in ES
/// when the mirror effect is in place: no pending row for the
/// record AND the ES version table holds a version >= the current
/// record version (or a delete marker when the record is gone).
/// This is what `search.status` reports as `lastIndexedEventId`
/// for ES — the last event whose effect provably reached ES.
pub fn sync_event_indexed(
    conn: &Connection,
    event_id: &str,
    record_type: &str,
    source_id: &str,
) -> Result<(), SearchIndexError> {
    if !es_configured(conn) {
        return Ok(());
    }
    let molecule_id: Option<String> = conn
        .query_row(
            "SELECT molecule_id FROM search_documents WHERE source_id = ?1 AND record_type = ?2",
            params![source_id, record_type],
            |r| r.get(0),
        )
        .optional()?;
    let molecule_id = match molecule_id {
        Some(m) => m,
        None => {
            // Record gone from FTS5 (deleted): the delete marker in
            // the version table is the proof. The molecule id is
            // unknown here, so nothing can be proven — leave the
            // last-indexed event id unchanged (honest, not faked).
            return Ok(());
        }
    };
    let pending: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM search_es_pending WHERE molecule_id = ?1",
            params![molecule_id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if pending > 0 {
        return Ok(());
    }
    let current_version: Option<Option<i64>> = conn
        .query_row(
            "SELECT record_version FROM search_documents WHERE molecule_id = ?1",
            params![molecule_id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(Some(current)) = current_version {
        if let Some((Some(stored), false)) = stored_version(conn, &molecule_id) {
            if stored >= current {
                set_last_indexed_event(conn, event_id);
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Query path state (circuit breaker)
// ---------------------------------------------------------------------------

/// Decide what the query path does with ES, honouring the circuit
/// breaker: a cluster that failed recently is not re-attempted on
/// every query (30 s half-open). Building the client needs the
/// Engine (API key decrypt); a missing secret is recorded and
/// reported as unavailable, never as configured-and-healthy.
pub fn client_for_query(engine: &Engine) -> EsQueryState {
    let cfg = load_config(&engine.conn);
    if !cfg.enabled || cfg.base_url.trim().is_empty() {
        return EsQueryState::NotConfigured;
    }
    let row = read_state(&engine.conn);
    if row.state == "unavailable" {
        if let Some(last) = &row.last_probe_at {
            if let Ok(ts) = chrono::DateTime::parse_from_rfc3339(last) {
                let age = chrono::Utc::now().signed_duration_since(ts.with_timezone(&chrono::Utc));
                if age.num_seconds() < ES_CIRCUIT_BREAKER_SECS {
                    return EsQueryState::Unavailable(
                        row.last_error
                            .unwrap_or_else(|| "Elasticsearch unreachable".to_string()),
                    );
                }
            }
        }
    }
    match EsClient::from_config(engine, &cfg) {
        Ok(Some(client)) => EsQueryState::Available(client),
        Ok(None) => EsQueryState::NotConfigured,
        Err(e) => {
            note_probe_failure(&engine.conn, &e.message);
            EsQueryState::Unavailable(e.message)
        }
    }
}

/// After an ES search succeeds, record the cluster healthy (and
/// refresh nothing else — counts refresh on probe/rebuild).
pub fn note_query_success(conn: &Connection) {
    note_probe_success(conn, None);
}

/// After an ES search fails, record the failure (circuit breaker
/// + D-10 notice source) and return the degradation notice.
pub fn note_query_failure(conn: &Connection, reason: &str) -> String {
    note_probe_failure(conn, reason);
    ES_DEGRADED_NOTICE.to_string()
}

// ---------------------------------------------------------------------------
// Rebuild / reconcile (admin, audited)
// ---------------------------------------------------------------------------

/// Full ES rebuild from SQLite: delete + recreate the versioned
/// index (or delete-by-query for a per-type scope), then bulk every
/// authoritative record through the normal build path. A single
/// poison record never aborts the rebuild — it is skipped, counted,
/// and left as reconcile drift (same rule as the FTS5 reindex).
/// When ES is unreachable the rebuild is refused with a clear error
/// (it must not silently queue thousands of docs and report
/// success); the caller can retry when the cluster is back.
pub fn rebuild_es(engine: &Engine, record_type: Option<&str>) -> Result<Value, ApiError> {
    let cfg = load_config(&engine.conn);
    let client = EsClient::from_config(engine, &cfg)?
        .ok_or_else(|| ApiError::validation("Elasticsearch is not configured".to_string()))?;
    // The cluster must answer before we drop the index.
    client.probe().map_err(|e| {
        note_probe_failure(&engine.conn, &e.message());
        ApiError::unknown(format!(
            "Elasticsearch is unreachable, rebuild refused: {}",
            e.message()
        ))
    })?;
    let started = std::time::Instant::now();
    if let Some(t) = record_type {
        // Per-type scope: delete-by-query for the type, then bulk
        // that type. (The index itself is shared across types.)
        let body = json!({"query": {"term": {"record_type": t}}});
        let _ = client.request(
            "POST",
            &format!("/{ES_INDEX_NAME}/_delete_by_query"),
            Some(&serde_json::to_string(&body).map_err(ApiError::from)?),
            "application/json",
        );
    } else {
        client.delete_index().map_err(ApiError::from)?;
        client.ensure_index().map_err(ApiError::from)?;
    }
    let ids =
        crate::search::authoritative_ids(&engine.conn, record_type).map_err(ApiError::from)?;
    let total = ids.len() as i64;
    let mut indexed: i64 = 0;
    let mut skipped: i64 = 0;
    let mut batch: Vec<SearchDocument> = Vec::new();
    let flush = |client: &EsClient, batch: &mut Vec<SearchDocument>| -> Result<(), ApiError> {
        if batch.is_empty() {
            return Ok(());
        }
        client.bulk_upsert(batch).map_err(ApiError::from)?;
        batch.clear();
        Ok(())
    };
    for (rt, source_id) in &ids {
        match build_document(&engine.conn, rt, source_id) {
            Ok(Some(doc)) => {
                set_stored_version(
                    &engine.conn,
                    &doc.molecule_id,
                    &doc.record_type,
                    doc.record_version,
                    false,
                );
                batch.push(doc);
                indexed += 1;
                if batch.len() >= ES_BULK_BATCH {
                    flush(&client, &mut batch)?;
                }
            }
            Ok(None) => {
                // Gone between listing and building: nothing to index.
            }
            Err(e) => {
                skipped += 1;
                let _ = engine.audit(
                    "system",
                    "search.elasticsearch.rebuild.skip",
                    source_id,
                    "failure",
                    &format!("record type {rt}: {}", e.message()),
                );
            }
        }
    }
    flush(&client, &mut batch)?;
    // Clear any pending rows for rebuilt docs (they are now indexed).
    let _ = engine.conn.execute("DELETE FROM search_es_pending", []);
    // Refresh the cached counts from the live cluster.
    let counts = client.count_by_type().ok();
    note_probe_success(&engine.conn, counts);
    Ok(json!({
        "recordType": record_type,
        "indexed": indexed,
        "skipped": skipped,
        "total": total,
        "durationMs": started.elapsed().as_millis() as i64,
        "status": if skipped > 0 { "completed-with-drift" } else { "completed" },
        "drift": skipped,
    }))
}

/// ES reconcile: compare the cluster's document ids (+ versions)
/// with the authoritative record set; re-index missing/stale docs,
/// delete orphaned docs. Returns repair counts + remaining drift
/// (pending rows after repair — 0 = consistent), mirroring the
/// FTS5 reconcile shape.
pub fn reconcile_es(engine: &Engine) -> Result<Value, ApiError> {
    let cfg = load_config(&engine.conn);
    let client = EsClient::from_config(engine, &cfg)?
        .ok_or_else(|| ApiError::validation("Elasticsearch is not configured".to_string()))?;
    client.probe().map_err(|e| {
        note_probe_failure(&engine.conn, &e.message());
        ApiError::unknown(format!(
            "Elasticsearch is unreachable, reconcile refused: {}",
            e.message()
        ))
    })?;
    let es_docs = client.list_docs().map_err(ApiError::from)?;
    let ids = crate::search::authoritative_ids(&engine.conn, None).map_err(ApiError::from)?;
    let checked = ids.len() as i64;
    // Expected set: (doc_id, version) per authoritative record.
    let mut expected: std::collections::HashMap<String, Option<i64>> =
        std::collections::HashMap::new();
    let mut expected_meta: std::collections::HashMap<String, (String, String)> =
        std::collections::HashMap::new();
    for (rt, source_id) in &ids {
        if let Ok(Some(doc)) = build_document(&engine.conn, rt, source_id) {
            let id = es_doc_id(&doc.record_type, &doc.molecule_id);
            expected.insert(id.clone(), doc.record_version);
            // Store the SOURCE id, not the molecule id: build_document
            // looks records up by source id (for incidents the
            // molecule id is the human number INC-000001, the source
            // id is the UUID — storing the number here made reconcile
            // silently skip re-indexing numbered records, counting
            // them missing but never restoring them. Step 11 fix,
            // caught by the reconcile integration test.
            expected_meta.insert(id, (doc.record_type.clone(), source_id.clone()));
        }
    }
    let mut missing: i64 = 0;
    let mut stale: i64 = 0;
    let mut removed: i64 = 0;
    let mut to_index: Vec<SearchDocument> = Vec::new();
    for (id, rt, molecule_id, version) in &es_docs {
        match expected.get(id) {
            None => {
                // Orphaned: in ES, not in SQLite — delete it.
                if client.delete_doc(id).is_ok() {
                    removed += 1;
                }
                let _ = engine.conn.execute(
                    "DELETE FROM search_es_doc_versions WHERE molecule_id = ?1",
                    params![molecule_id],
                );
            }
            Some(expected_version) => {
                if version != expected_version {
                    stale += 1;
                    if let Some((r, s)) = expected_meta.get(id) {
                        if let Ok(Some(doc)) = build_document(&engine.conn, r, s) {
                            to_index.push(doc);
                        }
                    }
                }
            }
        }
        let _ = rt;
    }
    for id in expected.keys() {
        if !es_docs.iter().any(|(eid, _, _, _)| eid == id) {
            missing += 1;
            if let Some((rt, source_id)) = expected_meta.get(id) {
                if let Ok(Some(doc)) = build_document(&engine.conn, rt, source_id) {
                    to_index.push(doc);
                }
            }
        }
    }
    if !to_index.is_empty() {
        for doc in &to_index {
            set_stored_version(
                &engine.conn,
                &doc.molecule_id,
                &doc.record_type,
                doc.record_version,
                false,
            );
        }
        for chunk in to_index.chunks(ES_BULK_BATCH) {
            client.bulk_upsert(chunk).map_err(ApiError::from)?;
        }
    }
    let drift = pending_count(&engine.conn);
    let counts = client.count_by_type().ok();
    note_probe_success(&engine.conn, counts);
    Ok(json!({
        "checked": checked,
        "missing": missing,
        "stale": stale,
        "removed": removed,
        "drift": drift,
    }))
}

// ---------------------------------------------------------------------------
// JSON-RPC methods (additive, apiVersion "1"; all search:admin-gated
// except none — ES configuration is administration, full stop)
// ---------------------------------------------------------------------------

fn config_json(conn: &Connection) -> Value {
    let cfg = load_config(conn);
    let h = health_json(conn);
    json!({
        "enabled": cfg.enabled,
        "model": cfg.model,
        "baseUrl": cfg.base_url,
        "indexName": cfg.index_name,
        "apiKeySecretId": cfg.api_key_secret_id,
        "apiKeyConfigured": cfg.api_key_secret_id.as_deref().map(|s| !s.is_empty()).unwrap_or(false),
        "state": h["state"],
        "note": h["note"],
        "lastError": h["lastError"],
        "lastProbeAt": h["lastProbeAt"],
        "pendingDocuments": h["pendingDocuments"],
        "pinnedVersion": ES_PINNED_VERSION,
        "openSearchAlternativeVersion": ES_OPENSEARCH_ALTERNATIVE_VERSION,
    })
}

/// `search.elasticsearch.configure` — set model / base URL / API
/// key secret, enable the provider. Validates the URL (loopback /
/// TLS rules), validates the secret exists, saves, audits, then
/// probes live and reports the honest outcome (a saved config for
/// a stopped node reports `unavailable` — it is not refused, and
/// it is not reported healthy).
pub fn elasticsearch_configure(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "search.elasticsearch.configure",
        Some(PERM_SEARCH_ADMIN),
    )?;
    let model = p_opt_str(params, "model").unwrap_or("b").to_string();
    if model != "a" && model != "b" {
        return Err(ApiError::validation(
            "model must be \"a\" (operator-managed external) or \"b\" (one-command local)"
                .to_string(),
        ));
    }
    let base_url_raw = p_str(params, "baseUrl")?.to_string();
    let base_url = validate_base_url(&base_url_raw, &model)?;
    let secret_id = p_str(params, "apiKeySecretId")?.to_string();
    if secret_id.trim().is_empty() {
        return Err(ApiError::validation(
            "apiKeySecretId is required — store the Elasticsearch API key via secrets.create first"
                .to_string(),
        ));
    }
    // The secret must exist (Step 7/8 pattern: references only).
    let exists: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM secrets WHERE id = ?1",
            params![secret_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if exists == 0 {
        return Err(ApiError::validation(format!(
            "API key secret '{secret_id}' does not exist; create it via secrets.create first"
        )));
    }
    let enabled = params
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    // Vault: fence checked before the reference change; binding
    // created for the elasticsearch consumer and errors propagated
    // (a saved config whose binding failed would be unusable).
    crate::vault::check_migration_fence(&engine.conn)?;
    let previous_secret_id = load_config(&engine.conn).api_key_secret_id;
    engine
        .conn
        .execute(
            "UPDATE search_elasticsearch_config SET enabled = ?1, model = ?2, base_url = ?3, api_key_secret_id = ?4, updated_by = ?5, updated_at = ?6 WHERE id = 1",
            params![if enabled { 1 } else { 0 }, model, base_url, secret_id, ctx.username, now_str()],
        )
        .map_err(ApiError::from)?;
    crate::vault::bind(engine, &ctx.username, &secret_id, "elasticsearch", "1")?;
    if let Some(prev) = previous_secret_id.as_deref() {
        if !prev.is_empty() && prev != secret_id {
            crate::vault::unbind(engine, &ctx.username, prev, "elasticsearch", "1")?;
        }
    }
    let _ = engine.audit(
        &ctx.username,
        "search.elasticsearch.configure",
        &format!("model {model} {base_url}"),
        "success",
        "",
    );
    // Live probe: report the honest outcome, never assume healthy.
    if enabled {
        match EsClient::from_config(engine, &load_config(&engine.conn)) {
            Ok(Some(client)) => match client.probe() {
                Ok(info) => {
                    let counts = client.count_by_type().ok();
                    note_probe_success(&engine.conn, counts);
                    let mut out = config_json(&engine.conn);
                    out["clusterVersion"] = info
                        .get("version")
                        .and_then(|v| v.get("number"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    return Ok(out);
                }
                Err(e) => {
                    note_probe_failure(&engine.conn, &e.message());
                }
            },
            Ok(None) => {}
            Err(e) => {
                note_probe_failure(&engine.conn, &e.message);
            }
        }
    } else {
        write_state(
            &engine.conn,
            "not-configured",
            Some(&now_str()),
            None,
            0,
            None,
        );
    }
    Ok(config_json(&engine.conn))
}

/// `search.elasticsearch.getConfig` — the configuration without
/// any credential value (the secret id reference is returned, as
/// in Step 7/8 instance lists; the value never is).
pub fn elasticsearch_get_config(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ = engine.require_session(
        params,
        "search.elasticsearch.getConfig",
        Some(PERM_SEARCH_ADMIN),
    )?;
    Ok(config_json(&engine.conn))
}

/// `search.elasticsearch.disable` — explicit disable (audited).
/// The FTS5 provider keeps serving; the ES index is left intact
/// on the cluster (an operator decision, not a delete — the index
/// is rebuildable from SQLite, and deleting cluster data from a
/// disable call would be a destructive surprise).
pub fn elasticsearch_disable(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "search.elasticsearch.disable",
        Some(PERM_SEARCH_ADMIN),
    )?;
    engine
        .conn
        .execute(
            "UPDATE search_elasticsearch_config SET enabled = 0, updated_by = ?1, updated_at = ?2 WHERE id = 1",
            params![ctx.username, now_str()],
        )
        .map_err(ApiError::from)?;
    write_state(
        &engine.conn,
        "not-configured",
        Some(&now_str()),
        None,
        0,
        None,
    );
    let _ = engine.audit(
        &ctx.username,
        "search.elasticsearch.disable",
        "elasticsearch",
        "success",
        "",
    );
    Ok(config_json(&engine.conn))
}

/// `search.elasticsearch.probe` — live probe (GET / + cluster
/// health + per-type counts); updates the cached state and returns
/// it. `search:admin`-gated.
pub fn elasticsearch_probe(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ = engine.require_session(
        params,
        "search.elasticsearch.probe",
        Some(PERM_SEARCH_ADMIN),
    )?;
    let cfg = load_config(&engine.conn);
    let client = EsClient::from_config(engine, &cfg)?
        .ok_or_else(|| ApiError::validation("Elasticsearch is not configured".to_string()))?;
    match client.probe() {
        Ok(info) => {
            let counts = client.count_by_type().ok();
            note_probe_success(&engine.conn, counts);
            let mut out = health_json(&engine.conn);
            out["clusterVersion"] = info
                .get("version")
                .and_then(|v| v.get("number"))
                .cloned()
                .unwrap_or(Value::Null);
            out["clusterHealth"] = client.cluster_health().ok().unwrap_or(Value::Null);
            Ok(out)
        }
        Err(e) => {
            note_probe_failure(&engine.conn, &e.message());
            Ok(health_json(&engine.conn))
        }
    }
}

/// `search.elasticsearch.rebuild` — full ES rebuild from SQLite
/// (audited, `search:admin`).
pub fn elasticsearch_rebuild(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "search.elasticsearch.rebuild",
        Some(PERM_SEARCH_ADMIN),
    )?;
    let record_type = p_opt_str(params, "recordType").map(|s| s.to_string());
    if let Some(t) = &record_type {
        if !RECORD_TYPES.contains(&t.as_str()) {
            return Err(ApiError::validation(format!("Unknown record type: {t}")));
        }
    }
    let result = rebuild_es(engine, record_type.as_deref())?;
    let _ = engine.audit(
        &ctx.username,
        "search.elasticsearch.rebuild",
        record_type.as_deref().unwrap_or("all"),
        "success",
        &format!("indexed {}", result["indexed"].as_i64().unwrap_or(0)),
    );
    Ok(result)
}

/// `search.elasticsearch.reconcile` — compare the cluster with
/// SQLite and repair drift (audited, `search:admin`).
pub fn elasticsearch_reconcile(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "search.elasticsearch.reconcile",
        Some(PERM_SEARCH_ADMIN),
    )?;
    let result = reconcile_es(engine)?;
    let _ = engine.audit(
        &ctx.username,
        "search.elasticsearch.reconcile",
        "elasticsearch",
        "success",
        &format!(
            "missing {} stale {} removed {} drift {}",
            result["missing"].as_i64().unwrap_or(0),
            result["stale"].as_i64().unwrap_or(0),
            result["removed"].as_i64().unwrap_or(0),
            result["drift"].as_i64().unwrap_or(0)
        ),
    );
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::{ParsedQuery, SearchDocument, SearchFilters};

    fn empty_filters() -> SearchFilters {
        SearchFilters {
            state: None,
            assignee: None,
            owner: None,
            category: None,
            date_from: None,
            date_to: None,
        }
    }

    fn sample_doc() -> SearchDocument {
        SearchDocument {
            molecule_id: "inc-1".to_string(),
            source_id: "inc-1".to_string(),
            record_type: "incident".to_string(),
            record_version: Some(2),
            number: Some("INC-000001".to_string()),
            title: "Core switch down".to_string(),
            body: "The core switch stopped responding.".to_string(),
            status: Some("new".to_string()),
            assignee: Some("op1".to_string()),
            owner: None,
            category: Some("network.device-down".to_string()),
            filters_json: "{\"priority\":\"P1\"}".to_string(),
            created_at: "2026-12-01T00:00:00Z".to_string(),
            updated_at: "2026-12-01T00:00:00Z".to_string(),
            schema_version: 1,
        }
    }

    #[test]
    fn es_doc_id_is_deterministic_and_namespaced() {
        assert_eq!(es_doc_id("incident", "inc-1"), "incident:inc-1");
        assert_eq!(
            es_doc_id("incident", "inc-1"),
            es_doc_id("incident", "inc-1")
        );
        assert_ne!(es_doc_id("incident", "inc-1"), es_doc_id("change", "inc-1"));
    }

    #[test]
    fn es_document_json_is_allow_list_only() {
        let doc = es_document_json(&sample_doc());
        // Only allow-listed fields exist — no number-adjacent secret
        // fields, no raw record, no credential of any kind.
        for key in [
            "molecule_id",
            "source_id",
            "record_type",
            "record_version",
            "title",
            "body",
            "status",
            "assignee",
            "owner",
            "category",
            "filters",
            "created_at",
            "updated_at",
            "mapping_version",
        ] {
            assert!(doc.get(key).is_some(), "missing allow-listed field {key}");
        }
        assert_eq!(doc["record_version"], 2);
        assert_eq!(doc["filters"]["priority"], "P1");
        assert_eq!(doc["mapping_version"], ES_SCHEMA_VERSION);
        let dumped = doc.to_string();
        assert!(!dumped.contains("password"));
        assert!(!dumped.contains("secret"));
        assert!(!dumped.contains("token"));
    }

    #[test]
    fn es_mapping_json_is_strict_and_versioned() {
        let mapping: Value = serde_json::from_str(&es_mapping_json()).unwrap();
        assert_eq!(mapping["mappings"]["dynamic"], "strict");
        assert_eq!(mapping["settings"]["number_of_shards"], 1);
        assert_eq!(mapping["settings"]["number_of_replicas"], 0);
        assert_eq!(mapping["mappings"]["properties"]["title"]["type"], "text");
        assert_eq!(
            mapping["mappings"]["properties"]["molecule_id"]["type"],
            "keyword"
        );
        assert_eq!(
            mapping["mappings"]["properties"]["filters"]["dynamic"],
            false
        );
    }

    #[test]
    fn es_search_body_has_no_prefix_clause() {
        // HONEST PARITY GAP (Step 11): FTS5 prefix `term*` has no ES
        // v1 equivalent. The provider must never build a `prefix`
        // query — if this test fails, the gap (and the docs) changed.
        let parsed = ParsedQuery {
            match_expr: String::new(),
            terms: vec!["quok".to_string(), "core".to_string()],
            phrases: vec!["core outage".to_string()],
        };
        let body = es_search_body(&parsed, &["incident".to_string()], &empty_filters(), 25);
        let dumped = body.to_string();
        assert!(
            !dumped.contains("prefix"),
            "ES body must not contain a prefix query: {dumped}"
        );
        // Phrases go out as match_phrase; bare terms as multi_match
        // with fuzziness AUTO; record types as a terms filter.
        assert!(dumped.contains("phrase"), "phrase clause missing: {dumped}");
        assert!(dumped.contains("AUTO"), "fuzziness AUTO missing: {dumped}");
        assert!(
            dumped.contains("record_type"),
            "record_type filter missing: {dumped}"
        );
        assert_eq!(body["size"], 25);
        assert_eq!(body["_source"], false);
    }

    #[test]
    fn validate_base_url_rules() {
        // Loopback http is fine for Model B.
        assert_eq!(
            validate_base_url("http://127.0.0.1:9200", "b").unwrap(),
            "http://127.0.0.1:9200"
        );
        // Trailing slash is stripped; default ports are kept as given.
        assert_eq!(
            validate_base_url("http://localhost:9200/", "b").unwrap(),
            "http://localhost:9200"
        );
        // Plaintext to a non-loopback host is refused (any model).
        assert!(validate_base_url("http://192.168.1.10:9200", "b").is_err());
        assert!(validate_base_url("http://192.168.1.10:9200", "a").is_err());
        // Non-loopback URL refused for Model B even over https.
        assert!(validate_base_url("https://es.example.com:9200", "b").is_err());
        // https to a non-loopback host is allowed for Model A only.
        assert_eq!(
            validate_base_url("https://es.example.com:9200", "a").unwrap(),
            "https://es.example.com:9200"
        );
        // Userinfo, path, query, fragment, and non-http(s) refused.
        assert!(validate_base_url("http://user:pass@127.0.0.1:9200", "b").is_err());
        assert!(validate_base_url("http://127.0.0.1:9200/es", "b").is_err());
        assert!(validate_base_url("http://127.0.0.1:9200?x=1", "b").is_err());
        assert!(validate_base_url("http://127.0.0.1:9200#frag", "b").is_err());
        assert!(validate_base_url("ftp://127.0.0.1:9200", "b").is_err());
        assert!(validate_base_url("127.0.0.1:9200", "b").is_err());
        assert!(validate_base_url("", "b").is_err());
    }

    #[test]
    fn degraded_notice_is_verbatim_d10() {
        assert_eq!(
            ES_DEGRADED_NOTICE,
            "search degraded — Elasticsearch unavailable"
        );
    }
}
