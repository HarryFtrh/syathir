//! Limiter storage drivers.

#[cfg(feature = "redis-limiter")]
pub mod redis;
#[cfg(feature = "database-limiter")]
pub mod database;

pub use syathir_http::limiter::MemoryLimiter;
#[cfg(feature = "redis-limiter")]
pub use redis::RedisLimiter;
#[cfg(feature = "database-limiter")]
pub use database::{DatabaseLimiter, DEFAULT_LIMITER_TABLE};
