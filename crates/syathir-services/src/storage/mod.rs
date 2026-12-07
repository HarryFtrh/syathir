//! Storage disks — `Storage::disk("local").put(...)`.
//!
//! Drivers exist as scattered crates; Syathir wires a stable kit API.

#[cfg(feature = "http")]
pub mod multipart;
#[cfg(feature = "http")]
pub use multipart::{MultipartForm, UploadConfig};


use std::path::{Path, PathBuf};
use std::sync::Arc;

pub mod encrypted;
pub mod fake;
pub mod policy;
pub mod upload;
pub use encrypted::EncryptedDisk;
pub use fake::StorageFake;
pub use policy::{detect_magic_kind, DetectedKind, ImageWebpMode, SecureUpload, StoredObject};
pub use upload::{FileStorage, UploadedFile};

use async_trait::async_trait;
use syathir_core::{Result, SyathirError};
use tokio::fs;

#[async_trait]
pub trait Driver: Send + Sync {
    async fn put(&self, path: &str, bytes: &[u8]) -> Result<()>;
    async fn get(&self, path: &str) -> Result<Vec<u8>>;
    async fn delete(&self, path: &str) -> Result<()>;
    async fn exists(&self, path: &str) -> Result<bool>;

    /// Stream an `AsyncRead` source into destination storage.
    ///
    /// NOTE: The default trait implementation buffers into a `Vec<u8>` in memory before calling
    /// [`put`]. Storage drivers like [`LocalDisk`] and [`S3Driver`] override this method to provide
    /// unbuffered chunked streaming.
    async fn put_stream(
        &self,
        path: &str,
        mut reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
    ) -> Result<()> {
        let mut buf = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut reader, &mut buf).await?;
        self.put(path, &buf).await
    }

    /// Stream an `AsyncRead` source from storage.
    ///
    /// NOTE: The default trait implementation loads the entire file into a `Cursor<Vec<u8>>` via
    /// [`get`]. Storage drivers like [`LocalDisk`] and [`S3Driver`] override this method to provide
    /// chunked streaming without loading whole files into memory.
    async fn get_stream(
        &self,
        path: &str,
    ) -> Result<Box<dyn tokio::io::AsyncRead + Unpin + Send>> {
        let bytes = self.get(path).await?;
        Ok(Box::new(std::io::Cursor::new(bytes)))
    }

    /// Return the file size in bytes, or NotFound if the file does not exist.
    async fn size(&self, path: &str) -> Result<u64> {
        let bytes = self.get(path).await?;
        Ok(bytes.len() as u64)
    }

    /// Return public URL for file path.
    fn url(&self, path: &str) -> Result<String> {
        let clean = validate_relative_path(path)?;
        Ok(format!("/storage/{clean}"))
    }

    /// Generate a cryptographically signed temporary URL valid for `expires_in`.
    async fn temporary_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        let clean = validate_relative_path(path)?;
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() + expires_in.as_secs())
            .unwrap_or(0);
        let secret = resolve_storage_secret()?;
        let signature = compute_hmac_signature(clean, expires, &secret);
        Ok(format!("/storage/{clean}?expires={expires}&signature={signature}"))
    }

    /// Generate a cryptographically signed temporary upload URL for direct client PUT/upload valid for `expires_in`.
    async fn temporary_upload_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        let clean = validate_relative_path(path)?;
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() + expires_in.as_secs())
            .unwrap_or(0);
        let secret = resolve_storage_secret()?;
        let signature = compute_hmac_upload_signature(clean, expires, &secret);
        Ok(format!("/storage/upload/{clean}?expires={expires}&signature={signature}"))
    }
}

