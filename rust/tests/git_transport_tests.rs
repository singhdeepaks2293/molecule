//! #34 T2 git smart-HTTP E2E: real git client -> minimal HTTP
//! shim (same framing contract as scripts/web-server.mjs) ->
//! dedicated git Unix socket -> engine broker. Covers posture
//! default-off, loopback clone, Operator feature push, protected
//! main rejection, Admin main push, secret-scan rejection, bad
//! token, channel separation (browser app socket cannot reach
//! git.transport.*), and plaintext ack/CIDR at the RPC layer.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Engine {
    child: Child,
    stdin: std::process::ChildStdin,
    reader: BufReader<std::process::ChildStdout>,
    next_id: u64,
    dir: std::path::PathBuf,
    git_sock: std::path::PathBuf,
    app_sock: std::path::PathBuf,
}

impl Engine {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("molecule-git-http-{}-{n}", std::process::id()));
        let dir = base.join("data");
        let git_dir = base.join("gitdir");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&dir).unwrap();
        let git_sock = base.join("git.sock");
        let app_sock = base.join("app.sock");
        let mut child = Command::new(env!("CARGO_BIN_EXE_molecule-engine"))
            .env("MOLECULE_DATA_DIR", &dir)
            .env("MOLECULE_GIT_DIR", &git_dir)
            .env("MOLECULE_GIT_HTTP_ENABLED", "1")
            .env("MOLECULE_GIT_RPC_SOCKET", &git_sock)
            .env("MOLECULE_APP_RPC_SOCKET", &app_sock)
            .env("MOLECULE_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn engine");
        let stdin = child.stdin.take().unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        for _ in 0..100 {
            if git_sock.exists() && app_sock.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Engine { child, stdin, reader, next_id: 1, dir: base, git_sock, app_sock }
    }
    fn api(&mut self, method: &str, params: Value) -> Result<Value, (String, String)> {
        let id = self.next_id;
        self.next_id += 1;
        writeln!(self.stdin, "{}", json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).unwrap();
        self.stdin.flush().unwrap();
        let mut out = String::new();
        self.reader.read_line(&mut out).unwrap();
        let resp: Value = serde_json::from_str(&out).unwrap();
        let result = &resp["result"];
        if result["ok"] == true {
            Ok(result["data"].clone())
        } else {
            Err((
                result["error"]["code"].as_str().unwrap_or("?").into(),
                result["error"]["message"].as_str().unwrap_or("?").into(),
            ))
        }
    }
    fn ok(&mut self, method: &str, params: Value) -> Value {
        self.api(method, params).unwrap_or_else(|e| panic!("{method}: {} {}", e.0, e.1))
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// One NDJSON RPC over a Unix socket; returns full response JSON.
fn sock_rpc(path: &std::path::Path, method: &str, params: Value) -> Value {
    let mut stream = UnixStream::connect(path).expect("connect socket");
    writeln!(stream, "{}", json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})).unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

