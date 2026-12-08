//! #30 minimal inventory: declared (editable) vs observed (readonly
//! via update; written only by observe), external mapping +
//! projection target tables (shape only, filled by #33), typed
//! step-I/O validation (small JSON-Schema subset, OD-11).
use crate::engine::Engine;
use crate::error::ApiError;
use crate::itsm::{PERM_CMDB_READ, PERM_CMDB_WRITE};
use rusqlite::params;
use serde_json::{json, Value};

fn now() -> String { crate::engine::now_str() }
fn s(p:&Value,k:&str)->Option<String>{p.get(k).and_then(|v|v.as_str()).map(|x|x.to_string())}
fn req(p:&Value,k:&str)->Result<String,ApiError>{s(p,k).filter(|x|!x.trim().is_empty()).ok_or_else(||ApiError::validation(format!("{k} required")))}
/// Observed state is ingestion-supplied, never operator-edited, and
/// only these normalized scalar fields are ever stored or returned —
/// raw observed JSON (which could carry config/secret material) is
/// dropped at the engine boundary, on write and on read.
pub const OBSERVED_ALLOWLIST:&[&str]=&["hostname","vendor","model","serialNumber","osVersion","firmwareVersion","managementIp","status","uptimeSeconds","interfaceCount","lastSeenAt","source"];
pub fn observed_allowlisted(v:&Value)->Value{
 let mut out=serde_json::Map::new();
 if let Some(o)=v.as_object(){for k in OBSERVED_ALLOWLIST{if let Some(x)=o.get(*k){if x.is_string()||x.is_number()||x.is_boolean(){out.insert(k.to_string(),x.clone());}}}}
 Value::Object(out)}
fn row(r:&rusqlite::Row)->rusqlite::Result<Value>{Ok(json!({"id":r.get::<_,String>(0)?,"kind":r.get::<_,String>(1)?,"name":r.get::<_,String>(2)?,"site":r.get::<_,Option<String>>(3)?,"declared":serde_json::from_str::<Value>(&r.get::<_,String>(4)?).unwrap_or(json!({})),"observed":observed_allowlisted(&serde_json::from_str::<Value>(&r.get::<_,String>(5)?).unwrap_or(json!({}))),"createdAt":r.get::<_,String>(6)?,"updatedAt":r.get::<_,String>(7)?}))}
const COLS:&str="id,kind,name,site,declared_json,observed_json,created_at,updated_at";
fn get(e:&Engine,id:&str)->Result<Value,ApiError>{e.conn.query_row(&format!("SELECT {COLS} FROM inventory_items WHERE id=?1"),params![id],row).map_err(|_|ApiError::validation("inventory item not found"))}

