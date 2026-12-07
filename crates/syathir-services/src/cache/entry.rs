use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CacheEntry<T> {

    pub value: T,

    pub created_at_ms: u64,

    pub fresh_until_ms: u64,

    pub stale_until_ms: u64,
}

impl<T> CacheEntry<T> {

    pub fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }

    pub fn new(value: T, fresh_duration: Duration, stale_grace: Duration) -> Self {
        let now = Self::now_ms();
        let fresh_until = now.saturating_add(fresh_duration.as_millis() as u64);
        let stale_until = fresh_until.saturating_add(stale_grace.as_millis() as u64);

        Self {
            value,
            created_at_ms: now,
            fresh_until_ms: fresh_until,
            stale_until_ms: stale_until,
        }
    }

    pub fn is_fresh(&self) -> bool {
        Self::now_ms() < self.fresh_until_ms
    }

    pub fn is_stale_allowed(&self) -> bool {
        let now = Self::now_ms();
        now >= self.fresh_until_ms && now < self.stale_until_ms
    }

    pub fn is_expired(&self) -> bool {
        Self::now_ms() >= self.stale_until_ms
    }
}
