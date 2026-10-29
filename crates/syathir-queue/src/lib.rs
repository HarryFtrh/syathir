//! Queue / jobs — modular worker system for Syathir applications.
//!
//! Provides in-memory, Redis, and database-backed queues behind the unified [] trait.

#![forbid(unsafe_code)]

pub mod batch;
pub mod drivers;
pub mod fake;
pub mod job;
pub mod traits;
pub mod worker;

pub use batch::*;
pub use drivers::memory::MemoryQueue;
#[cfg(feature = "redis-driver")]
pub use drivers::redis::RedisQueue;
#[cfg(feature = "database-driver")]
pub use drivers::database::DatabaseQueue;
pub use fake::*;
pub use job::*;
pub use syathir_core::{Result, SyathirError};
pub use traits::*;
pub use worker::*;

#[cfg(test)]
mod tests;
