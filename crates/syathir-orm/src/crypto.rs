use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use syathir_core::{Result, SyathirError};
use zeroize::{Zeroize, Zeroizing};

const FIELD_ENC_V1_PREFIX: &str = "enc:v1:";
const FIELD_ENC_V2_PREFIX: &str = "enc:v2:";
const FIELD_ENC_V3_PREFIX: &str = "enc:v3:";
type HmacSha256 = Hmac<Sha256>;

fn validate_secret_material(secret: &str, label: &str) -> Result<()> {
    let trimmed = secret.trim();
    if let Some(b64) = trimmed.strip_prefix("base64:") {
        let decoded = STANDARD
            .decode(b64.trim())
            .map_err(|_| SyathirError::Config(format!("Invalid base64 in {label}")))?;
        if decoded.len() < 16 {
            return Err(SyathirError::Config(format!(
                "{label} must decode to at least 16 bytes"
            )));
        }
        return Ok(());
    }
    if trimmed.len() < 16 {
        return Err(SyathirError::Config(format!(
            "{label} must be at least 16 characters"
        )));
    }
    Ok(())
}

fn derive_aes_key(secret: &str) -> Result<Zeroizing<[u8; 32]>> {
    validate_secret_material(secret, "Column encryption key")?;
    Ok(Zeroizing::new(syathir_core::derive_domain_key(
        secret,
        syathir_core::KeyDomain::Orm,
    )))
}

fn derive_legacy_aes_key(secret: &str) -> Zeroizing<[u8; 32]> {
    let mut hasher = Sha256::new();
    hasher.update(b"syathir-orm-field-enc-v1:");
    hasher.update(secret.as_bytes());
    let digest = hasher.finalize();
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&digest);
    key
}

fn encrypt_with_prefix_and_aad(
    plaintext: &str,
    aad: Option<&[u8]>,
    secret: &str,
    prefix: &str,
) -> Result<String> {
    let key = derive_aes_key(secret)?;
    let cipher = Aes256Gcm::new_from_slice(&*key)
        .map_err(|_| SyathirError::Internal("Failed to initialize AES-256-GCM cipher".into()))?;

    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| SyathirError::Internal(format!("OS CSPRNG error: {e}")))?;
    let nonce = Nonce::from(nonce_bytes);

    let ciphertext = match aad {
        Some(aad_bytes) => cipher.encrypt(
            &nonce,
            Payload {
                msg: plaintext.as_bytes(),
                aad: aad_bytes,
            },
        ),
        None => cipher.encrypt(&nonce, plaintext.as_bytes()),
    }
    .map_err(|_| SyathirError::Internal("Column encryption failed".into()))?;

    let mut buf = Vec::with_capacity(12 + ciphertext.len());
    buf.extend_from_slice(&nonce_bytes);
    buf.extend_from_slice(&ciphertext);
    Ok(format!("{prefix}{}", STANDARD.encode(buf)))
}

fn encrypt_with_prefix(plaintext: &str, secret: &str, prefix: &str) -> Result<String> {
    encrypt_with_prefix_and_aad(plaintext, None, secret, prefix)
}

fn decrypt_payload_b64_with_aad(b64: &str, aad: Option<&[u8]>, secret: &str) -> Result<String> {
    let raw = STANDARD
        .decode(b64)
        .map_err(|_| SyathirError::Validation("Invalid base64 in encrypted column".into()))?;
    if raw.len() < 12 + 16 {
        return Err(SyathirError::Validation("Truncated encrypted column payload".into()));
    }
    let nonce = Nonce::try_from(&raw[..12])
        .map_err(|_| SyathirError::Validation("Invalid encrypted column nonce".into()))?;
    let key = derive_aes_key(secret)?;
    let cipher = Aes256Gcm::new_from_slice(&*key)
        .map_err(|_| SyathirError::Internal("Failed to initialize AES-256-GCM cipher".into()))?;
    let decrypt_res = match aad {
        Some(aad_bytes) => cipher.decrypt(
            &nonce,
            Payload {
                msg: &raw[12..],
                aad: aad_bytes,
            },
        ),
        None => cipher.decrypt(&nonce, &raw[12..]),
    };
    let plaintext = match decrypt_res {
        Ok(pt) => pt,
        Err(_) if aad.is_none() => {
            let legacy_key = derive_legacy_aes_key(secret);
            let legacy_cipher = Aes256Gcm::new_from_slice(&*legacy_key).map_err(|_| {
                SyathirError::Internal("Failed to initialize AES-256-GCM cipher".into())
            })?;
            legacy_cipher
                .decrypt(&nonce, &raw[12..])
                .map_err(|_| SyathirError::Unauthorized)?
        }
        Err(_) => return Err(SyathirError::Unauthorized),
    };
    String::from_utf8(plaintext)
        .map_err(|_| SyathirError::Internal("Decrypted column is not valid UTF-8".into()))
}

