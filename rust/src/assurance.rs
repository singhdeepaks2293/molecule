//! #82 T2/T3: intent-based pre/post checks (Observation, Evaluation
//! & Assurance). Author once, run ad-hoc on single device/group,
//! scheduled, or as Studio gate (`check.run` workflow action).
//! Verdict pass/fail/unknown — unknown (no provider, stale,
//! dependency not passing, empty target set) is NEVER a pass.
//! Best ideas adapted from owner's VireoNet checks (templates per
//! phase, neighbour baseline, config-matches-intent, no-unexpected-
//! diff idempotency, fail-fast, evidence) — see
//! netorch/src/vireonet/checks/{base,plugins,templates}.py; adapted
//! to declarative intent assertions over canonical observed state,
//! not copied wholesale.
use crate::engine::{now_str, Engine, SessionCtx};
use crate::error::ApiError;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

pub const PERM_READ: &str = "assurance:read";
pub const PERM_AUTHOR: &str = "assurance:author";
pub const PERM_RUN: &str = "assurance:run";
pub const PERM_ADMIN: &str = "assurance:admin";

fn s(p: &Value, k: &str) -> Option<String> { p.get(k).and_then(|v| v.as_str()).map(|x| x.to_string()) }
fn req(p: &Value, k: &str) -> Result<String, ApiError> {
    s(p, k).filter(|x| !x.trim().is_empty()).ok_or_else(|| ApiError::validation(format!("{k} required")))
}
fn parse_time(v: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(v).ok().map(|d| d.with_timezone(&chrono::Utc))
}

pub fn validate_spec(spec: &Value) -> Result<(), ApiError> {
    if !spec.is_object() { return Err(ApiError::validation("spec must be object")); }
    crate::secret_scan::scan_json(spec, "assurance.spec")?;
    if crate::qapp::contains_secret_ref(spec) {
        return Err(ApiError::validation("$secretRef refused in check spec"));
    }
    let target = spec.get("target").ok_or_else(|| ApiError::validation("spec.target required"))?;
    let selector = target.get("selector").and_then(|v| v.as_str()).unwrap_or("");
    if !matches!(selector, "single" | "group" | "site" | "kind" | "all") {
        return Err(ApiError::validation("target.selector must be single|group|site|kind|all"));
    }
    if selector != "all" && target.get("value").and_then(|v| v.as_str()).is_none_or(|v| v.trim().is_empty()) {
        return Err(ApiError::validation("target.value required for selector"));
    }
    let obs = spec.get("observation").ok_or_else(|| ApiError::validation("spec.observation required"))?;
    let provider = obs.get("provider").and_then(|v| v.as_str()).unwrap_or("inventory");
    if !matches!(provider, "inventory" | "command" | "script") {
        return Err(ApiError::validation("observation.provider must be inventory|command|script"));
    }
    if obs.get("type").and_then(|v| v.as_str()).is_none_or(|v| v.trim().is_empty()) {
        return Err(ApiError::validation("observation.type required (e.g. bgp.peer.state)"));
    }
    if obs.get("field").and_then(|v| v.as_str()).is_none_or(|v| v.trim().is_empty()) {
        return Err(ApiError::validation("observation.field required (e.g. observed.status)"));
    }
    let a = spec.get("assertion").ok_or_else(|| ApiError::validation("spec.assertion required"))?;
    let op = a.get("operator").and_then(|v| v.as_str()).unwrap_or("");
    if !matches!(op, "equals"|"notEquals"|"contains"|"gt"|"gte"|"lt"|"lte"|"exists"|"absent"|"matchesBaseline") {
        return Err(ApiError::validation("assertion.operator unsupported"));
    }
    if !matches!(op, "exists"|"absent"|"matchesBaseline") && a.get("expected").is_none() {
        return Err(ApiError::validation("assertion.expected required"));
    }
    if let Some(f) = spec.get("freshnessSeconds") {
        if f.as_i64().is_none_or(|v| !(0..=86400).contains(&v)) {
            return Err(ApiError::validation("freshnessSeconds must be 0..=86400"));
        }
    }
    if let Some(sev) = spec.get("severity").and_then(|v| v.as_str()) {
        if !matches!(sev, "info"|"warning"|"major"|"critical") {
            return Err(ApiError::validation("severity must be info|warning|major|critical"));
        }
    }
    if let Some(ph) = spec.get("phase").and_then(|v| v.as_str()) {
        if !matches!(ph, "pre"|"post"|"both"|"any") {
            return Err(ApiError::validation("phase must be pre|post|both|any"));
        }
    }
    if let Some(deps) = spec.get("dependsOn") {
        let arr = deps.as_array().ok_or_else(|| ApiError::validation("dependsOn must be array of slugs"))?;
        if arr.len() > 16 || arr.iter().any(|d| d.as_str().is_none()) {
            return Err(ApiError::validation("dependsOn: max 16 slug strings"));
        }
    }
    if let Some(c) = spec.get("concurrency") {
        for k in ["maxParallel", "batchSize"] {
            if let Some(v) = c.get(k) {
                if v.as_i64().is_none_or(|n| !(1..=100).contains(&n)) {
                    return Err(ApiError::validation(format!("concurrency.{k} must be 1..=100")));
                }
            }
        }
    }
    Ok(())
}

