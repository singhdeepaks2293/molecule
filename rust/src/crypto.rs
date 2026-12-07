//! Cryptographic primitives for the Molecule AAA engine.
//!
//! All primitives come from maintained crates — nothing here is implemented
//! from scratch: Argon2id (`argon2`), TOTP (`totp-lite`), AES-256-GCM
//! (`aes-gcm`), SHA-256 (`sha2`), CSPRNG (`rand`).
//!
//! No function in this module ever logs its inputs.

use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use argon2::{
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Argon2, Params,
};
use data_encoding::{BASE64, HEXLOWER};
use rand::{distr::Alphanumeric, RngExt};
use sha2::{Digest, Sha256};
use totp_lite::{totp_custom, Sha1};
use zeroize::Zeroizing;

/// Constant-time equality for 32-byte tokens (Automation Studio
/// Phase 2 W6, OD-18): no early exit, no branching on secret bytes.
/// Used to compare a presented maintenance token against the
/// per-launch token held in memory. The loop is deliberately
/// branch-free over the secret bytes; the single comparison at the
/// end is on the accumulated difference, not on any secret byte.
pub fn ct_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// OWASP Argon2id parameters required by the Phase C contract.
pub fn argon2id() -> Argon2<'static> {
    Argon2::new(
        argon2::Algorithm::Argon2id,
        argon2::Version::V0x13,
        Params::new(19 * 1024, 2, 1, Some(32)).expect("OWASP Argon2id params are valid"),
    )
}

pub fn hash_password(password: &str) -> Result<String, crate::error::EngineError> {
    argon2id()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| crate::error::EngineError::Crypto(format!("argon2 hash failed: {e}")))
}

