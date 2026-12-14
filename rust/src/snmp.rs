//! #86 SNMPv3 authPriv discovery client (RFC 3411/3412/3414 USM,
//! RFC 3826 AES-CFB privacy, RFC 7860 SHA-2 auth/priv protocols).
//!
//! Read-only, fixed OID catalogue only (sysDescr/sysObjectID/
//! sysName/sysUpTime — no walk, no SET, no user-supplied OID).
//! authPriv only: SHA-1 (RFC 3414 HMAC-96), SHA-256 (HMAC-192)
//! or SHA-512 (HMAC-384) auth,
//! AES-128/256-CFB privacy. Engine discovery first (Report PDU),
//! then one authenticated+encrypted GetRequest; the response
//! HMAC is verified before decryption and any failure is
//! unknown/failed — facts are never invented. Passphrases come
//! from the vault (caller-resolved, memory only); the secret may
//! be plain text (used for both auth and priv) or JSON
//! {"authPassword": "...", "privPassword": "..."}.
//! Crypto primitives are existing crates only: `sha2` (already
//! direct) and `aes` 0.8.4 promoted from the aes-gcm subtree
//! (same version already in Cargo.lock; CFB128 mode is the
//! RFC 3826 construction over the AES block function).

use serde_json::{json, Value};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};
use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

pub const SNMP_FIXED_OIDS: &[(&str, &[u32])] = &[
    ("sysDescr", &[1, 3, 6, 1, 2, 1, 1, 1, 0]),
    ("sysObjectID", &[1, 3, 6, 1, 2, 1, 1, 2, 0]),
    ("sysUpTime", &[1, 3, 6, 1, 2, 1, 1, 3, 0]),
    ("sysName", &[1, 3, 6, 1, 2, 1, 1, 5, 0]),
];
const MAX_MSG: usize = 65507;
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AuthProto { Sha1, Sha256, Sha512 }
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PrivProto { Aes128, Aes256 }
impl AuthProto {
    pub fn parse(s: &str) -> Option<Self> {
        match s { "sha1" => Some(Self::Sha1), "sha256" => Some(Self::Sha256),
                  "sha512" => Some(Self::Sha512), _ => None }
    }
    fn hash_len(&self) -> usize { match self { Self::Sha1 => 20, Self::Sha256 => 32, Self::Sha512 => 64 } }
    fn mac_len(&self) -> usize { match self { Self::Sha1 => 12, Self::Sha256 => 24, Self::Sha512 => 48 } } // RFC 3414/7860
    fn block_len(&self) -> usize { match self { Self::Sha1 | Self::Sha256 => 64, Self::Sha512 => 128 } }
    fn hash(&self, parts: &[&[u8]]) -> Vec<u8> {
        match self {
            Self::Sha1 => { let mut h = Sha1::new();
                for p in parts { h.update(p); } h.finalize().to_vec() }
            Self::Sha256 => { let mut h = Sha256::new();
                for p in parts { h.update(p); } h.finalize().to_vec() }
            Self::Sha512 => { let mut h = Sha512::new();
                for p in parts { h.update(p); } h.finalize().to_vec() }
        }
    }
}
impl PrivProto {
    pub fn parse(s: &str) -> Option<Self> {
        match s { "aes128" => Some(Self::Aes128), "aes256" => Some(Self::Aes256), _ => None }
    }
    fn key_len(&self) -> usize { match self { Self::Aes128 => 16, Self::Aes256 => 32 } }
}

pub struct SnmpOutcome {
    pub state: &'static str, // discovered | unknown | failed
    pub auth_attempts: i64,
    pub facts: Option<Value>,
    pub message: String,
}
fn unknown(msg: String, attempts: i64) -> SnmpOutcome {
    SnmpOutcome { state: "unknown", auth_attempts: attempts, facts: None, message: msg }
}