fn decrypt_payload_b64(b64: &str, secret: &str) -> Result<String> {
    decrypt_payload_b64_with_aad(b64, None, secret)
}

pub fn encrypt_field(plaintext: &str, secret: &str) -> Result<String> {
    encrypt_with_prefix(plaintext, secret, FIELD_ENC_V1_PREFIX)
}

/// Encrypt a database column value using AES-256-GCM with Associated Authenticated Data (AAD),
/// binding the ciphertext to a specific context (e.g. `"users.national_id"`) to prevent
/// cross-column or cross-row ciphertext swapping (`enc:v3:` format).
pub fn encrypt_field_with_aad(plaintext: &str, aad: &str, secret: &str) -> Result<String> {
    encrypt_with_prefix_and_aad(plaintext, Some(aad.as_bytes()), secret, FIELD_ENC_V3_PREFIX)
}

pub fn decrypt_field(encoded: &str, secret: &str) -> Result<String> {
    if let Some(b64) = encoded.strip_prefix(FIELD_ENC_V1_PREFIX) {
        return decrypt_payload_b64(b64, secret);
    }
    if let Some((_ver, b64)) = strip_versioned_prefix(encoded) {
        return decrypt_payload_b64(b64, secret);
    }
    Err(SyathirError::Validation(
        "Value does not have valid `enc:v*:` prefix".into(),
    ))
}

/// Decrypt a column value with expected AAD (`enc:v3:` enforces AAD match; legacy `enc:v1:` / `enc:v2:`
/// remain readable for zero-downtime migration).
pub fn decrypt_field_with_aad(encoded: &str, aad: &str, secret: &str) -> Result<String> {
    if let Some(b64) = encoded.strip_prefix(FIELD_ENC_V3_PREFIX) {
        return decrypt_payload_b64_with_aad(b64, Some(aad.as_bytes()), secret);
    }
    decrypt_field(encoded, secret)
}

fn strip_versioned_prefix(encoded: &str) -> Option<(u32, &str)> {
    let rest = encoded.strip_prefix("enc:v")?;
    let (ver_str, b64) = rest.split_once(':')?;
    let ver: u32 = ver_str.parse().ok()?;
    Some((ver, b64))
}

#[derive(Clone)]
pub struct EncryptionKeyring {
    current_version: u32,
    current_secret: String,
    previous_secrets: Vec<(Option<u32>, String)>,
}

impl Drop for EncryptionKeyring {
    fn drop(&mut self) {
        self.current_secret.zeroize();
        for (_, sec) in &mut self.previous_secrets {
            sec.zeroize();
        }
    }
}

impl EncryptionKeyring {
    pub fn new(current_secret: impl Into<String>) -> Result<Self> {
        let s = current_secret.into();
        let _ = derive_aes_key(&s)?;
        Ok(Self {
            current_version: 2,
            current_secret: s,
            previous_secrets: Vec::new(),
        })
    }

