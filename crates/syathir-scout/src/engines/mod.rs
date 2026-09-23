//! Search engine driver implementations.

#[cfg(feature = "database")]
pub mod database;
#[cfg(feature = "meilisearch")]
pub mod meilisearch;
pub mod memory;

#[cfg(feature = "database")]
pub use database::DatabaseEngine;
#[cfg(feature = "meilisearch")]
pub use meilisearch::MeilisearchEngine;
pub use memory::MemoryEngine;
