//! Field-level AES-256-GCM column encryption & HMAC-SHA256 blind indexing for PII data
//! (e.g. NIK/KTP, NPWP, bank accounts, tenant API secrets).
//!
//! - [`encrypt_field`] / [`decrypt_field`]: Authenticated AES-256-GCM with fresh 96-bit OS-random nonce (`enc:v1:<base64>`).
//! - [`blind_index`]: Deterministic, case-normalized HMAC-SHA256 hex digest so encrypted columns
//!   remain searchable via fast `WHERE <col>_bidx = ?` indexes without exposing plaintext.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use syathir_core::{Result, SyathirError};

const FIELD_ENC_PREFIX: &str = "enc:v1:";
type HmacSha256 = Hmac<Sha256>;

fn derive_aes_key(secret: &str) -> Result<[u8; 32]> {
    if secret.trim().len() < 16 {
        return Err(SyathirError::Config(
            "Column encryption key must be at least 16 characters".into(),
        ));
    }
    let mut hasher = Sha256::new();
    hasher.update(b"syathir-orm-field-enc-v1:");
    hasher.update(secret.as_bytes());
    let digest = hasher.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&digest);
    Ok(key)
}

/// Encrypt a plaintext string column value using AES-256-GCM.
/// Output format: `enc:v1:<base64(12-byte-nonce || ciphertext || tag)>`.
pub fn encrypt_field(plaintext: &str, secret: &str) -> Result<String> {
    let key = derive_aes_key(secret)?;
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|_| SyathirError::Internal("Failed to initialize AES-256-GCM cipher".into()))?;

    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| SyathirError::Internal(format!("OS CSPRNG error: {e}")))?;
    let nonce = Nonce::from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(nonce, plaintext.as_bytes())
        .map_err(|_| SyathirError::Internal("Column encryption failed".into()))?;

    let mut buf = Vec::with_capacity(12 + ciphertext.len());
    buf.extend_from_slice(&nonce_bytes);
    buf.extend_from_slice(&ciphertext);
    Ok(format!("{FIELD_ENC_PREFIX}{}", STANDARD.encode(buf)))
}

/// Decrypt an `enc:v1:...` column value back into plaintext.
pub fn decrypt_field(encoded: &str, secret: &str) -> Result<String> {
    let b64 = encoded.strip_prefix(FIELD_ENC_PREFIX).ok_or_else(|| {
        SyathirError::Validation("Value does not have valid `enc:v1:` prefix".into())
    })?;
    let raw = STANDARD
        .decode(b64)
        .map_err(|_| SyathirError::Validation("Invalid base64 in encrypted column".into()))?;
    if raw.len() < 12 + 16 {
        return Err(SyathirError::Validation("Truncated encrypted column payload".into()));
    }
    let key = derive_aes_key(secret)?;
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|_| SyathirError::Internal("Failed to initialize AES-256-GCM cipher".into()))?;
    let nonce = Nonce::from_slice(&raw[..12]);
    let plaintext = cipher
        .decrypt(nonce, &raw[12..])
        .map_err(|_| SyathirError::Unauthorized)?;
    String::from_utf8(plaintext)
        .map_err(|_| SyathirError::Internal("Decrypted column is not valid UTF-8".into()))
}

/// Returns `true` if `val` is already encrypted with `enc:v1:`.
pub fn is_encrypted_field(val: &str) -> bool {
    val.starts_with(FIELD_ENC_PREFIX)
}

/// Compute a deterministic, domain-separated HMAC-SHA256 blind index for exact-match SQL lookups
/// (`WHERE nik_bidx = ?`) on encrypted PII columns.
///
/// Normalizes whitespace and ASCII case so `"327301..."` and `" 327301... "` produce the same index.
pub fn blind_index(column_context: &str, plaintext: &str, secret: &str) -> Result<String> {
    if secret.trim().len() < 16 {
        return Err(SyathirError::Config(
            "Blind index key must be at least 16 characters".into(),
        ));
    }
    let normalized = plaintext.trim().to_ascii_lowercase();
    let mut mac = <HmacSha256 as Mac>::new_from_slice(secret.as_bytes())
        .map_err(|_| SyathirError::Config("Invalid blind index key".into()))?;
    mac.update(b"syathir-bidx-v2:");
    mac.update(&(column_context.len() as u64).to_be_bytes());
    mac.update(column_context.as_bytes());
    mac.update(&(normalized.len() as u64).to_be_bytes());
    mac.update(normalized.as_bytes());
    Ok(hex::encode(mac.finalize().into_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_encryption_random_nonce_and_blind_index_lookup() {
        let key = "enterprise-pii-master-key-32-bytes-long";
        let nik = "3273011203900001";

        let c1 = encrypt_field(nik, key).unwrap();
        let c2 = encrypt_field(nik, key).unwrap();
        assert!(is_encrypted_field(&c1));
        assert_ne!(c1, c2, "Random nonce must produce unique ciphertexts");
        assert_eq!(decrypt_field(&c1, key).unwrap(), nik);
        assert_eq!(decrypt_field(&c2, key).unwrap(), nik);
        assert!(decrypt_field(&c1, "wrong-master-key-32-bytes-long").is_err());

        // Blind index is deterministic & domain-separated per column
        let idx1 = blind_index("employees.nik", nik, key).unwrap();
        let idx2 = blind_index("employees.nik", " 3273011203900001 ", key).unwrap();
        let idx_other_col = blind_index("customers.npwp", nik, key).unwrap();
        assert_eq!(idx1, idx2);
        assert_ne!(idx1, idx_other_col);
        assert_eq!(idx1.len(), 64);
    }
}
