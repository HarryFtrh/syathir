//! Asynchronous background indexing jobs for syathir-queue.

use serde::{Deserialize, Serialize};
use syathir_core::Result;

use crate::document::SearchDocument;
use crate::manager::Scout;

#[cfg(feature = "queue")]
use syathir_queue::{Job, JobRegistry};

#[cfg(feature = "queue")]
static SCOUT_INSTANCE: std::sync::RwLock<Option<std::sync::Arc<Scout>>> =
    std::sync::RwLock::new(None);

#[cfg(feature = "queue")]
/// Bind a global Scout instance for background queue execution.
pub fn set_queue_scout(scout: std::sync::Arc<Scout>) {
    *SCOUT_INSTANCE.write().unwrap_or_else(|e| e.into_inner()) = Some(scout);
}

#[cfg(feature = "queue")]
/// Register Scout queue jobs into a `JobRegistry`.
pub fn register_scout_jobs(registry: &JobRegistry, scout: std::sync::Arc<Scout>) {
    set_queue_scout(scout.clone());
    let scout1 = scout.clone();
    registry.register("scout:index_documents", move |payload: String| {
        let sc = scout1.clone();
        async move {
            let job: IndexDocumentsJob = serde_json::from_str(&payload)
                .map_err(|e| syathir_core::SyathirError::Internal(format!("Failed to deserialize IndexDocumentsJob: {e}")))?;
            job.handle(&sc).await
        }
    });
    let scout2 = scout.clone();
    registry.register("scout:delete_documents", move |payload: String| {
        let sc = scout2.clone();
        async move {
            let job: DeleteDocumentsJob = serde_json::from_str(&payload)
                .map_err(|e| syathir_core::SyathirError::Internal(format!("Failed to deserialize DeleteDocumentsJob: {e}")))?;
            job.handle(&sc).await
        }
    });
    let scout3 = scout;
    registry.register("scout:flush_index", move |payload: String| {
        let sc = scout3.clone();
        async move {
            let job: FlushIndexJob = serde_json::from_str(&payload)
                .map_err(|e| syathir_core::SyathirError::Internal(format!("Failed to deserialize FlushIndexJob: {e}")))?;
            job.handle(&sc).await
        }
    });
}

/// Background job to index a batch of documents into Scout asynchronously.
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

    /// Execute the indexing operation using the provided `Scout` instance.
    pub async fn handle(&self, scout: &Scout) -> Result<()> {
        scout.index_documents(&self.index, &self.documents).await
    }
}

#[cfg(feature = "queue")]
#[async_trait::async_trait]
impl Job for IndexDocumentsJob {
    async fn handle(&self) -> Result<()> {
        let scout = SCOUT_INSTANCE
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| {
                syathir_core::SyathirError::Internal(
                    "Scout instance not bound for queue processing. Call syathir_scout::jobs::set_queue_scout() first.".into(),
                )
            })?;
        self.handle(&scout).await
    }

    fn job_name(&self) -> &str {
        "scout:index_documents"
    }

    fn serialize_payload(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))
    }
}

/// Background job to remove documents from a Scout index asynchronously.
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

    /// Execute the deletion operation using the provided `Scout` instance.
    pub async fn handle(&self, scout: &Scout) -> Result<()> {
        scout
            .engine()
            .delete_documents(&self.index, &self.ids)
            .await
    }
}

#[cfg(feature = "queue")]
#[async_trait::async_trait]
impl Job for DeleteDocumentsJob {
    async fn handle(&self) -> Result<()> {
        let scout = SCOUT_INSTANCE
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| {
                syathir_core::SyathirError::Internal(
                    "Scout instance not bound for queue processing. Call syathir_scout::jobs::set_queue_scout() first.".into(),
                )
            })?;
        self.handle(&scout).await
    }

    fn job_name(&self) -> &str {
        "scout:delete_documents"
    }

    fn serialize_payload(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))
    }
}

/// Background job to flush an entire Scout index asynchronously.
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

    /// Execute the flush operation using the provided `Scout` instance.
    pub async fn handle(&self, scout: &Scout) -> Result<()> {
        scout.flush_index(&self.index).await
    }
}

#[cfg(feature = "queue")]
#[async_trait::async_trait]
impl Job for FlushIndexJob {
    async fn handle(&self) -> Result<()> {
        let scout = SCOUT_INSTANCE
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| {
                syathir_core::SyathirError::Internal(
                    "Scout instance not bound for queue processing. Call syathir_scout::jobs::set_queue_scout() first.".into(),
                )
            })?;
        self.handle(&scout).await
    }

    fn job_name(&self) -> &str {
        "scout:flush_index"
    }

    fn serialize_payload(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))
    }
}
