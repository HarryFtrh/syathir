//! Search engine driver interface.

use async_trait::async_trait;
use syathir_core::Result;

use crate::search::document::SearchDocument;
use crate::search::query::{RawSearchResult, SearchQuery};

/// Pluggable search engine driver trait.
#[async_trait]
pub trait SearchEngine: Send + Sync {
    /// Return the driver name (e.g. `"memory"`, `"database"`, `"meilisearch"`).
    fn name(&self) -> &'static str;

    /// Execute a search query against the engine.
    async fn search(&self, query: &SearchQuery) -> Result<RawSearchResult>;

    /// Index a batch of documents into the specified index.
    async fn index_documents(&self, index: &str, docs: &[SearchDocument]) -> Result<()>;

    /// Remove a batch of document IDs from the specified index.
    async fn delete_documents(&self, index: &str, ids: &[String]) -> Result<()>;

    /// Remove a batch of document IDs from the specified index scoped to an optional tenant.
    async fn delete_documents_scoped(
        &self,
        index: &str,
        ids: &[String],
        tenant_id: Option<&str>,
    ) -> Result<()> {
        let _ = tenant_id;
        self.delete_documents(index, ids).await
    }

    /// Completely flush / clear all documents from the specified index.
    async fn flush_index(&self, index: &str) -> Result<()>;
}
