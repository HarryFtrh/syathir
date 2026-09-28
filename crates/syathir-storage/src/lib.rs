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
}

pub struct LocalDisk {
    root: PathBuf,
}

impl LocalDisk {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn resolve(&self, path: &str) -> Result<PathBuf> {
        if path.contains('\0') {
            return Err(SyathirError::Validation(format!(
                "Null byte detected in storage path '{path}'"
            )));
        }
        let clean = path.trim_start_matches(['/', '\\']);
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
        Ok(self.root.join(rel))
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
        Ok(fs::read(full).await?)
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
}

/// In-memory disk for tests.
#[derive(Default)]
pub struct MemoryDisk {
    files: tokio::sync::RwLock<std::collections::HashMap<String, Vec<u8>>>,
}

#[async_trait]
impl Driver for MemoryDisk {
    async fn put(&self, path: &str, bytes: &[u8]) -> Result<()> {
        self.files
            .write()
            .await
            .insert(path.to_string(), bytes.to_vec());
        Ok(())
    }

    async fn get(&self, path: &str) -> Result<Vec<u8>> {
        self.files
            .read()
            .await
            .get(path)
            .cloned()
            .ok_or_else(|| SyathirError::NotFound(path.into()))
    }

    async fn delete(&self, path: &str) -> Result<()> {
        self.files.write().await.remove(path);
        Ok(())
    }

    async fn exists(&self, path: &str) -> Result<bool> {
        Ok(self.files.read().await.contains_key(path))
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

    pub async fn delete(&self, path: &str) -> Result<()> {
        self.driver.delete(path).await
    }

    pub async fn exists(&self, path: &str) -> Result<bool> {
        self.driver.exists(path).await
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

    pub async fn get(&self, path: &str) -> Result<Vec<u8>> {
        self.default_disk()?.get(path).await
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
        let clean = path.trim_start_matches('/');
        self.bucket
            .put_object(clean, bytes)
            .await
            .map_err(|e| SyathirError::Internal(format!("S3 put error on '{clean}': {e}")))?;
        Ok(())
    }

    async fn get(&self, path: &str) -> Result<Vec<u8>> {
        let clean = path.trim_start_matches('/');
        let response =
            self.bucket.get_object(clean).await.map_err(|e| {
                SyathirError::NotFound(format!("S3 object not found '{clean}': {e}"))
            })?;
        Ok(response.into_bytes().to_vec())
    }

    async fn delete(&self, path: &str) -> Result<()> {
        let clean = path.trim_start_matches('/');
        self.bucket
            .delete_object(clean)
            .await
            .map_err(|e| SyathirError::Internal(format!("S3 delete error on '{clean}': {e}")))?;
        Ok(())
    }

    async fn exists(&self, path: &str) -> Result<bool> {
        let clean = path.trim_start_matches('/');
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
}