pub fn verify_password(hash: &str, password: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    argon2id()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// 256-bit opaque session token, hex-encoded (64 chars).
pub fn new_token() -> String {
    let bytes: [u8; 32] = rand::rng().random();
    HEXLOWER.encode(&bytes)
}

/// SHA-256 hex of a token. Only the hash is ever stored.
pub fn token_hash(token: &str) -> String {
    let mut h = Sha256::new();
    h.update(token.as_bytes());
    HEXLOWER.encode(&h.finalize())
}

pub fn sha256_hex(input: &str) -> String {
    let mut h = Sha256::new();
    h.update(input.as_bytes());
    HEXLOWER.encode(&h.finalize())
}

pub fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// 20-byte TOTP secret (160 bits, RFC 4226 recommendation).
pub fn new_totp_secret() -> Vec<u8> {
    rand::rng().random::<[u8; 20]>().to_vec()
}

pub fn totp_secret_base32(secret: &[u8]) -> String {
    base32::encode(base32::Alphabet::Rfc4648 { padding: true }, secret)
}

pub fn totp_uri(secret_base32: &str, username: &str) -> String {
    format!("otpauth://totp/Molecule:{username}?secret={secret_base32}&issuer=Molecule&algorithm=SHA1&digits=6&period=30")
}

/// Verify a 6-digit TOTP code with a ±1 step (30 s) window. totp-lite has no
/// verify helper, so the comparison is done against the three candidate
/// codes; the comparison itself is a plain string equality over 6 digits.
pub fn verify_totp(secret: &[u8], code: &str, now_unix: u64) -> bool {
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    for offset in [0u64, 30, u64::MAX - 29] {
        // offset wraps: now-30 computed as now.wrapping_add(u64::MAX-29).
        let t = now_unix.wrapping_add(offset);
        if totp_custom::<Sha1>(30, 6, secret, t) == code {
            return true;
        }
    }
    false
}

/// Generate `count` single-use recovery codes, format `XXXX-XXXX-XXXX`
/// from an unambiguous alphabet (no 0/O, 1/I/L).
pub fn new_recovery_codes(count: usize) -> Vec<String> {
    const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut rng = rand::rng();
    (0..count)
        .map(|_| {
            let chars: Vec<char> = (0..12)
                .map(|_| {
                    let idx = rng.random_range(0..ALPHABET.len());
                    ALPHABET[idx] as char
                })
                .collect();
            format!(
                "{}-{}-{}",
                chars[0..4].iter().collect::<String>(),
                chars[4..8].iter().collect::<String>(),
                chars[8..12].iter().collect::<String>()
            )
        })
        .collect()
}

/// Hash recovery codes like passwords (Argon2id, one PHC string each).
pub fn hash_recovery_codes(codes: &[String]) -> Result<Vec<String>, crate::error::EngineError> {
    codes.iter().map(|c| hash_password(c)).collect()
}

/// Check a presented recovery code against the stored hashes. Returns the
/// index of the matching code, if any. Callers must remove the matched code
/// (single-use).
pub fn find_recovery_code(hashes: &[String], presented: &str) -> Option<usize> {
    let presented = presented.trim();
    hashes.iter().position(|h| verify_password(h, presented))
}

/// AES-256-GCM encryption. Output is base64(nonce[12] || ciphertext).
pub fn encrypt(dek: &[u8; 32], plaintext: &[u8]) -> Result<String, crate::error::EngineError> {
    let cipher = Aes256Gcm::new_from_slice(dek)
        .map_err(|e| crate::error::EngineError::Crypto(format!("aes-gcm key: {e}")))?;
    let nonce_bytes: [u8; 12] = rand::rng().random();
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(nonce, plaintext)
        .map_err(|e| crate::error::EngineError::Crypto(format!("aes-gcm encrypt: {e}")))?;
    let mut blob = nonce_bytes.to_vec();
    blob.extend_from_slice(&ciphertext);
    Ok(BASE64.encode(&blob))
}

pub fn decrypt(
    dek: &[u8; 32],
    blob_b64: &str,
) -> Result<Zeroizing<Vec<u8>>, crate::error::EngineError> {
    let blob = BASE64
        .decode(blob_b64.as_bytes())
        .map_err(|e| crate::error::EngineError::Crypto(format!("base64 decode: {e}")))?;
    if blob.len() < 12 {
        return Err(crate::error::EngineError::Crypto(
            "ciphertext too short".to_string(),
        ));
    }
    let cipher = Aes256Gcm::new_from_slice(dek)
        .map_err(|e| crate::error::EngineError::Crypto(format!("aes-gcm key: {e}")))?;
    let nonce = Nonce::from_slice(&blob[..12]);
    let plaintext = cipher
        .decrypt(nonce, &blob[12..])
        .map_err(|e| crate::error::EngineError::Crypto(format!("aes-gcm decrypt: {e}")))?;
    Ok(Zeroizing::new(plaintext))
}

// ---------------------------------------------------------------------------
// Vault Phase 1 (issue #36, plan v0.22 §3.1): envelope encryption,
// cipher-suite v1. AES-256-GCM throughout; per-secret-version random
// DEK wrapped under a versioned KEK. AAD binds every ciphertext to
// its record identity so cross-record / cross-domain substitution
// fails GCM authentication. Canonical AAD encoding (suite v1,
// immutable): each field is an 8-byte big-endian length followed by
// its UTF-8 bytes, in the fixed order below; numeric versions render
// as decimal UTF-8. Purpose is always the first field.
// ---------------------------------------------------------------------------

pub const VAULT_CIPHER_SUITE_V1: i64 = 1;
pub const AAD_PURPOSE_SECRET_VALUE: &str = "vault-secret-value";
pub const AAD_PURPOSE_WRAPPED_DEK: &str = "vault-wrapped-dek";
pub const AAD_PURPOSE_KEY_BACKUP: &str = "vault-key-backup";

/// Canonical AAD encoding for cipher-suite v1 (plan §3.1): never bare
/// concatenation — distinct field tuples always encode distinctly.
pub fn aad_encode(fields: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for f in fields {
        out.extend_from_slice(&(f.len() as u64).to_be_bytes());
        out.extend_from_slice(f.as_bytes());
    }
    out
}

pub(crate) fn encrypt_with_aad(
    key: &[u8; 32],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<String, crate::error::EngineError> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| crate::error::EngineError::Crypto(format!("aes-gcm key: {e}")))?;
    let nonce_bytes: [u8; 12] = rand::rng().random();
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|e| crate::error::EngineError::Crypto(format!("aes-gcm encrypt: {e}")))?;
    let mut blob = nonce_bytes.to_vec();
    blob.extend_from_slice(&ciphertext);
    Ok(BASE64.encode(&blob))
}

