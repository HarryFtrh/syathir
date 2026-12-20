use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use syathir_core::Result;
use tokio::sync::RwLock;

use crate::limiter::driver::{LimiterDriver, RateLimitStatus};

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Default)]
struct LimiterState {

    entries: HashMap<String, (Vec<u64>, u64)>,
    last_cleanup_ms: u64,
}

#[derive(Clone, Default)]
pub struct MemoryLimiter {
    storage: Arc<RwLock<LimiterState>>,
}

impl MemoryLimiter {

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

        let mut state = self.storage.write().await;

        const CLEANUP_INTERVAL_MS: u64 = 5_000;
        if state.entries.len() > 5_000
            && (now.saturating_sub(state.last_cleanup_ms) >= CLEANUP_INTERVAL_MS
                || state.entries.len() > 12_000)
        {
            state.last_cleanup_ms = now;
            state.entries.retain(|_, (ts, entry_window_ms)| {
                let entry_start = now.saturating_sub(*entry_window_ms);
                ts.retain(|&t| t >= entry_start);
                !ts.is_empty()
            });
            if state.entries.len() > 10_000 {

                let mut candidates: Vec<(String, usize, u64)> = state
                    .entries
                    .iter()
                    .map(|(k, (ts, _))| (k.clone(), ts.len(), ts.first().copied().unwrap_or(0)))
                    .collect();
                candidates.sort_by(|a, b| match a.1.cmp(&b.1) {
                    std::cmp::Ordering::Equal => a.2.cmp(&b.2),
                    other => other,
                });
                let evict_count = state.entries.len().saturating_sub(8_000);
                for (k, _, _) in candidates.into_iter().take(evict_count) {
                    state.entries.remove(&k);
                }
            }
        }

        let (timestamps, stored_window_ms) = state
            .entries
            .entry(key.to_string())
            .or_insert_with(|| (Vec::new(), window_ms));
        if window_ms > *stored_window_ms {
            *stored_window_ms = window_ms;
        }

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
        let mut state = self.storage.write().await;
        state.entries.remove(key);
        Ok(())
    }
}
