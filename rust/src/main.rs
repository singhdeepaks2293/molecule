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

fn main() {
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
    let engine = match engine::Engine::open(&dir) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("molecule-engine: failed to start: {err}");
            std::process::exit(1);
        }
    };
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