/// Resolve `APP_KEY` for storage URL signing & encryption.
/// Fail-closed in production: returns `Err(SyathirError::Config)` if `APP_KEY` is unset or empty.
pub fn resolve_storage_secret() -> Result<String> {
    if let Ok(key) = std::env::var("APP_KEY") {
        let trimmed = key.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    if syathir_core::is_production() {
        return Err(SyathirError::Config(
            "APP_KEY must be set in production for signed storage URLs and EncryptedDisk".into(),
        ));
    }
    Ok("syathir-dev-storage-secret".to_string())
}

/// Compute HMAC-SHA256 signature for signed storage URLs.
pub fn compute_hmac_signature(path: &str, expires: u64, secret: &str) -> String {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    type HmacSha256 = Hmac<Sha256>;

    let mut mac = match HmacSha256::new_from_slice(secret.as_bytes()) {
        Ok(m) => m,
        Err(_) => return String::new(),
    };
    mac.update(format!("download:{path}:{expires}").as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Compute HMAC-SHA256 signature for signed storage upload URLs.
pub fn compute_hmac_upload_signature(path: &str, expires: u64, secret: &str) -> String {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    type HmacSha256 = Hmac<Sha256>;

    let mut mac = match HmacSha256::new_from_slice(secret.as_bytes()) {
        Ok(m) => m,
        Err(_) => return String::new(),
    };
    mac.update(format!("upload:{path}:{expires}").as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Verify temporary signed storage URL validity and expiration.
pub fn verify_temporary_url(path: &str, expires: u64, signature: &str, secret: &str) -> bool {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if now > expires {
        return false;
    }
    use hmac::{Hmac, Mac};
    let Ok(sig_bytes) = hex::decode(signature) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(format!("download:{path}:{expires}").as_bytes());
    // Constant-time comparison to prevent timing attacks.
    mac.verify_slice(&sig_bytes).is_ok()
}

/// Verify temporary signed storage upload URL validity and expiration.
pub fn verify_temporary_upload_url(path: &str, expires: u64, signature: &str, secret: &str) -> bool {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if now > expires {
        return false;
    }
    use hmac::{Hmac, Mac};
    let Ok(sig_bytes) = hex::decode(signature) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(format!("upload:{path}:{expires}").as_bytes());
    // Constant-time comparison to prevent timing attacks.
    mac.verify_slice(&sig_bytes).is_ok()
}

fn validate_relative_path(path: &str) -> Result<&str> {
    if path.is_empty() {
        return Err(SyathirError::Validation(
            "Storage path cannot be empty".to_string(),
        ));
    }
    if path.chars().any(|c| c.is_control()) {
        return Err(SyathirError::Validation(format!(
            "Control character detected in storage path '{path}'"
        )));
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err(SyathirError::Validation(format!(
            "Absolute path is forbidden in storage path '{path}'"
        )));
    }
    // Reject Windows 8.3 short-name aliases (e.g. env~1, git~1) to prevent disclosure of protected files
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

pub struct LocalDisk {
    root: PathBuf,
    base_url: String,
    secret_key: Option<String>,
}

impl LocalDisk {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            base_url: "/storage".to_string(),
            secret_key: None,
        }
    }

    /// Set custom public URL prefix (default: `"/storage"`).
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into().trim_end_matches('/').to_string();
        self
    }

    /// Set explicit HMAC secret key for signed temporary URLs.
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

    /// Ensure target path and every existing ancestor component stays strictly inside `self.root`.
    /// Must be called BEFORE `create_dir_all` so symlinks in parent directories cannot be traversed.
    async fn ensure_within_root(&self, full: &Path) -> Result<()> {
        let canon_root = fs::canonicalize(&self.root).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                SyathirError::NotFound("Storage root does not exist".into())
            } else {
                SyathirError::Io(e)
            }
        })?;

        // Walk each relative path component from `self.root` down to `full`.
        // Reject any existing symlink component whose target escapes `canon_root` (or is dangling).
        if let Ok(rel) = full.strip_prefix(&self.root) {
            let mut cur = self.root.clone();
            for comp in rel.components() {
                cur.push(comp);
                if let Ok(meta) = fs::symlink_metadata(&cur).await {
                    if meta.file_type().is_symlink() {
                        let target = fs::canonicalize(&cur).await.map_err(|_| {
                            SyathirError::Validation("Symlink escape detected in storage path".into())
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
}

#[async_trait]
impl Driver for LocalDisk {
    async fn put(&self, path: &str, bytes: &[u8]) -> Result<()> {
        let full = self.resolve(path)?;
        // Ensure root exists first so canonicalize works on fresh storage directories,
        // then verify no symlink escapes before creating subdirectories.
        fs::create_dir_all(&self.root).await?;
        self.ensure_within_root(&full).await?;
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).await?;
        }
        self.ensure_within_root(&full).await?;
        fs::write(full, bytes).await?;
        Ok(())
    }

    async fn get(&self, path: &str) -> Result<Vec<u8>> {
        let full = self.resolve(path)?;
        self.ensure_within_root(&full).await?;
        match fs::read(full).await {
            Ok(bytes) => Ok(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(SyathirError::NotFound(format!("File not found: '{path}'")))
            }
            Err(e) => Err(e.into()),
        }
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
        mut reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
    ) -> Result<()> {
        let full = self.resolve(path)?;
        fs::create_dir_all(&self.root).await?;
        self.ensure_within_root(&full).await?;
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).await?;
        }
        self.ensure_within_root(&full).await?;
        let mut file = fs::File::create(&full).await?;
        tokio::io::copy(&mut reader, &mut file).await?;
        tokio::io::AsyncWriteExt::flush(&mut file).await?;
        Ok(())
    }

    async fn get_stream(
        &self,
        path: &str,
    ) -> Result<Box<dyn tokio::io::AsyncRead + Unpin + Send>> {
        let full = self.resolve(path)?;
        self.ensure_within_root(&full).await?;
        match fs::File::open(full).await {
            Ok(file) => Ok(Box::new(file)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(SyathirError::NotFound(format!("File not found: '{path}'")))
            }
            Err(e) => Err(e.into()),
        }
    }

    async fn size(&self, path: &str) -> Result<u64> {
        let full = self.resolve(path)?;
        self.ensure_within_root(&full).await?;
        match fs::metadata(full).await {
            Ok(meta) => Ok(meta.len()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(SyathirError::NotFound(format!("File not found: '{path}'")))
            }
            Err(e) => Err(e.into()),
        }
    }

    fn url(&self, path: &str) -> Result<String> {
        let clean = Self::validate_relative_path(path)?;
        Ok(format!("{}/{}", self.base_url, clean))
    }

    async fn temporary_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        let clean = Self::validate_relative_path(path)?;
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs().saturating_add(expires_in.as_secs()))
            .unwrap_or(0);
        let secret = self.resolve_secret().await?;
        let signature = compute_hmac_signature(clean, expires, &secret);
        Ok(format!("{}/{}?expires={expires}&signature={signature}", self.base_url, clean))
    }

    async fn temporary_upload_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        let clean = Self::validate_relative_path(path)?;
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs().saturating_add(expires_in.as_secs()))
            .unwrap_or(0);
        let secret = self.resolve_secret().await?;
        let signature = compute_hmac_upload_signature(clean, expires, &secret);
        Ok(format!("{}/upload/{}?expires={expires}&signature={signature}", self.base_url, clean))
    }
}

