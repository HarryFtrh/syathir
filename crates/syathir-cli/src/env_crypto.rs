use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use zeroize::{Zeroize, Zeroizing};

const ENV_ENC_V2_MAGIC: &[u8; 4] = b"SYE2";
const ENV_ENC_V2_HEADER_LEN: usize = 4 + 16 + 12;

fn derive_v2_key(raw_key: &str, salt: &[u8; 16]) -> Result<Zeroizing<[u8; 32]>> {
    let clean = raw_key.trim();
    if let Some(stripped) = clean.strip_prefix("base64:") {
        let decoded = Zeroizing::new(
            BASE64
                .decode(stripped)
                .context("Invalid base64 in 'base64:' encryption key")?,
        );
        if decoded.len() != 32 {
            bail!(
                "Expected 32-byte key after 'base64:' prefix, got {} bytes",
                decoded.len()
            );
        }
        let mut hasher = Sha256::new();
        hasher.update(b"syathir-env-v2-raw:");
        hasher.update(salt);
        hasher.update(&*decoded);
        let res = hasher.finalize();
        let mut out = Zeroizing::new([0u8; 32]);
        out.copy_from_slice(&res);
        return Ok(out);
    }

    let mut out = Zeroizing::new([0u8; 32]);
    argon2::Argon2::default()
        .hash_password_into(clean.as_bytes(), salt, &mut *out)
        .map_err(|e| anyhow::anyhow!("Argon2id key derivation failed: {e}"))?;
    Ok(out)
}

pub fn derive_cipher_key(raw_key: &str) -> [u8; 32] {
    let clean = raw_key.trim();
    if let Some(stripped) = clean.strip_prefix("base64:") {
        if let Ok(decoded) = BASE64.decode(stripped) {
            let decoded = Zeroizing::new(decoded);
            if decoded.len() == 32 {
                let mut out = [0u8; 32];
                out.copy_from_slice(&decoded);
                return out;
            }
        }
    }

    let mut hasher = Sha256::new();
    hasher.update(clean.as_bytes());
    let res = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&res);
    out
}

pub fn encrypt_string(plaintext: &str, key: &str) -> Result<String> {
    if key.trim().len() < 16 {
        bail!("Encryption key must be at least 16 characters (or base64:<32-byte-key>)");
    }
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt)
        .map_err(|e| anyhow::anyhow!("CSPRNG failure generating salt: {e}"))?;
    let cipher_key = derive_v2_key(key, &salt)?;
    let cipher = Aes256Gcm::new_from_slice(&*cipher_key)
        .map_err(|e| anyhow::anyhow!("Cipher init failed: {e}"))?;

    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| anyhow::anyhow!("CSPRNG failure generating nonce: {e}"))?;
    let nonce = Nonce::from(nonce_bytes);

    let mut header = [0u8; ENV_ENC_V2_HEADER_LEN];
    header[..4].copy_from_slice(ENV_ENC_V2_MAGIC);
    header[4..20].copy_from_slice(&salt);
    header[20..32].copy_from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext.as_bytes(),
                aad: &header,
            },
        )
        .map_err(|e| anyhow::anyhow!("Encryption failed: {e}"))?;

    let mut payload = Vec::with_capacity(ENV_ENC_V2_HEADER_LEN + ciphertext.len());
    payload.extend_from_slice(&header);
    payload.extend_from_slice(&ciphertext);

    Ok(BASE64.encode(payload))
}

pub fn decrypt_string(encrypted_base64: &str, key: &str) -> Result<String> {
    if key.trim().is_empty() {
        bail!("Decryption key must not be empty");
    }
    let raw = BASE64
        .decode(encrypted_base64.trim())
        .context("Invalid base64 encoding in encrypted environment file")?;

    let plaintext_bytes =
        if raw.len() >= ENV_ENC_V2_HEADER_LEN + 16 && &raw[..4] == ENV_ENC_V2_MAGIC {
            let mut salt = [0u8; 16];
            salt.copy_from_slice(&raw[4..20]);
            let cipher_key = derive_v2_key(key, &salt)?;
            let cipher = Aes256Gcm::new_from_slice(&*cipher_key)
                .map_err(|e| anyhow::anyhow!("Cipher init failed: {e}"))?;
            let header = &raw[..ENV_ENC_V2_HEADER_LEN];
            let nonce = Nonce::try_from(&raw[20..32])
                .map_err(|_| anyhow::anyhow!("Invalid encrypted environment nonce"))?;
            let ciphertext = &raw[ENV_ENC_V2_HEADER_LEN..];

            match cipher.decrypt(
                &nonce,
                Payload {
                    msg: ciphertext,
                    aad: header,
                },
            ) {
                Ok(pt) => pt,
                // Backwards compatibility for pre-AAD SYE2 payloads.
                Err(_) => cipher.decrypt(&nonce, ciphertext).map_err(|_| {
                    anyhow::anyhow!("Decryption failed: invalid key or corrupted file")
                })?,
            }
        } else {
            if raw.len() < 12 + 16 {
                bail!("Encrypted payload is corrupted or truncated");
            }
            let (nonce_bytes, ciphertext) = raw.split_at(12);
            let cipher_key = Zeroizing::new(derive_cipher_key(key));
            let cipher = Aes256Gcm::new_from_slice(&*cipher_key)
                .map_err(|e| anyhow::anyhow!("Cipher init failed: {e}"))?;
            let nonce = Nonce::try_from(nonce_bytes)
                .map_err(|_| anyhow::anyhow!("Invalid encrypted environment nonce"))?;
            cipher
                .decrypt(&nonce, ciphertext)
                .map_err(|_| anyhow::anyhow!("Decryption failed: invalid key or corrupted file"))?
        };

    String::from_utf8(plaintext_bytes).map_err(|e| {
        let mut invalid = e.into_bytes();
        invalid.zeroize();
        anyhow::anyhow!("Decrypted environment payload is not valid UTF-8")
    })
}