    pub fn from_env() -> Result<Self> {
        let domain_ring =
            syathir_core::DomainKeyRing::resolve_required(syathir_core::KeyDomain::Orm).map_err(
                |_| {
                    SyathirError::Config(
                        "DB_ENCRYPTION_KEY or APP_KEY (>=16 chars) is required for EncryptionKeyring"
                            .into(),
                    )
                },
            )?;
        let current = domain_ring.raw_primary().to_string();
        if current.len() < 16 {
            return Err(SyathirError::Config(
                "DB_ENCRYPTION_KEY or APP_KEY (>=16 chars) is required for EncryptionKeyring"
                    .into(),
            ));
        }
        let mut ring = Self::new(current)?;
        for item in domain_ring.legacy_raw_secrets().skip(1) {
            if item.len() >= 16 {
                ring = ring.with_previous_key(item);
            }
        }
        Ok(ring)
    }

    pub fn with_version(mut self, version: u32) -> Self {
        self.current_version = version.max(1);
        self
    }

    pub fn with_previous_key(mut self, old_secret: impl Into<String>) -> Self {
        let s = old_secret.into();
        if s.trim().len() >= 16 {
            self.previous_secrets.push((None, s));
        }
        self
    }

    pub fn with_versioned_previous_key(mut self, version: u32, old_secret: impl Into<String>) -> Self {
        let s = old_secret.into();
        if s.trim().len() >= 16 {
            self.previous_secrets.push((Some(version), s));
        }
        self
    }

    pub fn encrypt(&self, plaintext: &str) -> Result<String> {
        let prefix = if self.current_version == 2 {
            FIELD_ENC_V2_PREFIX.to_string()
        } else {
            format!("enc:v{}:", self.current_version)
        };
        encrypt_with_prefix(plaintext, &self.current_secret, &prefix)
    }

    pub fn decrypt(&self, encoded: &str) -> Result<String> {
        let Some((ver, b64)) = strip_versioned_prefix(encoded) else {
            return Err(SyathirError::Validation(
                "Value does not have valid `enc:v*:` prefix".into(),
            ));
        };
        if ver == self.current_version {
            if let Ok(plain) = decrypt_payload_b64(b64, &self.current_secret) {
                return Ok(plain);
            }
        }
        for (opt_ver, prev_secret) in &self.previous_secrets {
            if opt_ver.is_none() || *opt_ver == Some(ver) {
                if let Ok(plain) = decrypt_payload_b64(b64, prev_secret) {
                    return Ok(plain);
                }
            }
        }
        if ver != self.current_version {
            if let Ok(plain) = decrypt_payload_b64(b64, &self.current_secret) {
                return Ok(plain);
            }
        }
        Err(SyathirError::Unauthorized)
    }

    pub fn needs_reencryption(&self, encoded: &str) -> bool {
        match strip_versioned_prefix(encoded) {
            Some((ver, b64)) => {
                ver != self.current_version
                    || decrypt_payload_b64(b64, &self.current_secret).is_err()
            }
            None => false,
        }
    }

    pub fn rotate(&self, encoded: &str) -> Result<String> {
        let plain = self.decrypt(encoded)?;
        self.encrypt(&plain)
    }

    pub fn encrypt_with_aad(&self, plaintext: &str, aad: &str) -> Result<String> {
        encrypt_with_prefix_and_aad(
            plaintext,
            Some(aad.as_bytes()),
            &self.current_secret,
            FIELD_ENC_V3_PREFIX,
        )
    }

    pub fn decrypt_with_aad(&self, encoded: &str, aad: &str) -> Result<String> {
        if let Some(b64) = encoded.strip_prefix(FIELD_ENC_V3_PREFIX) {
            if let Ok(plain) =
                decrypt_payload_b64_with_aad(b64, Some(aad.as_bytes()), &self.current_secret)
            {
                return Ok(plain);
            }
            for (_, prev_secret) in &self.previous_secrets {
                if let Ok(plain) =
                    decrypt_payload_b64_with_aad(b64, Some(aad.as_bytes()), prev_secret)
                {
                    return Ok(plain);
                }
            }
            return Err(SyathirError::Unauthorized);
        }
        self.decrypt(encoded)
    }
}

pub fn is_encrypted_field(val: &str) -> bool {
    strip_versioned_prefix(val).is_some()
}