fn definition_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({"id":r.get::<_,String>(0)?,"slug":r.get::<_,String>(1)?,"name":r.get::<_,String>(2)?,
      "intent":r.get::<_,String>(3)?,"owner":r.get::<_,String>(4)?,"lifecycle":r.get::<_,String>(5)?,
      "currentVersion":r.get::<_,i64>(6)?,"createdAt":r.get::<_,String>(7)?,"updatedAt":r.get::<_,String>(8)?}))
}
const DCOLS: &str = "id,slug,name,intent,owner,lifecycle,current_version,created_at,updated_at";

pub(crate) fn get_definition(e: &Engine, id_or_slug: &str) -> Result<Value, ApiError> {
    e.conn.query_row(&format!("SELECT {DCOLS} FROM assurance_definitions WHERE id=?1 OR slug=?1"),
        params![id_or_slug], definition_row)
        .map_err(|_| ApiError::validation("check definition not found"))
}
pub(crate) fn get_spec(e: &Engine, def_id: &str, version: i64) -> Result<Value, ApiError> {
    let txt: String = e.conn.query_row(
        "SELECT spec_json FROM assurance_versions WHERE definition_id=?1 AND version=?2",
        params![def_id, version], |r| r.get(0))
        .map_err(|_| ApiError::validation("check version not found"))?;
    serde_json::from_str(&txt).map_err(|_| ApiError::unknown("stored check spec invalid"))
}
pub(crate) fn is_published(e: &Engine, def_id: &str, version: i64) -> bool {
    e.conn.query_row("SELECT published_at IS NOT NULL FROM assurance_versions WHERE definition_id=?1 AND version=?2",
        params![def_id, version], |r| r.get::<_, bool>(0)).unwrap_or(false)
}

fn create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "assurance.definition.create", Some(PERM_AUTHOR))?;
    let slug = req(p, "slug")?;
    if slug.len() > 64 || !slug.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_') {
        return Err(ApiError::validation("slug must be lowercase slug"));
    }
    let spec = p.get("spec").cloned().ok_or_else(|| ApiError::validation("spec required"))?;
    validate_spec(&spec)?;
    let id = uuid::Uuid::new_v4().to_string(); let t = now_str();
    e.conn.execute("INSERT INTO assurance_definitions(id,slug,name,intent,owner,lifecycle,current_version,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,'draft',1,?6,?6)",
        params![id, slug, req(p,"name")?, s(p,"intent").unwrap_or_default(), ctx.username, t])
        .map_err(|_| ApiError::conflict("slug already exists"))?;
    e.conn.execute("INSERT INTO assurance_versions(definition_id,version,spec_json,author,created_at) VALUES(?1,1,?2,?3,?4)",
        params![id, spec.to_string(), ctx.username, t])?;
    let _ = e.audit(&ctx.username, "assurance.definition.create", &id, "success", &slug);
    get_one(e, &json!({"sessionId": p.get("sessionId"), "id": id}))
}

fn get_one(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "assurance.definition.get", Some(PERM_READ))?;
    let mut d = get_definition(e, &req(p, "id")?)?;
    let id = d["id"].as_str().unwrap().to_string();
    let mut st = e.conn.prepare("SELECT version,spec_json,author,published_at,created_at FROM assurance_versions WHERE definition_id=?1 ORDER BY version DESC")?;
    let versions: Vec<Value> = st.query_map(params![id], |r| Ok(json!({
        "version": r.get::<_,i64>(0)?,
        "spec": serde_json::from_str::<Value>(&r.get::<_,String>(1)?).unwrap_or(json!({})),
        "author": r.get::<_,String>(2)?, "publishedAt": r.get::<_,Option<String>>(3)?,
        "createdAt": r.get::<_,String>(4)? })))? .collect::<Result<_,_>>()?;
    d["versions"] = json!(versions);
    Ok(d)
}

