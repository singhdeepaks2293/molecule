//! #86 phase 1 real transports: governance first, one real
//! read-only client, honest unavailability for the rest.
//!
//! - Transport mode (`simulated` | `shadow` | `real`) is chosen
//!   when a discovery scope is created (default: the global
//!   default mode at that moment) and FROZEN into the signed
//!   scope document + hash. Changing global settings afterwards
//!   never changes what a signed scope/run does; the run row
//!   records the frozen mode. `shadow` collects read-only from
//!   real devices but its drafts can never be promoted;
//!   `real` drafts promote through the existing SoD path;
//!   `simulated` is the T8 lab behaviour, unchanged.
//! - Per-transport enable flags default OFF. A shadow/real
//!   collection for a disabled transport makes NO connection
//!   and reports unknown/transport_disabled. The kill switch
//!   blocks every shadow/real collection (simulated lab runs
//!   are unaffected: they touch no network).
//! - SSH discovery is a real client (russh, ring crypto):
//!   pinned SHA256 host-key fingerprint verified before auth
//!   (never TOFU), password auth from vault refs only
//!   (<=2 attempts), ONE fixed read-only command
//!   (`show version`), bounded output/time, typed facts parsed
//!   from that output only. No shell, no user-supplied command,
//!   no config, no mutation.
//! - SNMPv3 authPriv, Relay config.apply and NetBox writeback
//!   real transports are NOT available in phase 1 (no audited
//!   SNMPv3 client in tree; Relay worker is read-only and not
//!   in this repo; NetBox/EOS mutation is explicitly out of
//!   phase 1). Their flags exist, default off, and enabling an
//!   unavailable transport is refused — never a fake enable.
//! - Every settings change is admin + confirm:true, audited,
//!   evented and recorded in transport_setting_changes.

use crate::engine::{now_str, Engine, SessionCtx};
use crate::error::ApiError;
use rusqlite::params;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

thread_local! {
    static ACTOR: std::cell::RefCell<Option<SessionCtx>> = const { std::cell::RefCell::new(None) };
}
fn require(e: &Engine, p: &Value, method: &str, perm: &str) -> Result<SessionCtx, ApiError> {
    let actor = ACTOR.with(|a| a.borrow().clone());
    match actor {
        Some(ctx) => {
            if ctx.has(perm) { Ok(ctx) } else {
                Err(ApiError::denied(format!("{method} requires {perm}")))
            }
        }
        None => e.require_session(p, method, Some(perm)),
    }
}
pub fn dispatch_as(e: &Engine, method: &str, p: &Value, ctx: SessionCtx) -> Result<Value, ApiError> {
    ACTOR.with(|a| *a.borrow_mut() = Some(ctx));
    let out = dispatch(e, method, p);
    ACTOR.with(|a| *a.borrow_mut() = None);
    out
}

pub const PERM_READ: &str = "transport:read";
pub const PERM_ADMIN: &str = "transport:admin";
pub const MODES: &[&str] = &["simulated", "shadow", "real"];
/// Fixed read-only SSH command catalogue. Nothing user-supplied
/// is ever sent; adding a command is a code change + review.
pub const SSH_FIXED_COMMANDS: &[&str] = &["show version"];
pub const SSH_OUTPUT_CAP: usize = 128 * 1024;
pub const SSH_ATTEMPT_TIMEOUT_SECS: u64 = 20;

#[derive(Debug, Clone)]
pub struct Settings {
    pub default_mode: String,
    pub kill_switch: bool,
    pub ssh_discovery: bool,
    pub snmpv3_discovery: bool,
    pub relay_config_apply: bool,
    pub netbox_writeback: bool,
    pub updated_by: String,
    pub updated_at: String,
}
impl Settings {
    pub fn enabled(&self, key: &str) -> bool {
        match key {
            "sshDiscovery" => self.ssh_discovery,
            "snmpv3Discovery" => self.snmpv3_discovery,
            "relayConfigApply" => self.relay_config_apply,
            "netboxWriteback" => self.netbox_writeback,
            _ => false,
        }
    }
    fn to_json(&self) -> Value {
        json!({
            "defaultMode": self.default_mode,
            "killSwitch": self.kill_switch,
            "enabled": {
                "sshDiscovery": self.ssh_discovery,
                "snmpv3Discovery": self.snmpv3_discovery,
                "relayConfigApply": self.relay_config_apply,
                "netboxWriteback": self.netbox_writeback,
            },
            "updatedBy": self.updated_by, "updatedAt": self.updated_at,
        })
    }
}

