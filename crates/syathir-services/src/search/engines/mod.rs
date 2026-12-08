#[cfg(feature = "database-search")]
pub mod database;
#[cfg(feature = "elasticsearch")]
pub mod elasticsearch;
#[cfg(feature = "meilisearch")]
pub mod meilisearch;
pub mod memory;

#[cfg(feature = "database-search")]
pub use database::DatabaseEngine;
#[cfg(feature = "elasticsearch")]
pub use elasticsearch::{ElasticsearchAuth, ElasticsearchEngine};
#[cfg(feature = "meilisearch")]
pub use meilisearch::MeilisearchEngine;
pub use memory::MemoryEngine;