// ------------------------------------------------------------------ USM keys
/// RFC 3414 §A.2 password-to-key (Ku): hash of password repeated
/// to 1,048,576 octets.
fn password_to_ku(proto: AuthProto, password: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(1_048_576);
    while buf.len() < 1_048_576 {
        let take = (1_048_576 - buf.len()).min(password.len());
        buf.extend_from_slice(&password[..take]);
    }
    proto.hash(&[&buf])
}
/// RFC 3414 §2.6 key localization: Kul = H(Ku || engineID || Ku).
fn localize(proto: AuthProto, password: &[u8], engine_id: &[u8]) -> Vec<u8> {
    let ku = password_to_ku(proto, password);
    proto.hash(&[&ku, engine_id, &ku])
}
/// Privacy key: first key_len octets of the localized priv key,
/// extended Blumenthal-style (RFC 7860 §4) when AES-256 needs
/// more than one hash output (SHA-256 case).
fn priv_key(auth: AuthProto, privp: PrivProto, password: &[u8], engine_id: &[u8]) -> Vec<u8> {
    let mut key = localize(auth, password, engine_id);
    while key.len() < privp.key_len() {
        let ext = auth.hash(&[&key, engine_id, &key]);
        key.extend_from_slice(&ext);
    }
    key.truncate(privp.key_len());
    key
}
fn hmac(auth: AuthProto, key: &[u8], msg: &[u8]) -> Vec<u8> {
    let bl = auth.block_len();
    let mut k = if key.len() > bl { auth.hash(&[key]) } else { key.to_vec() };
    k.resize(bl, 0);
    let ipad: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    let opad: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    let inner = auth.hash(&[&ipad, msg]);
    auth.hash(&[&opad, &inner])
}
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() { return false; }
    let mut d = 0u8;
    for i in 0..a.len() { d |= a[i] ^ b[i]; }
    d == 0
}
/// AES-CFB128 (RFC 3826): encrypt and decrypt both use the AES
/// encrypt block function; IV = boots||time||salt.
fn aes_cfb(key: &[u8], iv: &[u8; 16], data: &[u8], encrypt: bool) -> Vec<u8> {
    use aes::cipher::{BlockEncrypt, KeyInit};
    let mut out = Vec::with_capacity(data.len());
    let mut feedback = *iv;
    for chunk in data.chunks(16) {
        let ks: [u8; 16] = match key.len() {
            16 => { let c = aes::Aes128::new_from_slice(key).unwrap();
                    let mut b = aes::cipher::generic_array::GenericArray::clone_from_slice(&feedback);
                    c.encrypt_block(&mut b); b.into() }
            _ => { let c = aes::Aes256::new_from_slice(key).unwrap();
                    let mut b = aes::cipher::generic_array::GenericArray::clone_from_slice(&feedback);
                    c.encrypt_block(&mut b); b.into() }
        };
        let mut block = [0u8; 16];
        for i in 0..chunk.len() { block[i] = chunk[i] ^ ks[i]; }
        // Feedback is the ciphertext block (output when encrypting,
        // input when decrypting), padded with keystream tail.
        feedback = if encrypt {
            let mut f = ks; f[..chunk.len()].copy_from_slice(&block[..chunk.len()]); f
        } else {
            let mut f = ks; f[..chunk.len()].copy_from_slice(chunk); f
        };
        out.extend_from_slice(&block[..chunk.len()]);
    }
    out
}