fn list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "assurance.definition.list", Some(PERM_READ))?;
    let mut st = e.conn.prepare(&format!("SELECT {DCOLS} FROM assurance_definitions ORDER BY slug LIMIT 500"))?;
    let mut items: Vec<Value> = st.query_map([], definition_row)?.collect::<Result<_,_>>()?;
    drop(st);
    for d in items.iter_mut() {
        if let Ok(spec) = get_spec(e, d["id"].as_str().unwrap_or(""), d["currentVersion"].as_i64().unwrap_or(1)) {
            d["phase"] = spec["phase"].clone();
            d["severity"] = spec["severity"].clone();
            d["target"] = spec["target"].clone();
        }
    }
    Ok(json!({"items": items, "total": items.len()}))
}

fn update(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "assurance.definition.update", Some(PERM_AUTHOR))?;
    let d = get_definition(e, &req(p, "id")?)?;
    if d["owner"].as_str() != Some(&ctx.username) && !ctx.has(PERM_ADMIN) {
        return Err(ApiError::denied("only owner or assurance:admin may edit"));
    }
    let spec = p.get("spec").cloned().ok_or_else(|| ApiError::validation("spec required"))?;
    validate_spec(&spec)?;
    let id = d["id"].as_str().unwrap().to_string();
    let cur = d["currentVersion"].as_i64().unwrap_or(1);
    let t = now_str();
    // Published version immutable: editing mints new draft version.
    let version = if is_published(e, &id, cur) { cur + 1 } else { cur };
    if version == cur {
        e.conn.execute("UPDATE assurance_versions SET spec_json=?3,author=?4 WHERE definition_id=?1 AND version=?2",
            params![id, version, spec.to_string(), ctx.username])?;
    } else {
        e.conn.execute("INSERT INTO assurance_versions(definition_id,version,spec_json,author,created_at) VALUES(?1,?2,?3,?4,?5)",
            params![id, version, spec.to_string(), ctx.username, t])?;
    }
    e.conn.execute("UPDATE assurance_definitions SET current_version=?2,lifecycle='draft',name=COALESCE(?3,name),intent=COALESCE(?4,intent),updated_at=?5 WHERE id=?1",
        params![id, version, s(p,"name"), s(p,"intent"), t])?;
    let _ = e.audit(&ctx.username, "assurance.definition.update", &id, "success", &format!("v{version}"));
    get_one(e, &json!({"sessionId": p.get("sessionId"), "id": id}))
}

fn publish(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "assurance.definition.publish", Some(PERM_AUTHOR))?;
    let d = get_definition(e, &req(p, "id")?)?;
    if d["owner"].as_str() != Some(&ctx.username) && !ctx.has(PERM_ADMIN) {
        return Err(ApiError::denied("only owner or assurance:admin may publish"));
    }
    let id = d["id"].as_str().unwrap().to_string();
    let cur = d["currentVersion"].as_i64().unwrap_or(1);
    validate_spec(&get_spec(e, &id, cur)?)?;
    let t = now_str();
    let git_pin = crate::git::consumer_pin_json(e, "check", &id, Some(cur));
    e.conn.execute("UPDATE assurance_versions SET published_at=?3 WHERE definition_id=?1 AND version=?2",
        params![id, cur, t])?;
    e.conn.execute("UPDATE assurance_definitions SET lifecycle='published',updated_at=?2 WHERE id=?1", params![id, t])?;
    let _ = e.audit(&ctx.username, "assurance.definition.publish", &id, "success",
        &match &git_pin {
            Some(pin) => format!("v{cur} pinnedCommit={}", &pin["pinnedCommit"].as_str().unwrap_or_default()[..12.min(pin["pinnedCommit"].as_str().unwrap_or_default().len())]),
            None => format!("v{cur}"),
        });
    let mut out = get_one(e, &json!({"sessionId": p.get("sessionId"), "id": id}))?;
    if let Some(pin) = git_pin {
        out["pinnedCommit"] = pin["pinnedCommit"].clone();
        out["gitPin"] = pin;
    }
    Ok(out)
}

