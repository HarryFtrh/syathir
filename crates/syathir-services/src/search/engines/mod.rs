//! Search engine driver implementations.

#[cfg(feature = "database-search")]
pub mod database;
#[cfg(feature = "meilisearch")]
pub mod meilisearch;
pub mod memory;

#[cfg(feature = "database-search")]
pub use database::DatabaseEngine;
#[cfg(feature = "meilisearch")]
pub use meilisearch::MeilisearchEngine;
pub use memory::MemoryEngine;
