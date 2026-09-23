//! Asynchronous background indexing jobs for syathir-queue.

use serde::{Deserialize, Serialize};
use syathir_core::Result;

use crate::document::SearchDocument;
use crate::manager::Scout;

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