fn write_private_file(output_path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut opts = fs::OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(output_path)
        .with_context(|| format!("Failed to open private file {:?}", output_path))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .with_context(|| format!("Failed to enforce 0600 permissions on {:?}", output_path))?;
    }
    file.write_all(bytes)
        .with_context(|| format!("Failed to write private file to {:?}", output_path))?;
    Ok(())
}

pub fn encrypt_env_file(input_path: &Path, output_path: &Path, key: &str) -> Result<()> {
    let content = Zeroizing::new(
        fs::read_to_string(input_path)
            .with_context(|| format!("Failed to read env file from {:?}", input_path))?,
    );
    let encrypted = encrypt_string(&content, key)?;
    write_private_file(output_path, encrypted.as_bytes())
        .with_context(|| format!("Failed to write encrypted file to {:?}", output_path))?;
    Ok(())
}

pub fn decrypt_env_file(input_path: &Path, output_path: &Path, key: &str) -> Result<()> {
    let content = fs::read_to_string(input_path)
        .with_context(|| format!("Failed to read encrypted file from {:?}", input_path))?;
    let decrypted = Zeroizing::new(decrypt_string(&content, key)?);
    write_private_file(output_path, decrypted.as_bytes())
        .with_context(|| format!("Failed to write decrypted env file to {:?}", output_path))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encrypt_and_decrypt_roundtrip() {
        let original = "DATABASE_URL=postgres://user:pass@localhost:5432/db\nAPP_KEY=secret123\n";
        let key = "my-super-secret-production-key";

        let encrypted = encrypt_string(original, key).expect("encryption succeeds");
        assert_ne!(original, encrypted);
        let decoded = BASE64.decode(&encrypted).unwrap();
        assert_eq!(&decoded[..4], ENV_ENC_V2_MAGIC);

        let decrypted = decrypt_string(&encrypted, key).expect("decryption succeeds");
        assert_eq!(original, decrypted);
    }

    #[test]
    fn test_decrypt_with_wrong_key_fails() {
        let original = "SECRET=12345";
        assert!(encrypt_string(original, "").is_err());
        assert!(encrypt_string(original, "short").is_err());
        let encrypted = encrypt_string(original, "correct-production-key-01").unwrap();

        let err = decrypt_string(&encrypted, "wrong-production-key-0001");
        assert!(err.is_err());
    }

    #[test]
    fn test_decrypt_sye2_tampered_header_fails() {
        let original = "SECRET=aad-bound-value";
        let key = "my-super-secret-production-key";
        let encrypted = encrypt_string(original, key).unwrap();
        let mut raw = BASE64.decode(&encrypted).unwrap();
        raw[5] ^= 0x01; // flip a bit in salt
        assert!(decrypt_string(&BASE64.encode(&raw), key).is_err());
        raw[5] ^= 0x01;
        raw[20] ^= 0x01; // flip a bit in nonce
        assert!(decrypt_string(&BASE64.encode(&raw), key).is_err());
    }

    #[test]
    fn test_decrypt_legacy_sye2_without_aad_and_raw_v1_compat() {
        let original = "LEGACY_SECRET=ok";
        let key = "my-super-secret-production-key";

        // Pre-AAD SYE2
        let salt = [7u8; 16];
        let nonce_bytes = [3u8; 12];
        let v2_key = derive_v2_key(key, &salt).unwrap();
        let v2_cipher = Aes256Gcm::new_from_slice(&*v2_key).unwrap();
        let ct = v2_cipher
            .encrypt(&Nonce::from(nonce_bytes), original.as_bytes())
            .unwrap();
        let mut pre_aad = Vec::new();
        pre_aad.extend_from_slice(ENV_ENC_V2_MAGIC);
        pre_aad.extend_from_slice(&salt);
        pre_aad.extend_from_slice(&nonce_bytes);
        pre_aad.extend_from_slice(&ct);
        assert_eq!(
            decrypt_string(&BASE64.encode(pre_aad), key).unwrap(),
            original
        );

        // Legacy raw v1 (no magic header, SHA-256 key)
        let v1_key = derive_cipher_key(key);
        let v1_cipher = Aes256Gcm::new_from_slice(&v1_key).unwrap();
        let v1_ct = v1_cipher
            .encrypt(&Nonce::from(nonce_bytes), original.as_bytes())
            .unwrap();
        let mut raw_v1 = Vec::new();
        raw_v1.extend_from_slice(&nonce_bytes);
        raw_v1.extend_from_slice(&v1_ct);
        assert_eq!(
            decrypt_string(&BASE64.encode(raw_v1), key).unwrap(),
            original
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_encrypt_and_decrypt_env_file_permissions_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join(".env");
        let enc = dir.path().join(".env.encrypted");
        let dec = dir.path().join(".env.restored");
        fs::write(&src, "APP_KEY=secret\n").unwrap();
        let key = "my-super-secret-production-key";

        encrypt_env_file(&src, &enc, key).unwrap();
        let enc_mode = fs::metadata(&enc).unwrap().permissions().mode() & 0o777;
        assert_eq!(enc_mode, 0o600);

        decrypt_env_file(&enc, &dec, key).unwrap();
        let dec_mode = fs::metadata(&dec).unwrap().permissions().mode() & 0o777;
        assert_eq!(dec_mode, 0o600);
    }
}
