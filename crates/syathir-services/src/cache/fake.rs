use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;

use crate::cache::driver::CacheDriver;
use crate::cache::drivers::MemoryDriver;
use crate::cache::manager::Cache;

/// `CacheFake` type for fake.
#[derive(Clone)]
pub struct CacheFake {
    cache: Cache,
    puts: Arc<RwLock<HashMap<String, usize>>>,
    forgets: Arc<RwLock<Vec<String>>>,
}

impl Default for CacheFake {
    fn default() -> Self {
        Self::new()
    }
}

impl CacheFake {
    pub fn new() -> Self {
        let driver = Arc::new(MemoryDriver::new());
        Self::with_driver(driver)
    }

    pub fn with_driver(driver: Arc<dyn CacheDriver>) -> Self {
        let cache = Cache::new(driver);
        Self {
            cache,
            puts: Arc::new(RwLock::new(HashMap::new())),
            forgets: Arc::new(RwLock::new(Vec::new())),
        }
    }

    pub fn cache(&self) -> &Cache {
        &self.cache
    }

    pub async fn put<T: serde::Serialize>(
        &self,
        key: &str,
        value: &T,
        ttl: Duration,
    ) -> syathir_core::Result<()> {
        let mut puts = self.puts.write().await;
        *puts.entry(key.to_string()).or_default() += 1;
        self.cache.put(key, value, ttl).await
    }

    pub async fn forget(&self, key: &str) -> syathir_core::Result<bool> {
        let mut forgets = self.forgets.write().await;
        forgets.push(key.to_string());
        self.cache.forget(key).await
    }

    pub async fn assert_has(&self, key: &str) {
        assert!(
            self.cache.has(key).await,
            "Expected cache key `{key}` to exist, but it was missing."
        );
    }

    pub async fn assert_missing(&self, key: &str) {
        assert!(
            !self.cache.has(key).await,
            "Expected cache key `{key}` to be missing, but it was found."
        );
    }

    pub async fn assert_written(&self, key: &str) {
        let puts = self.puts.read().await;
        assert!(
            puts.contains_key(key),
            "Expected cache key `{key}` to have been written, but it was never stored."
        );
    }

    pub async fn assert_written_times(&self, key: &str, times: usize) {
        let puts = self.puts.read().await;
        let actual = puts.get(key).copied().unwrap_or(0);
        assert_eq!(
            actual, times,
            "Expected cache key `{key}` to have been written {times} time(s), but was written {actual} time(s)."
        );
    }

    pub async fn assert_forgotten(&self, key: &str) {
        let forgets = self.forgets.read().await;
        assert!(
            forgets.iter().any(|k| k == key),
            "Expected cache key `{key}` to have been forgotten, but it was not."
        );
    }

    pub async fn assert_nothing_written(&self) {
        let puts = self.puts.read().await;
        assert!(
            puts.is_empty(),
            "Expected no cache writes, but found stored keys: {:?}",
            puts.keys().collect::<Vec<_>>()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_cache_fake_lifecycle_and_assertions() {
        let fake = CacheFake::new();
        fake.assert_nothing_written().await;
        fake.assert_missing("user:100").await;

        fake.put("user:100", &"Alice", Duration::from_secs(60))
            .await
            .unwrap();
        fake.put("user:100", &"Alice Smith", Duration::from_secs(60))
            .await
            .unwrap();

        fake.assert_has("user:100").await;
        fake.assert_written("user:100").await;
        fake.assert_written_times("user:100", 2).await;
        fake.assert_missing("user:999").await;

        fake.forget("user:100").await.unwrap();
        fake.assert_forgotten("user:100").await;
        fake.assert_missing("user:100").await;
    }
}
