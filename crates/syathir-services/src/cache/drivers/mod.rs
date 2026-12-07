//! Driver implementations.

pub mod memory;
#[cfg(feature = "redis-cache")]
pub mod redis;
#[cfg(feature = "database-cache")]
pub mod database;

#[cfg(feature = "redis-cache")]
pub use self::redis::RedisDriver;
#[cfg(feature = "database-cache")]
pub use self::database::{DatabaseDriver, DEFAULT_CACHE_TABLE};
pub use memory::MemoryDriver;
