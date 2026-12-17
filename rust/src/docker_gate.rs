//! Docker adapter (issue #35, Phase 2) — engine-side durable gate,
//! startup-consistency attestation verification, and the strict
//! maintenance write gate (plan D2/D6/D9).
//!
//! The control volume (mounted read-only into the app container,
//! read-write only for the sidecar) carries:
//! - `update-gate.json` — the durable gate file (presence gates);
//! - `startup-attestation.json` — signed attestation, format v1
//!   (exact bound fields, D6);
//! - `adoption-marker.json` — deployment identity, adoption record
//!   hash, public-key fingerprint, control-volume identity;
//! - `update-public-key.hex` — the sidecar's Ed25519 public key
//!   (64 lowercase hex chars; a JSON wrapper or raw 32-byte file
//!   under the `.json`/`.bin`/`.pub` names is also accepted so the
//!   sidecar's exact writer choice cannot silently break loading —
//!   the fingerprint check against marker + attestation is what
//!   binds the key, not the filename).
//!
//! Invariant (D9 item 1): an adopted deployment with missing,
//! inaccessible, inconsistent, or unverifiable adoption evidence
//! remains gated until operator reconciliation. Gate absence alone
//! never authorizes ordinary writes; normal startup requires
//! marker + attestation + database triple consistency.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

pub const GATE_FILE: &str = "update-gate.json";
pub const ATTESTATION_FILE: &str = "startup-attestation.json";
pub const MARKER_FILE: &str = "adoption-marker.json";
pub const PUBLIC_KEY_FILES: &[&str] = &[
    "update-public-key.hex",
    "update-public-key.json",
    "update-public-key.bin",
    "update-public-key.pub",
    "public-key.hex",
    "ed25519-public-key.hex",
];

pub const DEPLOYMENT_MODE_DOCKER: &str = "docker-web";

// ---------------------------------------------------------------------------
// Canonical JSON (D6): UTF-8, keys sorted lexicographically at every
// level, no whitespace, integers in decimal, strings JSON-escaped
// minimally. Non-integer numbers are rejected wherever canonical
// form is required (attestation signing bytes, maintenance payload
// hash — Qwen observation 1: the same canonical rules everywhere).
// ---------------------------------------------------------------------------

pub fn canonical_json(value: &Value) -> Result<String, String> {
    let mut out = String::new();
    write_canonical(value, &mut out)?;
    Ok(out)
}

fn write_canonical(value: &Value, out: &mut String) -> Result<(), String> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.push_str(&i.to_string());
            } else if let Some(u) = n.as_u64() {
                out.push_str(&u.to_string());
            } else {
                return Err(format!(
                    "non-integer number {n} is not allowed in canonical JSON"
                ));
            }
        }
        Value::String(s) => write_canonical_string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical_string(key, out);
                out.push(':');
                write_canonical(&map[*key], out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

/// Minimal escaping: only `"`, `\`, and control characters are
/// escaped (`\b \f \n \r \t`, otherwise `\u00xx` lowercase hex).
/// Everything else, including non-ASCII, is emitted as raw UTF-8.
fn write_canonical_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

// ---------------------------------------------------------------------------
// Strict JSON parsing for control-volume files: duplicate object
// keys at any level are invalid (never silently last-wins), numbers
// must be integers in decimal form (no fraction/exponent), and
// trailing content is refused. `serde_json::from_str` cannot detect
// duplicates, so the raw bytes are parsed here.
// ---------------------------------------------------------------------------

pub fn parse_strict_json(raw: &str) -> Result<Value, String> {
    let mut p = StrictParser {
        bytes: raw.as_bytes(),
        pos: 0,
    };
    p.skip_ws();
    let v = p.parse_value(0)?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err("trailing content after JSON value".to_string());
    }
    Ok(v)
}

