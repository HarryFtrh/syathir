pub mod document;
pub mod engine;
pub mod engines;
pub mod fake;
pub mod jobs;
pub mod manager;
pub mod query;

pub use document::{SearchDocument, Searchable};
pub use engine::SearchEngine;
#[cfg(feature = "database-search")]
pub use engines::DatabaseEngine;
#[cfg(feature = "meilisearch")]
pub use engines::MeilisearchEngine;
pub use engines::MemoryEngine;
#[cfg(feature = "elasticsearch")]
pub use engines::{ElasticsearchAuth, ElasticsearchEngine};
#[cfg(feature = "opensearch")]
pub use engines::{OpenSearchAuth, OpenSearchEngine};
pub use fake::SearchFake;
pub use jobs::{DeleteDocumentsJob, FlushIndexJob, IndexDocumentsJob};
pub use manager::Search;
pub use query::{RawSearchResult, SearchHit, SearchQuery, SearchResult};

#[cfg(feature = "http")]
impl<S: Send + Sync> axum::extract::FromRequestParts<S> for Search {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts.extensions.get::<Search>().cloned().ok_or((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "Search extension missing — call app.with_search(search)",
        ))
    }
}
