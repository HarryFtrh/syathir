#[cfg(feature = "database-search")]
pub mod database;
#[cfg(feature = "elasticsearch")]
pub mod elasticsearch;
#[cfg(all(feature = "opensearch", not(feature = "elasticsearch")))]
pub(crate) mod elasticsearch;
#[cfg(feature = "meilisearch")]
pub mod meilisearch;
pub mod memory;
#[cfg(feature = "opensearch")]
pub mod opensearch;

#[cfg(feature = "database-search")]
pub use database::DatabaseEngine;
#[cfg(feature = "elasticsearch")]
pub use elasticsearch::{ElasticsearchAuth, ElasticsearchEngine};
#[cfg(feature = "meilisearch")]
pub use meilisearch::MeilisearchEngine;
pub use memory::MemoryEngine;
#[cfg(feature = "opensearch")]
pub use opensearch::{OpenSearchAuth, OpenSearchEngine};
