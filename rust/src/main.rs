//! molecule-engine — Molecule local-first AAA engine (Phase C).
//!
//! Transport: stdio, one JSON-RPC 2.0 request per line (NDJSON).
//! Responses are one JSON object per line, matched by `id`.
//! All responses carry the v1 `ApiResult` envelope (`apiVersion: "1"`)
//! as the JSON-RPC `result`, except malformed requests and unknown
//! methods, which are JSON-RPC errors. Logs go to stderr only — stdout
//! is the NDJSON channel and must never carry log lines, and no log line
//! ever contains a secret, token, password, TOTP code, or recovery code.

mod assurance;
mod automation;
mod checks;
mod crypto;
mod docker_gate;
mod elasticsearch;
mod engine;
mod error;
mod events;
mod git;
mod gitops;
mod handlers;
mod inventory;
mod itsm;
mod itsm_step10;
mod itsm_step12;
mod itsm_step4;
mod itsm_step7;
mod itsm_step8;
mod itsm_step9;
mod kafka;
mod migrations;
mod public_api;
mod push;
mod qapp;
mod relay;
mod search;
mod tokens;
mod secret_scan;
mod adapters;
mod config;
mod sot;
mod spine;
mod update;
mod vault;
mod discovery;
mod queen;
mod transport;
mod snmp;
mod writeback;
mod workflow;
mod policy;

