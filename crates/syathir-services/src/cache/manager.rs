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

/// `Cache` type for manager.
#[derive(Clone)]
pub struct Cache {
    driver: Arc<dyn CacheDriver>,
    singleflight: SingleFlight,
    prefix: String,
    default_ttl: Duration,
}

impl Cache {
    pub fn new(driver: Arc<dyn CacheDriver>) -> Self {
        Self {
            driver,
            singleflight: SingleFlight::new(),
            prefix: String::new(),
            default_ttl: Duration::from_secs(syathir_core::config::DEFAULT_CACHE_TTL_SECS),
        }
    }

    pub fn memory() -> Self {
        Self::new(Arc::new(MemoryDriver::new()))
    }

    pub fn fake() -> crate::cache::fake::CacheFake {
        crate::cache::fake::CacheFake::new()
    }

    #[cfg(feature = "redis-cache")]
    pub fn redis(url: &str) -> Result<Self> {
        let driver = RedisDriver::connect(url)?.with_prefix("");
        Ok(Self::new(Arc::new(driver)).with_prefix("syathir:cache"))
    }

    #[cfg(feature = "database-cache")]
    pub fn database(db: syathir_orm::DatabaseConnection) -> Self {
        let driver = crate::cache::drivers::DatabaseDriver::new(db);
        Self::new(Arc::new(driver))
    }

    #[cfg(feature = "database-cache")]
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::database(db.conn.clone())
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    pub fn with_default_ttl(mut self, ttl: Duration) -> Self {
        self.default_ttl = ttl.max(Duration::from_secs(1));
        self
    }

    pub fn default_ttl(&self) -> Duration {
        self.default_ttl
    }

    pub fn from_config(config: &syathir_core::config::CacheConfig) -> Result<Self> {
        let cache = match config.driver.to_ascii_lowercase().as_str() {
            #[cfg(feature = "redis-cache")]
            "redis" => {
                let url = config.redis_url.as_deref().ok_or_else(|| {
                    SyathirError::Config(
                        "Cache driver is set to redis but REDIS_URL is not configured".into(),
                    )
                })?;
                let driver = RedisDriver::connect(url)?.with_prefix("");
                Self::new(Arc::new(driver))
            }
            #[cfg(not(feature = "redis-cache"))]
            "redis" => {
                return Err(SyathirError::Config(
                    "CACHE_DRIVER is set to 'redis', but the 'redis' / 'redis-driver' Cargo feature is not enabled on syathir / syathir-cache".into(),
                ));
            }
            "database" => {
                return Err(SyathirError::Config(
                    "CACHE_DRIVER is set to 'database'; construct Cache::from_db(&db) or pass Db to boot".into(),
                ));
            }
            _ => Self::memory(),
        };
        Ok(cache
            .with_prefix(&config.prefix)
            .with_default_ttl(Duration::from_secs(config.default_ttl_secs.max(1))))
    }

    pub fn driver(&self) -> &Arc<dyn CacheDriver> {
        &self.driver
    }

    pub(crate) fn prefixed_key(&self, key: &str) -> String {
        if self.prefix.is_empty() {
            key.to_string()
        } else {
            format!("{}:{}", self.prefix, key)
        }
    }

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

    pub async fn put<T>(&self, key: &str, value: &T, ttl: Duration) -> Result<()>
    where
        T: Serialize,
    {
        self.set(key, value, ttl).await
    }