/// Capability registry: what phase 1 can actually do. Enabling
/// an unavailable transport is refused, never faked.
pub fn capability(key: &str) -> Option<(bool, &'static str)> {
    match key {
        "sshDiscovery" => Some((true,
            "real SSH client (russh): pinned host key, vault-ref password auth, fixed 'show version' only")),
        "snmpv3Discovery" => Some((true,
            "real SNMPv3 authPriv client (USM RFC3414/7860 SHA-256/512, AES-128/256-CFB RFC3826): fixed sysDescr/sysObjectID/sysUpTime/sysName OIDs only, vault-ref passphrases, response HMAC verified")),
        "relayConfigApply" => Some((true,
            "Relay config.apply typed ops only (hostname/interface-description/ntp), shadow before canary, flag default off")),
        "netboxWriteback" => Some((true,
            "NetBox conditional writeback: ETag proof-or-cut (304 conditional GET + stale If-Match PATCH must 412) before any approved single-object custom_fields PATCH; flag default off")),
        _ => None,
    }
}
pub const TRANSPORT_KEYS: &[&str] =
    &["sshDiscovery", "snmpv3Discovery", "relayConfigApply", "netboxWriteback"];

pub fn settings(e: &Engine) -> Settings {
    // Fail closed: unreadable settings = simulated, kill switch
    // engaged, everything disabled.
    e.conn.query_row(
        "SELECT default_mode,kill_switch,ssh_discovery,snmpv3_discovery,relay_config_apply,netbox_writeback,updated_by,updated_at FROM transport_settings WHERE id=1",
        [], |r| Ok(Settings {
            default_mode: r.get(0)?, kill_switch: r.get::<_, i64>(1)? != 0,
            ssh_discovery: r.get::<_, i64>(2)? != 0,
            snmpv3_discovery: r.get::<_, i64>(3)? != 0,
            relay_config_apply: r.get::<_, i64>(4)? != 0,
            netbox_writeback: r.get::<_, i64>(5)? != 0,
            updated_by: r.get(6)?, updated_at: r.get(7)?,
        })).unwrap_or(Settings {
            default_mode: "simulated".into(), kill_switch: true,
            ssh_discovery: false, snmpv3_discovery: false,
            relay_config_apply: false, netbox_writeback: false,
            updated_by: "unreadable-fail-closed".into(), updated_at: String::new(),
        })
}

/// Gate for one shadow/real collection. Err(message) means: make
/// NO connection, report unknown with this reason.
pub fn gate(e: &Engine, key: &str) -> Result<Settings, String> {
    let st = settings(e);
    if st.kill_switch {
        return Err("transport kill switch engaged; no connection attempted, outcome unknown".into());
    }
    match capability(key) {
        Some((true, _)) => {}
        Some((false, why)) => return Err(format!("transport {key} {why}; outcome unknown")),
        None => return Err(format!("unknown transport {key}; outcome unknown")),
    }
    if !st.enabled(key) {
        return Err(format!(
            "transport {key} disabled (enable flags default off); no connection attempted, outcome unknown"));
    }
    Ok(st)
}

fn reject_unknown(p: &Value, allowed: &[&str]) -> Result<(), ApiError> {
    if let Some(obj) = p.as_object() {
        for k in obj.keys() {
            if k != "sessionId" && !allowed.contains(&k.as_str()) {
                return Err(ApiError::validation(format!("unknown field: {k}")));
            }
        }
    }
    Ok(())
}
fn emit(e: &Engine, ctx: &SessionCtx, event: &str, extra: Value) {
    let _ = crate::events::emit_aaa(e, event, "transport", "settings", ctx, extra.clone());
    crate::queen::publish_internal(e, event, "transport", "settings", &extra);
}

fn status(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "transport.status", PERM_READ)?;
    reject_unknown(p, &[])?;
    let st = settings(e);
    let transports: Vec<Value> = TRANSPORT_KEYS.iter().map(|k| {
        let (available, note) = capability(k).unwrap();
        json!({"key": k, "enabled": st.enabled(k), "available": available, "note": note})
    }).collect();
    Ok(json!({
        "phase": 3,
        "modes": MODES,
        "modeSemantics": {
            "simulated": "lab targets only, records say simulated:true (T8 behaviour)",
            "shadow": "real read-only collection; drafts are shadow and can never be promoted",
            "real": "real read-only collection; drafts promote via SoD into SoT draft",
            "frozen": "mode is frozen into the signed discovery scope + run; global changes never alter a signed scope",
        },
        "settings": st.to_json(),
        "transports": transports,
        "sshFixedCommands": SSH_FIXED_COMMANDS,
        "sshOutputCapBytes": SSH_OUTPUT_CAP,
        "mutation": "relay config.apply typed ops only when relayConfigApply enabled (default off), shadow first, real canary single-device; NetBox writeback only when netboxWriteback enabled (default off) + ETag proof + approved changeset",
    }))
}

