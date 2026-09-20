//! Storage disks — `Storage::disk("local").put(...)`.
//!
//! Drivers exist as scattered crates; Syathir wires a stable kit API.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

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
        if full.exists() {
            fs::remove_file(full).await?;
        }
        Ok(())
    }

    async fn exists(&self, path: &str) -> Result<bool> {
        let full = self.resolve(path)?;
        Ok(full.exists())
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

/// Manager of named disks.
#[derive(Clone, Default)]
pub struct Storage {
    default: String,
    disks: std::collections::HashMap<String, Disk>,
}

impl Storage {
    pub fn new() -> Self {
        Self {
            default: "local".into(),
            disks: Default::default(),
        }
    }

    pub fn with_local(root: impl AsRef<Path>) -> Self {
        let mut s = Self::new();
        s.register("local", Disk::new(Arc::new(LocalDisk::new(root.as_ref()))));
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
}