fn deprecate(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "assurance.definition.deprecate", Some(PERM_ADMIN))?;
    let d = get_definition(e, &req(p, "id")?)?;
    let id = d["id"].as_str().unwrap().to_string();
    e.conn.execute("UPDATE assurance_definitions SET lifecycle='deprecated',updated_at=?2 WHERE id=?1", params![id, now_str()])?;
    let _ = e.audit(&ctx.username, "assurance.definition.deprecate", &id, "success", "");
    get_one(e, &json!({"sessionId": p.get("sessionId"), "id": id}))
}

/// Resolve targets from inventory. Group = declared.group, site, kind.
fn resolve_targets(e: &Engine, spec: &Value, override_target: Option<&Value>) -> Result<Vec<Value>, ApiError> {
    let target = override_target.cloned().unwrap_or_else(|| spec["target"].clone());
    let selector = target["selector"].as_str().unwrap_or("all");
    let value = target["value"].as_str().unwrap_or("");
    let mut st = e.conn.prepare("SELECT id,kind,name,site,declared_json,observed_json,updated_at FROM inventory_items ORDER BY name LIMIT 1000")?;
    let rows: Vec<Value> = st.query_map([], |r| Ok(json!({
        "id": r.get::<_,String>(0)?, "kind": r.get::<_,String>(1)?, "name": r.get::<_,String>(2)?,
        "site": r.get::<_,Option<String>>(3)?,
        "declared": serde_json::from_str::<Value>(&r.get::<_,String>(4)?).unwrap_or(json!({})),
        "observed": crate::inventory::observed_allowlisted(&serde_json::from_str::<Value>(&r.get::<_,String>(5)?).unwrap_or(json!({}))),
        "updatedAt": r.get::<_,String>(6)? })))? .collect::<Result<_,_>>()?;
    Ok(rows.into_iter().filter(|it| match selector {
        "all" => true,
        "single" => it["id"].as_str() == Some(value) || it["name"].as_str() == Some(value),
        "site" => it["site"].as_str() == Some(value),
        "kind" => it["kind"].as_str() == Some(value),
        "group" => it["declared"]["group"].as_str() == Some(value)
            || it["declared"]["groups"].as_array().is_some_and(|a| a.iter().any(|g| g.as_str() == Some(value))),
        _ => false,
    }).collect())
}

fn field_value(item: &Value, field: &str) -> Option<Value> {
    let mut cur = item.clone();
    for part in field.split('.') {
        cur = cur.get(part)?.clone();
    }
    Some(cur)
}

pub fn evaluate(actual: Option<&Value>, op: &str, expected: Option<&Value>) -> &'static str {
    match op {
        "exists" => if actual.is_some_and(|v| !v.is_null()) { "pass" } else { "fail" },
        "absent" => if actual.is_none() || actual.is_some_and(|v| v.is_null()) { "pass" } else { "fail" },
        _ => {
            let (Some(a), Some(x)) = (actual, expected) else { return "unknown" };
            let ok = match op {
                "equals" => a == x,
                "notEquals" => a != x,
                "contains" => match (a, x) {
                    (Value::String(s), Value::String(t)) => s.contains(t.as_str()),
                    (Value::Array(arr), _) => arr.contains(x),
                    _ => false,
                },
                "gt"|"gte"|"lt"|"lte" => match (a.as_f64(), x.as_f64()) {
                    (Some(n), Some(m)) => match op { "gt"=>n>m, "gte"=>n>=m, "lt"=>n<m, _=>n<=m },
                    _ => return "unknown",
                },
                _ => return "unknown",
            };
            if ok { "pass" } else { "fail" }
        }
    }
}

pub struct RunRequest<'a> {
    pub actor: &'a SessionCtx,
    pub origin: &'a str,
    pub published_only: bool,
}

/// Core run: dependencies first (unknown if not passing), freshness,
/// provider honesty, fail-fast, evidence per target, alert flag.
pub fn run_check(e: &Engine, id_or_slug: &str, version: Option<i64>,
                 override_target: Option<&Value>, baseline: Option<&Value>,
                 req: &RunRequest) -> Result<Value, ApiError> {
    run_check_depth(e, id_or_slug, version, override_target, baseline, req, 0)
}

