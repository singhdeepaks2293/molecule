//! Integration tests for ITSM Step 6 (SQLite FTS5 search engine)
//! over the real stdio NDJSON JSON-RPC transport. Each test spawns
//! a fresh engine binary with its own temporary data directory.
//! Users: admin (Admin), op1 (Network Engineer-Operator),
//! appr1 (Approver), ro1 (Read-Only).
//!
//! What is covered here (end to end, through `search.query`):
//! - FTS5 status honesty (provider=fts5, elasticsearch
//!   not-configured) and the backfill completing on first query
//! - event-driven indexing via the bounded catch-up (no explicit
//!   dispatch needed) and lag going to 0
//! - indexing on create/update/delete for every indexed type,
//!   including soft-delete removal
//! - permission-aware results (Approver sees no incident
//!   titles/snippets/counts; Read-Only sees no secret metadata)
//! - redaction fail-closed (secret values never searchable; an
//!   unterminated PEM dead-letters the search-indexer delivery;
//!   one poison record never aborts reindex/reconcile — it is
//!   skipped, counted as failed, and reported as drift)
//! - BM25 ranking (title match outranks body match), snippets,
//!   filters, phrase and prefix queries, operator words literal
//! - full reindex + reconcile correctness, mapping drift signal
//! - `search:admin` gating on reindex/reconcile/mappings.update

use chrono::{Duration, Utc};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Rpc {
    child: Child,
    stdin: std::process::ChildStdin,
    reader: BufReader<std::process::ChildStdout>,
    next_id: u64,
    dir: std::path::PathBuf,
}

