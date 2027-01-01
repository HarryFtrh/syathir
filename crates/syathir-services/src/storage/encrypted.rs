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
const MAX_V2_CHUNK_SIZE: usize = 16 * 1024 * 1024;
const V2_HEADER_LEN: usize = ENC_MAGIC_V2.len() + NONCE_LEN + 4 + 8;

async fn read_exact_or_eof<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
    buf: &mut [u8],
) -> std::io::Result<usize> {
    use tokio::io::AsyncReadExt;
    let mut filled = 0usize;
    while filled < buf.len() {
        let n = reader.read(&mut buf[filled..]).await?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Ok(filled)
}

struct Syenc2StreamReader {
    rx: tokio::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>,
    buf: Vec<u8>,
    offset: usize,
    done: bool,
}

impl tokio::io::AsyncRead for Syenc2StreamReader {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        out: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        loop {
            if self.offset < self.buf.len() {
                let remaining = &self.buf[self.offset..];
                let to_copy = remaining.len().min(out.remaining());
                out.put_slice(&remaining[..to_copy]);
                self.offset += to_copy;
                if self.offset == self.buf.len() {
                    self.buf.clear();
                    self.offset = 0;
                }
                return std::task::Poll::Ready(Ok(()));
            }
            if self.done {
                return std::task::Poll::Ready(Ok(()));
            }
            match self.rx.poll_recv(cx) {
                std::task::Poll::Ready(Some(Ok(chunk))) => {
                    if !chunk.is_empty() {
                        self.buf = chunk;
                        self.offset = 0;
                    }
                }
                std::task::Poll::Ready(Some(Err(err))) => {
                    self.done = true;
                    return std::task::Poll::Ready(Err(err));
                }
                std::task::Poll::Ready(None) => {
                    self.done = true;
                    return std::task::Poll::Ready(Ok(()));
                }
                std::task::Poll::Pending => return std::task::Poll::Pending,
            }
        }
    }
}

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

/// `EncryptedDisk` type for encrypted.
#[derive(Clone)]
pub struct EncryptedDisk<D: Driver> {
    inner: D,
    key: [u8; 32],
    previous_keys: Vec<[u8; 32]>,
}