fn run_check_depth(e: &Engine, id_or_slug: &str, version: Option<i64>,
                 override_target: Option<&Value>, baseline: Option<&Value>,
                 req: &RunRequest, depth: u32) -> Result<Value, ApiError> {
    if depth > 8 { return Err(ApiError::validation("check dependency depth exceeded (cycle?)")); }
    let d = get_definition(e, id_or_slug)?;
    if d["lifecycle"].as_str() == Some("deprecated") {
        return Err(ApiError::validation("check definition deprecated"));
    }
    let def_id = d["id"].as_str().unwrap().to_string();
    let version = version.unwrap_or_else(|| d["currentVersion"].as_i64().unwrap_or(1));
    if req.published_only && !is_published(e, &def_id, version) {
        return Err(ApiError::validation("only published check versions may run in this context"));
    }
    let spec = get_spec(e, &def_id, version)?;
    validate_spec(&spec)?;
    let started = now_str();

    // Dependencies: each must pass, else this run is unknown.
    let mut dep_results = Vec::new();
    let mut dep_blocked: Option<String> = None;
    if let Some(deps) = spec["dependsOn"].as_array() {
        for dep in deps {
            let slug = dep.as_str().unwrap_or("");
            match run_check_depth(e, slug, None, override_target, baseline, req, depth + 1) {
                Ok(r) => {
                    let v = r["verdict"].as_str().unwrap_or("unknown").to_string();
                    dep_results.push(json!({"slug": slug, "verdict": v, "runId": r["id"]}));
                    if v != "pass" && dep_blocked.is_none() {
                        dep_blocked = Some(format!("dependency '{slug}' verdict {v}"));
                    }
                }
                Err(err) => {
                    dep_results.push(json!({"slug": slug, "verdict": "unknown", "error": err.message}));
                    if dep_blocked.is_none() { dep_blocked = Some(format!("dependency '{slug}' could not run")); }
                }
            }
        }
    }

    let provider = spec["observation"]["provider"].as_str().unwrap_or("inventory");
    let field = spec["observation"]["field"].as_str().unwrap_or("");
    let op = spec["assertion"]["operator"].as_str().unwrap_or("equals");
    let expected = spec["assertion"].get("expected");
    let freshness = spec["freshnessSeconds"].as_i64().unwrap_or(0);
    let fail_fast = spec["concurrency"]["failFast"].as_bool().unwrap_or(false);
    let targets = resolve_targets(e, &spec, override_target)?;
    let now = chrono::Utc::now();

    let mut results = Vec::new();
    if let Some(reason) = &dep_blocked {
        results.push(json!({"target": Value::Null, "verdict": "unknown", "reason": reason}));
    } else if provider != "inventory" {
        // Honest: command/script providers are abstraction points;
        // no device execution path wired in this slice.
        for t in &targets {
            results.push(json!({"targetId": t["id"], "targetName": t["name"], "verdict": "unknown",
                "reason": format!("observation provider '{provider}' not wired in this slice; no fake pass"),
                "observedAt": Value::Null, "actual": Value::Null}));
        }
        if targets.is_empty() {
            results.push(json!({"target": Value::Null, "verdict": "unknown", "reason": "no targets matched selector"}));
        }
    } else if targets.is_empty() {
        results.push(json!({"target": Value::Null, "verdict": "unknown", "reason": "no targets matched selector"}));
    } else {
        for t in &targets {
            let observed_at = t["observed"]["lastSeenAt"].as_str()
                .unwrap_or_else(|| t["updatedAt"].as_str().unwrap_or("")).to_string();
            let actual = field_value(t, field);
            let (verdict, reason) = if freshness > 0 {
                match parse_time(&observed_at) {
                    Some(ts) if (now - ts).num_seconds() > freshness =>
                        ("unknown", format!("stale observation: {}s old > freshness {}s", (now-ts).num_seconds(), freshness)),
                    Some(_) => (evaluate(actual.as_ref(), op,
                        if op == "matchesBaseline" { baseline } else { expected }), String::new()),
                    None => ("unknown", "observation timestamp unparseable; freshness cannot be proven".to_string()),
                }
            } else if op == "matchesBaseline" && baseline.is_none() {
                ("unknown", "matchesBaseline needs a baseline value (pre-check snapshot)".to_string())
            } else {
                (evaluate(actual.as_ref(), op,
                    if op == "matchesBaseline" { baseline } else { expected }), String::new())
            };
            results.push(json!({"targetId": t["id"], "targetName": t["name"], "site": t["site"],
                "verdict": verdict, "reason": reason, "actual": actual,
                "expected": if op=="matchesBaseline" { baseline.cloned().unwrap_or(Value::Null) } else { expected.cloned().unwrap_or(Value::Null) },
                "field": field, "observedAt": observed_at, "source": provider}));
            if fail_fast && verdict == "fail" { break; }
        }
    }

    let verdict = if results.iter().any(|r| r["verdict"] == "fail") { "fail" }
        else if results.iter().any(|r| r["verdict"] == "unknown") || results.is_empty() { "unknown" }
        else { "pass" };
    let id = uuid::Uuid::new_v4().to_string();
    let finished = now_str();
    let alert = verdict == "fail";
    e.conn.execute("INSERT INTO assurance_runs(id,definition_id,version,verdict,origin,actor,results_json,dependencies_json,started_at,finished_at,alert) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![id, def_id, version, verdict, req.origin, req.actor.username,
            Value::Array(results.clone()).to_string(), Value::Array(dep_results.clone()).to_string(),
            started, finished, alert as i64])?;
    let git_pin = crate::git::consumer_pin_json(e, "check", &def_id, Some(version));
    let _ = e.audit(&req.actor.username, "assurance.run", &id,
        if verdict == "pass" { "success" } else { "failure" },
        &format!("{} v{} verdict={} origin={}{}", d["slug"].as_str().unwrap_or(""), version, verdict, req.origin,
            git_pin.as_ref().map(|pin| format!(" pinnedCommit={}", &pin["pinnedCommit"].as_str().unwrap_or_default()[..12.min(pin["pinnedCommit"].as_str().unwrap_or_default().len())])).unwrap_or_default()));
    let mut out = json!({"id": id, "definitionId": def_id, "slug": d["slug"], "version": version,
        "verdict": verdict, "origin": req.origin, "actor": req.actor.username,
        "results": results, "dependencies": dep_results, "alert": alert,
        "severity": spec["severity"].clone(), "phase": spec["phase"].clone(),
        "startedAt": started, "finishedAt": finished});
    if let Some(pin) = git_pin {
        out["pinnedCommit"] = pin["pinnedCommit"].clone();
        out["gitPin"] = pin;
    }
    Ok(out)
}