/// Encrypt with a caller-chosen nonce (key-backup format v1
/// records the nonce in the header and binds it in the AAD).
pub(crate) fn encrypt_with_aad_nonce(
    key: &[u8; 32],
    plaintext: &[u8],
    aad: &[u8],
    nonce_bytes: &[u8; 12],
) -> Result<String, crate::error::EngineError> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| crate::error::EngineError::Crypto(format!("aes-gcm key: {e}")))?;
    let nonce = Nonce::from_slice(nonce_bytes);
    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|e| crate::error::EngineError::Crypto(format!("aes-gcm encrypt: {e}")))?;
    let mut blob = nonce_bytes.to_vec();
    blob.extend_from_slice(&ciphertext);
    Ok(BASE64.encode(&blob))
}

pub(crate) fn decrypt_with_aad(
    key: &[u8; 32],
    blob_b64: &str,
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>, crate::error::EngineError> {
    let blob = BASE64
        .decode(blob_b64.as_bytes())
        .map_err(|e| crate::error::EngineError::Crypto(format!("base64 decode: {e}")))?;
    if blob.len() < 12 + 16 {
        return Err(crate::error::EngineError::Crypto(
            "ciphertext too short".to_string(),
        ));
    }
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| crate::error::EngineError::Crypto(format!("aes-gcm key: {e}")))?;
    let nonce = Nonce::from_slice(&blob[..12]);
    let plaintext = cipher
        .decrypt(
            nonce,
            Payload {
                msg: &blob[12..],
                aad,
            },
        )
        .map_err(|_| {
            crate::error::EngineError::Crypto("aes-gcm decrypt failed (authentication)".to_string())
        })?;
    Ok(Zeroizing::new(plaintext))
}

/// Identity fields bound into every vault ciphertext (plan §3.1: the
/// five identifiers are never conflated).
pub struct EnvelopeIds<'a> {
    pub secret_id: &'a str,
    pub secret_version_id: &'a str,
    pub secret_dek_id: &'a str,
    pub kek_version: i64,
    pub cipher_suite_version: i64,
}

fn secret_value_aad(ids: &EnvelopeIds<'_>) -> Vec<u8> {
    let suite = ids.cipher_suite_version.to_string();
    aad_encode(&[
        AAD_PURPOSE_SECRET_VALUE,
        &suite,
        ids.secret_id,
        ids.secret_version_id,
        ids.secret_dek_id,
    ])
}

fn wrapped_dek_aad(ids: &EnvelopeIds<'_>) -> Vec<u8> {
    let suite = ids.cipher_suite_version.to_string();
    let kek = ids.kek_version.to_string();
    aad_encode(&[
        AAD_PURPOSE_WRAPPED_DEK,
        &suite,
        ids.secret_id,
        ids.secret_version_id,
        ids.secret_dek_id,
        &kek,
    ])
}

/// Encrypt a secret value under its per-version DEK (suite v1).
/// Output: base64(nonce[12] || ciphertext || tag[16]).
pub fn envelope_encrypt(
    dek: &[u8; 32],
    ids: &EnvelopeIds<'_>,
    plaintext: &[u8],
) -> Result<String, crate::error::EngineError> {
    if ids.cipher_suite_version != VAULT_CIPHER_SUITE_V1 {
        return Err(crate::error::EngineError::Crypto(format!(
            "unsupported cipher suite version {}",
            ids.cipher_suite_version
        )));
    }
    encrypt_with_aad(dek, plaintext, &secret_value_aad(ids))
}

/// Decrypt a secret value. Unknown suite versions are rejected
/// fail-closed with NO decryption attempt (plan §3.1); the caller
/// audits the rejection.
pub fn envelope_decrypt(
    dek: &[u8; 32],
    ids: &EnvelopeIds<'_>,
    blob_b64: &str,
) -> Result<Zeroizing<Vec<u8>>, crate::error::EngineError> {
    if ids.cipher_suite_version != VAULT_CIPHER_SUITE_V1 {
        return Err(crate::error::EngineError::Crypto(format!(
            "unsupported cipher suite version {}",
            ids.cipher_suite_version
        )));
    }
    decrypt_with_aad(dek, blob_b64, &secret_value_aad(ids))
}