impl Rpc {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("molecule-step6-test-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = env!("CARGO_BIN_EXE_molecule-engine");
        let mut child = Command::new(bin)
            .env("MOLECULE_DATA_DIR", &dir)
            .env("MOLECULE_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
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

    fn ver(&self, v: &Value) -> i64 {
        v["version"].as_i64().unwrap()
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

    fn results(&mut self, session: &str, query: &str) -> Vec<Value> {
        self.search(session, json!({"query": query}))["results"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn status(&mut self, session: &str) -> Value {
        self.ok("search.status", json!({"sessionId": session}))
    }

    fn health_search_index(&mut self, session: &str) -> Value {
        let health = self.ok("health.list", json!({"sessionId": session}));
        health
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["service"] == "search-index")
            .expect("health.list must contain a search-index entry")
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

/// Open window: started an hour ago, ends in three hours.
fn open_window() -> (String, String) {
    let now = Utc::now();
    let fmt = |t: chrono::DateTime<Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    (fmt(now - Duration::hours(1)), fmt(now + Duration::hours(3)))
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
// Status honesty + backfill
// ---------------------------------------------------------------------------

#[test]
fn fts5_status_honest_and_backfill_completes_on_first_query() {
    let mut rpc = Rpc::new();
    let (admin, _op, _appr, _ro) = rpc.users();

    // #79: status drains the bounded catch-up itself, so by the
    // time it reports, backfill/lag have been worked down. The
    // provider is honestly FTS5 and Elasticsearch is honestly
    // not configured.
    let st = rpc.status(&admin);
    assert_eq!(st["provider"], "fts5");
    assert_eq!(st["elasticsearch"]["state"], "not-configured");
    assert!(st["elasticsearch"]["note"]
        .as_str()
        .unwrap()
        .contains("Step 11"));
    assert_eq!(st["integrity"], "ok");
    assert_eq!(st["schemaVersion"], 1);
    assert_eq!(st["redactionVersion"], 1);
    assert!(st["sqliteVersion"].as_str().unwrap().starts_with("3."));
    assert_eq!(st["counts"]["incident"], 0);
    assert!(st["counts"]["user"].as_i64().unwrap() >= 4);
    assert!(st["counts"]["role"].as_i64().unwrap() >= 4);
    assert_eq!(st["backfill"]["done"], true);
    assert_eq!(st["lag"], 0);

    // One query runs the backfill pass: the seeded users/roles and
    // the audit trail from setup become searchable.
    let res = rpc.search(&admin, json!({"query": "admin"}));
    assert_eq!(res["provider"], "fts5");
    assert_eq!(res["degraded"], false);
    assert_eq!(res["lag"], 0);
    assert!(res["results"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["recordType"] == "user" && r["recordId"] == "admin"));

    let st = rpc.status(&admin);
    assert_eq!(st["backfill"]["done"], true);
    assert!(st["counts"]["user"].as_i64().unwrap() >= 4); // admin + op1 + appr1 + ro1
    assert!(st["counts"]["role"].as_i64().unwrap() >= 4); // built-in roles
    assert!(st["counts"]["audit"].as_i64().unwrap() >= 1); // setup/login audit rows
    assert_eq!(st["lag"], 0);
    assert_eq!(st["pendingEvents"], 0);

    let entry = rpc.health_search_index(&admin);
    assert_eq!(entry["state"], "running");
}

// ---------------------------------------------------------------------------
// Event-driven indexing + lag visibility + replay rebuilds identically
// ---------------------------------------------------------------------------

#[test]
fn event_driven_indexing_and_lag_and_replay() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let inc = make_incident(&mut rpc, &op, "Zebra uplink flapping north");
    let id = inc["id"].as_str().unwrap().to_string();

    // #79: status drains lag itself (the shell badge polls status,
    // not search) — after the create, one status call indexes the
    // pending event and reports lag 0 instead of "Degraded — N
    // behind" persisting until someone searches.
    let st = rpc.status(&admin);
    assert_eq!(st["lag"], 0, "status must drain lag: {st}");
    assert_eq!(st["counts"]["incident"], 1);

    // search.query runs the bounded catch-up itself: no explicit
    // outbox.dispatch is needed for the record to become findable.
    let found = rpc.results(&op, "zebra");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["recordType"], "incident");
    assert_eq!(found[0]["recordId"], id);
    assert_eq!(found[0]["number"], "INC-000001");
    assert_eq!(found[0]["title"], "Zebra uplink flapping north");
    assert_eq!(found[0]["state"], "new");
    assert!(!found[0]["snippet"].as_str().unwrap().is_empty());

    let st = rpc.status(&admin);
    assert_eq!(st["lag"], 0);
    assert_eq!(st["counts"]["incident"], 1);
    assert!(!st["lastIndexedEventId"].as_str().unwrap().is_empty());

    // Full reindex (replay) rebuilds the index identically.
    let re = rpc.ok("search.reindex", json!({"sessionId": admin}));
    assert_eq!(re["status"], "completed");
    assert_eq!(re["drift"], 0);
    assert!(re["indexed"].as_i64().unwrap() >= 1);
    let found = rpc.results(&op, "zebra");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["recordId"], id);

    // Reconcile agrees: zero drift.
    let rec = rpc.ok("search.reconcile", json!({"sessionId": admin}));
    assert_eq!(rec["drift"], 0);
    assert_eq!(rec["missing"], 0);
    assert_eq!(rec["stale"], 0);
    assert!(rec["checked"].as_i64().unwrap() >= 1);
}

// ---------------------------------------------------------------------------
// Update + soft-delete removal
// ---------------------------------------------------------------------------

#[test]
fn update_reindexes_and_soft_delete_removes() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let inc = make_incident(&mut rpc, &op, "Zebra uplink flapping north");

    assert_eq!(rpc.results(&op, "zebra").len(), 1);

    // Update retitles: old term stops matching, new term starts.
    let inc = rpc.ok(
        "itsm.incident.update",
        json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc), "title": "Giraffe core outage"}),
    );
    assert_eq!(rpc.results(&op, "zebra").len(), 0);
    let found = rpc.results(&op, "giraffe");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["number"], "INC-000001");

    // Soft-delete removes the index row (record still exists, marked
    // deleted — search must not surface it).
    rpc.ok(
        "itsm.incident.delete",
        json!({"sessionId": admin, "id": inc["id"], "reason": "duplicate of another ticket"}),
    );
    assert_eq!(rpc.results(&op, "giraffe").len(), 0);
    assert_eq!(rpc.status(&admin)["counts"]["incident"], 0);
}

// ---------------------------------------------------------------------------
// Permission-aware results
// ---------------------------------------------------------------------------

