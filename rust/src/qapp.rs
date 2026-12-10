//! Qapp v1 (issue #31): pure Python analysis actions.
//!
//! A Qapp is a versioned, immutable-when-published Python function
//! `run(ctx, input) -> dict`. The engine freezes the input (caller
//! input validated against the declared schema, plus an
//! engine-built, deny-by-default inventory projection when the
//! version declares inventory reads), then executes the source in a
//! short-lived Python subprocess inside a real Linux sandbox:
//! user + mount + network + IPC + UTS namespaces, private mounts,
//! every top-level directory except the system runtime masked with
//! a fresh tmpfs, `/usr` bind-remounted read-only, rlimits
//! (CPU/memory/file-size/open-files/processes/core), scrubbed
//! environment, fresh tmpfs cwd, process-group kill on timeout or
//! output overflow. If any sandbox step fails the run is refused
//! (`QAPP_SANDBOX_UNAVAILABLE`) — a Qapp NEVER runs unsandboxed.
//!
//! Propose-only: the strongest output is data, optionally a
//! validated proposed-change-set envelope. There is no Qapp write
//! path (no RPC callback, no DB handle, no network, no filesystem
//! state, no credentials); `$secretRef` in Qapp input is refused.
//! Studio simulation never executes Python (catalogue
//! `simulation.supported: false`).

use crate::engine::{now_str, Engine, SessionCtx};
use crate::error::ApiError;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

pub const PERM_QAPP_READ: &str = "qapp:read";
pub const PERM_QAPP_AUTHOR: &str = "qapp:author";
pub const PERM_QAPP_RUN: &str = "qapp:run";
pub const PERM_QAPP_ADMIN: &str = "qapp:admin";

pub const MAX_SOURCE_BYTES: usize = 256 * 1024;
pub const MAX_INPUT_BYTES: usize = 256 * 1024;
pub const MAX_OUTPUT_BYTES: usize = 256 * 1024;
pub const MAX_STDERR_BYTES: usize = 16 * 1024;
pub const DEFAULT_TIMEOUT_SECS: i64 = 30;
pub const MAX_TIMEOUT_SECS: i64 = 300;

/// Inventory fields a Qapp version may declare. Deny-by-default:
/// anything not listed here (or `observed.<allowlisted>` /
/// `declared.<key>`) is refused at definition save, and only the
/// declared fields are projected into the frozen snapshot.
pub const INVENTORY_BASE_FIELDS: &[&str] =
    &["id", "kind", "name", "site", "createdAt", "updatedAt"];

fn s(p: &Value, k: &str) -> Option<String> {
    p.get(k).and_then(|v| v.as_str()).map(|x| x.to_string())
}
fn req(p: &Value, k: &str) -> Result<String, ApiError> {
    s(p, k)
        .filter(|x| !x.trim().is_empty())
        .ok_or_else(|| ApiError::validation(format!("{k} required")))
}
fn hash_json(v: &Value) -> String {
    crate::crypto::sha256_hex(&v.to_string())
}

/// True when any object key in the value is `$secretRef` (Qapps
/// never receive secrets, bound or otherwise).
pub fn contains_secret_ref(v: &Value) -> bool {
    match v {
        Value::Object(o) => {
            o.contains_key("$secretRef") || o.values().any(contains_secret_ref)
        }
        Value::Array(a) => a.iter().any(contains_secret_ref),
        _ => false,
    }
}

pub(crate) fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 64
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && slug.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
}

fn validate_inventory_field(field: &str) -> Result<(), ApiError> {
    if INVENTORY_BASE_FIELDS.contains(&field) {
        return Ok(());
    }
    if let Some(rest) = field.strip_prefix("observed.") {
        if crate::inventory::OBSERVED_ALLOWLIST.contains(&rest) {
            return Ok(());
        }
        return Err(ApiError::validation(format!(
            "inventory field '{field}' is not allowlisted (observed fields: {})",
            crate::inventory::OBSERVED_ALLOWLIST.join(", ")
        )));
    }
    if let Some(rest) = field.strip_prefix("declared.") {
        if !rest.is_empty()
            && rest.len() <= 64
            && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Ok(());
        }
        return Err(ApiError::validation(format!(
            "inventory field '{field}' has an invalid declared key"
        )));
    }
    Err(ApiError::validation(format!(
        "inventory field '{field}' is not allowlisted (deny-by-default; allowed: {}, observed.<field>, declared.<key>)",
        INVENTORY_BASE_FIELDS.join(", ")
    )))
}

fn validate_inventory_reads(reads: &Value) -> Result<(), ApiError> {
    let arr = reads
        .as_array()
        .ok_or_else(|| ApiError::validation("inventoryReads must be an array"))?;
    if arr.len() > 4 {
        return Err(ApiError::validation("inventoryReads: at most 4 reads"));
    }
    for read in arr {
        let obj = read
            .as_object()
            .ok_or_else(|| ApiError::validation("inventoryReads entries must be objects"))?;
        for k in obj.keys() {
            if !matches!(k.as_str(), "kind" | "fields" | "limit") {
                return Err(ApiError::validation(format!(
                    "inventoryReads entry key '{k}' is not allowed (kind/fields/limit only)"
                )));
            }
        }
        let fields = obj
            .get("fields")
            .and_then(|v| v.as_array())
            .ok_or_else(|| ApiError::validation("inventoryReads entry needs a fields array"))?;
        if fields.is_empty() || fields.len() > 32 {
            return Err(ApiError::validation(
                "inventoryReads fields must name 1-32 allowlisted fields",
            ));
        }
        for f in fields {
            let f = f
                .as_str()
                .ok_or_else(|| ApiError::validation("inventoryReads fields must be strings"))?;
            validate_inventory_field(f)?;
        }
        if let Some(limit) = obj.get("limit") {
            if limit.as_i64().is_none_or(|v| !(1..=1000).contains(&v)) {
                return Err(ApiError::validation(
                    "inventoryReads limit must be an integer 1-1000",
                ));
            }
        }
        if let Some(kind) = obj.get("kind") {
            if kind.as_str().is_none_or(|v| v.trim().is_empty() || v.len() > 64) {
                return Err(ApiError::validation(
                    "inventoryReads kind must be a non-empty string",
                ));
            }
        }
    }
    Ok(())
}