/// Wrap a per-version DEK under a KEK (independent random nonce).
pub fn wrap_dek(
    kek: &[u8; 32],
    ids: &EnvelopeIds<'_>,
    dek: &[u8; 32],
) -> Result<String, crate::error::EngineError> {
    if ids.cipher_suite_version != VAULT_CIPHER_SUITE_V1 {
        return Err(crate::error::EngineError::Crypto(format!(
            "unsupported cipher suite version {}",
            ids.cipher_suite_version
        )));
    }
    encrypt_with_aad(kek, dek, &wrapped_dek_aad(ids))
}

/// Unwrap a per-version DEK. The unwrapped DEK is `Zeroizing` and is
/// never persisted.
pub fn unwrap_dek(
    kek: &[u8; 32],
    ids: &EnvelopeIds<'_>,
    wrapped_b64: &str,
) -> Result<Zeroizing<[u8; 32]>, crate::error::EngineError> {
    if ids.cipher_suite_version != VAULT_CIPHER_SUITE_V1 {
        return Err(crate::error::EngineError::Crypto(format!(
            "unsupported cipher suite version {}",
            ids.cipher_suite_version
        )));
    }
    let plain = decrypt_with_aad(kek, wrapped_b64, &wrapped_dek_aad(ids))?;
    if plain.len() != 32 {
        return Err(crate::error::EngineError::Crypto(
            "unwrapped DEK is not 32 bytes".to_string(),
        ));
    }
    let mut dek = [0u8; 32];
    dek.copy_from_slice(&plain);
    Ok(Zeroizing::new(dek))
}

/// Key-backup payload encryption (plan §3.7, domain
/// `vault-key-backup`): encrypt `plaintext` under a caller-derived
/// 32-byte key with AAD binding purpose, suite, KEK version and the
/// backup id. Distinct domain from secret values / wrapped DEKs, so
/// a backup blob can never be substituted for either.
#[allow(dead_code)] // tested envelope contract (plan §3.1)
pub fn key_backup_encrypt(
    key: &[u8; 32],
    kek_version: i64,
    backup_id: &str,
    plaintext: &[u8],
) -> Result<String, crate::error::EngineError> {
    let suite = VAULT_CIPHER_SUITE_V1.to_string();
    let kek = kek_version.to_string();
    let aad = aad_encode(&[AAD_PURPOSE_KEY_BACKUP, &suite, &kek, backup_id]);
    encrypt_with_aad(key, plaintext, &aad)
}

#[allow(dead_code)]
pub fn key_backup_decrypt(
    key: &[u8; 32],
    kek_version: i64,
    backup_id: &str,
    blob_b64: &str,
) -> Result<Zeroizing<Vec<u8>>, crate::error::EngineError> {
    let suite = VAULT_CIPHER_SUITE_V1.to_string();
    let kek = kek_version.to_string();
    let aad = aad_encode(&[AAD_PURPOSE_KEY_BACKUP, &suite, &kek, backup_id]);
    decrypt_with_aad(key, blob_b64, &aad)
}

/// HMAC-SHA256 (RFC 2104) over the existing `sha2` crate — no new
/// dependency. Used for vault audit-event auth tags (plan §3.4) and
/// the creation-seq reservation hash chain (§3.2). Same construction
/// as the Relay job-signing helper.
pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut key_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        let digest = Sha256::digest(key);
        key_block[..32].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0u8; BLOCK];
    let mut opad = [0u8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] = key_block[i] ^ 0x36;
        opad[i] = key_block[i] ^ 0x5c;
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

pub fn hmac_sha256_hex(key: &[u8], msg: &[u8]) -> String {
    HEXLOWER.encode(&hmac_sha256(key, msg))
}

/// HKDF-SHA256 (RFC 5869) over the existing HMAC construction — no
/// new dependency. `salt`/`info` per plan §3.4 for aggregate-auth.
pub fn hkdf_sha256(ikm: &[u8], salt: &[u8], info: &[u8], len: usize) -> Zeroizing<Vec<u8>> {
    let prk = hmac_sha256(salt, ikm);
    let mut out = Vec::with_capacity(len);
    let mut t: Vec<u8> = Vec::new();
    let mut counter = 1u8;
    while out.len() < len {
        let mut msg = t.clone();
        msg.extend_from_slice(info);
        msg.push(counter);
        t = hmac_sha256(&prk, &msg).to_vec();
        out.extend_from_slice(&t);
        counter += 1;
    }
    out.truncate(len);
    Zeroizing::new(out)
}