#[test]
fn permission_aware_results() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, ro) = rpc.users();
    let inc = make_incident(&mut rpc, &op, "Quokka incident for permissions");
    let ch_params = full_change_params(&op);
    let ch = rpc.ok("itsm.change.create", ch_params);
    let secret = rpc.ok(
        "aaa.secrets.create",
        json!({"sessionId": admin, "name": "quokka-secret", "kind": "shared-secret", "reference": "tacacs/edge-01", "value": "s3cr3t-value"}),
    );
    let secret_id = secret["id"].as_str().unwrap().to_string();

    // Read-Only has itsm.incident:read -> sees the incident.
    let found = rpc.results(&ro, "quokka incident");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["recordId"], inc["id"]);

    // Approver has NO itsm.incident:read -> no incident titles,
    // snippets or counts for them.
    let res = rpc.search(&appr, json!({"query": "quokka incident"}));
    assert_eq!(res["total"], 0);
    assert!(res["results"].as_array().unwrap().is_empty());
    let st = rpc.status(&appr);
    assert_eq!(st["counts"]["incident"], Value::Null);

    // Approver DOES have itsm.change:read -> sees the change.
    let found = rpc.results(&appr, "firewall rule set");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["recordId"], ch["id"]);
    assert_eq!(rpc.status(&appr)["counts"]["change"].as_i64().unwrap(), 1);

    // Read-Only has NO secret:reference:read -> the secret document
    // itself is invisible to them. (They may still see the audit row
    // for its creation — audit rows carry the secret's NAME, which is
    // metadata, never its value — so assert on recordType, not on
    // an empty result list.)
    let ro_found = rpc.results(&ro, "quokka-secret");
    assert!(
        !ro_found.iter().any(|r| r["recordType"] == "secret"),
        "Read-Only must not see the secret document: {ro_found:?}"
    );
    let found = rpc.results(&admin, "quokka-secret");
    assert!(found.iter().any(|r| r["recordType"] == "secret"));
    let secret_hit = found.iter().find(|r| r["recordType"] == "secret").unwrap();
    assert_eq!(secret_hit["recordId"], secret_id);
    assert_eq!(secret_hit["number"], Value::Null);
    assert_eq!(rpc.status(&ro)["counts"]["secret"], Value::Null);
}

// ---------------------------------------------------------------------------
// Redaction fail-closed
// ---------------------------------------------------------------------------

#[test]
fn redaction_fail_closed_secret_values_never_searchable() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    make_incident_with_desc(
        &mut rpc,
        &op,
        "Redaction probe ticket",
        "Router log says password=hunter2-SECRET-VALUE and token AKIAIOSFODNN7EXAMPLE end of log.",
    );

    // The secret values are not in the index at all.
    assert_eq!(rpc.results(&op, "hunter2").len(), 0);
    assert_eq!(rpc.results(&op, "AKIAIOSFODNN7EXAMPLE").len(), 0);
    assert_eq!(rpc.results(&op, "SECRET-VALUE").len(), 0);

    // The rest of the record still indexes, and its snippet never
    // carries the redacted value.
    let found = rpc.results(&op, "router log");
    assert_eq!(found.len(), 1);
    let snippet = found[0]["snippet"].as_str().unwrap();
    assert!(!snippet.contains("hunter2"));
    assert!(!snippet.contains("AKIAIOSFODNN7EXAMPLE"));
    assert!(snippet.contains("Router") || snippet.contains("router"));
}

#[test]
fn unterminated_pem_dead_letters_search_indexer_delivery() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    make_incident_with_desc(
        &mut rpc,
        &op,
        "Pem probe ticket",
        "Attached key:\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA7Q==\n(no END line pasted)",
    );

    // The record is never indexed (redaction failed closed).
    assert_eq!(rpc.results(&op, "pem probe").len(), 0);

    // The failure is terminal for the search-indexer consumer and
    // visible in the DLQ — not silently swallowed.
    let dlq = rpc.ok(
        "events.dlq.list",
        json!({"sessionId": admin, "consumer": "search-indexer"}),
    );
    let entries = dlq.as_array().unwrap();
    assert!(!entries.is_empty(), "expected a search-indexer DLQ entry");
    assert!(entries.iter().all(|e| e["status"] == "dead_letter"));
}

