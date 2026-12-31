use async_trait::async_trait;
use syathir_core::Result;

/// Pluggable distributed lock for [`super::WorkflowRunner`] so multi-pod deployments
/// never execute the same `workflow_id` concurrently across nodes.
#[async_trait]
pub trait WorkflowLockDriver: Send + Sync {
    async fn acquire(&self, key: &str, owner: &str, ttl: std::time::Duration) -> Result<bool>;

    /// Extends an active lock lease only if the stored owner token matches `owner`.
    ///
    /// Returns `Ok(true)` if extended or `Ok(false)` if the lock expired or was reclaimed.
    async fn extend(&self, key: &str, owner: &str, ttl: std::time::Duration) -> Result<bool> {
        let _ = (key, owner, ttl);
        Ok(true)
    }

    async fn release(&self, key: &str, owner: &str) -> Result<()>;
}

/// `CacheWorkflowLock` type for locks.
#[cfg(feature = "cache")]
pub struct CacheWorkflowLock {
    cache: crate::cache::Cache,
}

#[cfg(feature = "cache")]
impl CacheWorkflowLock {
    pub fn new(cache: crate::cache::Cache) -> Self {
        Self { cache }
    }
}

#[cfg(feature = "cache")]
#[async_trait]
impl WorkflowLockDriver for CacheWorkflowLock {
    async fn acquire(&self, key: &str, owner: &str, ttl: std::time::Duration) -> Result<bool> {
        let full_key = self.cache.prefixed_key(key);
        self.cache.driver().add(&full_key, owner, ttl).await
    }

    async fn extend(&self, key: &str, owner: &str, ttl: std::time::Duration) -> Result<bool> {
        let full_key = self.cache.prefixed_key(key);
        self.cache.driver().extend_lock(&full_key, owner, ttl).await
    }

    async fn release(&self, key: &str, owner: &str) -> Result<()> {
        let full_key = self.cache.prefixed_key(key);
        let _ = self.cache.driver().release_lock(&full_key, owner).await?;
        Ok(())
    }
}
