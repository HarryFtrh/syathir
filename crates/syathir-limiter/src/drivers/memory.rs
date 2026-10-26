//! In-memory sliding window rate limiter.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use syathir_core::Result;
use tokio::sync::RwLock;

use crate::driver::{LimiterDriver, RateLimitStatus};

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// In-memory sliding window driver backed by thread-safe RwLock.
#[derive(Clone, Default)]
pub struct MemoryLimiter {
    storage: Arc<RwLock<HashMap<String, Vec<u64>>>>,
}

impl MemoryLimiter {
    /// Create a new in-memory rate limiter driver.
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl LimiterDriver for MemoryLimiter {
    async fn hit(&self, key: &str, limit: u64, window: Duration) -> Result<RateLimitStatus> {
        let now = now_millis();
        let window_ms = window.as_millis() as u64;
        let window_start = now.saturating_sub(window_ms);

        let mut map = self.storage.write().await;

        // Periodically purge empty keys if map size grows large (prevent unbounded memory leak)
        if map.len() > 5_000 {
            map.retain(|_, ts| {
                ts.retain(|&t| t >= window_start);
                !ts.is_empty()
            });
            if map.len() > 10_000 {
                let evict_count = (map.len() - 10_000).max(1_000).min(map.len());
                let keys_to_remove: Vec<String> =
                    map.keys().take(evict_count).cloned().collect();
                for k in keys_to_remove {
                    map.remove(&k);
                }
            }
        }

        let timestamps = map.entry(key.to_string()).or_default();

        // Evict expired hits outside current sliding window
        timestamps.retain(|&ts| ts >= window_start);

        let current_count = timestamps.len() as u64;

        if current_count >= limit {
            let oldest = timestamps.first().copied().unwrap_or(now);
            let time_until_oldest_expires_ms = oldest.saturating_add(window_ms).saturating_sub(now);
            let reset_after_secs = time_until_oldest_expires_ms.div_ceil(1000).max(1);

            Ok(RateLimitStatus {
                allowed: false,
                limit,
                remaining: 0,
                reset_after_secs,
            })
        } else {
            timestamps.push(now);
            let remaining = limit.saturating_sub(timestamps.len() as u64);
            let oldest = timestamps.first().copied().unwrap_or(now);
            let time_until_oldest_expires_ms = oldest.saturating_add(window_ms).saturating_sub(now);
            let reset_after_secs = time_until_oldest_expires_ms.div_ceil(1000).max(1);

            Ok(RateLimitStatus {
                allowed: true,
                limit,
                remaining,
                reset_after_secs,
            })
        }
    }

    async fn reset(&self, key: &str) -> Result<()> {
        let mut map = self.storage.write().await;
        map.remove(key);
        Ok(())
    }
}