pub(crate) struct VersionInput {
    pub(crate) source: String,
    pub(crate) input_schema: Value,
    pub(crate) output_schema: Value,
    pub(crate) inventory_reads: Value,
    pub(crate) output_kind: String,
    pub(crate) timeout_seconds: i64,
}

pub(crate) fn parse_version_input(p: &Value, base: Option<&VersionInput>) -> Result<VersionInput, ApiError> {
    let source = match s(p, "source") {
        Some(v) => v,
        None => base
            .map(|b| b.source.clone())
            .ok_or_else(|| ApiError::validation("source required"))?,
    };
    if source.trim().is_empty() || source.len() > MAX_SOURCE_BYTES {
        return Err(ApiError::validation(format!(
            "source must be 1-{MAX_SOURCE_BYTES} bytes"
        )));
    }
    let input_schema = p
        .get("inputSchema")
        .cloned()
        .or_else(|| base.map(|b| b.input_schema.clone()))
        .unwrap_or_else(|| json!({"type": "object"}));
    let output_schema = p
        .get("outputSchema")
        .cloned()
        .or_else(|| base.map(|b| b.output_schema.clone()))
        .unwrap_or_else(|| json!({"type": "object"}));
    for (name, schema) in [("inputSchema", &input_schema), ("outputSchema", &output_schema)] {
        if !schema.is_object() {
            return Err(ApiError::validation(format!("{name} must be a JSON object")));
        }
        // The schema itself must be in the supported subset: an
        // unsupported type keyword fails validation of any value,
        // so probe it now rather than at run time.
        if let Some(t) = schema.get("type").and_then(|v| v.as_str()) {
            if !matches!(t, "object" | "array" | "string" | "number" | "integer" | "boolean") {
                return Err(ApiError::validation(format!(
                    "{name} type '{t}' is not in the supported schema subset"
                )));
            }
        }
    }
    let inventory_reads = p
        .get("inventoryReads")
        .cloned()
        .or_else(|| base.map(|b| b.inventory_reads.clone()))
        .unwrap_or_else(|| json!([]));
    validate_inventory_reads(&inventory_reads)?;
    let output_kind = s(p, "outputKind")
        .or_else(|| base.map(|b| b.output_kind.clone()))
        .unwrap_or_else(|| "analysis".to_string());
    if !matches!(output_kind.as_str(), "analysis" | "proposedChangeSet") {
        return Err(ApiError::validation(
            "outputKind must be 'analysis' or 'proposedChangeSet'",
        ));
    }
    let timeout_seconds = p
        .get("timeoutSeconds")
        .and_then(|v| v.as_i64())
        .or_else(|| base.map(|b| b.timeout_seconds))
        .unwrap_or(DEFAULT_TIMEOUT_SECS);
    if !(1..=MAX_TIMEOUT_SECS).contains(&timeout_seconds) {
        return Err(ApiError::validation(format!(
            "timeoutSeconds must be 1-{MAX_TIMEOUT_SECS}"
        )));
    }
    Ok(VersionInput {
        source,
        input_schema,
        output_schema,
        inventory_reads,
        output_kind,
        timeout_seconds,
    })
}

fn definition_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "slug": r.get::<_, String>(1)?,
        "name": r.get::<_, String>(2)?,
        "description": r.get::<_, String>(3)?,
        "owner": r.get::<_, String>(4)?,
        "lifecycle": r.get::<_, String>(5)?,
        "currentVersion": r.get::<_, i64>(6)?,
        "createdAt": r.get::<_, String>(7)?,
        "updatedAt": r.get::<_, String>(8)?,
    }))
}
const DEF_COLS: &str =
    "id,slug,name,description,owner,lifecycle,current_version,created_at,updated_at";

pub(crate) fn load_definition(e: &Engine, id_or_slug: &str) -> Result<Value, ApiError> {
    e.conn
        .query_row(
            &format!("SELECT {DEF_COLS} FROM qapp_definitions WHERE id=?1 OR slug=?1"),
            params![id_or_slug],
            definition_row,
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation("qapp definition not found"))
}

fn version_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "definitionId": r.get::<_, String>(0)?,
        "version": r.get::<_, i64>(1)?,
        "source": r.get::<_, String>(2)?,
        "sourceSha256": r.get::<_, String>(3)?,
        "inputSchema": serde_json::from_str::<Value>(&r.get::<_, String>(4)?).unwrap_or(json!({})),
        "outputSchema": serde_json::from_str::<Value>(&r.get::<_, String>(5)?).unwrap_or(json!({})),
        "inventoryReads": serde_json::from_str::<Value>(&r.get::<_, String>(6)?).unwrap_or(json!([])),
        "outputKind": r.get::<_, String>(7)?,
        "timeoutSeconds": r.get::<_, i64>(8)?,
        "author": r.get::<_, String>(9)?,
        "publishedAt": r.get::<_, Option<String>>(10)?,
        "changeNote": r.get::<_, String>(11)?,
        "createdAt": r.get::<_, String>(12)?,
    }))
}
const VER_COLS: &str = "definition_id,version,source_text,source_sha256,input_schema_json,output_schema_json,inventory_reads_json,output_kind,timeout_seconds,author,published_at,change_note,created_at";

pub(crate) fn load_version(e: &Engine, definition_id: &str, version: i64) -> Result<Value, ApiError> {
    e.conn
        .query_row(
            &format!("SELECT {VER_COLS} FROM qapp_definition_versions WHERE definition_id=?1 AND version=?2"),
            params![definition_id, version],
            version_row,
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation("qapp version not found"))
}

pub(crate) fn insert_version(
    e: &Engine,
    definition_id: &str,
    version: i64,
    v: &VersionInput,
    author: &str,
    change_note: &str,
) -> Result<(), ApiError> {
    e.conn.execute(
        "INSERT INTO qapp_definition_versions(definition_id,version,source_text,source_sha256,input_schema_json,output_schema_json,inventory_reads_json,output_kind,timeout_seconds,author,published_at,change_note,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,NULL,?11,?12)",
        params![
            definition_id,
            version,
            v.source,
            crate::crypto::sha256_hex(&v.source),
            v.input_schema.to_string(),
            v.output_schema.to_string(),
            v.inventory_reads.to_string(),
            v.output_kind,
            v.timeout_seconds,
            author,
            change_note,
            now_str()
        ],
    )?;
    Ok(())
}