fn settings_set(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "transport.settings.set", PERM_ADMIN)?;
    reject_unknown(p, &["confirm", "defaultMode", "killSwitch", "enabled", "reason"])?;
    if p.get("confirm").and_then(|v| v.as_bool()) != Some(true) {
        return Err(ApiError::validation("confirm:true required to change transport settings"));
    }
    let before = settings(e);
    let mut after = before.clone();
    if let Some(m) = p.get("defaultMode") {
        let m = m.as_str().ok_or_else(|| ApiError::validation("defaultMode must be a string"))?;
        if !MODES.contains(&m) {
            return Err(ApiError::validation("defaultMode must be simulated|shadow|real"));
        }
        after.default_mode = m.to_string();
    }
    if let Some(k) = p.get("killSwitch") {
        after.kill_switch = k.as_bool()
            .ok_or_else(|| ApiError::validation("killSwitch must be a boolean"))?;
    }
    if let Some(en) = p.get("enabled") {
        let en = en.as_object()
            .ok_or_else(|| ApiError::validation("enabled must be an object of transport flags"))?;
        for (k, v) in en {
            let v = v.as_bool()
                .ok_or_else(|| ApiError::validation(format!("enabled.{k} must be a boolean")))?;
            let (available, why) = capability(k).ok_or_else(|| ApiError::validation(
                format!("unknown transport {k}; known: {}", TRANSPORT_KEYS.join(", "))))?;
            if v && !available {
                return Err(ApiError::validation(format!(
                    "transport {k} cannot be enabled: {why}")));
            }
            match k.as_str() {
                "sshDiscovery" => after.ssh_discovery = v,
                "snmpv3Discovery" => after.snmpv3_discovery = v,
                "relayConfigApply" => after.relay_config_apply = v,
                "netboxWriteback" => after.netbox_writeback = v,
                _ => unreachable!(),
            }
        }
    }
    let reason = p.get("reason").and_then(|v| v.as_str()).unwrap_or_default();
    if reason.len() > 512 { return Err(ApiError::validation("reason <= 512 chars")); }
    after.updated_by = ctx.username.clone();
    after.updated_at = now_str();
    let change_id = uuid::Uuid::new_v4().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE transport_settings SET default_mode=?1,kill_switch=?2,ssh_discovery=?3,snmpv3_discovery=?4,relay_config_apply=?5,netbox_writeback=?6,updated_by=?7,updated_at=?8 WHERE id=1",
            params![after.default_mode, after.kill_switch as i64,
                    after.ssh_discovery as i64, after.snmpv3_discovery as i64,
                    after.relay_config_apply as i64, after.netbox_writeback as i64,
                    after.updated_by, after.updated_at])?;
        e.conn.execute(
            "INSERT INTO transport_setting_changes(id,before_json,after_json,reason,changed_by,changed_at) VALUES(?1,?2,?3,?4,?5,?6)",
            params![change_id, before.to_json().to_string(), after.to_json().to_string(),
                    reason, ctx.username, after.updated_at])?;
        emit(e, &ctx, "transport.settings.changed",
             json!({"state": after.default_mode, "killSwitch": after.kill_switch,
                    "changeId": change_id}));
        if before.kill_switch != after.kill_switch {
            emit(e, &ctx, "transport.killswitch.changed",
                 json!({"state": if after.kill_switch { "engaged" } else { "released" },
                        "changeId": change_id}));
        }
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "transport.settings.set", "settings", "success", reason);
    status(e, &json!({"sessionId": p.get("sessionId").cloned().unwrap_or(Value::Null)}))
        .or_else(|_| Ok(json!({"settings": after.to_json(), "changeId": change_id})))
}

