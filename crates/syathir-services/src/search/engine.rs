use async_trait::async_trait;
use syathir_core::Result;

use crate::search::document::SearchDocument;
use crate::search::query::{RawSearchResult, SearchQuery};

#[async_trait]
pub trait SearchEngine: Send + Sync {

    fn name(&self) -> &'static str;

    async fn search(&self, query: &SearchQuery) -> Result<RawSearchResult>;

    async fn index_documents(&self, index: &str, docs: &[SearchDocument]) -> Result<()>;

    async fn delete_documents(&self, index: &str, ids: &[String]) -> Result<()>;

    async fn delete_documents_scoped(
        &self,
        index: &str,
        ids: &[String],
        tenant_id: Option<&str>,
    ) -> Result<()> {
        let _ = tenant_id;
        self.delete_documents(index, ids).await
    }

    async fn flush_index(&self, index: &str) -> Result<()>;
}