pub fn definition_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "qapp.definition.list", Some(PERM_QAPP_READ))?;
    let mut st = e.conn.prepare(&format!(
        "SELECT {DEF_COLS} FROM qapp_definitions ORDER BY slug LIMIT 200"
    ))?;
    let items: Vec<Value> = st.query_map([], definition_row)?.collect::<Result<_, _>>()?;
    Ok(json!({"items": items, "total": items.len()}))
}

pub fn definition_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "qapp.definition.get", Some(PERM_QAPP_READ))?;
    let def = load_definition(e, &req(p, "id")?)?;
    let def_id = def["id"].as_str().unwrap_or_default().to_string();
    let mut st = e.conn.prepare(&format!(
        "SELECT {VER_COLS} FROM qapp_definition_versions WHERE definition_id=?1 ORDER BY version DESC LIMIT 100"
    ))?;
    let versions: Vec<Value> = st
        .query_map(params![def_id], version_row)?
        .collect::<Result<_, _>>()?;
    let mut out = def;
    out["versions"] = json!(versions);
    Ok(out)
}

pub fn definition_create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "qapp.definition.create", Some(PERM_QAPP_AUTHOR))?;
    let slug = req(p, "slug")?;
    if !valid_slug(&slug) {
        return Err(ApiError::validation(
            "slug must start with a letter and contain only lowercase letters, digits, '-' or '_' (max 64)",
        ));
    }
    let name = req(p, "name")?;
    let description = s(p, "description").unwrap_or_default();
    let v = parse_version_input(p, None)?;
    let id = uuid::Uuid::new_v4().to_string();
    let t = now_str();
    crate::itsm::in_tx(e, |e| {
        e.conn
            .execute(
                "INSERT INTO qapp_definitions(id,slug,name,description,owner,lifecycle,current_version,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,'draft',1,?6,?6)",
                params![id, slug, name, description, ctx.username, t],
            )
            .map_err(|err| {
                if err.to_string().contains("UNIQUE") {
                    ApiError::conflict("a qapp with this slug already exists")
                } else {
                    ApiError::from(err)
                }
            })?;
        insert_version(e, &id, 1, &v, &ctx.username, &s(p, "changeNote").unwrap_or_default())?;
        e.audit(&ctx.username, "qapp.definition.create", &id, "ok", &slug)?;
        Ok(())
    })?;
    definition_get(e, &json!({"sessionId": p["sessionId"], "id": id}))
}

pub fn definition_update(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "qapp.definition.update", Some(PERM_QAPP_AUTHOR))?;
    let def = load_definition(e, &req(p, "id")?)?;
    if def["owner"].as_str() != Some(ctx.username.as_str()) && !ctx.has(PERM_QAPP_ADMIN) {
        return Err(ApiError::denied(
            "only the qapp owner or a qapp:admin holder may edit this definition",
        ));
    }
    let def_id = def["id"].as_str().unwrap_or_default().to_string();
    let current = def["currentVersion"].as_i64().unwrap_or(1);
    let cur = load_version(e, &def_id, current)?;
    let base = VersionInput {
        source: cur["source"].as_str().unwrap_or_default().to_string(),
        input_schema: cur["inputSchema"].clone(),
        output_schema: cur["outputSchema"].clone(),
        inventory_reads: cur["inventoryReads"].clone(),
        output_kind: cur["outputKind"].as_str().unwrap_or("analysis").to_string(),
        timeout_seconds: cur["timeoutSeconds"].as_i64().unwrap_or(DEFAULT_TIMEOUT_SECS),
    };
    let v = parse_version_input(p, Some(&base))?;
    let name = s(p, "name").unwrap_or_else(|| def["name"].as_str().unwrap_or_default().to_string());
    let description = s(p, "description")
        .unwrap_or_else(|| def["description"].as_str().unwrap_or_default().to_string());
    let change_note = s(p, "changeNote").unwrap_or_default();
    // Published versions are immutable: editing one mints a new
    // draft version; editing a draft updates it in place.
    let is_draft = cur["publishedAt"].is_null();
    crate::itsm::in_tx(e, |e| {
        if is_draft {
            e.conn.execute(
                "UPDATE qapp_definition_versions SET source_text=?3,source_sha256=?4,input_schema_json=?5,output_schema_json=?6,inventory_reads_json=?7,output_kind=?8,timeout_seconds=?9,author=?10,change_note=?11 WHERE definition_id=?1 AND version=?2 AND published_at IS NULL",
                params![def_id, current, v.source, crate::crypto::sha256_hex(&v.source), v.input_schema.to_string(), v.output_schema.to_string(), v.inventory_reads.to_string(), v.output_kind, v.timeout_seconds, ctx.username, change_note],
            )?;
            e.conn.execute(
                "UPDATE qapp_definitions SET name=?2,description=?3,updated_at=?4 WHERE id=?1",
                params![def_id, name, description, now_str()],
            )?;
        } else {
            let next = current + 1;
            insert_version(e, &def_id, next, &v, &ctx.username, &change_note)?;
            e.conn.execute(
                "UPDATE qapp_definitions SET name=?2,description=?3,lifecycle='draft',current_version=?4,updated_at=?5 WHERE id=?1",
                params![def_id, name, description, next, now_str()],
            )?;
        }
        e.audit(&ctx.username, "qapp.definition.update", &def_id, "ok", "")?;
        Ok(())
    })?;
    definition_get(e, &json!({"sessionId": p["sessionId"], "id": def_id}))
}

