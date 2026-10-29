//! Rate limiter driver trait and outcome definition.

use async_trait::async_trait;
use std::time::Duration;
use syathir_core::Result;

/// Snapshot of the rate limit evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateLimitStatus {
    /// Whether the request is allowed to proceed.
    pub allowed: bool,
    /// Maximum allowed requests in the configured window.
    pub limit: u64,
    /// Remaining request quota in current window.
    pub remaining: u64,
    /// Number of seconds until quota resets or retry is allowed.
    pub reset_after_secs: u64,
}

/// Abstract storage driver for tracking request timestamps / quotas.
#[async_trait]
pub trait LimiterDriver: Send + Sync {
    /// Evaluate quota for a key within `window` duration and record the current hit if allowed.
    async fn hit(&self, key: &str, limit: u64, window: Duration) -> Result<RateLimitStatus>;

    /// Clear rate limit state for a key.
    async fn reset(&self, key: &str) -> Result<()>;
}
