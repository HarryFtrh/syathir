use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::Serialize;
use syathir_core::{Result, SyathirError};

use crate::cache::driver::CacheDriver;
use crate::cache::entry::CacheEntry;
use crate::cache::singleflight::SingleFlight;

fn tag_version_ttl() -> Duration {
    Duration::from_secs(
        syathir_core::env_parse("CACHE_TAG_VERSION_TTL_SECS", 365 * 86_400).unwrap_or(365 * 86_400),
    )
}

/// `TaggedCache` type for tagged.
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

        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let initial_ver = now_ms.to_string();
        let ttl = tag_version_ttl();
        if self.driver.add(&v_key, &initial_ver, ttl).await? {
            return Ok(initial_ver);
        }

        if let Some(existing_ver) = self.driver.get(&v_key).await? {
            return Ok(existing_ver);
        }

        self.driver.set(&v_key, &initial_ver, ttl).await?;
        Ok(initial_ver)
    }

    async fn build_composite_key(&self, key: &str) -> Result<String> {
        let v_keys: Vec<String> = self.tags.iter().map(|t| self.tag_version_key(t)).collect();
        let fetched = self.driver.get_many(&v_keys).await?;
        let mut segments = Vec::with_capacity(self.tags.len());
        for (tag, maybe_ver) in self.tags.iter().zip(fetched) {
            let ver = match maybe_ver {
                Some(v) => v,
                None => self.get_or_create_tag_version(tag).await?,
            };
            segments.push(format!("{tag}:{ver}"));
        }

        let tags_part = segments.join(":");
        if self.prefix.is_empty() {
            Ok(format!("tags:{tags_part}:{key}"))
        } else {
            Ok(format!("{}:tags:{tags_part}:{key}", self.prefix))
        }
    }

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

    pub async fn remember<T, F, Fut>(&self, key: &str, ttl: Duration, fetcher: F) -> Result<T>
    where
        T: Serialize + DeserializeOwned + Send + Sync + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        let full_key = self.build_composite_key(key).await?;

        if let Some(json) = self.driver.get(&full_key).await? {
            let entry: CacheEntry<T> = serde_json::from_str(&json)
                .map_err(|e| SyathirError::Internal(format!("Cache deserialize failed: {e}")))?;
            if entry.is_fresh() {
                return Ok(entry.value);
            }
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
        let full_key = self.build_composite_key(key).await?;
        crate::cache::manager::flexible_with_key(
            &self.driver,
            &self.singleflight,
            full_key,
            window,
            fetcher,
        )
        .await
    }

    pub async fn forget(&self, key: &str) -> Result<bool> {
        let full_key = self.build_composite_key(key).await?;
        self.driver.delete(&full_key).await
    }

    pub async fn flush(&self) -> Result<()> {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();

        let ttl = tag_version_ttl();
        let entries: Vec<(String, String)> = self
            .tags
            .iter()
            .map(|tag| {
                let v_key = self.tag_version_key(tag);
                let nonce = uuid::Uuid::new_v4().simple().to_string();
                let new_ver = format!("{now_ms}_{}", &nonce[..12]);
                (v_key, new_ver)
            })
            .collect();
        self.driver.set_many(&entries, ttl).await
    }
}