use std::{
    io::{BufWriter, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use serde_json::{json, Value};
use tracing::{info, warn};

static SHUTDOWN: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_signal(_sig: libc::c_int) {
    SHUTDOWN.store(true, Ordering::SeqCst);
}

fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("MOLECULE_DATA_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("molecule")
}

fn jsonrpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Automation Studio Phase 2 W6 (OD-18): read the per-launch
/// maintenance token from the inherited pipe (fd 3). The Electron
/// main process mints 32 CSPRNG bytes at engine spawn and writes
/// them to the write end of an extra stdio pipe; the engine reads
/// exactly 32 bytes here, once, at startup. Poll with a short
/// timeout so a launch without the token fd (manual start, tests,
/// an old main) never blocks startup: no token (or a short read)
/// means the tick path is unavailable and only the Admin session
/// path can call `workflow.recover`. The token is held in memory
/// only (`Zeroizing`), never logged or returned.
fn read_maintenance_token() -> Option<zeroize::Zeroizing<[u8; 32]>> {
    let fd: std::os::unix::io::RawFd = 3;
    // Wait briefly for the 32 bytes; the parent writes them
    // immediately after spawn, so this is normally instant.
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let ready = unsafe { libc::poll(&mut pfd, 1, 1000) };
    if ready <= 0 || pfd.revents & libc::POLLIN == 0 {
        return None;
    }
    let mut buf = [0u8; 32];
    let mut got = 0usize;
    while got < 32 {
        let n = unsafe {
            libc::read(
                fd,
                buf[got..].as_mut_ptr() as *mut libc::c_void,
                (32 - got) as libc::size_t,
            )
        };
        if n <= 0 {
            return None; // EOF or error: short read, no token.
        }
        got += n as usize;
    }
    Some(zeroize::Zeroizing::new(buf))
}

fn jsonrpc_result(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn api_ok(data: Value) -> Value {
    json!({"apiVersion": crate::engine::API_VERSION, "ok": true, "data": data})
}

fn api_fail(code: &str, message: &str) -> Value {
    json!({"apiVersion": crate::engine::API_VERSION, "ok": false, "error": {"code": code, "message": message}})
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Channel {
    Stdio,
    AppSocket,
    InternalSocket,
    /// Dedicated git smart-HTTP transport socket (#34 T2). Only
    /// the web-server (web UID, same app-socket directory) connects
    /// here; browser RPC on the app socket can never reach
    /// git.transport.* — that separation is the web tier's internal
    /// authentication, so token verify is never a public oracle.
    GitSocket,
    /// Dedicated public-API socket (#34 T3): only api.http.request.
    ApiSocket,
}

fn handle_line(engine: &engine::Engine, line: &str, channel: Channel) -> Value {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return jsonrpc_error(&Value::Null, -32700, "Parse error"),
    };
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let Some(method) = req.get("method").and_then(|m| m.as_str()) else {
        return jsonrpc_error(&id, -32600, "Invalid Request: missing method");
    };
    if !handlers::is_known_method(method) {
        return jsonrpc_error(&id, -32601, &format!("Method not found: {method}"));
    }
    // Docker adapter #35 (D2/D9 item 3a): the internal RPC socket
    // is an allowlist only — auth.me, app.ping, update.* — never a
    // general RPC back door.
    if channel == Channel::InternalSocket
        && !(method == "auth.me" || method == "app.ping" || method.starts_with("update."))
    {
        return jsonrpc_error(
            &id,
            -32601,
            &format!("Method not allowed on the internal RPC channel: {method}"),
        );
    }
    // Git transport methods exist ONLY on the dedicated git
    // socket; that socket serves nothing else.
    if channel == Channel::GitSocket && !method.starts_with("git.transport.") {
        return jsonrpc_error(
            &id,
            -32601,
            &format!("Method not allowed on the git transport channel: {method}"),
        );
    }
    if channel == Channel::ApiSocket && method != "api.http.request" {
        return jsonrpc_error(&id, -32601, &format!("Method not allowed on the api channel: {method}"));
    }
    if channel != Channel::ApiSocket && method == "api.http.request" {
        return jsonrpc_error(&id, -32601, &format!("Method not allowed on this channel: {method}"));
    }
    if channel != Channel::GitSocket && method.starts_with("git.transport.") {
        return jsonrpc_error(
            &id,
            -32601,
            &format!("Method not allowed on this channel: {method}"),
        );
    }
    let params = req
        .get("params")
        .cloned()
        .unwrap_or_else(|| Value::Object(Default::default()));
    if !params.is_object() {
        return jsonrpc_error(&id, -32602, "Invalid params: params must be an object");
    }
    info!(method = method, "rpc request");
    match handlers::dispatch(engine, method, &params) {
        Ok(data) => {
            let mut result = api_ok(data);
            // Approval nonce echo also at envelope level so the
            // sidecar can bind the response without unwrapping
            // the v1 ApiResult envelope (data carries it too).
            if let Some(nonce) = params.get("_approvalNonce") {
                result["approvalNonce"] = nonce.clone();
            }
            jsonrpc_result(&id, result)
        }
        Err(e) => {
            let code_str =
                serde_json::to_string(&e.code).unwrap_or_else(|_| "\"UNKNOWN\"".to_string());
            let code_str = code_str.trim_matches('"');
            jsonrpc_result(&id, api_fail(code_str, &e.message))
        }
    }
}

/// Vault key backup CLI (plan §3.7): the passphrase travels only
/// through this interactive entry path — never an RPC parameter,
/// environment variable, config file, or log. Read from /dev/tty
/// with echo disabled when available, else stdin.
fn read_passphrase(prompt: &str) -> zeroize::Zeroizing<Vec<u8>> {
    use std::io::{BufRead, Write};
    if let Ok(mut tty) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
    {
        let _ = write!(tty, "{prompt}");
        let _ = tty.flush();
        // Disable echo via termios when possible.
        let fd = {
            use std::os::unix::io::AsRawFd;
            tty.as_raw_fd()
        };
        let mut orig: libc::termios = unsafe { std::mem::zeroed() };
        let have_termios = unsafe { libc::tcgetattr(fd, &mut orig) } == 0;
        if have_termios {
            let mut noecho = orig;
            noecho.c_lflag &= !libc::ECHO;
            unsafe { libc::tcsetattr(fd, libc::TCSANOW, &noecho) };
        }
        let mut line = String::new();
        let reader = std::io::BufReader::new(tty.try_clone().unwrap());
        let _ = reader.lines().next().map(|l| line = l.unwrap_or_default());
        if have_termios {
            unsafe { libc::tcsetattr(fd, libc::TCSANOW, &orig) };
        }
        let _ = writeln!(tty);
        return zeroize::Zeroizing::new(line.trim_end_matches(['\n', '\r']).as_bytes().to_vec());
    }
    eprint!("{prompt}");
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    zeroize::Zeroizing::new(line.trim_end_matches(['\n', '\r']).as_bytes().to_vec())
}

fn vault_key_cli(args: &[String]) -> Option<i32> {
    let export = args.iter().position(|a| a == "vault-key-export");
    let import = args.iter().position(|a| a == "vault-key-import");
    let (pos, is_export) = match (export, import) {
        (Some(p), _) => (p, true),
        (_, Some(p)) => (p, false),
        _ => return None,
    };
    let Some(path) = args.get(pos + 1) else {
        eprintln!(
            "usage: molecule-engine vault-key-{} <path>",
            if is_export { "export" } else { "import" }
        );
        return Some(2);
    };
    let rollback = args.iter().any(|a| a == "--rollback");
    let engine = match engine::Engine::open(&data_dir()) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("molecule-engine: engine open failed: {e}");
            return Some(1);
        }
    };
    let passphrase = read_passphrase("Vault key-backup passphrase: ");
    if is_export {
        let confirm = read_passphrase("Confirm passphrase: ");
        if *passphrase != *confirm {
            eprintln!("passphrases do not match; nothing exported");
            return Some(1);
        }
    }
    let result = if is_export {
        vault::export_key_backup(
            &engine,
            "operator:cli",
            std::path::Path::new(path),
            &passphrase,
        )
    } else {
        vault::import_key_backup(
            &engine,
            "operator:cli",
            std::path::Path::new(path),
            &passphrase,
            rollback,
        )
    };
    match result {
        Ok(v) => {
            println!("{}", v);
            Some(0)
        }
        Err(e) => {
            eprintln!("molecule-engine: {}", e.message);
            Some(1)
        }
    }
}

/// CLI helper modes (Docker adapter #35, D9 item 4). Each prints
/// exactly one line to stdout and exits; none opens the engine.
/// `--verify-db` is unchanged (`ok` / `fail: <reason>`); the new
/// modes print one JSON object.
fn run_cli_mode(args: &[String]) -> Option<i32> {
    let arg_value = |flag: &str| -> Option<String> {
        args.iter()
            .position(|a| a == flag)
            .and_then(|pos| args.get(pos + 1).filter(|v| !v.starts_with("--")).cloned())
    };
    let flag_value = |name: &str| -> Option<String> {
        // --name value | --name=value
        for (i, a) in args.iter().enumerate() {
            if a == name {
                return args.get(i + 1).cloned();
            }
            if let Some(v) = a.strip_prefix(&format!("{name}=")) {
                return Some(v.to_string());
            }
        }
        None
    };
    if let Some(pos) = args.iter().position(|a| a == "--verify-db") {
        let Some(path) = args.get(pos + 1) else {
            eprintln!("molecule-engine: --verify-db requires a path");
            return Some(2);
        };
        return Some(match crate::update::verify_db_file(Path::new(path)) {
            (true, _) => {
                println!("ok");
                0
            }
            (false, detail) => {
                println!("fail: {detail}");
                1
            }
        });
    }
    if let Some(pos) = args.iter().position(|a| a == "--backup-db") {
        let (Some(src), Some(dst)) = (args.get(pos + 1), args.get(pos + 2)) else {
            eprintln!("molecule-engine: --backup-db requires <src> <dst>");
            return Some(2);
        };
        return Some(
            match crate::update::backup_db_cli(Path::new(src), Path::new(dst)) {
                Ok(v) => {
                    println!("{v}");
                    0
                }
                Err(e) => {
                    println!("{}", json!({"ok": false, "error": e}));
                    1
                }
            },
        );
    }
    if let Some(path) = arg_value("--db-schema-version") {
        return Some(
            match crate::update::db_schema_version_cli(Path::new(&path)) {
                Ok(v) => {
                    println!("{}", json!({"ok": true, "schemaVersion": v}));
                    0
                }
                Err(e) => {
                    println!("{}", json!({"ok": false, "error": e}));
                    1
                }
            },
        );
    }
    if let Some(path) = arg_value("--db-operation-evidence") {
        return Some(
            match crate::update::db_operation_evidence_cli(Path::new(&path)) {
                Ok(v) => {
                    println!("{v}");
                    0
                }
                Err(e) => {
                    println!("{}", json!({"ok": false, "error": e}));
                    1
                }
            },
        );
    }
    if args.iter().any(|a| a == "--rollback-decision") {
        let parse_u32 = |name: &str| flag_value(name).and_then(|v| v.parse::<u32>().ok());
        let parse_bool = |name: &str| -> Option<bool> {
            match flag_value(name).as_deref() {
                Some("true") | Some("1") | Some("yes") => Some(true),
                Some("false") | Some("0") | Some("no") => Some(false),
                _ => None,
            }
        };
        let inputs = (
            parse_u32("--candidate-schema"),
            parse_u32("--max-rollback-schema"),
            parse_bool("--candidate-accepted-writes"),
            parse_bool("--migration-failed"),
            parse_bool("--verified-backup-available"),
        );
        let (
            Some(candidate_schema),
            Some(max_rollback_schema),
            Some(accepted),
            Some(migration_failed),
            Some(backup),
        ) = inputs
        else {
            eprintln!(
                "molecule-engine: --rollback-decision requires --candidate-schema N --max-rollback-schema N --candidate-accepted-writes BOOL --migration-failed BOOL --verified-backup-available BOOL"
            );
            return Some(2);
        };
        // A declared rule version this helper does not implement
        // decides recovery, never a guessed evaluation (D4 step 11).
        let declared_rule = parse_u32("--rule-version");
        let decision = if declared_rule
            .map(|v| v != crate::update::ROLLBACK_RULE_VERSION)
            .unwrap_or(false)
        {
            crate::update::RollbackDecision::Recovery
        } else {
            crate::update::rollback_decision(
                candidate_schema,
                max_rollback_schema,
                accepted,
                migration_failed,
                backup,
            )
        };
        println!(
            "{}",
            json!({
                "ok": true,
                "decision": decision.as_str(),
                "ruleVersion": crate::update::ROLLBACK_RULE_VERSION,
                "candidateSchema": candidate_schema,
                "maxRollbackSchema": max_rollback_schema,
                "candidateAcceptedWrites": accepted,
                "migrationFailed": migration_failed,
                "verifiedBackupAvailable": backup,
            })
        );
        return Some(0);
    }
    None
}

/// Bind a Unix RPC socket (mode 0660). A stale socket file is
/// removed; a non-socket file at the path is refused, never
/// unlinked. Parent directory must exist in docker-web mode (the
/// entrypoint owns it); outside Docker it is created for tests.
fn bind_rpc_socket(path: &Path, docker: bool) -> Result<UnixListener, String> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            if docker {
                return Err(format!(
                    "socket directory {} does not exist",
                    parent.display()
                ));
            }
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.file_type().is_socket() {
            std::fs::remove_file(path)
                .map_err(|e| format!("cannot remove stale socket {}: {e}", path.display()))?;
        } else {
            return Err(format!(
                "{} exists and is not a socket; refusing to replace it",
                path.display()
            ));
        }
    }
    let listener =
        UnixListener::bind(path).map_err(|e| format!("cannot bind {}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))
        .map_err(|e| format!("cannot chmod {} 0660: {e}", path.display()))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("cannot set {} nonblocking: {e}", path.display()))?;
    Ok(listener)
}

