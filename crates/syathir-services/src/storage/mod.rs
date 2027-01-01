#[cfg(feature = "http")]
pub mod multipart;
#[cfg(feature = "http")]
pub use multipart::{MultipartForm, UploadConfig};

use std::path::{Path, PathBuf};
use std::sync::Arc;

pub mod encrypted;
pub mod fake;
pub mod image_ops;
pub mod policy;
pub mod upload;
pub use encrypted::EncryptedDisk;
pub use fake::StorageFake;
pub use image_ops::{ImageEditor, WatermarkPosition};
pub use policy::{detect_magic_kind, DetectedKind, ImageWebpMode, SecureUpload, StoredObject};
pub use upload::{FileStorage, UploadedFile};

use async_trait::async_trait;
use syathir_core::{Result, SyathirError};
use tokio::fs;

pub(crate) fn max_stream_bytes() -> u64 {
    syathir_core::env_parse("STORAGE_MAX_STREAM_BYTES", 100u64 * 1024 * 1024)
        .unwrap_or(100 * 1024 * 1024)
        .max(1024)
}

/// Trait defining `Driver` behavior for storage.
#[async_trait]
pub trait Driver: Send + Sync {
    async fn put(&self, path: &str, bytes: &[u8]) -> Result<()>;
    async fn get(&self, path: &str) -> Result<Vec<u8>>;
    async fn delete(&self, path: &str) -> Result<()>;
    async fn exists(&self, path: &str) -> Result<bool>;

    async fn put_stream(
        &self,
        path: &str,
        reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
    ) -> Result<()> {
        self.put_stream_with_limit(path, reader, max_stream_bytes())
            .await
    }

    async fn put_stream_with_limit(
        &self,
        path: &str,
        reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
        max_bytes: u64,
    ) -> Result<()> {
        let mut buf = Vec::new();
        let mut limited = tokio::io::AsyncReadExt::take(reader, max_bytes.saturating_add(1));
        tokio::io::AsyncReadExt::read_to_end(&mut limited, &mut buf).await?;
        if buf.len() as u64 > max_bytes {
            return Err(SyathirError::Validation(format!(
                "Upload stream exceeds maximum buffered size of {max_bytes} bytes"
            )));
        }
        self.put(path, &buf).await
    }

    async fn get_stream(&self, path: &str) -> Result<Box<dyn tokio::io::AsyncRead + Unpin + Send>> {
        let bytes = self.get(path).await?;
        Ok(Box::new(std::io::Cursor::new(bytes)))
    }

    async fn size(&self, path: &str) -> Result<u64> {
        let bytes = self.get(path).await?;
        Ok(bytes.len() as u64)
    }

    fn url(&self, path: &str) -> Result<String> {
        let clean = validate_relative_path(path)?;
        Ok(format!("/storage/{clean}"))
    }

    async fn temporary_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        let clean = validate_relative_path(path)?;
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs().saturating_add(expires_in.as_secs()));
        let secret = resolve_storage_secret()?;
        if secret.len() < MIN_SIGNED_URL_SECRET_LEN {
            return Err(SyathirError::Config(
                "Storage signing secret must be at least 32 bytes".into(),
            ));
        }
        let signature = compute_hmac_signature(clean, expires, &secret);
        Ok(format!(
            "/storage/{clean}?expires={expires}&signature={signature}"
        ))
    }

    async fn temporary_upload_url(
        &self,
        path: &str,
        expires_in: std::time::Duration,
    ) -> Result<String> {
        let clean = validate_relative_path(path)?;
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs().saturating_add(expires_in.as_secs()));
        let secret = resolve_storage_secret()?;
        if secret.len() < MIN_SIGNED_URL_SECRET_LEN {
            return Err(SyathirError::Config(
                "Storage signing secret must be at least 32 bytes".into(),
            ));
        }
        let signature = compute_hmac_upload_signature(clean, expires, &secret);
        Ok(format!(
            "/storage/upload/{clean}?expires={expires}&signature={signature}"
        ))
    }

    /// Copies an object from `from` to `to`.
    async fn copy(&self, from: &str, to: &str) -> Result<()> {
        let bytes = self.get(from).await?;
        self.put(to, &bytes).await
    }

    /// Moves/renames an object from `from` to `to`.
    async fn move_file(&self, from: &str, to: &str) -> Result<()> {
        let clean_from = validate_relative_path(from)?;
        let clean_to = validate_relative_path(to)?;
        if clean_from == clean_to {
            return Ok(());
        }
        self.copy(clean_from, clean_to).await?;
        self.delete(clean_from).await
    }

    /// Lists stored object paths under `prefix` (empty string lists all).
    async fn list(&self, _prefix: &str) -> Result<Vec<String>> {
        Err(SyathirError::Internal(
            "list() is not supported by this storage driver".into(),
        ))
    }
}