fn run_rpc(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "assurance.run", Some(PERM_RUN))?;
    // Inventory provider reads observed state: also require cmdb read.
    if !ctx.has(crate::itsm::PERM_CMDB_READ) && !ctx.has(PERM_ADMIN) {
        return Err(ApiError::denied("assurance.run also requires itsm.cmdb:read (observed state)"));
    }
    run_check(e, &req(p, "id")?, p.get("version").and_then(|v| v.as_i64()),
        p.get("target"), p.get("baseline"),
        &RunRequest { actor: &ctx, origin: p.get("origin").and_then(|v| v.as_str()).unwrap_or("adhoc"),
                      published_only: false })
}

fn run_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "assurance.run.list", Some(PERM_READ))?;
    let limit = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50).clamp(1, 500);
    let def_filter = s(p, "definitionId").unwrap_or_default();
    let mut st = e.conn.prepare(
        "SELECT r.id,r.definition_id,d.slug,r.version,r.verdict,r.origin,r.actor,r.results_json,r.dependencies_json,r.started_at,r.finished_at,r.alert \
         FROM assurance_runs r JOIN assurance_definitions d ON d.id=r.definition_id \
         WHERE (?1='' OR r.definition_id=?1 OR d.slug=?1) ORDER BY r.started_at DESC LIMIT ?2")?;
    let items: Vec<Value> = st.query_map(params![def_filter, limit], |r| Ok(json!({
        "id": r.get::<_,String>(0)?, "definitionId": r.get::<_,String>(1)?, "slug": r.get::<_,String>(2)?,
        "version": r.get::<_,i64>(3)?, "verdict": r.get::<_,String>(4)?, "origin": r.get::<_,String>(5)?,
        "actor": r.get::<_,String>(6)?,
        "results": serde_json::from_str::<Value>(&r.get::<_,String>(7)?).unwrap_or(json!([])),
        "dependencies": serde_json::from_str::<Value>(&r.get::<_,String>(8)?).unwrap_or(json!([])),
        "startedAt": r.get::<_,String>(9)?, "finishedAt": r.get::<_,String>(10)?,
        "alert": r.get::<_,i64>(11)? != 0 })))? .collect::<Result<_,_>>()?;
    // Trend/drift summary over returned history.
    let (mut pass, mut fail, mut unknown) = (0, 0, 0);
    for i in &items { match i["verdict"].as_str() { Some("pass")=>pass+=1, Some("fail")=>fail+=1, _=>unknown+=1 } }
    Ok(json!({"items": items, "trend": {"pass": pass, "fail": fail, "unknown": unknown,
        "drift": fail > 0, "note": "drift = scheduled/adhoc evaluations failing against intent"}}))
}

