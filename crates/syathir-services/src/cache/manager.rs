//! Cache coordinator managing drivers, SWR lifecycle, and anti-stampede deduplication.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::Serialize;
use syathir_core::{Result, SyathirError};
use tracing::warn;

use crate::cache::driver::CacheDriver;
use crate::cache::drivers::MemoryDriver;
#[cfg(feature = "redis-cache")]
use crate::cache::drivers::RedisDriver;
use crate::cache::entry::CacheEntry;
use crate::cache::lock::Lock;
use crate::cache::singleflight::SingleFlight;

/// The central Cache manager in Syathir.
#[derive(Clone)]
pub struct Cache {
    driver: Arc<dyn CacheDriver>,
    singleflight: SingleFlight,
    prefix: String,
}

impl Cache {
    /// Create a cache instance with a custom storage driver.
    pub fn new(driver: Arc<dyn CacheDriver>) -> Self {
        Self {
            driver,
            singleflight: SingleFlight::new(),
            prefix: String::new(),
        }
    }

    /// Create an in-memory cache instance (zero external infrastructure).
    pub fn memory() -> Self {
        Self::new(Arc::new(MemoryDriver::new()))
    }

    /// Create a testing fake instance of Cache with recording assertions.
    pub fn fake() -> crate::cache::fake::CacheFake {
        crate::cache::fake::CacheFake::new()
    }

    /// Create a distributed Redis cache instance.
    #[cfg(feature = "redis-cache")]
    pub fn redis(url: &str) -> Result<Self> {
        let driver = RedisDriver::connect(url)?;
        Ok(Self::new(Arc::new(driver)))
    }

    /// Create a database-backed SQL cache instance.
    #[cfg(feature = "database-cache")]
    pub fn database(db: syathir_orm::DatabaseConnection) -> Self {
        let driver = crate::cache::drivers::DatabaseDriver::new(db);
        Self::new(Arc::new(driver))
    }