const MIN_SIGNED_URL_SECRET_LEN: usize = 32;

fn dev_storage_fallback_secret() -> String {
    static DEV_STORAGE_KEY: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    let bytes = DEV_STORAGE_KEY.get_or_init(|| {
        let mut buf = [0u8; 32];
        if let Err(e) = getrandom::fill(&mut buf) {
            tracing::error!(error = %e, "OS CSPRNG unavailable for ephemeral dev storage key");
            let u1 = uuid::Uuid::new_v4();
            let u2 = uuid::Uuid::new_v4();
            buf[..16].copy_from_slice(u1.as_bytes());
            buf[16..].copy_from_slice(u2.as_bytes());
        }
        buf
    });
    hex::encode(bytes)
}

pub fn resolve_storage_ring() -> Result<syathir_core::DomainKeyRing> {
    syathir_core::DomainKeyRing::resolve_with(
        syathir_core::KeyDomain::Storage,
        dev_storage_fallback_secret,
    )
}

pub fn resolve_storage_secret() -> Result<String> {
    Ok(resolve_storage_ring()?.primary_hex())
}

fn compute_hmac_url_sig(purpose: &str, path: &str, expires: u64, secret: &str) -> String {
    if secret.len() < MIN_SIGNED_URL_SECRET_LEN {
        return String::new();
    }
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;
    type HmacSha256 = Hmac<Sha256>;

    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return String::new();
    };
    mac.update(format!("{purpose}:{path}:{expires}").as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

fn verify_hmac_url_sig(
    purpose: &str,
    path: &str,
    expires: u64,
    signature: &str,
    secret: &str,
) -> bool {
    if secret.len() < MIN_SIGNED_URL_SECRET_LEN || signature.is_empty() {
        return false;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if now > expires {
        return false;
    }
    use hmac::{Hmac, KeyInit, Mac};
    let Ok(sig_bytes) = hex::decode(signature) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(format!("{purpose}:{path}:{expires}").as_bytes());

    mac.verify_slice(&sig_bytes).is_ok()
}

fn verify_hmac_url_sig_with_ring(
    purpose: &str,
    path: &str,
    expires: u64,
    signature: &str,
    ring: &syathir_core::DomainKeyRing,
) -> bool {
    for key_hex in ring.all_hex_keys() {
        if verify_hmac_url_sig(purpose, path, expires, signature, &key_hex) {
            return true;
        }
    }
    for raw in ring.legacy_raw_secrets() {
        if verify_hmac_url_sig(purpose, path, expires, signature, raw) {
            return true;
        }
    }
    false
}

pub fn compute_hmac_signature(path: &str, expires: u64, secret: &str) -> String {
    compute_hmac_url_sig("download", path, expires, secret)
}

pub fn compute_hmac_upload_signature(path: &str, expires: u64, secret: &str) -> String {
    compute_hmac_url_sig("upload", path, expires, secret)
}

pub fn verify_temporary_url(path: &str, expires: u64, signature: &str, secret: &str) -> bool {
    verify_hmac_url_sig("download", path, expires, signature, secret)
}

pub fn verify_temporary_upload_url(
    path: &str,
    expires: u64,
    signature: &str,
    secret: &str,
) -> bool {
    verify_hmac_url_sig("upload", path, expires, signature, secret)
}

pub fn verify_temporary_url_with_ring(
    path: &str,
    expires: u64,
    signature: &str,
    ring: &syathir_core::DomainKeyRing,
) -> bool {
    verify_hmac_url_sig_with_ring("download", path, expires, signature, ring)
}

pub fn verify_temporary_upload_url_with_ring(
    path: &str,
    expires: u64,
    signature: &str,
    ring: &syathir_core::DomainKeyRing,
) -> bool {
    verify_hmac_url_sig_with_ring("upload", path, expires, signature, ring)
}

fn validate_relative_path(path: &str) -> Result<&str> {
    if path.is_empty() {
        return Err(SyathirError::Validation(
            "Storage path cannot be empty".to_string(),
        ));
    }
    if path.chars().any(char::is_control) {
        return Err(SyathirError::Validation(format!(
            "Control character detected in storage path '{path}'"
        )));
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err(SyathirError::Validation(format!(
            "Absolute path is forbidden in storage path '{path}'"
        )));
    }

    if path.contains('~') {
        return Err(SyathirError::Validation(format!(
            "Windows 8.3 short-name alias pattern '~' is forbidden in storage path '{path}'"
        )));
    }
    if path.contains('?') || path.contains('#') {
        return Err(SyathirError::Validation(format!(
            "URL query or fragment character is forbidden in storage path '{path}'"
        )));
    }
    if path.contains("..") {
        return Err(SyathirError::Validation(format!(
            "Path traversal attempt detected in storage path '{path}'"
        )));
    }
    let rel = Path::new(path);
    for c in rel.components() {
        match c {
            std::path::Component::ParentDir | std::path::Component::CurDir => {
                return Err(SyathirError::Validation(format!(
                    "Path traversal or relative segment detected in storage path '{path}'"
                )));
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                return Err(SyathirError::Validation(format!(
                    "Absolute path is forbidden in storage path '{path}'"
                )));
            }
            _ => {}
        }
    }
    Ok(path)
}

#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
pub(crate) use syathir_core::O_NOFOLLOW;

fn map_open_error(e: std::io::Error, path: &str) -> SyathirError {
    if e.kind() == std::io::ErrorKind::NotFound {
        return SyathirError::NotFound(format!("File not found: '{path}'"));
    }
    #[cfg(target_os = "linux")]
    if e.raw_os_error() == Some(40) {
        return SyathirError::Validation("Symlink escape detected in storage path".into());
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    if e.raw_os_error() == Some(62) {
        return SyathirError::Validation("Symlink escape detected in storage path".into());
    }
    SyathirError::Io(e)
}

/// `LocalDisk` type for storage.
pub struct LocalDisk {
    root: PathBuf,
    base_url: String,
    secret_key: Option<String>,
}

impl LocalDisk {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let base_url = syathir_core::env_or("STORAGE_BASE_URL", "/storage")
            .trim_end_matches('/')
            .to_string();
        Self {
            root: root.into(),
            base_url: if base_url.is_empty() {
                "/storage".to_string()
            } else {
                base_url
            },
            secret_key: None,
        }
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into().trim_end_matches('/').to_string();
        self
    }

    pub fn with_secret(mut self, secret: impl Into<String>) -> Self {
        self.secret_key = Some(secret.into());
        self
    }

    pub fn validate_relative_path(path: &str) -> Result<&str> {
        validate_relative_path(path)
    }

    fn resolve(&self, path: &str) -> Result<PathBuf> {
        let clean = Self::validate_relative_path(path)?;
        Ok(self.root.join(clean))
    }

    async fn ensure_within_root(&self, full: &Path) -> Result<()> {
        let canon_root = fs::canonicalize(&self.root).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                SyathirError::NotFound("Storage root does not exist".into())
            } else {
                SyathirError::Io(e)
            }
        })?;

        if let Ok(rel) = full.strip_prefix(&self.root) {
            let mut cur = self.root.clone();
            for comp in rel.components() {
                cur.push(comp);
                if let Ok(meta) = fs::symlink_metadata(&cur).await {
                    if meta.file_type().is_symlink() {
                        let target = fs::canonicalize(&cur).await.map_err(|_| {
                            SyathirError::Validation(
                                "Symlink escape detected in storage path".into(),
                            )
                        })?;
                        if !target.starts_with(&canon_root) {
                            return Err(SyathirError::Validation(
                                "Symlink escape detected in storage path".into(),
                            ));
                        }
                    }
                }
            }
        }

        if let Ok(canon_full) = fs::canonicalize(full).await {
            if !canon_full.starts_with(&canon_root) {
                return Err(SyathirError::Validation(
                    "Symlink escape detected in storage path".into(),
                ));
            }
        }
        Ok(())
    }

    async fn resolve_secret(&self) -> Result<String> {
        if let Some(ref s) = self.secret_key {
            return Ok(s.clone());
        }
        resolve_storage_secret()
    }

    async fn open_for_read(&self, full: &Path, path: &str) -> Result<fs::File> {
        let mut std_opts = std::fs::OpenOptions::new();
        std_opts.read(true);
        #[cfg(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        ))]
        {
            use std::os::unix::fs::OpenOptionsExt;
            std_opts.custom_flags(O_NOFOLLOW);
        }
        fs::OpenOptions::from(std_opts)
            .open(full)
            .await
            .map_err(|e| map_open_error(e, path))
    }

    async fn open_for_write(&self, full: &Path) -> Result<fs::File> {
        let mut std_opts = std::fs::OpenOptions::new();
        std_opts.write(true).create(true).truncate(true);
        #[cfg(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        ))]
        {
            use std::os::unix::fs::OpenOptionsExt;
            std_opts.custom_flags(O_NOFOLLOW);
        }
        fs::OpenOptions::from(std_opts)
            .open(full)
            .await
            .map_err(|e| map_open_error(e, ""))
    }
    pub(crate) async fn put_stream_with_limit(
        &self,
        path: &str,
        reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
        max_bytes: u64,
    ) -> Result<()> {
        let full = self.resolve(path)?;
        fs::create_dir_all(&self.root).await?;
        self.ensure_within_root(&full).await?;
        let parent = full
            .parent()
            .ok_or_else(|| SyathirError::Validation("Invalid storage target path".into()))?;
        fs::create_dir_all(parent).await?;
        self.ensure_within_root(&full).await?;

        let mut rand_id = [0u8; 16];
        getrandom::fill(&mut rand_id)
            .map_err(|e| SyathirError::Internal(format!("CSPRNG failure: {e}")))?;
        let hex_id: String = rand_id.iter().map(|b| format!("{b:02x}")).collect();
        let tmp_path = parent.join(format!(".syathir_stream_{hex_id}.tmp"));
        struct RemoveOnDrop(Option<PathBuf>);
        impl Drop for RemoveOnDrop {
            fn drop(&mut self) {
                if let Some(p) = self.0.take() {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        let mut tmp_guard = RemoveOnDrop(Some(tmp_path.clone()));

        let mut file = self.open_for_write(&tmp_path).await?;
        let mut limited = tokio::io::AsyncReadExt::take(reader, max_bytes.saturating_add(1));
        let copied = tokio::io::copy(&mut limited, &mut file).await?;
        if copied > max_bytes {
            return Err(SyathirError::Validation(format!(
                "Upload stream exceeds maximum allowed size ({max_bytes} bytes)"
            )));
        }
        tokio::io::AsyncWriteExt::flush(&mut file).await?;
        drop(file);
        fs::rename(&tmp_path, &full).await?;
        tmp_guard.0 = None;
        Ok(())
    }
}

#[async_trait]
impl Driver for LocalDisk {
    async fn put(&self, path: &str, bytes: &[u8]) -> Result<()> {
        let full = self.resolve(path)?;

        fs::create_dir_all(&self.root).await?;
        self.ensure_within_root(&full).await?;
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).await?;
        }
        self.ensure_within_root(&full).await?;
        let parent = full
            .parent()
            .ok_or_else(|| SyathirError::Validation("Invalid storage file path".into()))?;
        let mut rand_id = [0u8; 8];
        getrandom::fill(&mut rand_id)
            .map_err(|e| SyathirError::Internal(format!("CSPRNG failure: {e}")))?;
        let hex_id: String = rand_id.iter().map(|b| format!("{b:02x}")).collect();
        let tmp_path = parent.join(format!(".syathir_put_{hex_id}.tmp"));
        struct RemovePutTmp(Option<PathBuf>);
        impl Drop for RemovePutTmp {
            fn drop(&mut self) {
                if let Some(p) = self.0.take() {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        let mut tmp_guard = RemovePutTmp(Some(tmp_path.clone()));
        let mut file = self.open_for_write(&tmp_path).await?;
        tokio::io::AsyncWriteExt::write_all(&mut file, bytes).await?;
        tokio::io::AsyncWriteExt::flush(&mut file).await?;
        drop(file);
        fs::rename(&tmp_path, &full).await?;
        tmp_guard.0 = None;
        Ok(())
    }

    async fn get(&self, path: &str) -> Result<Vec<u8>> {
        let full = self.resolve(path)?;
        self.ensure_within_root(&full).await?;
        let file = self.open_for_read(&full, path).await?;
        let max_bytes = max_stream_bytes();
        let mut bytes = Vec::new();
        let mut limited = tokio::io::AsyncReadExt::take(file, max_bytes.saturating_add(1));
        tokio::io::AsyncReadExt::read_to_end(&mut limited, &mut bytes).await?;
        if bytes.len() as u64 > max_bytes {
            return Err(SyathirError::Validation(format!(
                "Stored object '{path}' exceeds maximum buffered size ({max_bytes} bytes); use get_stream() instead"
            )));
        }
        Ok(bytes)
    }

    async fn delete(&self, path: &str) -> Result<()> {
        let full = self.resolve(path)?;
        self.ensure_within_root(&full).await?;
        match fs::remove_file(full).await {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    async fn exists(&self, path: &str) -> Result<bool> {
        let full = self.resolve(path)?;
        match self.ensure_within_root(&full).await {
            Ok(()) => {}
            Err(SyathirError::NotFound(_)) => return Ok(false),
            Err(e) => return Err(e),
        }
        match fs::try_exists(full).await {
            Ok(exists) => Ok(exists),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    async fn put_stream(
        &self,
        path: &str,
        reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
    ) -> Result<()> {
        Self::put_stream_with_limit(self, path, reader, max_stream_bytes()).await
    }

    async fn put_stream_with_limit(
        &self,
        path: &str,
        reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
        max_bytes: u64,
    ) -> Result<()> {
        Self::put_stream_with_limit(self, path, reader, max_bytes).await
    }

    async fn get_stream(&self, path: &str) -> Result<Box<dyn tokio::io::AsyncRead + Unpin + Send>> {
        let full = self.resolve(path)?;
        self.ensure_within_root(&full).await?;
        let file = self.open_for_read(&full, path).await?;
        Ok(Box::new(file))
    }

    async fn size(&self, path: &str) -> Result<u64> {
        let full = self.resolve(path)?;
        self.ensure_within_root(&full).await?;
        let file = self.open_for_read(&full, path).await?;
        let meta = file.metadata().await?;
        Ok(meta.len())
    }

    fn url(&self, path: &str) -> Result<String> {
        let clean = Self::validate_relative_path(path)?;
        Ok(format!("{}/{}", self.base_url, clean))
    }

    async fn temporary_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        let clean = Self::validate_relative_path(path)?;
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs().saturating_add(expires_in.as_secs()));
        let secret = self.resolve_secret().await?;
        if secret.len() < MIN_SIGNED_URL_SECRET_LEN {
            return Err(SyathirError::Config(
                "Storage signing secret must be at least 32 bytes".into(),
            ));
        }
        let signature = compute_hmac_signature(clean, expires, &secret);
        Ok(format!(
            "{}/{}?expires={expires}&signature={signature}",
            self.base_url, clean
        ))
    }

    async fn temporary_upload_url(
        &self,
        path: &str,
        expires_in: std::time::Duration,
    ) -> Result<String> {
        let clean = Self::validate_relative_path(path)?;
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs().saturating_add(expires_in.as_secs()));
        let secret = self.resolve_secret().await?;
        if secret.len() < MIN_SIGNED_URL_SECRET_LEN {
            return Err(SyathirError::Config(
                "Storage signing secret must be at least 32 bytes".into(),
            ));
        }
        let signature = compute_hmac_upload_signature(clean, expires, &secret);
        Ok(format!(
            "{}/upload/{}?expires={expires}&signature={signature}",
            self.base_url, clean
        ))
    }

    async fn list(&self, prefix: &str) -> Result<Vec<String>> {
        let trimmed = prefix.trim_matches('/');
        let start_dir = if trimmed.is_empty() {
            self.root.clone()
        } else {
            let full = self.resolve(trimmed)?;
            if !fs::try_exists(&full).await.unwrap_or(false) {
                return Ok(Vec::new());
            }
            self.ensure_within_root(&full).await?;
            full
        };
        if !fs::try_exists(&start_dir).await.unwrap_or(false) {
            return Ok(Vec::new());
        }
        const MAX_LIST_ENTRIES: usize = 50_000;
        let canon_root = fs::canonicalize(&self.root).await?;
        let mut results = Vec::new();
        let mut stack = vec![start_dir];
        while let Some(dir) = stack.pop() {
            if results.len() >= MAX_LIST_ENTRIES {
                break;
            }
            let Ok(mut entries) = fs::read_dir(&dir).await else {
                continue;
            };
            while let Ok(Some(entry)) = entries.next_entry().await {
                if results.len() >= MAX_LIST_ENTRIES {
                    break;
                }
                let path = entry.path();
                if let Some(fname) = path.file_name().and_then(|n| n.to_str()) {
                    if (fname.starts_with(".syathir_put_") || fname.starts_with(".syathir_stream_"))
                        && fname.ends_with(".tmp")
                    {
                        continue;
                    }
                }
                let Ok(meta) = fs::symlink_metadata(&path).await else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.is_dir() {
                    stack.push(path);
                } else if meta.is_file() {
                    if let Ok(canon) = fs::canonicalize(&path).await {
                        if let Ok(rel) = canon.strip_prefix(&canon_root) {
                            results.push(rel.to_string_lossy().replace('\\', "/"));
                        }
                    }
                }
            }
        }
        results.sort();
        Ok(results)
    }
}

/// `MemoryDisk` type for storage.
#[derive(Default)]
pub struct MemoryDisk {
    files: tokio::sync::RwLock<std::collections::HashMap<String, Vec<u8>>>,
}

#[async_trait]
impl Driver for MemoryDisk {
    async fn put(&self, path: &str, bytes: &[u8]) -> Result<()> {
        let clean = validate_relative_path(path)?;
        self.files
            .write()
            .await
            .insert(clean.to_string(), bytes.to_vec());
        Ok(())
    }

    async fn get(&self, path: &str) -> Result<Vec<u8>> {
        let clean = validate_relative_path(path)?;
        self.files
            .read()
            .await
            .get(clean)
            .cloned()
            .ok_or_else(|| SyathirError::NotFound(clean.into()))
    }

    async fn delete(&self, path: &str) -> Result<()> {
        let clean = validate_relative_path(path)?;
        self.files.write().await.remove(clean);
        Ok(())
    }

    async fn exists(&self, path: &str) -> Result<bool> {
        let clean = validate_relative_path(path)?;
        Ok(self.files.read().await.contains_key(clean))
    }

    async fn size(&self, path: &str) -> Result<u64> {
        let clean = validate_relative_path(path)?;
        let files = self.files.read().await;
        match files.get(clean) {
            Some(data) => Ok(data.len() as u64),
            None => Err(SyathirError::NotFound(format!("File not found: '{path}'"))),
        }
    }

    async fn list(&self, prefix: &str) -> Result<Vec<String>> {
        let trimmed = prefix.trim_matches('/');
        if !trimmed.is_empty() {
            validate_relative_path(trimmed)?;
        }
        let files = self.files.read().await;
        let mut matched: Vec<String> = files
            .keys()
            .filter(|k| {
                trimmed.is_empty() || *k == trimmed || k.starts_with(&format!("{trimmed}/"))
            })
            .cloned()
            .collect();
        matched.sort();
        Ok(matched)
    }
}

impl MemoryDisk {
    pub async fn len(&self) -> usize {
        self.files.read().await.len()
    }

    pub async fn is_empty(&self) -> bool {
        self.files.read().await.is_empty()
    }

    pub async fn files(&self) -> Vec<String> {
        self.files.read().await.keys().cloned().collect()
    }
}

/// `Disk` type for storage.
#[derive(Clone)]
pub struct Disk {
    driver: Arc<dyn Driver>,
    base_url: Option<String>,
}

impl Disk {
    pub fn new(driver: Arc<dyn Driver>) -> Self {
        Self {
            driver,
            base_url: None,
        }
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = Some(base_url.into());
        self
    }

    pub fn url(&self, path: &str) -> Result<String> {
        let clean = validate_relative_path(path)?;
        // Always delegate to driver first so security-restricted drivers (e.g. EncryptedDisk) cannot be bypassed.
        let driver_url = self.driver.url(clean)?;
        if let Some(ref base) = self.base_url {
            let trimmed = base.trim_end_matches('/');
            Ok(format!("{trimmed}/{clean}"))
        } else {
            Ok(driver_url)
        }
    }

    pub fn mime_type(&self, path: &str) -> &'static str {
        Self::detect_mime_type(path)
    }

    pub fn detect_mime_type(path: &str) -> &'static str {
        let ext = std::path::Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        match ext.as_str() {
            "html" | "htm" => "text/html",
            "css" => "text/css",
            "js" | "mjs" => "application/javascript",
            "json" => "application/json",
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "svg" => "image/svg+xml",
            "webp" => "image/webp",
            "pdf" => "application/pdf",
            "zip" => "application/zip",
            "txt" => "text/plain",
            "csv" => "text/csv",
            "xml" => "application/xml",
            "mp4" => "video/mp4",
            "mp3" => "audio/mpeg",
            "wasm" => "application/wasm",
            _ => "application/octet-stream",
        }
    }

    pub async fn put(&self, path: &str, bytes: impl AsRef<[u8]>) -> Result<()> {
        self.driver.put(path, bytes.as_ref()).await
    }

    pub async fn get(&self, path: &str) -> Result<Vec<u8>> {
        self.driver.get(path).await
    }

    pub async fn size(&self, path: &str) -> Result<u64> {
        self.driver.size(path).await
    }

    pub async fn get_stream(
        &self,
        path: &str,
    ) -> Result<Box<dyn tokio::io::AsyncRead + Unpin + Send>> {
        self.driver.get_stream(path).await
    }

    pub async fn delete(&self, path: &str) -> Result<()> {
        self.driver.delete(path).await
    }

    pub async fn exists(&self, path: &str) -> Result<bool> {
        self.driver.exists(path).await
    }

    pub async fn temporary_url(
        &self,
        path: &str,
        expires_in: std::time::Duration,
    ) -> Result<String> {
        self.driver.temporary_url(path, expires_in).await
    }

    pub async fn temporary_upload_url(
        &self,
        path: &str,
        expires_in: std::time::Duration,
    ) -> Result<String> {
        self.driver.temporary_upload_url(path, expires_in).await
    }

    pub async fn put_stream(
        &self,
        path: &str,
        reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
    ) -> Result<()> {
        self.driver.put_stream(path, reader).await
    }

    pub async fn copy(&self, from: &str, to: &str) -> Result<()> {
        self.driver.copy(from, to).await
    }

    pub async fn move_file(&self, from: &str, to: &str) -> Result<()> {
        self.driver.move_file(from, to).await
    }

    pub async fn list(&self, prefix: &str) -> Result<Vec<String>> {
        self.driver.list(prefix).await
    }
}

pub const DEFAULT_STORAGE_DISK: &str = syathir_core::config::DEFAULT_STORAGE_DISK;

/// `Storage` type for storage.
#[derive(Clone, Default)]
pub struct Storage {
    default: String,
    disks: std::collections::HashMap<String, Disk>,
}

impl Storage {
    pub fn new() -> Self {
        Self {
            default: syathir_core::env_or("STORAGE_DISK", DEFAULT_STORAGE_DISK),
            disks: Default::default(),
        }
    }

    pub fn with_local(root: impl AsRef<Path>) -> Self {
        let mut s = Self::new();
        s.register(
            DEFAULT_STORAGE_DISK,
            Disk::new(Arc::new(LocalDisk::new(root.as_ref()))),
        );
        s
    }

    pub fn fake() -> (Self, StorageFake) {
        let fake = StorageFake::new();
        let mut s = Self::new();
        s.register(DEFAULT_STORAGE_DISK, fake.disk());
        (s, fake)
    }

    pub fn register(&mut self, name: impl Into<String>, disk: Disk) -> &mut Self {
        self.disks.insert(name.into(), disk);
        self
    }

    pub fn set_default(&mut self, name: impl Into<String>) -> &mut Self {
        self.default = name.into();
        self
    }

    pub fn disk(&self, name: &str) -> Result<&Disk> {
        self.disks
            .get(name)
            .ok_or_else(|| SyathirError::Config(format!("unknown storage disk: {name}")))
    }

    pub fn default_disk(&self) -> Result<&Disk> {
        self.disk(&self.default)
    }

    pub async fn put(&self, path: &str, bytes: impl AsRef<[u8]>) -> Result<()> {
        self.default_disk()?.put(path, bytes).await
    }

    pub async fn put_stream(
        &self,
        path: &str,
        reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
    ) -> Result<()> {
        self.default_disk()?.put_stream(path, reader).await
    }

    pub async fn get(&self, path: &str) -> Result<Vec<u8>> {
        self.default_disk()?.get(path).await
    }

    pub async fn size(&self, path: &str) -> Result<u64> {
        self.default_disk()?.size(path).await
    }

    pub async fn get_stream(
        &self,
        path: &str,
    ) -> Result<Box<dyn tokio::io::AsyncRead + Unpin + Send>> {
        self.default_disk()?.get_stream(path).await
    }

    pub async fn delete(&self, path: &str) -> Result<()> {
        self.default_disk()?.delete(path).await
    }

    pub async fn exists(&self, path: &str) -> Result<bool> {
        self.default_disk()?.exists(path).await
    }

    pub fn url(&self, path: &str) -> Result<String> {
        self.default_disk()?.url(path)
    }

    pub async fn temporary_url(
        &self,
        path: &str,
        expires_in: std::time::Duration,
    ) -> Result<String> {
        self.default_disk()?.temporary_url(path, expires_in).await
    }

    pub async fn temporary_upload_url(
        &self,
        path: &str,
        expires_in: std::time::Duration,
    ) -> Result<String> {
        self.default_disk()?
            .temporary_upload_url(path, expires_in)
            .await
    }

    pub async fn copy(&self, from: &str, to: &str) -> Result<()> {
        self.default_disk()?.copy(from, to).await
    }

    pub async fn move_file(&self, from: &str, to: &str) -> Result<()> {
        self.default_disk()?.move_file(from, to).await
    }

    pub async fn list(&self, prefix: &str) -> Result<Vec<String>> {
        self.default_disk()?.list(prefix).await
    }

    pub fn mime_type(&self, path: &str) -> &'static str {
        Disk::detect_mime_type(path)
    }

    #[cfg(feature = "s3")]
    pub fn register_s3(&mut self, name: impl Into<String>, config: S3Config) -> Result<&mut Self> {
        let driver = S3Driver::new(config)?;
        self.register(name, Disk::new(Arc::new(driver)));
        Ok(self)
    }
}

mod s3;
pub use s3::S3Config;
#[cfg(feature = "s3")]
pub use s3::S3Driver;

#[cfg(feature = "http")]
impl<S: Send + Sync> axum::extract::FromRequestParts<S> for Storage {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts.extensions.get::<Self>().cloned().ok_or((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "Storage extension missing — call app.with_storage(storage)",
        ))
    }
}

#[cfg(test)]
mod tests;
