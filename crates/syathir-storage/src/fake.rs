//! Testing fake for Syathir Storage disks.

use std::sync::Arc;
use crate::{Disk, MemoryDisk};

/// In-memory testing fake for storage operations with assertions.
#[derive(Clone)]
pub struct StorageFake {
    disk: Disk,
}

impl Default for StorageFake {
    fn default() -> Self {
        Self::new()
    }
}

impl StorageFake {
    pub fn new() -> Self {
        Self {
            disk: Disk::new(Arc::new(MemoryDisk::default())),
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_storage_fake_assertions() {
        let fake = StorageFake::new();
        fake.assert_missing("avatar.png").await;

        let disk = fake.disk();
        disk.put("avatar.png", b"test content").await.unwrap();

        fake.assert_exists("avatar.png").await;
        fake.assert_size("avatar.png", 12).await;
    }
}
