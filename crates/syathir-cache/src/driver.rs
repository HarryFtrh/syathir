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

    /// Delete a key from the cache. Returns `true` if key existed.
    async fn delete(&self, key: &str) -> Result<bool>;

    /// Clear all keys from the cache.
    async fn flush(&self) -> Result<()>;
}