struct StrictParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> StrictParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\n' | b'\r')
        {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Result<u8, String> {
        self.bytes
            .get(self.pos)
            .copied()
            .ok_or_else(|| "unexpected end of JSON".to_string())
    }

    fn parse_value(&mut self, depth: usize) -> Result<Value, String> {
        if depth > 64 {
            return Err("JSON nesting too deep".to_string());
        }
        match self.peek()? {
            b'{' => self.parse_object(depth),
            b'[' => self.parse_array(depth),
            b'"' => Ok(Value::String(self.parse_string()?)),
            b't' => self.parse_literal("true", Value::Bool(true)),
            b'f' => self.parse_literal("false", Value::Bool(false)),
            b'n' => self.parse_literal("null", Value::Null),
            b'-' | b'0'..=b'9' => self.parse_integer(),
            c => Err(format!("unexpected byte 0x{c:02x} in JSON")),
        }
    }

    fn parse_literal(&mut self, lit: &str, value: Value) -> Result<Value, String> {
        if self.bytes[self.pos..].starts_with(lit.as_bytes()) {
            self.pos += lit.len();
            Ok(value)
        } else {
            Err(format!("invalid JSON literal, expected {lit}"))
        }
    }

    fn parse_integer(&mut self) -> Result<Value, String> {
        let start = self.pos;
        if self.peek()? == b'-' {
            self.pos += 1;
        }
        match self.peek()? {
            b'0' => self.pos += 1,
            b'1'..=b'9' => {
                while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                    self.pos += 1;
                }
            }
            _ => return Err("invalid JSON number".to_string()),
        }
        if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'.' | b'e' | b'E') {
            return Err("non-integer number is not allowed here".to_string());
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "invalid number encoding".to_string())?;
        if let Ok(i) = text.parse::<i64>() {
            Ok(json!(i))
        } else if let Ok(u) = text.parse::<u64>() {
            Ok(json!(u))
        } else {
            Err(format!("integer {text} out of range"))
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.peek()? != b'"' {
            return Err("expected JSON string".to_string());
        }
        self.pos += 1;
        let mut out = String::new();
        loop {
            let b = self.peek()?;
            match b {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let esc = self.peek()?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let cp = self.parse_hex4()?;
                            if (0xd800..0xdc00).contains(&cp) {
                                // High surrogate: a low surrogate must follow.
                                if self.bytes[self.pos..].starts_with(b"\\u") {
                                    self.pos += 2;
                                    let lo = self.parse_hex4()?;
                                    if !(0xdc00..0xe000).contains(&lo) {
                                        return Err("invalid surrogate pair".to_string());
                                    }
                                    let c = 0x10000 + ((cp - 0xd800) << 10) + (lo - 0xdc00);
                                    out.push(
                                        char::from_u32(c)
                                            .ok_or_else(|| "invalid code point".to_string())?,
                                    );
                                } else {
                                    return Err("unpaired high surrogate".to_string());
                                }
                            } else if (0xdc00..0xe000).contains(&cp) {
                                return Err("unpaired low surrogate".to_string());
                            } else {
                                out.push(
                                    char::from_u32(cp)
                                        .ok_or_else(|| "invalid code point".to_string())?,
                                );
                            }
                        }
                        _ => return Err("invalid string escape".to_string()),
                    }
                }
                0x00..=0x1f => return Err("unescaped control character in string".to_string()),
                _ => {
                    // Copy one UTF-8 scalar.
                    let rest = std::str::from_utf8(&self.bytes[self.pos..])
                        .map_err(|_| "invalid UTF-8 in JSON string".to_string())?;
                    let c = rest
                        .chars()
                        .next()
                        .ok_or_else(|| "unexpected end of JSON string".to_string())?;
                    out.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u32, String> {
        if self.pos + 4 > self.bytes.len() {
            return Err("truncated \\u escape".to_string());
        }
        let text = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
            .map_err(|_| "invalid \\u escape".to_string())?;
        let v = u32::from_str_radix(text, 16).map_err(|_| "invalid \\u escape".to_string())?;
        self.pos += 4;
        Ok(v)
    }

    fn parse_object(&mut self, depth: usize) -> Result<Value, String> {
        self.pos += 1; // '{'
        let mut map = Map::new();
        self.skip_ws();
        if self.peek()? == b'}' {
            self.pos += 1;
            return Ok(Value::Object(map));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            if map.contains_key(&key) {
                return Err(format!("duplicate field '{key}'"));
            }
            self.skip_ws();
            if self.peek()? != b':' {
                return Err("expected ':' in JSON object".to_string());
            }
            self.pos += 1;
            self.skip_ws();
            let value = self.parse_value(depth + 1)?;
            map.insert(key, value);
            self.skip_ws();
            match self.peek()? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    return Ok(Value::Object(map));
                }
                _ => return Err("expected ',' or '}' in JSON object".to_string()),
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<Value, String> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek()? == b']' {
            self.pos += 1;
            return Ok(Value::Array(items));
        }
        loop {
            self.skip_ws();
            items.push(self.parse_value(depth + 1)?);
            self.skip_ws();
            match self.peek()? {
                b',' => self.pos += 1,
                b']' => {
                    self.pos += 1;
                    return Ok(Value::Array(items));
                }
                _ => return Err("expected ',' or ']' in JSON array".to_string()),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Hex / hash helpers
// ---------------------------------------------------------------------------

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Decode hex; `lowercase_only` enforces the canonical lowercase
/// form required for attestation hashes/signatures.
pub fn hex_decode(s: &str, lowercase_only: bool) -> Result<Vec<u8>, String> {
    if !s.len().is_multiple_of(2) {
        return Err("odd-length hex string".to_string());
    }
    let nibble = |c: u8| -> Result<u8, String> {
        match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            b'A'..=b'F' if !lowercase_only => Ok(c - b'A' + 10),
            _ => Err(format!("invalid hex character '{}'", c as char)),
        }
    };
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(s.len() / 2);
    for pair in bytes.chunks(2) {
        out.push((nibble(pair[0])? << 4) | nibble(pair[1])?);
    }
    Ok(out)
}

pub fn sha256_hex_bytes(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex_encode(&hasher.finalize())
}

pub fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Ed25519 verification (ring). `public_key` is the raw 32-byte key.
pub fn ed25519_verify(public_key: &[u8; 32], message: &[u8], signature: &[u8]) -> bool {
    let key = ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public_key);
    key.verify(message, signature).is_ok()
}

// ---------------------------------------------------------------------------
// Control-volume evidence
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Marker {
    pub deployment_id: String,
    pub adoption_record_hash: String,
    pub public_key_fingerprint: String,
    pub control_volume_id: String,
}

#[derive(Debug, Clone)]
pub struct DbOperationEvidence {
    pub operation_id: Option<String>,
    pub operation_state: String,
    pub operation_terminal: bool,
    pub schema_version: i64,
    pub instance_id: String,
    pub source: String,
    pub observed_at: String,
}

#[derive(Debug, Clone)]
pub struct Attestation {
    pub attestation_seq: i64,
    pub deployment_id: String,
    pub adoption_record_hash: String,
    pub public_key_fingerprint: String,
    pub control_volume_id: String,
    pub journal_seq: i64,
    pub journal_head_hash: String,
    pub operation_id: Option<String>,
    pub operation_state: String,
    pub operation_terminal: bool,
    pub db_evidence: DbOperationEvidence,
    pub gate_state: String, // "set" | "absent"
    pub issued_at: String,
    /// The full parsed object (for canonical re-signing checks).
    pub raw: Value,
}

impl Attestation {
    pub fn summary_json(&self) -> Value {
        json!({
            "attestationSeq": self.attestation_seq,
            "deploymentId": self.deployment_id,
            "journalSeq": self.journal_seq,
            "journalHeadHash": self.journal_head_hash,
            "operationId": self.operation_id,
            "operationState": self.operation_state,
            "operationTerminal": self.operation_terminal,
            "gateState": self.gate_state,
            "issuedAt": self.issued_at,
        })
    }
}

/// Database evidence read read-only at startup (or from the live
/// connection on gate recheck).
#[derive(Debug, Clone, Default)]
pub struct DbEvidence {
    pub present: bool,
    pub instance_id: Option<String>,
    pub schema_version: Option<i64>,
    pub latest_operation_id: Option<String>,
    pub latest_operation_state: Option<String>,
    /// #104: user rows in DB (None = table absent/unreadable).
    /// Zero users + zero update operations + zero control evidence
    /// proves a fresh unadopted install that restarted before the
    /// first admin was created — still fresh, not gated.
    pub user_count: Option<i64>,
    pub update_operation_count: Option<i64>,
    pub error: Option<String>,
}

impl DbEvidence {
    pub fn latest_state_or_none(&self) -> &str {
        self.latest_operation_state.as_deref().unwrap_or("none")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateDecision {
    /// Not Docker/web mode: no durable gate (Electron Phase 1).
    NotDocker,
    /// All adoption + data evidence absent: explicit first-install
    /// initialization only, unadopted, updates unavailable.
    Fresh,
    /// Adopted, gate absent, marker + attestation + database
    /// triple-consistent terminal state: normal startup.
    Normal,
    /// Gate present and attestation `gateState: set` with every
    /// deployment binding verified: gated maintenance.
    GatedConsistent,
    /// Anything else: fail closed gated (mismatch window,
    /// missing/unreadable/inconsistent evidence, ...).
    GatedInconsistent,
}

impl GateDecision {
    pub fn as_str(&self) -> &'static str {
        match self {
            GateDecision::NotDocker => "not-docker",
            GateDecision::Fresh => "fresh",
            GateDecision::Normal => "normal",
            GateDecision::GatedConsistent => "gated",
            GateDecision::GatedInconsistent => "gated-inconsistent",
        }
    }
    pub fn is_gated(&self) -> bool {
        matches!(
            self,
            GateDecision::GatedConsistent | GateDecision::GatedInconsistent
        )
    }
}

#[derive(Debug, Clone)]
pub struct GateState {
    pub deployment_mode: String,
    pub control_dir: Option<PathBuf>,
    pub decision: GateDecision,
    pub reasons: Vec<String>,
    pub gate_present: Option<bool>,
    pub gate_operation_id: Option<String>,
    pub marker: Option<Marker>,
    pub attestation: Option<Attestation>,
    pub public_key: Option<[u8; 32]>,
    pub public_key_fingerprint: Option<String>,
    pub db_evidence: DbEvidence,
    /// Set by `main` when a required RPC socket cannot be bound:
    /// approval/maintenance unavailable, health reports the cause.
    pub socket_error: Option<String>,
}

impl GateState {
    pub fn not_docker() -> Self {
        Self {
            deployment_mode: std::env::var("MOLECULE_DEPLOYMENT_MODE")
                .unwrap_or_else(|_| "electron".to_string()),
            control_dir: None,
            decision: GateDecision::NotDocker,
            reasons: Vec::new(),
            gate_present: None,
            gate_operation_id: None,
            marker: None,
            attestation: None,
            public_key: None,
            public_key_fingerprint: None,
            db_evidence: DbEvidence::default(),
            socket_error: None,
        }
    }

    pub fn is_docker(&self) -> bool {
        self.deployment_mode == DEPLOYMENT_MODE_DOCKER
    }

    pub fn is_gated(&self) -> bool {
        self.decision.is_gated()
    }

    pub fn status_json(&self, denied_writes: u64) -> Value {
        json!({
            "deploymentMode": self.deployment_mode,
            "decision": self.decision.as_str(),
            "gated": self.is_gated(),
            "gatePresent": self.gate_present,
            "gateOperationId": self.gate_operation_id,
            "reasons": self.reasons,
            "controlDir": self.control_dir.as_ref().map(|p| p.display().to_string()),
            "deploymentId": self.marker.as_ref().map(|m| m.deployment_id.clone()),
            "controlVolumeId": self.marker.as_ref().map(|m| m.control_volume_id.clone()),
            "publicKeyFingerprint": self.public_key_fingerprint,
            "attestation": self.attestation.as_ref().map(|a| a.summary_json()),
            "attestationRaw": self.attestation.as_ref().map(|a| a.raw.clone()),
            "dbEvidence": {
                "present": self.db_evidence.present,
                "instanceId": self.db_evidence.instance_id,
                "schemaVersion": self.db_evidence.schema_version,
                "latestOperationId": self.db_evidence.latest_operation_id,
                "latestOperationState": self.db_evidence.latest_operation_state,
            },
            "socketError": self.socket_error,
            "deniedWriteCount": denied_writes,
        })
    }
}

pub fn deployment_mode() -> String {
    std::env::var("MOLECULE_DEPLOYMENT_MODE").unwrap_or_else(|_| "electron".to_string())
}

pub fn is_docker_mode() -> bool {
    deployment_mode() == DEPLOYMENT_MODE_DOCKER
}

/// Read a control file: `Ok(None)` = absent, `Err` = present but
/// unreadable (inconsistent evidence, never treated as absent).
fn read_control_file(dir: &Path, name: &str) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(dir.join(name)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{name} unreadable: {e}")),
    }
}

fn parse_marker(raw: &[u8]) -> Result<Marker, String> {
    let text = std::str::from_utf8(raw).map_err(|_| "adoption marker is not UTF-8".to_string())?;
    let value = parse_strict_json(text).map_err(|e| format!("adoption marker invalid: {e}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "adoption marker is not a JSON object".to_string())?;
    let get_str = |keys: &[&str]| -> Result<String, String> {
        for k in keys {
            if let Some(v) = obj.get(*k) {
                return v
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .ok_or_else(|| {
                        format!("adoption marker field '{k}' is not a non-empty string")
                    });
            }
        }
        Err(format!(
            "adoption marker missing field '{}'",
            keys.first().copied().unwrap_or("?")
        ))
    };
    if let Some(fmt) = obj.get("format") {
        if fmt.as_str() != Some("molecule-adoption-marker") {
            return Err("adoption marker format is not molecule-adoption-marker".to_string());
        }
    }
    if let Some(v) = obj.get("version") {
        if v.as_i64() != Some(1) {
            return Err("adoption marker version is not 1".to_string());
        }
    }
    let marker = Marker {
        deployment_id: get_str(&["deploymentId", "instanceId", "deployment_id"])?,
        adoption_record_hash: get_str(&["adoptionRecordHash", "adoption_record_hash"])?,
        public_key_fingerprint: get_str(&["publicKeyFingerprint", "public_key_fingerprint"])?,
        control_volume_id: get_str(&["controlVolumeId", "control_volume_id"])?,
    };
    if !is_lower_hex(&marker.adoption_record_hash, 64) {
        return Err("adoption marker adoptionRecordHash is not lowercase hex SHA-256".to_string());
    }
    if !is_lower_hex(&marker.public_key_fingerprint, 64) {
        return Err(
            "adoption marker publicKeyFingerprint is not lowercase hex SHA-256".to_string(),
        );
    }
    Ok(marker)
}

fn parse_public_key(dir: &Path) -> Result<Option<[u8; 32]>, String> {
    for name in PUBLIC_KEY_FILES {
        let Some(raw) = read_control_file(dir, name)? else {
            continue;
        };
        if raw.len() == 32 && !name.ends_with(".hex") && !name.ends_with(".json") {
            let mut key = [0u8; 32];
            key.copy_from_slice(&raw);
            return Ok(Some(key));
        }
        let text = std::str::from_utf8(&raw)
            .map_err(|_| format!("{name} is not UTF-8"))?
            .trim()
            .to_string();
        let hex = if text.starts_with('{') {
            let value =
                parse_strict_json(&text).map_err(|e| format!("{name} invalid JSON: {e}"))?;
            let obj = value
                .as_object()
                .ok_or_else(|| format!("{name} is not a JSON object"))?;
            ["publicKey", "public_key", "key", "ed25519PublicKey"]
                .iter()
                .find_map(|k| obj.get(*k).and_then(|v| v.as_str()))
                .ok_or_else(|| format!("{name} has no publicKey field"))?
                .trim()
                .to_string()
        } else {
            text
        };
        let bytes = hex_decode(&hex, false).map_err(|e| format!("{name}: {e}"))?;
        let key: [u8; 32] = bytes
            .try_into()
            .map_err(|_| format!("{name} does not contain a 32-byte Ed25519 public key"))?;
        return Ok(Some(key));
    }
    Ok(None)
}

const ATTESTATION_FIELDS: &[&str] = &[
    "format",
    "version",
    "attestationSeq",
    "deploymentId",
    "adoptionRecordHash",
    "publicKeyFingerprint",
    "controlVolumeId",
    "journalSeq",
    "journalHeadHash",
    "operationId",
    "operationState",
    "operationTerminal",
    "dbOperationEvidence",
    "gateState",
    "issuedAt",
    "signature",
];

const DB_EVIDENCE_FIELDS: &[&str] = &[
    "operationId",
    "operationState",
    "operationTerminal",
    "schemaVersion",
    "instanceId",
    "source",
    "observedAt",
];

fn exact_fields(obj: &Map<String, Value>, expected: &[&str], what: &str) -> Result<(), String> {
    for field in expected {
        if !obj.contains_key(*field) {
            return Err(format!("{what} missing field '{field}'"));
        }
    }
    for key in obj.keys() {
        if !expected.contains(&key.as_str()) {
            return Err(format!("{what} has unknown field '{key}'"));
        }
    }
    Ok(())
}

fn att_str<'a>(obj: &'a Map<String, Value>, field: &str) -> Result<&'a str, String> {
    obj.get(field)
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("attestation field '{field}' is not a string"))
}

fn att_int(obj: &Map<String, Value>, field: &str) -> Result<i64, String> {
    obj.get(field)
        .and_then(|v| v.as_i64())
        .ok_or_else(|| format!("attestation field '{field}' is not an integer"))
}

fn att_bool(obj: &Map<String, Value>, field: &str) -> Result<bool, String> {
    obj.get(field)
        .and_then(|v| v.as_bool())
        .ok_or_else(|| format!("attestation field '{field}' is not a boolean"))
}

fn att_opt_id(obj: &Map<String, Value>, field: &str) -> Result<Option<String>, String> {
    match obj.get(field) {
        Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.clone())),
        _ => Err(format!(
            "attestation field '{field}' is not a string or null"
        )),
    }
}