// ------------------------------------------------------------------ BER
fn enc_len(out: &mut Vec<u8>, len: usize) {
    if len < 128 { out.push(len as u8); return; }
    let bytes = len.to_be_bytes();
    let first = bytes.iter().position(|b| *b != 0).unwrap_or(7);
    out.push(0x80 | (8 - first) as u8);
    out.extend_from_slice(&bytes[first..]);
}
fn enc_tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    enc_len(&mut out, body.len());
    out.extend_from_slice(body);
    out
}
fn enc_int(v: i64) -> Vec<u8> {
    let mut bytes = v.to_be_bytes().to_vec();
    while bytes.len() > 1
        && ((bytes[0] == 0 && bytes[1] & 0x80 == 0) || (bytes[0] == 0xff && bytes[1] & 0x80 != 0)) {
        bytes.remove(0);
    }
    enc_tlv(0x02, &bytes)
}
fn enc_octets(b: &[u8]) -> Vec<u8> { enc_tlv(0x04, b) }
fn enc_seq(parts: &[Vec<u8>]) -> Vec<u8> { enc_tlv(0x30, &parts.concat()) }
fn enc_oid(oid: &[u32]) -> Vec<u8> {
    let mut body = vec![(oid[0] * 40 + oid[1]) as u8];
    for &arc in &oid[2..] {
        let mut stack = vec![(arc & 0x7f) as u8];
        let mut v = arc >> 7;
        while v > 0 { stack.push(((v & 0x7f) | 0x80) as u8); v >>= 7; }
        body.extend(stack.iter().rev());
    }
    enc_tlv(0x06, &body)
}

#[derive(Debug, Clone)]
struct Tlv { tag: u8, body: Vec<u8>, raw: Vec<u8> }
fn parse_tlv(data: &[u8]) -> Result<(Tlv, usize), String> {
    if data.len() < 2 { return Err("truncated BER".into()); }
    let tag = data[0];
    let (len, hdr) = if data[1] & 0x80 == 0 {
        (data[1] as usize, 2)
    } else {
        let n = (data[1] & 0x7f) as usize;
        if n == 0 || n > 4 || data.len() < 2 + n { return Err("bad BER length".into()); }
        let mut len = 0usize;
        for i in 0..n { len = (len << 8) | data[2 + i] as usize; }
        (len, 2 + n)
    };
    if data.len() < hdr + len { return Err("truncated BER body".into()); }
    Ok((Tlv { tag, body: data[hdr..hdr + len].to_vec(),
              raw: data[..hdr + len].to_vec() }, hdr + len))
}
fn parse_children(body: &[u8]) -> Result<Vec<Tlv>, String> {
    let mut out = Vec::new();
    let mut rest = body;
    while !rest.is_empty() {
        let (tlv, used) = parse_tlv(rest)?;
        out.push(tlv);
        rest = &rest[used..];
    }
    Ok(out)
}
fn tlv_int(t: &Tlv) -> i64 {
    let mut v: i64 = if t.body.first().map(|b| b & 0x80 != 0).unwrap_or(false) { -1 } else { 0 };
    for b in &t.body { v = (v << 8) | *b as i64; }
    v
}
fn decode_oid(body: &[u8]) -> Vec<u32> {
    if body.is_empty() { return Vec::new(); }
    let mut out = vec![(body[0] / 40) as u32, (body[0] % 40) as u32];
    let mut cur: u32 = 0;
    for b in &body[1..] {
        cur = (cur << 7) | (*b & 0x7f) as u32;
        if b & 0x80 == 0 { out.push(cur); cur = 0; }
    }
    out
}

