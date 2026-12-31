use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use syathir_core::Result;
use tokio::sync::RwLock;

use crate::limiter::driver::{LimiterDriver, RateLimitStatus};

#[derive(Default)]
struct LimiterState {
    entries: HashMap<String, (VecDeque<u64>, u64)>,
    last_cleanup_ms: u64,
}

const DEFAULT_LIMITER_MAX_ENTRIES: usize = 10_000;
const LIMITER_SHARDS: usize = 64;

/// `MemoryLimiter` type for memory.
#[derive(Clone)]
pub struct MemoryLimiter {
    shards: Arc<[RwLock<LimiterState>; LIMITER_SHARDS]>,
    epoch: Instant,
    max_entries: usize,
}

impl Default for MemoryLimiter {
    fn default() -> Self {
        let max_entries =
            syathir_core::env_parse("LIMITER_MEMORY_MAX_ENTRIES", DEFAULT_LIMITER_MAX_ENTRIES)
                .unwrap_or(DEFAULT_LIMITER_MAX_ENTRIES)
                .max(64);
        Self {
            shards: Arc::new(std::array::from_fn(
                |_| RwLock::new(LimiterState::default()),
            )),
            epoch: Instant::now(),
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

    fn shard_for(&self, key: &str) -> &RwLock<LimiterState> {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        &self.shards[(hasher.finish() as usize) % LIMITER_SHARDS]
    }

    fn monotonic_ms(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

#[async_trait]
impl LimiterDriver for MemoryLimiter {
    async fn hit(&self, key: &str, limit: u64, window: Duration) -> Result<RateLimitStatus> {
        let now = self.monotonic_ms();
        let window_ms = window.as_millis() as u64;
        let window_start = now.saturating_sub(window_ms);

        let mut state = self.shard_for(key).write().await;

        const CLEANUP_INTERVAL_MS: u64 = 5_000;
        let shard_max = (self.max_entries / LIMITER_SHARDS).max(16);
        let prune_threshold = (shard_max / 2).max(1);
        let hard_threshold = shard_max.saturating_add(shard_max / 5);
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
            if state.entries.len() > shard_max {
                let mut candidates: Vec<(String, usize, u64)> = state
                    .entries
                    .iter()
                    .map(|(k, (ts, _))| (k.clone(), ts.len(), ts.front().copied().unwrap_or(0)))
                    .collect();
                let target = (shard_max * 4) / 5;
                let evict_count = state.entries.len().saturating_sub(target);
                if evict_count > 0 && evict_count < candidates.len() {
                    candidates.select_nth_unstable_by(evict_count, |a, b| {
                        a.1.cmp(&b.1).then_with(|| a.2.cmp(&b.2))
                    });
                }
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
        let mut state = self.shard_for(key).write().await;
        state.entries.remove(key);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn memory_limiter_enforces_limit_resets_and_expires_window() {
        let limiter = MemoryLimiter::new();
        let window = Duration::from_millis(60);

        let first = limiter.hit("client-a", 2, window).await.unwrap();
        assert!(first.allowed);
        assert_eq!(first.limit, 2);
        assert_eq!(first.remaining, 1);

        let second = limiter.hit("client-a", 2, window).await.unwrap();
        assert!(second.allowed);
        assert_eq!(second.remaining, 0);

        let blocked = limiter.hit("client-a", 2, window).await.unwrap();
        assert!(!blocked.allowed);
        assert_eq!(blocked.remaining, 0);
        assert!(blocked.reset_after_secs >= 1);

        // Explicit reset immediately restores full quota.
        limiter.reset("client-a").await.unwrap();
        let after_reset = limiter.hit("client-a", 2, window).await.unwrap();
        assert!(after_reset.allowed);
        assert_eq!(after_reset.remaining, 1);

        // Exhaust again and verify window expiry restores quota.
        let _ = limiter.hit("client-a", 2, window).await.unwrap();
        assert!(!limiter.hit("client-a", 2, window).await.unwrap().allowed);

        tokio::time::sleep(Duration::from_millis(90)).await;

        let after_expiry = limiter.hit("client-a", 2, window).await.unwrap();
        assert!(after_expiry.allowed);
        assert_eq!(after_expiry.remaining, 1);
    }
}