pub fn definition_publish(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "qapp.definition.publish", Some(PERM_QAPP_AUTHOR))?;
    let def = load_definition(e, &req(p, "id")?)?;
    if def["owner"].as_str() != Some(ctx.username.as_str()) && !ctx.has(PERM_QAPP_ADMIN) {
        return Err(ApiError::denied(
            "only the qapp owner or a qapp:admin holder may publish this definition",
        ));
    }
    let def_id = def["id"].as_str().unwrap_or_default().to_string();
    let version = p
        .get("version")
        .and_then(|v| v.as_i64())
        .unwrap_or_else(|| def["currentVersion"].as_i64().unwrap_or(1));
    let ver = load_version(e, &def_id, version)?;
    if !ver["publishedAt"].is_null() {
        return Err(ApiError::conflict("this qapp version is already published and immutable"));
    }
    let t = now_str();
    // S3: if this version was exported to git, surface its pin.
    // Export is explicit and never blocks publish; no pin = no field.
    let git_pin = crate::git::consumer_pin_json(e, "script", &def_id, Some(version));
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE qapp_definition_versions SET published_at=?3 WHERE definition_id=?1 AND version=?2 AND published_at IS NULL",
            params![def_id, version, t],
        )?;
        e.conn.execute(
            "UPDATE qapp_definitions SET lifecycle='published',updated_at=?2 WHERE id=?1",
            params![def_id, t],
        )?;
        e.audit(&ctx.username, "qapp.definition.publish", &def_id, "ok",
            &match &git_pin {
                Some(pin) => format!("v{version} pinnedCommit={}", &pin["pinnedCommit"].as_str().unwrap_or_default()[..12.min(pin["pinnedCommit"].as_str().unwrap_or_default().len())]),
                None => format!("v{version}"),
            })?;
        crate::events::emit_aaa(
            e,
            "molecule.qapp.definition_published",
            "qapp",
            &def_id,
            &ctx,
            json!({"definitionId": def_id, "version": version, "sourceSha256": ver["sourceSha256"]}),
        )?;
        Ok(())
    })?;
    let mut out = definition_get(e, &json!({"sessionId": p["sessionId"], "id": def_id}))?;
    if let Some(pin) = git_pin {
        out["pinnedCommit"] = pin["pinnedCommit"].clone();
        out["gitPin"] = pin;
    }
    Ok(out)
}

pub fn definition_deprecate(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "qapp.definition.deprecate", Some(PERM_QAPP_ADMIN))?;
    let def = load_definition(e, &req(p, "id")?)?;
    let def_id = def["id"].as_str().unwrap_or_default().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE qapp_definitions SET lifecycle='deprecated',updated_at=?2 WHERE id=?1",
            params![def_id, now_str()],
        )?;
        e.audit(&ctx.username, "qapp.definition.deprecate", &def_id, "ok", "")?;
        Ok(())
    })?;
    definition_get(e, &json!({"sessionId": p["sessionId"], "id": def_id}))
}

pub fn schema_describe(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "qapp.schema.describe", Some(PERM_QAPP_READ))?;
    Ok(json!({
        "contract": "def run(ctx, input) -> dict  # ctx: {runId, qappId, slug, version, asOf, actor}; input.inventory holds the frozen projection when inventoryReads are declared",
        "outputKinds": ["analysis", "proposedChangeSet"],
        "proposedChangeSet": {"operations": [{"targetId": "inventory item id (optional)", "field": "declared.<key>|site|name", "current": "optional", "proposed": "any JSON", "reason": "string"}]},
        "inventoryBaseFields": INVENTORY_BASE_FIELDS,
        "inventoryObservedFields": crate::inventory::OBSERVED_ALLOWLIST,
        "caps": {"sourceBytes": MAX_SOURCE_BYTES, "inputBytes": MAX_INPUT_BYTES, "outputBytes": MAX_OUTPUT_BYTES, "timeoutSecondsDefault": DEFAULT_TIMEOUT_SECS, "timeoutSecondsMax": MAX_TIMEOUT_SECS},
        "sandbox": "Linux user+mount+network+IPC+UTS namespaces, private mounts, top-level directories masked with tmpfs except the system runtime, /usr read-only, rlimits, scrubbed environment, fresh tmpfs cwd, process-group kill on timeout/overflow. Fail-closed: if the sandbox cannot be established the run is refused (QAPP_SANDBOX_UNAVAILABLE); a Script never runs unsandboxed.",
        "proposeOnly": "Output is data only. A proposed change set is validated and stored as run output; nothing is applied, approved, or written by a Script.",
        "secretRef": "Refused in Script input at save, dispatch and run.",
        "simulation": "Studio simulation never executes Python; qapp.run simulation is unsupported and labelled as such.",
    }))
}

// ---------------------------------------------------------------------------
// Frozen inventory projection (deny-by-default)
// ---------------------------------------------------------------------------

fn project_field(item: &Value, field: &str) -> Value {
    if let Some(rest) = field.strip_prefix("observed.") {
        return item["observed"].get(rest).cloned().unwrap_or(Value::Null);
    }
    if let Some(rest) = field.strip_prefix("declared.") {
        return item["declared"].get(rest).cloned().unwrap_or(Value::Null);
    }
    item.get(field).cloned().unwrap_or(Value::Null)
}

fn inventory_snapshot(e: &Engine, reads: &Value, as_of: &str) -> Result<Value, ApiError> {
    let mut out_reads = Vec::new();
    for read in reads.as_array().cloned().unwrap_or_default() {
        let fields: Vec<String> = read["fields"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|f| f.as_str().map(|x| x.to_string()))
            .collect();
        let limit = read.get("limit").and_then(|v| v.as_i64()).unwrap_or(200);
        let kind = read.get("kind").and_then(|v| v.as_str());
        let mut st = e.conn.prepare(
            "SELECT id,kind,name,site,declared_json,observed_json,created_at,updated_at FROM inventory_items WHERE (?1 IS NULL OR kind=?1) ORDER BY id LIMIT ?2",
        )?;
        let rows: Vec<Value> = st
            .query_map(params![kind, limit + 1], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?, "kind": r.get::<_, String>(1)?,
                    "name": r.get::<_, String>(2)?, "site": r.get::<_, Option<String>>(3)?,
                    "declared": serde_json::from_str::<Value>(&r.get::<_, String>(4)?).unwrap_or(json!({})),
                    "observed": crate::inventory::observed_allowlisted(&serde_json::from_str::<Value>(&r.get::<_, String>(5)?).unwrap_or(json!({}))),
                    "createdAt": r.get::<_, String>(6)?, "updatedAt": r.get::<_, String>(7)?,
                }))
            })?
            .collect::<Result<_, _>>()?;
        let truncated = rows.len() as i64 > limit;
        let items: Vec<Value> = rows
            .into_iter()
            .take(limit as usize)
            .map(|item| {
                let mut projected = serde_json::Map::new();
                for f in &fields {
                    projected.insert(f.clone(), project_field(&item, f));
                }
                Value::Object(projected)
            })
            .collect();
        out_reads.push(json!({
            "kind": kind, "fields": fields, "items": items,
            "count": items.len(), "truncated": truncated,
        }));
    }
    Ok(json!({
        "asOf": as_of,
        "schemaVersion": e.schema_version,
        "reads": out_reads,
    }))
}