// ------------------------------------------------------------------ message
struct UsmParams {
    engine_id: Vec<u8>, boots: i64, time: i64,
    user: String, auth_params: Vec<u8>, priv_params: Vec<u8>,
}
fn usm_encode(u: &UsmParams) -> Vec<u8> {
    // msgSecurityParameters is an OCTET STRING wrapping the USM SEQUENCE.
    enc_octets(&enc_seq(&[
        enc_octets(&u.engine_id), enc_int(u.boots), enc_int(u.time),
        enc_octets(u.user.as_bytes()), enc_octets(&u.auth_params),
        enc_octets(&u.priv_params),
    ]))
}
fn usm_decode(t: &Tlv) -> Result<UsmParams, String> {
    let (seq, _) = parse_tlv(&t.body)?;
    let f = parse_children(&seq.body)?;
    if f.len() != 6 { return Err("bad USM security parameters".into()); }
    Ok(UsmParams {
        engine_id: f[0].body.clone(), boots: tlv_int(&f[1]), time: tlv_int(&f[2]),
        user: String::from_utf8_lossy(&f[3].body).to_string(),
        auth_params: f[4].body.clone(), priv_params: f[5].body.clone(),
    })
}
fn pdu(tag: u8, request_id: i64, varbinds: &[Vec<u8>]) -> Vec<u8> {
    let body = [enc_int(request_id), enc_int(0), enc_int(0),
                enc_seq(varbinds)].concat();
    enc_tlv(tag, &body)
}
fn get_pdu(request_id: i64) -> Vec<u8> {
    let vbs: Vec<Vec<u8>> = SNMP_FIXED_OIDS.iter()
        .map(|(_, oid)| enc_seq(&[enc_oid(oid), vec![0x05, 0x00]])).collect();
    pdu(0xa0, request_id, &vbs)
}
fn scoped_pdu(engine_id: &[u8], pdu_bytes: &[u8]) -> Vec<u8> {
    enc_seq(&[enc_octets(engine_id), enc_octets(b""), pdu_bytes.to_vec()])
}
fn message(msg_id: i64, flags: u8, usm: &UsmParams, scoped: &[u8], encrypted: bool) -> Vec<u8> {
    let global = enc_seq(&[enc_int(msg_id), enc_int(MAX_MSG as i64),
                           enc_octets(&[flags]), enc_int(3)]);
    let payload = if encrypted { enc_octets(scoped) } else { scoped.to_vec() };
    enc_seq(&[enc_int(3), global, usm_encode(usm), payload])
}

struct ParsedMsg {
    flags: u8, usm: UsmParams, payload: Tlv, raw: Vec<u8>,
}
fn parse_message(data: &[u8]) -> Result<ParsedMsg, String> {
    let (seq, _) = parse_tlv(data)?;
    if seq.tag != 0x30 { return Err("SNMP message is not a SEQUENCE".into()); }
    let f = parse_children(&seq.body)?;
    if f.len() != 4 || tlv_int(&f[0]) != 3 {
        return Err("not an SNMPv3 message".into());
    }
    let global = parse_children(&f[1].body)?;
    if global.len() != 4 { return Err("bad msgGlobalData".into()); }
    let flags = global[2].body.first().copied().unwrap_or(0);
    Ok(ParsedMsg { flags, usm: usm_decode(&f[2])?,
                   payload: f[3].clone(), raw: data.to_vec() })
}
fn varbind_facts(scoped: &Tlv) -> Result<Value, String> {
    let f = parse_children(&scoped.body)?;
    if f.len() != 3 { return Err("bad scopedPDU".into()); }
    let pdu_tlv = &f[2];
    if pdu_tlv.tag != 0xa2 { return Err(format!("unexpected PDU tag {:#x}", pdu_tlv.tag)); }
    let pf = parse_children(&pdu_tlv.body)?;
    if pf.len() != 4 { return Err("bad response PDU".into()); }
    if tlv_int(&pf[1]) != 0 {
        return Err(format!("SNMP error-status {} (index {})",
                           tlv_int(&pf[1]), tlv_int(&pf[2])));
    }
    let mut facts = serde_json::Map::new();
    for vb in parse_children(&pf[3].body)? {
        let parts = parse_children(&vb.body)?;
        if parts.len() != 2 { continue; }
        let oid = decode_oid(&parts[0].body);
        let name = SNMP_FIXED_OIDS.iter()
            .find(|(_, o)| *o == oid.as_slice()).map(|(n, _)| *n);
        let Some(name) = name else { continue };
        // Exception values (noSuchObject etc.) carry no fact.
        if matches!(parts[1].tag, 0x80 | 0x81 | 0x82) { continue; }
        match name {
            "sysName" => { facts.insert("hostname".into(),
                json!(String::from_utf8_lossy(&parts[1].body).trim())); }
            "sysDescr" => { facts.insert("sysDescr".into(),
                json!(String::from_utf8_lossy(&parts[1].body).trim())); }
            "sysObjectID" => { facts.insert("sysObjectID".into(),
                json!(decode_oid(&parts[1].body).iter()
                    .map(|a| a.to_string()).collect::<Vec<_>>().join("."))); }
            "sysUpTime" => { facts.insert("uptimeTicks".into(), json!(tlv_int(&parts[1]))); }
            _ => {}
        }
    }
    Ok(Value::Object(facts))
}

