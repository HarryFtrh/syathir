use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use async_trait::async_trait;
use sha2::{Digest, Sha256};
use syathir_core::{Result, SyathirError};

use crate::storage::{resolve_storage_ring, Driver};

const ENC_MAGIC: &[u8; 6] = b"SYENC1";
const NONCE_LEN: usize = 12;

fn derive_legacy_storage_key(secret: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"syathir-storage-aes256gcm-v1:");
    hasher.update(secret.trim().as_bytes());
    let digest = hasher.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&digest);
    key
}

#[derive(Clone)]
pub struct EncryptedDisk<D: Driver> {
    inner: D,
    key: [u8; 32],
    previous_keys: Vec<[u8; 32]>,
}

impl<D: Driver> EncryptedDisk<D> {

    pub fn new(inner: D, key: [u8; 32]) -> Self {
        Self {
            inner,
            key,
            previous_keys: Vec::new(),
        }
    }

    /// Registers an additional decryption key (e.g. rotated previous key) used as fallback on `get`.
    pub fn with_previous_key(mut self, key: [u8; 32]) -> Self {
        self.previous_keys.push(key);
        self
    }

    pub fn from_secret(inner: D, secret: &str) -> Result<Self> {
        let trimmed = secret.trim();
        if trimmed.is_empty() {
            return Err(SyathirError::Config(
                "EncryptedDisk secret cannot be empty".into(),
            ));
        }
        let key = syathir_core::derive_domain_key(trimmed, syathir_core::KeyDomain::Storage);
        let legacy = derive_legacy_storage_key(trimmed);
        Ok(Self {
            inner,
            key,
            previous_keys: vec![legacy],
        })
    }

    pub fn from_app_key(inner: D) -> Result<Self> {
        let ring = resolve_storage_ring()?;
        let mut previous_keys: Vec<[u8; 32]> = ring.all_keys().skip(1).copied().collect();
        for legacy_raw in ring.legacy_raw_secrets() {
            previous_keys.push(derive_legacy_storage_key(legacy_raw));
        }
        Ok(Self {
            inner,
            key: *ring.primary_bytes(),
            previous_keys,
        })
    }

    pub fn inner(&self) -> &D {
        &self.inner
    }

    fn encrypt_bytes(&self, path: &str, plaintext: &[u8]) -> Result<Vec<u8>> {
        let mut nonce_bytes = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce_bytes)
            .map_err(|e| SyathirError::Internal(format!("CSPRNG failure: {e}")))?;

        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| SyathirError::Internal(format!("Cipher init failed: {e}")))?;
        let nonce = Nonce::from(nonce_bytes);
        let payload = aes_gcm::aead::Payload {
            msg: plaintext,
            aad: path.as_bytes(),
        };
        let ciphertext = cipher
            .encrypt(&nonce, payload)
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
        let nonce = Nonce::try_from(&blob[nonce_start..ct_start])
            .map_err(|_| SyathirError::Internal("Invalid storage nonce".into()))?;
        for candidate in std::iter::once(&self.key).chain(self.previous_keys.iter()) {
            let cipher = Aes256Gcm::new_from_slice(candidate)
                .map_err(|e| SyathirError::Internal(format!("Cipher init failed: {e}")))?;
            let payload = aes_gcm::aead::Payload {
                msg: &blob[ct_start..],
                aad: path.as_bytes(),
            };
            if let Ok(plaintext) = cipher.decrypt(&nonce, payload) {
                return Ok(plaintext);
            }
        }
        Err(SyathirError::Internal(
            "Storage decryption/authentication failed (wrong key, wrong path, or tampered data)".into(),
        ))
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

    async fn list(&self, prefix: &str) -> Result<Vec<String>> {
        self.inner.list(prefix).await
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

    fn url(&self, _path: &str) -> Result<String> {
        Err(SyathirError::Config(
            "Direct url() is disabled on EncryptedDisk because it would serve raw ciphertext; stream via Storage::get() instead".into(),
        ))
    }

    async fn temporary_url(&self, _path: &str, _expires_in: std::time::Duration) -> Result<String> {
        Err(SyathirError::Config(
            "Presigned temporary_url is disabled on EncryptedDisk because it would serve raw ciphertext".into(),
        ))
    }

    async fn temporary_upload_url(
        &self,
        _path: &str,
        _expires_in: std::time::Duration,
    ) -> Result<String> {
        Err(SyathirError::Config(
            "Presigned temporary_upload_url is disabled on EncryptedDisk because it would bypass encryption".into(),
        ))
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

        let raw1 = disk.inner().get("invoices/inv-01.pdf").await.unwrap();
        let raw2 = disk.inner().get("invoices/inv-02.pdf").await.unwrap();
        assert_ne!(raw1, plaintext);
        assert_ne!(raw1, raw2);
        assert_eq!(&raw1[..6], b"SYENC1");

        assert_eq!(disk.size("invoices/inv-01.pdf").await.unwrap(), plaintext.len() as u64);
        let dec = disk.get("invoices/inv-01.pdf").await.unwrap();
        assert_eq!(dec, plaintext);

        let mut tampered = raw1;
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        disk.inner().put("invoices/inv-01.pdf", &tampered).await.unwrap();
        assert!(disk.get("invoices/inv-01.pdf").await.is_err());
    }

    #[tokio::test]
    async fn encrypted_disk_rotates_keys_with_previous_key_fallback() {
        let mem = MemoryDisk::default();
        let old_key = syathir_core::derive_domain_key(
            "old-storage-key-32-bytes-long!!",
            syathir_core::KeyDomain::Storage,
        );
        let new_key = syathir_core::derive_domain_key(
            "new-storage-key-32-bytes-long!!",
            syathir_core::KeyDomain::Storage,
        );

        let old_disk = EncryptedDisk::new(mem, old_key);
        old_disk.put("docs/secret.txt", b"top-secret").await.unwrap();
        let raw_blob = old_disk.inner().get("docs/secret.txt").await.unwrap();

        let mem2 = MemoryDisk::default();
        mem2.put("docs/secret.txt", &raw_blob).await.unwrap();
        let rotated_disk = EncryptedDisk::new(mem2, new_key).with_previous_key(old_key);
        assert_eq!(rotated_disk.get("docs/secret.txt").await.unwrap(), b"top-secret");
    }
}