fn operation_state_consistent(state: &str, terminal: bool, operation_id: &Option<String>) -> bool {
    if state == "none" {
        return terminal && operation_id.is_none();
    }
    if operation_id.is_none() {
        return false;
    }
    crate::update::UPDATE_STATES.contains(&state)
        && terminal == crate::update::is_terminal_state(state)
}

/// Parse + fully validate an attestation (exact fields, types,
/// canonical encodings, signature). Signature verification needs
/// the public key; without one the attestation is invalid.
pub fn parse_attestation(raw: &[u8], public_key: Option<&[u8; 32]>) -> Result<Attestation, String> {
    let text =
        std::str::from_utf8(raw).map_err(|_| "startup attestation is not UTF-8".to_string())?;
    let value = parse_strict_json(text).map_err(|e| format!("startup attestation invalid: {e}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "startup attestation is not a JSON object".to_string())?;
    exact_fields(obj, ATTESTATION_FIELDS, "startup attestation")?;
    if att_str(obj, "format")? != "molecule-startup-attestation" {
        return Err("startup attestation format is not molecule-startup-attestation".to_string());
    }
    if att_int(obj, "version")? != 1 {
        return Err("startup attestation version is not 1".to_string());
    }
    let attestation_seq = att_int(obj, "attestationSeq")?;
    if attestation_seq < 1 {
        return Err("attestationSeq must be >= 1".to_string());
    }
    let journal_seq = att_int(obj, "journalSeq")?;
    if journal_seq < 0 {
        return Err("journalSeq must be >= 0".to_string());
    }
    let adoption_record_hash = att_str(obj, "adoptionRecordHash")?.to_string();
    let public_key_fingerprint = att_str(obj, "publicKeyFingerprint")?.to_string();
    let journal_head_hash = att_str(obj, "journalHeadHash")?.to_string();
    for (field, hash) in [
        ("adoptionRecordHash", &adoption_record_hash),
        ("publicKeyFingerprint", &public_key_fingerprint),
        ("journalHeadHash", &journal_head_hash),
    ] {
        if !is_lower_hex(hash, 64) {
            return Err(format!(
                "attestation field '{field}' is not lowercase hex SHA-256"
            ));
        }
    }
    if journal_seq == 0 && journal_head_hash != "0".repeat(64) {
        return Err("journalSeq 0 must carry the genesis journal head hash".to_string());
    }
    let operation_id = att_opt_id(obj, "operationId")?;
    let operation_state = att_str(obj, "operationState")?.to_string();
    let operation_terminal = att_bool(obj, "operationTerminal")?;
    if !operation_state_consistent(&operation_state, operation_terminal, &operation_id) {
        return Err(format!(
            "attestation operation state '{operation_state}'/terminal {operation_terminal} is inconsistent"
        ));
    }
    let gate_state = att_str(obj, "gateState")?.to_string();
    if gate_state != "set" && gate_state != "absent" {
        return Err(format!("attestation gateState '{gate_state}' is invalid"));
    }
    let issued_at = att_str(obj, "issuedAt")?.to_string();
    if chrono::DateTime::parse_from_rfc3339(&issued_at).is_err() {
        return Err("attestation issuedAt is not RFC 3339".to_string());
    }
    // dbOperationEvidence: exact nested fields.
    let db_obj = obj
        .get("dbOperationEvidence")
        .and_then(|v| v.as_object())
        .ok_or_else(|| "attestation dbOperationEvidence is not an object".to_string())?;
    exact_fields(db_obj, DB_EVIDENCE_FIELDS, "dbOperationEvidence")?;
    let db_evidence = DbOperationEvidence {
        operation_id: att_opt_id(db_obj, "operationId")?,
        operation_state: att_str(db_obj, "operationState")?.to_string(),
        operation_terminal: att_bool(db_obj, "operationTerminal")?,
        schema_version: att_int(db_obj, "schemaVersion")?,
        instance_id: att_str(db_obj, "instanceId")?.to_string(),
        source: att_str(db_obj, "source")?.to_string(),
        observed_at: att_str(db_obj, "observedAt")?.to_string(),
    };
    if !operation_state_consistent(
        &db_evidence.operation_state,
        db_evidence.operation_terminal,
        &db_evidence.operation_id,
    ) {
        return Err("dbOperationEvidence operation state/terminal is inconsistent".to_string());
    }
    if db_evidence.schema_version < 0 {
        return Err("dbOperationEvidence schemaVersion must be >= 0".to_string());
    }
    if db_evidence.source != "signed-status" && db_evidence.source != "helper-readonly" {
        return Err(format!(
            "dbOperationEvidence source '{}' is invalid",
            db_evidence.source
        ));
    }
    if chrono::DateTime::parse_from_rfc3339(&db_evidence.observed_at).is_err() {
        return Err("dbOperationEvidence observedAt is not RFC 3339".to_string());
    }
    // Signature over domain separator + canonical JSON sans signature.
    let signature_hex = att_str(obj, "signature")?.to_string();
    if !is_lower_hex(&signature_hex, 128) {
        return Err("attestation signature is not lowercase hex Ed25519".to_string());
    }
    let public_key =
        public_key.ok_or_else(|| "attestation cannot be verified: no public key".to_string())?;
    let mut unsigned = obj.clone();
    unsigned.remove("signature");
    let canonical = canonical_json(&Value::Object(unsigned))?;
    let signing_bytes = format!("molecule-startup-attestation-v1\n{canonical}");
    let signature = hex_decode(&signature_hex, true)?;
    if !ed25519_verify(public_key, signing_bytes.as_bytes(), &signature) {
        return Err("startup attestation signature verification failed".to_string());
    }
    Ok(Attestation {
        attestation_seq,
        deployment_id: att_str(obj, "deploymentId")?.to_string(),
        adoption_record_hash,
        public_key_fingerprint,
        control_volume_id: att_str(obj, "controlVolumeId")?.to_string(),
        journal_seq,
        journal_head_hash,
        operation_id,
        operation_state,
        operation_terminal,
        db_evidence,
        gate_state,
        issued_at,
        raw: value,
    })
}

// ---------------------------------------------------------------------------
// Read-only inspection + D9 item 1 startup decision table
// ---------------------------------------------------------------------------

struct ControlEvidence {
    dir: Option<PathBuf>,
    dir_error: Option<String>,
    gate_present: Option<bool>,
    gate_operation_id: Option<String>,
    marker: Option<Marker>,
    attestation: Option<Attestation>,
    public_key: Option<[u8; 32]>,
    fingerprint: Option<String>,
    any_evidence: bool,
    errors: Vec<String>,
}

fn load_control_evidence() -> ControlEvidence {
    let mut ev = ControlEvidence {
        dir: None,
        dir_error: None,
        gate_present: None,
        gate_operation_id: None,
        marker: None,
        attestation: None,
        public_key: None,
        fingerprint: None,
        any_evidence: false,
        errors: Vec::new(),
    };
    let dir = match std::env::var("MOLECULE_CONTROL_DIR") {
        Ok(d) if !d.trim().is_empty() => PathBuf::from(d),
        _ => {
            ev.dir_error = Some(
                "MOLECULE_CONTROL_DIR is not configured (mandatory in docker-web mode)".to_string(),
            );
            return ev;
        }
    };
    ev.dir = Some(dir.clone());
    match std::fs::read_dir(&dir) {
        Ok(_) => {}
        Err(e) => {
            ev.dir_error = Some(format!(
                "control directory {} unreadable: {e}",
                dir.display()
            ));
            return ev;
        }
    }
    // Gate file: presence gates; content is advisory (operation id).
    match read_control_file(&dir, GATE_FILE) {
        Ok(Some(raw)) => {
            ev.any_evidence = true;
            ev.gate_present = Some(true);
            if let Ok(text) = std::str::from_utf8(&raw) {
                if let Ok(value) = parse_strict_json(text) {
                    ev.gate_operation_id = value
                        .get("operationId")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                } else if !text.trim().is_empty() {
                    ev.errors
                        .push("gate file content is not valid strict JSON".to_string());
                }
            } else {
                ev.errors.push("gate file is not UTF-8".to_string());
            }
        }
        Ok(None) => ev.gate_present = Some(false),
        Err(e) => {
            ev.any_evidence = true;
            ev.errors.push(e);
        }
    }
    match read_control_file(&dir, MARKER_FILE) {
        Ok(Some(raw)) => {
            ev.any_evidence = true;
            match parse_marker(&raw) {
                Ok(m) => ev.marker = Some(m),
                Err(e) => ev.errors.push(e),
            }
        }
        Ok(None) => {}
        Err(e) => {
            ev.any_evidence = true;
            ev.errors.push(e);
        }
    }
    match parse_public_key(&dir) {
        Ok(Some(key)) => {
            ev.any_evidence = true;
            ev.fingerprint = Some(sha256_hex_bytes(&key));
            ev.public_key = Some(key);
        }
        Ok(None) => {}
        Err(e) => {
            ev.any_evidence = true;
            ev.errors.push(e);
        }
    }
    match read_control_file(&dir, ATTESTATION_FILE) {
        Ok(Some(raw)) => {
            ev.any_evidence = true;
            match parse_attestation(&raw, ev.public_key.as_ref()) {
                Ok(a) => ev.attestation = Some(a),
                Err(e) => ev.errors.push(e),
            }
        }
        Ok(None) => {}
        Err(e) => {
            ev.any_evidence = true;
            ev.errors.push(e);
        }
    }
    ev
}

/// Percent-encode a filesystem path for a SQLite `file:` URI.
pub fn sqlite_ro_uri(path: &Path) -> String {
    let mut out = String::from("file:");
    for b in path.display().to_string().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'.' | b'_' | b'-' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out.push_str("?mode=ro");
    out
}

pub fn open_readonly(path: &Path) -> Result<rusqlite::Connection, String> {
    rusqlite::Connection::open_with_flags(
        sqlite_ro_uri(path),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )
    .map_err(|e| format!("cannot open {} read-only: {e}", path.display()))
}

/// Query deployment identity / schema / latest operation from an
/// already-open connection (read-only or live).
pub fn db_evidence_from_conn(conn: &rusqlite::Connection) -> DbEvidence {
    let mut ev = DbEvidence {
        present: true,
        ..Default::default()
    };
    let table_exists = |name: &str| -> Result<bool, String> {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
            rusqlite::params![name],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)
        .map_err(|e| e.to_string())
    };
    match table_exists("settings") {
        Ok(true) => {
            ev.instance_id = conn
                .query_row(
                    "SELECT value FROM settings WHERE key='instance_id'",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .ok();
        }
        Ok(false) => {}
        Err(e) => ev.error = Some(format!("database inspection failed: {e}")),
    }
    match table_exists("schema_migrations") {
        Ok(true) => {
            ev.schema_version = conn
                .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
                    r.get::<_, Option<i64>>(0)
                })
                .ok()
                .flatten();
        }
        Ok(false) => ev.schema_version = Some(0),
        Err(e) => ev.error = Some(format!("database inspection failed: {e}")),
    }
    match table_exists("update_operations") {
        Ok(true) => {
            if let Ok((id, state)) = conn.query_row(
                "SELECT operation_id, state FROM update_operations ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            ) {
                ev.latest_operation_id = Some(id);
                ev.latest_operation_state = Some(state);
            }
        }
        Ok(false) => {}
        Err(e) => ev.error = Some(format!("database inspection failed: {e}")),
    }
    match table_exists("users") {
        Ok(true) => {
            ev.user_count = conn
                .query_row("SELECT COUNT(*) FROM users", [], |r| r.get::<_, i64>(0))
                .ok();
        }
        Ok(false) => ev.user_count = Some(0),
        Err(e) => ev.error = Some(format!("database inspection failed: {e}")),
    }
    match table_exists("update_operations") {
        Ok(true) => {
            ev.update_operation_count = conn
                .query_row("SELECT COUNT(*) FROM update_operations", [], |r| {
                    r.get::<_, i64>(0)
                })
                .ok();
        }
        Ok(false) => ev.update_operation_count = Some(0),
        Err(e) => ev.error = Some(format!("database inspection failed: {e}")),
    }
    ev
}