fn exchange(sock: &UdpSocket, addr: SocketAddr, msg: &[u8]) -> Result<Vec<u8>, String> {
    sock.send_to(msg, addr).map_err(|e| format!("snmp send failed: {e}"))?;
    let mut buf = vec![0u8; MAX_MSG];
    let (n, from) = sock.recv_from(&mut buf)
        .map_err(|e| format!("snmp response timeout/error: {e}"))?;
    if from != addr { return Err("snmp response from unexpected source; discarded".into()); }
    buf.truncate(n);
    Ok(buf)
}

/// One authPriv collection. `secrets` are vault-resolved values
/// (<=2 attempts, matching the SSH auth cap).
pub fn snmp_collect(addr: SocketAddr, user: &str, auth: AuthProto,
                    privp: PrivProto, secrets: &[String]) -> SnmpOutcome {
    if user.trim().is_empty() || secrets.is_empty() {
        return unknown("snmpv3 username/credential missing; facts unknown".into(), 0);
    }
    let sock = match UdpSocket::bind(
        if addr.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" }) {
        Ok(s) => s,
        Err(e) => return unknown(format!("snmp socket failed: {e}"), 0),
    };
    let _ = sock.set_read_timeout(Some(TIMEOUT));
    let _ = sock.set_write_timeout(Some(TIMEOUT));
    snmp_collect_with(user, auth, privp, secrets,
                      &mut |msg| exchange(&sock, addr, msg))
}

