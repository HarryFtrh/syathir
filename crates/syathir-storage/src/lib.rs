//! Storage disks — `Storage::disk("local").put(...)`.
//!
//! Drivers exist as scattered crates; Syathir wires a stable kit API.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

pub mod upload;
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

    /// Stream an AsyncRead source directly into destination storage.
    /// Eliminates memory buffering for large files / video uploads.
    async fn put_stream(
        &self,
        path: &str,
        mut reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
    ) -> Result<()> {
        let mut buf = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut reader, &mut buf).await?;
        self.put(path, &buf).await
    }

    /// Stream an AsyncRead source directly from storage.
    /// Eliminates loading the entire file into RAM for large files.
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
}

fn validate_relative_path(path: &str) -> Result<&str> {
    if path.contains('\0') {
        return Err(SyathirError::Validation(format!(
            "Null byte detected in storage path '{path}'"
        )));
    }
    let clean = path.trim_start_matches(['/', '\\']);
    if clean.is_empty() {
        return Err(SyathirError::Validation(
            "Storage path cannot be empty".to_string(),
        ));
    }
    for segment in clean.split(['/', '\\']) {
        if segment == ".." {
            return Err(SyathirError::Validation(format!(
                "Path traversal attempt detected in storage path '{path}'"
            )));
        }
    }
    let rel = Path::new(clean);
    for c in rel.components() {
        match c {
            std::path::Component::ParentDir => {
                return Err(SyathirError::Validation(format!(
                    "Path traversal attempt detected in storage path '{path}'"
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
    Ok(clean)
}

pub struct LocalDisk {
    root: PathBuf,
}

impl LocalDisk {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn validate_relative_path(path: &str) -> Result<&str> {
        validate_relative_path(path)
    }

    fn resolve(&self, path: &str) -> Result<PathBuf> {
        let clean = Self::validate_relative_path(path)?;
        Ok(self.root.join(clean))
    }
}

#[async_trait]
impl Driver for LocalDisk {
    async fn put(&self, path: &str, bytes: &[u8]) -> Result<()> {
        let full = self.resolve(path)?;
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).await?;
        }
        fs::write(full, bytes).await?;
        Ok(())
    }

    async fn get(&self, path: &str) -> Result<Vec<u8>> {
        let full = self.resolve(path)?;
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
        match fs::remove_file(full).await {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    async fn exists(&self, path: &str) -> Result<bool> {
        let full = self.resolve(path)?;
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
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).await?;
        }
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
        match fs::metadata(full).await {
            Ok(meta) => Ok(meta.len()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(SyathirError::NotFound(format!("File not found: '{path}'")))
            }
            Err(e) => Err(e.into()),
        }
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

#[derive(Clone)]
pub struct Disk {
    driver: Arc<dyn Driver>,
}

impl Disk {
    pub fn new(driver: Arc<dyn Driver>) -> Self {
        Self { driver }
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
        assert!(disk.put("/avatars/user.png", b"img").await.is_ok());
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

        // Test stream on missing file
        let stream_res = disk.get_stream("missing_stream.txt").await;
        assert!(matches!(stream_res, Err(SyathirError::NotFound(_))));
        assert!(matches!(disk.size("missing_stream.txt").await, Err(SyathirError::NotFound(_))));
    }
}
