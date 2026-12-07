//! Cache driver abstraction.

use async_trait::async_trait;
use std::time::Duration;
use syathir_core::Result;

/// Pluggable storage driver for raw serialized cache entries.
#[async_trait]
pub trait CacheDriver: Send + Sync {
    /// Return the driver name (e.g. `"memory"`, `"redis"`).
    fn name(&self) -> &'static str;

    /// Retrieve raw serialized string for a key. Returns `None` on cache miss or expiration.
    async fn get(&self, key: &str) -> Result<Option<String>>;

    /// Store a raw serialized string with an explicit TTL duration.
    async fn set(&self, key: &str, value: &str, ttl: Duration) -> Result<()>;

    /// Store a raw serialized string only if the key does not already exist (or has expired).
    /// Returns `true` if the key was set, `false` if it was already held (atomic SETNX).
    async fn add(&self, key: &str, value: &str, ttl: Duration) -> Result<bool>;

    /// Delete a key from the cache. Returns `true` if key existed.
    async fn delete(&self, key: &str) -> Result<bool>;

    /// Atomically retrieve and delete a key (one-time read, e.g. OTP/nonce).
    async fn pull(&self, key: &str) -> Result<Option<String>> {
        let val = self.get(key).await?;
        if val.is_some() {
            let _ = self.delete(key).await;
        }
        Ok(val)
    }

    /// Atomically delete a lock key if and only if its current stored value matches `owner`.
    async fn release_lock(&self, key: &str, owner: &str) -> Result<bool> {
        if let Some(current_owner) = self.get(key).await? {
            if current_owner == owner {
                return self.delete(key).await;
            }
        }
        Ok(false)
    }

    /// Clear all keys from the cache.
    async fn flush(&self) -> Result<()>;

    /// Clear only keys starting with `prefix` (used for tenant-isolated `for_tenant().flush()`).
    async fn flush_prefix(&self, prefix: &str) -> Result<()> {
        let _ = prefix;
        Err(syathir_core::SyathirError::Config(
            "This cache driver does not support scoped prefix flush; avoid calling flush() on tenant-scoped cache views".into(),
        ))
    }

    /// Atomically increment an integer value stored at `key` by `delta`.
    /// If the key does not exist or has expired, it is initialized to `delta` with `ttl`.
    async fn increment(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64>;

    /// Atomically decrement an integer value stored at `key` by `delta`.
    async fn decrement(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64> {
        self.increment(key, -delta, ttl).await
    }
}