/// Collection over an injectable datagram exchange (production:
/// UDP; tests: in-process agent — some sandboxes block UDP send).
fn snmp_collect_with(user: &str, auth: AuthProto, privp: PrivProto,
                     secrets: &[String],
                     exchange: &mut dyn FnMut(&[u8]) -> Result<Vec<u8>, String>)
                     -> SnmpOutcome {

    // 1. Engine discovery (noAuthNoPriv, reportable).
    let discovery = message(1, 0x04, &UsmParams {
        engine_id: vec![], boots: 0, time: 0, user: user.to_string(),
        auth_params: vec![], priv_params: vec![],
    }, &scoped_pdu(b"", &get_pdu(1)), false);
    let resp = match exchange(&discovery) {
        Ok(r) => r,
        Err(e) => return unknown(format!("{e}; outcome unknown"), 0),
    };
    let discovered = match parse_message(&resp) {
        Ok(m) if !m.usm.engine_id.is_empty() => m.usm,
        Ok(_) => return unknown(
            "snmp engine discovery returned no engineID; outcome unknown".into(), 0),
        Err(e) => return unknown(format!("snmp discovery parse failed: {e}"), 0),
    };

    // 2. authPriv GetRequest per vault secret (cap 2).
    let mut attempts = 0i64;
    let mut last = String::new();
    for secret in secrets.iter().take(2) {
        attempts += 1;
        let (auth_pw, priv_pw) = parse_secret(secret);
        if auth_pw.len() < 8 || priv_pw.len() < 8 {
            last = "snmpv3 passphrase shorter than 8 chars (RFC 3414 minimum)".into();
            continue;
        }
        let auth_key = localize(auth, auth_pw.as_bytes(), &discovered.engine_id);
        let pkey = priv_key(auth, privp, priv_pw.as_bytes(), &discovered.engine_id);
        let salt: [u8; 8] = {
            let mut s = [0u8; 8];
            s[..4].copy_from_slice(&(discovered.boots as i32).to_be_bytes());
            s[4..].copy_from_slice(&(attempts as i32).to_be_bytes());
            s
        };
        let mut iv = [0u8; 16];
        iv[..4].copy_from_slice(&(discovered.boots as i32).to_be_bytes());
        iv[4..8].copy_from_slice(&(discovered.time as i32).to_be_bytes());
        iv[8..].copy_from_slice(&salt);
        let plain = scoped_pdu(&discovered.engine_id, &get_pdu(2));
        let cipher = aes_cfb(&pkey, &iv, &plain, true);
        let mut usm = UsmParams {
            engine_id: discovered.engine_id.clone(),
            boots: discovered.boots, time: discovered.time,
            user: user.to_string(),
            auth_params: vec![0u8; auth.mac_len()], priv_params: salt.to_vec(),
        };
        let mut msg = message(2, 0x07, &usm, &cipher, true);
        let mac = hmac(auth, &auth_key, &msg);
        // Splice the MAC over the zeroed authParams placeholder.
        let placeholder = enc_octets(&vec![0u8; auth.mac_len()]);
        let pos = msg.windows(placeholder.len())
            .position(|w| w == placeholder.as_slice())
            .expect("authParams placeholder present");
        msg[pos + placeholder.len() - auth.mac_len()..pos + placeholder.len()]
            .copy_from_slice(&mac[..auth.mac_len()]);
        usm.auth_params = mac[..auth.mac_len()].to_vec();

        let resp = match exchange(&msg) {
            Ok(r) => r,
            Err(e) => { last = e; continue; }
        };
        let parsed = match parse_message(&resp) {
            Ok(m) => m,
            Err(e) => { last = e; continue; }
        };
        if parsed.flags & 0x03 != 0x03 {
            last = "snmp response is not authPriv; refused".into();
            continue;
        }
        // Verify response HMAC (authParams zeroed) before decrypt.
        if parsed.usm.auth_params.len() != auth.mac_len() {
            last = "snmp response authParams length wrong; refused".into();
            continue;
        }
        let mut check = parsed.raw.clone();
        let needle = enc_octets(&parsed.usm.auth_params);
        if let Some(pos) = check.windows(needle.len())
            .position(|w| w == needle.as_slice()) {
            for b in &mut check[pos + needle.len() - auth.mac_len()..pos + needle.len()] {
                *b = 0;
            }
        } else {
            last = "snmp response authParams not locatable; refused".into();
            continue;
        }
        let expect = hmac(auth, &auth_key, &check);
        if !ct_eq(&expect[..auth.mac_len()], &parsed.usm.auth_params) {
            // Wrong passphrase (agent signs with the real key) or
            // tampering: facts refused, next vault ref may work.
            last = "snmp response HMAC verification failed; facts refused".into();
            continue;
        }
        if parsed.usm.priv_params.len() != 8 {
            last = "snmp response privParams length wrong; refused".into();
            continue;
        }
        let mut riv = [0u8; 16];
        riv[..4].copy_from_slice(&(parsed.usm.boots as i32).to_be_bytes());
        riv[4..8].copy_from_slice(&(parsed.usm.time as i32).to_be_bytes());
        riv[8..].copy_from_slice(&parsed.usm.priv_params);
        let plain = aes_cfb(&pkey, &riv, &parsed.payload.body, false);
        let scoped = match parse_tlv(&plain) {
            Ok((t, _)) => t,
            Err(e) => { last = format!("snmp decrypt/parse failed: {e}"); continue; }
        };
        // Report PDU (auth failure / unknown user) decrypts to a
        // scopedPDU whose PDU tag is 0xa3 — surface as failed auth.
        if let Ok(f) = parse_children(&scoped.body) {
            if f.len() == 3 && f[2].tag == 0xa3 {
                last = "snmp agent returned Report (auth/unknown-user); credential refused".into();
                continue;
            }
        }
        match varbind_facts(&scoped) {
            Ok(facts) if facts.as_object().map(|o| !o.is_empty()).unwrap_or(false) => {
                return SnmpOutcome { state: "discovered", auth_attempts: attempts,
                    facts: Some(facts),
                    message: "real snmpv3 authPriv fixed-OID typed facts collected; draft pending SoD promotion".into() };
            }
            Ok(_) => last = "snmp response carried no typed facts; outcome unknown".into(),
            Err(e) => last = e,
        }
    }
    SnmpOutcome { state: "failed", auth_attempts: attempts, facts: None,
        message: format!("{last} after {attempts} vault-ref attempts (cap)") }
}

