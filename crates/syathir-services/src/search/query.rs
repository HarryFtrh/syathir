//! Search query builder and result types.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::search::document::{SearchDocument, Searchable};

/// Fluent search query builder.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchQuery {
    /// The target index name.
    pub index: String,
    /// The search term or keywords.
    pub term: String,
    /// Multi-tenant / multi-branch isolation scopes.
    pub scopes: HashMap<String, String>,
    /// Exact match attribute filters (e.g. `category_id => 5`).
    pub filters: HashMap<String, serde_json::Value>,
    /// Optional field to sort by.
    pub sort_field: Option<String>,
    /// Whether sorting is ascending (true) or descending (false).
    pub sort_ascending: bool,
    /// Current page (1-indexed).
    pub page: u64,
    /// Number of results per page.
    pub per_page: u64,
}

impl SearchQuery {
    /// Create a new query for an index and search term.
    pub fn new(index: impl Into<String>, term: impl Into<String>) -> Self {
        Self {
            index: index.into(),
            term: term.into(),
            scopes: HashMap::new(),
            filters: HashMap::new(),
            sort_field: None,
            sort_ascending: true,
            page: 1,
            per_page: 20,
        }
    }

    /// Create a new query typed to a [`Searchable`] entity.
    pub fn for_entity<T: Searchable>(term: impl Into<String>) -> Self {
        Self::new(T::index_name(), term)
    }

    /// Add an isolation scope requirement (e.g. `"tenant"`, `"location"`).
    pub fn with_scope(
        mut self,
        scope_name: impl Into<String>,
        scope_id: impl Into<String>,
    ) -> Self {
        self.scopes.insert(scope_name.into(), scope_id.into());
        self
    }

    /// Add an attribute equality filter.
    pub fn filter(mut self, field: impl Into<String>, value: impl Into<serde_json::Value>) -> Self {
        self.filters.insert(field.into(), value.into());
        self
    }

    /// Sort results by field in ascending order.
    pub fn sort_asc(mut self, field: impl Into<String>) -> Self {
        self.sort_field = Some(field.into());
        self.sort_ascending = true;
        self
    }

    /// Sort results by field in descending order.
    pub fn sort_desc(mut self, field: impl Into<String>) -> Self {
        self.sort_field = Some(field.into());
        self.sort_ascending = false;
        self
    }

    /// Set pagination parameters.
    pub fn paginate(mut self, page: u64, per_page: u64) -> Self {
        self.page = page.max(1);
        self.per_page = per_page.clamp(1, 1000);
        self
    }

    /// Calculate offset for database or engine pagination.
    pub fn offset(&self) -> u64 {
        self.page.saturating_sub(1).saturating_mul(self.per_page)
    }
}

/// Raw search result containing matched [`SearchDocument`]s.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RawSearchResult {
    /// Document identifiers matching the query in ranked order.
    pub ids: Vec<String>,
    /// Matched documents.
    pub documents: Vec<SearchDocument>,
    /// Total number of matching documents across all pages.
    pub total: u64,
    /// Current page number (1-indexed).
    pub page: u64,
    /// Number of items per page.
    pub per_page: u64,
    /// Total number of pages.
    pub total_pages: u64,
}

impl RawSearchResult {
    /// Create a new raw search result.
    pub fn new(documents: Vec<SearchDocument>, total: u64, page: u64, per_page: u64) -> Self {
        let ids = documents.iter().map(|d| d.id.clone()).collect();
        let total_pages = if per_page == 0 {
            0
        } else {
            total.div_ceil(per_page)
        };

        Self {
            ids,
            documents,
            total,
            page,
            per_page,
            total_pages,
        }
    }
}

/// A single typed search hit.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchHit<T> {
    pub id: String,
    pub document: T,
    pub score: Option<f64>,
}

/// Typed search result containing deserialized models.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchResult<T> {
    pub hits: Vec<SearchHit<T>>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    pub total_pages: u64,
}

impl<T> SearchResult<T> {
    pub fn map_from_raw<F>(raw: RawSearchResult, mut transform: F) -> Self
    where
        F: FnMut(SearchDocument) -> Option<T>,
    {
        let mut hits = Vec::new();
        for doc in raw.documents {
            let id = doc.id.clone();
            if let Some(item) = transform(doc) {
                hits.push(SearchHit {
                    id,
                    document: item,
                    score: None,
                });
            }
        }

        Self {
            hits,
            total: raw.total,
            page: raw.page,
            per_page: raw.per_page,
            total_pages: raw.total_pages,
        }
    }
}