#[test]
fn poison_record_does_not_abort_reindex_or_reconcile() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    make_incident(&mut rpc, &op, "Clean probe incident");
    make_incident_with_desc(
        &mut rpc,
        &op,
        "Pem poison ticket",
        "Attached key:\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA7Q==\n(no END line pasted)",
    );
    // The clean record is indexed; the poison record is not.
    assert_eq!(rpc.results(&op, "clean probe").len(), 1);
    assert_eq!(rpc.results(&op, "pem poison").len(), 0);

    // Reindex must complete with the poison record skipped and
    // reported as drift — not fail the whole call with UNKNOWN.
    let re = rpc.ok("search.reindex", json!({"sessionId": admin}));
    assert_eq!(re["status"], "completed-with-drift");
    assert!(re["skipped"].as_i64().unwrap() >= 1);
    assert!(re["drift"].as_i64().unwrap() >= 1);

    // Reconcile likewise returns (with the poison record counted as
    // failed) instead of aborting.
    let rec = rpc.ok("search.reconcile", json!({"sessionId": admin}));
    assert!(rec["drift"].as_i64().unwrap() >= 1);
    assert!(rec["failed"].as_i64().unwrap() >= 1);

    // The clean record survives both operations.
    assert_eq!(rpc.results(&op, "clean probe").len(), 1);
    assert_eq!(rpc.results(&op, "pem poison").len(), 0);
}

// ---------------------------------------------------------------------------
// Ranking, snippets, filters, phrase, prefix, operator words
// ---------------------------------------------------------------------------

#[test]
fn ranking_title_outranks_body_snippets_and_filters() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    let _a = make_incident_with_desc(
        &mut rpc,
        &op,
        "BGP flap on core",
        "Uplink stable otherwise, nothing to see here.",
    );
    let _b = make_incident_with_desc(
        &mut rpc,
        &op,
        "Unrelated ticket",
        "BGP flap mentioned in the body text of this ticket.",
    );

    let found = rpc.results(&op, "bgp");
    assert_eq!(found.len(), 2);
    assert_eq!(found[0]["title"], "BGP flap on core");
    assert!(found[0]["rank"].as_f64().unwrap() > found[1]["rank"].as_f64().unwrap());

    // Snippet comes from the body and is bounded.
    let body_hit = &found[1];
    let snippet = body_hit["snippet"].as_str().unwrap();
    assert!(snippet.len() <= 240);
    assert!(snippet.to_lowercase().contains("bgp"));

    // Filters: state and category narrow the same query.
    let res = rpc.search(&op, json!({"query": "bgp", "state": "new"}));
    assert_eq!(res["total"], 2);
    let res = rpc.search(&op, json!({"query": "bgp", "state": "resolved"}));
    assert_eq!(res["total"], 0);
    let res = rpc.search(
        &op,
        json!({"query": "bgp", "category": "network.link-down"}),
    );
    assert_eq!(res["total"], 2);
    let res = rpc.search(&op, json!({"query": "bgp", "category": "network.other"}));
    assert_eq!(res["total"], 0);

    // Prefix: a partial word matches.
    assert_eq!(rpc.results(&op, "bgp fla").len(), 2);

    // Phrase: the exact phrase matches, a non-phrase does not.
    assert_eq!(rpc.results(&op, "\"bgp flap\"").len(), 2);
    assert_eq!(rpc.results(&op, "\"flap core\"").len(), 0);

    // Pagination: limit/offset page through the two hits.
    let page1 = rpc.search(&op, json!({"query": "bgp", "limit": 1, "offset": 0}));
    assert_eq!(page1["results"].as_array().unwrap().len(), 1);
    assert_eq!(page1["total"], 2);
    let page2 = rpc.search(&op, json!({"query": "bgp", "limit": 1, "offset": 1}));
    assert_eq!(page2["results"].as_array().unwrap().len(), 1);
    assert_ne!(
        page1["results"][0]["recordId"],
        page2["results"][0]["recordId"]
    );
}

#[test]
fn operator_words_are_literal_not_operators() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    make_incident(&mut rpc, &op, "Core switch down");
    make_incident(&mut rpc, &op, "Router unreachable");

    // A real OR would return both incidents; the engine treats OR
    // as a literal term under implicit AND, so neither matches
    // (neither title contains the word "or").
    let found = rpc.results(&op, "core OR router");
    assert_eq!(found.len(), 0);
    // Each term alone still matches its own record.
    assert_eq!(rpc.results(&op, "core").len(), 1);
    assert_eq!(rpc.results(&op, "router").len(), 1);
}

