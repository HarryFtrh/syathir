use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use syathir_core::Result;

use crate::cache::driver::CacheDriver;

#[derive(Clone, Default)]
pub struct MemoryDriver {
    store: Arc<RwLock<HashMap<String, (String, Instant)>>>,
}

impl MemoryDriver {

    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl CacheDriver for MemoryDriver {
    fn name(&self) -> &'static str {
        "memory"
    }

    async fn get(&self, key: &str) -> Result<Option<String>> {
        let store = self.store.read().unwrap_or_else(|e| e.into_inner());
        if let Some((val, expires_at)) = store.get(key) {
            if Instant::now() < *expires_at {
                return Ok(Some(val.clone()));
            }
        }
        Ok(None)
    }

    async fn set(&self, key: &str, value: &str, ttl: Duration) -> Result<()> {
        let now = Instant::now();
        let expires_at = now + ttl;
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        if store.len() > 5_000 {
            store.retain(|_, (_, exp)| now < *exp);
            if store.len() > 10_000 {
                let mut entries: Vec<(String, Instant)> = store
                    .iter()
                    .map(|(k, (_, exp))| (k.clone(), *exp))
                    .collect();
                entries.sort_by_key(|(_, exp)| *exp);
                for (k, _) in entries.into_iter().take(2_000) {
                    store.remove(&k);
                }
            }
        }
        store.insert(key.to_string(), (value.to_string(), expires_at));
        Ok(())
    }

    async fn add(&self, key: &str, value: &str, ttl: Duration) -> Result<bool> {
        let now = Instant::now();
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        if let Some((_, expires_at)) = store.get(key) {
            if now < *expires_at {
                return Ok(false);
            }
        }
        if store.len() > 5_000 {
            store.retain(|_, (_, exp)| now < *exp);
        }
        if store.len() >= 10_000 {
            let evict_count = 1_000;
            let mut by_exp: Vec<(String, Instant)> =
                store.iter().map(|(k, (_, exp))| (k.clone(), *exp)).collect();
            by_exp.sort_unstable_by_key(|(_, exp)| *exp);
            for (k, _) in by_exp.into_iter().take(evict_count) {
                store.remove(&k);
            }
        }
        let expires_at = now + ttl;
        store.insert(key.to_string(), (value.to_string(), expires_at));
        Ok(true)
    }

    async fn delete(&self, key: &str) -> Result<bool> {
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        Ok(store.remove(key).is_some())
    }

    async fn pull(&self, key: &str) -> Result<Option<String>> {
        let now = Instant::now();
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        match store.remove(key) {
            Some((val, expires_at)) if now < expires_at => Ok(Some(val)),
            _ => Ok(None),
        }
    }

    async fn release_lock(&self, key: &str, owner: &str) -> Result<bool> {
        let now = Instant::now();
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        if let Some((current_owner, expires_at)) = store.get(key) {
            if now < *expires_at && current_owner == owner {
                store.remove(key);
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn flush(&self) -> Result<()> {
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        store.clear();
        Ok(())
    }

    async fn flush_prefix(&self, prefix: &str) -> Result<()> {
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        store.retain(|k, _| !k.starts_with(prefix));
        Ok(())
    }

    async fn increment(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64> {
        let now = Instant::now();
        let mut store = self.store.write().unwrap_or_else(|e| e.into_inner());
        if store.len() > 5_000 {
            store.retain(|_, (_, exp)| now < *exp);
        }
        if store.len() >= 10_000 && !store.contains_key(key) {
            let evict_count = 1_000;
            let mut by_exp: Vec<(String, Instant)> =
                store.iter().map(|(k, (_, exp))| (k.clone(), *exp)).collect();
            by_exp.sort_unstable_by_key(|(_, exp)| *exp);
            for (k, _) in by_exp.into_iter().take(evict_count) {
                store.remove(&k);
            }
        }
        let current_val = if let Some((val_str, expires_at)) = store.get(key) {
            if now < *expires_at {
                val_str.parse::<i64>().unwrap_or(0)
            } else {
                0
            }
        } else {
            0
        };
        let new_val = current_val.saturating_add(delta);
        let expires_at = now + ttl;
        store.insert(key.to_string(), (new_val.to_string(), expires_at));
        Ok(new_val)
    }
}