impl<D: Driver> Drop for EncryptedDisk<D> {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.key.zeroize();
        for key in &mut self.previous_keys {
            key.zeroize();
        }
    }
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
        if trimmed.len() < 32 {
            return Err(SyathirError::Config(
                "EncryptedDisk secret must be at least 32 characters".into(),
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
        self.put_stream_with_limit(path, reader, crate::storage::max_stream_bytes())
            .await
    }

    pub(crate) async fn put_stream_with_limit<R: tokio::io::AsyncRead + Unpin + Send>(
        &self,
        path: &str,
        reader: &mut R,
        max_bytes: u64,
    ) -> Result<u64> {
        use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

        crate::storage::LocalDisk::validate_relative_path(path)?;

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
        let mut spool = open_opts.open(&tmp_path).await.map_err(|e| {
            SyathirError::Internal(format!("Failed to create SYENC2 spool file: {e}"))
        })?;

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
        let mut limited = reader.take(max_bytes.saturating_add(1));

        loop {
            let mut filled = 0usize;
            while filled < STREAM_CHUNK_SIZE {
                let n = limited
                    .read(&mut buf[filled..])
                    .await
                    .map_err(|e| SyathirError::Internal(format!("Stream read error: {e}")))?;
                if n == 0 {
                    break;
                }
                filled += n;
            }
            if total_plain.saturating_add(filled as u64) > max_bytes {
                return Err(SyathirError::Validation(format!(
                    "Upload stream exceeds maximum allowed size ({max_bytes} bytes)"
                )));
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

        let framing_overhead = (V2_HEADER_LEN as u64).saturating_add(
            (max_bytes / (STREAM_CHUNK_SIZE as u64))
                .saturating_add(1)
                .saturating_mul(20),
        );
        let inner_limit = max_bytes.saturating_add(framing_overhead);
        self.inner
            .put_stream_with_limit(path, Box::new(spool), inner_limit)
            .await?;
        Ok(total_plain)
    }

    fn decrypt_v2_chunks_with_keys(
        key: &[u8; 32],
        previous_keys: &[[u8; 32]],
        path: &str,
        blob: &[u8],
    ) -> Result<Vec<u8>> {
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

        for candidate in std::iter::once(key).chain(previous_keys.iter()) {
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
                let ct_len =
                    u32::from_be_bytes(blob[pos..pos + 4].try_into().unwrap_or([0; 4])) as usize;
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

    fn decrypt_bytes_with_keys(
        key: &[u8; 32],
        previous_keys: &[[u8; 32]],
        path: &str,
        blob: &[u8],
    ) -> Result<Vec<u8>> {
        if blob.len() >= ENC_MAGIC_V2.len() && &blob[..ENC_MAGIC_V2.len()] == ENC_MAGIC_V2 {
            return Self::decrypt_v2_chunks_with_keys(key, previous_keys, path, blob);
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
        for candidate in std::iter::once(key).chain(previous_keys.iter()) {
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
            "Storage decryption/authentication failed (wrong key, wrong path, or tampered data)"
                .into(),
        ))
    }

    fn decrypt_bytes(&self, path: &str, blob: &[u8]) -> Result<Vec<u8>> {
        Self::decrypt_bytes_with_keys(&self.key, &self.previous_keys, path, blob)
    }
}

#[async_trait]
impl<D: Driver> Driver for EncryptedDisk<D> {
    async fn put(&self, path: &str, bytes: &[u8]) -> Result<()> {
        const ASYNC_OFFLOAD_THRESHOLD: usize = 64 * 1024;
        let encrypted = if bytes.len() >= ASYNC_OFFLOAD_THRESHOLD {
            let mut key = self.key;
            let path_owned = path.to_string();
            let plain = bytes.to_vec();
            tokio::task::spawn_blocking(move || {
                use zeroize::Zeroize;

                let res = (|| -> Result<Vec<u8>> {
                    let cipher = Aes256Gcm::new_from_slice(&key)
                        .map_err(|e| SyathirError::Internal(format!("Cipher init failed: {e}")))?;
                    let mut nonce_bytes = [0u8; NONCE_LEN];
                    getrandom::fill(&mut nonce_bytes)
                        .map_err(|e| SyathirError::Internal(format!("CSPRNG failure: {e}")))?;
                    let nonce = Nonce::from(nonce_bytes);
                    let payload = aes_gcm::aead::Payload {
                        msg: &plain,
                        aad: path_owned.as_bytes(),
                    };
                    let ciphertext = cipher.encrypt(&nonce, payload).map_err(|e| {
                        SyathirError::Internal(format!("Storage encryption failed: {e}"))
                    })?;
                    let mut out =
                        Vec::with_capacity(ENC_MAGIC.len() + NONCE_LEN + ciphertext.len());
                    out.extend_from_slice(ENC_MAGIC);
                    out.extend_from_slice(&nonce_bytes);
                    out.extend_from_slice(&ciphertext);
                    Ok(out)
                })();
                key.zeroize();
                res
            })
            .await
            .map_err(|e| SyathirError::Internal(format!("Storage encryption task failed: {e}")))??
        } else {
            self.encrypt_bytes(path, bytes)?
        };
        self.inner.put(path, &encrypted).await
    }

    async fn get(&self, path: &str) -> Result<Vec<u8>> {
        const ASYNC_OFFLOAD_THRESHOLD: usize = 64 * 1024;
        let blob = self.inner.get(path).await?;
        if blob.len() >= ASYNC_OFFLOAD_THRESHOLD {
            let mut key = self.key;
            let mut prev = self.previous_keys.clone();
            let path_owned = path.to_string();
            tokio::task::spawn_blocking(move || {
                use zeroize::Zeroize;

                let res = Self::decrypt_bytes_with_keys(&key, &prev, &path_owned, &blob);
                key.zeroize();
                for k in &mut prev {
                    k.zeroize();
                }
                res
            })
            .await
            .map_err(|e| SyathirError::Internal(format!("Storage decryption task failed: {e}")))?
        } else {
            self.decrypt_bytes(path, &blob)
        }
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
        Self::put_stream(self, path, &mut reader).await?;
        Ok(())
    }

    async fn put_stream_with_limit(
        &self,
        path: &str,
        mut reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
        max_bytes: u64,
    ) -> Result<()> {
        Self::put_stream_with_limit(self, path, &mut reader, max_bytes).await?;
        Ok(())
    }

    async fn get_stream(&self, path: &str) -> Result<Box<dyn tokio::io::AsyncRead + Unpin + Send>> {
        use tokio::io::AsyncReadExt;

        let mut inner = self.inner.get_stream(path).await?;
        let mut hdr = [0u8; V2_HEADER_LEN];
        let hdr_read = read_exact_or_eof(&mut inner, &mut hdr).await.map_err(|e| {
            SyathirError::Internal(format!("Encrypted stream header read error: {e}"))
        })?;

        // Legacy non-SYENC2 payloads (e.g. SYENC1): buffer and decrypt via existing fallback.
        if hdr_read < V2_HEADER_LEN || &hdr[..ENC_MAGIC_V2.len()] != ENC_MAGIC_V2 {
            let max_bytes = crate::storage::max_stream_bytes();
            let mut blob = Vec::with_capacity(hdr_read);
            blob.extend_from_slice(&hdr[..hdr_read]);
            let remaining_limit = max_bytes.saturating_add(1).saturating_sub(hdr_read as u64);
            let mut limited = inner.take(remaining_limit);
            limited
                .read_to_end(&mut blob)
                .await
                .map_err(|e| SyathirError::Internal(format!("Encrypted stream read error: {e}")))?;
            if (blob.len() as u64) > max_bytes {
                return Err(SyathirError::Validation(format!(
                    "Encrypted stream exceeds maximum allowed size ({max_bytes} bytes)"
                )));
            }
            let plain = self.decrypt_bytes(path, &blob)?;
            return Ok(Box::new(std::io::Cursor::new(plain)));
        }

        let mut base_nonce = [0u8; NONCE_LEN];
        base_nonce.copy_from_slice(&hdr[ENC_MAGIC_V2.len()..ENC_MAGIC_V2.len() + NONCE_LEN]);
        let chunk_size_offset = ENC_MAGIC_V2.len() + NONCE_LEN;
        let chunk_size = u32::from_be_bytes(
            hdr[chunk_size_offset..chunk_size_offset + 4]
                .try_into()
                .map_err(|_| SyathirError::Internal("Invalid SYENC2 chunk size header".into()))?,
        ) as usize;
        if chunk_size == 0 || chunk_size > MAX_V2_CHUNK_SIZE {
            return Err(SyathirError::Internal(format!(
                "Invalid SYENC2 chunk size ({chunk_size})"
            )));
        }
        let max_ct_len = chunk_size + 16;

        let plain_len_offset = chunk_size_offset + 4;
        let expected_plain_len = u64::from_be_bytes(
            hdr[plain_len_offset..plain_len_offset + 8]
                .try_into()
                .map_err(|_| SyathirError::Internal("Invalid SYENC2 length header".into()))?,
        );

        let mut len_buf = [0u8; 4];
        let n = read_exact_or_eof(&mut inner, &mut len_buf)
            .await
            .map_err(|e| SyathirError::Internal(format!("SYENC2 chunk header read error: {e}")))?;
        if n != 4 {
            return Err(SyathirError::Internal(
                "Stored SYENC2 object is truncated".into(),
            ));
        }
        let ct_len = u32::from_be_bytes(len_buf) as usize;
        if ct_len < 16 || ct_len > max_ct_len {
            return Err(SyathirError::Internal(
                "Stored SYENC2 chunk has invalid length".into(),
            ));
        }
        let mut ct_buf = vec![0u8; ct_len];
        inner
            .read_exact(&mut ct_buf)
            .await
            .map_err(|_| SyathirError::Internal("Stored SYENC2 object is truncated".into()))?;

        let mut next_len_buf = [0u8; 4];
        let next_n = read_exact_or_eof(&mut inner, &mut next_len_buf)
            .await
            .map_err(|e| SyathirError::Internal(format!("SYENC2 stream peek error: {e}")))?;
        let is_final = match next_n {
            0 => true,
            4 => false,
            _ => {
                return Err(SyathirError::Internal(
                    "Stored SYENC2 object has truncated trailing data".into(),
                ));
            }
        };

        let nonce0 = Nonce::from(derive_chunk_nonce(&base_nonce, 0));
        let aad0 = chunk_aad(path, 0, is_final);
        let mut matched: Option<(Aes256Gcm, Vec<u8>)> = None;
        for candidate in std::iter::once(&self.key).chain(self.previous_keys.iter()) {
            let cipher = Aes256Gcm::new_from_slice(candidate)
                .map_err(|e| SyathirError::Internal(format!("Cipher init failed: {e}")))?;
            if let Ok(pt0) = cipher.decrypt(
                &nonce0,
                aes_gcm::aead::Payload {
                    msg: &ct_buf,
                    aad: &aad0,
                },
            ) {
                matched = Some((cipher, pt0));
                break;
            }
        }
        let Some((cipher, pt0)) = matched else {
            return Err(SyathirError::Internal(
                "Storage SYENC2 decryption/authentication failed (wrong key, wrong path, or tampered data)".into(),
            ));
        };

        if is_final {
            if pt0.len() as u64 != expected_plain_len {
                return Err(SyathirError::Internal(
                    "Storage SYENC2 decrypted length mismatch".into(),
                ));
            }
            return Ok(Box::new(std::io::Cursor::new(pt0)));
        }

        let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<Vec<u8>>>(2);
        let path_owned = path.to_string();
        let mut total_plain = pt0.len() as u64;

        tokio::spawn(async move {
            let mut chunk_idx: u64 = 1;
            let mut cur_len_buf = next_len_buf;
            loop {
                let ct_len = u32::from_be_bytes(cur_len_buf) as usize;
                if ct_len < 16 || ct_len > max_ct_len {
                    let _ = tx
                        .send(Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "Stored SYENC2 chunk has invalid length",
                        )))
                        .await;
                    return;
                }
                let mut ct = vec![0u8; ct_len];
                if let Err(e) = inner.read_exact(&mut ct).await {
                    let _ = tx.send(Err(e)).await;
                    return;
                }

                let mut peek_len_buf = [0u8; 4];
                let peek_n = match read_exact_or_eof(&mut inner, &mut peek_len_buf).await {
                    Ok(n) => n,
                    Err(e) => {
                        let _ = tx.send(Err(e)).await;
                        return;
                    }
                };
                let chunk_is_final = match peek_n {
                    0 => true,
                    4 => false,
                    _ => {
                        let _ = tx
                            .send(Err(std::io::Error::new(
                                std::io::ErrorKind::UnexpectedEof,
                                "Stored SYENC2 object has truncated trailing data",
                            )))
                            .await;
                        return;
                    }
                };

                let nonce = Nonce::from(derive_chunk_nonce(&base_nonce, chunk_idx));
                let aad = chunk_aad(&path_owned, chunk_idx, chunk_is_final);
                let Ok(pt) = cipher.decrypt(
                    &nonce,
                    aes_gcm::aead::Payload {
                        msg: &ct,
                        aad: &aad,
                    },
                ) else {
                    let _ = tx
                        .send(Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "Storage SYENC2 chunk authentication failed",
                        )))
                        .await;
                    return;
                };

                total_plain = total_plain.saturating_add(pt.len() as u64);
                if chunk_is_final && total_plain != expected_plain_len {
                    let _ = tx
                        .send(Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "Storage SYENC2 decrypted length mismatch",
                        )))
                        .await;
                    return;
                }

                if tx.send(Ok(pt)).await.is_err() {
                    return;
                }

                if chunk_is_final {
                    return;
                }
                chunk_idx += 1;
                cur_len_buf = peek_len_buf;
            }
        });

        Ok(Box::new(Syenc2StreamReader {
            rx,
            buf: pt0,
            offset: 0,
            done: false,
        }))
    }

    async fn size(&self, path: &str) -> Result<u64> {
        use tokio::io::AsyncReadExt;
        if let Ok(mut stream) = self.inner.get_stream(path).await {
            let mut hdr = [0u8; V2_HEADER_LEN];
            let mut read = 0usize;
            while read < V2_HEADER_LEN {
                match stream.read(&mut hdr[read..]).await {
                    Ok(n) if n > 0 => read += n,
                    Ok(_) | Err(_) => break,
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
        let disk =
            EncryptedDisk::from_secret(MemoryDisk::default(), "super-secret-app-key-32-bytes-ok")
                .unwrap();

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
        let written = disk
            .put_stream("backups/big.bin", &mut cursor)
            .await
            .unwrap();
        assert_eq!(written, large_plain.len() as u64);
        let decoded = disk.get("backups/big.bin").await.unwrap();
        assert_eq!(decoded, large_plain);
        let raw_stream = disk.inner().get("backups/big.bin").await.unwrap();
        assert_eq!(&raw_stream[..6], ENC_MAGIC_V2);
        // Cross-path ciphertext swap must fail AAD authentication
        disk.inner()
            .put("backups/swapped.bin", &raw_stream)
            .await
            .unwrap();
        assert!(disk.get("backups/swapped.bin").await.is_err());
        assert_ne!(raw1, plaintext);
        assert_ne!(raw1, raw2);
        assert_eq!(&raw1[..6], b"SYENC1");

        assert_eq!(
            disk.size("invoices/inv-01.pdf").await.unwrap(),
            plaintext.len() as u64
        );
        let dec = disk.get("invoices/inv-01.pdf").await.unwrap();
        assert_eq!(dec, plaintext);

        let mut tampered = raw1;
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        disk.inner()
            .put("invoices/inv-01.pdf", &tampered)
            .await
            .unwrap();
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
        old_disk
            .put("docs/secret.txt", b"top-secret")
            .await
            .unwrap();
        let raw_blob = old_disk.inner().get("docs/secret.txt").await.unwrap();

        let mem2 = MemoryDisk::default();
        mem2.put("docs/secret.txt", &raw_blob).await.unwrap();
        let rotated_disk = EncryptedDisk::new(mem2, new_key).with_previous_key(old_key);
        assert_eq!(
            rotated_disk.get("docs/secret.txt").await.unwrap(),
            b"top-secret"
        );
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
            assert_eq!(
                drv.size(&path).await.unwrap(),
                size as u64,
                "size mismatch for {size}"
            );
            let decrypted = drv.get(&path).await.unwrap();
            assert_eq!(decrypted, payload, "roundtrip mismatch for {size}");
        }
    }

    #[tokio::test]
    async fn encrypted_disk_rejects_short_secret_and_enforces_stream_limit() {
        assert!(EncryptedDisk::from_secret(MemoryDisk::default(), "").is_err());
        assert!(EncryptedDisk::from_secret(MemoryDisk::default(), "too-short").is_err());
        assert!(EncryptedDisk::from_secret(MemoryDisk::default(), "16-byte-secret!!").is_err());
        assert!(EncryptedDisk::from_secret(
            MemoryDisk::default(),
            "31-byte-secret-that-is-too-shrt"
        )
        .is_err());
        let disk =
            EncryptedDisk::from_secret(MemoryDisk::default(), "super-secret-app-key-32-bytes-ok")
                .unwrap();

        let oversized = vec![0xABu8; 2048];
        let mut cursor = std::io::Cursor::new(oversized.as_slice());
        let err = disk
            .put_stream_with_limit("too/big.bin", &mut cursor, 1024)
            .await
            .unwrap_err();
        assert!(matches!(err, SyathirError::Validation(_)));
        assert!(!disk.exists("too/big.bin").await.unwrap());
    }

    #[tokio::test]
    async fn large_syenc1_and_syenc2_offload_decrypt_and_key_rotation_roundtrip() {
        let old_key = syathir_core::derive_domain_key(
            "old-large-key-32-bytes-long!!!!!",
            syathir_core::KeyDomain::Storage,
        );
        let new_key = syathir_core::derive_domain_key(
            "new-large-key-32-bytes-long!!!!!",
            syathir_core::KeyDomain::Storage,
        );

        let writer = EncryptedDisk::new(MemoryDisk::default(), old_key);

        // >= 64 KiB triggers spawn_blocking offload for both SYENC1 (put) and SYENC2 (put_stream).
        let payload_v1: Vec<u8> = (0..(96 * 1024)).map(|i| (i % 251) as u8).collect();
        let payload_v2: Vec<u8> = (0..(160 * 1024)).map(|i| ((i * 7) % 251) as u8).collect();

        writer.put("large/v1.bin", &payload_v1).await.unwrap();
        let drv: &dyn Driver = &writer;
        drv.put_stream(
            "large/v2.bin",
            Box::new(std::io::Cursor::new(payload_v2.clone())),
        )
        .await
        .unwrap();

        let raw_v1 = writer.inner().get("large/v1.bin").await.unwrap();
        let raw_v2 = writer.inner().get("large/v2.bin").await.unwrap();
        let mem2 = MemoryDisk::default();
        mem2.put("large/v1.bin", &raw_v1).await.unwrap();
        mem2.put("large/v2.bin", &raw_v2).await.unwrap();

        let reader = EncryptedDisk::new(mem2, new_key).with_previous_key(old_key);
        assert_eq!(reader.get("large/v1.bin").await.unwrap(), payload_v1);
        assert_eq!(reader.get("large/v2.bin").await.unwrap(), payload_v2);
    }
}