fn changes_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "transport.changes.list", PERM_READ)?;
    reject_unknown(p, &["limit"])?;
    let n = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50);
    if !(1..=200).contains(&n) { return Err(ApiError::validation("limit must be 1..=200")); }
    let mut st = e.conn.prepare(
        "SELECT id,before_json,after_json,reason,changed_by,changed_at FROM transport_setting_changes ORDER BY changed_at DESC,id DESC LIMIT ?1")?;
    let items = st.query_map(params![n], |r| Ok(json!({
        "id": r.get::<_, String>(0)?,
        "before": serde_json::from_str::<Value>(&r.get::<_, String>(1)?).unwrap_or(Value::Null),
        "after": serde_json::from_str::<Value>(&r.get::<_, String>(2)?).unwrap_or(Value::Null),
        "reason": r.get::<_, String>(3)?, "changedBy": r.get::<_, String>(4)?,
        "changedAt": r.get::<_, String>(5)?,
    })))?.collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"items": items}))
}

// ---------------------------------------------------------------- SSH client
pub struct SshOutcome {
    pub state: &'static str, // discovered | unknown | failed
    pub auth_attempts: i64,
    pub facts: Option<Value>,
    pub message: String,
}

struct PinHandler {
    pin: String,
    observed: Arc<Mutex<Option<String>>>,
}
fn normalize_pin(pin: &str) -> String {
    pin.trim().trim_end_matches('=').to_string()
}
impl russh::client::Handler for PinHandler {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // Pin is a plain host-key fingerprint; a certificate is
        // never accepted against it in phase 1.
        let fp = match key {
            russh::keys::PublicKeyOrCertificate::PublicKey { key, .. } =>
                key.fingerprint(russh::keys::ssh_key::HashAlg::Sha256).to_string(),
            russh::keys::PublicKeyOrCertificate::Certificate(_) =>
                "certificate-not-pinned".to_string(),
        };
        let ok = normalize_pin(&fp) == normalize_pin(&self.pin);
        *self.observed.lock().unwrap() = Some(fp);
        Ok(ok)
    }
}

async fn ssh_attempt(
    addr: SocketAddr, pin: &str, username: &str, password: &str,
    observed: Arc<Mutex<Option<String>>>,
) -> Result<String, String> {
    let config = Arc::new(russh::client::Config {
        inactivity_timeout: Some(Duration::from_secs(5)),
        ..Default::default()
    });
    let handler = PinHandler { pin: pin.to_string(), observed };
    let mut session = russh::client::connect(config, addr, handler).await
        .map_err(|err| format!("ssh connect failed: {err}"))?;
    let auth = session.authenticate_password(username, password).await
        .map_err(|err| format!("ssh auth error: {err}"))?;
    if !auth.success() {
        return Err("ssh password authentication rejected".into());
    }
    let mut out = String::new();
    for cmd in SSH_FIXED_COMMANDS {
        let mut channel = session.channel_open_session().await
            .map_err(|err| format!("ssh channel failed: {err}"))?;
        channel.exec(true, *cmd).await
            .map_err(|err| format!("ssh exec '{cmd}' failed: {err}"))?;
        loop {
            match channel.wait().await {
                Some(russh::ChannelMsg::Data { data }) => {
                    if out.len() + data.len() > SSH_OUTPUT_CAP {
                        return Err(format!(
                            "ssh output exceeded {SSH_OUTPUT_CAP} byte cap; facts unknown"));
                    }
                    out.push_str(&String::from_utf8_lossy(&data));
                }
                Some(russh::ChannelMsg::Eof) | Some(russh::ChannelMsg::Close) | None => break,
                Some(_) => {}
            }
        }
    }
    let _ = session.disconnect(russh::Disconnect::ByApplication, "", "English").await;
    Ok(out)
}

