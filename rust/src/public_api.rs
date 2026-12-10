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
  Err(rusqlite::Error::SqliteFailure(f,_)) if f.extended_code==2067=>{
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
 let route=ROUTES.iter().find(|r|r.template==path);
 let Some(route)=route else { return Ok(err_resp(404,"NOT_FOUND","route not found",&rid)); };
 if route.method!=http{ let mut r=err_resp(405,"METHOD_NOT_ALLOWED","method not allowed",&rid); r["headers"]["allow"]=json!(route.method); return Ok(r); }
 // unknown query deny
 if let Some(q)=p.get("query"){ if let Some(o)=q.as_object(){ if !o.is_empty(){return Ok(err_resp(422,"VALIDATION_FAILED","unknown query parameter",&rid));} } }
 let mut actor="anonymous".to_string();
 if route.auth{
   let Some(token)=p.get("token").and_then(|v|v.as_str()).filter(|s|!s.is_empty()) else { let mut r=err_resp(401,"INVALID_CREDENTIALS","Bearer token required",&rid); r["headers"]["www-authenticate"]=json!("Bearer realm=\"Molecule API\""); return Ok(r); };
   match crate::tokens::verify_token(e,token,None,route.scope,None,source,"read"){
     Ok(v)=>{actor=format!("api-token:{} owner={}",v.id,v.owner);}
     Err(err)=>{
       let code=format!("{:?}",err.code);
       if code.contains("RateLimited")||err.message.contains("rate"){let mut r=err_resp(429,"RATE_LIMITED","rate limit exceeded",&rid);r["headers"]["retry-after"]=json!("60");return Ok(r);}
       let mut r=err_resp(401,"INVALID_CREDENTIALS","invalid token",&rid);r["headers"]["www-authenticate"]=json!("Bearer realm=\"Molecule API\"");return Ok(r);}
   }
 }
 if e.is_gated()&&http!="GET"{let mut r=err_resp(503,"ENGINE_GATED","engine gated for update",&rid);r["headers"]["retry-after"]=json!("60");return Ok(r);}
 let _=e.audit(&actor,"api.http.request",route.template,"success",&format!("requestId={rid} source={source}"));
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
#[cfg(test)]
mod tests{
 use super::*;
 #[test] fn never_and_bijection(){
  for r in ROUTES{ for n in NEVER{ assert!(!r.template.contains(n),"{} hits NEVER {n}",r.template);} assert!(OPENAPI.contains(r.template),"openapi missing {}",r.template); }
  // every documented path in ROUTES
  for line in OPENAPI.lines(){ let t=line.trim(); if t.starts_with("/api/v1/")&&t.ends_with(':'){ let p=t.trim_end_matches(':'); assert!(ROUTES.iter().any(|r|r.template==p),"undocumented route {p}"); } }
 }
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
