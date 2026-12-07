//! Rate Limiting & Abuse Prevention for Syathir Framework.
//!
//! ## Architecture Note
//! Core in-memory rate-limiting primitives (`RateLimiter`, `MemoryLimiter`, `ThrottleLayer`)
//! live in `syathir-http::limiter` so lightweight HTTP-only applications do not pull in
//! `sqlx` or `redis` dependencies. This crate re-exports the entire core API and adds
//! distributed persistent drivers:
//! - [`DatabaseLimiter`] (feature `database-driver`) — backed by `syathir-orm`
//! - [`RedisLimiter`] (feature `redis-driver`) — atomic sliding-window via Redis Lua/pipeline


pub use syathir_http::limiter::*;

#[cfg(any(feature = "database-limiter", feature = "redis-limiter"))]
pub mod drivers;

#[cfg(feature = "database-limiter")]
pub use drivers::{DatabaseLimiter, DEFAULT_LIMITER_TABLE};

#[cfg(feature = "redis-limiter")]
pub use drivers::RedisLimiter;
