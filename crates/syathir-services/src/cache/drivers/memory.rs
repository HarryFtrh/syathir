use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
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
    entries: HashMap<String, (String, Instant, u64)>,
    expiry_heap: BinaryHeap<Reverse<(Instant, u64, String)>>,
    next_gen: u64,
    total_bytes: usize,
    last_prune: Option<Instant>,
}

impl MemoryCacheState {
    fn entry_bytes(key: &str, val: &str) -> usize {
        key.len().saturating_add(val.len())
    }

    fn insert_entry(&mut self, key: String, val: String, expires_at: Instant) {
        let added = Self::entry_bytes(&key, &val);
        self.next_gen = self.next_gen.wrapping_add(1);
        let gen = self.next_gen;
        if let Some((old_val, _, _)) = self.entries.insert(key.clone(), (val, expires_at, gen)) {
            self.total_bytes = self
                .total_bytes
                .saturating_sub(Self::entry_bytes(&key, &old_val));
        }
        self.total_bytes = self.total_bytes.saturating_add(added);
        self.expiry_heap.push(Reverse((expires_at, gen, key)));
        self.compact_heap_if_bloated();
    }

    fn remove_entry(&mut self, key: &str) -> Option<(String, Instant)> {
        let (val, exp, _) = self.entries.remove(key)?;
        self.total_bytes = self
            .total_bytes
            .saturating_sub(Self::entry_bytes(key, &val));
        self.compact_heap_if_bloated();
        Some((val, exp))
    }

    fn compact_heap_if_bloated(&mut self) {
        if self.expiry_heap.len() > self.entries.len().saturating_mul(2).saturating_add(64) {
            self.expiry_heap.clear();
            for (k, (_, exp, g)) in &self.entries {
                self.expiry_heap.push(Reverse((*exp, *g, k.clone())));
            }
        }
    }

    fn prune_expired_from_heap(&mut self, now: Instant) {
        while let Some(Reverse((exp, gen, _))) = self.expiry_heap.peek() {
            if now < *exp {
                break;
            }
            let gen = *gen;
            let Some(Reverse((_, _, key))) = self.expiry_heap.pop() else {
                break;
            };
            let is_live_gen = self.entries.get(&key).is_some_and(|(_, _, g)| *g == gen);
            if is_live_gen {
                let _ = self.remove_entry(&key);
            }
        }
        self.compact_heap_if_bloated();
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
            self.prune_expired_from_heap(now);
        }

        if self.entries.len() >= max_entries
            || self.total_bytes.saturating_add(incoming_bytes) > max_bytes
        {
            let min_evict = if self.entries.len() >= max_entries {
                (max_entries / 10).max(1)
            } else {
                0
            };
            let mut evicted = 0usize;
            while (self.entries.len() >= max_entries
                || evicted < min_evict
                || self.total_bytes.saturating_add(incoming_bytes) > max_bytes)
                && !self.entries.is_empty()
            {
                let Some(Reverse((_, gen, key))) = self.expiry_heap.pop() else {
                    break;
                };
                let is_live_gen = self.entries.get(&key).is_some_and(|(_, _, g)| *g == gen);
                if is_live_gen && self.remove_entry(&key).is_some() {
                    evicted += 1;
                }
            }
        }
    }
}

/// Storage or driver implementation `MemoryDriver` for memory.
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
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .total_bytes
    }
}

