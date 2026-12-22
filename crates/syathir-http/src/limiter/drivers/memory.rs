use std::collections::{HashMap, VecDeque};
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
    entries: HashMap<String, (VecDeque<u64>, u64)>,
    last_cleanup_ms: u64,
}

const DEFAULT_LIMITER_MAX_ENTRIES: usize = 10_000;

#[derive(Clone)]
pub struct MemoryLimiter {
    storage: Arc<RwLock<LimiterState>>,
    max_entries: usize,
}

impl Default for MemoryLimiter {
    fn default() -> Self {
        let max_entries =
            syathir_core::env_parse("LIMITER_MEMORY_MAX_ENTRIES", DEFAULT_LIMITER_MAX_ENTRIES)
                .unwrap_or(DEFAULT_LIMITER_MAX_ENTRIES)
                .max(64);
        Self {
            storage: Arc::new(RwLock::new(LimiterState::default())),
            max_entries,
        }
    }
}

impl MemoryLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries.max(64);
        self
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
        let prune_threshold = (self.max_entries / 2).max(1);
        let hard_threshold = self.max_entries.saturating_add(self.max_entries / 5);
        if state.entries.len() > prune_threshold
            && (now.saturating_sub(state.last_cleanup_ms) >= CLEANUP_INTERVAL_MS
                || state.entries.len() > hard_threshold)
        {
            state.last_cleanup_ms = now;
            state.entries.retain(|_, (ts, entry_window_ms)| {
                let entry_start = now.saturating_sub(*entry_window_ms);
                while ts.front().is_some_and(|&t| t < entry_start) {
                    ts.pop_front();
                }
                !ts.is_empty()
            });
            if state.entries.len() > self.max_entries {
                let mut candidates: Vec<(String, usize, u64)> = state
                    .entries
                    .iter()
                    .map(|(k, (ts, _))| (k.clone(), ts.len(), ts.front().copied().unwrap_or(0)))
                    .collect();
                candidates.sort_by(|a, b| match a.1.cmp(&b.1) {
                    std::cmp::Ordering::Equal => a.2.cmp(&b.2),
                    other => other,
                });
                let target = (self.max_entries * 4) / 5;
                let evict_count = state.entries.len().saturating_sub(target);
                for (k, _, _) in candidates.into_iter().take(evict_count) {
                    state.entries.remove(&k);
                }
            }
        }

        let (timestamps, stored_window_ms) = state
            .entries
            .entry(key.to_string())
            .or_insert_with(|| (VecDeque::new(), window_ms));
        if window_ms > *stored_window_ms {
            *stored_window_ms = window_ms;
        }

        while timestamps.front().is_some_and(|&ts| ts < window_start) {
            timestamps.pop_front();
        }
        if timestamps.capacity() > 64 && timestamps.capacity() > timestamps.len().saturating_mul(4)
        {
            timestamps.shrink_to(timestamps.len().max(16));
        }

        let current_count = timestamps.len() as u64;

        if current_count >= limit {
            let oldest = timestamps.front().copied().unwrap_or(now);
            let time_until_oldest_expires_ms = oldest.saturating_add(window_ms).saturating_sub(now);
            let reset_after_secs = time_until_oldest_expires_ms.div_ceil(1000).max(1);

            Ok(RateLimitStatus {
                allowed: false,
                limit,
                remaining: 0,
                reset_after_secs,
            })
        } else {
            timestamps.push_back(now);
            let remaining = limit.saturating_sub(timestamps.len() as u64);
            let oldest = timestamps.front().copied().unwrap_or(now);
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
