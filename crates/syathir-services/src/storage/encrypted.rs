use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use async_trait::async_trait;
use sha2::{Digest, Sha256};
use syathir_core::{Result, SyathirError};

use crate::storage::{resolve_storage_ring, Driver};

const ENC_MAGIC: &[u8; 6] = b"SYENC1";
const ENC_MAGIC_V2: &[u8; 6] = b"SYENC2";
const NONCE_LEN: usize = 12;
const STREAM_CHUNK_SIZE: usize = 64 * 1024;
const V2_HEADER_LEN: usize = ENC_MAGIC_V2.len() + NONCE_LEN + 4 + 8;

fn derive_chunk_nonce(base_nonce: &[u8; NONCE_LEN], chunk_idx: u64) -> [u8; NONCE_LEN] {
    let mut nonce = *base_nonce;
    let idx_bytes = chunk_idx.to_be_bytes();
    for i in 0..8 {
        nonce[4 + i] ^= idx_bytes[i];
    }
    nonce
}

fn chunk_aad(path: &str, chunk_idx: u64, is_final: bool) -> Vec<u8> {
    let mut aad = Vec::with_capacity(path.len() + 10);
    aad.extend_from_slice(path.as_bytes());
    aad.push(0);
    aad.extend_from_slice(&chunk_idx.to_be_bytes());
    aad.push(u8::from(is_final));
    aad
}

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

    /// Encrypts a byte stream in bounded 64 KiB AES-256-GCM chunks (`SYENC2` envelope)
    /// without buffering the full file in RAM, binding each chunk to `(path, chunk_idx, is_final)`.
    pub async fn put_stream<R: tokio::io::AsyncRead + Unpin + Send>(
        &self,
        path: &str,
        reader: &mut R,
    ) -> Result<u64> {
        use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

        let mut base_nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut base_nonce)
            .map_err(|e| SyathirError::Internal(format!("CSPRNG failure: {e}")))?;
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| SyathirError::Internal(format!("Cipher init failed: {e}")))?;

        // Spool encrypted chunks to a private temporary file so large uploads never buffer in RAM.
        let mut rand_id = [0u8; 16];
        getrandom::fill(&mut rand_id)
            .map_err(|e| SyathirError::Internal(format!("CSPRNG failure: {e}")))?;
        let hex_id: String = rand_id.iter().map(|b| format!("{b:02x}")).collect();
        let tmp_path = std::env::temp_dir().join(format!("syathir_syenc2_{hex_id}.tmp"));

        struct RemoveOnDrop(std::path::PathBuf);
        impl Drop for RemoveOnDrop {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _cleanup = RemoveOnDrop(tmp_path.clone());

        let mut open_opts = tokio::fs::OpenOptions::new();
        open_opts.create_new(true).read(true).write(true);
        #[cfg(unix)]
        {
            open_opts.mode(0o600);
        }
        let mut spool = open_opts
            .open(&tmp_path)
            .await
            .map_err(|e| SyathirError::Internal(format!("Failed to create SYENC2 spool file: {e}")))?;

        let mut header = Vec::with_capacity(V2_HEADER_LEN);
        header.extend_from_slice(ENC_MAGIC_V2);
        header.extend_from_slice(&base_nonce);
        header.extend_from_slice(&(STREAM_CHUNK_SIZE as u32).to_be_bytes());
        let len_pos = header.len() as u64;
        header.extend_from_slice(&0u64.to_be_bytes());
        spool
            .write_all(&header)
            .await
            .map_err(|e| SyathirError::Internal(format!("SYENC2 spool header write error: {e}")))?;

        let mut total_plain: u64 = 0;
        let mut chunk_idx: u64 = 0;
        let mut buf = vec![0u8; STREAM_CHUNK_SIZE];

        loop {
            let mut filled = 0usize;
            while filled < STREAM_CHUNK_SIZE {
                let n = reader
                    .read(&mut buf[filled..])
                    .await
                    .map_err(|e| SyathirError::Internal(format!("Stream read error: {e}")))?;
                if n == 0 {
                    break;
                }
                filled += n;
            }
            // When the stream length is an exact multiple of STREAM_CHUNK_SIZE,
            // the next iteration reads `filled == 0` and writes a final empty
            // authenticated chunk (`is_final = true`) so decryption always matches
            // the final-chunk AAD flag.
            let is_final = filled < STREAM_CHUNK_SIZE;
            let nonce = Nonce::from(derive_chunk_nonce(&base_nonce, chunk_idx));
            let aad = chunk_aad(path, chunk_idx, is_final);
            let ct = cipher
                .encrypt(
                    &nonce,
                    aes_gcm::aead::Payload {
                        msg: &buf[..filled],
                        aad: &aad,
                    },
                )
                .map_err(|e| SyathirError::Internal(format!("Chunk encryption failed: {e}")))?;
            spool
                .write_all(&(ct.len() as u32).to_be_bytes())
                .await
                .map_err(|e| SyathirError::Internal(format!("SYENC2 spool write error: {e}")))?;
            spool
                .write_all(&ct)
                .await
                .map_err(|e| SyathirError::Internal(format!("SYENC2 spool write error: {e}")))?;
            total_plain = total_plain.saturating_add(filled as u64);
            chunk_idx += 1;
            if is_final {
                break;
            }
        }

        spool
            .seek(std::io::SeekFrom::Start(len_pos))
            .await
            .map_err(|e| SyathirError::Internal(format!("SYENC2 spool seek error: {e}")))?;
        spool
            .write_all(&total_plain.to_be_bytes())
            .await
            .map_err(|e| SyathirError::Internal(format!("SYENC2 spool len patch error: {e}")))?;
        spool
            .flush()
            .await
            .map_err(|e| SyathirError::Internal(format!("SYENC2 spool flush error: {e}")))?;
        spool
            .seek(std::io::SeekFrom::Start(0))
            .await
            .map_err(|e| SyathirError::Internal(format!("SYENC2 spool rewind error: {e}")))?;

        self.inner.put_stream(path, Box::new(spool)).await?;
        Ok(total_plain)
    }

    fn decrypt_v2_chunks(&self, path: &str, blob: &[u8]) -> Result<Vec<u8>> {
        if blob.len() < V2_HEADER_LEN {
            return Err(SyathirError::Internal(
                "Stored SYENC2 object is truncated".into(),
            ));
        }
        let mut base_nonce = [0u8; NONCE_LEN];
        base_nonce.copy_from_slice(&blob[ENC_MAGIC_V2.len()..ENC_MAGIC_V2.len() + NONCE_LEN]);
        let plain_len_offset = ENC_MAGIC_V2.len() + NONCE_LEN + 4;
        let expected_plain_len = u64::from_be_bytes(
            blob[plain_len_offset..plain_len_offset + 8]
                .try_into()
                .map_err(|_| SyathirError::Internal("Invalid SYENC2 length header".into()))?,
        );

        for candidate in std::iter::once(&self.key).chain(self.previous_keys.iter()) {
            let cipher = Aes256Gcm::new_from_slice(candidate)
                .map_err(|e| SyathirError::Internal(format!("Cipher init failed: {e}")))?;
            let mut pos = V2_HEADER_LEN;
            let mut chunk_idx: u64 = 0;
            let mut plain = Vec::with_capacity((expected_plain_len as usize).min(1024 * 1024));
            let mut ok = true;

            while pos < blob.len() {
                if pos + 4 > blob.len() {
                    ok = false;
                    break;
                }
                let ct_len = u32::from_be_bytes(
                    blob[pos..pos + 4].try_into().unwrap_or([0; 4]),
                ) as usize;
                pos += 4;
                if ct_len < 16 || pos + ct_len > blob.len() {
                    ok = false;
                    break;
                }
                let ct = &blob[pos..pos + ct_len];
                pos += ct_len;
                let is_final = pos == blob.len();
                let nonce = Nonce::from(derive_chunk_nonce(&base_nonce, chunk_idx));
                let aad = chunk_aad(path, chunk_idx, is_final);
                match cipher.decrypt(&nonce, aes_gcm::aead::Payload { msg: ct, aad: &aad }) {
                    Ok(pt) => plain.extend_from_slice(&pt),
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
                chunk_idx += 1;
            }

            if ok && chunk_idx > 0 && plain.len() as u64 == expected_plain_len {
                return Ok(plain);
            }
        }
        Err(SyathirError::Internal(
            "Storage SYENC2 decryption/authentication failed (wrong key, wrong path, or tampered data)".into(),
        ))
    }

    fn decrypt_bytes(&self, path: &str, blob: &[u8]) -> Result<Vec<u8>> {
        if blob.len() >= ENC_MAGIC_V2.len() && &blob[..ENC_MAGIC_V2.len()] == ENC_MAGIC_V2 {
            return self.decrypt_v2_chunks(path, blob);
        }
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

    async fn put_stream(
        &self,
        path: &str,
        mut reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
    ) -> Result<()> {
        EncryptedDisk::put_stream(self, path, &mut reader).await?;
        Ok(())
    }

    async fn size(&self, path: &str) -> Result<u64> {
        use tokio::io::AsyncReadExt;
        if let Ok(mut stream) = self.inner.get_stream(path).await {
            let mut hdr = [0u8; V2_HEADER_LEN];
            let mut read = 0usize;
            while read < V2_HEADER_LEN {
                match stream.read(&mut hdr[read..]).await {
                    Ok(0) => break,
                    Ok(n) => read += n,
                    Err(_) => break,
                }
            }
            if read == V2_HEADER_LEN && &hdr[..ENC_MAGIC_V2.len()] == ENC_MAGIC_V2 {
                let plain_len_offset = ENC_MAGIC_V2.len() + NONCE_LEN + 4;
                if let Ok(bytes) = hdr[plain_len_offset..plain_len_offset + 8].try_into() {
                    return Ok(u64::from_be_bytes(bytes));
                }
            }
        }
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

        // Also verify SYENC2 chunked streaming encryption (> 2 chunks) roundtrip & tamper detection
        let large_plain: Vec<u8> = (0..(STREAM_CHUNK_SIZE * 2 + 1234))
            .map(|i| (i % 251) as u8)
            .collect();
        let mut cursor = std::io::Cursor::new(large_plain.as_slice());
        let written = disk.put_stream("backups/big.bin", &mut cursor).await.unwrap();
        assert_eq!(written, large_plain.len() as u64);
        let decoded = disk.get("backups/big.bin").await.unwrap();
        assert_eq!(decoded, large_plain);
        let raw_stream = disk.inner().get("backups/big.bin").await.unwrap();
        assert_eq!(&raw_stream[..6], ENC_MAGIC_V2);
        // Cross-path ciphertext swap must fail AAD authentication
        disk.inner().put("backups/swapped.bin", &raw_stream).await.unwrap();
        assert!(disk.get("backups/swapped.bin").await.is_err());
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

    #[tokio::test]
    async fn syenc2_put_stream_and_size_handle_exact_64kib_multiples_via_driver_trait() {
        let key = syathir_core::derive_domain_key(
            "syenc2-test-key-32-bytes-long!!!",
            syathir_core::KeyDomain::Storage,
        );
        let disk = EncryptedDisk::new(MemoryDisk::default(), key);
        let drv: &dyn Driver = &disk;

        for size in [0usize, 65_535, 65_536, 65_537, 131_072] {
            let payload: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            let path = format!("streams/file_{size}.bin");
            drv.put_stream(&path, Box::new(std::io::Cursor::new(payload.clone())))
                .await
                .unwrap();
            assert_eq!(drv.size(&path).await.unwrap(), size as u64, "size mismatch for {size}");
            let decrypted = drv.get(&path).await.unwrap();
            assert_eq!(decrypted, payload, "roundtrip mismatch for {size}");
        }
    }
}