/// In-memory disk for tests.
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
}

impl MemoryDisk {
    /// Return the count of stored files.
    pub async fn len(&self) -> usize {
        self.files.read().await.len()
    }

    /// Check if the memory disk contains zero files.
    pub async fn is_empty(&self) -> bool {
        self.files.read().await.is_empty()
    }

    /// List all currently stored file paths.
    pub async fn files(&self) -> Vec<String> {
        self.files.read().await.keys().cloned().collect()
    }
}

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

    /// Set custom base URL for generating public URLs on this disk.
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = Some(base_url.into());
        self
    }

    /// Return the public URL for a given path.
    ///
    /// Uses the disk-level `base_url` override when set, otherwise the driver's own URL scheme
    /// (`/storage/...` for local disks, bucket URL for S3).
    pub fn url(&self, path: &str) -> Result<String> {
        let clean = validate_relative_path(path)?;
        if let Some(ref base) = self.base_url {
            let trimmed = base.trim_end_matches('/');
            Ok(format!("{trimmed}/{clean}"))
        } else {
            self.driver.url(clean)
        }
    }

    /// Return the detected MIME type of a file based on its extension.
    pub fn mime_type(&self, path: &str) -> &'static str {
        Self::detect_mime_type(path)
    }

    /// Detect MIME type based on path extension.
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

    /// Return the size of the file in bytes.
    pub async fn size(&self, path: &str) -> Result<u64> {
        self.driver.size(path).await
    }

    /// Stream an AsyncRead source directly from this storage disk.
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

    /// Signed, expiring URL (HMAC for local disks, presigned for S3).
    pub async fn temporary_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        self.driver.temporary_url(path, expires_in).await
    }

    /// Signed, expiring direct upload URL (HMAC for local disks, presigned PUT for S3).
    pub async fn temporary_upload_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        self.driver.temporary_upload_url(path, expires_in).await
    }

    /// Stream an AsyncRead source directly into destination storage.
    pub async fn put_stream(
        &self,
        path: &str,
        reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
    ) -> Result<()> {
        self.driver.put_stream(path, reader).await
    }
}

