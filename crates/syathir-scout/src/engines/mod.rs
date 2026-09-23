//! Search engine driver implementations.

pub mod memory;
#[cfg(feature = "database")]
pub mod database;
#[cfg(feature = "meilisearch")]
pub mod meilisearch;

pub use memory::MemoryEngine;
#[cfg(feature = "database")]
pub use database::DatabaseEngine;
#[cfg(feature = "meilisearch")]
pub use meilisearch::MeilisearchEngine;