    /// Create a database-backed SQL cache instance directly from a [`syathir_orm::Db`] handle.
    #[cfg(feature = "database-cache")]
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::database(db.conn.clone())
    }

    /// Set a key prefix for this cache instance.
    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    /// Build a cache manager instance from a typed [`syathir_core::config::CacheConfig`].
    pub fn from_config(config: &syathir_core::config::CacheConfig) -> Result<Self> {
        let cache = match config.driver.to_ascii_lowercase().as_str() {
            #[cfg(feature = "redis-cache")]
            "redis" => {
                let url = config.redis_url.as_deref().ok_or_else(|| {
                    SyathirError::Config("Cache driver is set to redis but REDIS_URL is not configured".into())
                })?;
                Self::redis(url)?
            }
            #[cfg(not(feature = "redis-cache"))]
            "redis" => {
                return Err(SyathirError::Config(
                    "CACHE_DRIVER is set to 'redis', but the 'redis' / 'redis-driver' Cargo feature is not enabled on syathir / syathir-cache".into(),
                ));
            }
            _ => Self::memory(),
        };
        Ok(cache.with_prefix(&config.prefix))
    }

    /// Access the underlying storage driver.
    pub fn driver(&self) -> &Arc<dyn CacheDriver> {
        &self.driver
    }

    fn prefixed_key(&self, key: &str) -> String {
        if self.prefix.is_empty() {
            key.to_string()
        } else {
            format!("{}:{}", self.prefix, key)
        }
    }

    /// Retrieve a cached value deserialized into `T`.
    ///
    /// NOTE: `get()` only returns items that are strictly fresh (before expiration).
    /// For RFC 5861 Stale-While-Revalidate semantics that can serve stale values while revalidating,
    /// use [`Cache::flexible()`] instead.
    pub async fn get<T>(&self, key: &str) -> Result<Option<T>>
    where
        T: DeserializeOwned,
    {
        let full_key = self.prefixed_key(key);
        let raw = self.driver.get(&full_key).await?;
        match raw {
            Some(json) => {
                let entry: CacheEntry<T> = serde_json::from_str(&json).map_err(|e| {
                    SyathirError::Internal(format!("Cache deserialize failed: {e}"))
                })?;
                if !entry.is_fresh() {
                    Ok(None)
                } else {
                    Ok(Some(entry.value))
                }
            }
            None => Ok(None),
        }
    }

    /// Store a value with a strict TTL duration.
    pub async fn set<T>(&self, key: &str, value: &T, ttl: Duration) -> Result<()>
    where
        T: Serialize,
    {
        let full_key = self.prefixed_key(key);
        let entry = CacheEntry::new(value, ttl, Duration::from_secs(0));
        let json = serde_json::to_string(&entry)
            .map_err(|e| SyathirError::Internal(format!("Cache serialize failed: {e}")))?;
        self.driver.set(&full_key, &json, ttl).await
    }

    /// Alias for `set`.
    pub async fn put<T>(&self, key: &str, value: &T, ttl: Duration) -> Result<()>
    where
        T: Serialize,
    {
        self.set(key, value, ttl).await
    }

    /// Store a value for `secs` seconds (shorthand for `put(key, value, Duration::from_secs(secs))`).
    pub async fn put_secs<T>(&self, key: &str, value: &T, secs: u64) -> Result<()>
    where
        T: Serialize,
    {
        self.set(key, value, Duration::from_secs(secs)).await
    }

    /// Atomically retrieve and immediately delete a cached value (useful for one-time tokens / OTPs).
    pub async fn pull<T>(&self, key: &str) -> Result<Option<T>>
    where
        T: DeserializeOwned,
    {
        let full_key = self.prefixed_key(key);
        let Some(raw) = self.driver.pull(&full_key).await? else {
            return Ok(None);
        };
        let entry: CacheEntry<T> = serde_json::from_str(&raw)
            .map_err(|e| SyathirError::Internal(format!("Cache deserialize failed: {e}")))?;
        if entry.is_fresh() || entry.is_stale_allowed() {
            Ok(Some(entry.value))
        } else {
            Ok(None)
        }
    }

    /// Shorthand for `remember(key, Duration::from_secs(secs), fetcher)`.
    pub async fn remember_secs<T, F, Fut>(
        &self,
        key: &str,
        secs: u64,
        fetcher: F,
    ) -> Result<T>
    where
        T: Serialize + DeserializeOwned + Send + Sync + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        self.remember(key, Duration::from_secs(secs), fetcher).await
    }

    /// Check whether an item exists in the cache and has not expired.
    pub async fn has(&self, key: &str) -> bool {
        self.get::<serde_json::Value>(key).await.ok().flatten().is_some()
    }

    /// Store an item in the cache only if the key does not already exist (SETNX).
    /// Returns `true` if item was successfully stored, `false` otherwise.
    pub async fn add<T>(&self, key: &str, value: &T, ttl: Duration) -> Result<bool>
    where
        T: Serialize,
    {
        let full_key = self.prefixed_key(key);
        let entry = CacheEntry::new(value, ttl, Duration::from_secs(0));
        let json = serde_json::to_string(&entry)
            .map_err(|e| SyathirError::Internal(format!("Cache serialize failed: {e}")))?;
        self.driver.add(&full_key, &json, ttl).await
    }

    /// Atomically increment an integer counter in the cache.
    /// If the key does not exist or has expired, it is initialized to `delta` with `ttl`.
    pub async fn increment(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64> {
        let full_key = self.prefixed_key(key);
        self.driver.increment(&full_key, delta, ttl).await
    }

    /// Atomically decrement an integer counter in the cache.
    pub async fn decrement(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64> {
        let full_key = self.prefixed_key(key);
        self.driver.decrement(&full_key, delta, ttl).await
    }

    /// Obtain an atomic distributed lock instance.
    pub fn lock(&self, name: &str, ttl: Duration) -> Lock {
        let full_key = self.prefixed_key(&format!("lock:{name}"));
        Lock::new(self.driver.clone(), full_key, ttl, None)
    }

    /// Restore a distributed lock instance from an existing owner token.
    pub fn restore_lock(&self, name: &str, owner: &str, ttl: Duration) -> Lock {
        let full_key = self.prefixed_key(&format!("lock:{name}"));
        Lock::new(self.driver.clone(), full_key, ttl, Some(owner.to_string()))
    }

    /// Standard Cache-Aside: retrieve if present, otherwise execute `fetcher` and store.
    pub async fn remember<T, F, Fut>(&self, key: &str, ttl: Duration, fetcher: F) -> Result<T>
    where
        T: Serialize + DeserializeOwned + Send + Sync + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        let full_key = self.prefixed_key(key);

        // 1. Check existing
        if let Some(val) = self.get::<T>(key).await? {
            return Ok(val);
        }

        // 2. Cache miss -> run via SingleFlight to prevent stampede
        let driver = self.driver.clone();
        let fk = full_key.clone();
        let res_json = self
            .singleflight
            .execute(&full_key, move || async move {
                let val = fetcher().await?;
                let entry = CacheEntry::new(&val, ttl, Duration::from_secs(0));
                let json = serde_json::to_string(&entry)
                    .map_err(|e| SyathirError::Internal(format!("Cache serialize error: {e}")))?;
                driver.set(&fk, &json, ttl).await?;
                Ok(json)
            })
            .await?;

        let entry: CacheEntry<T> = serde_json::from_str(&res_json)
            .map_err(|e| SyathirError::Internal(format!("Cache deserialize error: {e}")))?;
        Ok(entry.value)
    }

    /// **Generic Stale-While-Revalidate (SWR) Cache.**
    ///
    /// - **Fresh Window (`window[0]`)**: Returns immediately from cache (<0.1ms).
    /// - **Stale Grace Window (`window[1]`)**: Returns stale data immediately to the caller,
    ///   while asynchronously spawning a background task to refresh the cache without latency.
    /// - **Expired / Miss**: Executes fetcher, caches, and returns.
    ///
    /// Features SingleFlight anti-stampede deduplication.
    pub async fn flexible<T, F, Fut>(
        &self,
        key: &str,
        window: [Duration; 2],
        fetcher: F,
    ) -> Result<T>
    where
        T: Serialize + DeserializeOwned + Clone + Send + Sync + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        let [fresh_ttl, stale_grace] = window;
        let total_ttl = fresh_ttl + stale_grace;
        let full_key = self.prefixed_key(key);

        // 1. Check existing entry
        if let Some(json) = self.driver.get(&full_key).await? {
            if let Ok(entry) = serde_json::from_str::<CacheEntry<T>>(&json) {
                if entry.is_fresh() {
                    // Fresh hit — return instantly
                    return Ok(entry.value);
                }

                if entry.is_stale_allowed() {
                    // Stale hit — return immediately, refresh in background!
                    let stale_val = entry.value.clone();
                    let driver = self.driver.clone();
                    let sf = self.singleflight.clone();
                    let fk = full_key.clone();

                    tokio::spawn(async move {
                        let fk_target = fk.clone();
                        let _ = sf
                            .execute(&fk, move || async move {
                                match fetcher().await {
                                    Ok(fresh) => {
                                        let new_entry =
                                            CacheEntry::new(&fresh, fresh_ttl, stale_grace);
                                        let new_json =
                                            serde_json::to_string(&new_entry).map_err(|e| {
                                                SyathirError::Internal(format!(
                                                    "Cache serialize error: {e}"
                                                ))
                                            })?;
                                        if let Err(err) =
                                            driver.set(&fk_target, &new_json, total_ttl).await
                                        {
                                            warn!("SWR background cache write failed for '{fk_target}': {err}");
                                        }
                                        Ok(new_json)
                                    }
                                    Err(err) => {
                                        warn!("SWR background revalidation failed for '{fk_target}': {err}");
                                        Err(err)
                                    }
                                }
                            })
                            .await;
                    });

                    return Ok(stale_val);
                }
            }
        }

        // 2. Cache miss or completely expired — execute fetcher via SingleFlight
        let driver = self.driver.clone();
        let fk = full_key.clone();
        let res_json = self
            .singleflight
            .execute(&full_key, move || async move {
                let fresh = fetcher().await?;
                let entry = CacheEntry::new(&fresh, fresh_ttl, stale_grace);
                let json = serde_json::to_string(&entry)
                    .map_err(|e| SyathirError::Internal(format!("Cache serialize error: {e}")))?;
                driver.set(&fk, &json, total_ttl).await?;
                Ok(json)
            })
            .await?;

        let entry: CacheEntry<T> = serde_json::from_str(&res_json)
            .map_err(|e| SyathirError::Internal(format!("Cache deserialize error: {e}")))?;
        Ok(entry.value)
    }

    /// Delete a key from the cache.
    pub async fn forget(&self, key: &str) -> Result<bool> {
        let full_key = self.prefixed_key(key);
        self.driver.delete(&full_key).await
    }

    /// Clear all keys belonging to this cache view.
    ///
    /// When called on a scoped/tenant cache (e.g. `cache.for_tenant("acme").flush()`),
    /// only keys under that tenant's prefix are removed.
    pub async fn flush(&self) -> Result<()> {
        if self.prefix.is_empty() {
            self.driver.flush().await
        } else {
            self.driver.flush_prefix(&format!("{}:", self.prefix)).await
        }
    }

    /// Create a tenant-isolated cache view (`tenant:<tenant_id>` prefix).
    ///
    /// Prevents cross-tenant cache key collisions automatically.
    pub fn for_tenant(&self, tenant_id: impl AsRef<str>) -> Self {
        self.with_scope("tenant", tenant_id.as_ref())
    }

    /// Create a scoped cache view (e.g. for multi-tenant isolation `cache.with_scope("tenant", "acme")`).
    pub fn with_scope(&self, scope_name: &str, scope_id: &str) -> Self {
        let sub_prefix = format!("{}:{}", scope_name, scope_id);
        let prefix = if self.prefix.is_empty() {
            sub_prefix
        } else {
            format!("{}:{}", self.prefix, sub_prefix)
        };

        Self {
            driver: self.driver.clone(),
            singleflight: self.singleflight.clone(),
            prefix,
        }
    }

    /// Create a tagged cache view for a set of tags (`cache.tags(&["orders", "catalog"])`).
    pub fn tags(&self, tags: &[&str]) -> crate::cache::tagged::TaggedCache {
        crate::cache::tagged::TaggedCache::new(
            self.driver.clone(),
            self.singleflight.clone(),
            self.prefix.clone(),
            tags.iter().map(|s| s.to_string()).collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn get_only_returns_strictly_fresh_entries_and_swr_does_not_collide_with_remember() {
        let cache = Cache::memory();

        // Populate a flexible entry with 20ms fresh window and 5s stale grace
        let v1: String = cache
            .flexible(
                "item",
                [Duration::from_millis(20), Duration::from_secs(5)],
                || async { Ok("v1".to_string()) },
            )
            .await
            .unwrap();
        assert_eq!(v1, "v1");

        // Wait for fresh window to expire into stale grace window
        tokio::time::sleep(Duration::from_millis(40)).await;

        // `get()` must return None when entry is stale (not strictly fresh)
        let strict_get: Option<String> = cache.get("item").await.unwrap();
        assert_eq!(strict_get, None);

        // Trigger stale hit via `flexible()` (spawns background SWR with slow fetcher)
        let stale_hit: String = cache
            .flexible(
                "item",
                [Duration::from_secs(5), Duration::from_secs(5)],
                || async {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    Ok("v2".to_string())
                },
            )
            .await
            .unwrap();
        assert_eq!(stale_hit, "v1");

        // Concurrent `remember()` while SWR background task is in-flight must NOT crash with EOF
        let remembered: String = cache
            .remember("item", Duration::from_secs(5), || async {
                Ok("v_remember".to_string())
            })
            .await
            .unwrap();
        assert!(!remembered.is_empty());
    }

    #[tokio::test]
    async fn test_for_tenant_pull_and_secs_shorthands() {
        let cache = Cache::memory();
        let acme = cache.for_tenant("acme");
        let globex = cache.for_tenant("globex");

        acme.put_secs("otp", &"123456".to_string(), 60).await.unwrap();
        assert_eq!(globex.get::<String>("otp").await.unwrap(), None);

        // pull returns once and deletes
        assert_eq!(acme.pull::<String>("otp").await.unwrap(), Some("123456".to_string()));
        assert_eq!(acme.get::<String>("otp").await.unwrap(), None);

        let val = acme
            .remember_secs("cfg", 60, || async { Ok("cached-value".to_string()) })
            .await
            .unwrap();
        assert_eq!(val, "cached-value");
    }
}

