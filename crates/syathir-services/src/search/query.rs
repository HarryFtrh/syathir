use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::search::document::{SearchDocument, Searchable};

fn deserialize_bounded_per_page<'de, D>(deserializer: D) -> std::result::Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = u64::deserialize(deserializer)?;
    Ok(raw.clamp(1, 1_000))
}

/// `SearchQuery` type for query.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchQuery {
    pub index: String,

    pub term: String,

    pub scopes: HashMap<String, String>,

    pub filters: HashMap<String, serde_json::Value>,

    pub sort_field: Option<String>,

    pub sort_ascending: bool,

    pub page: u64,

    #[serde(deserialize_with = "deserialize_bounded_per_page")]
    pub per_page: u64,
}

impl SearchQuery {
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

    pub fn for_entity<T: Searchable>(term: impl Into<String>) -> Self {
        Self::new(T::index_name(), term)
    }

    pub fn with_scope(
        mut self,
        scope_name: impl Into<String>,
        scope_id: impl Into<String>,
    ) -> Self {
        self.scopes.insert(scope_name.into(), scope_id.into());
        self
    }

    pub fn filter(mut self, field: impl Into<String>, value: impl Into<serde_json::Value>) -> Self {
        self.filters.insert(field.into(), value.into());
        self
    }

    pub fn sort_asc(mut self, field: impl Into<String>) -> Self {
        self.sort_field = Some(field.into());
        self.sort_ascending = true;
        self
    }

    pub fn sort_desc(mut self, field: impl Into<String>) -> Self {
        self.sort_field = Some(field.into());
        self.sort_ascending = false;
        self
    }

    pub fn paginate(self, page: u64, per_page: u64) -> Self {
        self.paginate_with_max(page, per_page, 1000)
    }

    pub fn paginate_with_max(mut self, page: u64, per_page: u64, max_per_page: u64) -> Self {
        self.page = page.max(1);
        self.per_page = per_page.clamp(1, max_per_page.max(1));
        self
    }

    pub fn offset(&self) -> u64 {
        self.page.saturating_sub(1).saturating_mul(self.per_page)
    }
}

/// Response or result type `RawSearchResult` for query.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RawSearchResult {
    pub ids: Vec<String>,

    pub documents: Vec<SearchDocument>,

    pub total: u64,

    pub page: u64,

    pub per_page: u64,

    pub total_pages: u64,
}

impl RawSearchResult {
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

/// `SearchHit` type for query.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchHit<T> {
    pub id: String,
    pub document: T,
    pub score: Option<f64>,
}

/// Response or result type `SearchResult` for query.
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