struct SockClient {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    next_id: u64,
}
impl SockClient {
    fn new(path: &std::path::Path) -> Self {
        let stream = UnixStream::connect(path).expect("connect git socket");
        SockClient { reader: BufReader::new(stream.try_clone().unwrap()), writer: stream, next_id: 1 }
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value, (String, String)> {
        let id = self.next_id;
        self.next_id += 1;
        writeln!(self.writer, "{}", json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).unwrap();
        self.writer.flush().unwrap();
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        let resp: Value = serde_json::from_str(&line).unwrap();
        let result = &resp["result"];
        if result["ok"] == true {
            Ok(result["data"].clone())
        } else {
            Err((
                result["error"]["code"].as_str().unwrap_or("?").into(),
                result["error"]["message"].as_str().unwrap_or("?").into(),
            ))
        }
    }
}

fn b64(data: &[u8]) -> String {
    data_encoding::BASE64.encode(data)
}
fn unb64(s: &str) -> Vec<u8> {
    data_encoding::BASE64.decode(s.as_bytes()).unwrap()
}

/// Minimal HTTP shim implementing the web-server framing contract.
fn serve_http(listener: std::net::TcpListener, git_sock: std::path::PathBuf) {
    for conn in listener.incoming() {
        let Ok(mut stream) = conn else { continue };
        let git_sock = git_sock.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).is_err() {
                return;
            }
            let parts: Vec<&str> = request_line.split_whitespace().collect();
            if parts.len() < 2 {
                return;
            }
            let (method, target) = (parts[0].to_string(), parts[1].to_string());
            let mut headers: std::collections::HashMap<String, String> = Default::default();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                    break;
                }
                if let Some((k, v)) = line.split_once(':') {
                    headers.insert(k.trim().to_lowercase(), v.trim().to_string());
                }
            }
            if headers.get("expect").map(|v| v.contains("100")).unwrap_or(false) {
                let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
            }
            let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
            let mut body = vec![0u8; len];
            if len > 0 {
                let _ = reader.read_exact(&mut body);
            }
            let respond = |stream: &mut std::net::TcpStream, status: u16, ctype: &str, body: &[u8], extra: &str| {
                let head = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: {ctype}\r\ncontent-length: {}\r\ncache-control: no-cache\r\n{extra}connection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
            };
            // /git/<slug>/info/refs?service=... or /git/<slug>/git-<svc>
            let (path, query) = target.split_once('?').unwrap_or((&target, ""));
            let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
            if segs.len() < 3 || segs[0] != "git" {
                respond(&mut stream, 404, "text/plain", b"not found", "");
                return;
            }
            let slug = segs[1].to_string();
            let service = if segs[2] == "info" {
                query
                    .split('&')
                    .find_map(|kv| kv.strip_prefix("service="))
                    .unwrap_or("")
                    .to_string()
            } else {
                segs[2].to_string()
            };
            let auth = headers.get("authorization").cloned().unwrap_or_default();
            let creds = auth
                .strip_prefix("Basic ")
                .and_then(|b| data_encoding::BASE64.decode(b.as_bytes()).ok())
                .map(|b| String::from_utf8_lossy(&b).to_string())
                .unwrap_or_default();
            let (username, token) = creds.split_once(':').unwrap_or(("", ""));
            if username.is_empty() {
                respond(&mut stream, 401, "text/plain", b"auth required",
                        "www-authenticate: Basic realm=\"Molecule Git\"\r\n");
                return;
            }
            let mut client = SockClient::new(&git_sock);
            let begin_params = json!({
                "slug": slug, "service": service, "username": username, "token": token,
                "sourceIp": "127.0.0.1", "host": "127.0.0.1",
                "mode": if method == "GET" { "advertise" } else { "rpc" },
            });
            let begin = client.call("git.transport.begin", begin_params);
            let data = match begin {
                Ok(d) => d,
                Err((code, msg)) => {
                    let status = match code.as_str() {
                        "INVALID_CREDENTIALS" => 401,
                        "PERMISSION_DENIED" => 403,
                        "VALIDATION_FAILED" if msg.contains("not found") => 404,
                        "RATE_LIMITED" => 429,
                        "MAINTENANCE_MODE" => 503,
                        "CONFLICT" => 409,
                        _ => 500,
                    };
                    let extra = if status == 401 {
                        "www-authenticate: Basic realm=\"Molecule Git\"\r\n"
                    } else {
                        ""
                    };
                    respond(&mut stream, status, "text/plain", msg.as_bytes(), extra);
                    return;
                }
            };
            if method == "GET" {
                // Async advertisement: poll finish until terminal.
                let op = data["operationId"].as_str().unwrap_or_default().to_string();
                let mut fin = data.clone();
                for _ in 0..600 {
                    if fin["advertisementBase64"].is_string() { break; }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    fin = client.call("git.transport.finish", json!({"operationId": op}))
                        .unwrap_or_else(|(_, m)| panic!("advertise finish: {m}"));
                }
                let adv = unb64(fin["advertisementBase64"].as_str().unwrap_or_default());
                let svc_line = format!("# service={service}\n");
                let mut out = format!("{:04x}{}0000", svc_line.len() + 4, svc_line).into_bytes();
                out.extend_from_slice(&adv);
                respond(&mut stream, 200, &format!("application/x-{service}-advertisement"), &out, "");
                return;
            }
            let op = data["operationId"].as_str().unwrap_or_default().to_string();
            for chunk in body.chunks(512 * 1024) {
                if client
                    .call("git.transport.write", json!({"operationId": op, "dataBase64": b64(chunk)}))
                    .is_err()
                {
                    respond(&mut stream, 413, "text/plain", b"too large", "");
                    return;
                }
            }
            if body.is_empty() {
                let _ = client.call("git.transport.write", json!({"operationId": op, "dataBase64": ""}));
            }
            // Async finish: poll pending until terminal.
            let mut finish_result = client.call("git.transport.finish", json!({"operationId": op}));
            for _ in 0..1200 {
                match &finish_result {
                    Ok(fin) if fin["pending"] == true => {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        finish_result = client.call("git.transport.finish", json!({"operationId": op}));
                    }
                    _ => break,
                }
            }
            match finish_result {
                Ok(fin) => {
                    let mut out = Vec::new();
                    let mut offset = 0i64;
                    loop {
                        let page = client
                            .call("git.transport.read", json!({"operationId": op, "offset": offset, "maxBytes": 524288}))
                            .unwrap();
                        out.extend_from_slice(&unb64(page["dataBase64"].as_str().unwrap_or_default()));
                        offset = page["nextOffset"].as_i64().unwrap_or(offset);
                        if page["eof"].as_bool() == Some(true) {
                            break;
                        }
                    }
                    let _ = client.call("git.transport.abort", json!({"operationId": op}));
                    respond(
                        &mut stream,
                        200,
                        fin["contentType"].as_str().unwrap_or("application/octet-stream"),
                        &out,
                        "",
                    );
                }
                Err((_, msg)) => respond(&mut stream, 500, "text/plain", msg.as_bytes(), ""),
            }
        });
    }
}