/// Real SSH facts collection. Passwords are vault-resolved by the
/// caller (<=2, auth cap); each gets one fresh connection so the
/// host-key pin is verified before every auth attempt.
pub fn ssh_collect(addr: SocketAddr, pin: &str, username: &str, passwords: &[String]) -> SshOutcome {
    if passwords.is_empty() {
        return SshOutcome { state: "unknown", auth_attempts: 0, facts: None,
            message: "no vault credential resolved; facts unknown".into() };
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all().build() {
        Ok(r) => r,
        Err(err) => return SshOutcome { state: "unknown", auth_attempts: 0, facts: None,
            message: format!("ssh runtime unavailable ({err}); facts unknown") },
    };
    let mut attempts = 0i64;
    let mut last_err = String::new();
    for password in passwords.iter().take(2) {
        attempts += 1;
        let observed = Arc::new(Mutex::new(None));
        let result = runtime.block_on(async {
            tokio::time::timeout(
                Duration::from_secs(SSH_ATTEMPT_TIMEOUT_SECS),
                ssh_attempt(addr, pin, username, password, observed.clone()),
            ).await
        });
        let seen = observed.lock().unwrap().clone();
        if let Some(fp) = &seen {
            if normalize_pin(fp) != normalize_pin(pin) {
                return SshOutcome { state: "failed", auth_attempts: 0, facts: None,
                    message: format!(
                        "SSH host key fingerprint {fp} does not match OOB pin; refused before auth") };
            }
        }
        match result {
            Ok(Ok(text)) => {
                let facts = parse_show_version(&text);
                if facts.as_object().map(|o| o.is_empty()).unwrap_or(true) {
                    return SshOutcome { state: "unknown", auth_attempts: attempts, facts: None,
                        message: "ssh 'show version' returned no parseable typed facts; outcome unknown".into() };
                }
                return SshOutcome { state: "discovered", auth_attempts: attempts,
                    facts: Some(facts),
                    message: "real ssh fixed-command typed facts collected; draft pending SoD promotion".into() };
            }
            Ok(Err(err)) => {
                // Auth rejection: try the next vault ref (cap 2).
                // Connect/other errors: outcome unknown, stop.
                if err.contains("authentication rejected") {
                    last_err = err;
                    continue;
                }
                return SshOutcome { state: "unknown", auth_attempts: attempts, facts: None,
                    message: format!("{err}; outcome unknown") };
            }
            Err(_) => return SshOutcome { state: "unknown", auth_attempts: attempts, facts: None,
                message: format!(
                    "ssh collection timed out after {SSH_ATTEMPT_TIMEOUT_SECS}s; outcome unknown") },
        }
    }
    SshOutcome { state: "failed", auth_attempts: attempts, facts: None,
        message: format!("{last_err} after {attempts} vault-ref attempts (cap)") }
}

/// Typed facts from `show version` output only (EOS/IOS/generic
/// key:value). Anything unrecognised is omitted, never invented.
pub fn parse_show_version(text: &str) -> Value {
    let mut facts = serde_json::Map::new();
    let mut put = |k: &str, v: &str| {
        let v = v.trim().trim_matches('"').trim();
        if !v.is_empty() && v.len() <= 256 && !facts.contains_key(k) {
            facts.insert(k.to_string(), json!(v));
        }
    };
    for line in text.lines() {
        let l = line.trim();
        let lower = l.to_lowercase();
        if let Some(rest) = lower.strip_prefix("hostname ") {
            put("hostname", &l[l.len() - rest.len()..]);
        } else if lower.starts_with("serial number") || lower.starts_with("serial:") {
            if let Some((_, v)) = l.split_once(':') { put("serial", v); }
        } else if lower.starts_with("processor board id") {
            if let Some(v) = l.split_whitespace().last() { put("serial", v); }
        } else if lower.starts_with("software image version") || lower.starts_with("eos version") {
            if let Some((_, v)) = l.split_once(':') { put("osVersion", v); }
        } else if lower.contains("cisco ios") && lower.contains("version") {
            put("vendor", "Cisco");
            if let Some(pos) = lower.rfind("version") {
                let v = l[pos + "version".len()..].trim().trim_start_matches(':').trim();
                let v = v.split([',', ' ']).next().unwrap_or_default();
                put("osVersion", v);
            }
        } else if lower.starts_with("arista ") {
            put("vendor", "Arista");
            if let Some(model) = l.split_whitespace().nth(1) { put("model", model); }
        } else if lower.starts_with("cisco ") && lower.contains("processor") {
            put("vendor", "Cisco");
            if let Some(model) = l.split_whitespace().nth(1) { put("model", model); }
        } else if lower.ends_with("uptime is") || lower.contains(" uptime is ") {
            if let Some(host) = l.split_whitespace().next() { put("hostname", host); }
        } else if lower.starts_with("model") && l.contains(':') {
            if let Some((_, v)) = l.split_once(':') { put("model", v); }
        }
    }
    Value::Object(facts)
}

pub fn dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "transport.status" => status(e, p),
        "transport.settings.set" => settings_set(e, p),
        "transport.changes.list" => changes_list(e, p),
        _ => Err(ApiError::validation(format!("unknown transport method {method}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc as StdArc;

    #[test]
    fn parse_eos_and_ios() {
        let eos = "Arista DCS-7050SX-64\nHardware version: 01.00\nSerial number: JPE12345678\nSoftware image version: 4.28.0F\n";
        let f = parse_show_version(eos);
        assert_eq!(f["vendor"], "Arista");
        assert_eq!(f["model"], "DCS-7050SX-64");
        assert_eq!(f["serial"], "JPE12345678");
        assert_eq!(f["osVersion"], "4.28.0F");
        let ios = "Cisco IOS Software, C2960 Software, Version 15.2(2)E7, RELEASE\nsw1 uptime is 3 weeks\ncisco WS-C2960-24TT-L processor with 65536K bytes\nProcessor board ID FOC1234X5YZ\n";
        let f = parse_show_version(ios);
        assert_eq!(f["vendor"], "Cisco");
        assert_eq!(f["hostname"], "sw1");
        assert_eq!(f["serial"], "FOC1234X5YZ");
        assert_eq!(parse_show_version("hello world"), json!({}));
    }

    #[derive(Clone)]
    struct SshFixture;
    impl russh::server::Server for SshFixture {
        type Handler = Self;
        fn new_client(&mut self, _: Option<SocketAddr>) -> Self { self.clone() }
    }
    impl russh::server::Handler for SshFixture {
        type Error = russh::Error;
        async fn auth_password(&mut self, user: &str, password: &str)
            -> Result<russh::server::Auth, Self::Error> {
            Ok(if user == "netops" && password == "fixture-pass" {
                russh::server::Auth::Accept
            } else {
                russh::server::Auth::Reject { proceed_with_methods: None, partial_success: false }
            })
        }
        async fn channel_open_session(&mut self, _c: russh::Channel<russh::server::Msg>,
            reply: russh::server::ChannelOpenHandle,
            _s: &mut russh::server::Session) -> Result<(), Self::Error> {
            reply.accept().await; Ok(())
        }
        async fn exec_request(&mut self, channel: russh::ChannelId, data: &[u8],
            session: &mut russh::server::Session) -> Result<(), Self::Error> {
            let cmd = String::from_utf8_lossy(data).to_string();
            assert_eq!(cmd, "show version", "only the fixed command may be sent");
            session.data(channel,
                "Arista DCS-7050SX-64\nSerial number: JPE12345678\nSoftware image version: 4.28.0F\n")?;
            session.exit_status_request(channel, 0)?;
            session.eof(channel)?;
            session.close(channel)?;
            Ok(())
        }
    }

    #[test]
    fn ssh_real_client_pin_auth_facts() {
        // Real russh server on loopback (unit-level: discovery
        // scopes refuse loopback, so this exercises the client
        // directly). Verifies pin match, pin mismatch refusal
        // before auth, auth cap and fixed-command facts.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all().build().unwrap();
        let host_key = russh::keys::PrivateKey::random(
            &mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
        let pin = host_key.public_key()
            .fingerprint(russh::keys::ssh_key::HashAlg::Sha256).to_string();
        let config = StdArc::new(russh::server::Config {
            auth_rejection_time: Duration::from_millis(10),
            auth_rejection_time_initial: Some(Duration::from_millis(0)),
            keys: vec![host_key],
            ..Default::default()
        });
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            runtime.block_on(async move {
                let socket = tokio::net::TcpListener::from_std(listener).unwrap();
                let mut fixture = SshFixture;
                use russh::server::Server as _;
                let _ = fixture.run_on_socket(config, &socket).await;
            });
        });
        std::thread::sleep(Duration::from_millis(200));

        let ok = ssh_collect(addr, &pin, "netops", &["fixture-pass".to_string()]);
        assert_eq!(ok.state, "discovered", "{}", ok.message);
        assert_eq!(ok.facts.unwrap()["serial"], "JPE12345678");

        let bad_pin = ssh_collect(addr, "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "netops", &["fixture-pass".to_string()]);
        assert_eq!(bad_pin.state, "failed");
        assert_eq!(bad_pin.auth_attempts, 0);
        assert!(bad_pin.message.contains("does not match OOB pin"), "{}", bad_pin.message);

        let bad_auth = ssh_collect(addr, &pin, "netops",
            &["wrong-1".to_string(), "wrong-2".to_string(), "fixture-pass".to_string()]);
        assert_eq!(bad_auth.state, "failed");
        assert_eq!(bad_auth.auth_attempts, 2, "auth cap is 2 even with 3 refs");

        drop(server);
    }
}
