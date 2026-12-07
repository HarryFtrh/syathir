//! Testing fake for Syathir Search search operations.

use std::sync::{Arc, RwLock};
use async_trait::async_trait;
use syathir_core::Result;

use crate::search::document::{SearchDocument, Searchable};
use crate::search::engine::SearchEngine;
use crate::search::query::{RawSearchResult, SearchQuery};

#[derive(Default, Debug)]
struct FakeState {
    indexed: Vec<(String, SearchDocument)>,
    deleted: Vec<(String, String)>,
    flushed: Vec<String>,
}

/// Testing fake for Search full-text search.
#[derive(Clone, Default)]
pub struct SearchFake {
    state: Arc<RwLock<FakeState>>,
}

impl SearchFake {
    pub fn new() -> Self {
        Self::default()
    }

    /// Assert that a document with `id` was indexed for entity `T`.
    pub fn assert_indexed<T: Searchable>(&self, id: &str) {
        let index = T::index_name();
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        let found = state
            .indexed
            .iter()
            .any(|(idx, doc)| idx == index && doc.id == id);
        assert!(
            found,
            "Expected document '{}' to be indexed in '{}', but it was not.",
            id, index
        );
    }

    /// Assert that a document with `id` was NOT indexed for entity `T`.
    pub fn assert_not_indexed<T: Searchable>(&self, id: &str) {
        let index = T::index_name();
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        let found = state
            .indexed
            .iter()
            .any(|(idx, doc)| idx == index && doc.id == id);
        assert!(
            !found,
            "Expected document '{}' NOT to be indexed in '{}', but it was found.",
            id, index
        );
    }

    /// Assert that a document with `id` was deleted from entity `T`'s index.
    pub fn assert_deleted<T: Searchable>(&self, id: &str) {
        let index = T::index_name();
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        let found = state
            .deleted
            .iter()
            .any(|(idx, doc_id)| idx == index && doc_id == id);
        assert!(
            found,
            "Expected document '{}' to be deleted from '{}', but it was not.",
            id, index
        );
    }

    /// Assert that nothing was indexed.
    pub fn assert_nothing_indexed(&self) {
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        assert!(
            state.indexed.is_empty(),
            "Expected nothing to be indexed, but found {} documents.",
            state.indexed.len()
        );
    }

    /// Assert that nothing was deleted.
    pub fn assert_nothing_deleted(&self) {
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        assert!(
            state.deleted.is_empty(),
            "Expected nothing to be deleted, but found {} deletions.",
            state.deleted.len()
        );
    }

    /// Assert that index `T` was flushed.
    pub fn assert_flushed<T: Searchable>(&self) {
        let index = T::index_name();
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        let found = state.flushed.iter().any(|idx| idx == index);
        assert!(
            found,
            "Expected index '{}' to be flushed, but it was not.",
            index
        );
    }

    /// Get all indexed documents.
    pub fn indexed_documents(&self) -> Vec<(String, SearchDocument)> {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .indexed
            .clone()
    }

    /// Get all deleted documents.
    pub fn deleted_documents(&self) -> Vec<(String, String)> {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .deleted
            .clone()
    }
}

#[async_trait]
impl SearchEngine for SearchFake {
    fn name(&self) -> &'static str {
        "fake"
    }

    async fn search(&self, query: &SearchQuery) -> Result<RawSearchResult> {
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        let docs: Vec<SearchDocument> = state
            .indexed
            .iter()
            .filter(|(idx, _)| idx == &query.index)
            .map(|(_, doc)| doc.clone())
            .collect();
        let total = docs.len() as u64;
        Ok(RawSearchResult::new(docs, total, query.page, query.per_page))
    }

    async fn index_documents(&self, index: &str, docs: &[SearchDocument]) -> Result<()> {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        for doc in docs {
            state.indexed.push((index.to_string(), doc.clone()));
        }
        Ok(())
    }

    async fn delete_documents(&self, index: &str, ids: &[String]) -> Result<()> {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        for id in ids {
            state.deleted.push((index.to_string(), id.clone()));
        }
        Ok(())
    }

    async fn delete_documents_scoped(
        &self,
        index: &str,
        ids: &[String],
        _tenant_id: Option<&str>,
    ) -> Result<()> {
        self.delete_documents(index, ids).await
    }

    async fn flush_index(&self, index: &str) -> Result<()> {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        state.flushed.push(index.to_string());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::manager::Search;

    struct Product {
        id: String,
        name: String,
    }

    impl Searchable for Product {
        fn index_name() -> &'static str {
            "products"
        }

        fn document_id(&self) -> String {
            self.id.clone()
        }

        fn to_searchable_value(&self) -> serde_json::Value {
            serde_json::json!({
                "name": self.name
            })
        }
    }

    #[tokio::test]
    async fn test_search_fake_assertions() {
        let (search, fake) = Search::fake();

        fake.assert_nothing_indexed();
        fake.assert_nothing_deleted();

        let p1 = Product { id: "p1".to_string(), name: "Rust Book".to_string() };
        search.index(&[p1]).await.unwrap();

        fake.assert_indexed::<Product>("p1");
        fake.assert_not_indexed::<Product>("p2");

        search.delete::<Product>(&["p1".to_string()]).await.unwrap();
        fake.assert_deleted::<Product>("p1");

        search.flush_index("products").await.unwrap();
        fake.assert_flushed::<Product>();
    }
}
