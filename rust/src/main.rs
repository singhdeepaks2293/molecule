//! molecule-engine — Molecule local-first AAA engine (Phase C).
//!
//! Transport: stdio, one JSON-RPC 2.0 request per line (NDJSON).
//! Responses are one JSON object per line, matched by `id`.
//! All responses carry the v1 `ApiResult` envelope (`apiVersion: "1"`)
//! as the JSON-RPC `result`, except malformed requests and unknown
//! methods, which are JSON-RPC errors. Logs go to stderr only — stdout
//! is the NDJSON channel and must never carry log lines, and no log line
//! ever contains a secret, token, password, TOTP code, or recovery code.

mod checks;
mod crypto;
mod elasticsearch;
mod engine;
mod error;
mod events;
mod handlers;
mod itsm;
mod itsm_step10;
mod itsm_step12;
mod itsm_step4;
mod itsm_step7;
mod itsm_step8;
mod itsm_step9;
mod kafka;
mod migrations;
mod relay;
mod search;
mod secret_scan;
mod update;
mod vault;
mod workflow;

use std::{
    io::{BufWriter, Read, Write},
    path::PathBuf,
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

fn handle_line(engine: &engine::Engine, line: &str) -> Value {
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
    let params = req
        .get("params")
        .cloned()
        .unwrap_or_else(|| Value::Object(Default::default()));
    if !params.is_object() {
        return jsonrpc_error(&id, -32602, "Invalid params: params must be an object");
    }
    info!(method = method, "rpc request");
    match handlers::dispatch(engine, method, &params) {
        Ok(data) => jsonrpc_result(&id, api_ok(data)),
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

fn main() {
    // Self-update #35 (Q3/Q6): `--verify-db <path>` verifies a
    // SQLite backup file (open read-only, integrity + foreign-key
    // checks) and exits — the supervisor uses it to verify the
    // pre-migration backup before the new engine is allowed to
    // migrate, and to confirm a backup is restorable before a
    // schema-aware rollback restores it. Runs before the engine
    // opens (no DB, no stdio channel); stdout carries exactly one
    // line (`ok` or `fail: <reason>`) so the supervisor can parse
    // it, and the exit code is 0 / 1.
    {
        let args: Vec<String> = std::env::args().collect();
        if let Some(code) = vault_key_cli(&args) {
            std::process::exit(code);
        }
        if let Some(pos) = args.iter().position(|a| a == "--verify-db") {
            let Some(path) = args.get(pos + 1) else {
                eprintln!("molecule-engine: --verify-db requires a path");
                std::process::exit(2);
            };
            match crate::update::verify_db_file(std::path::Path::new(path)) {
                (true, _) => {
                    println!("ok");
                    std::process::exit(0);
                }
                (false, detail) => {
                    println!("fail: {detail}");
                    std::process::exit(1);
                }
            }
        }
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

    let stdout = std::io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let stdin = std::io::stdin();
    let mut input = stdin.lock();

    // Blocking stdin with a poll loop so SIGTERM/SIGINT (which set the
    // SHUTDOWN flag) is honoured promptly instead of only on the next
    // line of input, and stdin EOF shuts the engine down cleanly.
    let mut pending: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if SHUTDOWN.load(Ordering::SeqCst) {
            info!("shutdown requested (signal)");
            break;
        }
        let mut pfd = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut pfd, 1, 200) };
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            warn!("stdin poll failed: {err}");
            break;
        }
        if ready == 0 {
            continue; // timeout: re-check the shutdown flag
        }
        if pfd.revents & (libc::POLLIN | libc::POLLHUP) == 0 {
            if pfd.revents & libc::POLLERR != 0 {
                break;
            }
            continue;
        }
        match input.read(&mut chunk) {
            Ok(0) => {
                info!("stdin EOF, shutting down");
                break;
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
                    let response = handle_line(&engine, line);
                    let text = serde_json::to_string(&response)
                        .unwrap_or_else(|_| "{\"jsonrpc\":\"2.0\",\"id\":null,\"error\":{\"code\":-32603,\"message\":\"Internal error\"}}".to_string());
                    if writeln!(out, "{text}").is_err() || out.flush().is_err() {
                        break;
                    }
                }
            }
            Err(e) => {
                warn!("stdin read failed: {e}");
                break;
            }
        }
    }
    let _ = out.flush();
    info!("molecule-engine stopped");
}