// ---------------------------------------------------------------------------
// Every record type indexed (shared rare token)
// ---------------------------------------------------------------------------

#[test]
fn every_record_type_indexed() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();

    let inc = make_incident(&mut rpc, &op, "Quokka incident");
    let mut ch_params = full_change_params(&op);
    ch_params["title"] = json!("Quokka change");
    let ch = rpc.ok("itsm.change.create", ch_params);
    let prb = rpc.ok(
        "itsm.problem.create",
        json!({"sessionId": op, "title": "Quokka problem", "description": "Quokka root cause hunt."}),
    );
    let req = rpc.ok(
        "itsm.request.create",
        json!({"sessionId": op, "title": "Quokka request", "description": "Quokka service request."}),
    );
    let ci = rpc.ok(
        "itsm.cmdb.createCi",
        json!({"sessionId": op, "ciClass": "switch", "name": "quokka-switch-01", "ownerId": "op1", "attributes": {}}),
    );
    let kb = rpc.ok(
        "itsm.knowledge.create",
        json!({"sessionId": op, "title": "Quokka runbook", "body": "Quokka recovery steps.", "category": "network"}),
    );
    rpc.create_user(&admin, "quokkauser", json!(["Read-Only"]));
    // The new user's display name is its username ("quokkauser"),
    // which contains the token as a prefix match.
    rpc.ok(
        "aaa.tacacs.addClient",
        json!({"sessionId": admin, "name": "quokka-client", "address": "10.0.0.99", "sharedSecret": "operator-supplied"}),
    );
    let secret = rpc.ok(
        "aaa.secrets.create",
        json!({"sessionId": admin, "name": "quokka-secret", "kind": "shared-secret", "reference": "tacacs/quokka", "value": "quokka-value-must-not-index"}),
    );
    let secret_id = secret["id"].as_str().unwrap().to_string();
    rpc.ok(
        "roles.create",
        json!({"sessionId": admin, "name": "QuokkaRole", "description": "Quokka role for search", "permissions": []}),
    );

    let found = rpc.results(&admin, "quokka");
    let types: Vec<&str> = found
        .iter()
        .map(|r| r["recordType"].as_str().unwrap())
        .collect();
    for t in [
        "incident",
        "change",
        "problem",
        "request",
        "cmdb",
        "knowledge",
        "user",
        "device",
        "secret",
        "role",
    ] {
        assert!(types.contains(&t), "missing record type {t} in {types:?}");
    }
    // Record ids are the stable Molecule ids, not FTS rowids.
    let by_type = |t: &str| found.iter().find(|r| r["recordType"] == t).unwrap().clone();
    assert_eq!(by_type("incident")["recordId"], inc["id"]);
    assert_eq!(by_type("incident")["number"], "INC-000001");
    assert_eq!(by_type("change")["recordId"], ch["id"]);
    assert_eq!(by_type("problem")["recordId"], prb["id"]);
    assert_eq!(by_type("request")["recordId"], req["id"]);
    assert_eq!(by_type("cmdb")["recordId"], ci["id"]);
    assert_eq!(by_type("knowledge")["recordId"], kb["id"]);
    assert_eq!(by_type("user")["recordId"], "quokkauser");
    // Secret recordId is the engine record id (UUID); the human
    // number is null for secrets (Track B contract).
    assert_eq!(by_type("secret")["recordId"], secret_id);
    assert_eq!(by_type("secret")["number"], Value::Null);
    assert_eq!(by_type("role")["recordId"], "QuokkaRole");

    // The secret VALUE is never indexed even though the name is.
    assert_eq!(rpc.results(&admin, "quokka-value-must-not-index").len(), 0);

    // Audit rows are indexed too (action/actor/reference only):
    // the users.create audit row matches on its action.
    let audit = rpc.results(&admin, "users");
    assert!(
        audit.iter().any(|r| r["recordType"] == "audit"),
        "expected an audit result for 'users', got {audit:?}"
    );

    // Counts agree with the documents found.
    let st = rpc.status(&admin);
    assert_eq!(st["counts"]["incident"], 1);
    assert_eq!(st["counts"]["change"], 1);
    assert_eq!(st["counts"]["problem"], 1);
    assert_eq!(st["counts"]["request"], 1);
    assert_eq!(st["counts"]["cmdb"], 1);
    assert_eq!(st["counts"]["knowledge"], 1);
    assert_eq!(st["counts"]["device"], 1);
    assert_eq!(st["counts"]["secret"], 1);
    assert_eq!(st["counts"]["role"].as_i64().unwrap(), 5); // 4 built-in + QuokkaRole
}

