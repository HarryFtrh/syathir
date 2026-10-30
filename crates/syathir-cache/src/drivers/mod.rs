//! Driver implementations.

pub mod memory;
#[cfg(feature = "redis-driver")]
pub mod redis;
#[cfg(feature = "database-driver")]
pub mod database;

#[cfg(feature = "redis-driver")]
pub use self::redis::RedisDriver;
#[cfg(feature = "database-driver")]
pub use self::database::{DatabaseDriver, DEFAULT_CACHE_TABLE};
pub use memory::MemoryDriver;
