//! Public REST API substrate (#34 T3, plan v2 §4/§5/§8/§9/§11).
//! Reachable ONLY on dedicated api socket (main.rs); web forwards
//! /api/v1/*, Rust decides routes/scopes. T3: meta/health/openapi.
use crate::engine::Engine;
use crate::error::ApiError;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

pub struct Route { pub method:&'static str, pub template:&'static str, pub scope:Option<&'static str>, pub auth:bool }
pub const ROUTES:&[Route]=&[
 Route{method:"GET",template:"/api/v1/meta",scope:None,auth:true},
 Route{method:"GET",template:"/api/v1/health",scope:None,auth:false},
 Route{method:"GET",template:"/api/v1/openapi.yaml",scope:None,auth:true},
 Route{method:"GET",template:"/api/v1/git/repos",scope:Some("git:read"),auth:true},
 Route{method:"GET",template:"/api/v1/git/repos/{id}",scope:Some("git:read"),auth:true},
 Route{method:"GET",template:"/api/v1/git/repos/{id}/refs",scope:Some("git:read"),auth:true},
 Route{method:"GET",template:"/api/v1/devices",scope:Some("itsm.cmdb:read"),auth:true},
 Route{method:"GET",template:"/api/v1/devices/{id}",scope:Some("itsm.cmdb:read"),auth:true},
 Route{method:"GET",template:"/api/v1/scripts",scope:Some("qapp:read"),auth:true},
 Route{method:"GET",template:"/api/v1/scripts/{id}",scope:Some("qapp:read"),auth:true},
 Route{method:"GET",template:"/api/v1/scripts/{id}/runs",scope:Some("qapp:read"),auth:true},
 Route{method:"POST",template:"/api/v1/scripts/{id}/runs",scope:Some("qapp:run"),auth:true},
 Route{method:"POST",template:"/api/v1/checks/runs",scope:Some("assurance:run"),auth:true},
 Route{method:"GET",template:"/api/v1/checks/packs",scope:Some("checks:read"),auth:true},
 Route{method:"GET",template:"/api/v1/checks/definitions",scope:Some("assurance:read"),auth:true},
 Route{method:"GET",template:"/api/v1/checks/definitions/{id}",scope:Some("assurance:read"),auth:true},
 Route{method:"GET",template:"/api/v1/checks/runs",scope:Some("assurance:read"),auth:true},
 Route{method:"GET",template:"/api/v1/checks/runs/{id}",scope:Some("assurance:read"),auth:true},
 Route{method:"GET",template:"/api/v1/workflows",scope:Some("workflow:read"),auth:true},
 Route{method:"GET",template:"/api/v1/workflows/{id}",scope:Some("workflow:read"),auth:true},
 Route{method:"GET",template:"/api/v1/workflow-runs",scope:Some("workflow:read"),auth:true},
 Route{method:"GET",template:"/api/v1/workflow-runs/{id}",scope:Some("workflow:read"),auth:true},
 Route{method:"GET",template:"/api/v1/itsm/incidents",scope:Some("itsm.incident:read"),auth:true},
 Route{method:"GET",template:"/api/v1/itsm/incidents/{id}",scope:Some("itsm.incident:read"),auth:true},
 Route{method:"GET",template:"/api/v1/itsm/changes",scope:Some("itsm.change:read"),auth:true},
 Route{method:"GET",template:"/api/v1/itsm/changes/{id}",scope:Some("itsm.change:read"),auth:true},
 Route{method:"GET",template:"/api/v1/itsm/problems",scope:Some("itsm.problem:read"),auth:true},
 Route{method:"GET",template:"/api/v1/itsm/problems/{id}",scope:Some("itsm.problem:read"),auth:true},
 Route{method:"GET",template:"/api/v1/itsm/requests",scope:Some("itsm.request:read"),auth:true},
 Route{method:"GET",template:"/api/v1/itsm/requests/{id}",scope:Some("itsm.request:read"),auth:true},
 Route{method:"GET",template:"/api/v1/itsm/cmdb/cis",scope:Some("itsm.cmdb:read"),auth:true},
 Route{method:"GET",template:"/api/v1/itsm/cmdb/cis/{id}",scope:Some("itsm.cmdb:read"),auth:true},
 Route{method:"GET",template:"/api/v1/events",scope:Some("events:read"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/sites",scope:Some("sot:read"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/sites/{id}",scope:Some("sot:read"),auth:true},
 Route{method:"POST",template:"/api/v1/sot/sites",scope:Some("sot:write"),auth:true},
 Route{method:"PUT",template:"/api/v1/sot/sites/{id}",scope:Some("sot:write"),auth:true},
 Route{method:"DELETE",template:"/api/v1/sot/sites/{id}",scope:Some("sot:write"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/devices",scope:Some("sot:read"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/devices/{id}",scope:Some("sot:read"),auth:true},
 Route{method:"POST",template:"/api/v1/sot/devices",scope:Some("sot:write"),auth:true},
 Route{method:"PUT",template:"/api/v1/sot/devices/{id}",scope:Some("sot:write"),auth:true},
 Route{method:"DELETE",template:"/api/v1/sot/devices/{id}",scope:Some("sot:write"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/interfaces",scope:Some("sot:read"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/interfaces/{id}",scope:Some("sot:read"),auth:true},
 Route{method:"POST",template:"/api/v1/sot/interfaces",scope:Some("sot:write"),auth:true},
 Route{method:"PUT",template:"/api/v1/sot/interfaces/{id}",scope:Some("sot:write"),auth:true},
 Route{method:"DELETE",template:"/api/v1/sot/interfaces/{id}",scope:Some("sot:write"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/prefixes",scope:Some("sot:read"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/prefixes/{id}",scope:Some("sot:read"),auth:true},
 Route{method:"POST",template:"/api/v1/sot/prefixes",scope:Some("sot:write"),auth:true},
 Route{method:"PUT",template:"/api/v1/sot/prefixes/{id}",scope:Some("sot:write"),auth:true},
 Route{method:"DELETE",template:"/api/v1/sot/prefixes/{id}",scope:Some("sot:write"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/ips",scope:Some("sot:read"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/ips/{id}",scope:Some("sot:read"),auth:true},
 Route{method:"POST",template:"/api/v1/sot/ips",scope:Some("sot:write"),auth:true},
 Route{method:"PUT",template:"/api/v1/sot/ips/{id}",scope:Some("sot:write"),auth:true},
 Route{method:"DELETE",template:"/api/v1/sot/ips/{id}",scope:Some("sot:write"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/vlans",scope:Some("sot:read"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/vlans/{id}",scope:Some("sot:read"),auth:true},
 Route{method:"POST",template:"/api/v1/sot/vlans",scope:Some("sot:write"),auth:true},
 Route{method:"PUT",template:"/api/v1/sot/vlans/{id}",scope:Some("sot:write"),auth:true},
 Route{method:"DELETE",template:"/api/v1/sot/vlans/{id}",scope:Some("sot:write"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/vrfs",scope:Some("sot:read"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/vrfs/{id}",scope:Some("sot:read"),auth:true},
 Route{method:"POST",template:"/api/v1/sot/vrfs",scope:Some("sot:write"),auth:true},
 Route{method:"PUT",template:"/api/v1/sot/vrfs/{id}",scope:Some("sot:write"),auth:true},
 Route{method:"DELETE",template:"/api/v1/sot/vrfs/{id}",scope:Some("sot:write"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/custom-fields",scope:Some("sot:read"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/tags",scope:Some("sot:read"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/export",scope:Some("sot:read"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/snapshots",scope:Some("sot:read"),auth:true},
 Route{method:"POST",template:"/api/v1/sot/snapshots",scope:Some("sot:write"),auth:true},
 Route{method:"GET",template:"/api/v1/sot/snapshots/{id}",scope:Some("sot:read"),auth:true},
 Route{method:"GET",template:"/api/v1/spine/changesets",scope:Some("spine:read"),auth:true},
 Route{method:"POST",template:"/api/v1/spine/changesets",scope:Some("spine:write"),auth:true},
 Route{method:"GET",template:"/api/v1/spine/changesets/{id}",scope:Some("spine:read"),auth:true},
 Route{method:"POST",template:"/api/v1/spine/changesets/{id}/plan",scope:Some("spine:write"),auth:true},
 Route{method:"POST",template:"/api/v1/spine/changesets/{id}/submit",scope:Some("spine:write"),auth:true},
 Route{method:"POST",template:"/api/v1/spine/changesets/{id}/cancel",scope:Some("spine:write"),auth:true},
 Route{method:"POST",template:"/api/v1/spine/changesets/{id}/runs",scope:Some("spine:write"),auth:true},
 Route{method:"GET",template:"/api/v1/spine/runs",scope:Some("spine:read"),auth:true},
 Route{method:"GET",template:"/api/v1/spine/runs/{id}",scope:Some("spine:read"),auth:true},
 Route{method:"POST",template:"/api/v1/spine/runs/{id}/reconcile",scope:Some("spine:write"),auth:true},
 Route{method:"GET",template:"/api/v1/spine/leases",scope:Some("spine:read"),auth:true},
 Route{method:"GET",template:"/api/v1/adapters",scope:Some("adapter:read"),auth:true},
 Route{method:"GET",template:"/api/v1/adapters/{id}",scope:Some("adapter:read"),auth:true},
 Route{method:"GET",template:"/api/v1/config/renders",scope:Some("config:read"),auth:true},
 Route{method:"GET",template:"/api/v1/config/renders/{id}",scope:Some("config:read"),auth:true},
 Route{method:"GET",template:"/api/v1/push/records",scope:Some("push:read"),auth:true},
 Route{method:"GET",template:"/api/v1/push/status",scope:Some("push:read"),auth:true},
 Route{method:"GET",template:"/api/v1/automation/plans",scope:Some("automation:read"),auth:true},
 Route{method:"GET",template:"/api/v1/automation/records",scope:Some("automation:read"),auth:true},
 Route{method:"GET",template:"/api/v1/automation/status",scope:Some("automation:read"),auth:true},
 Route{method:"GET",template:"/api/v1/writeback/proposals",scope:Some("writeback:read"),auth:true},
 Route{method:"GET",template:"/api/v1/writeback/outbox",scope:Some("writeback:read"),auth:true},
 Route{method:"GET",template:"/api/v1/writeback/status",scope:Some("writeback:read"),auth:true},
 Route{method:"GET",template:"/api/v1/discovery/scopes",scope:Some("discovery:read"),auth:true},
 Route{method:"GET",template:"/api/v1/discovery/runs",scope:Some("discovery:read"),auth:true},
 Route{method:"GET",template:"/api/v1/discovery/drafts",scope:Some("discovery:read"),auth:true},
 Route{method:"GET",template:"/api/v1/discovery/status",scope:Some("discovery:read"),auth:true},
 Route{method:"GET",template:"/api/v1/queen/events",scope:Some("queen:read"),auth:true},
 Route{method:"GET",template:"/api/v1/queen/deliveries",scope:Some("queen:read"),auth:true},
 Route{method:"GET",template:"/api/v1/queen/dlq",scope:Some("queen:read"),auth:true},
 Route{method:"GET",template:"/api/v1/queen/status",scope:Some("queen:read"),auth:true},
 Route{method:"GET",template:"/api/v1/transport/status",scope:Some("transport:read"),auth:true},
 Route{method:"GET",template:"/api/v1/transport/changes",scope:Some("transport:read"),auth:true},
];
pub const NEVER:&[&str]=&["vault","update","attestation","gate","adoption","recovery","operator","users","roles","sessions","tokens","maintenance","rpc","sql","filesystem","backup","restore","posture","secret","audit","events/manage","metrics"];
pub const OPENAPI:&str=include_str!("../../docs/schema/openapi.yaml");
pub fn http_enabled_flag()->bool{ matches!(std::env::var("MOLECULE_API_HTTP_ENABLED").unwrap_or_default().as_str(),"1"|"true"|"yes") }

// helpers (§4)
pub fn parse_pagination(q:&Value)->Result<(i64,Option<(String,String)>),ApiError>{
 for k in q.as_object().map(|o|o.keys().collect::<Vec<_>>()).unwrap_or_default(){ if !["limit","cursor"].contains(&k.as_str()){return Err(ApiError::validation(format!("unknown query parameter: {k}")));} }
 let limit=match q.get("limit"){None=>50,Some(v)=>{let n=v.as_str().and_then(|s|s.parse::<i64>().ok()).or_else(||v.as_i64()).ok_or_else(||ApiError::validation("limit must be an integer"))?; if !(1..=200).contains(&n){return Err(ApiError::validation("limit must be 1..=200"));} n}};
 let cursor=match q.get("cursor").and_then(|v|v.as_str()){None=>None,Some(c)=>Some(decode_cursor(c)?)};
 Ok((limit,cursor))
}
pub fn encode_cursor(created:&str,id:&str)->String{ format!("{created}\n{id}").bytes().map(|b|format!("{b:02x}")).collect() }
pub fn decode_cursor(c:&str)->Result<(String,String),ApiError>{
 if c.len()%2==1{return Err(ApiError::validation("invalid cursor"));} let bytes=(0..c.len()).step_by(2).map(|i|u8::from_str_radix(&c[i..i+2],16)).collect::<Result<Vec<_>,_>>().map_err(|_|ApiError::validation("invalid cursor"))?;
 let s=String::from_utf8(bytes).map_err(|_|ApiError::validation("invalid cursor"))?;
 let (a,b)=s.split_once('\n').ok_or_else(||ApiError::validation("invalid cursor"))?;
 if a.is_empty()||b.is_empty(){return Err(ApiError::validation("invalid cursor"));}
 Ok((a.into(),b.into()))
}
pub fn page<T:serde::Serialize>(items:Vec<T>,next:Option<String>)->Value{ json!({"items":items,"nextCursor":next}) }
pub fn etag(version:i64)->String{ format!("\"{version}\"") }
/// If-Match = expectedVersion: missing 428, weak/wildcard 422, mismatch 412.
pub fn check_if_match(header:Option<&str>,current:i64)->Result<(),ApiError>{
 let h=header.ok_or_else(||ApiError::validation("PRECONDITION_REQUIRED: If-Match header required"))?.trim();
 if h=="*"||h.starts_with("W/"){return Err(ApiError::validation("wildcard/weak If-Match refused"));}
 let v=h.trim_matches('"').parse::<i64>().map_err(|_|ApiError::validation("If-Match must be quoted integer version"))?;
 if v!=current{return Err(ApiError::conflict("VERSION_CONFLICT: version conflict; re-read"));}
 Ok(())
}
// idempotency (§8)
pub enum Claim{ New, Replay(i64,String), InFlight }
pub fn idempotency_claim(e:&Engine,token_id:&str,key:&str,hash:&str)->Result<Claim,ApiError>{
 if key.is_empty()||key.len()>200{return Err(ApiError::validation("Idempotency-Key invalid"));}
 let now=chrono::Utc::now(); let exp=now+chrono::Duration::hours(24);
 let fmt=|t:chrono::DateTime<chrono::Utc>|t.to_rfc3339();
 // expired = new
 let _=e.conn.execute("DELETE FROM api_idempotency WHERE token_id=?1 AND idempotency_key=?2 AND expires_at<?3",params![token_id,key,fmt(now)]);
 match e.conn.execute("INSERT INTO api_idempotency(token_id,idempotency_key,request_hash,status,created_at,expires_at) VALUES (?1,?2,?3,'in_flight',?4,?5)",params![token_id,key,hash,fmt(now),fmt(exp)]){
  Ok(_)=>Ok(Claim::New),
  Err(rusqlite::Error::SqliteFailure(f,_)) if [2067,1555].contains(&f.extended_code)=>{
   let row=e.conn.query_row("SELECT request_hash,status,response_status,response_body FROM api_idempotency WHERE token_id=?1 AND idempotency_key=?2",params![token_id,key],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<i64>>(2)?,r.get::<_,Option<String>>(3)?))).optional().map_err(ApiError::from)?;
   match row{ Some((h,_,_,_)) if h!=hash=>Err(ApiError::validation("IDEMPOTENCY_KEY_REUSE: key reused with different request")),
    Some((_,s,Some(st),Some(body))) if s=="completed"=>Ok(Claim::Replay(st,body)),
    _=>Ok(Claim::InFlight)}}
  Err(x)=>Err(ApiError::from(x)) }
}
pub fn idempotency_complete(e:&Engine,token_id:&str,key:&str,status:i64,body:&str)->Result<(),ApiError>{
 e.conn.execute("UPDATE api_idempotency SET status='completed',response_status=?3,response_body=?4 WHERE token_id=?1 AND idempotency_key=?2",params![token_id,key,status,body]).map_err(ApiError::from)?; Ok(())
}
pub fn idempotency_abandon(e:&Engine,token_id:&str,key:&str){ let _=e.conn.execute("DELETE FROM api_idempotency WHERE token_id=?1 AND idempotency_key=?2 AND status='in_flight'",params![token_id,key]); }

fn resp(status:i64,body:Value,rid:&str)->Value{ json!({"status":status,"headers":{"x-request-id":rid},"body":body}) }
fn err_resp(status:i64,code:&str,msg:&str,rid:&str)->Value{ resp(status,json!({"error":{"code":code,"message":msg,"requestId":rid}}),rid) }


// T4 read resources: safe-column projections only (no secret columns exist here)
pub struct Spec{pub template:&'static str,pub table:&'static str,pub cols:&'static str,pub created:&'static str,pub version:Option<&'static str>}
pub const SPECS:&[Spec]=&[
 Spec{template:"/api/v1/git/repos",table:"git_repos",cols:"id,slug,display_name,description,default_branch,state,size_bytes,created_at,updated_at",created:"created_at",version:None},
 Spec{template:"/api/v1/devices",table:"inventory_items",cols:"id,kind,name,site,declared_json,observed_json,created_at,updated_at",created:"created_at",version:None},
 Spec{template:"/api/v1/scripts",table:"qapp_definitions",cols:"id,slug,name,description,owner,lifecycle,current_version,created_at,updated_at",created:"created_at",version:Some("current_version")},
 Spec{template:"/api/v1/checks/packs",table:"check_packs",cols:"id,name,change_type,platform,current_version,created_at",created:"created_at",version:Some("current_version")},
 Spec{template:"/api/v1/checks/definitions",table:"assurance_definitions",cols:"id,slug,name,intent,owner,lifecycle,current_version,created_at,updated_at",created:"created_at",version:Some("current_version")},
 Spec{template:"/api/v1/checks/runs",table:"assurance_runs",cols:"id,definition_id,version,verdict,origin,actor,started_at,finished_at,alert",created:"started_at",version:Some("version")},
 Spec{template:"/api/v1/workflows",table:"workflow_definitions",cols:"id,version,name,enabled,created_by,created_at",created:"created_at",version:Some("version")},
 Spec{template:"/api/v1/workflow-runs",table:"workflow_instances",cols:"id,definition_id,definition_version,status,current_step,started_by,created_at,updated_at,completed_at",created:"created_at",version:Some("definition_version")},
 Spec{template:"/api/v1/itsm/incidents",table:"itsm_incidents",cols:"id,number,version,title,priority,lifecycle_state,approval_state,created_at,updated_at",created:"created_at",version:Some("version")},
 Spec{template:"/api/v1/itsm/changes",table:"itsm_changes",cols:"id,number,version,title,lifecycle_state,approval_state,execution_state,created_at,updated_at",created:"created_at",version:Some("version")},
 Spec{template:"/api/v1/itsm/problems",table:"itsm_problems",cols:"id,number,version,title,lifecycle_state,created_at,updated_at",created:"created_at",version:Some("version")},
 Spec{template:"/api/v1/itsm/requests",table:"itsm_requests",cols:"id,number,version,title,lifecycle_state,approval_state,created_at,updated_at",created:"created_at",version:Some("version")},
 Spec{template:"/api/v1/itsm/cmdb/cis",table:"itsm_cmdb_cis",cols:"id,number,version,ci_class,name,display_name,status,operational_state,criticality,site,lifecycle_state,created_at,updated_at",created:"created_at",version:Some("version")},
 Spec{template:"/api/v1/events",table:"itsm_outbox",cols:"event_id AS id,event_type,event_version,occurred_at,entity_type,entity_id,aggregate_sequence,created_at",created:"created_at",version:Some("event_version")},
];
pub fn scrub(v:Value)->Value{match v{
 Value::Object(o)=>Value::Object(o.into_iter().map(|(k,val)|{let lk=k.to_lowercase();
   if ["secret","password","token","credential","private_key","api_key"].iter().any(|x|lk.contains(x)){(k,json!("[redacted]"))}else{(k,scrub(val))}}).collect()),
 Value::Array(a)=>Value::Array(a.into_iter().map(scrub).collect()),x=>x}}
fn row_json(cols:&[String],row:&rusqlite::Row)->Value{
 let mut o=serde_json::Map::new();
 for (i,c) in cols.iter().enumerate(){
  let name=c.rsplit(" AS ").next().unwrap_or(c).trim().to_string();
  let v:Value=match row.get_ref(i){Ok(rusqlite::types::ValueRef::Null)=>Value::Null,
   Ok(rusqlite::types::ValueRef::Integer(n))=>json!(n),
   Ok(rusqlite::types::ValueRef::Real(f))=>json!(f),
   Ok(rusqlite::types::ValueRef::Text(t))=>{let s=String::from_utf8_lossy(t).to_string();
     if name.ends_with("_json"){serde_json::from_str(&s).unwrap_or(json!(s))}else{json!(s)}},
   _=>Value::Null};
  let key=name.trim_end_matches("_json").to_string(); o.insert(key,scrub(v));}
 Value::Object(o)}
fn query_rows(e:&Engine,sql:&str,args:&[&dyn rusqlite::ToSql],cols:&str)->Result<Vec<Value>,ApiError>{
 let colv:Vec<String>=cols.split(',').map(|x|x.trim().to_string()).collect();
 let mut st=e.conn.prepare(sql).map_err(ApiError::from)?;
 let rows=st.query_map(args,|r|Ok(row_json(&colv,r))).map_err(ApiError::from)?;
 Ok(rows.collect::<Result<Vec<_>,_>>().map_err(ApiError::from)?)}
fn list(e:&Engine,spec:&Spec,q:&Value,extra:Option<(&str,&str)>)->Result<Value,ApiError>{
 let (limit,cursor)=parse_pagination(q)?;
 let mut sql=format!("SELECT {} FROM {} WHERE 1=1",spec.cols,spec.table);
 let mut owned:Vec<String>=vec![];
 if let Some((col,val))=extra{sql+=&format!(" AND {col}=?");owned.push(val.to_string());}
 if let Some((c,i))=cursor{sql+=&format!(" AND ({0}>? OR ({0}=? AND id>?))",spec.created);owned.push(c.clone());owned.push(c);owned.push(i);}
 sql+=&format!(" ORDER BY {},id LIMIT {}",spec.created,limit+1);
 let args:Vec<&dyn rusqlite::ToSql>=owned.iter().map(|x|x as &dyn rusqlite::ToSql).collect();
 let mut items=query_rows(e,&sql,&args,spec.cols)?;
 let next=if items.len() as i64>limit{items.truncate(limit as usize);
   items.last().map(|x|encode_cursor(x.get(spec.created).and_then(|v|v.as_str()).unwrap_or(""),x.get("id").and_then(|v|v.as_str()).unwrap_or("")))}else{None};
 Ok(page(items,next))}
fn detail(e:&Engine,spec:&Spec,id:&str)->Result<Option<(Value,i64)>,ApiError>{
 let sql=format!("SELECT {} FROM {} WHERE id=? ORDER BY {} DESC LIMIT 1",spec.cols,spec.table,spec.created);
 let items=query_rows(e,&sql,&[&id],spec.cols)?;
 Ok(items.into_iter().next().map(|v|{let ver=spec.version.and_then(|c|v.get(c)).and_then(|x|x.as_i64()).unwrap_or(1);(v,ver)}))}
fn match_route(path:&str,method:&str)->Option<(&'static Route,Option<String>)>{
 for r in ROUTES.iter().filter(|r|r.method==method){
  if r.template==path{return Some((r,None));}
  if let Some((pre,suf))=r.template.split_once("{id}"){
   if let Some(mid)=path.strip_prefix(pre).and_then(|x|x.strip_suffix(suf)){
    if !mid.is_empty()&&!mid.contains('/')&&mid.len()<=200{
     let dec=mid.replace("%20"," ");
     return Some((r,Some(dec)));}}}}
 None}

pub fn dispatch(e:&Engine,method:&str,p:&Value)->Result<Value,ApiError>{
 if method!="api.http.request"{return Err(ApiError::validation("unknown api method"));}
 let rid=p.get("requestId").and_then(|v|v.as_str()).filter(|s|!s.is_empty()&&s.len()<=128).map(|s|s.to_string()).unwrap_or_else(||crate::crypto::new_uuid());
 let http=p.get("method").and_then(|v|v.as_str()).unwrap_or("");
 let path=p.get("path").and_then(|v|v.as_str()).unwrap_or("");
 let source=p.get("sourceIp").and_then(|v|v.as_str()).unwrap_or("");
 let loopback=crate::tokens::is_loopback_ip(source);
 let https=p.get("proxyTrusted").and_then(|v|v.as_bool()).unwrap_or(false)&&p.get("forwardedProto").and_then(|v|v.as_str()).map(|x|x.eq_ignore_ascii_case("https")).unwrap_or(false);
 // posture gate (health unauthenticated loopback only detail-free when disabled? plan: disabled until enable; health reveals nothing non-loopback unauth)
 let posture=crate::tokens::posture_row(e,"api");
 if !http_enabled_flag()||!posture.enabled{
   if path=="/api/v1/health"&&loopback{return Ok(resp(200,json!({"status":"ok","apiEnabled":false}),&rid));}
   return Ok(err_resp(403,"API_DISABLED","public API is disabled (Admin enables it in Settings > API Tokens)",&rid));
 }
 if !loopback&&!https{
   let ack_live=posture.ack_expires_at.as_deref().and_then(|x|chrono::DateTime::parse_from_rfc3339(x).ok()).map(|x|x.with_timezone(&chrono::Utc)>chrono::Utc::now()).unwrap_or(false);
   if !ack_live{return Ok(err_resp(403,"PLAINTEXT_REFUSED","non-loopback API over plain HTTP needs a live Admin plaintext acknowledgement (max 30 days) or reverse-proxy HTTPS",&rid));}
   if let Some(c)=posture.ack_cidr.as_deref().filter(|c|!c.is_empty()){ if !crate::tokens::ip_in_cidr(source,c){return Ok(err_resp(403,"PLAINTEXT_REFUSED","source outside acknowledgement CIDR",&rid));} }
 }
 let Some((route,path_id))=match_route(path,http) else {
   if let Some((other,_))=match_route(path,"GET").or_else(||match_route(path,"POST")).or_else(||match_route(path,"PUT")).or_else(||match_route(path,"DELETE")){
     let mut r=err_resp(405,"METHOD_NOT_ALLOWED","method not allowed",&rid); r["headers"]["allow"]=json!(other.method); return Ok(r); }
   return Ok(err_resp(404,"NOT_FOUND","route not found",&rid)); };
 let query=p.get("query").cloned().unwrap_or(json!({}));
 if route.method!="GET"{
   if query.as_object().map(|o|!o.is_empty()).unwrap_or(false){return Ok(err_resp(422,"VALIDATION_FAILED","unknown query parameter",&rid));}
 } else if route.template=="/api/v1/sot/export"{
   if query.as_object().map(|o|o.keys().any(|k|!["format","entity"].contains(&k.as_str()))).unwrap_or(false){return Ok(err_resp(422,"VALIDATION_FAILED","unknown query parameter",&rid));}
 } else if !matches!(route.template,"/api/v1/meta"|"/api/v1/health"|"/api/v1/openapi.yaml"){
   if let Err(err)=parse_pagination(&query){return Ok(err_resp(422,"VALIDATION_FAILED",&err.message,&rid));}
 } else if query.as_object().map(|o|!o.is_empty()).unwrap_or(false){return Ok(err_resp(422,"VALIDATION_FAILED","unknown query parameter",&rid));}
 let mut actor="anonymous".to_string(); let mut verified:Option<crate::tokens::VerifiedToken>=None;
 if route.auth{
   let Some(token)=p.get("token").and_then(|v|v.as_str()).filter(|s|!s.is_empty()) else { let mut r=err_resp(401,"INVALID_CREDENTIALS","Bearer token required",&rid); r["headers"]["www-authenticate"]=json!("Bearer realm=\"Molecule API\""); return Ok(r); };
   match crate::tokens::verify_token(e,token,None,route.scope,None,source,if route.method=="GET"{"read"}else{"run"}){
     Ok(v)=>{actor=format!("api-token:{} owner={}",v.id,v.owner);verified=Some(v);}
     Err(err)=>{
       let code=format!("{:?}",err.code);
       if code.contains("RateLimited")||err.message.contains("rate"){let mut r=err_resp(429,"RATE_LIMITED","rate limit exceeded",&rid);r["headers"]["retry-after"]=json!("60");return Ok(r);}
       if err.message.contains("scope does not allow")||err.message.contains("allowlist"){return Ok(err_resp(403,"PERMISSION_DENIED","token scope does not allow this route",&rid));}
       let mut r=err_resp(401,"INVALID_CREDENTIALS","invalid token",&rid);r["headers"]["www-authenticate"]=json!("Bearer realm=\"Molecule API\"");return Ok(r);}
   }
 }
 if e.is_gated()&&http!="GET"{let mut r=err_resp(503,"ENGINE_GATED","engine gated for update",&rid);r["headers"]["retry-after"]=json!("60");return Ok(r);}
 let _=e.audit(&actor,"api.http.request",route.template,"success",&format!("requestId={rid} source={source}"));
 if route.template.starts_with("/api/v1/adapters"){
   return Ok(adapter_http(e,route,path_id.as_deref(),verified.as_ref().unwrap(),&actor,&rid));
 }
 if route.template.starts_with("/api/v1/config/"){
   return Ok(config_http(e,route,path_id.as_deref(),verified.as_ref().unwrap(),&actor,&rid));
 }
 if route.template.starts_with("/api/v1/push/"){
   return Ok(push_http(e,route,verified.as_ref().unwrap(),&actor,&rid));
 }
 if route.template.starts_with("/api/v1/automation/"){
   return Ok(automation_http(e,route,verified.as_ref().unwrap(),&actor,&rid));
 }
 if route.template.starts_with("/api/v1/writeback/"){
   return Ok(writeback_http(e,route,verified.as_ref().unwrap(),&actor,&rid));
 }
 if route.template.starts_with("/api/v1/discovery/"){
   return Ok(discovery_http(e,route,verified.as_ref().unwrap(),&actor,&rid));
 }
 if route.template.starts_with("/api/v1/queen/"){
   return Ok(queen_http(e,route,verified.as_ref().unwrap(),&actor,&rid));
 }
 if route.template.starts_with("/api/v1/transport/"){
   return Ok(transport_http(e,route,verified.as_ref().unwrap(),&actor,&rid));
 }
 if route.template.starts_with("/api/v1/spine/"){
   return Ok(spine_http(e,route,path_id.as_deref(),p,verified.as_ref().unwrap(),&actor,&rid));
 }
 if route.template.starts_with("/api/v1/sot/"){
   return Ok(sot_http(e,route,path_id.as_deref(),p,verified.as_ref().unwrap(),&actor,&rid));
 }
 if route.method=="POST"{
   return Ok(run_start(e,route,path_id.as_deref(),p,verified.as_ref().unwrap(),&actor,&rid));
 }
 // T4 resources
 if !matches!(path,"/api/v1/meta"|"/api/v1/health"|"/api/v1/openapi.yaml"){
  let base=route.template.trim_end_matches("/{id}/refs").trim_end_matches("/{id}/runs").trim_end_matches("/{id}");
  let spec=SPECS.iter().find(|x|x.template==base);
  // git repo allowlist
  if route.template.starts_with("/api/v1/git/"){
   if let (Some(v),Some(id))=(verified.as_ref(),path_id.as_ref()){
    if !v.repo_allowlist.is_empty(){
     let slug:Option<String>=e.conn.query_row("SELECT slug FROM git_repos WHERE id=?1 OR slug=?1",params![id],|r|r.get(0)).optional().map_err(ApiError::from)?;
     match slug{Some(sg) if v.repo_allowlist.contains(&sg)=>{},_=>return Ok(err_resp(404,"NOT_FOUND","route not found",&rid))}}}}
  let result:Result<Value,ApiError>=(||{
   if route.template.ends_with("/refs"){
    let id=path_id.clone().unwrap_or_default();
    let repo:Option<String>=e.conn.query_row("SELECT id FROM git_repos WHERE id=?1 OR slug=?1",params![id],|r|r.get(0)).optional().map_err(ApiError::from)?;
    let Some(repo)=repo else {return Ok(err_resp(404,"NOT_FOUND","repository not found",&rid));};
    let items=query_rows(e,"SELECT ref_name,sha,updated_at FROM git_refs_cache WHERE repo_id=? ORDER BY ref_name",&[&repo],"ref_name,sha,updated_at")?;
    return Ok(resp(200,page(items,None),&rid));}
   if route.template.ends_with("/runs")&&route.template.starts_with("/api/v1/scripts"){
    let id=path_id.clone().unwrap_or_default();
    let spec2=Spec{template:"",table:"qapp_runs",cols:"id,definition_id,version,status,error_code,actor,origin,started_at,finished_at,duration_ms",created:"started_at",version:Some("version")};
    return Ok(resp(200,list(e,&spec2,&query,Some(("definition_id",&id)))?,&rid));}
   let Some(spec)=spec else {return Ok(err_resp(404,"NOT_FOUND","route not found",&rid));};
   if let Some(id)=path_id.clone(){
    // git detail by slug too
    let lookup=if spec.table=="git_repos"{e.conn.query_row("SELECT id FROM git_repos WHERE id=?1 OR slug=?1",params![id],|r|r.get::<_,String>(0)).optional().map_err(ApiError::from)?.unwrap_or(id)}else{id};
    match detail(e,spec,&lookup)?{Some((v,ver))=>{let mut r=resp(200,v,&rid);r["headers"]["etag"]=json!(etag(ver));Ok(r)}
     None=>Ok(err_resp(404,"NOT_FOUND","resource not found",&rid))}}
   else{Ok(resp(200,list(e,spec,&query,None)?,&rid))}
  })();
  return match result{Ok(v)=>Ok(v),Err(err)=>Ok(err_resp(422,"VALIDATION_FAILED",&err.message,&rid))};
 }
 Ok(match path{
  "/api/v1/health"=>resp(200,json!({"status":"ok","apiEnabled":true,"gated":e.is_gated()}),&rid),
  "/api/v1/openapi.yaml"=>json!({"status":200,"headers":{"x-request-id":rid,"content-type":"application/yaml"},"bodyText":OPENAPI}),
  _=>{ // meta
    let ack=|s:&str|{let r=crate::tokens::posture_row(e,s); json!({"enabled":r.enabled,"plaintextAckExpiresAt":r.ack_expires_at,"ackCidr":r.ack_cidr})};
    resp(200,json!({"apiVersion":"v1","engineVersion":crate::engine::APP_VERSION,"schemaVersion":e.schema_version,
      "capabilities":{"tls":https,"gitHttp":crate::git::http_enabled_flag()&&crate::tokens::posture_row(e,"git").enabled,"webhooks":false,"idempotencyRetentionHours":24},
      "limits":{"bodyBytes":1048576,"pageLimitDefault":50,"pageLimitMax":200,"rateReadPerMin":600,"rateRunPerMin":120},
      "plaintextAck":{"api":ack("api"),"git":ack("git")},
      "routes":ROUTES.iter().map(|r|json!({"method":r.method,"path":r.template,"scope":r.scope})).collect::<Vec<_>>() }),&rid)}
 })
}


/// #83 T1 SoT REST: token scopes sot:read/sot:write (sot:admin is
/// never grantable, so custom-field defs + field authority have no
/// REST write route). Natural-key duplicate = 409, If-Match
/// missing = 428, stale version = 412, ETag = version on detail
/// and write responses. Idempotency-Key honored when supplied
/// (24h retained replay, same substrate as run-start).
fn sot_http(e:&Engine,route:&Route,path_id:Option<&str>,p:&Value,v:&crate::tokens::VerifiedToken,actor:&str,rid:&str)->Value{
 let plural=route.template.trim_start_matches("/api/v1/sot/").trim_end_matches("/{id}");
 let kind=match plural{"sites"=>"site","devices"=>"device","interfaces"=>"interface","prefixes"=>"prefix","ips"=>"ip","vlans"=>"vlan","vrfs"=>"vrf",_=>""};
 let query=p.get("query").cloned().unwrap_or(json!({}));
 let body=p.get("body").cloned().unwrap_or(json!({}));
 let (method,mut params,status):(String,Value,i64)=match (route.method,plural){
  ("GET","export")=>( "sot.export".into(),json!({"format":query.get("format"),"entity":query.get("entity")}),200),
  ("GET","custom-fields")=>("sot.customField.list".into(),json!({}),200),
  ("GET","tags")=>("sot.tag.list".into(),json!({}),200),
  ("GET","snapshots") if path_id.is_none()=>("sot.snapshot.list".into(),json!({}),200),
  ("GET","snapshots")=>("sot.snapshot.get".into(),json!({"id":path_id}),200),
  ("POST","snapshots")=>("sot.snapshot.create".into(),body.clone(),201),
  ("GET",_) if path_id.is_none()=>{let mut q=json!({});for k in ["limit","cursor"]{if let Some(x)=query.get(k){q[k]=x.clone();}}
    (format!("sot.{kind}.list"),q,200)},
  ("GET",_)=> (format!("sot.{kind}.get"),json!({"id":path_id}),200),
  ("POST",_)=> (format!("sot.{kind}.create"),body.clone(),201),
  ("PUT",_)=>{
    // If-Match is mandatory on update (428), weak/wildcard 422.
    let Some(h)=p.get("ifMatch").and_then(|x|x.as_str()) else {
      return err_resp(428,"PRECONDITION_REQUIRED","If-Match header required for SoT update",rid);};
    if h.trim()=="*"||h.trim().starts_with("W/"){return err_resp(422,"VALIDATION_FAILED","wildcard/weak If-Match refused",rid);}
    let Ok(ver)=h.trim().trim_matches('"').parse::<i64>() else {
      return err_resp(422,"VALIDATION_FAILED","If-Match must be quoted integer version",rid);};
    let mut b=body.clone(); if !b.is_object(){return err_resp(422,"VALIDATION_FAILED","body must be a JSON object",rid);}
    b["id"]=json!(path_id); b["expectedVersion"]=json!(ver);
    (format!("sot.{kind}.update"),b,200)},
  ("DELETE",_)=> (format!("sot.{kind}.delete"),json!({"id":path_id}),200),
  _=>return err_resp(405,"METHOD_NOT_ALLOWED","method not allowed",rid),
 };
 if params.get("format")==Some(&Value::Null){params.as_object_mut().map(|o|o.remove("format"));}
 if params.get("entity")==Some(&Value::Null){params.as_object_mut().map(|o|o.remove("entity"));}
 // idempotency (writes, when key supplied)
 let idem=p.get("idempotencyKey").and_then(|x|x.as_str()).filter(|s|!s.is_empty()).map(|s|s.to_string());
 if route.method!="GET"{
  if let Some(key)=&idem{
   let hash={use sha2::Digest;sha2::Sha256::digest(format!("{} {} {}",route.method,route.template,body).as_bytes()).iter().map(|b|format!("{b:02x}")).collect::<String>()};
   match idempotency_claim(e,&v.id,key,&hash){
    Ok(Claim::Replay(st,stored))=>{let mut r=resp(st,serde_json::from_str(&stored).unwrap_or(json!({})),rid);
      r["headers"]["idempotency-replayed"]=json!("true");return r;}
    Ok(Claim::InFlight)=>{let mut r=err_resp(409,"IDEMPOTENCY_IN_FLIGHT","same Idempotency-Key is in flight",rid);
      r["headers"]["retry-after"]=json!("5");return r;}
    Ok(Claim::New)=>{}
    Err(err)=>return err_resp(422,"IDEMPOTENCY_KEY_REUSE",&err.message,rid),
   }
  }
 }
 let ctx=crate::engine::SessionCtx{id:v.id.clone(),username:v.owner.clone(),roles:vec![],permissions:v.scopes.clone(),mfa_verified:false};
 match crate::sot::dispatch_as(e,&method,&params,ctx){
  Ok(out)=>{
    let _=e.audit(actor,"api.sot.request",route.template,"success",&format!("requestId={rid} method={}",route.method));
    if plural=="export"&&out.get("format").and_then(|x|x.as_str())==Some("csv"){
      return json!({"status":200,"headers":{"x-request-id":rid,"content-type":"text/csv; charset=utf-8",
        "content-disposition":format!("attachment; filename=\"{}\"",out["filename"].as_str().unwrap_or("sot.csv"))},
        "bodyText":out["csv"]});
    }
    let out=scrub(out);
    if let Some(key)=&idem{let _=idempotency_complete(e,&v.id,key,status,&out.to_string());}
    let mut r=resp(status,out.clone(),rid);
    if let Some(ver)=out.get("version").and_then(|x|x.as_i64()){r["headers"]["etag"]=json!(etag(ver));}
    r
  }
  Err(err)=>{
    if let Some(key)=&idem{idempotency_abandon(e,&v.id,key);}
    let _=e.audit(actor,"api.sot.request",route.template,"denied",&format!("requestId={rid} method={}",route.method));
    let m=err.message.clone(); let code=format!("{:?}",err.code);
    if m.contains("VERSION_CONFLICT"){err_resp(412,"VERSION_CONFLICT",&m,rid)}
    else if code.contains("Conflict"){err_resp(409,"CONFLICT",&m,rid)}
    else if code.contains("Permission"){err_resp(403,"PERMISSION_DENIED",&m,rid)}
    else if m.contains("not found"){err_resp(404,"NOT_FOUND",&m,rid)}
    else{err_resp(422,"VALIDATION_FAILED",&m,rid)}
  }
 }
}


/// #83 T2 spine REST: spine:read/write token scopes. Approve and
/// reject have NO REST route (spine:approve is never grantable;
/// approval is a session act by a different human). Run-start
/// requires Idempotency-Key; create honors it. Stale baseline and
/// lease conflicts surface as 409, version conflicts 412.
fn spine_http(e:&Engine,route:&Route,path_id:Option<&str>,p:&Value,v:&crate::tokens::VerifiedToken,actor:&str,rid:&str)->Value{
 let body=p.get("body").cloned().unwrap_or(json!({}));
 if route.method!="GET"&&!body.is_object(){return err_resp(422,"VALIDATION_FAILED","body must be a JSON object",rid);}
 let (method,mut params,status):(String,Value,i64)=match (route.method,route.template){
  ("GET","/api/v1/spine/changesets")=>("spine.changeset.list".into(),json!({}),200),
  ("POST","/api/v1/spine/changesets")=>("spine.changeset.create".into(),body.clone(),201),
  ("GET","/api/v1/spine/changesets/{id}")=>("spine.changeset.get".into(),json!({"id":path_id}),200),
  ("POST","/api/v1/spine/changesets/{id}/plan")=>{let mut b=body.clone();b["id"]=json!(path_id);("spine.changeset.plan".into(),b,200)},
  ("POST","/api/v1/spine/changesets/{id}/submit")=>{let mut b=body.clone();b["id"]=json!(path_id);("spine.changeset.submit".into(),b,200)},
  ("POST","/api/v1/spine/changesets/{id}/cancel")=>{let mut b=body.clone();b["id"]=json!(path_id);("spine.changeset.cancel".into(),b,200)},
  ("POST","/api/v1/spine/changesets/{id}/runs")=>{let mut b=body.clone();b["changesetId"]=json!(path_id);("spine.run.start".into(),b,201)},
  ("GET","/api/v1/spine/runs")=>("spine.run.list".into(),json!({}),200),
  ("GET","/api/v1/spine/runs/{id}")=>("spine.run.get".into(),json!({"id":path_id}),200),
  ("POST","/api/v1/spine/runs/{id}/reconcile")=>{let mut b=body.clone();b["runId"]=json!(path_id);("spine.run.reconcile".into(),b,200)},
  ("GET","/api/v1/spine/leases")=>("spine.lease.list".into(),json!({}),200),
  _=>return err_resp(405,"METHOD_NOT_ALLOWED","method not allowed",rid),
 };
 let idem=p.get("idempotencyKey").and_then(|x|x.as_str()).filter(|s|!s.is_empty()).map(|s|s.to_string());
 if route.template.ends_with("/runs")&&route.method=="POST"&&idem.is_none(){
   return err_resp(422,"IDEMPOTENCY_KEY_REQUIRED","Idempotency-Key header is required for run-start",rid);}
 if let Some(key)=&idem{ params["idempotencyKey"]=json!(key); }
 let ctx=crate::engine::SessionCtx{id:v.id.clone(),username:v.owner.clone(),roles:vec![],permissions:v.scopes.clone(),mfa_verified:false};
 match crate::spine::dispatch_as(e,&method,&params,ctx){
  Ok(out)=>{
    let _=e.audit(actor,"api.spine.request",route.template,"success",&format!("requestId={rid} method={}",route.method));
    let out=scrub(out);
    let mut r=resp(status,out.clone(),rid);
    if let Some(ver)=out.get("version").and_then(|x|x.as_i64()){r["headers"]["etag"]=json!(etag(ver));}
    if out.get("idempotencyReplayed").and_then(|x|x.as_bool())==Some(true){r["headers"]["idempotency-replayed"]=json!("true");}
    r
  }
  Err(err)=>{
    let _=e.audit(actor,"api.spine.request",route.template,"denied",&format!("requestId={rid} method={}",route.method));
    let m=err.message.clone(); let code=format!("{:?}",err.code);
    if m.contains("VERSION_CONFLICT"){err_resp(412,"VERSION_CONFLICT",&m,rid)}
    else if m.contains("IDEMPOTENCY_KEY_REUSE"){err_resp(422,"IDEMPOTENCY_KEY_REUSE",&m,rid)}
    else if code.contains("Conflict"){err_resp(409,"CONFLICT",&m,rid)}
    else if code.contains("Permission"){err_resp(403,"PERMISSION_DENIED",&m,rid)}
    else if m.contains("not found"){err_resp(404,"NOT_FOUND",&m,rid)}
    else{err_resp(422,"VALIDATION_FAILED",&m,rid)}
  }
 }
}

/// #83 T3 adapters REST: read-only (adapter:read). Write/sync/
/// health stay session-only — a token must never trigger outbound
/// requests. vaultRef is a reference id, never a value.
fn adapter_http(e:&Engine,route:&Route,path_id:Option<&str>,v:&crate::tokens::VerifiedToken,actor:&str,rid:&str)->Value{
 let (method,params)=match path_id{
  None=>("adapter.list",json!({"limit":200})),
  Some(id)=>("adapter.get",json!({"id":id})),
 };
 let ctx=crate::engine::SessionCtx{id:v.id.clone(),username:v.owner.clone(),roles:vec![],permissions:v.scopes.clone(),mfa_verified:false};
 match crate::adapters::dispatch_as(e,method,&params,ctx){
  Ok(out)=>{
    let _=e.audit(actor,"api.adapter.request",route.template,"success",&format!("requestId={rid}"));
    let out=scrub(out);
    let mut r=resp(200,out.clone(),rid);
    if let Some(ver)=out.get("version").and_then(|x|x.as_i64()){r["headers"]["etag"]=json!(etag(ver));}
    r
  }
  Err(err)=>{
    let m=err.message.clone();
    if m.contains("not found"){err_resp(404,"NOT_FOUND",&m,rid)}
    else{err_resp(422,"VALIDATION_FAILED",&m,rid)}
  }
 }
}

/// #83 T4 config REST: read-only renders (config:read).
/// Render/drift/propose stay session-only writes.
fn config_http(e:&Engine,route:&Route,path_id:Option<&str>,v:&crate::tokens::VerifiedToken,actor:&str,rid:&str)->Value{
 let (method,params)=match path_id{
  None=>("config.render.list",json!({"limit":200})),
  Some(id)=>("config.render.get",json!({"id":id})),
 };
 let ctx=crate::engine::SessionCtx{id:v.id.clone(),username:v.owner.clone(),roles:vec![],permissions:v.scopes.clone(),mfa_verified:false};
 match crate::config::dispatch_as(e,method,&params,ctx){
  Ok(out)=>{
    let _=e.audit(actor,"api.config.request",route.template,"success",&format!("requestId={rid}"));
    resp(200,scrub(out),rid)
  }
  Err(err)=>{
    let m=err.message.clone();
    if m.contains("not found"){err_resp(404,"NOT_FOUND",&m,rid)}
    else{err_resp(422,"VALIDATION_FAILED",&m,rid)}
  }
 }
}

/// #83 T5 push REST: read-only records/status (push:read).
/// Kill switch + lab seed stay session-only.
fn push_http(e:&Engine,route:&Route,v:&crate::tokens::VerifiedToken,actor:&str,rid:&str)->Value{
 let (method,params)=if route.template.ends_with("/status"){
   ("push.status",json!({}))
 } else { ("push.record.list",json!({"limit":200})) };
 let ctx=crate::engine::SessionCtx{id:v.id.clone(),username:v.owner.clone(),roles:vec![],permissions:v.scopes.clone(),mfa_verified:false};
 match crate::push::dispatch_as(e,method,&params,ctx){
  Ok(out)=>{
    let _=e.audit(actor,"api.push.request",route.template,"success",&format!("requestId={rid}"));
    resp(200,scrub(out),rid)
  }
  Err(err)=>{
    let m=err.message.clone();
    if m.contains("not found"){err_resp(404,"NOT_FOUND",&m,rid)}
    else{err_resp(422,"VALIDATION_FAILED",&m,rid)}
  }
 }
}

/// #83 T6 automation REST: read-only plans/records/status
/// (automation:read). Plan create stays session-only.
fn automation_http(e:&Engine,route:&Route,v:&crate::tokens::VerifiedToken,actor:&str,rid:&str)->Value{
 let (method,params)=if route.template.ends_with("/status"){
   ("automation.status",json!({}))
 } else if route.template.ends_with("/plans") {
   ("automation.plan.list",json!({"limit":200}))
 } else { ("automation.record.list",json!({"limit":200})) };
 let ctx=crate::engine::SessionCtx{id:v.id.clone(),username:v.owner.clone(),roles:vec![],permissions:v.scopes.clone(),mfa_verified:false};
 match crate::automation::dispatch_as(e,method,&params,ctx){
  Ok(out)=>{
    let _=e.audit(actor,"api.automation.request",route.template,"success",&format!("requestId={rid}"));
    resp(200,scrub(out),rid)
  }
  Err(err)=>{
    let m=err.message.clone();
    if m.contains("not found"){err_resp(404,"NOT_FOUND",&m,rid)}
    else{err_resp(422,"VALIDATION_FAILED",&m,rid)}
  }
 }
}

/// #83 T7 writeback REST: read-only proposals/outbox/status
/// (writeback:read). All writes stay session-only + spine approval.
fn writeback_http(e:&Engine,route:&Route,v:&crate::tokens::VerifiedToken,actor:&str,rid:&str)->Value{
 let (method,params)=if route.template.ends_with("/status"){
   ("writeback.status",json!({}))
 } else if route.template.ends_with("/proposals") {
   ("writeback.proposal.list",json!({"limit":200}))
 } else { ("writeback.outbox.list",json!({"limit":200})) };
 let ctx=crate::engine::SessionCtx{id:v.id.clone(),username:v.owner.clone(),roles:vec![],permissions:v.scopes.clone(),mfa_verified:false};
 match crate::writeback::dispatch_as(e,method,&params,ctx){
  Ok(out)=>{
    let _=e.audit(actor,"api.writeback.request",route.template,"success",&format!("requestId={rid}"));
    resp(200,scrub(out),rid)
  }
  Err(err)=>{
    let m=err.message.clone();
    if m.contains("not found"){err_resp(404,"NOT_FOUND",&m,rid)}
    else{err_resp(422,"VALIDATION_FAILED",&m,rid)}
  }
 }
}

/// #83 T8 discovery REST: read-only scopes/runs/drafts/status
/// (discovery:read). Scope sign/run/promote stay session-only.
fn discovery_http(e:&Engine,route:&Route,v:&crate::tokens::VerifiedToken,actor:&str,rid:&str)->Value{
 let (method,params)=if route.template.ends_with("/status"){
   ("discovery.status",json!({}))
 } else if route.template.ends_with("/scopes") {
   ("discovery.scope.list",json!({"limit":200}))
 } else if route.template.ends_with("/runs") {
   ("discovery.run.list",json!({"limit":200}))
 } else { ("discovery.draft.list",json!({"limit":200})) };
 let ctx=crate::engine::SessionCtx{id:v.id.clone(),username:v.owner.clone(),roles:vec![],permissions:v.scopes.clone(),mfa_verified:false};
 match crate::discovery::dispatch_as(e,method,&params,ctx){
  Ok(out)=>{
    let _=e.audit(actor,"api.discovery.request",route.template,"success",&format!("requestId={rid}"));
    resp(200,scrub(out),rid)
  }
  Err(err)=>{
    let m=err.message.clone();
    if m.contains("not found"){err_resp(404,"NOT_FOUND",&m,rid)}
    else{err_resp(422,"VALIDATION_FAILED",&m,rid)}
  }
 }
}

/// #83 T9 queen REST: read-only events/deliveries/dlq/status
/// (queen:read). Publish/claim/ack/replay/kill-switch stay session-only.
fn queen_http(e:&Engine,route:&Route,v:&crate::tokens::VerifiedToken,actor:&str,rid:&str)->Value{
 let (method,params)=if route.template.ends_with("/status"){
   ("queen.status",json!({}))
 } else if route.template.ends_with("/events") {
   ("queen.event.list",json!({"limit":200}))
 } else if route.template.ends_with("/dlq") {
   ("queen.dlq.list",json!({"limit":200}))
 } else { ("queen.delivery.list",json!({"limit":200})) };
 let ctx=crate::engine::SessionCtx{id:v.id.clone(),username:v.owner.clone(),roles:vec![],permissions:v.scopes.clone(),mfa_verified:false};
 match crate::queen::dispatch_as(e,method,&params,ctx){
  Ok(out)=>{
    let _=e.audit(actor,"api.queen.request",route.template,"success",&format!("requestId={rid}"));
    resp(200,scrub(out),rid)
  }
  Err(err)=>{
    let m=err.message.clone();
    if m.contains("not found"){err_resp(404,"NOT_FOUND",&m,rid)}
    else{err_resp(422,"VALIDATION_FAILED",&m,rid)}
  }
 }
}

/// #86 transport REST: read-only status/changes (transport:read).
/// Settings/kill-switch stay session-Admin only.
fn transport_http(e:&Engine,route:&Route,v:&crate::tokens::VerifiedToken,actor:&str,rid:&str)->Value{
 let (method,params)=if route.template.ends_with("/status"){
   ("transport.status",json!({}))
 } else { ("transport.changes.list",json!({"limit":200})) };
 let ctx=crate::engine::SessionCtx{id:v.id.clone(),username:v.owner.clone(),roles:vec![],permissions:v.scopes.clone(),mfa_verified:false};
 match crate::transport::dispatch_as(e,method,&params,ctx){
  Ok(out)=>{
    let _=e.audit(actor,"api.transport.request",route.template,"success",&format!("requestId={rid}"));
    resp(200,scrub(out),rid)
  }
  Err(err)=>{
    let m=err.message.clone();
    if m.contains("not found"){err_resp(404,"NOT_FOUND",&m,rid)}
    else{err_resp(422,"VALIDATION_FAILED",&m,rid)}
  }
 }
}

/// T5 run-start writes (§8/§9): script/check only. Workflow start/
/// signal is NOT grantable in v1 (no workflow:run scope) and ITSM
/// writes need a future plan. Published versions only — a token can
/// never bypass publish/approval gates or test-run drafts. Actor
/// permissions = token scopes only (never owner's full role).
fn run_start(e:&Engine,route:&Route,path_id:Option<&str>,p:&Value,v:&crate::tokens::VerifiedToken,actor:&str,rid:&str)->Value{
 let body=p.get("body").cloned().unwrap_or(json!({}));
 let Some(obj)=body.as_object() else {return err_resp(422,"VALIDATION_FAILED","body must be a JSON object",rid);};
 let allowed:&[&str]=if route.template.starts_with("/api/v1/scripts"){&["version","input"]}else{&["definitionId","version","target","baseline"]};
 for k in obj.keys(){ if !allowed.contains(&k.as_str()){return err_resp(422,"VALIDATION_FAILED",&format!("unknown field: {k}"),rid);} }
 let Some(key)=p.get("idempotencyKey").and_then(|x|x.as_str()).filter(|s|!s.is_empty()) else {
   return err_resp(422,"IDEMPOTENCY_KEY_REQUIRED","Idempotency-Key header is required for run-start",rid); };
 // resolve definition + current version (404/validation before claim: not retained)
 let (table,id)=if route.template.starts_with("/api/v1/scripts"){("qapp_definitions",path_id.unwrap_or_default().to_string())}
   else{("assurance_definitions",match obj.get("definitionId").and_then(|x|x.as_str()).filter(|s|!s.is_empty()){
     Some(s)=>s.to_string(),None=>return err_resp(422,"VALIDATION_FAILED","definitionId is required",rid)})};
 if table=="assurance_definitions"&&!v.scopes.iter().any(|s|s=="itsm.cmdb:read"){
   return err_resp(403,"PERMISSION_DENIED","check run also requires itsm.cmdb:read scope (observed state)",rid); }
 let current:Option<i64>=match e.conn.query_row(&format!("SELECT current_version FROM {table} WHERE id=?1 OR slug=?1"),params![id],|r|r.get(0)).optional(){
   Ok(x)=>x,Err(err)=>return err_resp(422,"VALIDATION_FAILED",&err.to_string(),rid)};
 let Some(current)=current else {return err_resp(404,"NOT_FOUND","definition not found",rid);};
 if let Some(h)=p.get("ifMatch").and_then(|x|x.as_str()){
   if let Err(err)=check_if_match(Some(h),current){
     let st=if err.message.contains("VERSION_CONFLICT"){412}else{422};
     return err_resp(st,if st==412{"VERSION_CONFLICT"}else{"VALIDATION_FAILED"},&err.message,rid); } }
 let version=match obj.get("version"){None=>current,Some(x)=>match x.as_i64().filter(|n|*n>=1){
   Some(n)=>n,None=>return err_resp(422,"VALIDATION_FAILED","version must be a positive integer",rid)}};
 // idempotency claim (§8 retained-result replay, 24h)
 let hash={use sha2::Digest;sha2::Sha256::digest(format!("POST {} {}",route.template,body).as_bytes()).iter().map(|b|format!("{b:02x}")).collect::<String>()};
 match idempotency_claim(e,&v.id,key,&hash){
  Ok(Claim::Replay(status,stored))=>{
    let _=e.audit(actor,"api.run.replay",route.template,"success",&format!("requestId={rid}"));
    let mut r=resp(status,serde_json::from_str(&stored).unwrap_or(json!({})),rid);
    r["headers"]["idempotency-replayed"]=json!("true"); return r; }
  Ok(Claim::InFlight)=>{let mut r=err_resp(409,"IDEMPOTENCY_IN_FLIGHT","same Idempotency-Key is in flight",rid);
    r["headers"]["retry-after"]=json!("5"); return r; }
  Ok(Claim::New)=>{}
  Err(err)=>return err_resp(422,"IDEMPOTENCY_KEY_REUSE",&err.message,rid),
 }
 let ctx=crate::engine::SessionCtx{id:v.id.clone(),username:v.owner.clone(),roles:vec![],permissions:v.scopes.clone(),mfa_verified:false};
 let result=if table=="qapp_definitions"{
   let input=obj.get("input").cloned().unwrap_or(json!({}));
   crate::qapp::run_qapp(e,&id,version,&input,&crate::qapp::RunRequest{
     actor:&ctx,origin:"api",workflow_instance_id:None,workflow_step_key:None,published_only:true})
 }else{
   crate::assurance::run_check(e,&id,Some(version),obj.get("target"),obj.get("baseline"),
     &crate::assurance::RunRequest{actor:&ctx,origin:"api",published_only:true})
 };
 match result{
  Ok(run)=>{
    let out=scrub(run);
    let _=idempotency_complete(e,&v.id,key,201,&out.to_string());
    let _=e.audit(actor,"api.run.start",route.template,"success",&format!("requestId={rid} definition={id} version={version}"));
    resp(201,out,rid) }
  Err(err)=>{
    idempotency_abandon(e,&v.id,key);
    let _=e.audit(actor,"api.run.start",route.template,"denied",&format!("requestId={rid} definition={id}"));
    let m=err.message.clone();
    if m.contains("not found"){err_resp(404,"NOT_FOUND",&m,rid)}
    else if format!("{:?}",err.code).contains("Permission")||m.contains("requires")||m.contains("may only")||m.contains("only published"){err_resp(403,"PERMISSION_DENIED",&m,rid)}
    else{err_resp(422,"VALIDATION_FAILED",&m,rid)} }
 }
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test] fn never_and_bijection(){
  for r in ROUTES{ for n in NEVER{ assert!(!r.template.contains(n),"{} hits NEVER {n}",r.template);} assert!(OPENAPI.contains(r.template),"openapi missing {}",r.template); }
  // every documented path in ROUTES
  for r in ROUTES{ if let Some(sc)=r.scope{ assert!(crate::tokens::TOKEN_GRANTABLE_PERMISSIONS.contains(&sc),"scope {sc} not grantable"); assert!(OPENAPI.contains(sc),"openapi missing scope {sc}"); } }
  for line in OPENAPI.lines(){ let t=line.trim(); if t.starts_with("/api/v1/")&&t.ends_with(':'){ let p=t.trim_end_matches(':'); assert!(ROUTES.iter().any(|r|r.template==p),"undocumented route {p}"); } }
 }
 #[test] fn scrub_secrets(){let v=scrub(json!({"a":{"password":"x","ok":1},"api_key":"y"}));assert!(!v.to_string().contains("\"x\""));assert!(v.to_string().contains("[redacted]"));}
 #[test] fn etag_cursor_pagination(){
  assert!(check_if_match(None,1).is_err()); assert!(check_if_match(Some("*"),1).is_err());
  assert!(check_if_match(Some("W/\"1\""),1).is_err()); assert!(check_if_match(Some("\"2\""),1).is_err());
  assert!(check_if_match(Some("\"1\""),1).is_ok());
  let c=encode_cursor("2026-01-01","abc"); assert_eq!(decode_cursor(&c).unwrap(),("2026-01-01".into(),"abc".into()));
  assert!(parse_pagination(&json!({"limit":"999"})).is_err());
  assert!(parse_pagination(&json!({"bogus":"1"})).is_err());
  assert_eq!(parse_pagination(&json!({})).unwrap().0,50);
 }
}
