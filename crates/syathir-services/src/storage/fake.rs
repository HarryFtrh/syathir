//! Testing fake for Syathir Storage disks.

use std::sync::Arc;
use crate::storage::{Disk, MemoryDisk};

/// In-memory testing fake for storage operations with assertions.
#[derive(Clone)]
pub struct StorageFake {
    disk: Disk,
    memory: Arc<MemoryDisk>,
}

impl Default for StorageFake {
    fn default() -> Self {
        Self::new()
    }
}

impl StorageFake {
    pub fn new() -> Self {
        let memory = Arc::new(MemoryDisk::default());
        Self {
            disk: Disk::new(memory.clone()),
            memory,
        }
    }

    /// Retrieve the underlying virtual [`Disk`].
    pub fn disk(&self) -> Disk {
        self.disk.clone()
    }

    /// Assert that a file exists on the virtual disk.
    pub async fn assert_exists(&self, path: &str) {
        let exists = self.disk.exists(path).await.unwrap_or(false);
        assert!(
            exists,
            "Expected file `{}` to exist on storage disk, but it does not.",
            path
        );
    }

    /// Assert that a file does not exist on the virtual disk.
    pub async fn assert_missing(&self, path: &str) {
        let exists = self.disk.exists(path).await.unwrap_or(false);
        assert!(
            !exists,
            "Expected file `{}` NOT to exist on storage disk, but it was found.",
            path
        );
    }

    /// Assert that a file has the expected byte length.
    pub async fn assert_size(&self, path: &str, expected_bytes: u64) {
        let actual = self.disk.size(path).await.expect("File does not exist");
        assert_eq!(
            actual, expected_bytes,
            "Expected file `{}` to have size {} bytes, but found {} bytes.",
            path, expected_bytes, actual
        );
    }

    /// Assert that a file exists and has the expected exact binary content.
    pub async fn assert_stored(&self, path: &str, expected_content: &[u8]) {
        let data = self
            .disk
            .get(path)
            .await
            .unwrap_or_else(|e| panic!("Expected file `{path}` to exist, but got error: {e}"));
        assert_eq!(
            data.as_slice(),
            expected_content,
            "File `{}` content does not match expected bytes.",
            path
        );
    }

    /// Assert that a file exists and matches the expected UTF-8 string content.
    pub async fn assert_stored_str(&self, path: &str, expected_str: &str) {
        self.assert_stored(path, expected_str.as_bytes()).await;
    }

    /// Assert that the virtual storage disk contains zero files.
    pub async fn assert_nothing_stored(&self) {
        let is_empty = self.memory.is_empty().await;
        assert!(
            is_empty,
            "Expected nothing to be stored, but found {} file(s).",
            self.memory.len().await
        );
    }

    /// Assert that exactly `expected` number of files are stored on disk.
    pub async fn assert_stored_count(&self, expected: usize) {
        let count = self.memory.len().await;
        assert_eq!(
            count, expected,
            "Expected {} file(s) stored on disk, but found {}.",
            expected, count
        );
    }

    /// List all currently stored file paths on this virtual disk.
    pub async fn stored_files(&self) -> Vec<String> {
        self.memory.files().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_storage_fake_assertions() {
        let fake = StorageFake::new();
        fake.assert_nothing_stored().await;
        fake.assert_missing("avatar.png").await;

        let disk = fake.disk();
        disk.put("avatar.png", b"test content").await.unwrap();

        fake.assert_exists("avatar.png").await;
        fake.assert_size("avatar.png", 12).await;
        fake.assert_stored("avatar.png", b"test content").await;
        fake.assert_stored_str("avatar.png", "test content").await;
        fake.assert_stored_count(1).await;
    }
}