fn inspect_db_readonly(db_path: &Path) -> DbEvidence {
    if !db_path.exists() {
        return DbEvidence::default();
    }
    match open_readonly(db_path) {
        Ok(conn) => db_evidence_from_conn(&conn),
        Err(e) => DbEvidence {
            present: true,
            error: Some(e),
            ..Default::default()
        },
    }
}

fn data_present(data_dir: &Path) -> bool {
    match std::fs::read_dir(data_dir) {
        Ok(mut entries) => entries.next().is_some(),
        Err(_) => false,
    }
}

/// The D9 item 1 decision table, evaluated from inspected evidence.
/// `allow_fresh` is true only at startup (and on recheck while the
/// deployment is still unadopted-fresh with zero control evidence).
fn evaluate(
    control: ControlEvidence,
    data_is_present: bool,
    db: DbEvidence,
    allow_fresh: bool,
) -> GateState {
    let mut reasons: Vec<String> = Vec::new();
    let mut state = GateState {
        deployment_mode: DEPLOYMENT_MODE_DOCKER.to_string(),
        control_dir: control.dir.clone(),
        decision: GateDecision::GatedInconsistent,
        reasons: Vec::new(),
        gate_present: control.gate_present,
        gate_operation_id: control.gate_operation_id.clone(),
        marker: control.marker.clone(),
        attestation: control.attestation.clone(),
        public_key: control.public_key,
        public_key_fingerprint: control.fingerprint.clone(),
        db_evidence: db.clone(),
        socket_error: None,
    };
    if let Some(err) = &control.dir_error {
        reasons.push(err.clone());
        state.reasons = reasons;
        return state;
    }
    if !control.any_evidence {
        if allow_fresh && !data_is_present && !db.present {
            state.decision = GateDecision::Fresh;
            reasons.push(
                "fresh deployment: no adoption evidence and empty data volume; first-install initialization only, updates unavailable until adoption"
                    .to_string(),
            );
        } else if allow_fresh && !data_is_present {
            state.decision = GateDecision::Fresh;
            reasons.push("fresh deployment (unadopted)".to_string());
        } else if allow_fresh
            && db.error.is_none()
            && db.user_count == Some(0)
            && db.update_operation_count == Some(0)
            && db.latest_operation_id.is_none()
        {
            // #104: restarted before first admin (e.g. port change).
            // Data volume exists but DB proves nothing was ever set
            // up and no update ever ran: still fresh unadopted.
            // Adopted deployments have users and/or update
            // operations, so losing control evidence stays gated.
            state.decision = GateDecision::Fresh;
            reasons.push(
                "fresh deployment (unadopted): no adoption evidence, no users, no update operations; restart before first admin"
                    .to_string(),
            );
        } else {
            reasons.push(
                "adoption evidence missing on a deployment with existing data (adopted-or-unknown, never fresh)"
                    .to_string(),
            );
        }
        state.reasons = reasons;
        return state;
    }
    reasons.extend(control.errors.iter().cloned());
    if control.marker.is_none() {
        reasons.push("adoption marker missing or invalid".to_string());
    }
    if control.public_key.is_none() {
        reasons.push("update public key missing or invalid".to_string());
    }
    if control.attestation.is_none() {
        reasons.push("startup attestation missing or invalid".to_string());
    }
    if control.gate_present.is_none() {
        reasons.push("gate file presence cannot be determined".to_string());
    }
    if let Some(err) = &db.error {
        reasons.push(err.clone());
    }
    let (Some(marker), Some(attestation), Some(fingerprint)) = (
        control.marker.as_ref(),
        control.attestation.as_ref(),
        control.fingerprint.as_ref(),
    ) else {
        state.reasons = reasons;
        return state;
    };
    // Deployment bindings (D9 item 1 engine verification).
    let mut bindings_ok = reasons.is_empty();
    let mut bind = |ok: bool, reason: String, bindings_ok: &mut bool| {
        if !ok {
            *bindings_ok = false;
            reasons.push(reason);
        }
    };
    bind(
        marker.deployment_id == attestation.deployment_id,
        "attestation deploymentId does not match adoption marker".to_string(),
        &mut bindings_ok,
    );
    bind(
        marker.adoption_record_hash == attestation.adoption_record_hash,
        "attestation adoptionRecordHash does not match adoption marker".to_string(),
        &mut bindings_ok,
    );
    bind(
        marker.control_volume_id == attestation.control_volume_id,
        "attestation controlVolumeId does not match adoption marker".to_string(),
        &mut bindings_ok,
    );
    bind(
        &marker.public_key_fingerprint == fingerprint,
        "loaded public key fingerprint does not match adoption marker".to_string(),
        &mut bindings_ok,
    );
    bind(
        &attestation.public_key_fingerprint == fingerprint,
        "attestation publicKeyFingerprint does not match loaded public key".to_string(),
        &mut bindings_ok,
    );
    if !db.present {
        bind(
            false,
            "adopted deployment has no database".to_string(),
            &mut bindings_ok,
        );
    } else if db.instance_id.is_some() {
        // deploymentId (adoption identity) and instance_id (database
        // identity) are distinct UUIDs on an adopted pre-existing
        // deployment; conflating them gated every adopted engine.
        // The binding that matters is attestation dbOperationEvidence
        // instanceId == database instance_id, checked below.
    } else if db.error.is_none() {
        bind(
            false,
            "database has no instance_id identity".to_string(),
            &mut bindings_ok,
        );
    }
    let gate_present = control.gate_present.unwrap_or(false);
    if gate_present {
        if attestation.gate_state == "set" && bindings_ok {
            state.decision = GateDecision::GatedConsistent;
            reasons.push("durable gate set; engine gated for update maintenance".to_string());
        } else {
            if attestation.gate_state != "set" {
                reasons.push(
                    "gate file present but attestation gateState is absent (interrupted set transition or unexplained gate); fail closed gated"
                        .to_string(),
                );
            }
            state.decision = GateDecision::GatedInconsistent;
        }
        state.reasons = reasons;
        return state;
    }
    // Gate absent: honoured only on terminal triple consistency.
    if attestation.gate_state != "absent" {
        reasons.push(
            "gate file absent but attestation gateState is set (interrupted clear transition or unexplained gate loss); fail closed gated, no ordinary writes"
                .to_string(),
        );
        state.reasons = reasons;
        return state;
    }
    let mut triple_ok = bindings_ok;
    if !attestation.operation_terminal {
        triple_ok = false;
        reasons.push(format!(
            "attestation operation state '{}' is not terminal",
            attestation.operation_state
        ));
    }
    if attestation.operation_id != db.latest_operation_id
        || attestation.operation_state != db.latest_state_or_none()
    {
        triple_ok = false;
        reasons.push("attestation operation does not match database latest operation".to_string());
    }
    if attestation.db_evidence.operation_id != attestation.operation_id
        || attestation.db_evidence.operation_state != attestation.operation_state
        || attestation.db_evidence.operation_terminal != attestation.operation_terminal
    {
        triple_ok = false;
        reasons.push("dbOperationEvidence does not match attestation operation".to_string());
    }
    if Some(attestation.db_evidence.instance_id.as_str()) != db.instance_id.as_deref() {
        triple_ok = false;
        reasons.push("dbOperationEvidence instanceId does not match database".to_string());
    }
    if Some(attestation.db_evidence.schema_version) != db.schema_version {
        triple_ok = false;
        reasons.push("dbOperationEvidence schemaVersion does not match database".to_string());
    }
    if triple_ok {
        state.decision = GateDecision::Normal;
        reasons.push(
            "marker + attestation + database triple-consistent terminal state; normal startup"
                .to_string(),
        );
    } else {
        state.decision = GateDecision::GatedInconsistent;
    }
    state.reasons = reasons;
    state
}