fn schedule_create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "assurance.schedule.create", Some(PERM_RUN))?;
    let d = get_definition(e, &req(p, "definitionId")?)?;
    let interval = p.get("intervalSeconds").and_then(|v| v.as_i64()).unwrap_or(900);
    if !(60..=604800).contains(&interval) {
        return Err(ApiError::validation("intervalSeconds must be 60..=604800"));
    }
    let id = uuid::Uuid::new_v4().to_string(); let t = now_str();
    let next = (chrono::Utc::now() + chrono::Duration::seconds(interval))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    e.conn.execute("INSERT INTO assurance_schedules(id,definition_id,version,interval_seconds,next_due_at,enabled,maintenance_until,alert_on_fail,created_by,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,1,?6,?7,?8,?9,?9)",
        params![id, d["id"].as_str().unwrap(), p.get("version").and_then(|v| v.as_i64()).unwrap_or_else(|| d["currentVersion"].as_i64().unwrap_or(1)),
            interval, next, s(p,"maintenanceUntil"),
            p.get("alertOnFail").and_then(|v| v.as_bool()).unwrap_or(true) as i64, ctx.username, t])?;
    let _ = e.audit(&ctx.username, "assurance.schedule.create", &id, "success", d["slug"].as_str().unwrap_or(""));
    schedule_list(e, p)
}

fn schedule_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "assurance.schedule.list", Some(PERM_READ))?;
    let mut st = e.conn.prepare(
        "SELECT s.id,s.definition_id,d.slug,s.version,s.interval_seconds,s.next_due_at,s.enabled,s.maintenance_until,s.alert_on_fail,s.last_run_id,s.created_by \
         FROM assurance_schedules s JOIN assurance_definitions d ON d.id=s.definition_id ORDER BY s.next_due_at LIMIT 500")?;
    let items: Vec<Value> = st.query_map([], |r| Ok(json!({
        "id": r.get::<_,String>(0)?, "definitionId": r.get::<_,String>(1)?, "slug": r.get::<_,String>(2)?,
        "version": r.get::<_,i64>(3)?, "intervalSeconds": r.get::<_,i64>(4)?, "nextDueAt": r.get::<_,String>(5)?,
        "enabled": r.get::<_,i64>(6)? != 0, "maintenanceUntil": r.get::<_,Option<String>>(7)?,
        "alertOnFail": r.get::<_,i64>(8)? != 0, "lastRunId": r.get::<_,Option<String>>(9)?,
        "createdBy": r.get::<_,String>(10)? })))? .collect::<Result<_,_>>()?;
    Ok(json!({"items": items}))
}

fn schedule_update(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "assurance.schedule.update", Some(PERM_RUN))?;
    let id = req(p, "id")?;
    let n = e.conn.execute("UPDATE assurance_schedules SET enabled=COALESCE(?2,enabled),maintenance_until=?3,updated_at=?4 WHERE id=?1",
        params![id, p.get("enabled").and_then(|v| v.as_bool()).map(|b| b as i64),
            s(p,"maintenanceUntil"), now_str()])?;
    if n == 0 { return Err(ApiError::validation("schedule not found")); }
    let _ = e.audit(&ctx.username, "assurance.schedule.update", &id, "success", "");
    schedule_list(e, p)
}