pub const DEFAULT_STORAGE_DISK: &str = syathir_core::config::DEFAULT_STORAGE_DISK;

/// Manager of named disks.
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

    /// Create an isolated in-memory storage fake for unit and integration tests.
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

    /// Stream an AsyncRead source directly into default storage disk.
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

    /// Return the size of the file on the default storage disk in bytes.
    pub async fn size(&self, path: &str) -> Result<u64> {
        self.default_disk()?.size(path).await
    }

    /// Stream an AsyncRead source directly from the default storage disk.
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

    /// Return the public URL for a given path on the default disk.
    pub fn url(&self, path: &str) -> Result<String> {
        self.default_disk()?.url(path)
    }

    /// Signed, expiring URL for a path on the default disk.
    pub async fn temporary_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        self.default_disk()?.temporary_url(path, expires_in).await
    }

    /// Signed, expiring direct upload URL for a path on the default disk.
    pub async fn temporary_upload_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        self.default_disk()?.temporary_upload_url(path, expires_in).await
    }

    /// Return the detected MIME type of a file based on its extension.
    pub fn mime_type(&self, path: &str) -> &'static str {
        Disk::detect_mime_type(path)
    }

    #[cfg(feature = "s3")]
    /// Register an S3-compatible cloud storage disk (AWS S3, Cloudflare R2, MinIO).
    pub fn register_s3(&mut self, name: impl Into<String>, config: S3Config) -> Result<&mut Self> {
        let driver = S3Driver::new(config)?;
        self.register(name, Disk::new(Arc::new(driver)));
        Ok(self)
    }
}

/// Configuration for connecting to AWS S3, Cloudflare R2, or MinIO.
#[derive(Debug, Clone)]
pub struct S3Config {
    pub bucket: String,
    pub region: String,
    pub endpoint: Option<String>,
    pub access_key: String,
    pub secret_key: String,
    pub path_style: bool,
}

impl S3Config {
    pub fn new(
        bucket: impl Into<String>,
        region: impl Into<String>,
        access_key: impl Into<String>,
        secret_key: impl Into<String>,
    ) -> Self {
        Self {
            bucket: bucket.into(),
            region: region.into(),
            endpoint: None,
            access_key: access_key.into(),
            secret_key: secret_key.into(),
            path_style: false,
        }
    }

    pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = Some(endpoint.into());
        self
    }

    pub fn path_style(mut self, enabled: bool) -> Self {
        self.path_style = enabled;
        self
    }
}

#[cfg(feature = "s3")]
pub struct S3Driver {
    bucket: Box<s3::Bucket>,
}