fn git(home: &std::path::Path, cwd: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = Command::new("git")
        .args(["-c", "http.postBuffer=524288000", "-c", "user.email=t@example.com", "-c", "user.name=Tester"])
        .args(args)
        .current_dir(cwd)
        .env("HOME", home)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run git");
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

#[test]
fn git_smart_http_e2e() {
    let mut e = Engine::new();
    e.ok("auth.setupFirstAdmin", json!({"username":"admin","password":"correct-horse-battery","enableMfa":false}));
    let admin = e.ok("auth.login", json!({"username":"admin","password":"correct-horse-battery"}))["sessionId"]
        .as_str().unwrap().to_string();
    e.ok("users.create", json!({"sessionId":admin,"username":"op1","password":"correct-horse-battery","displayName":"op1","roles":["Network Engineer-Operator"]}));
    let operator = e.ok("auth.login", json!({"username":"op1","password":"correct-horse-battery"}))["sessionId"]
        .as_str().unwrap().to_string();
    e.ok("git.repo.create", json!({"sessionId":admin,"slug":"workflows","displayName":"Workflows"}));
    e.ok("git.consumer.commit", json!({"sessionId":admin,"slug":"workflows","branch":"main",
        "message":"seed","files":[{"path":"README.md","content":"hello git\n"}]}));
    let mint = |e: &mut Engine, session: &str| -> String {
        e.ok("api.token.create", json!({"sessionId":session,"name":"git","scopes":["git:read","git:write"]}))["token"]
            .as_str().unwrap().to_string()
    };
    let admin_token = mint(&mut e, &admin);
    let op_token = mint(&mut e, &operator);

    // Channel separation: app socket refuses transport, git socket
    // refuses everything else.
    let r = sock_rpc(&e.app_sock, "git.transport.begin", json!({}));
    assert!(r.to_string().contains("not allowed"), "{r}");
    let r = sock_rpc(&e.git_sock, "git.repo.list", json!({}));
    assert!(r.to_string().contains("not allowed"), "{r}");

    // Plaintext gate at RPC layer: non-loopback without ack refused
    // even before posture enable? posture disabled first.
    let mut gc = SockClient::new(&e.git_sock);
    let begin = |gc: &mut SockClient, ip: &str| {
        gc.call("git.transport.begin", json!({
            "slug":"workflows","service":"git-upload-pack","username":"admin",
            "token":admin_token,"sourceIp":ip,"mode":"advertise"}))
    };
    let (_, msg) = begin(&mut gc, "127.0.0.1").unwrap_err();
    assert!(msg.contains("transport disabled"), "{msg}");

    // Enable (separate act from ack). Loopback needs no ack.
    e.ok("api.posture.set", json!({"sessionId":admin,"surface":"git","enabled":true}));
    let (_, msg) = begin(&mut gc, "192.168.1.50").unwrap_err();
    assert!(msg.contains("plaintext refused"), "{msg}");
    // Ack scoped to a different CIDR still refuses; matching CIDR passes.
    e.ok("api.posture.set", json!({"sessionId":admin,"surface":"git","ackPlaintextDays":30,"ackCidr":"10.0.0.0/8"}));
    let (_, msg) = begin(&mut gc, "192.168.1.50").unwrap_err();
    assert!(msg.contains("CIDR"), "{msg}");
    e.ok("api.posture.set", json!({"sessionId":admin,"surface":"git","ackPlaintextDays":30,"ackCidr":"192.168.1.0/24"}));
    let r=begin(&mut gc, "192.168.1.50"); assert!(r.is_ok(), "{r:?}");
    // Ack >30d refused; clone_info honest + live URL path.
    assert!(e.api("api.posture.set", json!({"sessionId":admin,"surface":"git","ackPlaintextDays":31})).is_err());
    let info = e.ok("git.clone_info", json!({"sessionId":operator,"slug":"workflows"}));
    assert_eq!(info["transportEnabled"], true, "{info}");
    assert_eq!(info["cloneUrl"], "/git/workflows");

    // HTTP shim + real git client.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let sock = e.git_sock.clone();
    std::thread::spawn(move || serve_http(listener, sock));
    let home = e.dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let work = e.dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let url = |user: &str, token: &str| format!("http://{user}:{token}@127.0.0.1:{port}/git/workflows");

    // Bad token refused.
    let (ok, out) = git(&home, &work, &["clone", &url("admin", "mol_0000000000000000_0000000000000000000000000000000000000000000000000000000000000000"), "bad"]);
    assert!(!ok, "{out}");

    // Operator clone.
    let (ok, out) = git(&home, &work, &["clone", &url("op1", &op_token), "clone1"]);
    assert!(ok, "clone: {out}");
    let clone1 = work.join("clone1");
    assert_eq!(std::fs::read_to_string(clone1.join("README.md")).unwrap(), "hello git\n");

    // Operator feature-branch push accepted.
    let (ok, out) = git(&home, &clone1, &["checkout", "-b", "feature/x"]);
    assert!(ok, "{out}");
    std::fs::write(clone1.join("feat.txt"), "feature\n").unwrap();
    git(&home, &clone1, &["add", "."]);
    git(&home, &clone1, &["commit", "-m", "feature"]);
    let (ok, out) = git(&home, &clone1, &["push", "origin", "feature/x"]);
    assert!(ok, "feature push: {out}");

    // Operator push to protected main rejected; main unchanged.
    git(&home, &clone1, &["checkout", "main"]);
    std::fs::write(clone1.join("op-main.txt"), "nope\n").unwrap();
    git(&home, &clone1, &["add", "."]);
    git(&home, &clone1, &["commit", "-m", "op to main"]);
    let (ok, out) = git(&home, &clone1, &["push", "origin", "main"]);
    assert!(!ok, "operator main push must reject: {out}");
    assert!(out.contains("protected"), "{out}");

    // Secret push rejected whole.
    git(&home, &clone1, &["checkout", "-b", "feature/secret", "origin/main"]);
    std::fs::write(clone1.join("cfg.txt"), "password = hunter2hunter2\n").unwrap();
    git(&home, &clone1, &["add", "."]);
    git(&home, &clone1, &["commit", "-m", "bad"]);
    let (ok, out) = git(&home, &clone1, &["push", "origin", "feature/secret"]);
    assert!(!ok, "secret push must reject: {out}");
    assert!(out.contains("secret"), "{out}");
    assert!(!out.contains("hunter2"), "secret echoed: {out}");

    // Admin clone + main push accepted; operator sees it on fetch.
    let (ok, out) = git(&home, &work, &["clone", &url("admin", &admin_token), "clone2"]);
    assert!(ok, "admin clone: {out}");
    let clone2 = work.join("clone2");
    assert!(!clone2.join("op-main.txt").exists(), "rejected operator main must not land");
    std::fs::write(clone2.join("admin.txt"), "admin\n").unwrap();
    git(&home, &clone2, &["add", "."]);
    git(&home, &clone2, &["commit", "-m", "admin main"]);
    let (ok, out) = git(&home, &clone2, &["push", "origin", "main"]);
    assert!(ok, "admin main push: {out}");

    let refs = e.ok("git.ref.list", json!({"sessionId":admin,"slug":"workflows"}));
    let names: Vec<&str> = refs["items"].as_array().unwrap().iter()
        .filter_map(|r| r["shortName"].as_str()).collect();
    assert!(names.contains(&"main") && names.contains(&"feature/x"), "{names:?}");
    assert!(!names.contains(&"feature/secret"), "{names:?}");
    let ops = e.ok("git.push_operations.list", json!({"sessionId":admin,"slug":"workflows"}));
    let results: Vec<&str> = ops["items"].as_array().unwrap().iter()
        .filter_map(|o| o["result"].as_str()).collect();
    assert!(results.contains(&"accepted"), "{results:?}");
    assert!(results.contains(&"rejected-protected"), "{results:?}");
    assert!(results.contains(&"rejected-secret"), "{results:?}");
}
