use async_trait::async_trait;
use std::time::Duration;
use syathir_core::Result;

/// `RateLimitStatus` type for driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateLimitStatus {
    pub allowed: bool,

    pub limit: u64,

    pub remaining: u64,

    pub reset_after_secs: u64,
}

/// Trait defining `LimiterDriver` behavior for driver.
#[async_trait]
pub trait LimiterDriver: Send + Sync {
    async fn hit(&self, key: &str, limit: u64, window: Duration) -> Result<RateLimitStatus>;

    async fn reset(&self, key: &str) -> Result<()>;
}
