use std::sync::Arc;
use crate::storage::{Disk, MemoryDisk};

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

    pub fn disk(&self) -> Disk {
        self.disk.clone()
    }

    pub async fn assert_exists(&self, path: &str) {
        let exists = self.disk.exists(path).await.unwrap_or(false);
        assert!(
            exists,
            "Expected file `{}` to exist on storage disk, but it does not.",
            path
        );
    }

    pub async fn assert_missing(&self, path: &str) {
        let exists = self.disk.exists(path).await.unwrap_or(false);
        assert!(
            !exists,
            "Expected file `{}` NOT to exist on storage disk, but it was found.",
            path
        );
    }

    pub async fn assert_size(&self, path: &str, expected_bytes: u64) {
        let actual = self.disk.size(path).await.expect("File does not exist");
        assert_eq!(
            actual, expected_bytes,
            "Expected file `{}` to have size {} bytes, but found {} bytes.",
            path, expected_bytes, actual
        );
    }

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

    pub async fn assert_stored_str(&self, path: &str, expected_str: &str) {
        self.assert_stored(path, expected_str.as_bytes()).await;
    }

    pub async fn assert_nothing_stored(&self) {
        let is_empty = self.memory.is_empty().await;
        assert!(
            is_empty,
            "Expected nothing to be stored, but found {} file(s).",
            self.memory.len().await
        );
    }

    pub async fn assert_stored_count(&self, expected: usize) {
        let count = self.memory.len().await;
        assert_eq!(
            count, expected,
            "Expected {} file(s) stored on disk, but found {}.",
            expected, count
        );
    }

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