    pub async fn put_secs<T>(&self, key: &str, value: &T, secs: u64) -> Result<()>
    where
        T: Serialize,
    {
        self.set(key, value, Duration::from_secs(secs)).await
    }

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
        if entry.is_fresh() {
            Ok(Some(entry.value))
        } else {
            Ok(None)
        }
    }

    pub async fn remember_secs<T, F, Fut>(&self, key: &str, secs: u64, fetcher: F) -> Result<T>
    where
        T: Serialize + DeserializeOwned + Send + Sync + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        self.remember(key, Duration::from_secs(secs), fetcher).await
    }

    pub async fn has(&self, key: &str) -> bool {
        self.get::<serde_json::Value>(key)
            .await
            .ok()
            .flatten()
            .is_some()
    }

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

    pub async fn increment(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64> {
        let full_key = self.prefixed_key(key);
        self.driver.increment(&full_key, delta, ttl).await
    }

    pub async fn decrement(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64> {
        let full_key = self.prefixed_key(key);
        self.driver.decrement(&full_key, delta, ttl).await
    }

    pub fn lock(&self, name: &str, ttl: Duration) -> Lock {
        let full_key = self.prefixed_key(&format!("lock:{name}"));
        Lock::new(self.driver.clone(), full_key, ttl, None)
    }

    pub fn restore_lock(&self, name: &str, owner: &str, ttl: Duration) -> Lock {
        let full_key = self.prefixed_key(&format!("lock:{name}"));
        Lock::new(self.driver.clone(), full_key, ttl, Some(owner.to_string()))
    }

    pub async fn remember<T, F, Fut>(&self, key: &str, ttl: Duration, fetcher: F) -> Result<T>
    where
        T: Serialize + DeserializeOwned + Send + Sync + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        let full_key = self.prefixed_key(key);

        if let Some(val) = self.get::<T>(key).await? {
            return Ok(val);
        }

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
        let full_key = self.prefixed_key(key);
        flexible_with_key(&self.driver, &self.singleflight, full_key, window, fetcher).await
    }

    pub async fn forget(&self, key: &str) -> Result<bool> {
        let full_key = self.prefixed_key(key);
        self.driver.delete(&full_key).await
    }

    pub async fn flush(&self) -> Result<()> {
        if self.prefix.is_empty() {
            self.driver.flush().await
        } else {
            self.driver.flush_prefix(&format!("{}:", self.prefix)).await
        }
    }

    pub fn for_tenant(&self, tenant_id: impl AsRef<str>) -> Self {
        self.with_scope("tenant", tenant_id.as_ref())
    }

    pub fn with_scope(&self, scope_name: &str, scope_id: &str) -> Self {
        let esc_name = scope_name.replace('%', "%25").replace(':', "%3A");
        let esc_id = scope_id.replace('%', "%25").replace(':', "%3A");
        let sub_prefix = format!("{esc_name}:{esc_id}");
        let prefix = if self.prefix.is_empty() {
            sub_prefix
        } else {
            format!("{}:{}", self.prefix, sub_prefix)
        };

        Self {
            driver: self.driver.clone(),
            singleflight: self.singleflight.clone(),
            prefix,
            default_ttl: self.default_ttl,
        }
    }

    pub fn tags(&self, tags: &[&str]) -> crate::cache::tagged::TaggedCache {
        crate::cache::tagged::TaggedCache::new(
            self.driver.clone(),
            self.singleflight.clone(),
            self.prefix.clone(),
            tags.iter().map(std::string::ToString::to_string).collect(),
        )
    }
}

pub(crate) async fn flexible_with_key<T, F, Fut>(
    driver: &Arc<dyn CacheDriver>,
    singleflight: &SingleFlight,
    full_key: String,
    window: [Duration; 2],
    fetcher: F,
) -> Result<T>
where
    T: Serialize + DeserializeOwned + Clone + Send + Sync + 'static,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = Result<T>> + Send + 'static,
{
    let [fresh_ttl, stale_grace] = window;
    let total_ttl = fresh_ttl.saturating_add(stale_grace);

    if let Some(json) = driver.get(&full_key).await? {
        if let Ok(entry) = serde_json::from_str::<CacheEntry<T>>(&json) {
            if entry.is_fresh() {
                return Ok(entry.value);
            }

            if entry.is_stale_allowed() {
                static SWR_SEMAPHORE: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> =
                    std::sync::OnceLock::new();
                let sem = SWR_SEMAPHORE.get_or_init(|| {
                    let cap = syathir_core::env_parse("CACHE_SWR_MAX_CONCURRENCY", 256usize)
                        .unwrap_or(256)
                        .max(1);
                    Arc::new(tokio::sync::Semaphore::new(cap))
                });
                let stale_val = entry.value.clone();
                if let Ok(permit) = sem.clone().try_acquire_owned() {
                    let driver = driver.clone();
                    let sf = singleflight.clone();
                    let fk = full_key.clone();

                    tokio::spawn(async move {
                        let _permit = permit;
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
                } else {
                    warn!(
                        key = %full_key,
                        "SWR background refresh skipped: CACHE_SWR_MAX_CONCURRENCY limit reached"
                    );
                }

                return Ok(stale_val);
            }
        }
    }

    let driver = driver.clone();
    let fk = full_key.clone();
    let res_json = singleflight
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn get_only_returns_strictly_fresh_entries_and_swr_does_not_collide_with_remember() {
        let cache = Cache::memory();

        let v1: String = cache
            .flexible(
                "item",
                [Duration::from_millis(20), Duration::from_secs(5)],
                || async { Ok("v1".to_string()) },
            )
            .await
            .unwrap();
        assert_eq!(v1, "v1");

        tokio::time::sleep(Duration::from_millis(40)).await;

        let strict_get: Option<String> = cache.get("item").await.unwrap();
        assert_eq!(strict_get, None);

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

        acme.put_secs("otp", &"123456".to_string(), 60)
            .await
            .unwrap();
        assert_eq!(globex.get::<String>("otp").await.unwrap(), None);

        assert_eq!(
            acme.pull::<String>("otp").await.unwrap(),
            Some("123456".to_string())
        );
        assert_eq!(acme.get::<String>("otp").await.unwrap(), None);

        let val = acme
            .remember_secs("cfg", 60, || async { Ok("cached-value".to_string()) })
            .await
            .unwrap();
        assert_eq!(val, "cached-value");
    }
}
