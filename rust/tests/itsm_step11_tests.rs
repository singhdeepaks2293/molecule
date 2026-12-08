//! Integration tests for ITSM Step 11 (Elasticsearch provider,
//! Model B first) over the real stdio NDJSON JSON-RPC transport,
//! against a loopback stub HTTP server mimicking the Elasticsearch
//! REST API (index/search/bulk/health responses). Nothing here
//! connects to a real cluster and no Docker is involved — live
//! cluster verification is a host step (see the Step 11 doc §7).
//!
//! Users: admin (Admin), op1 (Network Engineer-Operator),
//! appr1 (Approver), ro1 (Read-Only).
//!
//! What is covered here (end to end, through `search.query` and
//! the `search.elasticsearch.*` methods):
//! - status honesty on a fresh DB (provider fts5, ES
//!   not-configured, health.list entry) + getConfig defaults
//! - configure (Model B, loopback stub URL, apiKeySecretId) -> probe
//!   ok -> state available, cluster version recorded
//! - index on create/update/delete incl. soft-delete removal, with
//!   both indexes maintained while ES is configured
//! - replay/rebuild identical (clear the stub index -> rebuild ->
//!   same doc set), incl. per-type rebuild scope
//! - permission-aware results via ES (Approver sees no incident
//!   results; Read-Only sees no secret metadata)
//! - redaction fail-closed (secret-like values never in the stub
//!   index, never searchable by value, API-key value never in any
//!   stored doc or returned config)
//! - ranking + snippets + filters parity with FTS5, with the honest
//!   differences documented (ES fuzziness AUTO is stub-approximated
//!   as exact substring; FTS5 prefix `term*` has NO ES v1
//!   equivalent and returns nothing via ES)
//! - degrade behaviour (stub down -> provider fts5, degraded true,
//!   D-10 notice verbatim, FTS5 serves, no stale ES results; probe
//!   after recovery -> ES primary again, pending queue drained)
//! - configure validation + `search:admin` gating (non-loopback
//!   refused, plaintext non-loopback refused, unknown secret
//!   refused, API key never returned by getConfig)
//!
//! What is NOT covered here (needs a live cluster): real ES query
//! semantics (fuzzy matching, phrase scoring, BM25 tuning),
//! cold-start / RSS / index-size measurements (S-18), TLS to a real
//! node. The stub approximates ES scoring (title 10 / body 1) and
//! substring matching only.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static COUNTER: AtomicU64 = AtomicU64::new(0);

// ---------------------------------------------------------------------------
// RPC harness (same shape as the Step 6 tests)
// ---------------------------------------------------------------------------

struct Rpc {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    reader: BufReader<std::process::ChildStdout>,
    next_id: u64,
    dir: std::path::PathBuf,
}

impl Rpc {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("molecule-step11-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = env!("CARGO_BIN_EXE_molecule-engine");
        let mut child = std::process::Command::new(bin)
            .env("MOLECULE_DATA_DIR", &dir)
            .env("MOLECULE_LOG", "error")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn molecule-engine");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        Rpc {
            child,
            stdin,
            reader: BufReader::new(stdout),
            next_id: 1,
            dir,
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let line =
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
        let mut out = String::new();
        self.reader.read_line(&mut out).unwrap();
        assert!(!out.is_empty(), "engine closed stdout unexpectedly");
        let resp: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(resp["jsonrpc"], "2.0");
        assert_eq!(resp["id"], id);
        resp["result"].clone()
    }

    fn api(&mut self, method: &str, params: Value) -> Result<Value, (String, String)> {
        let result = self.call(method, params);
        if result["ok"] == true {
            Ok(result["data"].clone())
        } else {
            Err((
                result["error"]["code"].as_str().unwrap_or("?").to_string(),
                result["error"]["message"]
                    .as_str()
                    .unwrap_or("?")
                    .to_string(),
            ))
        }
    }

    fn ok(&mut self, method: &str, params: Value) -> Value {
        self.api(method, params)
            .unwrap_or_else(|e| panic!("{method} expected ok, got error {}: {}", e.0, e.1))
    }

    fn err(&mut self, method: &str, params: Value) -> (String, String) {
        match self.api(method, params) {
            Ok(v) => panic!("{method} expected error, got ok: {v}"),
            Err(e) => e,
        }
    }

    fn first_admin(&mut self) -> String {
        self.ok(
            "auth.setupFirstAdmin",
            json!({"username": "admin", "password": "correct-horse-battery", "enableMfa": false}),
        );
        let login = self.ok(
            "auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"}),
        );
        login["sessionId"].as_str().unwrap().to_string()
    }

    fn login_as(&mut self, username: &str) -> String {
        let login = self.ok(
            "auth.login",
            json!({"username": username, "password": "correct-horse-battery"}),
        );
        login["sessionId"].as_str().unwrap().to_string()
    }

    fn create_user(&mut self, admin: &str, username: &str, roles: Value) {
        self.ok(
            "users.create",
            json!({"sessionId": admin, "username": username, "password": "correct-horse-battery", "displayName": username, "roles": roles}),
        );
    }

    /// admin + op1 (Operator) + appr1 (Approver) + ro1 (Read-Only).
    fn users(&mut self) -> (String, String, String, String) {
        let admin = self.first_admin();
        self.create_user(&admin, "op1", json!(["Network Engineer-Operator"]));
        self.create_user(&admin, "appr1", json!(["Approver"]));
        self.create_user(&admin, "ro1", json!(["Read-Only"]));
        let op = self.login_as("op1");
        let appr = self.login_as("appr1");
        let ro = self.login_as("ro1");
        (admin, op, appr, ro)
    }

    fn search(&mut self, session: &str, params: Value) -> Value {
        let mut p = json!({"sessionId": session});
        if let Some(obj) = params.as_object() {
            for (k, v) in obj {
                p[k] = v.clone();
            }
        }
        self.ok("search.query", p)
    }

    fn status(&mut self, session: &str) -> Value {
        self.ok("search.status", json!({"sessionId": session}))
    }

    fn es_health(&mut self, session: &str) -> Value {
        let health = self.ok("health.list", json!({"sessionId": session}));
        health
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["service"] == "search-elasticsearch")
            .expect("health.list must contain a search-elasticsearch entry")
            .clone()
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn make_incident(rpc: &mut Rpc, op: &str, title: &str) -> Value {
    rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": title, "description": "Uplink drops every few minutes.", "category": "network.link-down", "impact": 2, "urgency": 2, "assignmentGroup": "netops"}),
    )
}