// ---------------------------------------------------------------------------
// Reindex / reconcile / mappings gating + drift signal
// ---------------------------------------------------------------------------

#[test]
fn reindex_reconcile_mappings_gating_and_drift() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    make_incident(&mut rpc, &op, "Drift probe incident");
    // Index the incident first: the drift signal only exists for
    // documents already indexed under the old mapping version.
    assert_eq!(rpc.results(&op, "drift probe").len(), 1);

    // search:admin gates the write operations.
    for (method, params) in [
        ("search.reindex", json!({"sessionId": op})),
        ("search.reconcile", json!({"sessionId": op})),
        (
            "search.mappings.update",
            json!({"sessionId": op, "recordType": "incident", "textFields": ["title"]}),
        ),
    ] {
        let (code, _) = rpc.err(method, params);
        assert_eq!(
            code, "PERMISSION_DENIED",
            "{method} must require search:admin"
        );
    }

    // Mappings list is session-readable: 14 record types at v1
    // (11 pre-Step-17 + check_pack, check_run, textfsm_template).
    let mappings = rpc.ok("search.mappings.list", json!({"sessionId": op}));
    let mappings = mappings.as_array().unwrap();
    assert_eq!(mappings.len(), 14);
    let inc_map = mappings
        .iter()
        .find(|m| m["recordType"] == "incident")
        .expect("incident mapping");
    assert_eq!(inc_map["mappingVersion"], 1);
    assert!(inc_map["textFields"]
        .as_array()
        .unwrap()
        .contains(&json!("title")));
    assert!(inc_map["neverIndexed"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f.as_str().unwrap() == "resolution_notes"));

    // A mapping change bumps the version and marks the existing
    // incident document stale — visible in status as drift.
    let updated = rpc.ok(
        "search.mappings.update",
        json!({"sessionId": admin, "recordType": "incident", "textFields": ["title"]}),
    );
    assert_eq!(updated["mappingVersion"], 2);
    let st = rpc.status(&admin);
    assert!(st["staleMappingRows"].as_i64().unwrap() >= 1);
    assert_eq!(rpc.health_search_index(&admin)["state"], "degraded");

    // Reindexing just the incident type re-indexes with the new
    // mapping version: drift clears and health recovers.
    let re = rpc.ok(
        "search.reindex",
        json!({"sessionId": admin, "recordType": "incident"}),
    );
    assert_eq!(re["status"], "completed");
    assert_eq!(re["drift"], 0);
    let st = rpc.status(&admin);
    assert_eq!(st["staleMappingRows"], 0);
    assert_eq!(rpc.health_search_index(&admin)["state"], "running");

    // The record is still findable by its (still indexed) title.
    assert_eq!(rpc.results(&op, "drift probe").len(), 1);

    // Reconcile is audited and reports zero drift.
    let rec = rpc.ok("search.reconcile", json!({"sessionId": admin}));
    assert_eq!(rec["drift"], 0);
}

// ---------------------------------------------------------------------------
// Empty / invalid queries
// ---------------------------------------------------------------------------

#[test]
fn empty_and_invalid_queries_are_harmless() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    make_incident(&mut rpc, &op, "Empty query probe");

    let res = rpc.search(&op, json!({"query": ""}));
    assert_eq!(res["total"], 0);
    assert!(res["results"].as_array().unwrap().is_empty());

    // Only punctuation: no terms, no error, no results.
    let res = rpc.search(&op, json!({"query": "!!! ***"}));
    assert_eq!(res["total"], 0);

    // A nonsense term matches nothing but does not error.
    assert_eq!(rpc.results(&op, "zzzzqqqq").len(), 0);

    // recordTypes filter restricts the search.
    let res = rpc.search(&op, json!({"query": "empty", "recordTypes": ["change"]}));
    assert_eq!(res["total"], 0);
    let res = rpc.search(&op, json!({"query": "empty", "recordTypes": ["incident"]}));
    assert_eq!(res["total"], 1);
}