pub fn blind_index(column_context: &str, plaintext: &str, secret: &str) -> Result<String> {
    if secret.trim().len() < 16 {
        return Err(SyathirError::Config(
            "Blind index key must be at least 16 characters".into(),
        ));
    }
    let normalized = plaintext.trim().to_ascii_lowercase();
    let derived = syathir_core::derive_domain_key(secret, syathir_core::KeyDomain::Orm);
    let mut mac = <HmacSha256 as hmac::KeyInit>::new_from_slice(&derived)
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
        let national_id = "1234567890123456";

        let c1 = encrypt_field(national_id, key).unwrap();
        let c2 = encrypt_field(national_id, key).unwrap();
        assert!(is_encrypted_field(&c1));
        assert_ne!(c1, c2, "Random nonce must produce unique ciphertexts");
        assert_eq!(decrypt_field(&c1, key).unwrap(), national_id);
        assert_eq!(decrypt_field(&c2, key).unwrap(), national_id);
        assert!(decrypt_field(&c1, "wrong-master-key-32-bytes-long").is_err());

        let idx1 = blind_index("employees.national_id", national_id, key).unwrap();
        let idx2 = blind_index("employees.national_id", " 1234567890123456 ", key).unwrap();
        let idx_other_col = blind_index("customers.tax_id", national_id, key).unwrap();
        assert_eq!(idx1, idx2);
        assert_ne!(idx1, idx_other_col);
        assert_eq!(idx1.len(), 64);
    }

    #[test]
    fn keyring_rotation_decrypts_v1_and_reencrypts_as_v2() {
        let old_key = "legacy-v1-master-key-32-bytes-long";
        let new_key = "rotated-v2-master-key-32-bytes-long";
        let legacy_cipher = encrypt_field("TAX-012345", old_key).unwrap();
        assert!(legacy_cipher.starts_with("enc:v1:"));

        let ring = EncryptionKeyring::new(new_key)
            .unwrap()
            .with_versioned_previous_key(1, old_key);
        assert!(ring.needs_reencryption(&legacy_cipher));
        assert_eq!(ring.decrypt(&legacy_cipher).unwrap(), "TAX-012345");

        let rotated = ring.rotate(&legacy_cipher).unwrap();
        assert!(rotated.starts_with("enc:v2:"));
        assert!(!ring.needs_reencryption(&rotated));
        assert_eq!(ring.decrypt(&rotated).unwrap(), "TAX-012345");
    }

    #[test]
    fn hkdf_decrypt_falls_back_to_legacy_sha256_ciphertext() {
        let secret = "legacy-compat-master-key-32-bytes";
        let legacy_key = derive_legacy_aes_key(secret);
        let cipher = Aes256Gcm::new_from_slice(&*legacy_key).unwrap();
        let nonce_bytes = [7u8; 12];
        let ct = cipher
            .encrypt(&Nonce::try_from(nonce_bytes.as_slice()).unwrap(), b"legacy-ssn-999".as_slice())
            .unwrap();
        let mut raw = Vec::with_capacity(12 + ct.len());
        raw.extend_from_slice(&nonce_bytes);
        raw.extend_from_slice(&ct);
        let legacy_encoded = format!("enc:v1:{}", STANDARD.encode(raw));

        assert_eq!(decrypt_field(&legacy_encoded, secret).unwrap(), "legacy-ssn-999");
    }

    #[test]
    fn aad_bound_column_encryption_rejects_cross_column_swap() {
        let key = "enterprise-pii-master-key-32-bytes-long";
        let ct = encrypt_field_with_aad("123-45-6789", "employees.ssn", key).unwrap();
        assert!(ct.starts_with("enc:v3:"));
        assert!(is_encrypted_field(&ct));
        assert_eq!(
            decrypt_field_with_aad(&ct, "employees.ssn", key).unwrap(),
            "123-45-6789"
        );
        assert!(
            decrypt_field_with_aad(&ct, "customers.tax_id", key).is_err(),
            "swapping ciphertext to a different column AAD must fail authentication"
        );
    }
}