// ---------------------------------------------------------------------------
// Sandboxed execution
// ---------------------------------------------------------------------------

const RUNNER: &str = r#"
import sys, json, traceback
def main():
    envelope = json.load(sys.stdin)
    source = envelope["source"]; ctx = envelope["ctx"]; inp = envelope["input"]
    namespace = {"__name__": "qapp", "__builtins__": __builtins__}
    real_stdout = sys.stdout
    sys.stdout = sys.stderr
    try:
        exec(compile(source, "<qapp>", "exec"), namespace)
        fn = namespace.get("run")
        if not callable(fn):
            raise TypeError("qapp source must define run(ctx, input)")
        output = fn(ctx, inp)
    except BaseException:
        traceback.print_exc(file=sys.stderr)
        sys.stdout = real_stdout
        json.dump({"ok": False, "error": "QAPP_RUNTIME_ERROR"}, real_stdout)
        return
    sys.stdout = real_stdout
    try:
        text = json.dumps({"ok": True, "output": output})
    except (TypeError, ValueError):
        json.dump({"ok": False, "error": "QAPP_OUTPUT_NOT_JSON"}, real_stdout)
        return
    real_stdout.write(text)
main()
"#;

fn resolve_python() -> Result<std::path::PathBuf, (String, String)> {
    let candidate = std::env::var("MOLECULE_QAPP_PYTHON")
        .unwrap_or_else(|_| "/usr/bin/python3".to_string());
    let path = std::path::PathBuf::from(&candidate);
    let canonical = path.canonicalize().map_err(|_| {
        (
            "QAPP_SANDBOX_UNAVAILABLE".to_string(),
            format!("python interpreter '{candidate}' not found; Script refused (never runs unsandboxed)"),
        )
    })?;
    // The sandbox masks everything except the system runtime, so
    // the interpreter must live under /usr to remain visible.
    if !canonical.starts_with("/usr/") {
        return Err((
            "QAPP_SANDBOX_UNAVAILABLE".to_string(),
            "python interpreter is outside /usr and would be masked by the sandbox; Script refused (never runs unsandboxed)".to_string(),
        ));
    }
    Ok(canonical)
}

#[cfg(unix)]
fn sandbox_pre_exec(timeout_secs: i64) -> impl FnMut() -> std::io::Result<()> {
    // Top-level directories to mask, enumerated in the parent.
    let mut mask: Vec<std::ffi::CString> = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if matches!(name.as_str(), "usr" | "lib" | "lib64" | "lib32" | "libx32" | "bin" | "sbin" | "dev" | "tmp") {
                continue;
            }
            if entry.path().is_dir() && !entry.path().is_symlink() {
                if let Ok(c) = std::ffi::CString::new(format!("/{name}")) {
                    mask.push(c);
                }
            }
        }
    }
    let uid = unsafe { libc::getuid() };
    let gid = unsafe { libc::getgid() };
    move || unsafe {
        let fail = |what: &str| {
            std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("qapp sandbox: {what} failed: {}", std::io::Error::last_os_error()),
            )
        };
        if libc::setsid() < 0 {
            return Err(fail("setsid"));
        }
        // User namespace first: grants mount capability inside.
        if libc::unshare(libc::CLONE_NEWUSER) != 0 {
            return Err(fail("unshare user namespace"));
        }
        std::fs::write("/proc/self/setgroups", "deny").map_err(|_| fail("setgroups deny"))?;
        std::fs::write("/proc/self/uid_map", format!("0 {uid} 1"))
            .map_err(|_| fail("uid_map"))?;
        std::fs::write("/proc/self/gid_map", format!("0 {gid} 1"))
            .map_err(|_| fail("gid_map"))?;
        if libc::setresgid(0, 0, 0) != 0 || libc::setresuid(0, 0, 0) != 0 {
            return Err(fail("setresuid/gid"));
        }
        if libc::unshare(libc::CLONE_NEWNS | libc::CLONE_NEWNET | libc::CLONE_NEWIPC | libc::CLONE_NEWUTS) != 0 {
            return Err(fail("unshare mount/net/ipc/uts namespaces"));
        }
        let root = std::ffi::CString::new("/").unwrap();
        if libc::mount(
            std::ptr::null(),
            root.as_ptr(),
            std::ptr::null(),
            libc::MS_REC | libc::MS_PRIVATE,
            std::ptr::null(),
        ) != 0
        {
            return Err(fail("make mounts private"));
        }
        let tmpfs = std::ffi::CString::new("tmpfs").unwrap();
        let opts = std::ffi::CString::new("mode=755,size=64m").unwrap();
        for dir in &mask {
            if libc::mount(tmpfs.as_ptr(), dir.as_ptr(), tmpfs.as_ptr(), libc::MS_RDONLY, opts.as_ptr() as *const libc::c_void) != 0 {
                return Err(fail("mask directory with read-only tmpfs"));
            }
        }
        // Fresh writable /tmp (the Qapp cwd), masked /dev/shm + pts.
        let tmp = std::ffi::CString::new("/tmp").unwrap();
        let tmp_opts = std::ffi::CString::new("mode=1777,size=64m").unwrap();
        if libc::mount(tmpfs.as_ptr(), tmp.as_ptr(), tmpfs.as_ptr(), 0, tmp_opts.as_ptr() as *const libc::c_void) != 0 {
            return Err(fail("mount tmpfs /tmp"));
        }
        for sub in ["/dev/shm", "/dev/pts", "/dev/mqueue"] {
            if let Ok(c) = std::ffi::CString::new(sub) {
                // Best effort: these may not exist in every image;
                // /dev itself stays for null/zero/urandom.
                let _ = libc::mount(tmpfs.as_ptr(), c.as_ptr(), tmpfs.as_ptr(), libc::MS_RDONLY, opts.as_ptr() as *const libc::c_void);
            }
        }
        // /usr read-only (bind onto itself, then remount ro).
        let usr = std::ffi::CString::new("/usr").unwrap();
        if libc::mount(usr.as_ptr(), usr.as_ptr(), std::ptr::null(), libc::MS_BIND | libc::MS_REC, std::ptr::null()) != 0
            || libc::mount(std::ptr::null(), usr.as_ptr(), std::ptr::null(), libc::MS_BIND | libc::MS_REMOUNT | libc::MS_RDONLY, std::ptr::null()) != 0
        {
            return Err(fail("remount /usr read-only"));
        }
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(fail("no_new_privs"));
        }
        libc::umask(0o077);
        let limits: [(libc::__rlimit_resource_t, u64); 7] = [
            (libc::RLIMIT_CPU, (timeout_secs + 5) as u64),
            (libc::RLIMIT_AS, 512 * 1024 * 1024),
            (libc::RLIMIT_FSIZE, 16 * 1024 * 1024),
            (libc::RLIMIT_NOFILE, 64),
            (libc::RLIMIT_NPROC, 128),
            (libc::RLIMIT_CORE, 0),
            (libc::RLIMIT_STACK, 8 * 1024 * 1024),
        ];
        for (resource, value) in limits {
            let rl = libc::rlimit { rlim_cur: value, rlim_max: value };
            if libc::setrlimit(resource, &rl) != 0 {
                return Err(fail("setrlimit"));
            }
        }
        // Close every inherited fd beyond stdio (engine DB, pipes).
        for fd in 3..1024 {
            libc::close(fd);
        }
        if libc::chdir(tmp.as_ptr()) != 0 {
            return Err(fail("chdir /tmp"));
        }
        Ok(())
    }
}

