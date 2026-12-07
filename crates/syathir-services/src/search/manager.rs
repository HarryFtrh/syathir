//! Search manager coordinating search engine drivers and queries.

use std::sync::Arc;
use syathir_core::Result;

use crate::search::document::{SearchDocument, Searchable};
use crate::search::engine::SearchEngine;
#[cfg(feature = "database-search")]
use crate::search::engines::DatabaseEngine;
#[cfg(feature = "meilisearch")]
use crate::search::engines::MeilisearchEngine;
use crate::search::engines::MemoryEngine;
use crate::search::query::{RawSearchResult, SearchQuery};

/// Main entrypoint for full-text search operations in Syathir.
#[derive(Clone)]
pub struct Search {
    engine: Arc<dyn SearchEngine>,
}

impl Search {
    /// Create a new `Search` manager with a custom search engine.
    pub fn new(engine: Arc<dyn SearchEngine>) -> Self {
        Self { engine }
    }

    /// Create an isolated testing fake with recording and assertion capabilities.
    pub fn fake() -> (Self, Arc<crate::search::fake::SearchFake>) {
        let fake = Arc::new(crate::search::fake::SearchFake::new());
        let search = Self::new(fake.clone());
        (search, fake)
    }

    /// Create a Search manager with the in-memory engine (zero external dependencies).
    pub fn memory() -> Self {
        Self::new(Arc::new(MemoryEngine::new()))
    }

    /// Create a Search manager with the database-backed engine.
    #[cfg(feature = "database-search")]
    pub fn database(db: syathir_orm::DatabaseConnection) -> Self {
        Self::new(Arc::new(DatabaseEngine::new(db)))
    }

    /// Create a Search manager directly from a [`syathir_orm::Db`] handle.
    #[cfg(feature = "database-search")]
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::database(db.conn.clone())
    }

    /// Create a Search manager with the Meilisearch HTTP REST engine.
    #[cfg(feature = "meilisearch")]
    pub fn meilisearch(host: impl Into<String>, api_key: Option<String>) -> Self {
        Self::new(Arc::new(MeilisearchEngine::new(host, api_key)))
    }

    /// Create a Search manager automatically configured from [`syathir_core::config::SearchConfig`].
    pub fn from_config(config: &syathir_core::config::SearchConfig) -> Self {
        #[cfg(feature = "meilisearch")]
        if config.driver.eq_ignore_ascii_case("meilisearch") {
            return Self::meilisearch(&config.meilisearch_host, config.meilisearch_api_key.clone());
        }

        #[cfg(not(feature = "meilisearch"))]
        if config.driver.eq_ignore_ascii_case("meilisearch") {
            tracing::warn!(
                "SEARCH_DRIVER is configured as 'meilisearch' but the 'meilisearch' Cargo feature is disabled. Falling back to in-memory search."
            );
        }

        let _ = config;
        Self::memory()
    }

    /// Return reference to the active search engine.
    pub fn engine(&self) -> &Arc<dyn SearchEngine> {
        &self.engine
    }

    /// Start building a search query for a [`Searchable`] entity.
    pub fn search_for<T: Searchable>(&self, term: impl Into<String>) -> SearchQuery {
        SearchQuery::for_entity::<T>(term)
    }

    /// Execute a search query.
    pub async fn search(&self, query: &SearchQuery) -> Result<RawSearchResult> {
        self.engine.search(query).await
    }

    /// Index a slice of [`Searchable`] entities.
    pub async fn index<T: Searchable>(&self, items: &[T]) -> Result<()> {
        let docs: Vec<SearchDocument> = items.iter().map(SearchDocument::from_searchable).collect();
        self.engine.index_documents(T::index_name(), &docs).await
    }

    /// Index a slice of [`SearchDocument`]s directly into an index.
    pub async fn index_documents(&self, index: &str, docs: &[SearchDocument]) -> Result<()> {
        self.engine.index_documents(index, docs).await
    }

    /// Delete document IDs from a [`Searchable`]'s index.
    pub async fn delete<T: Searchable>(&self, ids: &[String]) -> Result<()> {
        self.engine.delete_documents(T::index_name(), ids).await
    }

    /// Delete document IDs from a [`Searchable`]'s index scoped to a tenant.
    pub async fn delete_scoped<T: Searchable>(&self, ids: &[String], tenant_id: Option<&str>) -> Result<()> {
        self.engine.delete_documents_scoped(T::index_name(), ids, tenant_id).await
    }

    /// Delete document IDs from an index by name scoped to a tenant.
    pub async fn delete_documents_scoped(&self, index: &str, ids: &[String], tenant_id: Option<&str>) -> Result<()> {
        self.engine.delete_documents_scoped(index, ids, tenant_id).await
    }

    /// Flush all documents from a [`Searchable`]'s index.
    pub async fn flush<T: Searchable>(&self) -> Result<()> {
        self.engine.flush_index(T::index_name()).await
    }

    /// Flush all documents from an index by name.
    pub async fn flush_index(&self, index: &str) -> Result<()> {
        self.engine.flush_index(index).await
    }
}
