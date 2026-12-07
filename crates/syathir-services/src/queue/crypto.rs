//! Transparent AES-256-GCM at-rest encryption for queued job payloads.
//!
//! Prevents sensitive PII / financial / OTP job payloads from sitting in plaintext inside
//! PostgreSQL/SQLite `jobs` tables or Redis lists.
//!
//! Wire format: `"SYQENC1:" || base64_standard(12-byte random nonce || ciphertext + 16-byte GCM tag)`

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use sha2::{Digest, Sha256};
use syathir_core::{Result, SyathirError};

/// Prefix identifying an AES-256-GCM encrypted queue payload.
pub const ENCRYPTED_PAYLOAD_PREFIX: &str = "SYQENC1:";

/// Resolve `APP_KEY` for queue payload encryption (fail-closed in production).
pub fn resolve_queue_secret() -> Result<String> {
    if let Ok(key) = std::env::var("APP_KEY") {
        let trimmed = key.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    if syathir_core::is_production() {
        return Err(SyathirError::Config(
            "APP_KEY must be set in production to encrypt/decrypt queue job payloads".into(),
        ));
    }
    Ok("syathir-dev-queue-secret".to_string())
}

fn derive_key(secret: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"syathir-queue-payload-v1:");
    hasher.update(secret.as_bytes());
    hasher.finalize().into()
}

/// Returns `true` if `payload` carries the [`ENCRYPTED_PAYLOAD_PREFIX`].
pub fn is_encrypted_payload(payload: &str) -> bool {
    payload.starts_with(ENCRYPTED_PAYLOAD_PREFIX)
}

/// Encrypt a serialized job payload string using AES-256-GCM with a random 96-bit nonce.
pub fn encrypt_payload_with_secret(plaintext: &str, secret: &str) -> Result<String> {
    let key = derive_key(secret);
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|e| SyathirError::Internal(format!("queue cipher init failed: {e}")))?;
    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| SyathirError::Internal(format!("queue nonce generation failed: {e}")))?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(nonce, plaintext.as_bytes())
        .map_err(|e| SyathirError::Internal(format!("queue payload encryption failed: {e}")))?;

    let mut wire = Vec::with_capacity(12 + ciphertext.len());
    wire.extend_from_slice(&nonce_bytes);
    wire.extend_from_slice(&ciphertext);
    let encoded = base64::engine::general_purpose::STANDARD.encode(wire);
    Ok(format!("{ENCRYPTED_PAYLOAD_PREFIX}{encoded}"))
}

/// Decrypt a job payload string produced by [`encrypt_payload_with_secret`].
/// If `payload` is not prefixed with [`ENCRYPTED_PAYLOAD_PREFIX`], returns an error.
pub fn decrypt_payload_with_secret(payload: &str, secret: &str) -> Result<String> {
    let b64 = payload.strip_prefix(ENCRYPTED_PAYLOAD_PREFIX).ok_or_else(|| {
        SyathirError::Validation("Job payload is not encrypted with SYQENC1 format".into())
    })?;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|e| SyathirError::Validation(format!("Invalid encrypted queue payload base64: {e}")))?;
    if raw.len() < 12 + 16 {
        return Err(SyathirError::Validation(
            "Truncated encrypted queue payload".into(),
        ));
    }
    let (nonce_bytes, ciphertext) = raw.split_at(12);
    let key = derive_key(secret);
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|e| SyathirError::Internal(format!("queue cipher init failed: {e}")))?;
    let plaintext = cipher
        .decrypt(Nonce::from_slice(nonce_bytes), ciphertext)
        .map_err(|_| {
            SyathirError::Validation(
                "Queue payload decryption failed (wrong APP_KEY or tampered payload)".into(),
            )
        })?;
    String::from_utf8(plaintext)
        .map_err(|e| SyathirError::Validation(format!("Decrypted queue payload is not UTF-8: {e}")))
}

/// Encrypt a job payload using `APP_KEY` (fail-closed in production).
pub fn encrypt_payload(plaintext: &str) -> Result<String> {
    let secret = resolve_queue_secret()?;
    encrypt_payload_with_secret(plaintext, &secret)
}

/// Strictly decrypt a `SYQENC1:` job payload using `APP_KEY` (fail-closed in production).
/// Rejects plaintext payloads to prevent downgrade attacks on encrypted job handlers.
pub fn decrypt_payload_strict(payload: &str) -> Result<String> {
    if !is_encrypted_payload(payload) {
        return Err(SyathirError::Validation(
            "Unencrypted queue payload rejected by encrypted handler".into(),
        ));
    }
    let secret = resolve_queue_secret()?;
    decrypt_payload_with_secret(payload, &secret)
}

/// Decrypt a job payload using `APP_KEY` (fail-closed in production).
/// If the payload is plaintext (does not start with `SYQENC1:`), returns it unchanged for
/// backward-compatible rolling upgrades.
pub fn decrypt_payload_or_plain(payload: &str) -> Result<String> {
    if !is_encrypted_payload(payload) {
        return Ok(payload.to_string());
    }
    let secret = resolve_queue_secret()?;
    decrypt_payload_with_secret(payload, &secret)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_queue_payload_roundtrip_and_tamper_detection() {
        let secret = "super-secret-queue-key-32-bytes!";
        let plain = r#"{"email":"ceo@company.com","otp":"849201"}"#;

        let enc1 = encrypt_payload_with_secret(plain, secret).unwrap();
        let enc2 = encrypt_payload_with_secret(plain, secret).unwrap();

        assert!(is_encrypted_payload(&enc1));
        assert!(!enc1.contains("849201"));
        assert_ne!(enc1, enc2, "random 96-bit nonce must produce distinct ciphertexts");

        let dec = decrypt_payload_with_secret(&enc1, secret).unwrap();
        assert_eq!(dec, plain);

        // Wrong key fails
        assert!(decrypt_payload_with_secret(&enc1, "wrong-key").is_err());

        // Tampered ciphertext fails
        let mut tampered = enc1.clone();
        let last = tampered.pop().unwrap();
        tampered.push(if last == 'A' { 'B' } else { 'A' });
        assert!(decrypt_payload_with_secret(&tampered, secret).is_err());
    }
}