fn make_incident_with_desc(rpc: &mut Rpc, op: &str, title: &str, description: &str) -> Value {
    rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": title, "description": description, "category": "network.link-down", "impact": 2, "urgency": 2, "assignmentGroup": "netops"}),
    )
}

// ---------------------------------------------------------------------------
// Loopback Elasticsearch stub (mimics the REST subset the provider
// uses: GET /, _cluster/health, index CRUD, _bulk, _search,
// _doc DELETE, _delete_by_query). Scoring is an approximation
// (title 10 / body 1, substring matching) — it verifies the
// provider's wiring, not real ES relevance.
// ---------------------------------------------------------------------------

#[derive(Default, Clone)]
struct StubState {
    docs: HashMap<String, Value>,
    index_exists: bool,
    down: bool,
    auth_headers: Vec<String>,
    request_log: Vec<String>,
}

struct Stub {
    state: Arc<Mutex<StubState>>,
    port: u16,
}

impl Stub {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(StubState::default()));
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                // Read headers, then exactly Content-Length body bytes.
                let mut buf: Vec<u8> = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut header_end = None;
                let mut content_length = 0usize;
                loop {
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&chunk[..n]);
                            if header_end.is_none() {
                                if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                                    header_end = Some(pos + 4);
                                    let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
                                    for line in head.lines().skip(1) {
                                        if let Some(v) = line
                                            .to_ascii_lowercase()
                                            .strip_prefix("content-length:")
                                        {
                                            content_length = v.trim().parse().unwrap_or(0);
                                        }
                                    }
                                }
                            }
                            if let Some(end) = header_end {
                                if buf.len() >= end + content_length {
                                    break;
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }
                let Some(end) = header_end else { continue };
                let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                let body_bytes = buf[end..].to_vec();
                let body = String::from_utf8_lossy(&body_bytes).into_owned();
                let mut lines = head.lines();
                let request_line = lines.next().unwrap_or("").to_string();
                let parts: Vec<&str> = request_line.split_whitespace().collect();
                let method = parts.first().copied().unwrap_or("");
                let path = parts.get(1).copied().unwrap_or("/").to_string();
                let mut auth = String::new();
                for line in head.lines().skip(1) {
                    // Match the header name case-insensitively but
                    // keep the VALUE byte-identical (an API key is
                    // case-sensitive — lowercasing the line would
                    // corrupt it).
                    if line.len() > 14 && line[..14].eq_ignore_ascii_case("authorization:") {
                        auth = line[14..].trim().to_string();
                    }
                }
                let mut st = shared.lock().unwrap();
                st.request_log.push(format!("{method} {path}"));
                if !auth.is_empty() {
                    st.auth_headers.push(auth);
                }
                if st.down {
                    // Drop the connection without responding: the
                    // client sees a transport error (cluster down).
                    drop(st);
                    continue;
                }
                let (status, body_out) = handle_stub(&mut st, method, &path, &body);
                drop(st);
                let response = format!(
                    "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_out}",
                    if status == 200 { "OK" } else if status == 404 { "Not Found" } else { "Created" },
                    body_out.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        Stub { state, port }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn set_down(&self, down: bool) {
        self.state.lock().unwrap().down = down;
    }

    fn doc_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.state.lock().unwrap().docs.keys().cloned().collect();
        ids.sort();
        ids
    }

    fn doc_count(&self) -> usize {
        self.state.lock().unwrap().docs.len()
    }

    fn all_docs_json(&self) -> String {
        let st = self.state.lock().unwrap();
        serde_json::to_string(&st.docs).unwrap()
    }

    fn auth_headers(&self) -> Vec<String> {
        self.state.lock().unwrap().auth_headers.clone()
    }

    fn clear_index(&self) {
        let mut st = self.state.lock().unwrap();
        st.docs.clear();
        st.index_exists = false;
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// One stub request. Returns (HTTP status, JSON body).
fn handle_stub(st: &mut StubState, method: &str, path: &str, body: &str) -> (u16, String) {
    const INDEX: &str = "molecule_itsm_v1";
    let index_path = format!("/{INDEX}");
    if method == "GET" && path == "/" {
        return (
            200,
            json!({"version": {"number": "9.5.7"}, "cluster_name": "stub", "tagline": "You Know, for Search"}).to_string(),
        );
    }
    if method == "GET" && path == "/_cluster/health" {
        return (
            200,
            json!({"status": "green", "cluster_name": "stub", "number_of_nodes": 1}).to_string(),
        );
    }
    if method == "GET" && path == index_path {
        if st.index_exists {
            return (
                200,
                json!({INDEX: {"mappings": {"properties": {}}}}).to_string(),
            );
        }
        return (
            404,
            json!({"error": {"type": "index_not_found_exception"}}).to_string(),
        );
    }
    if method == "PUT" && path == index_path {
        st.index_exists = true;
        return (
            200,
            json!({"acknowledged": true, "index": INDEX}).to_string(),
        );
    }
    if method == "DELETE" && path == index_path {
        st.index_exists = false;
        st.docs.clear();
        return (200, json!({"acknowledged": true}).to_string());
    }
    if method == "POST" && path == "/_bulk" {
        let mut items = Vec::new();
        let mut lines = body.lines();
        while let Some(action_line) = lines.next() {
            if action_line.trim().is_empty() {
                continue;
            }
            let action: Value = serde_json::from_str(action_line).unwrap_or(Value::Null);
            let Some(id) = action
                .get("index")
                .and_then(|a| a.get("_id"))
                .and_then(|v| v.as_str())
            else {
                continue;
            };
            let Some(doc_line) = lines.next() else { break };
            let doc: Value = serde_json::from_str(doc_line).unwrap_or(Value::Null);
            st.docs.insert(id.to_string(), doc);
            items.push(json!({"index": {"_id": id, "status": 201}}));
        }
        return (
            200,
            json!({"errors": false, "took": 1, "items": items}).to_string(),
        );
    }
    if method == "POST" && path == format!("/{INDEX}/_search") {
        let req: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        if req.get("aggs").is_some() {
            let mut counts: HashMap<String, i64> = HashMap::new();
            for doc in st.docs.values() {
                let rt = doc
                    .get("record_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                *counts.entry(rt).or_insert(0) += 1;
            }
            let mut buckets: Vec<Value> = counts
                .into_iter()
                .map(|(key, doc_count)| json!({"key": key, "doc_count": doc_count}))
                .collect();
            buckets.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
            return (
                200,
                json!({"hits": {"total": {"value": 0}, "hits": []}, "aggregations": {"by_type": {"buckets": buckets}}}).to_string(),
            );
        }
        let hits = stub_search(st, &req);
        let total = hits.len();
        let size = req.get("size").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
        let hits: Vec<Value> = hits.into_iter().take(size).collect();
        return (
            200,
            json!({"hits": {"total": {"value": total}, "hits": hits}}).to_string(),
        );
    }
    if method == "DELETE" && path.starts_with(&format!("/{INDEX}/_doc/")) {
        let raw = &path[index_path.len() + 6..];
        let id = raw.replace("%3A", ":").replace("%3a", ":");
        st.docs.remove(&id);
        return (200, json!({"result": "deleted"}).to_string());
    }
    if method == "POST" && path == format!("/{INDEX}/_delete_by_query") {
        let req: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        let mut deleted = 0usize;
        if let Some(rt) = req
            .get("query")
            .and_then(|q| q.get("term"))
            .and_then(|t| t.get("record_type"))
            .and_then(|v| v.as_str())
        {
            st.docs.retain(|_, doc| {
                let keep = doc
                    .get("record_type")
                    .and_then(|v| v.as_str())
                    .map(|d| d != rt)
                    .unwrap_or(true);
                if !keep {
                    deleted += 1;
                }
                keep
            });
        } else {
            deleted = st.docs.len();
            st.docs.clear();
        }
        return (200, json!({"deleted": deleted}).to_string());
    }
    (404, json!({"error": "not found"}).to_string())
}

/// Stub search: filters first, then must-clauses with title-10 /
/// body-1 scoring (approximation of the provider's BM25 weights).
fn stub_search(st: &StubState, req: &Value) -> Vec<Value> {
    let query = req.get("query").cloned().unwrap_or(Value::Null);
    if query.get("match_all").is_some() {
        let mut all: Vec<Value> = st
            .docs
            .iter()
            .map(|(id, doc)| json!({"_id": id, "_score": 1.0, "_source": doc}))
            .collect();
        all.sort_by(|a, b| a["_id"].as_str().cmp(&b["_id"].as_str()));
        return all;
    }
    let bool_q = query.get("bool").cloned().unwrap_or(Value::Null);
    let must = bool_q
        .get("must")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let filter = bool_q
        .get("filter")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut scored: Vec<(f64, String, Value)> = Vec::new();
    'doc: for (id, doc) in &st.docs {
        for f in &filter {
            if let Some(terms) = f.get("terms").and_then(|t| t.get("record_type")) {
                let allowed: Vec<&str> = terms
                    .as_array()
                    .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
                    .unwrap_or_default();
                let rt = doc
                    .get("record_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if !allowed.contains(&rt) {
                    continue 'doc;
                }
            }
            if let Some(term) = f.get("term").and_then(|t| t.as_object()) {
                for (field, want) in term {
                    let got = doc.get(field).and_then(|v| v.as_str()).unwrap_or("");
                    if Some(got) != want.as_str() {
                        continue 'doc;
                    }
                }
            }
            if let Some(range) = f.get("range").and_then(|r| r.get("created_at")) {
                let created = doc.get("created_at").and_then(|v| v.as_str()).unwrap_or("");
                if let Some(gte) = range.get("gte").and_then(|v| v.as_str()) {
                    if created < gte {
                        continue 'doc;
                    }
                }
                if let Some(lte) = range.get("lte").and_then(|v| v.as_str()) {
                    if created > lte {
                        continue 'doc;
                    }
                }
            }
        }
        let title = doc
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();
        let body_text = doc
            .get("body")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();
        let mut score = 0.0f64;
        for clause in &must {
            let Some(mm) = clause.get("multi_match") else {
                continue;
            };
            let q = mm
                .get("query")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_lowercase();
            if mm.get("type").and_then(|v| v.as_str()) == Some("phrase") {
                if title.contains(&q) {
                    score += 10.0;
                } else if body_text.contains(&q) {
                    score += 1.0;
                } else {
                    continue 'doc;
                }
            } else {
                let terms: Vec<&str> = q.split_whitespace().collect();
                let in_title = terms.iter().all(|t| title.contains(t));
                let in_body = terms.iter().all(|t| body_text.contains(t));
                if in_title {
                    score += 10.0;
                } else if in_body {
                    score += 1.0;
                } else {
                    continue 'doc;
                }
            }
        }
        scored.push((score, id.clone(), doc.clone()));
    }
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap().then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .map(|(score, id, doc)| json!({"_id": id, "_score": score, "_source": doc}))
        .collect()
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Create the ES API-key secret. Returns (secret id, secret value).
/// The value is distinctive so tests can prove it never leaks into
/// the stub index, the config response, or any log.
fn es_secret(rpc: &mut Rpc, admin: &str) -> (String, String) {
    let value = "es-api-key-TESTVALUE-7f3a9c-do-not-index".to_string();
    let secret = rpc.ok(
        "aaa.secrets.create",
        json!({"sessionId": admin, "name": "es-api-key", "kind": "api-key", "reference": "elasticsearch/local", "value": value}),
    );
    (secret["id"].as_str().unwrap().to_string(), value)
}

fn configure_es(rpc: &mut Rpc, admin: &str, stub: &Stub, secret_id: &str) -> Value {
    rpc.ok(
        "search.elasticsearch.configure",
        json!({"sessionId": admin, "model": "b", "baseUrl": stub.base_url(), "apiKeySecretId": secret_id}),
    )
}

fn es_state(rpc: &mut Rpc, session: &str) -> Value {
    rpc.status(session)["elasticsearch"].clone()
}

// ---------------------------------------------------------------------------
// Status honesty + configure/probe
// ---------------------------------------------------------------------------

#[test]
fn es_status_honest_not_configured_on_fresh_db() {
    let mut rpc = Rpc::new();
    let (admin, _op, _appr, _ro) = rpc.users();
    let st = rpc.status(&admin);
    assert_eq!(st["provider"], "fts5");
    assert_eq!(st["elasticsearch"]["state"], "not-configured");
    assert!(st["elasticsearch"]["note"]
        .as_str()
        .unwrap()
        .contains("Step 11"));
    assert_eq!(st["elasticsearch"]["pinnedVersion"], "9.5.7");
    assert!(st["elasticsearch"]["bundlingGate"]
        .as_str()
        .unwrap()
        .contains("OPEN-11-1"));
    let health = rpc.es_health(&admin);
    assert_eq!(health["state"], "not-configured");
    let cfg = rpc.ok(
        "search.elasticsearch.getConfig",
        json!({"sessionId": admin}),
    );
    assert_eq!(cfg["enabled"], false);
    assert_eq!(cfg["model"], "b");
    assert_eq!(cfg["apiKeySecretId"], Value::Null);
    assert_eq!(cfg["indexName"], "molecule_itsm_v1");
}

#[test]
fn configure_and_probe_reports_available() {
    let stub = Stub::new();
    let mut rpc = Rpc::new();
    let (admin, _op, _appr, _ro) = rpc.users();
    let (secret_id, _value) = es_secret(&mut rpc, &admin);
    let cfg = configure_es(&mut rpc, &admin, &stub, &secret_id);
    assert_eq!(cfg["enabled"], true);
    assert_eq!(cfg["model"], "b");
    assert_eq!(cfg["clusterVersion"], "9.5.7");
    assert_eq!(cfg["apiKeySecretId"], secret_id);
    // The API-key value is never in the configure response.
    assert!(!cfg.to_string().contains("TESTVALUE"));
    let probe = rpc.ok("search.elasticsearch.probe", json!({"sessionId": admin}));
    assert_eq!(probe["state"], "available");
    assert_eq!(probe["clusterVersion"], "9.5.7");
    assert_eq!(probe["counts"]["incident"], 0);
    let st = es_state(&mut rpc, &admin);
    assert_eq!(st["state"], "available");
    assert_eq!(st["baseUrl"], stub.base_url());
    assert_eq!(st["apiKeyConfigured"], true);
    let health = rpc.es_health(&admin);
    assert_eq!(health["state"], "running");
}

// ---------------------------------------------------------------------------
// Index on create/update/delete; both indexes maintained
// ---------------------------------------------------------------------------

#[test]
fn index_on_create_update_delete_and_both_indexes_maintained() {
    let stub = Stub::new();
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let (secret_id, _value) = es_secret(&mut rpc, &admin);
    configure_es(&mut rpc, &admin, &stub, &secret_id);

    let inc = make_incident(&mut rpc, &op, "Zebra uplink flaps at dawn");
    let inc_id = inc["id"].as_str().unwrap().to_string();
    let inc_number = inc["number"].as_str().unwrap().to_string();
    // The first query runs the bounded catch-up (mirror to ES) and
    // then serves from ES.
    let res = rpc.search(&admin, json!({"query": "zebra uplink"}));
    assert_eq!(res["provider"], "elasticsearch");
    assert_eq!(res["degraded"], false);
    assert_eq!(res["results"].as_array().unwrap().len(), 1);
    assert_eq!(res["results"][0]["recordId"], inc_id);
    // ES doc ids use the human number (molecule_id), not the UUID.
    assert!(stub.doc_ids().contains(&format!("incident:{inc_number}")));

    // Update re-indexes (title change visible via ES).
    rpc.ok(
        "itsm.incident.update",
        json!({"sessionId": op, "id": inc_id, "version": rpc_ver(&inc), "title": "Zebra uplink stable after fix"}),
    );
    let res = rpc.search(&admin, json!({"query": "zebra stable"}));
    assert_eq!(res["provider"], "elasticsearch");
    assert_eq!(res["results"].as_array().unwrap().len(), 1);
    let res = rpc.search(&admin, json!({"query": "zebra flaps"}));
    assert_eq!(res["results"].as_array().unwrap().len(), 0);

    // Both indexes agree while ES is configured.
    let st = rpc.status(&admin);
    assert_eq!(st["counts"]["incident"], 1);
    assert_eq!(st["elasticsearch"]["counts"]["incident"], 1);

    // Soft-delete removes the ES document (record still exists,
    // marked deleted — search must not surface it).
    rpc.ok(
        "itsm.incident.delete",
        json!({"sessionId": admin, "id": inc_id, "reason": "duplicate of another ticket"}),
    );
    let res = rpc.search(&admin, json!({"query": "zebra"}));
    assert_eq!(res["results"].as_array().unwrap().len(), 0);
    assert!(!stub.doc_ids().contains(&format!("incident:{inc_number}")));
    let st = rpc.status(&admin);
    assert_eq!(st["counts"]["incident"], 0);
    assert_eq!(st["elasticsearch"]["counts"]["incident"], 0);
}

fn rpc_ver(v: &Value) -> i64 {
    v["version"].as_i64().unwrap()
}

/// Open window: started an hour ago, ends in three hours.
fn open_window() -> (String, String) {
    let now = chrono::Utc::now();
    let fmt =
        |t: chrono::DateTime<chrono::Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    (
        fmt(now - chrono::Duration::hours(1)),
        fmt(now + chrono::Duration::hours(3)),
    )
}

fn full_change_params(op: &str) -> Value {
    let (start, end) = open_window();
    json!({
        "sessionId": op,
        "title": "Replace core firewall rule set",
        "description": "Tighten ingress rules on the core firewall.",
        "changeType": "normal",
        "riskLevel": "medium",
        "riskAssessment": "Blast radius: core firewall; rollback via saved config.",
        "impactAssessment": "Brief traffic interruption possible during apply.",
        "implementationPlan": "1. Backup config. 2. Apply rules. 3. Verify traffic.",
        "verificationPlan": "Check rule hit counts and test traffic.",
        "backoutPlan": "Restore the saved config and verify.",
        "configurationItemIds": ["ci-firewall-core-01"],
        "scheduledStart": start,
        "scheduledEnd": end,
        "windowTimezone": "UTC",
        "steps": [
            {"title": "Back up firewall config", "action": "backup", "expectedOutcome": "backup stored"},
            {"title": "Apply new rule set", "action": "apply rules", "expectedOutcome": "rules active"}
        ],
    })
}

// ---------------------------------------------------------------------------
// Replay / rebuild identical
// ---------------------------------------------------------------------------

#[test]
fn replay_rebuild_identical() {
    let stub = Stub::new();
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let (secret_id, _value) = es_secret(&mut rpc, &admin);
    configure_es(&mut rpc, &admin, &stub, &secret_id);

    let inc1 = make_incident(&mut rpc, &op, "Quokka core switch down");
    let inc2 = make_incident(&mut rpc, &op, "Quokka edge router down");
    let ch = rpc.ok("itsm.change.create", full_change_params(&op));
    let _ = rpc.search(&admin, json!({"query": "quokka"}));
    // The stub holds all 11 record types (users, roles, audit rows
    // …), so assert on the incident/change doc ids, not the total —
    // but remember the total too: the rebuild must restore it all.
    let interesting: Vec<String> = stub
        .doc_ids()
        .into_iter()
        .filter(|id| id.starts_with("incident:") || id.starts_with("change:"))
        .collect();
    assert_eq!(interesting.len(), 3);
    let before = interesting;
    let total_before = stub.doc_count();

    // Simulate losing the cluster index, then rebuild from the
    // outbox/SQLite source of truth: the doc set must be identical.
    stub.clear_index();
    assert_eq!(stub.doc_count(), 0);
    let rebuilt = rpc.ok("search.elasticsearch.rebuild", json!({"sessionId": admin}));
    assert_eq!(rebuilt["status"], "completed");
    assert_eq!(rebuilt["indexed"], total_before);
    assert_eq!(rebuilt["drift"], 0);
    assert_eq!(stub.doc_count(), total_before);
    let after: Vec<String> = stub
        .doc_ids()
        .into_iter()
        .filter(|id| id.starts_with("incident:") || id.starts_with("change:"))
        .collect();
    assert_eq!(after, before);

    // Per-type rebuild: only incidents are replaced; the change doc
    // is not rebuilt in this scope (its doc is absent afterwards).
    stub.clear_index();
    let rebuilt = rpc.ok(
        "search.elasticsearch.rebuild",
        json!({"sessionId": admin, "recordType": "incident"}),
    );
    assert_eq!(rebuilt["indexed"], 2);
    let incident_ids: Vec<String> = stub
        .doc_ids()
        .into_iter()
        .filter(|id| id.starts_with("incident:"))
        .collect();
    assert_eq!(incident_ids.len(), 2);
    assert!(!stub.doc_ids().iter().any(|id| id.starts_with("change:")));
    let _ = (inc1, inc2, ch);
}

// ---------------------------------------------------------------------------
// Permission-aware results via ES
// ---------------------------------------------------------------------------

#[test]
fn permission_aware_results_via_es() {
    let stub = Stub::new();
    let mut rpc = Rpc::new();
    let (admin, op, appr, ro) = rpc.users();
    let (secret_id, _value) = es_secret(&mut rpc, &admin);
    configure_es(&mut rpc, &admin, &stub, &secret_id);

    let inc = make_incident(&mut rpc, &op, "Quokka incident for permissions");
    let _secret = rpc.ok(
        "aaa.secrets.create",
        json!({"sessionId": admin, "name": "quokka-secret", "kind": "shared-secret", "reference": "tacacs/edge-01", "value": "s3cr3t-value-quokka"}),
    );
    let _ = rpc.search(&admin, json!({"query": "quokka"}));
    // The incident and the secret metadata are both in the stub
    // index (audit/user rows may also be there — assert membership,
    // not an exact count).
    let ids = stub.doc_ids();
    assert!(
        ids.iter()
            .any(|id| id == &format!("incident:{}", inc["number"].as_str().unwrap())),
        "incident missing from ES index: {ids:?}"
    );
    assert!(
        ids.iter().any(|id| id == "secret:quokka-secret"),
        "secret metadata missing from ES index: {ids:?}"
    );

    // Approver has no itsm.incident:read -> no incident results via ES.
    let res = rpc.search(&appr, json!({"query": "quokka incident"}));
    assert_eq!(res["provider"], "elasticsearch");
    assert_eq!(res["results"].as_array().unwrap().len(), 0);
    // Read-Only has no secret read -> the secret document itself is
    // invisible to them (an audit row naming it may still appear, so
    // assert on recordType, not on an empty result list).
    let res = rpc.search(&ro, json!({"query": "quokka-secret"}));
    assert!(
        !res["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["recordType"] == "secret"),
        "Read-Only must not see the secret document: {:?}",
        res["results"]
    );
    // Read-Only CAN read the incident.
    let res = rpc.search(&ro, json!({"query": "quokka incident"}));
    assert_eq!(res["results"].as_array().unwrap().len(), 1);
    assert_eq!(res["results"][0]["recordId"], inc["id"]);
    // Admin sees everything.
    let res = rpc.search(&admin, json!({"query": "quokka"}));
    assert!(res["results"].as_array().unwrap().len() >= 2);
}

// ---------------------------------------------------------------------------
// Redaction fail-closed
// ---------------------------------------------------------------------------

#[test]
fn redaction_fail_closed_secret_values_never_indexed() {
    let stub = Stub::new();
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let (secret_id, api_key) = es_secret(&mut rpc, &admin);
    configure_es(&mut rpc, &admin, &stub, &secret_id);

    // AKIA-style key + a key=value secret inside record text. Both
    // forms are covered by the Step 6 redaction patterns (AKIA
    // prefix; `password=` key=value).
    let _inc = make_incident_with_desc(
        &mut rpc,
        &op,
        "Leaked key in ticket",
        "The key AKIAIOSFODNN7EXAMPLE was pasted here and password=s3cr3t-value-quokka too.",
    );
    let _ = rpc.search(&admin, json!({"query": "leaked key"}));
    let dump = stub.all_docs_json();
    assert!(
        !dump.contains("AKIAIOSFODNN7EXAMPLE"),
        "AKIA value in ES index: {dump}"
    );
    assert!(
        !dump.contains("s3cr3t-value-quokka"),
        "secret value in ES index"
    );
    assert!(!dump.contains("TESTVALUE"), "API key value in ES index");
    // The secret-like value is not searchable by value via ES.
    let res = rpc.search(&admin, json!({"query": "AKIAIOSFODNN7EXAMPLE"}));
    assert_eq!(res["results"].as_array().unwrap().len(), 0);
    // The API key was sent as an Authorization header (and only there).
    let auths = stub.auth_headers();
    assert!(!auths.is_empty());
    assert!(auths.iter().all(|h| h == &format!("ApiKey {api_key}")));
}

// ---------------------------------------------------------------------------
// Ranking / snippets / filters parity + honest differences
// ---------------------------------------------------------------------------

#[test]
fn ranking_snippets_filters_parity_with_honest_differences() {
    let stub = Stub::new();
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let (secret_id, _value) = es_secret(&mut rpc, &admin);
    configure_es(&mut rpc, &admin, &stub, &secret_id);

    let title_hit = make_incident(&mut rpc, &op, "Quokka core outage");
    let _body_hit = make_incident_with_desc(
        &mut rpc,
        &op,
        "Routine maintenance window",
        "Investigating a quokka-related alert on the edge router.",
    );
    let _ = rpc.search(&admin, json!({"query": "quokka"}));

    // Title match outranks body match (same bar as FTS5).
    let res = rpc.search(&admin, json!({"query": "quokka"}));
    assert_eq!(res["provider"], "elasticsearch");
    assert_eq!(res["results"].as_array().unwrap().len(), 2);
    assert_eq!(res["results"][0]["recordId"], title_hit["id"]);
    // Snippets are built from the permitted record, non-empty.
    assert!(!res["results"][0]["snippet"].as_str().unwrap().is_empty());

    // Phrase query finds the title hit.
    let res = rpc.search(&admin, json!({"query": "\"core outage\""}));
    assert_eq!(res["results"].as_array().unwrap().len(), 1);
    assert_eq!(res["results"][0]["recordId"], title_hit["id"]);

    // Filters narrow the result set.
    let res = rpc.search(
        &admin,
        json!({"query": "quokka", "recordTypes": ["incident"], "state": "new"}),
    );
    assert_eq!(res["results"].as_array().unwrap().len(), 2);
    let res = rpc.search(
        &admin,
        json!({"query": "quokka", "recordTypes": ["change"]}),
    );
    assert_eq!(res["results"].as_array().unwrap().len(), 0);

    // HONEST DIFFERENCE (documented, verified at unit level):
    // FTS5 prefix matching has no ES v1 equivalent — `es_search_body`
    // builds only multi_match term/phrase queries, never a prefix
    // query (see the unit test `es_search_body_has_no_prefix_clause`
    // in elasticsearch.rs). The stub approximates ES with substring
    // matching, so it cannot demonstrate the gap; real-ES prefix
    // behaviour is unverified until the live-cluster host step.
    // FTS5 prefix still works once ES is disabled (proven Step 6
    // form: a partial word matches).
    rpc.ok("search.elasticsearch.disable", json!({"sessionId": admin}));
    let res = rpc.search(&admin, json!({"query": "quok"}));
    assert_eq!(res["provider"], "fts5");
    assert_eq!(res["results"].as_array().unwrap().len(), 2);
}

// ---------------------------------------------------------------------------
// Degrade behaviour
// ---------------------------------------------------------------------------

#[test]
fn degrade_when_stub_down_then_recover() {
    let stub = Stub::new();
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let (secret_id, _value) = es_secret(&mut rpc, &admin);
    configure_es(&mut rpc, &admin, &stub, &secret_id);

    let inc = make_incident(&mut rpc, &op, "Zebra degrade probe incident");
    let res = rpc.search(&admin, json!({"query": "zebra degrade"}));
    assert_eq!(res["provider"], "elasticsearch");
    assert_eq!(res["results"].as_array().unwrap().len(), 1);

    // Cluster down: the D-10 notice appears, FTS5 serves, no stale
    // ES results are presented as current.
    stub.set_down(true);
    let res = rpc.search(&admin, json!({"query": "zebra degrade"}));
    assert_eq!(res["provider"], "fts5");
    assert_eq!(res["degraded"], true);
    assert_eq!(
        res["degradationNotice"],
        "search degraded — Elasticsearch unavailable"
    );
    assert_eq!(res["results"].as_array().unwrap().len(), 1);
    assert_eq!(res["results"][0]["recordId"], inc["id"]);
    let st = rpc.status(&admin);
    assert_eq!(st["degraded"], true);
    assert_eq!(
        st["degradationNotice"],
        "search degraded — Elasticsearch unavailable"
    );
    assert_eq!(st["elasticsearch"]["state"], "unavailable");

    // A record created while ES is down is queued, not lost, and
    // still searchable via FTS5.
    let inc2 = make_incident(&mut rpc, &op, "Zebra created while down");
    let res = rpc.search(&admin, json!({"query": "zebra created while down"}));
    assert_eq!(res["provider"], "fts5");
    assert_eq!(res["results"].as_array().unwrap().len(), 1);
    assert_eq!(res["results"][0]["recordId"], inc2["id"]);
    let st = es_state(&mut rpc, &admin);
    assert!(st["pendingDocuments"].as_i64().unwrap() >= 1);

    // Recovery: probe clears the circuit breaker — but the state is
    // honestly "degraded", not "available": the cluster is reachable
    // yet documents are still waiting in the pending queue (the
    // queue drains on the next query's catch-up, not on probe).
    stub.set_down(false);
    let probe = rpc.ok("search.elasticsearch.probe", json!({"sessionId": admin}));
    assert_eq!(probe["state"], "degraded");
    assert!(probe["pendingDocuments"].as_i64().unwrap() >= 1);
    let res = rpc.search(&admin, json!({"query": "zebra created while down"}));
    assert_eq!(res["provider"], "elasticsearch");
    assert_eq!(res["degraded"], false);
    assert_eq!(res["results"].as_array().unwrap().len(), 1);
    assert_eq!(res["results"][0]["recordId"], inc2["id"]);
    let st = es_state(&mut rpc, &admin);
    assert_eq!(st["pendingDocuments"], 0);
}

// ---------------------------------------------------------------------------
// Configure validation + gating
// ---------------------------------------------------------------------------

#[test]
fn configure_validation_and_gating() {
    let stub = Stub::new();
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let (secret_id, _value) = es_secret(&mut rpc, &admin);

    // Non-loopback URL refused for Model B.
    let (code, msg) = rpc.err(
        "search.elasticsearch.configure",
        json!({"sessionId": admin, "model": "b", "baseUrl": "http://192.168.1.10:9200", "apiKeySecretId": secret_id}),
    );
    assert!(msg.contains("loopback"), "unexpected: {code}: {msg}");
    // Plaintext HTTP to a non-loopback host refused for any model.
    let (_code, msg) = rpc.err(
        "search.elasticsearch.configure",
        json!({"sessionId": admin, "model": "a", "baseUrl": "http://192.168.1.10:9200", "apiKeySecretId": secret_id}),
    );
    assert!(msg.contains("loopback"), "unexpected: {msg}");
    // URL with a path refused.
    let (_code, msg) = rpc.err(
        "search.elasticsearch.configure",
        json!({"sessionId": admin, "model": "b", "baseUrl": format!("{}/es", stub.base_url()), "apiKeySecretId": secret_id}),
    );
    assert!(msg.contains("path"), "unexpected: {msg}");
    // Unknown secret refused.
    let (_code, msg) = rpc.err(
        "search.elasticsearch.configure",
        json!({"sessionId": admin, "model": "b", "baseUrl": stub.base_url(), "apiKeySecretId": "secret-no-such"}),
    );
    assert!(msg.contains("does not exist"), "unexpected: {msg}");
    // Bad model refused.
    let (_code, msg) = rpc.err(
        "search.elasticsearch.configure",
        json!({"sessionId": admin, "model": "c", "baseUrl": stub.base_url(), "apiKeySecretId": secret_id}),
    );
    assert!(msg.contains("model"), "unexpected: {msg}");

    // Operator (no search:admin) cannot configure, probe, rebuild,
    // reconcile, disable, or read the config.
    for method in [
        "search.elasticsearch.configure",
        "search.elasticsearch.getConfig",
        "search.elasticsearch.disable",
        "search.elasticsearch.probe",
        "search.elasticsearch.rebuild",
        "search.elasticsearch.reconcile",
    ] {
        let (code, msg) = rpc.err(
            method,
            json!({"sessionId": op, "model": "b", "baseUrl": stub.base_url(), "apiKeySecretId": secret_id}),
        );
        assert!(
            msg.contains("search:admin") || code == "PERMISSION_DENIED",
            "{method} not gated: {code}: {msg}"
        );
    }

    // A saved config for a stopped node reports unavailable, not
    // refused and not healthy (Model A, closed loopback port).
    let cfg = rpc.ok(
        "search.elasticsearch.configure",
        json!({"sessionId": admin, "model": "a", "baseUrl": "https://127.0.0.1:9", "apiKeySecretId": secret_id}),
    );
    assert_eq!(cfg["enabled"], true);
    let st = es_state(&mut rpc, &admin);
    assert_eq!(st["state"], "unavailable");
    assert!(st["lastError"].as_str().is_some());
    // getConfig never returns the API-key value.
    let cfg = rpc.ok(
        "search.elasticsearch.getConfig",
        json!({"sessionId": admin}),
    );
    assert!(!cfg.to_string().contains("TESTVALUE"));

    // Disable returns to not-configured and FTS5 serves.
    let cfg = rpc.ok("search.elasticsearch.disable", json!({"sessionId": admin}));
    assert_eq!(cfg["enabled"], false);
    let st = es_state(&mut rpc, &admin);
    assert_eq!(st["state"], "not-configured");
    let res = rpc.search(&admin, json!({"query": "zebra"}));
    assert_eq!(res["provider"], "fts5");
    assert_eq!(res["degraded"], false);
}

// ---------------------------------------------------------------------------
// Reconcile repairs drift
// ---------------------------------------------------------------------------

#[test]
fn reconcile_repairs_missing_and_orphaned_docs() {
    let stub = Stub::new();
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let (secret_id, _value) = es_secret(&mut rpc, &admin);
    configure_es(&mut rpc, &admin, &stub, &secret_id);

    let inc = make_incident(&mut rpc, &op, "Quokka reconcile target");
    let _ = rpc.search(&admin, json!({"query": "quokka reconcile"}));
    assert!(stub
        .doc_ids()
        .contains(&format!("incident:{}", inc["number"].as_str().unwrap())));
    // The stub holds every type, so the reconcile must report ALL
    // of them missing once the index is dropped — not just the one
    // incident the test cares about.
    let total_before = stub.doc_count();

    // Drop the doc from the stub directly (drift) and add an orphan
    // the engine never indexed.
    stub.clear_index();
    // Re-add the orphan only: rebuild would fix it, but reconcile
    // must find the missing record AND remove the orphan.
    let orphan = json!({"molecule_id": "orphan-1", "source_id": "orphan-1", "record_type": "incident", "record_version": 1, "title": "Orphan", "body": "", "status": "new", "assignee": null, "owner": null, "category": null, "filters": {}, "created_at": "2026-12-01T00:00:00Z", "updated_at": "2026-12-01T00:00:00Z", "mapping_version": 1});
    {
        let mut st = stub.state.lock().unwrap();
        st.index_exists = true;
        st.docs.insert("incident:orphan-1".to_string(), orphan);
    }
    let rec = rpc.ok(
        "search.elasticsearch.reconcile",
        json!({"sessionId": admin}),
    );
    assert_eq!(
        rec["missing"], total_before,
        "reconcile must find every doc missing after the index drop"
    );
    assert_eq!(rec["removed"], 1, "reconcile must remove the orphan");
    assert_eq!(rec["drift"], 0);
    let ids = stub.doc_ids();
    assert!(
        ids.iter()
            .any(|id| id == &format!("incident:{}", inc["number"].as_str().unwrap())),
        "reconciled incident missing: {ids:?}"
    );
    assert!(
        !ids.iter().any(|id| id == "incident:orphan-1"),
        "orphan not removed: {ids:?}"
    );
}

// #79 follow-up: status with ES configured-but-down (unroutable, so
// connects time out rather than refuse) and pending events must
// return promptly — no per-document network timeouts, no ES drain
// on the poll path, mirror attempts short-timeout + circuit breaker.
#[test]
fn status_bounded_with_es_configured_down_and_pending_events() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let (secret_id, _value) = es_secret(&mut rpc, &admin);
    let cfg = rpc.ok(
        "search.elasticsearch.configure",
        json!({"sessionId": admin, "model": "a", "baseUrl": "https://10.255.255.1:9200", "apiKeySecretId": secret_id}),
    );
    assert_eq!(cfg["enabled"], true);
    for n in 0..30 {
        make_incident(&mut rpc, &op, &format!("ES down status probe {n}"));
    }
    let started = std::time::Instant::now();
    let st = rpc.status(&admin);
    let elapsed = started.elapsed();
    assert!(elapsed < std::time::Duration::from_secs(6), "status took {elapsed:?}: {st}");
    assert_eq!(st["elasticsearch"]["state"], "unavailable");
    // Engine still answers immediately.
    let _ = rpc.ok("app.ping", json!({}));
}
