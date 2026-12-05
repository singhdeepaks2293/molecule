//! Cryptographic primitives for the Molecule AAA engine.
//!
//! All primitives come from maintained crates — nothing here is implemented
//! from scratch: Argon2id (`argon2`), TOTP (`totp-lite`), AES-256-GCM
//! (`aes-gcm`), SHA-256 (`sha2`), CSPRNG (`rand`).
//!
//! No function in this module ever logs its inputs.

use aes_gcm::{
    aead::{Aead, KeyInit},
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
}
