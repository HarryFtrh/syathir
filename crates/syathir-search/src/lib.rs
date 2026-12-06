//! Syathir Search — full-text search driver abstraction for Rust.
//!
//! Provides a clean, driver-based solution for adding full-text search to your entities and models.
//!
//! # Supported Engines:
//! - **Memory**: In-memory inverted index, ideal for fast unit tests without external services.
//! - **Database**: Native PostgreSQL full-text search (`tsvector` / `websearch_to_tsquery`) or SQLite fallback.
//! - **Meilisearch**: Lightning-fast, typo-tolerant search via HTTP REST API.
//!
//! # Multi-Tenant Scoping:
//! Supports strict tenant and location isolation via `.with_scope("tenant", tenant_id)`
//! to ensure search queries never leak data across tenants or branches.

#![forbid(unsafe_code)]

pub mod document;
pub mod engine;
pub mod engines;
pub mod fake;
pub mod jobs;
pub mod manager;
pub mod query;

pub use document::{SearchDocument, Searchable};
pub use engine::SearchEngine;
#[cfg(feature = "database")]
pub use engines::DatabaseEngine;
#[cfg(feature = "meilisearch")]
pub use engines::MeilisearchEngine;
pub use engines::MemoryEngine;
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