// ---------------------------------------------------------------------------
// #79: chunked reindex cannot wedge the engine; status drains lag
// ---------------------------------------------------------------------------

#[test]
fn reindex_668_audit_docs_is_chunked_and_status_drains_lag() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    make_incident(&mut rpc, &op, "Chunked reindex probe incident");

    // Seed the live corpus shape from #79: 668 audit documents.
    {
        let mut db = rusqlite::Connection::open(rpc.dir.join("molecule.db")).unwrap();
        let tx = db.transaction().unwrap();
        for n in 0..668 {
            tx.execute(
                "INSERT INTO audit(id, actor, action, resource, timestamp, result, reason, prev_hash, hash) VALUES (?1, 'admin', 'test.action', ?2, '2026-12-09T00:00:00Z', 'success', '', 'x', 'y')",
                rusqlite::params![format!("audit-seed-{n:04}"), format!("res-{n}")],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }

    // One reindex call is bounded: it must return `running` with
    // work remaining, not rebuild the whole corpus in one RPC.
    let first = rpc.ok("search.reindex", json!({"sessionId": admin}));
    assert_eq!(first["status"], "running", "first chunk: {first}");
    assert!(first["remaining"].as_i64().unwrap() > 0);
    assert!(first["indexed"].as_i64().unwrap() <= 200);

    // The engine is not wedged between chunks: other RPCs answer.
    let st = rpc.status(&admin);
    assert_eq!(st["lag"], 0);

    // Repeating the call resumes and completes with zero drift.
    let mut last = first;
    for _ in 0..50 {
        if last["status"] != "running" {
            break;
        }
        last = rpc.ok("search.reindex", json!({"sessionId": admin}));
    }
    assert_eq!(last["status"], "completed", "final chunk: {last}");
    assert_eq!(last["remaining"], 0);
    assert_eq!(last["drift"], 0);
    assert!(last["total"].as_i64().unwrap() >= 668);
    assert_eq!(last["indexed"], last["total"]);

    // Status drains any lag the reindex audit row created and the
    // audit corpus is indexed; search still finds the incident.
    let st = rpc.status(&admin);
    assert_eq!(st["lag"], 0);
    assert!(st["counts"]["audit"].as_i64().unwrap() >= 668);
    assert_eq!(rpc.results(&op, "chunked reindex probe").len(), 1);
}

// #79 follow-up: live search.status hung the engine with 121 pending
// events. Status is polled by the shell badge, so its drain must be
// small in BOTH count and time; repeated polls work lag down.
#[test]
fn status_drain_is_bounded_with_121_pending_events() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    for n in 0..121 {
        make_incident(&mut rpc, &op, &format!("Status drain probe {n}"));
    }
    {
        let mut db = rusqlite::Connection::open(rpc.dir.join("molecule.db")).unwrap();
        let tx = db.transaction().unwrap();
        for n in 0..300 {
            tx.execute(
                "INSERT INTO audit(id, actor, action, resource, timestamp, result, reason, prev_hash, hash) VALUES (?1, 'admin', 'test.action', ?2, '2026-12-09T00:00:00Z', 'success', '', 'x', 'y')",
                rusqlite::params![format!("audit-drain-{n:04}"), format!("res-{n}")],
            ).unwrap();
        }
        tx.commit().unwrap();
    }
    let started = std::time::Instant::now();
    let st = rpc.status(&admin);
    let elapsed = started.elapsed();
    assert!(elapsed < std::time::Duration::from_secs(5), "status took {elapsed:?}");
    let lag1 = st["lag"].as_i64().unwrap();
    assert!(lag1 > 0, "one status poll must not drain everything: {st}");
    assert!(lag1 >= 121 - 25, "status drained too much in one poll: lag={lag1}");
    // Engine answers other RPCs immediately after.
    let _ = rpc.ok("app.ping", json!({}));
    // Repeated polls drain to zero.
    let mut lag = lag1;
    for _ in 0..30 {
        if lag == 0 { break; }
        lag = rpc.status(&admin)["lag"].as_i64().unwrap();
    }
    assert_eq!(lag, 0);
}
