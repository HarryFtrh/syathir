use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;

pub fn derive_cipher_key(raw_key: &str) -> [u8; 32] {
    let clean = raw_key.trim();
    if let Some(stripped) = clean.strip_prefix("base64:") {
        if let Ok(decoded) = BASE64.decode(stripped) {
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
    let cipher_key = derive_cipher_key(key);
    let cipher = Aes256Gcm::new_from_slice(&cipher_key)
        .map_err(|e| anyhow::anyhow!("Cipher init failed: {e}"))?;

    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| anyhow::anyhow!("CSPRNG failure generating nonce: {e}"))?;
    let nonce = Nonce::from(nonce_bytes);

    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_bytes())
        .map_err(|e| anyhow::anyhow!("Encryption failed: {e}"))?;

    let mut payload = Vec::with_capacity(12 + ciphertext.len());
    payload.extend_from_slice(&nonce_bytes);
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

    if raw.len() < 12 + 16 {
        bail!("Encrypted payload is corrupted or truncated");
    }

    let (nonce_bytes, ciphertext) = raw.split_at(12);
    let cipher_key = derive_cipher_key(key);
    let cipher = Aes256Gcm::new_from_slice(&cipher_key)
        .map_err(|e| anyhow::anyhow!("Cipher init failed: {e}"))?;
    let nonce = Nonce::try_from(nonce_bytes)
        .map_err(|_| anyhow::anyhow!("Invalid encrypted environment nonce"))?;

    let plaintext_bytes = cipher
        .decrypt(&nonce, ciphertext)
        .map_err(|_| anyhow::anyhow!("Decryption failed: invalid key or corrupted file"))?;

    let plaintext = String::from_utf8(plaintext_bytes)
        .context("Decrypted environment payload is not valid UTF-8")?;

    Ok(plaintext)
}

pub fn encrypt_env_file(input_path: &Path, output_path: &Path, key: &str) -> Result<()> {
    let content = fs::read_to_string(input_path)
        .with_context(|| format!("Failed to read env file from {:?}", input_path))?;
    let encrypted = encrypt_string(&content, key)?;
    fs::write(output_path, encrypted)
        .with_context(|| format!("Failed to write encrypted file to {:?}", output_path))?;
    Ok(())
}

pub fn decrypt_env_file(input_path: &Path, output_path: &Path, key: &str) -> Result<()> {
    use std::io::Write;
    let content = fs::read_to_string(input_path)
        .with_context(|| format!("Failed to read encrypted file from {:?}", input_path))?;
    let decrypted = decrypt_string(&content, key)?;
    let mut opts = fs::OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(output_path)
        .with_context(|| format!("Failed to open decrypted env file {:?}", output_path))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(output_path, fs::Permissions::from_mode(0o600)).with_context(|| {
            format!("Failed to enforce 0600 permissions on {:?}", output_path)
        })?;
    }
    file.write_all(decrypted.as_bytes())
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
}
