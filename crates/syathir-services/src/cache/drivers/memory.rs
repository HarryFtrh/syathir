use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use syathir_core::Result;

use crate::cache::driver::CacheDriver;

const DEFAULT_MAX_MEMORY_CACHE_ENTRIES: usize = 10_000;
const PRUNE_COOLDOWN: Duration = Duration::from_secs(5);
const DEFAULT_MAX_MEMORY_CACHE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct MemoryCacheState {
    entries: HashMap<String, (String, Instant)>,
    total_bytes: usize,
    last_prune: Option<Instant>,
}

impl MemoryCacheState {
    fn entry_bytes(key: &str, val: &str) -> usize {
        key.len().saturating_add(val.len())
    }

    fn insert_entry(&mut self, key: String, val: String, expires_at: Instant) {
        let added = Self::entry_bytes(&key, &val);
        if let Some((old_val, _)) = self.entries.insert(key.clone(), (val, expires_at)) {
            self.total_bytes = self
                .total_bytes
                .saturating_sub(Self::entry_bytes(&key, &old_val));
        }
        self.total_bytes = self.total_bytes.saturating_add(added);
    }

    fn remove_entry(&mut self, key: &str) -> Option<(String, Instant)> {
        let removed = self.entries.remove(key)?;
        self.total_bytes = self
            .total_bytes
            .saturating_sub(Self::entry_bytes(key, &removed.0));
        Some(removed)
    }

    fn prune_expired(&mut self, now: Instant) {
        let mut removed_bytes = 0usize;
        self.entries.retain(|k, (v, exp)| {
            if now < *exp {
                true
            } else {
                removed_bytes = removed_bytes.saturating_add(Self::entry_bytes(k, v));
                false
            }
        });
        self.total_bytes = self.total_bytes.saturating_sub(removed_bytes);
        self.last_prune = Some(now);
    }

