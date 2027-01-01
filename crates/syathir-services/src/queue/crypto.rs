use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use sha2::{Digest, Sha256};
use syathir_core::{Result, SyathirError};
use zeroize::Zeroizing;

pub const ENCRYPTED_PAYLOAD_PREFIX: &str = "SYQENC1:";
pub const ENCRYPTED_PAYLOAD_V2_PREFIX: &str = "SYQENC2:";

pub fn resolve_queue_ring() -> Result<syathir_core::DomainKeyRing> {
    syathir_core::DomainKeyRing::resolve(syathir_core::KeyDomain::Queue, "syathir-dev-queue-secret")
}

pub fn resolve_queue_secret() -> Result<String> {
    Ok(resolve_queue_ring()?.primary_hex())
}

fn derive_key(secret: &str) -> Zeroizing<[u8; 32]> {
    Zeroizing::new(syathir_core::derive_domain_key(
        secret,
        syathir_core::KeyDomain::Queue,
    ))
}

fn derive_legacy_key(secret: &str) -> Zeroizing<[u8; 32]> {
    let mut hasher = Sha256::new();
    hasher.update(b"syathir-queue-payload-v1:");
    hasher.update(secret.as_bytes());
    Zeroizing::new(hasher.finalize().into())
}

pub fn is_encrypted_payload(payload: &str) -> bool {
    payload.starts_with(ENCRYPTED_PAYLOAD_PREFIX)
        || payload.starts_with(ENCRYPTED_PAYLOAD_V2_PREFIX)
}

/// Encrypt a queue payload with AES-256-GCM binding Associated Authenticated Data (AAD),
/// e.g. `"{queue}:{job_name}"`, preventing cross-queue or cross-job ciphertext swapping (`SYQENC2:`).
pub fn encrypt_payload_with_aad(plaintext: &str, aad: &str, secret: &str) -> Result<String> {
    let key = derive_key(secret);
    let cipher = Aes256Gcm::new_from_slice(&*key)
        .map_err(|e| SyathirError::Internal(format!("queue cipher init failed: {e}")))?;
    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| SyathirError::Internal(format!("queue nonce generation failed: {e}")))?;
    let nonce = Nonce::from(nonce_bytes);
    let ciphertext = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext.as_bytes(),
                aad: aad.as_bytes(),
            },
        )
        .map_err(|e| SyathirError::Internal(format!("queue payload encryption failed: {e}")))?;

    let mut wire = Vec::with_capacity(12 + ciphertext.len());
    wire.extend_from_slice(&nonce_bytes);
    wire.extend_from_slice(&ciphertext);
    let encoded = base64::engine::general_purpose::STANDARD.encode(wire);
    Ok(format!("{ENCRYPTED_PAYLOAD_V2_PREFIX}{encoded}"))
}

/// Decrypt a `SYQENC2:` payload enforcing matching AAD.
///
/// Rejects legacy non-AAD `SYQENC1:` ciphertexts and plaintext payloads by default
/// to prevent cross-queue / cross-job downgrade attacks. Use
/// [`decrypt_payload_with_aad_allow_legacy`] only during an explicit migration window.
pub fn decrypt_payload_with_aad(payload: &str, aad: &str, secret: &str) -> Result<String> {
    decrypt_payload_with_aad_strict(payload, aad, secret)
}

/// Opt-in migration helper: decrypts a `SYQENC2:` payload enforcing matching AAD,
/// falling back to legacy non-AAD `SYQENC1:` decryption for pre-migration in-flight jobs.
pub fn decrypt_payload_with_aad_allow_legacy(
    payload: &str,
    aad: &str,
    secret: &str,
) -> Result<String> {
    if payload.starts_with(ENCRYPTED_PAYLOAD_V2_PREFIX) {
        return decrypt_payload_with_aad_strict(payload, aad, secret);
    }
    decrypt_payload_with_secret(payload, secret)
}

/// Strict AAD decryption: ONLY accepts `SYQENC2:` ciphertexts bound to `aad`,
/// rejecting legacy non-AAD `SYQENC1:` downgrade attempts and plaintext payloads.
pub fn decrypt_payload_with_aad_strict(payload: &str, aad: &str, secret: &str) -> Result<String> {
    let (nonce_bytes, ciphertext) = decode_wire_with_prefix(payload, ENCRYPTED_PAYLOAD_V2_PREFIX)?;
    let key = derive_key(secret);
    decrypt_with_key_bytes_aad(&nonce_bytes, &ciphertext, aad.as_bytes(), &key)
}

pub fn encrypt_payload_with_secret(plaintext: &str, secret: &str) -> Result<String> {
    let key = derive_key(secret);
    let cipher = Aes256Gcm::new_from_slice(&*key)
        .map_err(|e| SyathirError::Internal(format!("queue cipher init failed: {e}")))?;
    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| SyathirError::Internal(format!("queue nonce generation failed: {e}")))?;
    let nonce = Nonce::from(nonce_bytes);
    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_bytes())
        .map_err(|e| SyathirError::Internal(format!("queue payload encryption failed: {e}")))?;

    let mut wire = Vec::with_capacity(12 + ciphertext.len());
    wire.extend_from_slice(&nonce_bytes);
    wire.extend_from_slice(&ciphertext);
    let encoded = base64::engine::general_purpose::STANDARD.encode(wire);
    Ok(format!("{ENCRYPTED_PAYLOAD_PREFIX}{encoded}"))
}