fn parse_secret(secret: &str) -> (String, String) {
    if let Ok(v) = serde_json::from_str::<Value>(secret) {
        if let (Some(a), Some(p)) = (v["authPassword"].as_str(), v["privPassword"].as_str()) {
            return (a.to_string(), p.to_string());
        }
    }
    (secret.trim().to_string(), secret.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_sha256_rfc4231_case1() {
        let mac = hmac(AuthProto::Sha256, &[0x0b; 20], b"Hi There");
        assert_eq!(data_encoding::HEXLOWER.encode(&mac),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
    }

    #[test]
    fn hmac_sha1_rfc2202_case1_and_parse() {
        let mac = hmac(AuthProto::Sha1, &[0x0b; 20], b"Hi There");
        assert_eq!(data_encoding::HEXLOWER.encode(&mac),
            "b617318655057264e28bc0b6fb378c8ef146be00");
        assert_eq!(AuthProto::parse("sha1"), Some(AuthProto::Sha1));
        assert_eq!(AuthProto::Sha1.mac_len(), 12);
        // AES-256 priv key from SHA-1 (20-byte hash) extends.
        assert_eq!(priv_key(AuthProto::Sha1, PrivProto::Aes256,
            b"priv-pass-123", &[1,2,3]).len(), 32);
    }
    #[test]
    fn aes_cfb_roundtrip_and_known_vector() {
        // NIST SP 800-38A F.3.13 CFB128-AES128 first block.
        let key = data_encoding::HEXLOWER.decode(
            b"2b7e151628aed2a6abf7158809cf4f3c").unwrap();
        let ivv = data_encoding::HEXLOWER.decode(
            b"000102030405060708090a0b0c0d0e0f").unwrap();
        let mut iv = [0u8; 16]; iv.copy_from_slice(&ivv);
        let pt = data_encoding::HEXLOWER.decode(
            b"6bc1bee22e409f96e93d7e117393172a").unwrap();
        let ct = aes_cfb(&key, &iv, &pt, true);
        assert_eq!(data_encoding::HEXLOWER.encode(&ct),
                   "3b3fd92eb72dad20333449f8e83cfb4a");
        assert_eq!(aes_cfb(&key, &iv, &ct, false), pt);
        let key256 = vec![7u8; 32];
        let data = b"scopedPDU plaintext longer than one block!!";
        let ct = aes_cfb(&key256, &iv, data, true);
        assert_eq!(aes_cfb(&key256, &iv, &ct, false), data.to_vec());
    }

    /// In-process SNMPv3 agent fixture (datagram exchange
    /// injected; sandboxes may block UDP send): discovery
    /// Report, wrong-secret Report, authPriv GetResponse.
    /// Verifies HMAC, AES-CFB decrypt and typed facts.
    #[test]
    fn snmpv3_authpriv_collect_fixture() { collect_fixture(AuthProto::Sha256); }
    #[test]
    fn snmpv3_sha1_authpriv_collect_fixture() { collect_fixture(AuthProto::Sha1); }
    fn collect_fixture(auth: AuthProto) {
        let mac_len = auth.mac_len();
        let eid = vec![0x80, 0x00, 0x1f, 0x88, 0x01, 0x02, 0x03];
        let (boots, time) = (3i64, 12345i64);
        let mut agent = |msg: &[u8]| -> Result<Vec<u8>, String> {
            let m = parse_message(msg)?;
            if m.flags == 0x04 {
                return Ok(message(1, 0x04, &UsmParams {
                    engine_id: eid.clone(), boots, time, user: "netops".into(),
                    auth_params: vec![], priv_params: vec![],
                }, &scoped_pdu(&eid, &pdu(0xa3, 1, &[])), false));
            }
            assert_eq!(m.flags, 0x07, "authPriv flags required");
            let auth_key = localize(auth, b"auth-pass-123", &eid);
            let mut check = m.raw.clone();
            let needle = enc_octets(&m.usm.auth_params);
            let pos = check.windows(needle.len())
                .position(|w| w == needle.as_slice()).unwrap();
            for b in &mut check[pos + needle.len() - mac_len..pos + needle.len()] { *b = 0; }
            let ok = ct_eq(&hmac(auth, &auth_key, &check)[..mac_len],
                           &m.usm.auth_params);
            // Agent must also decrypt the request scopedPDU.
            let pkey = priv_key(auth, PrivProto::Aes128,
                                b"priv-pass-123", &eid);
            let mut riv = [0u8; 16];
            riv[..4].copy_from_slice(&(m.usm.boots as i32).to_be_bytes());
            riv[4..8].copy_from_slice(&(m.usm.time as i32).to_be_bytes());
            riv[8..].copy_from_slice(&m.usm.priv_params);
            if ok {
                let plain = aes_cfb(&pkey, &riv, &m.payload.body, false);
                let scoped = parse_tlv(&plain).unwrap().0;
                let f = parse_children(&scoped.body).unwrap();
                assert_eq!(f[2].tag, 0xa0, "GetRequest inside encryption");
            }
            let salt = [0u8, 0, 0, 3, 0, 0, 0, 99];
            let mut iv = [0u8; 16];
            iv[..4].copy_from_slice(&(boots as i32).to_be_bytes());
            iv[4..8].copy_from_slice(&(time as i32).to_be_bytes());
            iv[8..].copy_from_slice(&salt);
            let resp_pdu = if ok {
                let vbs = vec![
                    enc_seq(&[enc_oid(SNMP_FIXED_OIDS[0].1),
                              enc_octets(b"Arista EOS 4.28 switch1")]),
                    enc_seq(&[enc_oid(SNMP_FIXED_OIDS[3].1),
                              enc_octets(b"switch1")]),
                ];
                pdu(0xa2, 2, &vbs)
            } else { pdu(0xa3, 2, &[]) };
            let cipher = aes_cfb(&pkey, &iv, &scoped_pdu(&eid, &resp_pdu), true);
            let mut msg = message(2, 0x07, &UsmParams {
                engine_id: eid.clone(), boots, time, user: "netops".into(),
                auth_params: vec![0u8; mac_len], priv_params: salt.to_vec(),
            }, &cipher, true);
            let mac = hmac(auth, &auth_key, &msg);
            let ph = enc_octets(&vec![0u8; mac_len]);
            let pos = msg.windows(ph.len()).position(|w| w == ph.as_slice()).unwrap();
            msg[pos + ph.len() - mac_len..pos + ph.len()].copy_from_slice(&mac[..mac_len]);
            Ok(msg)
        };
        let secret = json!({"authPassword": "auth-pass-123",
                            "privPassword": "priv-pass-123"}).to_string();
        let out = snmp_collect_with("netops", auth,
            PrivProto::Aes128, &["wrong-pass-123".into(), secret], &mut agent);
        assert_eq!(out.state, "discovered", "{}", out.message);
        assert_eq!(out.auth_attempts, 2);
        let facts = out.facts.unwrap();
        assert_eq!(facts["hostname"], "switch1");
        assert!(facts["sysDescr"].as_str().unwrap().contains("Arista"));
    }
}