/// Aggregate-event authentication key K_aggregate-auth (plan §3.4):
/// HKDF-SHA256, 32-byte output, salt = SHA-256 of the canonical
/// encoding of ["molecule/vault/aggregate-auth", "salt"], info =
/// canonical encoding of ["molecule/vault/aggregate-auth",
/// kek_version decimal]. Never the raw KEK; version-separated.
pub fn aggregate_auth_key(kek: &[u8; 32], kek_version: i64) -> Zeroizing<[u8; 32]> {
    let salt = Sha256::digest(aad_encode(&["molecule/vault/aggregate-auth", "salt"]));
    let ver = kek_version.to_string();
    let info = aad_encode(&["molecule/vault/aggregate-auth", &ver]);
    let okm = hkdf_sha256(kek, &salt, &info, 32);
    let mut key = [0u8; 32];
    key.copy_from_slice(&okm);
    Zeroizing::new(key)
}

/// Key-backup passphrase stretching (plan §3.7 format v1): Argon2id
/// 64 MiB / 3 / 1, 16-byte salt, 32-byte output. Deliberately
/// stronger than login parameters.
pub fn derive_backup_key(
    passphrase: &[u8],
    salt: &[u8],
) -> Result<Zeroizing<[u8; 32]>, crate::error::EngineError> {
    let params = Params::new(64 * 1024, 3, 1, Some(32))
        .map_err(|e| crate::error::EngineError::Crypto(format!("argon2 params: {e}")))?;
    let argon = Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut out = [0u8; 32];
    argon
        .hash_password_into(passphrase, salt, &mut out)
        .map_err(|e| crate::error::EngineError::Crypto(format!("argon2 derive: {e}")))?;
    Ok(Zeroizing::new(out))
}

pub fn sha256_bytes_hex(data: &[u8]) -> String {
    HEXLOWER.encode(&Sha256::digest(data))
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    rand::rng().random()
}