/// Startup inspection: read-only, before any ordinary DB write
/// (D9 item 1). Non-Docker mode never gates.
pub fn inspect_startup(data_dir: &Path) -> GateState {
    if !is_docker_mode() {
        return GateState::not_docker();
    }
    let control = load_control_evidence();
    let db = inspect_db_readonly(&data_dir.join("molecule.db"));
    evaluate(control, data_present(data_dir), db, true)
}

/// Gate-state recheck on dispatch (D9 items 1–2): a running gated
/// engine exits maintenance only on gate absent + `gateState:
/// absent` attestation verifying terminal triple consistency; a
/// running ungated engine becomes gated the moment the gate file
/// appears or control evidence becomes unreadable. An ungated
/// engine does NOT re-gate merely because a pre-maintenance
/// operation advanced past the attestation (the startup table
/// governs the next start; the sidecar re-attests on journal
/// changes) — but loss of marker/key/attestation or a gateState
/// mismatch still fails closed.
pub fn recheck(previous: &GateState, data_dir: &Path, db: DbEvidence) -> GateState {
    if !previous.is_docker() {
        return previous.clone();
    }
    let control = load_control_evidence();
    // Still-unadopted fresh deployment: zero control evidence keeps
    // it fresh even though first-install data now exists.
    if previous.decision == GateDecision::Fresh
        && control.dir_error.is_none()
        && !control.any_evidence
    {
        let mut state = evaluate(control, false, db, true);
        state.socket_error = previous.socket_error.clone();
        return state;
    }
    let was_ungated = matches!(
        previous.decision,
        GateDecision::Normal | GateDecision::Fresh
    );
    let gate_absent = control.gate_present == Some(false);
    let attestation_absent_state = control
        .attestation
        .as_ref()
        .map(|a| a.gate_state == "absent")
        .unwrap_or(false);
    let evidence_intact = control.dir_error.is_none()
        && control.errors.is_empty()
        && control.marker.is_some()
        && control.public_key.is_some()
        && control.attestation.is_some();
    let mut state = evaluate(control, data_present(data_dir), db, false);
    state.socket_error = previous.socket_error.clone();
    if was_ungated
        && gate_absent
        && attestation_absent_state
        && evidence_intact
        && state.decision == GateDecision::GatedInconsistent
    {
        // Operation/schema advanced past the attestation while
        // serving (e.g. update.prepare): stay ungated until the
        // gate is set; the next startup applies the full table.
        state.decision = GateDecision::Normal;
        state.reasons.push(
            "running engine remains ungated: gate absent and adoption evidence intact (attestation operation evidence lags the live database)"
                .to_string(),
        );
    }
    state
}

// ---------------------------------------------------------------------------
// Thread-local gate flag for connection-only persistence helpers
// (`Engine::set_setting`, outbox enqueue). The engine dispatch loop
// is single-threaded; `Engine::open` and every gate recheck sync
// this flag, so helpers that never see `&Engine` still fail closed
// while gated. Default (no engine opened on this thread) is
// ungated, matching Electron/test helper use.
// ---------------------------------------------------------------------------

thread_local! {
    static GATE_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn set_thread_gate(gated: bool) {
    GATE_ACTIVE.with(|g| g.set(gated));
}

pub fn thread_gate_active() -> bool {
    GATE_ACTIVE.with(|g| g.get())
}

/// Settings keys writable while gated: exactly the update-class
/// keys (signed-sequence persistence, reconstruction idempotency).
pub fn setting_allowed_while_gated(key: &str) -> bool {
    key.starts_with("update_signed_seq:") || key.starts_with("update_recon:")
}

// ---------------------------------------------------------------------------
// Method classification (D9 item 2): every known RPC method is
// explicitly classified Read / Write / Update. While gated only
// Read + Update execute; Write (and anything unclassified) fails
// closed. The completeness test in this module fails if a known
// method is missing from the table, so new methods cannot slip in
// unclassified. Classification is conservative: anything that can
// persist, dispatch, evaluate-and-record, or touch the outside
// world is Write (e.g. `health.list`/`relay.health` can drain
// relay heartbeats into the DB, `search.query` can audit).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MethodClass {
    Read,
    Write,
    Update,
}

pub fn classify_method(method: &str) -> Option<MethodClass> {
    if READ_METHODS.contains(&method) {
        Some(MethodClass::Read)
    } else if UPDATE_METHODS.contains(&method) {
        Some(MethodClass::Update)
    } else if WRITE_METHODS.contains(&method) {
        Some(MethodClass::Write)
    } else {
        None
    }
}