/// Execute one Qapp in the sandbox. Returns the raw output value,
/// or (error_code, message). Any sandbox failure is
/// QAPP_SANDBOX_UNAVAILABLE — never an unsandboxed fallback.
fn execute_sandboxed(
    source: &str,
    ctx: &Value,
    input: &Value,
    timeout_secs: i64,
) -> Result<Value, (String, String)> {
    #[cfg(not(unix))]
    {
        let _ = (source, ctx, input, timeout_secs);
        return Err((
            "QAPP_SANDBOX_UNAVAILABLE".to_string(),
            "Script sandbox requires Linux namespaces; refused on this platform".to_string(),
        ));
    }
    #[cfg(unix)]
    {
        use std::io::{Read, Write};
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        let python = resolve_python()?;
        let envelope = json!({"source": source, "ctx": ctx, "input": input}).to_string();
        let mut cmd = Command::new(&python);
        cmd.arg("-I")
            .arg("-c")
            .arg(RUNNER)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", "/tmp")
            .env("TMPDIR", "/tmp")
            .env("LANG", "C.UTF-8")
            .env("PYTHONNOUSERSITE", "1")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .current_dir("/tmp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        unsafe {
            cmd.pre_exec(sandbox_pre_exec(timeout_secs));
        }
        let mut child = cmd.spawn().map_err(|err| {
            (
                "QAPP_SANDBOX_UNAVAILABLE".to_string(),
                format!("Script sandbox could not be established ({err}); run refused, never unsandboxed"),
            )
        })?;
        let pid = child.id() as i32;
        let mut stdin = child.stdin.take().unwrap();
        let writer = std::thread::spawn(move || {
            let _ = stdin.write_all(envelope.as_bytes());
        });
        fn read_capped<R: Read + Send + 'static>(
            mut pipe: R,
            cap: usize,
        ) -> std::thread::JoinHandle<(Vec<u8>, bool)> {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];
                let mut overflow = false;
                loop {
                    match pipe.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            if buf.len() + n > cap {
                                overflow = true;
                                buf.extend_from_slice(&chunk[..cap.saturating_sub(buf.len())]);
                                // Keep draining so the child is not
                                // blocked on a full pipe before kill.
                                continue;
                            }
                            buf.extend_from_slice(&chunk[..n]);
                        }
                        Err(_) => break,
                    }
                }
                (buf, overflow)
            })
        }
        let out_reader = read_capped(child.stdout.take().unwrap(), MAX_OUTPUT_BYTES + 4096);
        let err_reader = read_capped(child.stderr.take().unwrap(), MAX_STDERR_BYTES);
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs as u64);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        unsafe {
                            libc::killpg(pid, libc::SIGKILL);
                        }
                        let _ = child.wait();
                        let _ = writer.join();
                        let _ = out_reader.join();
                        let _ = err_reader.join();
                        return Err((
                            "QAPP_TIMEOUT".to_string(),
                            format!("Script exceeded its {timeout_secs}s timeout and was killed"),
                        ));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(err) => {
                    return Err((
                        "QAPP_RUNTIME_ERROR".to_string(),
                        format!("Script process wait failed: {err}"),
                    ));
                }
            }
        };
        let _ = writer.join();
        let (stdout, out_overflow) = out_reader.join().unwrap_or_default();
        let (stderr, _) = err_reader.join().unwrap_or_default();
        if out_overflow {
            return Err((
                "QAPP_OUTPUT_TOO_LARGE".to_string(),
                format!("Script output exceeded the {MAX_OUTPUT_BYTES}-byte cap"),
            ));
        }
        let stderr_tail = String::from_utf8_lossy(&stderr);
        let stderr_note = {
            let tail: String = stderr_tail.chars().rev().take(1000).collect::<String>()
                .chars().rev().collect();
            if tail.trim().is_empty()
                || crate::secret_scan::scan_json(&json!({"stderr": tail}), "qapp.stderr").is_err()
            {
                String::new()
            } else {
                format!(": {}", tail.trim())
            }
        };
        let parsed: Value = serde_json::from_slice(&stdout).map_err(|_| {
            (
                "QAPP_RUNTIME_ERROR".to_string(),
                format!(
                    "Script produced no valid output envelope (exit {status}){stderr_note}"
                ),
            )
        })?;
        if parsed["ok"] != json!(true) {
            let code = parsed["error"].as_str().unwrap_or("QAPP_RUNTIME_ERROR").to_string();
            return Err((code, format!("Script failed{stderr_note}")));
        }
        Ok(parsed["output"].clone())
    }
}