pub fn list(e:&Engine,p:&Value)->Result<Value,ApiError>{
 e.require_session(p,"inventory.list",Some(PERM_CMDB_READ))?;
 let limit=p.get("limit").and_then(|v|v.as_i64()).unwrap_or(50);
 if limit<1||limit>200{return Err(ApiError::validation("limit must be 1..=200"));}
 let cursor=s(p,"cursor").unwrap_or_default();
 let mut st=e.conn.prepare(&format!("SELECT {COLS} FROM inventory_items WHERE id>?1 ORDER BY id LIMIT ?2"))?;
 let items:Vec<Value>=st.query_map(params![cursor,limit+1],row)?.collect::<Result<_,_>>()?;
 let next=if items.len() as i64>limit{items[limit as usize-1]["id"].as_str().map(|x|x.to_string())}else{None};
 Ok(json!({"items":items.into_iter().take(limit as usize).collect::<Vec<_>>(),"nextCursor":next}))
}
pub fn get_one(e:&Engine,p:&Value)->Result<Value,ApiError>{e.require_session(p,"inventory.get",Some(PERM_CMDB_READ))?;get(e,&req(p,"id")?)}
pub fn create(e:&Engine,p:&Value)->Result<Value,ApiError>{
 e.require_session(p,"inventory.create",Some(PERM_CMDB_WRITE))?;
 let id=uuid::Uuid::new_v4().to_string();let t=now();
 let declared=p.get("declared").cloned().unwrap_or(json!({}));
 if !declared.is_object(){return Err(ApiError::validation("declared must be object"));}
 crate::secret_scan::scan_json(&declared,"inventory.declared")?;
 e.conn.execute("INSERT INTO inventory_items(id,kind,name,site,declared_json,observed_json,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,'{}',?6,?6)",params![id,req(p,"kind")?,req(p,"name")?,s(p,"site"),declared.to_string(),t])?;
 get(e,&id)
}
pub fn update(e:&Engine,p:&Value)->Result<Value,ApiError>{
 e.require_session(p,"inventory.update",Some(PERM_CMDB_WRITE))?;
 if p.get("observed").is_some(){return Err(ApiError::validation("observed is readonly; use inventory.observe"));}
 let id=req(p,"id")?;let cur=get(e,&id)?;
 let declared=p.get("declared").cloned().unwrap_or(cur["declared"].clone());
 if !declared.is_object(){return Err(ApiError::validation("declared must be object"));}
 crate::secret_scan::scan_json(&declared,"inventory.declared")?;
 e.conn.execute("UPDATE inventory_items SET kind=?2,name=?3,site=?4,declared_json=?5,updated_at=?6 WHERE id=?1",params![id,s(p,"kind").unwrap_or(cur["kind"].as_str().unwrap().into()),s(p,"name").unwrap_or(cur["name"].as_str().unwrap().into()),if p.get("site").is_some(){s(p,"site")}else{cur["site"].as_str().map(|x|x.into())},declared.to_string(),now()])?;
 get(e,&id)
}
pub fn observe(e:&Engine,p:&Value)->Result<Value,ApiError>{
 e.require_session(p,"inventory.observe",Some(PERM_CMDB_WRITE))?;
 let id=req(p,"id")?;get(e,&id)?;
 let observed=p.get("observed").cloned().ok_or_else(||ApiError::validation("observed required"))?;
 if !observed.is_object(){return Err(ApiError::validation("observed must be object"));}
 crate::secret_scan::scan_json(&observed,"inventory.observed")?;
 let observed=observed_allowlisted(&observed);
 e.conn.execute("UPDATE inventory_items SET observed_json=?2,updated_at=?3 WHERE id=?1",params![id,observed.to_string(),now()])?;
 get(e,&id)
}
pub fn delete(e:&Engine,p:&Value)->Result<Value,ApiError>{
 e.require_session(p,"inventory.delete",Some(PERM_CMDB_WRITE))?;
 let id=req(p,"id")?;
 // In-use check and delete in one transaction: a record referenced
 // by an external mapping or projection target is refused
 // (CONFLICT), never cascade-deleted out from under the reference.
 crate::itsm::in_tx(e,|e|{
  let refs:i64=e.conn.query_row("SELECT (SELECT COUNT(*) FROM inventory_external_mappings WHERE item_id=?1)+(SELECT COUNT(*) FROM inventory_projection_targets WHERE item_id=?1)",params![id],|r|r.get(0))?;
  if refs>0{return Err(ApiError::conflict("inventory item is in use by an external mapping or projection target; remove the reference first"));}
  let n=e.conn.execute("DELETE FROM inventory_items WHERE id=?1",params![id])?;
  if n==0{return Err(ApiError::validation("inventory item not found"));}
  Ok(json!({"deleted":true}))
 })
}

/// Typed step-I/O: validate value against small schema subset.
pub fn validate_value(schema:&Value,value:&Value,path:&str)->Result<(),String>{
 if let Some(en)=schema.get("enum").and_then(|v|v.as_array()) {
   if !en.contains(value) { return Err(format!("{path}: not in enum")); }
 }
 if let Some(types)=schema.get("type").and_then(|v|v.as_array()) {
   let ok=types.iter().any(|ty|match ty.as_str(){Some("null")=>value.is_null(),Some("string")=>value.is_string(),Some("object")=>value.is_object(),Some("array")=>value.is_array(),Some("number")=>value.is_number(),Some("integer")=>value.is_i64()||value.is_u64(),Some("boolean")=>value.is_boolean(),_=>false});
   if !ok{return Err(format!("{path}: type mismatch"));}
   return Ok(());
 }
 match schema.get("type").and_then(|v|v.as_str()) {
  Some("object") => {
   let o=value.as_object().ok_or(format!("{path}: expected object"))?;
   for r in schema.get("required").and_then(|v|v.as_array()).cloned().unwrap_or_default() {
     let k=r.as_str().unwrap_or("");
     if !o.contains_key(k) { return Err(format!("{path}.{k}: required")); }
   }
   let props=schema.get("properties").and_then(|v|v.as_object());
   for (k,v) in o {
     match props.and_then(|pr|pr.get(k)) {
       Some(ps) => validate_value(ps,v,&format!("{path}.{k}"))?,
       None => if schema.get("additionalProperties")==Some(&json!(false)) {
         return Err(format!("{path}.{k}: additional property"));
       }
     }
   }
  }
  Some("array") => {
   let a=value.as_array().ok_or(format!("{path}: expected array"))?;
   if let Some(it)=schema.get("items") {
     for (i,v) in a.iter().enumerate() { validate_value(it,v,&format!("{path}[{i}]"))?; }
   }
  }
  Some("string") => {
   let v=value.as_str().ok_or(format!("{path}: expected string"))?;
   match schema.get("format").and_then(|x|x.as_str()) {
     Some("uuid") => { uuid::Uuid::parse_str(v).map_err(|_|format!("{path}: invalid uuid"))?; }
     Some("ip") => { v.parse::<std::net::IpAddr>().map_err(|_|format!("{path}: invalid ip"))?; }
     Some("date-time") => { if !v.contains('T') { return Err(format!("{path}: invalid date-time")); } }
     _ => {}
   }
  }
  Some("number") => if !value.is_number() { return Err(format!("{path}: expected number")); },
  Some("integer") => if !value.is_i64() && !value.is_u64() { return Err(format!("{path}: expected integer")); },
  Some("boolean") => if !value.is_boolean() { return Err(format!("{path}: expected boolean")); },
  Some(t) => return Err(format!("{path}: unsupported schema type {t}")),
  None => {}
 }
 Ok(())
}
pub fn validate_step_io(e:&Engine,p:&Value)->Result<Value,ApiError>{
 e.require_session(p,"inventory.validateStepIo",Some(PERM_CMDB_READ))?;
 let schema=p.get("schema").ok_or_else(||ApiError::validation("schema required"))?;
 let value=p.get("value").cloned().unwrap_or(Value::Null);
 match validate_value(schema,&value,"$"){Ok(())=>Ok(json!({"valid":true})),Err(m)=>Ok(json!({"valid":false,"error":m,"code":"OUTPUT_SCHEMA_VIOLATION"}))}
}
#[cfg(test)]
mod tests{use super::*;
 #[test]fn typed_io(){let sc=json!({"type":"object","required":["id"],"additionalProperties":false,"properties":{"id":{"type":"string","format":"uuid"},"ip":{"type":"string","format":"ip"}}});
  assert!(validate_value(&sc,&json!({"id":uuid::Uuid::new_v4().to_string(),"ip":"10.0.0.1"}),"$").is_ok());
  assert!(validate_value(&sc,&json!({"id":"x"}),"$").is_err());
  assert!(validate_value(&sc,&json!({"id":uuid::Uuid::new_v4().to_string(),"extra":1}),"$").is_err());}
 #[test]fn observed_allowlist_drops_raw(){let v=observed_allowlisted(&json!({"hostname":"r1","status":"up","interfaceCount":4,"runningConfig":"secret stuff","nested":{"a":1},"model":["x"]}));
  assert_eq!(v,json!({"hostname":"r1","status":"up","interfaceCount":4}));}
}