/// Read-only methods allowed while gated (session touch suppressed).
pub const READ_METHODS: &[&str] = &[
    "qapp.definition.list",
    "qapp.definition.get",
    "qapp.run.list",
    "qapp.run.get",
    "qapp.schema.describe",
    "assurance.definition.get","assurance.definition.list","assurance.definition.export",
    "assurance.run.list","assurance.schedule.list",
    "git.repo.list","git.repo.get","git.tree.list","git.file.get","git.commit.list",
    "git.commit.get","git.diff.get","git.ref.list","git.protection.list",
    "git.push_operations.list","git.clone_info","git.backup.list","git.consumer.pins",
    "git.quarantine.list",
    "api.token.list","api.token.verify","api.token.policy.get","api.posture.get","api.http.request",
    // Git transport: classified Read so clone/fetch may continue
    // while gated; the transport itself refuses receive-pack when
    // gated/maintenance (plan v2 §5.1), enforced in git.rs.
    "git.transport.begin","git.transport.write","git.transport.finish",
    "git.transport.read","git.transport.abort",
    "inventory.list",
    "inventory.get",
    "inventory.validateStepIo",
    // SoT #83 T1 reads (export/provenance/observed are reads;
    // snapshot.create is a write below).
    "sot.site.list","sot.site.get","sot.device.list",
    "sot.device.get","sot.interface.list","sot.interface.get",
    "sot.prefix.list","sot.prefix.get","sot.ip.list",
    "sot.ip.get","sot.vlan.list","sot.vlan.get",
    "sot.vrf.list","sot.vrf.get","sot.customField.list",
    "sot.customField.get","sot.customField.listValues","sot.tag.list",
    "sot.provenance.list","sot.observed.list","sot.snapshot.list",
    "sot.snapshot.get","sot.export",
    // Spine #83 T2 reads.
    "spine.changeset.list","spine.changeset.get","spine.target.list",
    "spine.run.list","spine.run.get","spine.lease.list",
    "spine.journal.list","spine.driver.list",
    // GitOps #82 local reads.
    "gitops.pipeline.list","gitops.pipeline.get","gitops.status",
    // Adapters #83 T3 reads.
    "adapter.type.list","adapter.list","adapter.get",
    "adapter.binding.list","adapter.conflict.list","adapter.customFieldRegistry.list","adapter.syncRun.list",
    "adapter.itsm.ticket.list","adapter.itsm.ticket.get","adapter.itsm.approval.list","adapter.itsm.activity.list",
    "adapter.itsm.wiring.list","adapter.itsm.trigger.list","adapter.cron.list","adapter.webhook.get","discovery.subnet.list",
    // Config #83 T4 reads.
    "config.varSet.list","config.render.list","config.render.get",
    "config.drift.list","config.drift.get",
    "push.status","push.labDevice.list","push.record.list",
    "automation.status","automation.plan.list","automation.plan.get",
    "automation.record.list",
    "writeback.status","writeback.field.list","writeback.binding.list",
    "writeback.proposal.list","writeback.proposal.get","writeback.outbox.list",
    "discovery.status","discovery.scope.list","discovery.scope.get",
    "discovery.run.list","discovery.run.get","discovery.draft.list","discovery.draft.get",
    "queen.status","queen.subscription.list","queen.event.list","queen.event.get",
    "queen.delivery.list","queen.dlq.list",
    "transport.status","transport.changes.list",
    "app.ping",
    "app.getStatus",
    "health.list",
    "auth.me",
    "users.list",
    "roles.list",
    "sessions.list",
    "audit.list",
    "audit.verifyChain",
    "policies.getAuth",
    "aaa.policies.list",
    "aaa.approvals.list",
    "aaa.tacacs.getConfig",
    "aaa.tacacs.listClients",
    "aaa.tacacs.listAccounting",
    "aaa.radius.getConfig",
    "aaa.radius.listClients",
    "aaa.radius.listAccounting",
    "aaa.groups.list",
    "aaa.accounting.list",
    "aaa.accessDecisions.list",
    "aaa.securityEvents.list",
    "aaa.secrets.list",
    "settings.get",
    "itsm.incident.list",
    "itsm.incident.get",
    "itsm.incident.listActivities",
    "itsm.incident.listAttachments",
    "itsm.customField.listDefinitions",
    "itsm.outbox.status",
    "itsm.outbox.list",
    "events.list",
    "events.get",
    "events.schema.list",
    "events.schema.get",
    "events.dlq.list",
    "events.rules.list",
    "events.rules.get",
    "events.kafka.status",
    "workflow.definition.list",
    "workflow.definition.get",
    "workflow.catalog.get",
    "workflow.describe",
    "workflow.getInstance",
    "workflow.listInstances",
    "search.status",
    "search.mappings.list",
    "search.elasticsearch.getConfig",
    "itsm.change.list",
    "itsm.change.get",
    "itsm.change.listAttachments",
    "itsm.change.listActivities",
    "itsm.change.listCalendar",
    "itsm.change.listTemplates",
    "itsm.change.getTemplate",
    "itsm.approval.list",
    "itsm.approval.get",
    "itsm.problem.list",
    "itsm.problem.get",
    "itsm.problem.listActivities",
    "itsm.request.list",
    "itsm.request.get",
    "itsm.request.listAttachments",
    "itsm.request.listActivities",
    "itsm.catalog.list",
    "itsm.catalog.get",
    "itsm.catalog.listCategories",
    "itsm.cmdb.listClasses",
    "itsm.cmdb.getClass",
    "itsm.cmdb.listCis",
    "itsm.cmdb.getCi",
    "itsm.cmdb.listRelationships",
    "itsm.cmdb.topology",
    "itsm.cmdb.blastRadius",
    "itsm.cmdb.listReconConflicts",
    "itsm.sla.listPolicies",
    "itsm.sla.getPolicy",
    "itsm.sla.listCalendars",
    "itsm.sla.getCalendar",
    "itsm.sla.listEvaluations",
    "itsm.knowledge.list",
    "itsm.knowledge.get",
    "itsm.knowledge.listRevisions",
    "integration.adapters.list",
    "integration.adapter.profile",
    "integration.adapter.defaultMapping",
    "integration.instance.list",
    "integration.instance.get",
    "integration.capabilities.list",
    "integration.mapping.list",
    "integration.mapping.get",
    "integration.sync.listRuns",
    "integration.sync.getRun",
    "integration.review.list",
    "integration.correlation.list",
    "integration.snapshot.get",
    "integration.generic.listDefinitions",
    "integration.generic.getDefinition",
    "integration.health.list",
    "intel.status",
    "intel.provider.list",
    "intel.decision.list",
    "intel.decision.get",
    "intel.feedback.list",
    "intel.model.list",
    "intel.model.get",
    "intel.dataset.list",
    "intel.dataset.get",
    "intel.evaluation.list",
    "intel.evaluation.get",
    "intel.prototype.status",
    "intel.prototype.checkpoint.list",
    "intel.prototype.checkpoint.get",
    "intel.prototype.run.list",
    "intel.prototype.run.get",
    "intel.usecase.thresholds.get",
    "intel.compare.list",
    "intel.compare.get",
    "intel.calibration.list",
    "intel.calibration.get",
    "intel.changerisk.gate.list",
    "intel.changerisk.gate.get",
    "relay.job.get",
    "relay.job.list",
    "relay.group.list",
    "relay.group.get",
    "relay.node.list",
    "relay.node.get",
    "relay.hostkey.list",
    "relay.evidence.list",
    "relay.evidence.get",
    "relay.evidence.getChunk",
    "relay.endpoint.list",
    "relay.endpoint.get",
    "relay.device.getPlatformFacts",
    "relay.device.listCredentials",
    "relay.platform.listCapabilities",
    "checks.pack.get",
    "checks.pack.list",
    "checks.rollback.get",
    "checks.run.get",
    "checks.run.list",
    "textfsm.template.get",
    "textfsm.template.list",
    "textfsm.coverage",
];
/// Update surface allowed while gated (own auth: Admin session / token / signed envelope).
pub const UPDATE_METHODS: &[&str] = &[
    "update.check",
    "update.prepare",
    "update.status",
    "update.set_stage",
    "update.begin_maintenance",
    "update.handover",
    "update.health",
    "update.rollback_decision",
    "update.record_outcome",
    "update.reconstruct",
];
/// Ordinary writes: refused while gated, counted in memory, no DB audit row.
pub const WRITE_METHODS: &[&str] = &[
    "qapp.definition.create",
    "qapp.definition.update",
    "qapp.definition.publish",
    "qapp.definition.deprecate",
    "qapp.run",
    "assurance.definition.create","assurance.definition.update","assurance.definition.publish",
    "assurance.definition.deprecate","assurance.definition.import","assurance.run",
    "assurance.schedule.create","assurance.schedule.update","assurance.schedule.sweep",
    "git.repo.create","git.repo.update","git.repo.archive","git.repo.unarchive",
    "git.repo.delete","git.protection.set","git.consumer.commit","git.consumer.export",
    "git.consumer.import_draft","git.backup.create","git.backup.restore","git.gc",
    "git.quarantine.purge","git.reconcile",
    "api.token.create","api.token.revoke","api.token.revokeAll",
    "api.token.releaseQuarantine","api.token.policy.set","api.token.sweep","api.posture.set",
    "inventory.create",
    "inventory.update",
    "inventory.delete",
    "inventory.observe",
    "sot.site.create","sot.site.update","sot.site.delete",
    "sot.device.create","sot.device.update","sot.device.delete",
    "sot.interface.create","sot.interface.update","sot.interface.delete",
    "sot.prefix.create","sot.prefix.update","sot.prefix.delete",
    "sot.ip.create","sot.ip.update","sot.ip.delete",
    "sot.vlan.create","sot.vlan.update","sot.vlan.delete",
    "sot.vrf.create","sot.vrf.update","sot.vrf.delete",
    "sot.customField.create","sot.customField.update","sot.customField.delete",
    "sot.customField.setValue","sot.tag.create","sot.tag.delete",
    "sot.tag.assign","sot.tag.unassign","sot.provenance.setAuthority",
    "sot.observed.record","sot.snapshot.create",
    // Spine #83 T2 writes (fail closed while gated).
    "spine.changeset.create","spine.changeset.plan","spine.changeset.submit",
    "spine.changeset.approve","spine.changeset.reject","spine.changeset.cancel",
    "spine.run.start","spine.run.reconcile","spine.lease.release",
    "spine.reconcile",
    // GitOps #82 local writes (reconcile/execute govern changes).
    "gitops.pipeline.create","gitops.reconcile","gitops.execute","gitops.finalize",
    // Adapters #83 T3 writes (health/sync do outbound requests).
    "adapter.create","adapter.update","adapter.delete",
    "adapter.health.check","adapter.sync","adapter.conflict.resolve",
    "adapter.itsm.stage.request","adapter.itsm.stage.decide","adapter.itsm.comment","adapter.itsm.approval.decide",
    "adapter.itsm.wiring.create","adapter.itsm.wiring.delete","adapter.itsm.trigger.decide","adapter.itsm.trigger.tick",
    "adapter.cron.create","adapter.cron.update","adapter.cron.delete","adapter.cron.runNow",
    "adapter.webhook.createOrRotate","adapter.webhook.disable","adapter.webhook.test","adapter.webhook.receive","discovery.subnet.scan","discovery.subnet.import","discovery.csv.import",
    // Config #83 T4 writes (render reads git; propose writes spine).
    "config.varSet.create","config.varSet.update","config.varSet.delete",
    "config.render.create","config.drift.create","config.propose",
    "push.killSwitch.set","push.labDevice.upsert",
    "automation.plan.create",
    "writeback.field.register","writeback.binding.confirm","writeback.binding.revoke",
    "writeback.probe","writeback.labObject.upsert","writeback.proposal.create",
    "writeback.reconcile","writeback.compensate",
    "discovery.scope.create","discovery.scope.sign","discovery.labTarget.upsert",
    "discovery.run.create","discovery.draft.promote","discovery.draft.reject",
    "queen.killSwitch.set","queen.subscription.create","queen.subscription.setEnabled",
    "queen.event.publish","queen.delivery.claim","queen.delivery.ack",
    "queen.delivery.nack","queen.dlq.requeue","queen.replay",
    "transport.settings.set",
    "auth.setupFirstAdmin",
    "auth.login",
    "auth.mfaChallenge",
    "auth.logout",
    "auth.changePassword",
    "auth.setupMfa",
    "auth.verifyMfaSetup",
    "auth.regenerateRecoveryCodes",
    "auth.adminResetPassword",
    "auth.adminResetMfa",
    "users.create",
    "users.update",
    "users.delete",
    "users.suspend",
    "users.reactivate",
    "users.revokeSessions",
    "roles.create",
    "roles.update",
    "roles.delete",
    "sessions.revoke",
    "sessions.revokeAll",
    "policies.setAuth",
    "aaa.policies.create",
    "aaa.policies.update",
    "aaa.approvals.request",
    "aaa.approvals.approve",
    "aaa.approvals.reject",
    "aaa.tacacs.setConfig",
    "aaa.tacacs.addClient",
    "aaa.tacacs.updateClient",
    "aaa.tacacs.disableClient",
    "aaa.tacacs.rotateClientSecret",
    "aaa.radius.setConfig",
    "aaa.radius.addClient",
    "aaa.radius.updateClient",
    "aaa.radius.disableClient",
    "aaa.radius.rotateClientSecret",
    "aaa.groups.create",
    "aaa.groups.update",
    "aaa.groups.delete",
    "aaa.securityEvents.acknowledge",
    "aaa.secrets.create",
    "aaa.secrets.rotate",
    "aaa.secrets.delete",
    "settings.set",
    "itsm.incident.create",
    "itsm.incident.update",
    "itsm.incident.transition",
    "itsm.incident.assign",
    "itsm.incident.escalate",
    "itsm.incident.resolve",
    "itsm.incident.close",
    "itsm.incident.reopen",
    "itsm.incident.cancel",
    "itsm.incident.declareMajor",
    "itsm.incident.clearMajor",
    "itsm.incident.addComment",
    "itsm.incident.addWorkNote",
    "itsm.incident.addWatcher",
    "itsm.incident.removeWatcher",
    "itsm.incident.addAttachment",
    "itsm.incident.addLink",
    "itsm.incident.removeLink",
    "itsm.incident.setCustomFieldValue",
    "itsm.incident.delete",
    "itsm.customField.createDefinition",
    "itsm.customField.updateDefinition",
    "itsm.customField.deprecateDefinition",
    "itsm.customField.migrateValues",
    "itsm.outbox.dispatch",
    "itsm.outbox.retry",
    "itsm.outbox.discard",
    "itsm.outbox.replay",
    "events.rules.create",
    "events.rules.update",
    "events.rules.enable",
    "events.rules.disable",
    "events.rules.test",
    "events.kafka.configure",
    "workflow.definition.create",
    "workflow.definition.update",
    "workflow.definition.enable",
    "workflow.definition.disable",
    "workflow.start",
    "workflow.signal",
    "workflow.cancel",
    "workflow.advance",
    "workflow.processTimers",
    "workflow.checkStep",
    "workflow.recover",
    "workflow.reconcile",
    "workflow.resume_compensation",
    "workflow.releaseRelaySlot",
    "workflow.abandon_compensation",
    "search.query",
    "search.reindex",
    "search.reconcile",
    "search.mappings.update",
    "search.elasticsearch.configure",
    "search.elasticsearch.disable",
    "search.elasticsearch.probe",
    "search.elasticsearch.rebuild",
    "search.elasticsearch.reconcile",
    "itsm.change.create",
    "itsm.change.createFromIncident",
    "itsm.change.update",
    "itsm.change.transition",
    "itsm.change.requestApproval",
    "itsm.change.decideApproval",
    "itsm.change.revokeApproval",
    "itsm.change.schedule",
    "itsm.change.checkConflicts",
    "itsm.change.startPrecheck",
    "itsm.change.completePrecheck",
    "itsm.change.recordBackup",
    "itsm.change.dryRun",
    "itsm.change.execute",
    "itsm.change.recordExecution",
    "itsm.change.rollback",
    "itsm.change.verify",
    "itsm.change.close",
    "itsm.change.cancel",
    "itsm.change.addComment",
    "itsm.change.addWorkNote",
    "itsm.change.addLink",
    "itsm.change.removeLink",
    "itsm.change.addAttachment",
    "itsm.change.setCustomFieldValue",
    "itsm.change.addCalendarEntry",
    "itsm.change.createTemplate",
    "itsm.change.deactivateTemplate",
    "itsm.change.delete",
    "itsm.approval.decide",
    "itsm.approval.revoke",
    "itsm.problem.create",
    "itsm.problem.createFromIncidents",
    "itsm.problem.update",
    "itsm.problem.transition",
    "itsm.problem.resolve",
    "itsm.problem.close",
    "itsm.problem.reopen",
    "itsm.problem.cancel",
    "itsm.problem.assign",
    "itsm.problem.recordRootCause",
    "itsm.problem.markKnownError",
    "itsm.problem.addWorkaround",
    "itsm.problem.linkIncident",
    "itsm.problem.unlinkIncident",
    "itsm.problem.recurrence",
    "itsm.problem.addActionItem",
    "itsm.problem.updateActionItem",
    "itsm.problem.addEvidence",
    "itsm.problem.linkChange",
    "itsm.problem.addComment",
    "itsm.problem.delete",
    "itsm.problem.createKnowledgeDraft",
    "itsm.request.create",
    "itsm.request.transition",
    "itsm.request.triage",
    "itsm.request.requestApproval",
    "itsm.request.decideApproval",
    "itsm.request.startFulfilment",
    "itsm.request.updateTask",
    "itsm.request.fulfil",
    "itsm.request.close",
    "itsm.request.reopen",
    "itsm.request.cancel",
    "itsm.request.addComment",
    "itsm.request.addAttachment",
    "itsm.request.delete",
    "itsm.request.createChange",
    "itsm.catalog.create",
    "itsm.catalog.update",
    "itsm.catalog.deactivate",
    "itsm.catalog.activate",
    "itsm.catalog.order",
    "itsm.cmdb.createClass",
    "itsm.cmdb.createCi",
    "itsm.cmdb.updateCi",
    "itsm.cmdb.transitionCi",
    "itsm.cmdb.deleteCi",
    "itsm.cmdb.addRelationship",
    "itsm.cmdb.removeRelationship",
    "itsm.cmdb.findDuplicates",
    "itsm.cmdb.mergeCis",
    "itsm.cmdb.reconcileCandidate",
    "itsm.cmdb.resolveReconConflict",
    "itsm.cmdb.setCustomFieldValue",
    "itsm.sla.createPolicy",
    "itsm.sla.updatePolicy",
    "itsm.sla.deactivatePolicy",
    "itsm.sla.createCalendar",
    "itsm.sla.updateCalendar",
    "itsm.sla.evaluate",
    "itsm.sla.pause",
    "itsm.sla.resume",
    "itsm.knowledge.create",
    "itsm.knowledge.update",
    "itsm.knowledge.submitForReview",
    "itsm.knowledge.publish",
    "itsm.knowledge.requestApproval",
    "itsm.knowledge.archive",
    "itsm.knowledge.expire",
    "itsm.knowledge.addFeedback",
    "itsm.knowledge.linkRecord",
    "itsm.knowledge.delete",
    "integration.instance.create",
    "integration.instance.update",
    "integration.instance.delete",
    "integration.instance.testConnection",
    "integration.capabilities.discover",
    "integration.mapping.create",
    "integration.mapping.activate",
    "integration.mapping.validate",
    "integration.sync.run",
    "integration.review.resolve",
    "integration.correlation.link",
    "integration.generic.importOpenApi",
    "integration.generic.testConnection",
    "integration.generic.dryRun",
    "intel.provider.health",
    "intel.features.extract",
    "intel.decision.request",
    "intel.feedback.record",
    "intel.model.register",
    "intel.model.approve",
    "intel.model.activate",
    "intel.model.deprecate",
    "intel.model.quarantine",
    "intel.model.rollback",
    "intel.dataset.create",
    "intel.dataset.addRow",
    "intel.dataset.quarantine",
    "intel.dataset.unquarantine",
    "intel.evaluation.run",
    "intel.prototype.checkpoint.register",
    "intel.prototype.run",
    "intel.usecase.thresholds.set",
    "intel.feedback.summary",
    "intel.compare.run",
    "intel.calibration.fit",
    "intel.changerisk.gate",
    "relay.health",
    "relay.job.submit",
    "relay.job.cancel",
    "relay.group.create",
    "relay.group.addMember",
    "relay.group.removeMember",
    "relay.group.suspend",
    "relay.group.revoke",
    "relay.node.register",
    "relay.node.suspend",
    "relay.node.revoke",
    "relay.hostkey.trust",
    "relay.hostkey.rotate",
    "relay.hostkey.revoke",
    "relay.evidence.delete",
    "relay.endpoint.create",
    "relay.endpoint.update",
    "relay.endpoint.retire",
    "relay.device.setPlatformFacts",
    "relay.device.setCredential",
    "relay.device.revokeCredential",
    "relay.device.rotateCredential",
    "relay.device.compareBaseline",
    "relay.platform.setCapability",
    "checks.pack.create",
    "checks.pack.update",
    "checks.pack.publish",
    "checks.pack.retire",
    "checks.pack.test",
    "checks.precheck.run",
    "checks.verify.run",
    "checks.rollback.execute",
    "textfsm.template.create",
    "textfsm.template.update",
    "textfsm.template.publish",
    "textfsm.template.retire",
    "textfsm.template.validate",
    "textfsm.template.testParse",
    "vault.status",
    "vault.secrets.list",
    "vault.secrets.create",
    "vault.secrets.rotate",
    "vault.secrets.revoke",
    "vault.secrets.unrevoke",
    "vault.secrets.delete",
    "vault.bindings.list",
    "vault.bindings.bind",
    "vault.bindings.unbind",
    "vault.testSecret",
    "vault.kek.rotate",
    "vault.kek.abortRotation",
    "vault.degraded.acknowledge",
    "vault.degraded.revokeAcknowledgement",
    "vault.promote",
    "vault.audit.list",
    "vault.audit.openAttempts",
    "vault.audit.recover",
    "vault.migration.status",
    "vault.migration.run",
    "vault.migration.reset",
    "vault.destruction.cleanup",
    "vault.restore.reconcile",
    "vault.checkpoint",
    "vault.reservation.reserve",
    "vault.config.set",
    "vault.leases.list",
];

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn test_keypair() -> (Ed25519KeyPair, [u8; 32]) {
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let mut public = [0u8; 32];
        public.copy_from_slice(pair.public_key().as_ref());
        (pair, public)
    }

    fn signed_attestation(pair: &Ed25519KeyPair, public: &[u8; 32]) -> Value {
        let fingerprint = sha256_hex_bytes(public);
        let mut obj = json!({
            "format": "molecule-startup-attestation",
            "version": 1,
            "attestationSeq": 3,
            "deploymentId": "deploy-1",
            "adoptionRecordHash": "a".repeat(64),
            "publicKeyFingerprint": fingerprint,
            "controlVolumeId": "vol-1",
            "journalSeq": 7,
            "journalHeadHash": "b".repeat(64),
            "operationId": "op-1",
            "operationState": "promoted",
            "operationTerminal": true,
            "dbOperationEvidence": {
                "operationId": "op-1",
                "operationState": "promoted",
                "operationTerminal": true,
                "schemaVersion": 28,
                "instanceId": "deploy-1",
                "source": "signed-status",
                "observedAt": "2026-12-07T00:00:00Z"
            },
            "gateState": "absent",
            "issuedAt": "2026-12-07T00:00:00Z"
        });
        let canonical = canonical_json(&obj).unwrap();
        let sig = pair.sign(format!("molecule-startup-attestation-v1\n{canonical}").as_bytes());
        obj["signature"] = json!(hex_encode(sig.as_ref()));
        obj
    }

    #[test]
    fn canonical_json_sorts_keys_minimal_escapes_rejects_floats() {
        let v = json!({"b": [1, "x\ny\"z\\", true, null], "a": {"d": 2, "c": "é"}});
        assert_eq!(
            canonical_json(&v).unwrap(),
            "{\"a\":{\"c\":\"é\",\"d\":2},\"b\":[1,\"x\\ny\\\"z\\\\\",true,null]}"
        );
        assert!(canonical_json(&json!({"x": 1.5})).is_err());
        assert!(canonical_json(&json!([1.0])).is_err());
        assert_eq!(canonical_json(&json!({"x": -3})).unwrap(), "{\"x\":-3}");
    }

    #[test]
    fn strict_parser_rejects_duplicates_and_non_integers() {
        assert!(parse_strict_json("{\"a\":1,\"a\":2}").is_err());
        assert!(parse_strict_json("{\"a\":{\"b\":1,\"b\":2}}").is_err());
        assert!(parse_strict_json("{\"a\":1.0}").is_err());
        assert!(parse_strict_json("{\"a\":1e3}").is_err());
        assert!(parse_strict_json("{\"a\":1} extra").is_err());
        assert_eq!(
            parse_strict_json(" {\"a\": [1, \"x\\u0041\", null]} ").unwrap(),
            json!({"a": [1, "xA", null]})
        );
    }

    #[test]
    fn classification_covers_every_known_method_exactly_once() {
        for method in crate::handlers::KNOWN_METHODS {
            assert!(
                classify_method(method).is_some(),
                "method {method} is unclassified (D9 item 2)"
            );
            let count = [READ_METHODS, WRITE_METHODS, UPDATE_METHODS]
                .iter()
                .filter(|table| table.contains(method))
                .count();
            assert_eq!(count, 1, "method {method} classified {count} times");
        }
        assert_eq!(
            READ_METHODS.len() + WRITE_METHODS.len() + UPDATE_METHODS.len(),
            crate::handlers::KNOWN_METHODS.len()
        );
        assert_eq!(classify_method("auth.me"), Some(MethodClass::Read));
        assert_eq!(classify_method("auth.login"), Some(MethodClass::Write));
        assert_eq!(
            classify_method("update.reconstruct"),
            Some(MethodClass::Update)
        );
        assert_eq!(classify_method("nope.nope"), None);
    }

    #[test]
    fn attestation_validates_and_tamper_fails() {
        let (pair, public) = test_keypair();
        let att = signed_attestation(&pair, &public);
        let raw = serde_json::to_string(&att).unwrap();
        let parsed = parse_attestation(raw.as_bytes(), Some(&public)).unwrap();
        assert_eq!(parsed.operation_state, "promoted");
        assert_eq!(parsed.gate_state, "absent");

        // Tamper a bound field: signature must fail.
        let mut tampered = att.clone();
        tampered["gateState"] = json!("set");
        let raw = serde_json::to_string(&tampered).unwrap();
        assert!(parse_attestation(raw.as_bytes(), Some(&public)).is_err());

        // Unknown field: invalid, never ignored.
        let mut extra = att.clone();
        extra["surprise"] = json!(1);
        let raw = serde_json::to_string(&extra).unwrap();
        assert!(parse_attestation(raw.as_bytes(), Some(&public)).is_err());

        // Missing field.
        let mut missing = att.clone();
        missing.as_object_mut().unwrap().remove("journalSeq");
        let raw = serde_json::to_string(&missing).unwrap();
        assert!(parse_attestation(raw.as_bytes(), Some(&public)).is_err());

        // Duplicate field in raw bytes.
        let dup = raw.replace("\"version\":1", "\"version\":1,\"version\":1");
        assert!(parse_attestation(dup.as_bytes(), Some(&public)).is_err());

        // Wrong key.
        let (_pair2, public2) = test_keypair();
        let raw = serde_json::to_string(&att).unwrap();
        assert!(parse_attestation(raw.as_bytes(), Some(&public2)).is_err());
        // No key.
        assert!(parse_attestation(raw.as_bytes(), None).is_err());
    }
    #[test]
    fn fresh_restart_before_first_admin_stays_fresh() {
        // #104 regression: fresh Docker install restarted (port
        // change) before first admin: data present, zero control
        // evidence, DB has no users / no update operations.
        let control = |any: bool| ControlEvidence {
            dir: None,
            dir_error: None,
            gate_present: Some(false),
            gate_operation_id: None,
            marker: None,
            attestation: None,
            public_key: None,
            fingerprint: None,
            any_evidence: any,
            errors: Vec::new(),
        };
        let db = |users: Option<i64>, ops: Option<i64>| DbEvidence {
            present: true,
            instance_id: Some("instance-uuid".into()),
            schema_version: Some(62),
            latest_operation_id: None,
            latest_operation_state: None,
            user_count: users,
            update_operation_count: ops,
            error: None,
        };
        let state = evaluate(control(false), true, db(Some(0), Some(0)), true);
        assert_eq!(state.decision, GateDecision::Fresh, "{:?}", state.reasons);
        // Existing users (adopted-or-unknown losing evidence): gated.
        let state = evaluate(control(false), true, db(Some(1), Some(0)), true);
        assert_eq!(state.decision, GateDecision::GatedInconsistent);
        // Update history: gated.
        let state = evaluate(control(false), true, db(Some(0), Some(2)), true);
        assert_eq!(state.decision, GateDecision::GatedInconsistent);
        // Unknown counts: gated, never guessed fresh.
        let state = evaluate(control(false), true, db(None, None), true);
        assert_eq!(state.decision, GateDecision::GatedInconsistent);
    }

    #[test]
    fn evaluate_normal_when_deployment_and_instance_ids_differ() {
        // Adopted pre-existing deployment: deploymentId (adoption)
        // != instance_id (database). Conflating them gated the engine
        // and refused auth.login after bootstrap promotion.
        let fingerprint = "c".repeat(64);
        let marker = Marker {
            deployment_id: "deploy-uuid".into(),
            adoption_record_hash: "a".repeat(64),
            public_key_fingerprint: fingerprint.clone(),
            control_volume_id: "vol-1".into(),
        };
        let attestation = Attestation {
            attestation_seq: 2,
            deployment_id: "deploy-uuid".into(),
            adoption_record_hash: "a".repeat(64),
            public_key_fingerprint: fingerprint.clone(),
            control_volume_id: "vol-1".into(),
            journal_seq: 9,
            journal_head_hash: "b".repeat(64),
            operation_id: Some("op-1".into()),
            operation_state: "promoted".into(),
            operation_terminal: true,
            db_evidence: DbOperationEvidence {
                operation_id: Some("op-1".into()),
                operation_state: "promoted".into(),
                operation_terminal: true,
                schema_version: 30,
                instance_id: "instance-uuid".into(),
                source: "signed-status".into(),
                observed_at: "2026-12-07T00:00:00Z".into(),
            },
            gate_state: "absent".into(),
            issued_at: "2026-12-07T00:00:00Z".into(),
            raw: json!({}),
        };
        let control = ControlEvidence {
            dir: None,
            dir_error: None,
            gate_present: Some(false),
            gate_operation_id: None,
            marker: Some(marker),
            attestation: Some(attestation),
            public_key: Some([0u8; 32]),
            fingerprint: Some(fingerprint),
            any_evidence: true,
            errors: Vec::new(),
        };
        let db = DbEvidence {
            present: true,
            instance_id: Some("instance-uuid".into()),
            schema_version: Some(30),
            latest_operation_id: Some("op-1".into()),
            latest_operation_state: Some("promoted".into()),
            user_count: Some(1),
            update_operation_count: Some(1),
            error: None,
        };
        let state = evaluate(control, true, db, true);
        assert_eq!(state.decision, GateDecision::Normal, "{:?}", state.reasons);
    }
}
