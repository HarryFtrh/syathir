//! Rate Limiting & Abuse Prevention for Syathir Framework.
//!
//! Provides:
//! - Sliding window rate limiting algorithms
//! - Memory and Redis drivers
//! - Key extraction by IP, Header, or custom closure
//! - RFC 6585 compliance (`X-RateLimit-*`, `Retry-After`, `429 Too Many Requests`)

pub mod bucket;
pub mod driver;
pub mod drivers;
pub mod manager;
pub mod middleware;

pub use bucket::{
    rate_limit_middleware as bucket_rate_limit_middleware, RateLimitDecision, RateLimiter,
    RateLimiterConfig, DEFAULT_RATE_LIMIT_FALLBACK_KEY, DEFAULT_RATE_LIMIT_MAX,
    DEFAULT_RATE_LIMIT_WINDOW_SECS,
};
pub use driver::{LimiterDriver, RateLimitStatus};
pub use drivers::MemoryLimiter;
#[cfg(feature = "redis")]
pub use drivers::RedisLimiter;
pub use manager::{KeyExtractor, Limiter, RateLimitTier, TierResolver, TieredLimiter};
pub use middleware::{rate_limit_middleware, tiered_rate_limit_middleware};