/// Workflow catalogue schemas (#30 typed step-I/O).
pub fn action_schemas(action:&str)->Option<(Value,Value)>{
 let item=json!({"type":"object","required":["id","kind","name"],"additionalProperties":true,"properties":{"id":{"type":"string","format":"uuid"},"kind":{"type":"string"},"name":{"type":"string"},"site":{"type":["string","null"]},"declared":{"type":"object"},"observed":{"type":"object"}}});
 match action{
  "inventory.device.get"=>Some((json!({"type":"object","required":["id"],"additionalProperties":false,"properties":{"id":{"type":"string","format":"uuid"}}}),item)),
  "inventory.device.list"=>Some((json!({"type":"object","additionalProperties":false,"properties":{"limit":{"type":"integer"},"cursor":{"type":"string"}}}),json!({"type":"object","required":["items"],"additionalProperties":true,"properties":{"items":{"type":"array","items":item},"nextCursor":{"type":["string","null"]}}}))),
  "inventory.device.observe"=>Some((json!({"type":"object","required":["id","observed"],"additionalProperties":false,"properties":{"id":{"type":"string","format":"uuid"},"observed":{"type":"object"}}}),item)),
  _=>None}}
pub fn workflow_action(e:&Engine,action:&str,params:&Value)->Result<Value,ApiError>{
 let (inp,out)=action_schemas(action).ok_or_else(||ApiError::validation("unknown inventory action"))?;
 validate_value(&inp,params,"$").map_err(|m|ApiError::validation(format!("OUTPUT_SCHEMA_VIOLATION input: {m}")))?;
 let v=match action{
  "inventory.device.get"=>get(e,&req(params,"id")?)?,
  "inventory.device.list"=>{let limit=params.get("limit").and_then(|x|x.as_i64()).unwrap_or(50);if limit<1||limit>200{return Err(ApiError::validation("limit must be 1..=200"));}let cursor=s(params,"cursor").unwrap_or_default();let mut st=e.conn.prepare(&format!("SELECT {COLS} FROM inventory_items WHERE id>?1 ORDER BY id LIMIT ?2"))?;let items:Vec<Value>=st.query_map(params![cursor,limit+1],row)?.collect::<Result<_,_>>()?;let next=if items.len() as i64>limit{items[limit as usize-1]["id"].as_str().map(|x|x.to_string())}else{None};json!({"items":items.into_iter().take(limit as usize).collect::<Vec<_>>(),"nextCursor":next})}
  "inventory.device.observe"=>{let id=req(params,"id")?;get(e,&id)?;let observed=params.get("observed").cloned().unwrap();crate::secret_scan::scan_json(&observed,"inventory.observed")?;let observed=observed_allowlisted(&observed);e.conn.execute("UPDATE inventory_items SET observed_json=?2,updated_at=?3 WHERE id=?1",params![id,observed.to_string(),now()])?;get(e,&id)?}
  _=>unreachable!()};
 validate_value(&out,&v,"$").map_err(|m|ApiError::validation(format!("OUTPUT_SCHEMA_VIOLATION: {m}")))?;
 Ok(v)}
