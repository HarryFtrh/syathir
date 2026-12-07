//! Transparent AES-256-GCM at-rest encryption wrapper for any [`Driver`] (`LocalDisk`, `S3Driver`, `MemoryDisk`).
//!
//! Wire format: `MAGIC ("SYENC1", 6 bytes) || NONCE (12 random bytes) || CIPHERTEXT + 16-byte GCM tag`.
//!
//! Every `put()` generates a fresh cryptographically random 96-bit nonce via `getrandom`, ensuring
//! semantic security (identical files produce distinct ciphertexts) and tamper detection on `get()`.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use async_trait::async_trait;
use sha2::{Digest, Sha256};
use syathir_core::{Result, SyathirError};

use crate::storage::{resolve_storage_secret, Driver};

const ENC_MAGIC: &[u8; 6] = b"SYENC1";
const NONCE_LEN: usize = 12;

/// Wraps any [`Driver`] with transparent AES-256-GCM encryption at rest.
#[derive(Clone)]
pub struct EncryptedDisk<D: Driver> {
    inner: D,
    key: [u8; 32],
}

impl<D: Driver> EncryptedDisk<D> {
    /// Wrap `inner` with an explicit 256-bit key.
    pub fn new(inner: D, key: [u8; 32]) -> Self {
        Self { inner, key }
    }

    /// Derive a domain-separated 256-bit AES-GCM key from `secret` via SHA-256.
    pub fn from_secret(inner: D, secret: &str) -> Result<Self> {
        let trimmed = secret.trim();
        if trimmed.is_empty() {
            return Err(SyathirError::Config(
                "EncryptedDisk secret cannot be empty".into(),
            ));
        }
        let mut hasher = Sha256::new();
        hasher.update(b"syathir-storage-aes256gcm-v1:");
        hasher.update(trimmed.as_bytes());
        let digest = hasher.finalize();
        let mut key = [0u8; 32];
        key.copy_from_slice(&digest);
        Ok(Self { inner, key })
    }

    /// Build an [`EncryptedDisk`] using `APP_KEY` (fail-closed in production).
    pub fn from_app_key(inner: D) -> Result<Self> {
        let secret = resolve_storage_secret()?;
        Self::from_secret(inner, &secret)
    }

    /// Borrow the underlying raw driver (for inspection or testing).
    pub fn inner(&self) -> &D {
        &self.inner
    }

    fn encrypt_bytes(&self, path: &str, plaintext: &[u8]) -> Result<Vec<u8>> {
        let mut nonce_bytes = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce_bytes)
            .map_err(|e| SyathirError::Internal(format!("CSPRNG failure: {e}")))?;

        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| SyathirError::Internal(format!("Cipher init failed: {e}")))?;
        let nonce = Nonce::from_slice(&nonce_bytes);
        let payload = aes_gcm::aead::Payload {
            msg: plaintext,
            aad: path.as_bytes(),
        };
        let ciphertext = cipher
            .encrypt(nonce, payload)
            .map_err(|e| SyathirError::Internal(format!("Storage encryption failed: {e}")))?;

        let mut out = Vec::with_capacity(ENC_MAGIC.len() + NONCE_LEN + ciphertext.len());
        out.extend_from_slice(ENC_MAGIC);
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    fn decrypt_bytes(&self, path: &str, blob: &[u8]) -> Result<Vec<u8>> {
        let min_len = ENC_MAGIC.len() + NONCE_LEN + 16;
        if blob.len() < min_len || &blob[..ENC_MAGIC.len()] != ENC_MAGIC {
            return Err(SyathirError::Internal(
                "Stored object is not a valid Syathir encrypted payload".into(),
            ));
        }
        let nonce_start = ENC_MAGIC.len();
        let ct_start = nonce_start + NONCE_LEN;
        let nonce = Nonce::from_slice(&blob[nonce_start..ct_start]);
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| SyathirError::Internal(format!("Cipher init failed: {e}")))?;
        let payload = aes_gcm::aead::Payload {
            msg: &blob[ct_start..],
            aad: path.as_bytes(),
        };
        cipher
            .decrypt(nonce, payload)
            .map_err(|_| SyathirError::Internal("Storage decryption/authentication failed (wrong key, wrong path, or tampered data)".into()))
    }
}

#[async_trait]
impl<D: Driver> Driver for EncryptedDisk<D> {
    async fn put(&self, path: &str, bytes: &[u8]) -> Result<()> {
        let encrypted = self.encrypt_bytes(path, bytes)?;
        self.inner.put(path, &encrypted).await
    }

    async fn get(&self, path: &str) -> Result<Vec<u8>> {
        let blob = self.inner.get(path).await?;
        self.decrypt_bytes(path, &blob)
    }

    async fn delete(&self, path: &str) -> Result<()> {
        self.inner.delete(path).await
    }

    async fn exists(&self, path: &str) -> Result<bool> {
        self.inner.exists(path).await
    }

    async fn size(&self, path: &str) -> Result<u64> {
        const ENVELOPE_OVERHEAD: u64 = (ENC_MAGIC.len() + NONCE_LEN + 16) as u64;
        let raw_size = self.inner.size(path).await?;
        raw_size.checked_sub(ENVELOPE_OVERHEAD).ok_or_else(|| {
            SyathirError::Internal(
                "Stored object is smaller than Syathir encrypted envelope header".into(),
            )
        })
    }

    fn url(&self, path: &str) -> Result<String> {
        self.inner.url(path)
    }

    async fn temporary_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        self.inner.temporary_url(path, expires_in).await
    }

    async fn temporary_upload_url(
        &self,
        path: &str,
        expires_in: std::time::Duration,
    ) -> Result<String> {
        self.inner.temporary_upload_url(path, expires_in).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::MemoryDisk;

    #[tokio::test]
    async fn encrypted_disk_roundtrip_random_nonce_and_tamper_detection() {
        let disk = EncryptedDisk::from_secret(MemoryDisk::default(), "super-secret-app-key").unwrap();

        let plaintext = b"confidential invoice pdf bytes";
        disk.put("invoices/inv-01.pdf", plaintext).await.unwrap();
        disk.put("invoices/inv-02.pdf", plaintext).await.unwrap();

        // Raw bytes in backing store must NOT equal plaintext and must differ per nonce
        let raw1 = disk.inner().get("invoices/inv-01.pdf").await.unwrap();
        let raw2 = disk.inner().get("invoices/inv-02.pdf").await.unwrap();
        assert_ne!(raw1, plaintext);
        assert_ne!(raw1, raw2);
        assert_eq!(&raw1[..6], b"SYENC1");

        // Transparent decrypt returns exact plaintext & O(1) size matches plaintext length
        assert_eq!(disk.size("invoices/inv-01.pdf").await.unwrap(), plaintext.len() as u64);
        let dec = disk.get("invoices/inv-01.pdf").await.unwrap();
        assert_eq!(dec, plaintext);

        // Tampering a single byte must fail GCM authentication
        let mut tampered = raw1;
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        disk.inner().put("invoices/inv-01.pdf", &tampered).await.unwrap();
        assert!(disk.get("invoices/inv-01.pdf").await.is_err());
    }
}