fn decrypt_with_key_bytes(nonce_bytes: &[u8], ciphertext: &[u8], key: &[u8; 32]) -> Result<String> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| SyathirError::Internal(format!("queue cipher init failed: {e}")))?;
    let nonce = Nonce::try_from(nonce_bytes)
        .map_err(|_| SyathirError::Validation("Invalid queue payload nonce".into()))?;
    let plaintext = cipher.decrypt(&nonce, ciphertext).map_err(|_| {
        SyathirError::Validation(
            "Queue payload decryption failed (wrong APP_KEY or tampered payload)".into(),
        )
    })?;
    String::from_utf8(plaintext)
        .map_err(|e| SyathirError::Validation(format!("Decrypted queue payload is not UTF-8: {e}")))
}

fn decrypt_with_key_bytes_aad(
    nonce_bytes: &[u8],
    ciphertext: &[u8],
    aad: &[u8],
    key: &[u8; 32],
) -> Result<String> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| SyathirError::Internal(format!("queue cipher init failed: {e}")))?;
    let nonce = Nonce::try_from(nonce_bytes)
        .map_err(|_| SyathirError::Validation("Invalid queue payload nonce".into()))?;
    let plaintext = cipher
        .decrypt(
            &nonce,
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| {
            SyathirError::Validation(
                "Queue payload decryption failed (wrong key, mismatched AAD, or tampered payload)"
                    .into(),
            )
        })?;
    String::from_utf8(plaintext)
        .map_err(|e| SyathirError::Validation(format!("Decrypted queue payload is not UTF-8: {e}")))
}

fn decode_wire_with_prefix(payload: &str, prefix: &str) -> Result<(Vec<u8>, Vec<u8>)> {
    let b64 = payload.strip_prefix(prefix).ok_or_else(|| {
        SyathirError::Validation(format!(
            "Job payload is not encrypted with {} format",
            prefix.trim_end_matches(':')
        ))
    })?;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|e| {
            SyathirError::Validation(format!("Invalid encrypted queue payload base64: {e}"))
        })?;
    if raw.len() < 12 + 16 {
        return Err(SyathirError::Validation(
            "Truncated encrypted queue payload".into(),
        ));
    }
    let (nonce_bytes, ciphertext) = raw.split_at(12);
    Ok((nonce_bytes.to_vec(), ciphertext.to_vec()))
}

fn decode_wire(payload: &str) -> Result<(Vec<u8>, Vec<u8>)> {
    decode_wire_with_prefix(payload, ENCRYPTED_PAYLOAD_PREFIX)
}

pub fn decrypt_payload_with_secret(payload: &str, secret: &str) -> Result<String> {
    let (nonce_bytes, ciphertext) = decode_wire(payload)?;
    let key = derive_key(secret);
    if let Ok(plain) = decrypt_with_key_bytes(&nonce_bytes, &ciphertext, &key) {
        return Ok(plain);
    }
    let legacy_key = derive_legacy_key(secret);
    decrypt_with_key_bytes(&nonce_bytes, &ciphertext, &legacy_key)
}

pub fn encrypt_payload(plaintext: &str) -> Result<String> {
    let ring = resolve_queue_ring()?;
    let cipher = Aes256Gcm::new_from_slice(ring.primary_bytes())
        .map_err(|e| SyathirError::Internal(format!("queue cipher init failed: {e}")))?;
    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| SyathirError::Internal(format!("queue nonce generation failed: {e}")))?;
    let nonce = Nonce::from(nonce_bytes);
    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_bytes())
        .map_err(|e| SyathirError::Internal(format!("queue payload encryption failed: {e}")))?;

    let mut wire = Vec::with_capacity(12 + ciphertext.len());
    wire.extend_from_slice(&nonce_bytes);
    wire.extend_from_slice(&ciphertext);
    let encoded = base64::engine::general_purpose::STANDARD.encode(wire);
    Ok(format!("{ENCRYPTED_PAYLOAD_PREFIX}{encoded}"))
}

