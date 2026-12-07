//! Asynchronous background indexing jobs for syathir-queue.

use serde::{Deserialize, Serialize};
use syathir_core::Result;

use crate::search::document::SearchDocument;
use crate::search::manager::Search;

#[cfg(feature = "search-queue")]
use crate::queue::{Job, JobRegistry};

#[cfg(feature = "search-queue")]
static SEARCH_INSTANCE: std::sync::RwLock<Option<std::sync::Arc<Search>>> =
    std::sync::RwLock::new(None);

#[cfg(feature = "search-queue")]
/// Bind a global Search instance for background queue execution.
pub fn set_queue_search(search: std::sync::Arc<Search>) {
    *SEARCH_INSTANCE.write().unwrap_or_else(|e| e.into_inner()) = Some(search);
}

#[cfg(feature = "search-queue")]
/// Register Search queue jobs into a `JobRegistry`.
pub fn register_search_jobs(registry: &JobRegistry, search: std::sync::Arc<Search>) {
    set_queue_search(search.clone());
    let search1 = search.clone();
    registry.register("search:index_documents", move |payload: String| {
        let sc = search1.clone();
        async move {
            let job: IndexDocumentsJob = serde_json::from_str(&payload)
                .map_err(|e| syathir_core::SyathirError::Internal(format!("Failed to deserialize IndexDocumentsJob: {e}")))?;
            job.handle(&sc).await
        }
    });
    let search2 = search.clone();
    registry.register("search:delete_documents", move |payload: String| {
        let sc = search2.clone();
        async move {
            let job: DeleteDocumentsJob = serde_json::from_str(&payload)
                .map_err(|e| syathir_core::SyathirError::Internal(format!("Failed to deserialize DeleteDocumentsJob: {e}")))?;
            job.handle(&sc).await
        }
    });
    let search3 = search;
    registry.register("search:flush_index", move |payload: String| {
        let sc = search3.clone();
        async move {
            let job: FlushIndexJob = serde_json::from_str(&payload)
                .map_err(|e| syathir_core::SyathirError::Internal(format!("Failed to deserialize FlushIndexJob: {e}")))?;
            job.handle(&sc).await
        }
    });
}

/// Background job to index a batch of documents into Search asynchronously.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IndexDocumentsJob {
    pub index: String,
    pub documents: Vec<SearchDocument>,
}

impl IndexDocumentsJob {
    pub fn new(index: impl Into<String>, documents: Vec<SearchDocument>) -> Self {
        Self {
            index: index.into(),
            documents,
        }
    }

    /// Execute the indexing operation using the provided `Search` instance.
    pub async fn handle(&self, search: &Search) -> Result<()> {
        search.index_documents(&self.index, &self.documents).await
    }
}

#[cfg(feature = "search-queue")]
#[async_trait::async_trait]
impl Job for IndexDocumentsJob {
    async fn handle(&self) -> Result<()> {
        let search = SEARCH_INSTANCE
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| {
                syathir_core::SyathirError::Internal(
                    "Search instance not bound for queue processing. Call syathir_search::jobs::set_queue_search() first.".into(),
                )
            })?;
        self.handle(&search).await
    }

    fn job_name(&self) -> &str {
        "search:index_documents"
    }

    fn serialize_payload(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))
    }
}

/// Background job to remove documents from a Search index asynchronously.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeleteDocumentsJob {
    pub index: String,
    pub ids: Vec<String>,
}

impl DeleteDocumentsJob {
    pub fn new(index: impl Into<String>, ids: Vec<String>) -> Self {
        Self {
            index: index.into(),
            ids,
        }
    }

    /// Execute the deletion operation using the provided `Search` instance.
    pub async fn handle(&self, search: &Search) -> Result<()> {
        search
            .engine()
            .delete_documents(&self.index, &self.ids)
            .await
    }
}

#[cfg(feature = "search-queue")]
#[async_trait::async_trait]
impl Job for DeleteDocumentsJob {
    async fn handle(&self) -> Result<()> {
        let search = SEARCH_INSTANCE
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| {
                syathir_core::SyathirError::Internal(
                    "Search instance not bound for queue processing. Call syathir_search::jobs::set_queue_search() first.".into(),
                )
            })?;
        self.handle(&search).await
    }

    fn job_name(&self) -> &str {
        "search:delete_documents"
    }

    fn serialize_payload(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))
    }
}

/// Background job to flush an entire Search index asynchronously.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FlushIndexJob {
    pub index: String,
}

impl FlushIndexJob {
    pub fn new(index: impl Into<String>) -> Self {
        Self {
            index: index.into(),
        }
    }

    /// Execute the flush operation using the provided `Search` instance.
    pub async fn handle(&self, search: &Search) -> Result<()> {
        search.flush_index(&self.index).await
    }
}

#[cfg(feature = "search-queue")]
#[async_trait::async_trait]
impl Job for FlushIndexJob {
    async fn handle(&self) -> Result<()> {
        let search = SEARCH_INSTANCE
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| {
                syathir_core::SyathirError::Internal(
                    "Search instance not bound for queue processing. Call syathir_search::jobs::set_queue_search() first.".into(),
                )
            })?;
        self.handle(&search).await
    }

    fn job_name(&self) -> &str {
        "search:flush_index"
    }

    fn serialize_payload(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))
    }
}
