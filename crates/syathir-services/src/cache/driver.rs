use async_trait::async_trait;
use std::time::Duration;
use syathir_core::Result;

#[async_trait]
pub trait CacheDriver: Send + Sync {
    fn name(&self) -> &'static str;

    async fn get(&self, key: &str) -> Result<Option<String>>;

    async fn set(&self, key: &str, value: &str, ttl: Duration) -> Result<()>;

    async fn add(&self, key: &str, value: &str, ttl: Duration) -> Result<bool>;

    async fn delete(&self, key: &str) -> Result<bool>;

    async fn pull(&self, key: &str) -> Result<Option<String>> {
        let val = self.get(key).await?;
        if val.is_some() {
            let _ = self.delete(key).await;
        }
        Ok(val)
    }

    async fn release_lock(&self, key: &str, owner: &str) -> Result<bool> {
        if let Some(current_owner) = self.get(key).await? {
            if current_owner == owner {
                return self.delete(key).await;
            }
        }
        Ok(false)
    }

    /// Extends an active lock lease only if the stored owner token matches `owner`.
    ///
    /// Defaults to `Ok(true)` for custom drivers that do not support lease renewal;
    /// built-in Memory, Database, and Redis drivers verify `owner` atomically.
    async fn extend_lock(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let _ = (key, owner, ttl);
        Ok(true)
    }

    async fn flush(&self) -> Result<()>;

    async fn flush_prefix(&self, prefix: &str) -> Result<()> {
        let _ = prefix;
        Err(syathir_core::SyathirError::Config(
            "This cache driver does not support scoped prefix flush; avoid calling flush() on tenant-scoped cache views".into(),
        ))
    }

    async fn increment(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64>;

    async fn decrement(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64> {
        self.increment(key, -delta, ttl).await
    }
}