pub fn decrypt_payload_strict(payload: &str) -> Result<String> {
    if !is_encrypted_payload(payload) {
        return Err(SyathirError::Validation(
            "Unencrypted queue payload rejected by encrypted handler".into(),
        ));
    }
    let ring = resolve_queue_ring()?;
    if payload.starts_with(ENCRYPTED_PAYLOAD_V2_PREFIX) {
        let (nonce_bytes, ciphertext) =
            decode_wire_with_prefix(payload, ENCRYPTED_PAYLOAD_V2_PREFIX)?;
        for key in ring.all_keys() {
            if let Ok(plain) = decrypt_with_key_bytes_aad(&nonce_bytes, &ciphertext, b"", key) {
                return Ok(plain);
            }
        }
        return Err(SyathirError::Validation(
            "SYQENC2 payload decryption failed (use decrypt_payload_with_aad_strict when payload is bound to non-empty AAD)"
                .into(),
        ));
    }
    let (nonce_bytes, ciphertext) = decode_wire(payload)?;
    for key in ring.all_keys() {
        if let Ok(plain) = decrypt_with_key_bytes(&nonce_bytes, &ciphertext, key) {
            return Ok(plain);
        }
    }
    for legacy_raw in ring.legacy_raw_secrets() {
        let legacy_key = derive_legacy_key(legacy_raw);
        if let Ok(plain) = decrypt_with_key_bytes(&nonce_bytes, &ciphertext, &legacy_key) {
            return Ok(plain);
        }
    }
    Err(SyathirError::Validation(
        "Queue payload decryption failed (wrong APP_KEY/QUEUE_ENCRYPTION_KEY or tampered payload)"
            .into(),
    ))
}

pub fn decrypt_payload_or_plain(payload: &str) -> Result<String> {
    if !is_encrypted_payload(payload) {
        return Ok(payload.to_string());
    }
    decrypt_payload_strict(payload)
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
        assert_ne!(
            enc1, enc2,
            "random 96-bit nonce must produce distinct ciphertexts"
        );

        let dec = decrypt_payload_with_secret(&enc1, secret).unwrap();
        assert_eq!(dec, plain);

        assert!(decrypt_payload_with_secret(&enc1, "wrong-key").is_err());

        let mut tampered = enc1.clone();
        let last = tampered.pop().unwrap();
        tampered.push(if last == 'A' { 'B' } else { 'A' });
        assert!(decrypt_payload_with_secret(&tampered, secret).is_err());
    }

    #[test]
    fn queue_payload_aad_rejects_cross_queue_swap() {
        let secret = "super-secret-queue-key-32-bytes!";
        let plain = r#"{"amount":50000}"#;
        let enc = encrypt_payload_with_aad(plain, "billing:charge", secret).unwrap();
        assert!(enc.starts_with(ENCRYPTED_PAYLOAD_V2_PREFIX));
        assert!(is_encrypted_payload(&enc));
        assert_eq!(
            decrypt_payload_with_aad(&enc, "billing:charge", secret).unwrap(),
            plain
        );
        assert!(
            decrypt_payload_with_aad(&enc, "emails:send", secret).is_err(),
            "swapping encrypted job payload to another queue/job AAD must fail"
        );
    }

    #[test]
    fn queue_payload_aad_strict_rejects_syqenc1_downgrade_and_strict_accepts_syqenc2() {
        let secret = "super-secret-queue-key-32-bytes!";
        let plain = r#"{"secret":"token"}"#;
        let v1 = encrypt_payload_with_secret(plain, secret).unwrap();
        let v2 = encrypt_payload_with_aad(plain, "billing:charge", secret).unwrap();

        // Default decrypt_payload_with_aad is strict: rejects SYQENC1 downgrade and plaintext.
        assert!(decrypt_payload_with_aad(&v1, "billing:charge", secret).is_err());
        assert!(decrypt_payload_with_aad(plain, "billing:charge", secret).is_err());
        assert_eq!(
            decrypt_payload_with_aad(&v2, "billing:charge", secret).unwrap(),
            plain
        );
        assert!(decrypt_payload_with_aad(&v2, "emails:send", secret).is_err());

        // Explicit opt-in migration helper accepts SYQENC1 and matching SYQENC2.
        assert_eq!(
            decrypt_payload_with_aad_allow_legacy(&v1, "billing:charge", secret).unwrap(),
            plain
        );
        assert_eq!(
            decrypt_payload_with_aad_allow_legacy(&v2, "billing:charge", secret).unwrap(),
            plain
        );
        assert!(decrypt_payload_with_aad_allow_legacy(&v2, "emails:send", secret).is_err());

        // Strict alias rejects SYQENC1 downgrade and plaintext.
        assert!(decrypt_payload_with_aad_strict(&v1, "billing:charge", secret).is_err());
        assert!(decrypt_payload_with_aad_strict(plain, "billing:charge", secret).is_err());
        // Strict accepts matching SYQENC2 and rejects wrong AAD.
        assert_eq!(
            decrypt_payload_with_aad_strict(&v2, "billing:charge", secret).unwrap(),
            plain
        );
        assert!(decrypt_payload_with_aad_strict(&v2, "emails:send", secret).is_err());

        // decrypt_payload_strict accepts SYQENC2 encrypted with the resolved queue ring & empty AAD.
        let ring = resolve_queue_ring().unwrap();
        let v2_empty = encrypt_payload_with_aad(plain, "", ring.raw_primary()).unwrap();
        assert_eq!(decrypt_payload_strict(&v2_empty).unwrap(), plain);
        // Non-empty AAD gives a clear error instead of claiming "not SYQENC1".
        let v2_bound = encrypt_payload_with_aad(plain, "orders:ship", ring.raw_primary()).unwrap();
        let err = decrypt_payload_strict(&v2_bound).unwrap_err();
        assert!(err.to_string().contains("SYQENC2"));
    }
}