struct SocketClient {
    stream: UnixStream,
    buffer: Vec<u8>,
    channel: Channel,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|a| a.as_str()) == Some("git-pre-receive-hook") {
        std::process::exit(git::pre_receive_hook());
    }
    if let Some(code) = vault_key_cli(&args) {
        std::process::exit(code);
    }
    if let Some(code) = run_cli_mode(&args) {
        std::process::exit(code);
    }

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(std::env::var("MOLECULE_LOG").unwrap_or_else(|_| "info".to_string()))
        .init();

    unsafe {
        libc::signal(
            libc::SIGTERM,
            handle_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGINT,
            handle_signal as *const () as libc::sighandler_t,
        );
    }

    let dir = data_dir();
    let mut engine = match engine::Engine::open(&dir) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("molecule-engine: failed to start: {err}");
            std::process::exit(1);
        }
    };
    // Automation Studio Phase 2 W6 (OD-18): read the per-launch
    // maintenance token (fd 3) before serving requests. `None` when
    // the engine was started without it — the tick path is then
    // unavailable and only the Admin session path can call
    // `workflow.recover`.
    if let Some(token) = read_maintenance_token() {
        engine.set_maintenance_token(token);
    }
    info!(
        data_dir = %dir.display(),
        secret_store = engine.secret_store.as_str(),
        schema_version = engine.schema_version,
        migrations_applied = ?engine.migrations_applied,
        "molecule-engine started"
    );
    if engine.secret_store == engine::SecretStoreState::DegradedFallback {
        warn!("secret store degraded: {}", engine.secret_store_detail);
    }

    // Docker adapter #35 (D9 item 3a): internal + app RPC Unix
    // sockets join the single-threaded poll loop (no second
    // thread, dispatch serialised exactly as stdio). In
    // docker-web mode both socket paths are mandatory; absent or
    // unbindable fails closed for update purposes (approval /
    // maintenance unavailable, health reports the cause) while
    // the engine keeps serving under the gate decision.
    let docker = engine.is_docker_mode();
    let mut listeners: Vec<(UnixListener, PathBuf, Channel)> = Vec::new();
    let mut socket_errors: Vec<String> = Vec::new();
    for (env_name, channel) in [
        ("MOLECULE_INTERNAL_RPC_SOCKET", Channel::InternalSocket),
        ("MOLECULE_APP_RPC_SOCKET", Channel::AppSocket),
        ("MOLECULE_GIT_RPC_SOCKET", Channel::GitSocket),
        ("MOLECULE_API_RPC_SOCKET", Channel::ApiSocket),
    ] {
        match std::env::var(env_name) {
            Ok(path) if !path.trim().is_empty() => {
                let path = PathBuf::from(path);
                match bind_rpc_socket(&path, docker) {
                    Ok(listener) => {
                        info!(socket = %path.display(), channel = ?channel, "rpc socket listening");
                        listeners.push((listener, path, channel));
                    }
                    Err(e) => socket_errors.push(format!("{env_name}: {e}")),
                }
            }
            _ => {
                // Git socket is optional: absent = transport
                // unavailable, never a startup failure.
                if docker && channel != Channel::GitSocket && channel != Channel::ApiSocket {
                    socket_errors.push(format!("{env_name} is not configured"));
                }
            }
        }
    }
    if !socket_errors.is_empty() {
        let cause = socket_errors.join("; ");
        warn!("rpc socket unavailable: {cause}");
        engine.set_socket_error(Some(cause));
    }
    let sockets_configured = !listeners.is_empty() || docker;

    let stdout = std::io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut stdin_open = true;
    let mut pending: Vec<u8> = Vec::new();
    let mut clients: Vec<SocketClient> = Vec::new();
    let mut chunk = [0u8; 16384];
    // #102 adapter sync cron: scheduler tick in the single-
    // threaded loop (no second thread; a due sync blocks exactly
    // like a manual adapter.sync). Checked every 15 s; tasks are
    // minute-aligned UTC and claim-guarded against double runs.
    let mut last_cron_tick = std::time::Instant::now()
        - std::time::Duration::from_secs(15);
    // #103 adapter webhook pull: due-sync check every 2 s so the
    // 10 s debounce stays near-real-time (claim-guarded, gated).
    let mut last_webhook_tick = std::time::Instant::now()
        - std::time::Duration::from_secs(2);
    // Poll loop: stdin + listener fds + client fds. SIGTERM/SIGINT
    // set SHUTDOWN. Stdin EOF shuts down only when no sockets are
    // configured (Electron stdio); with sockets the engine serves
    // until signalled (the entrypoint supervises it).
    'serve: loop {
        if SHUTDOWN.load(Ordering::SeqCst) {
            info!("shutdown requested (signal)");
            break;
        }
        use std::os::unix::io::AsRawFd;
        let mut pfds: Vec<libc::pollfd> = Vec::new();
        if stdin_open {
            pfds.push(libc::pollfd {
                fd: 0,
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let listener_base = pfds.len();
        for (listener, _, _) in &listeners {
            pfds.push(libc::pollfd {
                fd: listener.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let client_base = pfds.len();
        for client in &clients {
            pfds.push(libc::pollfd {
                fd: client.stream.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        if pfds.is_empty() {
            break;
        }
        let ready = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, 200) };
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            warn!("poll failed: {err}");
            break;
        }
        if last_cron_tick.elapsed() >= std::time::Duration::from_secs(15) {
            last_cron_tick = std::time::Instant::now();
            let out = adapters::cron_scheduler_tick(&engine);
            if out["ran"].as_i64().unwrap_or(0) > 0 {
                info!(cron = %out, "adapter sync cron tick");
            }
        }
        if last_webhook_tick.elapsed() >= std::time::Duration::from_secs(2) {
            last_webhook_tick = std::time::Instant::now();
            let out = adapters::webhook_scheduler_tick(&engine);
            if out["ran"].as_i64().unwrap_or(0) > 0 {
                info!(webhook = %out, "adapter webhook sync tick");
            }
        }
        if ready == 0 {
            continue;
        }
        // Stdin.
        if stdin_open && pfds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            match input.read(&mut chunk) {
                Ok(0) => {
                    stdin_open = false;
                    if !sockets_configured {
                        info!("stdin EOF, shutting down");
                        break 'serve;
                    }
                    info!("stdin EOF; continuing on RPC sockets");
                }
                Ok(n) => {
                    pending.extend_from_slice(&chunk[..n]);
                    while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
                        let line_bytes: Vec<u8> = pending.drain(..=pos).collect();
                        let line = String::from_utf8_lossy(&line_bytes);
                        let line = line.trim_end_matches(['\r', '\n']);
                        if line.trim().is_empty() {
                            continue;
                        }
                        let response = handle_line(&engine, line, Channel::Stdio);
                        let text = serde_json::to_string(&response).unwrap_or_else(|_| {
                            "{\"jsonrpc\":\"2.0\",\"id\":null,\"error\":{\"code\":-32603,\"message\":\"Internal error\"}}".to_string()
                        });
                        if writeln!(out, "{text}").is_err() || out.flush().is_err() {
                            stdin_open = false;
                            if !sockets_configured {
                                break 'serve;
                            }
                            break;
                        }
                    }
                }
                Err(e) => {
                    warn!("stdin read failed: {e}");
                    stdin_open = false;
                    if !sockets_configured {
                        break 'serve;
                    }
                }
            }
        }
        // Accept new socket clients.
        for (i, (listener, _, channel)) in listeners.iter().enumerate() {
            if pfds[listener_base + i].revents & libc::POLLIN == 0 {
                continue;
            }
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(true);
                        clients.push(SocketClient {
                            stream,
                            buffer: Vec::new(),
                            channel: *channel,
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) => {
                        warn!("rpc socket accept failed: {e}");
                        break;
                    }
                }
            }
        }
        // Serve socket clients (indices from the poll snapshot;
        // clients accepted above are served next iteration).
        let polled_clients = pfds.len() - client_base;
        let mut dead: Vec<usize> = Vec::new();
        for i in 0..polled_clients {
            if pfds[client_base + i].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) == 0 {
                continue;
            }
            let channel = clients[i].channel;
            match clients[i].stream.read(&mut chunk) {
                Ok(0) => dead.push(i),
                Ok(n) => {
                    clients[i].buffer.extend_from_slice(&chunk[..n]);
                    if clients[i].buffer.len() > 16 * 1024 * 1024 {
                        dead.push(i);
                        continue;
                    }
                    let mut responses: Vec<String> = Vec::new();
                    while let Some(pos) = clients[i].buffer.iter().position(|b| *b == b'\n') {
                        let line_bytes: Vec<u8> = clients[i].buffer.drain(..=pos).collect();
                        let line = String::from_utf8_lossy(&line_bytes);
                        let line = line.trim_end_matches(['\r', '\n']);
                        if line.trim().is_empty() {
                            continue;
                        }
                        let response = handle_line(&engine, line, channel);
                        responses.push(serde_json::to_string(&response).unwrap_or_else(|_| {
                            "{\"jsonrpc\":\"2.0\",\"id\":null,\"error\":{\"code\":-32603,\"message\":\"Internal error\"}}".to_string()
                        }));
                    }
                    for text in responses {
                        if writeln!(clients[i].stream, "{text}").is_err() {
                            dead.push(i);
                            break;
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => dead.push(i),
            }
        }
        dead.sort_unstable();
        dead.dedup();
        for i in dead.into_iter().rev() {
            clients.remove(i);
        }
    }
    let _ = out.flush();
    // Remove socket files we bound (clean shutdown).
    for (_, path, _) in &listeners {
        let _ = std::fs::remove_file(path);
    }
    info!("molecule-engine stopped");
}