#[cfg(feature = "s3")]
impl S3Driver {
    pub fn new(config: S3Config) -> Result<Self> {
        use s3::creds::Credentials;
        use s3::region::Region;
        use s3::Bucket;

        let creds = Credentials::new(
            Some(&config.access_key),
            Some(&config.secret_key),
            None,
            None,
            None,
        )
        .map_err(|e| SyathirError::Config(format!("Invalid S3 credentials: {e}")))?;

        let region = if let Some(endpoint) = config.endpoint {
            Region::Custom {
                region: config.region,
                endpoint,
            }
        } else {
            config
                .region
                .parse()
                .map_err(|e| SyathirError::Config(format!("Invalid S3 region: {e}")))?
        };

        let mut bucket = Bucket::new(&config.bucket, region, creds)
            .map_err(|e| SyathirError::Config(format!("Failed to configure S3 bucket: {e}")))?;

        if config.path_style {
            bucket.set_path_style();
        }

        Ok(Self { bucket })
    }
}

#[cfg(feature = "s3")]
#[async_trait]
impl Driver for S3Driver {
    fn url(&self, path: &str) -> Result<String> {
        let clean = validate_relative_path(path)?;
        Ok(format!("{}/{}", self.bucket.url().trim_end_matches('/'), clean))
    }

    async fn temporary_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        let clean = validate_relative_path(path)?;
        let secs = expires_in.as_secs().clamp(1, 604_800) as u32;
        self.bucket
            .presign_get(clean, secs, None)
            .await
            .map_err(|e| SyathirError::Internal(format!("S3 presign error on '{clean}': {e}")))
    }

    async fn temporary_upload_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        let clean = validate_relative_path(path)?;
        let secs = expires_in.as_secs().clamp(1, 604_800) as u32;
        self.bucket
            .presign_put(clean, secs, None, None)
            .await
            .map_err(|e| SyathirError::Internal(format!("S3 presign_put error on '{clean}': {e}")))
    }

    async fn put(&self, path: &str, bytes: &[u8]) -> Result<()> {
        let clean = validate_relative_path(path)?;
        self.bucket
            .put_object(clean, bytes)
            .await
            .map_err(|e| SyathirError::Internal(format!("S3 put error on '{clean}': {e}")))?;
        Ok(())
    }

    async fn get(&self, path: &str) -> Result<Vec<u8>> {
        let clean = validate_relative_path(path)?;
        let response = self.bucket.get_object(clean).await.map_err(|e| {
            let msg = e.to_string();
            if msg.contains("404") || msg.contains("NoSuchKey") {
                SyathirError::NotFound(format!("S3 object not found '{clean}': {e}"))
            } else {
                SyathirError::Internal(format!("S3 get_object error on '{clean}': {e}"))
            }
        })?;
        match response.status_code() {
            200..=299 => Ok(response.into_bytes().to_vec()),
            404 => Err(SyathirError::NotFound(format!(
                "S3 object not found '{clean}'"
            ))),
            status => Err(SyathirError::Internal(format!(
                "S3 get_object unexpected status {status} on '{clean}'"
            ))),
        }
    }

    async fn delete(&self, path: &str) -> Result<()> {
        let clean = validate_relative_path(path)?;
        self.bucket
            .delete_object(clean)
            .await
            .map_err(|e| SyathirError::Internal(format!("S3 delete error on '{clean}': {e}")))?;
        Ok(())
    }

    async fn size(&self, path: &str) -> Result<u64> {
        let clean = validate_relative_path(path)?;
        match self.bucket.head_object(clean).await {
            Ok((meta, 200..=299)) => Ok(meta.content_length.map(|l| l.max(0) as u64).unwrap_or(0)),
            Ok((_, 404)) => Err(SyathirError::NotFound(format!("S3 object not found '{clean}'"))),
            Ok((_, status)) => Err(SyathirError::Internal(format!(
                "S3 head_object unexpected status {status} on '{clean}'"
            ))),
            Err(e) => Err(SyathirError::Internal(format!(
                "S3 head_object error on '{clean}': {e}"
            ))),
        }
    }

    async fn exists(&self, path: &str) -> Result<bool> {
        let clean = validate_relative_path(path)?;
        match self.bucket.head_object(clean).await {
            Ok((_, 200..=299)) => Ok(true),
            Ok((_, 404)) => Ok(false),
            Ok((_, status)) => Err(SyathirError::Internal(format!(
                "S3 head_object unexpected status {status} on '{clean}'"
            ))),
            Err(e) => Err(SyathirError::Internal(format!(
                "S3 head_object error on '{clean}': {e}"
            ))),
        }
    }

    async fn put_stream(
        &self,
        path: &str,
        mut reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
    ) -> Result<()> {
        let clean = validate_relative_path(path)?;
        self.bucket
            .put_object_stream(&mut reader, clean)
            .await
            .map_err(|e| SyathirError::Internal(format!("S3 put_stream error on '{clean}': {e}")))?;
        Ok(())
    }

    async fn get_stream(
        &self,
        path: &str,
    ) -> Result<Box<dyn tokio::io::AsyncRead + Unpin + Send>> {
        let clean = validate_relative_path(path)?;
        let response = self
            .bucket
            .get_object_stream(clean)
            .await
            .map_err(|e| {
                let msg = e.to_string();
                if msg.contains("404") || msg.contains("NoSuchKey") {
                    SyathirError::NotFound(format!("S3 object not found '{clean}': {e}"))
                } else {
                    SyathirError::Internal(format!("S3 get_object_stream error on '{clean}': {e}"))
                }
            })?;

        match response.status_code {
            200..=299 => {
                let reader = S3StreamReader {
                    stream: response.bytes,
                    buffer: bytes::Bytes::new(),
                };
                Ok(Box::new(reader))
            }
            404 => Err(SyathirError::NotFound(format!("S3 object not found '{clean}'"))),
            status => Err(SyathirError::Internal(format!(
                "S3 get_object_stream unexpected status {status} on '{clean}'"
            ))),
        }
    }
}

