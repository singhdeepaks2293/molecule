//! #34 T3 E2E via dedicated api socket.
use serde_json::{json,Value};
use std::io::{BufRead,BufReader,Write};
use std::os::unix::net::UnixStream;
use std::process::{Child,Command,Stdio};
struct E{child:Child,stdin:std::process::ChildStdin,reader:BufReader<std::process::ChildStdout>,id:u64,dir:std::path::PathBuf,api:std::path::PathBuf,app:std::path::PathBuf}
impl E{fn new()->Self{let base=std::env::temp_dir().join(format!("mol-api-{}",std::process::id()));let _=std::fs::remove_dir_all(&base);std::fs::create_dir_all(base.join("data")).unwrap();
let api=base.join("api.sock");let app=base.join("app.sock");
let mut child=Command::new(env!("CARGO_BIN_EXE_molecule-engine")).env("MOLECULE_DATA_DIR",base.join("data")).env("MOLECULE_API_HTTP_ENABLED","1").env("MOLECULE_API_RPC_SOCKET",&api).env("MOLECULE_APP_RPC_SOCKET",&app).env("MOLECULE_LOG","error").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
let stdin=child.stdin.take().unwrap();let reader=BufReader::new(child.stdout.take().unwrap());
for _ in 0..100{if api.exists()&&app.exists(){break;}std::thread::sleep(std::time::Duration::from_millis(50));}
E{child,stdin,reader,id:1,dir:base,api,app}}
fn ok(&mut self,m:&str,p:Value)->Value{self.id+=1;writeln!(self.stdin,"{}",json!({"jsonrpc":"2.0","id":self.id,"method":m,"params":p})).unwrap();self.stdin.flush().unwrap();let mut l=String::new();self.reader.read_line(&mut l).unwrap();let r:Value=serde_json::from_str(&l).unwrap();assert_eq!(r["result"]["ok"],true,"{m}: {r}");r["result"]["data"].clone()}}
impl Drop for E{fn drop(&mut self){let _=self.child.kill();let _=std::fs::remove_dir_all(&self.dir);}}
fn sock(path:&std::path::Path,m:&str,p:Value)->Value{let mut s=UnixStream::connect(path).unwrap();writeln!(s,"{}",json!({"jsonrpc":"2.0","id":1,"method":m,"params":p})).unwrap();let mut r=BufReader::new(s);let mut l=String::new();r.read_line(&mut l).unwrap();serde_json::from_str(&l).unwrap()}
fn http(e:&E,path:&str,token:Option<&str>,src:&str)->Value{httpq(e,path,token,src,json!({}))}
fn httpq(e:&E,path:&str,token:Option<&str>,src:&str,q:Value)->Value{sock(&e.api,"api.http.request",json!({"method":"GET","path":path,"query":q,"token":token,"sourceIp":src,"requestId":"req-1"}))["result"]["data"].clone()}
fn post(e:&E,path:&str,token:&str,body:Value,key:Option<&str>,ifm:Option<&str>)->Value{sock(&e.api,"api.http.request",json!({"method":"POST","path":path,"query":{},"body":body,"token":token,"sourceIp":"127.0.0.1","requestId":"req-2","idempotencyKey":key,"ifMatch":ifm}))["result"]["data"].clone()}
#[test] fn t3_substrate(){
 let mut e=E::new();
 e.ok("auth.setupFirstAdmin",json!({"username":"admin","password":"correct-horse-battery","enableMfa":false}));
 let admin=e.ok("auth.login",json!({"username":"admin","password":"correct-horse-battery"}))["sessionId"].as_str().unwrap().to_string();
 let token=e.ok("api.token.create",json!({"sessionId":admin,"name":"api","scopes":["git:read"]}))["token"].as_str().unwrap().to_string();
 // disabled default
 assert_eq!(http(&e,"/api/v1/meta",Some(&token),"127.0.0.1")["status"],403);
 assert_eq!(http(&e,"/api/v1/health",None,"127.0.0.1")["status"],200);
 // channel separation
 assert!(sock(&e.app,"api.http.request",json!({}))["error"].is_object());
 assert!(sock(&e.api,"app.ping",json!({}))["error"].is_object());
 e.ok("api.posture.set",json!({"sessionId":admin,"surface":"api","enabled":true}));
 // plaintext non-loopback refused, loopback ok
 assert_eq!(http(&e,"/api/v1/meta",Some(&token),"192.168.1.50")["status"],403);
 let meta=http(&e,"/api/v1/meta",Some(&token),"127.0.0.1");
 assert_eq!(meta["status"],200,"{meta}");assert_eq!(meta["body"]["schemaVersion"],45);
 assert_eq!(meta["headers"]["x-request-id"],"req-1");
 assert_eq!(http(&e,"/api/v1/meta",None,"127.0.0.1")["status"],401);
 assert_eq!(http(&e,"/api/v1/meta",Some("mol_0000000000000000_0000000000000000000000000000000000000000000000000000000000000000"),"127.0.0.1")["status"],401);
 assert_eq!(http(&e,"/api/v1/vault/secrets",Some(&token),"127.0.0.1")["status"],404);
 let oa=http(&e,"/api/v1/openapi.yaml",Some(&token),"127.0.0.1");
 assert!(oa["bodyText"].as_str().unwrap().contains("/api/v1/meta"));
 // ack CIDR
 e.ok("api.posture.set",json!({"sessionId":admin,"surface":"api","ackPlaintextDays":30,"ackCidr":"192.168.1.0/24"}));
 assert_eq!(http(&e,"/api/v1/meta",Some(&token),"192.168.1.50")["status"],200);
 assert_eq!(http(&e,"/api/v1/meta",Some(&token),"10.0.0.5")["status"],403);
 // T4 reads: scope denial (git-only token), lists, detail+ETag, pagination, NEVER
 assert_eq!(http(&e,"/api/v1/devices",Some(&token),"127.0.0.1")["status"],403);
 assert_eq!(http(&e,"/api/v1/audit",Some(&token),"127.0.0.1")["status"],404);
 assert_eq!(http(&e,"/api/v1/tokens",Some(&token),"127.0.0.1")["status"],404);
 let all=e.ok("api.token.create",json!({"sessionId":admin,"name":"all","scopes":["git:read","itsm.cmdb:read","qapp:read","checks:read","assurance:read","workflow:read","itsm.incident:read","itsm.change:read","itsm.problem:read","itsm.request:read","events:read"]}))["token"].as_str().unwrap().to_string();
 for path in ["/api/v1/git/repos","/api/v1/devices","/api/v1/scripts","/api/v1/checks/packs","/api/v1/checks/definitions","/api/v1/checks/runs","/api/v1/workflows","/api/v1/workflow-runs","/api/v1/itsm/incidents","/api/v1/itsm/changes","/api/v1/itsm/problems","/api/v1/itsm/requests","/api/v1/itsm/cmdb/cis","/api/v1/events"]{
   let r=http(&e,path,Some(&all),"127.0.0.1");assert_eq!(r["status"],200,"{path}: {r}");assert!(r["body"]["items"].is_array(),"{path}");}
 let dev=e.ok("inventory.create",json!({"sessionId":admin,"kind":"switch","name":"sw1","site":"pune","declared":{"group":"core"}}));
 let id=dev["id"].as_str().unwrap_or(dev["item"]["id"].as_str().unwrap_or("")).to_string();
 assert!(!id.is_empty(),"{dev}");
 let d=http(&e,&format!("/api/v1/devices/{id}"),Some(&all),"127.0.0.1");
 assert_eq!(d["status"],200,"{d}");assert!(d["headers"]["etag"].is_string());
 assert_eq!(http(&e,"/api/v1/devices/nope",Some(&all),"127.0.0.1")["status"],404);
 assert_eq!(httpq(&e,"/api/v1/devices",Some(&all),"127.0.0.1",json!({"limit":"999"}))["status"],422);
 assert_eq!(httpq(&e,"/api/v1/devices",Some(&all),"127.0.0.1",json!({"bogus":"1"}))["status"],422);
 let page1=httpq(&e,"/api/v1/devices",Some(&all),"127.0.0.1",json!({"limit":"1"}));
 assert_eq!(page1["body"]["items"].as_array().unwrap().len(),1);

 // T5 run-start: script + check, published only, idempotency mandatory
 e.ok("qapp.definition.create",json!({"sessionId":admin,"slug":"double-it","name":"double-it","source":"def run(ctx, input):\n    return {'doubled': input['n'] * 2}\n","inputSchema":{"type":"object","required":["n"],"properties":{"n":{"type":"integer"}}},"outputSchema":{"type":"object","required":["doubled"],"properties":{"doubled":{"type":"integer"}}}}));
 let run_tok=e.ok("api.token.create",json!({"sessionId":admin,"name":"run","scopes":["qapp:run","assurance:run","itsm.cmdb:read"]}))["token"].as_str().unwrap().to_string();
 // draft refused (approval gate), missing key 422, read-only token 403
 assert_eq!(post(&e,"/api/v1/scripts/double-it/runs",&run_tok,json!({"input":{"n":2}}),Some("k-draft"),None)["status"],403);
 assert_eq!(post(&e,"/api/v1/scripts/double-it/runs",&run_tok,json!({"input":{"n":2}}),None,None)["status"],422);
 assert_eq!(post(&e,"/api/v1/scripts/double-it/runs",&all,json!({"input":{"n":2}}),Some("k-ro"),None)["status"],403);
 e.ok("qapp.definition.publish",json!({"sessionId":admin,"id":"double-it"}));
 let r1=post(&e,"/api/v1/scripts/double-it/runs",&run_tok,json!({"input":{"n":21}}),Some("k-1"),Some("\"1\""));
 assert_eq!(r1["status"],201,"{r1}");assert_eq!(r1["body"]["output"]["doubled"],42);assert_eq!(r1["body"]["origin"],"api");
 let r2=post(&e,"/api/v1/scripts/double-it/runs",&run_tok,json!({"input":{"n":21}}),Some("k-1"),None);
 assert_eq!(r2["status"],201,"{r2}");assert_eq!(r2["headers"]["idempotency-replayed"],"true");assert_eq!(r2["body"]["id"],r1["body"]["id"]);
 assert_eq!(post(&e,"/api/v1/scripts/double-it/runs",&run_tok,json!({"input":{"n":3}}),Some("k-1"),None)["status"],422);
 assert_eq!(post(&e,"/api/v1/scripts/double-it/runs",&run_tok,json!({"input":{"n":3}}),Some("k-2"),Some("\"9\""))["status"],412);
 assert_eq!(post(&e,"/api/v1/scripts/double-it/runs",&run_tok,json!({"bogus":1}),Some("k-3"),None)["status"],422);
 assert_eq!(post(&e,"/api/v1/workflows/x/runs",&run_tok,json!({}),Some("k-w"),None)["status"],404);
 // check run: draft refused, published runs, replay same id
 e.ok("inventory.observe",json!({"sessionId":admin,"id":id,"observed":{"status":"up","hostname":"sw1"}}));
 e.ok("assurance.definition.create",json!({"sessionId":admin,"slug":"device-up","name":"Device up","intent":"up","spec":{"target":{"selector":"single","value":"sw1"},"observation":{"type":"device.status","provider":"inventory","field":"observed.status"},"assertion":{"operator":"equals","expected":"up"},"freshnessSeconds":86400,"severity":"major","phase":"both"}}));
 assert_eq!(post(&e,"/api/v1/checks/runs",&run_tok,json!({"definitionId":"device-up"}),Some("c-draft"),None)["status"],403);
 e.ok("assurance.definition.publish",json!({"sessionId":admin,"id":"device-up"}));
 let c1=post(&e,"/api/v1/checks/runs",&run_tok,json!({"definitionId":"device-up"}),Some("c-1"),None);
 assert_eq!(c1["status"],201,"{c1}");assert_eq!(c1["body"]["verdict"],"pass");assert_eq!(c1["body"]["origin"],"api");
 let c2=post(&e,"/api/v1/checks/runs",&run_tok,json!({"definitionId":"device-up"}),Some("c-1"),None);
 assert_eq!(c2["body"]["id"],c1["body"]["id"]);assert_eq!(c2["headers"]["idempotency-replayed"],"true");
}