#[async_trait]
impl CacheDriver for MemoryDriver {
    fn name(&self) -> &'static str {
        "memory"
    }

    async fn get(&self, key: &str) -> Result<Option<String>> {
        let store = self
            .store
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((val, expires_at, _)) = store.entries.get(key) {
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
        let mut store = self
            .store
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mut store = self
            .store
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((_, expires_at, _)) = store.entries.get(key) {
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
        let mut store = self
            .store
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(store.remove_entry(key).is_some())
    }

    async fn pull(&self, key: &str) -> Result<Option<String>> {
        let now = Instant::now();
        let mut store = self
            .store
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match store.remove_entry(key) {
            Some((val, expires_at)) if now < expires_at => Ok(Some(val)),
            _ => Ok(None),
        }
    }

    async fn release_lock(&self, key: &str, owner: &str) -> Result<bool> {
        let now = Instant::now();
        let mut store = self
            .store
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let matches_owner = store
            .entries
            .get(key)
            .is_some_and(|(current_owner, expires_at, _)| {
                now < *expires_at && current_owner == owner
            });
        if matches_owner {
            store.remove_entry(key);
            return Ok(true);
        }
        Ok(false)
    }

    async fn extend_lock(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let now = Instant::now();
        let mut store = self
            .store
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = &mut *store;
        if let Some((current_owner, expires_at, gen)) = state.entries.get_mut(key) {
            if now < *expires_at && current_owner == owner {
                let new_exp = now.checked_add(ttl).unwrap_or_else(|| {
                    now.checked_add(Duration::from_secs(315_360_000))
                        .unwrap_or(now)
                });
                *expires_at = new_exp;
                let next_gen = state.next_gen.wrapping_add(1);
                state.next_gen = next_gen;
                *gen = next_gen;
                state
                    .expiry_heap
                    .push(Reverse((new_exp, next_gen, key.to_string())));
                state.compact_heap_if_bloated();
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn flush(&self) -> Result<()> {
        let mut store = self
            .store
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        store.entries.clear();
        store.expiry_heap.clear();
        store.total_bytes = 0;
        Ok(())
    }

    async fn flush_prefix(&self, prefix: &str) -> Result<()> {
        let mut store = self
            .store
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut removed_bytes = 0usize;
        store.entries.retain(|k, (v, _, _)| {
            if !k.starts_with(prefix) {
                true
            } else {
                removed_bytes = removed_bytes.saturating_add(MemoryCacheState::entry_bytes(k, v));
                false
            }
        });
        store.total_bytes = store.total_bytes.saturating_sub(removed_bytes);
        store.compact_heap_if_bloated();
        Ok(())
    }

    async fn increment(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64> {
        let now = Instant::now();
        let mut store = self
            .store
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let existing_exp = store
            .entries
            .get(key)
            .filter(|(_, exp, _)| now < *exp)
            .map(|(_, exp, _)| *exp);
        let current_val = store
            .entries
            .get(key)
            .filter(|(_, exp, _)| now < *exp)
            .and_then(|(s, _, _)| s.parse::<i64>().ok())
            .unwrap_or(0);
        let new_val = current_val.saturating_add(delta);
        let new_str = new_val.to_string();
        let incoming = MemoryCacheState::entry_bytes(key, &new_str);
        if !store.entries.contains_key(key) {
            store.enforce_bounds(now, self.max_entries, self.max_bytes, incoming);
        }
        let expires_at = existing_exp.unwrap_or_else(|| {
            now.checked_add(ttl).unwrap_or_else(|| {
                now.checked_add(Duration::from_secs(315_360_000))
                    .unwrap_or(now)
            })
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

    #[tokio::test]
    async fn memory_driver_increment_preserves_fixed_window_ttl() {
        let driver = MemoryDriver::new();
        let v1 = driver
            .increment("rate:ip", 1, Duration::from_millis(120))
            .await
            .unwrap();
        assert_eq!(v1, 1);

        tokio::time::sleep(Duration::from_millis(70)).await;
        let v2 = driver
            .increment("rate:ip", 1, Duration::from_millis(120))
            .await
            .unwrap();
        assert_eq!(v2, 2);

        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(
            driver.get("rate:ip").await.unwrap().is_none(),
            "increment must not reset the original TTL window"
        );

        let v3 = driver
            .increment("rate:ip", 1, Duration::from_millis(120))
            .await
            .unwrap();
        assert_eq!(v3, 1);
    }

    #[tokio::test]
    async fn memory_driver_compacts_expiry_heap_on_overwrites_deletes_and_flush_prefix() {
        let driver = MemoryDriver::new();
        // Repeatedly overwrite the same key 200 times to create stale heap tombstones.
        for i in 0..200 {
            driver
                .set("hot:key", &format!("v{i}"), Duration::from_secs(60))
                .await
                .unwrap();
        }
        {
            let guard = driver.store.read().unwrap();
            assert!(
                guard.expiry_heap.len() <= guard.entries.len() * 2 + 64,
                "expiry_heap bloated after overwrites: {}",
                guard.expiry_heap.len()
            );
        }

        // Insert and delete/flush_prefix many keys.
        for i in 0..150 {
            driver
                .set(&format!("pfx:{i}"), "val", Duration::from_secs(60))
                .await
                .unwrap();
        }
        driver.flush_prefix("pfx:").await.unwrap();
        {
            let guard = driver.store.read().unwrap();
            assert!(
                guard.expiry_heap.len() <= guard.entries.len() * 2 + 64,
                "expiry_heap bloated after flush_prefix: {}",
                guard.expiry_heap.len()
            );
        }
    }
}
