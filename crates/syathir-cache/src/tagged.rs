//! Tagged caching with O(1) tag-versioning invalidation.
//!
//! Allows grouping cached items under one or more tags. Invalidation by tag
//! operates in O(1) constant time without scanning keys in memory or Redis.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::Serialize;
use syathir_core::{Result, SyathirError};
use tracing::warn;

use crate::driver::CacheDriver;
use crate::entry::CacheEntry;
use crate::singleflight::SingleFlight;

const TAG_VERSION_TTL: Duration = Duration::from_secs(365 * 86_400);

/// Scoped cache interface restricted to a set of tags.
#[derive(Clone)]
pub struct TaggedCache {
    driver: Arc<dyn CacheDriver>,
    singleflight: SingleFlight,
    prefix: String,
    tags: Vec<String>,
}

impl TaggedCache {
    pub(crate) fn new(
        driver: Arc<dyn CacheDriver>,
        singleflight: SingleFlight,
        prefix: String,
        mut tags: Vec<String>,
    ) -> Self {
        tags.sort();
        tags.dedup();
        Self {
            driver,
            singleflight,
            prefix,
            tags,
        }
    }

    fn tag_version_key(&self, tag: &str) -> String {
        if self.prefix.is_empty() {
            format!("tag:version:{tag}")
        } else {
            format!("{}:tag:version:{tag}", self.prefix)
        }
    }

    async fn get_or_create_tag_version(&self, tag: &str) -> Result<String> {
        let v_key = self.tag_version_key(tag);
        if let Some(ver) = self.driver.get(&v_key).await? {
            return Ok(ver);
        }

        // Initialize version to current timestamp in millis via atomic SETNX (add)
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let initial_ver = now_ms.to_string();
        if self.driver.add(&v_key, &initial_ver, TAG_VERSION_TTL).await? {
            return Ok(initial_ver);
        }

        if let Some(existing_ver) = self.driver.get(&v_key).await? {
            return Ok(existing_ver);
        }

        self.driver.set(&v_key, &initial_ver, TAG_VERSION_TTL).await?;
        Ok(initial_ver)
    }

    async fn build_composite_key(&self, key: &str) -> Result<String> {
        let mut segments = Vec::with_capacity(self.tags.len());
        for tag in &self.tags {
            let ver = self.get_or_create_tag_version(tag).await?;
            segments.push(format!("{tag}:{ver}"));
        }

        let tags_part = segments.join(":");
        if self.prefix.is_empty() {
            Ok(format!("tags:{tags_part}:{key}"))
        } else {
            Ok(format!("{}:tags:{tags_part}:{key}", self.prefix))
        }
    }

    /// Retrieve a tagged cached value deserialized into `T`.
    pub async fn get<T>(&self, key: &str) -> Result<Option<T>>
    where
        T: DeserializeOwned,
    {
        let full_key = self.build_composite_key(key).await?;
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

    /// Store a tagged value with a strict TTL duration.
    pub async fn set<T>(&self, key: &str, value: &T, ttl: Duration) -> Result<()>
    where
        T: Serialize,
    {
        let full_key = self.build_composite_key(key).await?;
        let entry = CacheEntry::new(value, ttl, Duration::from_secs(0));
        let json = serde_json::to_string(&entry)
            .map_err(|e| SyathirError::Internal(format!("Cache serialize failed: {e}")))?;
        self.driver.set(&full_key, &json, ttl).await
    }

    /// Retrieve if present, otherwise execute `fetcher` and store.
    pub async fn remember<T, F, Fut>(&self, key: &str, ttl: Duration, fetcher: F) -> Result<T>
    where
        T: Serialize + DeserializeOwned + Send + Sync + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        let full_key = self.build_composite_key(key).await?;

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

    /// Stale-While-Revalidate (SWR) cache for tagged items.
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
        let full_key = self.build_composite_key(key).await?;

        // 1. Check existing entry
        if let Some(json) = self.driver.get(&full_key).await? {
            if let Ok(entry) = serde_json::from_str::<CacheEntry<T>>(&json) {
                if entry.is_fresh() {
                    return Ok(entry.value);
                }

                if entry.is_stale_allowed() {
                    let stale_val = entry.value.clone();
                    let driver = self.driver.clone();
                    let sf = self.singleflight.clone();
                    let fk = full_key.clone();

                    tokio::spawn(async move {
                        let fk_target = fk.clone();
                        let swr_key = format!("swr:{fk}");
                        let _ = sf
                            .execute(&swr_key, move || async move {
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

        // 2. Cache miss or completely expired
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

    /// Delete a single tagged key.
    pub async fn forget(&self, key: &str) -> Result<bool> {
        let full_key = self.build_composite_key(key).await?;
        self.driver.delete(&full_key).await
    }

    /// Invalidate ALL items under these tags in O(1) time by bumping the tag versions.
    pub async fn flush(&self) -> Result<()> {
        static FLUSH_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();

        for (i, tag) in self.tags.iter().enumerate() {
            let v_key = self.tag_version_key(tag);
            let counter = FLUSH_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let new_ver = format!("{now_ms}_{counter}_{i}");
            self.driver.set(&v_key, &new_ver, TAG_VERSION_TTL).await?;
        }
        Ok(())
    }
}