/// Run due schedules (maintenance-suppressed ones are skipped with
/// next_due advanced, never silently passed). Called by RPC and
/// available for engine tick wiring.
pub fn schedule_sweep(e: &Engine, actor: &SessionCtx) -> Result<Value, ApiError> {
    let now = chrono::Utc::now();
    let mut st = e.conn.prepare(
        "SELECT id,definition_id,version,interval_seconds,next_due_at,maintenance_until FROM assurance_schedules WHERE enabled=1 ORDER BY next_due_at LIMIT 100")?;
    let due: Vec<(String,String,i64,i64,String,Option<String>)> = st.query_map([], |r| Ok((
        r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?
        .collect::<Result<_,_>>()?;
    drop(st);
    let mut ran = Vec::new(); let mut suppressed = Vec::new();
    for (id, def_id, version, interval, next_due, maintenance) in due {
        if parse_time(&next_due).is_none_or(|t| t > now) { continue; }
        let next = (now + chrono::Duration::seconds(interval))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        if maintenance.as_deref().and_then(parse_time).is_some_and(|t| t > now) {
            e.conn.execute("UPDATE assurance_schedules SET next_due_at=?2,updated_at=?3 WHERE id=?1",
                params![id, next, now_str()])?;
            suppressed.push(json!({"scheduleId": id, "reason": "maintenance window"}));
            continue;
        }
        let run = run_check(e, &def_id, Some(version), None, None,
            &RunRequest { actor, origin: "scheduled", published_only: true });
        match run {
            Ok(r) => {
                e.conn.execute("UPDATE assurance_schedules SET next_due_at=?2,last_run_id=?3,updated_at=?4 WHERE id=?1",
                    params![id, next, r["id"].as_str().unwrap_or(""), now_str()])?;
                ran.push(r);
            }
            Err(err) => {
                e.conn.execute("UPDATE assurance_schedules SET next_due_at=?2,updated_at=?3 WHERE id=?1",
                    params![id, next, now_str()])?;
                ran.push(json!({"scheduleId": id, "verdict": "unknown", "error": err.message}));
            }
        }
    }
    Ok(json!({"ran": ran, "suppressed": suppressed}))
}

fn export(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "assurance.definition.export", Some(PERM_READ))?;
    let items = list(e, p)?["items"].as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for d in items {
        let full = get_one(e, &json!({"sessionId": p.get("sessionId"), "id": d["id"]}))?;
        out.push(json!({"slug": full["slug"], "name": full["name"], "intent": full["intent"],
            "version": full["currentVersion"], "spec": full["versions"][0]["spec"]}));
    }
    Ok(json!({"format": "molecule-assurance/1", "definitions": out}))
}

fn import(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "assurance.definition.import", Some(PERM_AUTHOR))?;
    let defs = p.get("definitions").and_then(|v| v.as_array())
        .ok_or_else(|| ApiError::validation("definitions array required"))?;
    if defs.len() > 100 { return Err(ApiError::validation("max 100 definitions per import")); }
    let mut created = Vec::new(); let mut errors = Vec::new();
    for d in defs {
        let mut reqv = d.clone();
        reqv["sessionId"] = p.get("sessionId").cloned().unwrap_or(Value::Null);
        match create(e, &reqv) {
            Ok(v) => created.push(v["slug"].clone()),
            Err(err) => errors.push(json!({"slug": d["slug"], "error": err.message})),
        }
    }
    Ok(json!({"created": created, "errors": errors}))
}

pub fn dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "assurance.definition.create" => create(e, p),
        "assurance.definition.get" => get_one(e, p),
        "assurance.definition.list" => list(e, p),
        "assurance.definition.update" => update(e, p),
        "assurance.definition.publish" => publish(e, p),
        "assurance.definition.deprecate" => deprecate(e, p),
        "assurance.definition.export" => export(e, p),
        "assurance.definition.import" => import(e, p),
        "assurance.run" => run_rpc(e, p),
        "assurance.run.list" => run_list(e, p),
        "assurance.schedule.create" => schedule_create(e, p),
        "assurance.schedule.list" => schedule_list(e, p),
        "assurance.schedule.update" => schedule_update(e, p),
        "assurance.schedule.sweep" => {
            let ctx = e.require_session(p, method, Some(PERM_RUN))?;
            schedule_sweep(e, &ctx)
        }
        _ => Err(ApiError::validation("unknown assurance method")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn evaluate_ops() {
        assert_eq!(evaluate(Some(&json!("up")), "equals", Some(&json!("up"))), "pass");
        assert_eq!(evaluate(Some(&json!("down")), "equals", Some(&json!("up"))), "fail");
        assert_eq!(evaluate(None, "equals", Some(&json!("up"))), "unknown");
        assert_eq!(evaluate(Some(&json!(5)), "gte", Some(&json!(3))), "pass");
        assert_eq!(evaluate(Some(&json!("x")), "gte", Some(&json!(3))), "unknown");
        assert_eq!(evaluate(None, "absent", None), "pass");
    }
    #[test]
    fn spec_validation() {
        assert!(validate_spec(&json!({"target":{"selector":"group","value":"core"},
            "observation":{"type":"bgp.peer.state","provider":"inventory","field":"observed.status"},
            "assertion":{"operator":"equals","expected":"up"}})).is_ok());
        assert!(validate_spec(&json!({"target":{"selector":"nope"}})).is_err());
    }
}