fn validate_proposed_change_set(output: &Value) -> Result<(), String> {
    let ops = output
        .get("operations")
        .and_then(|v| v.as_array())
        .ok_or("proposedChangeSet output needs an operations array")?;
    if ops.len() > 100 {
        return Err("proposedChangeSet operations capped at 100".to_string());
    }
    for (i, op) in ops.iter().enumerate() {
        let obj = op
            .as_object()
            .ok_or_else(|| format!("operations[{i}] must be an object"))?;
        for k in obj.keys() {
            if !matches!(k.as_str(), "targetId" | "field" | "current" | "proposed" | "reason") {
                return Err(format!("operations[{i}] key '{k}' is not allowed"));
            }
        }
        let field = obj
            .get("field")
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("operations[{i}].field required"))?;
        let field_ok = field == "site"
            || field == "name"
            || (field.starts_with("declared.")
                && field.len() > 9
                && field[9..]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'));
        if !field_ok {
            return Err(format!(
                "operations[{i}].field '{field}' is not proposable (declared.<key>, site, or name only)"
            ));
        }
        if !obj.contains_key("proposed") {
            return Err(format!("operations[{i}].proposed required"));
        }
        if obj.get("reason").and_then(|v| v.as_str()).is_none_or(|r| r.trim().is_empty()) {
            return Err(format!("operations[{i}].reason required"));
        }
    }
    Ok(())
}

fn run_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "definitionId": r.get::<_, String>(1)?,
        "version": r.get::<_, i64>(2)?,
        "sourceSha256": r.get::<_, String>(3)?,
        "inputSha256": r.get::<_, String>(4)?,
        "inventorySnapshotSha256": r.get::<_, Option<String>>(5)?,
        "output": r.get::<_, Option<String>>(6)?.and_then(|t| serde_json::from_str::<Value>(&t).ok()),
        "status": r.get::<_, String>(7)?,
        "errorCode": r.get::<_, Option<String>>(8)?,
        "errorMessage": r.get::<_, Option<String>>(9)?,
        "actor": r.get::<_, String>(10)?,
        "origin": r.get::<_, String>(11)?,
        "workflowInstanceId": r.get::<_, Option<String>>(12)?,
        "workflowStepKey": r.get::<_, Option<String>>(13)?,
        "startedAt": r.get::<_, String>(14)?,
        "finishedAt": r.get::<_, String>(15)?,
        "durationMs": r.get::<_, i64>(16)?,
    }))
}
const RUN_COLS: &str = "id,definition_id,version,source_sha256,input_sha256,inventory_snapshot_sha256,output_json,status,error_code,error_message,actor,origin,workflow_instance_id,workflow_step_key,started_at,finished_at,duration_ms";

pub struct RunRequest<'a> {
    pub actor: &'a SessionCtx,
    pub origin: &'a str,
    pub workflow_instance_id: Option<&'a str>,
    pub workflow_step_key: Option<&'a str>,
    /// Workflow dispatch may only run published versions; a
    /// standalone draft test-run is owner/admin only.
    pub published_only: bool,
}