#[cfg(feature = "s3")]
struct S3StreamReader {
    stream: s3::request::DataStream,
    buffer: bytes::Bytes,
}

#[cfg(feature = "s3")]
impl tokio::io::AsyncRead for S3StreamReader {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        use tokio_stream::Stream;
        loop {
            if !self.buffer.is_empty() {
                let to_read = self.buffer.len().min(buf.remaining());
                buf.put_slice(&self.buffer[..to_read]);
                self.buffer = self.buffer.slice(to_read..);
                return std::task::Poll::Ready(Ok(()));
            }

            match std::pin::Pin::new(&mut self.stream).poll_next(cx) {
                std::task::Poll::Ready(Some(Ok(chunk))) => {
                    self.buffer = chunk;
                }
                std::task::Poll::Ready(Some(Err(err))) => {
                    return std::task::Poll::Ready(Err(std::io::Error::other(err.to_string())));
                }
                std::task::Poll::Ready(None) => {
                    return std::task::Poll::Ready(Ok(()));
                }
                std::task::Poll::Pending => return std::task::Poll::Pending,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_local_disk_prevents_path_traversal() {
        let temp = tempfile::tempdir().unwrap();
        let disk = LocalDisk::new(temp.path());

        // Normal file
        assert!(disk.put("documents/hello.txt", b"world").await.is_ok());
        assert!(disk.exists("documents/hello.txt").await.unwrap());
        let content = disk.get("documents/hello.txt").await.unwrap();
        assert_eq!(content, b"world");

        // Traversal attempts
        assert!(disk.get("../secret.txt").await.is_err());
        assert!(disk.put("../secret.txt", b"evil").await.is_err());
        assert!(disk.delete("../secret.txt").await.is_err());
        assert!(disk.get("docs/../../secret.txt").await.is_err());

        // Null-byte injection attempts
        assert!(disk.get("file\0.txt").await.is_err());
        assert!(disk.put("dir/test\0file", b"bad").await.is_err());
    }

    #[test]
    fn test_s3_config_builder() {
        let config = S3Config::new("my-bucket", "auto", "test-key", "test-secret")
            .endpoint("https://account-id.r2.cloudflarestorage.com")
            .path_style(true);

        assert_eq!(config.bucket, "my-bucket");
        assert_eq!(config.region, "auto");
        assert_eq!(config.access_key, "test-key");
        assert_eq!(config.secret_key, "test-secret");
        assert_eq!(
            config.endpoint.as_deref(),
            Some("https://account-id.r2.cloudflarestorage.com")
        );
        assert!(config.path_style);
    }

    #[tokio::test]
    async fn test_spooled_uploaded_file_cleans_up_temp_file_on_drop() {
        let temp = tempfile::tempdir().unwrap();
        let spool_path = temp.path().join("spooled_upload.tmp");
        std::fs::write(&spool_path, b"spooled-payload").unwrap();
        assert!(spool_path.exists());

        {
            let file = UploadedFile::spooled(
                "document".into(),
                Some("C:\\Users\\admin\\..\\report.pdf".into()),
                Some("application/pdf".into()),
                15,
                spool_path.clone(),
            );
            assert_eq!(file.sanitized_filename(), "report.pdf");
            let cloned = file.clone();
            assert_eq!(cloned.bytes().await.unwrap(), b"spooled-payload");
            assert!(spool_path.exists());
        }

        // Once all clones of UploadedFile are dropped, the spooled temp file must be removed
        assert!(!spool_path.exists(), "spooled temp file must be deleted on drop");
    }

    #[tokio::test]
    async fn test_memory_disk_validates_and_normalizes_paths() {
        let disk = MemoryDisk::default();
        assert!(disk.put("/avatars/user.png", b"img").await.is_err());
        assert!(disk.put("avatars/user.png", b"img").await.is_ok());
        assert!(disk.exists("avatars/user.png").await.unwrap());
        assert_eq!(disk.get("avatars/user.png").await.unwrap(), b"img");
        assert!(disk.put("../evil.txt", b"x").await.is_err());
        assert!(disk.get("../evil.txt").await.is_err());
    }

    #[tokio::test]
    async fn test_uploaded_file_spooled_max_size_and_store_as_traversal_rejection() {
        let temp = tempfile::tempdir().unwrap();
        let spool_path = temp.path().join("oversized.tmp");
        std::fs::write(&spool_path, vec![b'a'; 128]).unwrap();

        // Even if caller passes 0 for declared size, spooled metadata is checked
        let file = UploadedFile::spooled(
            "upload".into(),
            Some("payload.bin".into()),
            None,
            0,
            spool_path,
        );
        assert!(file.validate_max_size(64).is_err());
        assert!(file.validate_max_size(128).is_ok());

        let disk = Disk::new(Arc::new(MemoryDisk::default()));
        assert!(file.store_as_on_disk(&disk, "uploads", "../escape.bin").await.is_err());
        assert!(file.store_as_on_disk(&disk, "../uploads", "ok.bin").await.is_err());
        let saved = file.store_as_on_disk(&disk, "uploads", "safe.bin").await.unwrap();
        assert_eq!(saved, "uploads/safe.bin");
    }

    #[tokio::test]
    async fn test_local_disk_not_found_and_streaming() {
        let temp = tempfile::tempdir().unwrap();
        let disk = LocalDisk::new(temp.path());

        // Non-existent file must return SyathirError::NotFound
        let err = disk.get("missing.txt").await.unwrap_err();
        match err {
            SyathirError::NotFound(msg) => assert!(msg.contains("missing.txt")),
            other => panic!("Expected NotFound, got: {other:?}"),
        }

        // Put a file and test get_stream
        disk.put("stream_test.txt", b"hello streaming world!").await.unwrap();
        assert_eq!(disk.size("stream_test.txt").await.unwrap(), 22);

        let mut stream = disk.get_stream("stream_test.txt").await.unwrap();
        let mut buf = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut stream, &mut buf).await.unwrap();
        assert_eq!(buf, b"hello streaming world!");

        // Test put_stream
        let input_data = b"streaming upload directly to disk";
        let reader = Box::new(std::io::Cursor::new(input_data));
        disk.put_stream("uploaded_stream.txt", reader).await.unwrap();
        assert_eq!(disk.size("uploaded_stream.txt").await.unwrap(), input_data.len() as u64);
        let readback = disk.get("uploaded_stream.txt").await.unwrap();
        assert_eq!(readback, input_data);

        // Test stream on missing file
        let stream_res = disk.get_stream("missing_stream.txt").await;
        assert!(matches!(stream_res, Err(SyathirError::NotFound(_))));
        assert!(matches!(disk.size("missing_stream.txt").await, Err(SyathirError::NotFound(_))));
    }

    #[test]
    fn test_storage_url_and_mime_type_detection() {
        let mem = Disk::new(Arc::new(MemoryDisk::default()));
        // Default URL
        assert_eq!(mem.url("avatars/user.png").unwrap(), "/storage/avatars/user.png");
        // Traversal rejection
        assert!(mem.url("../secret.key").is_err());
        // Windows 8.3 short-name rejection
        assert!(mem.url("env~1").is_err());
        assert!(mem.url("sub/git~1/config").is_err());

        // Custom CDN base URL
        let cdn_disk = mem.with_base_url("https://cdn.example.com/assets/");
        assert_eq!(
            cdn_disk.url("images/hero.webp").unwrap(),
            "https://cdn.example.com/assets/images/hero.webp"
        );

        // MIME detection
        assert_eq!(Disk::detect_mime_type("photo.jpg"), "image/jpeg");
        assert_eq!(Disk::detect_mime_type("doc.pdf"), "application/pdf");
        assert_eq!(Disk::detect_mime_type("data.json"), "application/json");
        assert_eq!(Disk::detect_mime_type("style.css"), "text/css");
        assert_eq!(Disk::detect_mime_type("archive.unknown"), "application/octet-stream");
    }

    #[tokio::test]
    async fn test_local_disk_url_and_temporary_url_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let disk = Disk::new(Arc::new(
            LocalDisk::new(tmp.path())
                .with_base_url("https://cdn.example.com/storage/")
                .with_secret("unit-test-secret"),
        ));

        assert_eq!(
            disk.url("avatars/u1.png").unwrap(),
            "https://cdn.example.com/storage/avatars/u1.png"
        );
        assert!(disk.url("../etc/passwd").is_err());

        let signed = disk
            .temporary_url("invoices/inv_1.pdf", std::time::Duration::from_secs(600))
            .await
            .unwrap();
        let query = signed.split_once('?').unwrap().1;
        let mut expires = 0u64;
        let mut sig = String::new();
        for pair in query.split('&') {
            match pair.split_once('=') {
                Some(("expires", v)) => expires = v.parse().unwrap(),
                Some(("signature", v)) => sig = v.to_string(),
                _ => {}
            }
        }
        assert!(verify_temporary_url("invoices/inv_1.pdf", expires, &sig, "unit-test-secret"));
        assert!(!verify_temporary_url("invoices/other.pdf", expires, &sig, "unit-test-secret"));
        assert!(!verify_temporary_url("invoices/inv_1.pdf", expires, &sig, "wrong-secret"));
        assert!(!verify_temporary_url("invoices/inv_1.pdf", 1, &sig, "unit-test-secret"));

        // Test temporary_upload_url
        let upload_url = disk
            .temporary_upload_url("uploads/direct.bin", std::time::Duration::from_secs(300))
            .await
            .unwrap();
        assert!(upload_url.contains("/upload/uploads/direct.bin"));
        let up_query = upload_url.split_once('?').unwrap().1;
        let mut up_expires = 0u64;
        let mut up_sig = String::new();
        for pair in up_query.split('&') {
            match pair.split_once('=') {
                Some(("expires", v)) => up_expires = v.parse().unwrap(),
                Some(("signature", v)) => up_sig = v.to_string(),
                _ => {}
            }
        }
        assert!(verify_temporary_upload_url("uploads/direct.bin", up_expires, &up_sig, "unit-test-secret"));
        assert!(!verify_temporary_upload_url("uploads/tampered.bin", up_expires, &up_sig, "unit-test-secret"));
        assert!(!verify_temporary_url("uploads/direct.bin", up_expires, &up_sig, "unit-test-secret"));
    }
}

#[cfg(feature = "http")]
impl<S: Send + Sync> axum::extract::FromRequestParts<S> for Storage {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts.extensions.get::<Storage>().cloned().ok_or((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "Storage extension missing — call app.with_storage(storage)",
        ))
    }
}