    fn enforce_bounds(
        &mut self,
        now: Instant,
        max_entries: usize,
        max_bytes: usize,
        incoming_bytes: usize,
    ) {
        let prune_threshold = (max_entries / 2).max(1);
        let cooldown_elapsed = self
            .last_prune
            .is_none_or(|t| now.saturating_duration_since(t) >= PRUNE_COOLDOWN);
        let over_entries = self.entries.len() >= max_entries;
        let over_bytes = self.total_bytes.saturating_add(incoming_bytes) > max_bytes;

        if over_entries || over_bytes || (self.entries.len() > prune_threshold && cooldown_elapsed)
        {
            self.prune_expired(now);
        }

        if self.entries.len() >= max_entries
            || self.total_bytes.saturating_add(incoming_bytes) > max_bytes
        {
            let mut by_exp: Vec<(String, Instant)> = self
                .entries
                .iter()
                .map(|(k, (_, exp))| (k.clone(), *exp))
                .collect();
            by_exp.sort_unstable_by_key(|(_, exp)| *exp);

            let min_evict = if self.entries.len() >= max_entries {
                (max_entries / 10).max(1)
            } else {
                0
            };
            let mut evicted = 0usize;
            for (k, _) in by_exp {
                let still_over_entries = self.entries.len() >= max_entries || evicted < min_evict;
                let still_over_bytes = self.total_bytes.saturating_add(incoming_bytes) > max_bytes;
                if !still_over_entries && !still_over_bytes {
                    break;
                }
                if self.remove_entry(&k).is_some() {
                    evicted += 1;
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct MemoryDriver {
    store: Arc<RwLock<MemoryCacheState>>,
    max_entries: usize,
    max_bytes: usize,
}

impl Default for MemoryDriver {
    fn default() -> Self {
        let max_entries =
            syathir_core::env_parse("CACHE_MEMORY_MAX_ENTRIES", DEFAULT_MAX_MEMORY_CACHE_ENTRIES)
                .unwrap_or(DEFAULT_MAX_MEMORY_CACHE_ENTRIES)
                .max(16);
        let max_bytes =
            syathir_core::env_parse("CACHE_MEMORY_MAX_BYTES", DEFAULT_MAX_MEMORY_CACHE_BYTES)
                .unwrap_or(DEFAULT_MAX_MEMORY_CACHE_BYTES)
                .max(1024);
        Self {
            store: Arc::new(RwLock::new(MemoryCacheState::default())),
            max_entries,
            max_bytes,
        }
    }
}

impl MemoryDriver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries.max(16);
        self
    }

    pub fn with_max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes.max(1024);
        self
    }

    pub fn total_bytes(&self) -> usize {
        self.store
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .total_bytes
    }
}

#[async_trait]
impl CacheDriver for MemoryDriver {
    fn name(&self) -> &'static str {
        "memory"
    }

    async fn get(&self, key: &str) -> Result<Option<String>> {
        let store = self.store.read().unwrap_or_else(|e| e.into_inner());
        if let Some((val, expires_at)) = store.entries.get(key) {
            if Instant::now() < *expires_at {
                return Ok(Some(val.clone()));
            }
        }
        Ok(None)
    }

    async fn set(&self, key: &str, value: &str, ttl: Duration) -> Result<()> {
        let now = Instant::now();
        let expires_at = now.checked_add(ttl).unwrap_or_else(|| {
            now.checked_add(Duration::from_secs(315_360_000))
                .unwrap_or(now)
        });
        let incoming = MemoryCacheState::entry_bytes(key, value);
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        if incoming > self.max_bytes {
            store.remove_entry(key);
            return Err(syathir_core::SyathirError::Validation(format!(
                "Cache entry for '{key}' ({incoming} bytes) exceeds max_bytes ({})",
                self.max_bytes
            )));
        }
        store.enforce_bounds(now, self.max_entries, self.max_bytes, incoming);
        store.insert_entry(key.to_string(), value.to_string(), expires_at);
        Ok(())
    }

    async fn add(&self, key: &str, value: &str, ttl: Duration) -> Result<bool> {
        let now = Instant::now();
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        if let Some((_, expires_at)) = store.entries.get(key) {
            if now < *expires_at {
                return Ok(false);
            }
        }
        let incoming = MemoryCacheState::entry_bytes(key, value);
        if incoming > self.max_bytes {
            store.remove_entry(key);
            return Ok(false);
        }
        store.enforce_bounds(now, self.max_entries, self.max_bytes, incoming);
        let expires_at = now.checked_add(ttl).unwrap_or_else(|| {
            now.checked_add(Duration::from_secs(315_360_000))
                .unwrap_or(now)
        });
        store.insert_entry(key.to_string(), value.to_string(), expires_at);
        Ok(true)
    }

    async fn delete(&self, key: &str) -> Result<bool> {
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        Ok(store.remove_entry(key).is_some())
    }

    async fn pull(&self, key: &str) -> Result<Option<String>> {
        let now = Instant::now();
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        match store.remove_entry(key) {
            Some((val, expires_at)) if now < expires_at => Ok(Some(val)),
            _ => Ok(None),
        }
    }

    async fn release_lock(&self, key: &str, owner: &str) -> Result<bool> {
        let now = Instant::now();
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        let matches_owner = store
            .entries
            .get(key)
            .is_some_and(|(current_owner, expires_at)| now < *expires_at && current_owner == owner);
        if matches_owner {
            store.remove_entry(key);
            return Ok(true);
        }
        Ok(false)
    }

    async fn extend_lock(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let now = Instant::now();
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        if let Some((current_owner, expires_at)) = store.entries.get_mut(key) {
            if now < *expires_at && current_owner == owner {
                *expires_at = now.checked_add(ttl).unwrap_or_else(|| {
                    now.checked_add(Duration::from_secs(315_360_000))
                        .unwrap_or(now)
                });
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn flush(&self) -> Result<()> {
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        store.entries.clear();
        store.total_bytes = 0;
        Ok(())
    }

    async fn flush_prefix(&self, prefix: &str) -> Result<()> {
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        let mut removed_bytes = 0usize;
        store.entries.retain(|k, (v, _)| {
            if !k.starts_with(prefix) {
                true
            } else {
                removed_bytes = removed_bytes.saturating_add(MemoryCacheState::entry_bytes(k, v));
                false
            }
        });
        store.total_bytes = store.total_bytes.saturating_sub(removed_bytes);
        Ok(())
    }

    async fn increment(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64> {
        let now = Instant::now();
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        let current_val = store
            .entries
            .get(key)
            .filter(|(_, exp)| now < *exp)
            .and_then(|(s, _)| s.parse::<i64>().ok())
            .unwrap_or(0);
        let new_val = current_val.saturating_add(delta);
        let new_str = new_val.to_string();
        let incoming = MemoryCacheState::entry_bytes(key, &new_str);
        if !store.entries.contains_key(key) {
            store.enforce_bounds(now, self.max_entries, self.max_bytes, incoming);
        }
        let expires_at = now.checked_add(ttl).unwrap_or_else(|| {
            now.checked_add(Duration::from_secs(315_360_000))
                .unwrap_or(now)
        });
        store.insert_entry(key.to_string(), new_str, expires_at);
        Ok(new_val)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn memory_driver_enforces_byte_budget_and_evicts_oldest() {
        let driver = MemoryDriver::new().with_max_bytes(1024);
        let payload = "x".repeat(400);
        driver
            .set("k1", &payload, Duration::from_secs(10))
            .await
            .unwrap();
        driver
            .set("k2", &payload, Duration::from_secs(20))
            .await
            .unwrap();
        driver
            .set("k3", &payload, Duration::from_secs(30))
            .await
            .unwrap();
        assert!(driver.total_bytes() <= 1024);
        assert!(driver.get("k1").await.unwrap().is_none());
        assert!(driver.get("k3").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn memory_driver_oversized_entry_preserves_existing_keys() {
        let driver = MemoryDriver::new().with_max_bytes(1024);
        driver
            .set("keep", "alive", Duration::from_secs(60))
            .await
            .unwrap();
        driver
            .set("replace_me", "old", Duration::from_secs(60))
            .await
            .unwrap();

        let huge = "z".repeat(2048);
        assert!(driver
            .set("replace_me", &huge, Duration::from_secs(60))
            .await
            .is_err());
        assert_eq!(driver.get("keep").await.unwrap().as_deref(), Some("alive"));
        assert!(driver.get("replace_me").await.unwrap().is_none());

        let added = driver
            .add("too_big", &huge, Duration::from_secs(60))
            .await
            .unwrap();
        assert!(!added);
        assert_eq!(driver.get("keep").await.unwrap().as_deref(), Some("alive"));
    }
}