/// Core run path shared by RPC and the workflow `qapp.run` action.
/// Always records a run row (completed or failed) with audit +
/// event; execution failures return the failed run record, not an
/// RPC error, so callers can inspect the named error code.
pub fn run_qapp(
    e: &Engine,
    id_or_slug: &str,
    version: i64,
    input: &Value,
    req: &RunRequest,
) -> Result<Value, ApiError> {
    let def = load_definition(e, id_or_slug)?;
    let def_id = def["id"].as_str().unwrap_or_default().to_string();
    let ver = load_version(e, &def_id, version)?;
    let published = !ver["publishedAt"].is_null();
    if req.published_only && !published {
        return Err(ApiError::validation(
            "workflow qapp.run may only pin a published qapp version",
        ));
    }
    if !published
        && def["owner"].as_str() != Some(req.actor.username.as_str())
        && !req.actor.has(PERM_QAPP_ADMIN)
    {
        return Err(ApiError::denied(
            "draft qapp versions may only be test-run by their owner or a qapp:admin holder",
        ));
    }
    let reads = ver["inventoryReads"].clone();
    let has_reads = reads.as_array().is_some_and(|a| !a.is_empty());
    if has_reads && !req.actor.has(crate::itsm::PERM_CMDB_READ) {
        return Err(ApiError::denied(
            "this qapp declares inventory reads; running it also requires itsm.cmdb:read (snapshot is bounded by caller permissions)",
        ));
    }
    // S3: run record pins the version; if that version was
    // exported, the response/audit also carry the git pin.
    let git_pin = crate::git::consumer_pin_json(e, "script", &def_id, Some(version));
    let run_id = uuid::Uuid::new_v4().to_string();
    let started = now_str();
    let start = std::time::Instant::now();
    let as_of = started.clone();

    let outcome: Result<(Value, Option<String>), (String, String)> = (|| {
        if !input.is_object() {
            return Err(("QAPP_INPUT_INVALID".into(), "qapp input must be a JSON object".into()));
        }
        if contains_secret_ref(input) {
            return Err((
                "QAPP_SECRET_REF_REFUSED".into(),
                "$secretRef is refused in Script input: Scripts never receive secrets".into(),
            ));
        }
        crate::secret_scan::scan_json(input, "qapp.input")
            .map_err(|err| ("QAPP_INPUT_INVALID".to_string(), err.message))?;
        crate::inventory::validate_value(&ver["inputSchema"], input, "$")
            .map_err(|m| ("QAPP_INPUT_INVALID".to_string(), m))?;
        let mut frozen = input.clone();
        let mut snapshot_hash = None;
        if has_reads {
            if frozen.get("inventory").is_some() {
                return Err((
                    "QAPP_INPUT_INVALID".into(),
                    "input.inventory is reserved: the engine builds the frozen inventory projection".into(),
                ));
            }
            let snapshot = inventory_snapshot(e, &reads, &as_of)
                .map_err(|err| ("QAPP_INPUT_INVALID".to_string(), err.message))?;
            crate::secret_scan::scan_json(&snapshot, "qapp.inventory")
                .map_err(|err| ("QAPP_INPUT_INVALID".to_string(), err.message))?;
            snapshot_hash = Some(hash_json(&snapshot));
            frozen["inventory"] = snapshot;
        }
        if frozen.to_string().len() > MAX_INPUT_BYTES {
            return Err((
                "QAPP_INPUT_TOO_LARGE".into(),
                format!("frozen Script input exceeds the {MAX_INPUT_BYTES}-byte cap"),
            ));
        }
        let ctx = json!({
            "runId": run_id, "qappId": def_id, "slug": def["slug"],
            "version": version, "asOf": as_of, "actor": req.actor.username,
        });
        let output = execute_sandboxed(
            ver["source"].as_str().unwrap_or_default(),
            &ctx,
            &frozen,
            ver["timeoutSeconds"].as_i64().unwrap_or(DEFAULT_TIMEOUT_SECS),
        )?;
        if output.to_string().len() > MAX_OUTPUT_BYTES {
            return Err((
                "QAPP_OUTPUT_TOO_LARGE".into(),
                format!("Script output exceeds the {MAX_OUTPUT_BYTES}-byte cap"),
            ));
        }
        if contains_secret_ref(&output) {
            return Err((
                "QAPP_OUTPUT_INVALID".into(),
                "Script output contains $secretRef, which is refused".into(),
            ));
        }
        crate::secret_scan::scan_json(&output, "qapp.output")
            .map_err(|err| ("QAPP_OUTPUT_INVALID".to_string(), err.message))?;
        crate::inventory::validate_value(&ver["outputSchema"], &output, "$")
            .map_err(|m| ("QAPP_OUTPUT_INVALID".to_string(), m))?;
        if ver["outputKind"].as_str() == Some("proposedChangeSet") {
            validate_proposed_change_set(&output)
                .map_err(|m| ("QAPP_OUTPUT_INVALID".to_string(), m))?;
        }
        Ok((output, snapshot_hash))
    })();

    let input_hash = hash_json(input);
    let duration_ms = start.elapsed().as_millis() as i64;
    let (status, output_json, snapshot_hash, error_code, error_message) = match &outcome {
        Ok((output, snap)) => (
            "completed",
            Some(output.to_string()),
            snap.clone(),
            None,
            None,
        ),
        Err((code, message)) => (
            "failed",
            None,
            None,
            Some(code.clone()),
            Some(message.clone()),
        ),
    };
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO qapp_runs(id,definition_id,version,source_sha256,input_sha256,inventory_snapshot_sha256,output_json,status,error_code,error_message,actor,origin,workflow_instance_id,workflow_step_key,started_at,finished_at,duration_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
            params![
                run_id, def_id, version, ver["sourceSha256"].as_str().unwrap_or_default(),
                input_hash, snapshot_hash, output_json, status, error_code, error_message,
                req.actor.username, req.origin, req.workflow_instance_id,
                req.workflow_step_key, started, now_str(), duration_ms
            ],
        )?;
        e.audit(
            &req.actor.username,
            if status == "completed" { "qapp.run.completed" } else { "qapp.run.failed" },
            &def_id,
            if status == "completed" { "ok" } else { "failed" },
            &match (&git_pin, error_code.as_deref()) {
                (Some(pin), _) => format!("pinnedCommit={}", &pin["pinnedCommit"].as_str().unwrap_or_default()[..12.min(pin["pinnedCommit"].as_str().unwrap_or_default().len())]),
                (None, Some(code)) => code.to_string(),
                (None, None) => String::new(),
            },
        )?;
        crate::events::emit_aaa(
            e,
            if status == "completed" {
                "molecule.qapp.run_completed"
            } else {
                "molecule.qapp.run_failed"
            },
            "qapp",
            &def_id,
            req.actor,
            json!({
                "definitionId": def_id, "version": version, "runId": run_id,
                "status": status, "errorCode": error_code,
                "inputSha256": input_hash, "origin": req.origin,
            }),
        )?;
        Ok(())
    })?;
    let mut out = e
        .conn
        .query_row(
            &format!("SELECT {RUN_COLS} FROM qapp_runs WHERE id=?1"),
            params![run_id],
            run_row,
        )
        .map_err(ApiError::from)?;
    if let Some(pin) = git_pin {
        out["pinnedCommit"] = pin["pinnedCommit"].clone();
        out["gitPin"] = pin;
    }
    Ok(out)
}

pub fn run_rpc(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "qapp.run", Some(PERM_QAPP_RUN))?;
    let id = req(p, "id")?;
    let def = load_definition(e, &id)?;
    let version = p
        .get("version")
        .and_then(|v| v.as_i64())
        .unwrap_or_else(|| def["currentVersion"].as_i64().unwrap_or(1));
    let input = p.get("input").cloned().unwrap_or_else(|| json!({}));
    run_qapp(
        e,
        &id,
        version,
        &input,
        &RunRequest {
            actor: &ctx,
            origin: "rpc",
            workflow_instance_id: None,
            workflow_step_key: None,
            published_only: false,
        },
    )
}

pub fn run_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "qapp.run.list", Some(PERM_QAPP_READ))?;
    let definition_id = s(p, "definitionId");
    let mut st = e.conn.prepare(&format!(
        "SELECT {RUN_COLS} FROM qapp_runs WHERE (?1 IS NULL OR definition_id=?1) ORDER BY started_at DESC, id DESC LIMIT 100"
    ))?;
    let items: Vec<Value> = st
        .query_map(params![definition_id], run_row)?
        .collect::<Result<_, _>>()?;
    Ok(json!({"items": items, "total": items.len()}))
}

pub fn run_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "qapp.run.get", Some(PERM_QAPP_READ))?;
    e.conn
        .query_row(
            &format!("SELECT {RUN_COLS} FROM qapp_runs WHERE id=?1"),
            params![req(p, "id")?],
            run_row,
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation("qapp run not found"))
}

pub fn dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "qapp.definition.list" => definition_list(e, p),
        "qapp.definition.get" => definition_get(e, p),
        "qapp.definition.create" => definition_create(e, p),
        "qapp.definition.update" => definition_update(e, p),
        "qapp.definition.publish" => definition_publish(e, p),
        "qapp.definition.deprecate" => definition_deprecate(e, p),
        "qapp.run" => run_rpc(e, p),
        "qapp.run.list" => run_list(e, p),
        "qapp.run.get" => run_get(e, p),
        "qapp.schema.describe" => schema_describe(e, p),
        _ => Err(ApiError::validation("unknown qapp method")),
    }
}