/// Random secret for a TACACS+/RADIUS client, shown once at creation/rotation.
pub fn new_client_secret() -> String {
    rand::rng()
        .sample_iter(&Alphanumeric)
        .take(32)
        .map(char::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_gcm_roundtrip() {
        let dek: [u8; 32] = rand::rng().random();
        let blob = encrypt(&dek, b"top-secret-value").unwrap();
        assert_ne!(blob, "top-secret-value");
        let plain = decrypt(&dek, &blob).unwrap();
        assert_eq!(&*plain, b"top-secret-value");
        // A different key cannot decrypt it.
        let other: [u8; 32] = rand::rng().random();
        assert!(decrypt(&other, &blob).is_err());
        // Tampering is detected.
        let mut tampered = blob.clone();
        tampered.pop();
        assert!(decrypt(&dek, &tampered).is_err());
    }

    #[test]
    fn totp_verify_window() {
        let secret = new_totp_secret();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let code = totp_custom::<Sha1>(30, 6, &secret, now);
        assert!(verify_totp(&secret, &code, now));
        assert!(verify_totp(&secret, &code, now + 25)); // same step
        assert!(!verify_totp(&secret, "000000", now));
        assert!(!verify_totp(&secret, &code, now + 3600)); // far outside window
    }

    #[test]
    fn recovery_codes_hash_and_single_use_lookup() {
        let codes = new_recovery_codes(10);
        assert_eq!(codes.len(), 10);
        assert!(codes.iter().all(|c| c.len() == 14)); // XXXX-XXXX-XXXX
        let hashes = hash_recovery_codes(&codes).unwrap();
        let idx = find_recovery_code(&hashes, &codes[3]).unwrap();
        assert_eq!(idx, 3);
        assert!(find_recovery_code(&hashes, "AAAA-BBBB-CCCC").is_none());
    }

    #[test]
    fn argon2_hash_and_verify() {
        let hash = hash_password("correct-horse-battery").unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password(&hash, "correct-horse-battery"));
        assert!(!verify_password(&hash, "wrong-password"));
        assert!(!verify_password("not-a-hash", "correct-horse-battery"));
    }

    #[test]
    fn token_hash_is_stable_and_one_way() {
        let token = new_token();
        assert_eq!(token.len(), 64);
        assert_eq!(token_hash(&token), token_hash(&token));
        assert_ne!(token_hash(&token), token);
        assert_ne!(token_hash(&token), token_hash(&new_token()));
    }
    fn test_ids<'a>(kek_version: i64) -> EnvelopeIds<'a> {
        EnvelopeIds {
            secret_id: "sec-1",
            secret_version_id: "ver-1",
            secret_dek_id: "dek-1",
            kek_version,
            cipher_suite_version: VAULT_CIPHER_SUITE_V1,
        }
    }

    #[test]
    fn aad_encoding_distinguishes_tuples_and_order() {
        assert_ne!(aad_encode(&["ab", "c"]), aad_encode(&["a", "bc"]));
        assert_ne!(aad_encode(&["a", "b"]), aad_encode(&["b", "a"]));
        assert_ne!(aad_encode(&["a"]), aad_encode(&["a", ""]));
        assert_eq!(aad_encode(&["a", "b"]), aad_encode(&["a", "b"]));
    }

    #[test]
    fn envelope_roundtrip_and_substitution_rejected() {
        let kek: [u8; 32] = rand::rng().random();
        let dek: [u8; 32] = rand::rng().random();
        let ids = test_ids(1);
        let wrapped = wrap_dek(&kek, &ids, &dek).unwrap();
        let blob = envelope_encrypt(&dek, &ids, b"vault-value").unwrap();
        let unwrapped = unwrap_dek(&kek, &ids, &wrapped).unwrap();
        assert_eq!(&*unwrapped, &dek);
        let plain = envelope_decrypt(&unwrapped, &ids, &blob).unwrap();
        assert_eq!(&*plain, b"vault-value");
        // Cross-record substitution: same blob, different version id.
        let mut other = test_ids(1);
        other.secret_version_id = "ver-2";
        assert!(envelope_decrypt(&dek, &other, &blob).is_err());
        assert!(unwrap_dek(&kek, &other, &wrapped).is_err());
        // Cross-domain: wrapped DEK is not a secret value and vice versa.
        assert!(envelope_decrypt(&dek, &ids, &wrapped).is_err());
        // Wrong KEK version in AAD rejects unwrap.
        assert!(unwrap_dek(&kek, &test_ids(2), &wrapped).is_err());
        // Unknown suite: rejected without decryption.
        let mut bad = test_ids(1);
        bad.cipher_suite_version = 99;
        assert!(envelope_decrypt(&dek, &bad, &blob).is_err());
        assert!(unwrap_dek(&kek, &bad, &wrapped).is_err());
        assert!(envelope_encrypt(&dek, &bad, b"x").is_err());
    }

    #[test]
    fn key_backup_domain_separation() {
        let key: [u8; 32] = rand::rng().random();
        let blob = key_backup_encrypt(&key, 3, "backup-1", b"kek-material").unwrap();
        let plain = key_backup_decrypt(&key, 3, "backup-1", &blob).unwrap();
        assert_eq!(&*plain, b"kek-material");
        assert!(key_backup_decrypt(&key, 4, "backup-1", &blob).is_err());
        assert!(key_backup_decrypt(&key, 3, "backup-2", &blob).is_err());
    }

    #[test]
    fn hmac_sha256_rfc4231_vector() {
        // RFC 4231 test case 1.
        let key = [0x0bu8; 20];
        let tag = hmac_sha256_hex(&key, b"Hi There");
        assert_eq!(
            tag,
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    #[test]
    fn hkdf_rfc5869_case1() {
        let ikm = [0x0bu8; 22];
        let salt: Vec<u8> = (0x00..=0x0c).collect();
        let info: Vec<u8> = (0xf0..=0xf9).collect();
        let okm = hkdf_sha256(&ikm, &salt, &info, 42);
        assert_eq!(
            HEXLOWER.encode(&okm),
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
        );
    }

    #[test]
    fn aggregate_auth_key_version_separated_and_not_raw_kek() {
        let kek = [7u8; 32];
        let a = aggregate_auth_key(&kek, 1);
        let b = aggregate_auth_key(&kek, 2);
        assert_ne!(*a, *b);
        assert_ne!(*a, kek);
        assert_eq!(*a, *aggregate_auth_key(&kek, 1));
    }
}
