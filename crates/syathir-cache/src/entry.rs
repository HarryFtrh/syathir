//! Cache entry representation with Stale-While-Revalidate timing metadata.

use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Generic envelope storing a cached value with exact SWR lifetime boundaries.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CacheEntry<T> {
    /// The stored payload.
    pub value: T,
    /// Epoch timestamp (milliseconds) when this entry was generated.
    pub created_at_ms: u64,
    /// Epoch timestamp (milliseconds) until which this entry is fully fresh.
    pub fresh_until_ms: u64,
    /// Epoch timestamp (milliseconds) until which this entry may be served stale while revalidating.
    pub stale_until_ms: u64,
}

impl<T> CacheEntry<T> {
    /// Return current system epoch time in milliseconds.
    pub fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }

    /// Construct a new `CacheEntry` with fresh duration and stale grace period.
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

    /// Whether this entry is still within its fresh window (optimal hit).
    pub fn is_fresh(&self) -> bool {
        Self::now_ms() < self.fresh_until_ms
    }

    /// Whether this entry has exceeded its fresh window, but is still within its allowable stale grace window.
    pub fn is_stale_allowed(&self) -> bool {
        let now = Self::now_ms();
        now >= self.fresh_until_ms && now < self.stale_until_ms
    }

    /// Whether this entry has completely expired past its stale grace window.
    pub fn is_expired(&self) -> bool {
        Self::now_ms() >= self.stale_until_ms
    }
}
