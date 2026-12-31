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
pub fn set_queue_search(search: std::sync::Arc<Search>) {
    *SEARCH_INSTANCE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(search);
}

#[cfg(feature = "search-queue")]
pub fn register_search_jobs(registry: &JobRegistry, search: std::sync::Arc<Search>) {
    set_queue_search(search.clone());
    let search1 = search.clone();
    registry.register("search:index_documents", move |payload: String| {
        let sc = search1.clone();
        async move {
            let job: IndexDocumentsJob = serde_json::from_str(&payload).map_err(|e| {
                syathir_core::SyathirError::Internal(format!(
                    "Failed to deserialize IndexDocumentsJob: {e}"
                ))
            })?;
            job.handle(&sc).await
        }
    });
    let search2 = search.clone();
    registry.register("search:delete_documents", move |payload: String| {
        let sc = search2.clone();
        async move {
            let job: DeleteDocumentsJob = serde_json::from_str(&payload).map_err(|e| {
                syathir_core::SyathirError::Internal(format!(
                    "Failed to deserialize DeleteDocumentsJob: {e}"
                ))
            })?;
            job.handle(&sc).await
        }
    });
    let search3 = search;
    registry.register("search:flush_index", move |payload: String| {
        let sc = search3.clone();
        async move {
            let job: FlushIndexJob = serde_json::from_str(&payload).map_err(|e| {
                syathir_core::SyathirError::Internal(format!(
                    "Failed to deserialize FlushIndexJob: {e}"
                ))
            })?;
            job.handle(&sc).await
        }
    });
}

/// `IndexDocumentsJob` type for jobs.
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
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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

/// `DeleteDocumentsJob` type for jobs.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeleteDocumentsJob {
    pub index: String,
    pub ids: Vec<String>,
    #[serde(default)]
    pub tenant_id: Option<String>,
}

impl DeleteDocumentsJob {
    pub fn new(index: impl Into<String>, ids: Vec<String>) -> Self {
        Self {
            index: index.into(),
            ids,
            tenant_id: None,
        }
    }

    pub fn for_tenant(
        index: impl Into<String>,
        ids: Vec<String>,
        tenant_id: impl Into<String>,
    ) -> Self {
        Self {
            index: index.into(),
            ids,
            tenant_id: Some(tenant_id.into()),
        }
    }

    pub fn with_tenant(mut self, tenant_id: impl Into<String>) -> Self {
        self.tenant_id = Some(tenant_id.into());
        self
    }

    pub async fn handle(&self, search: &Search) -> Result<()> {
        search
            .engine()
            .delete_documents_scoped(&self.index, &self.ids, self.tenant_id.as_deref())
            .await
    }
}

#[cfg(feature = "search-queue")]
#[async_trait::async_trait]
impl Job for DeleteDocumentsJob {
    async fn handle(&self) -> Result<()> {
        let search = SEARCH_INSTANCE
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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

/// `FlushIndexJob` type for jobs.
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
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::query::SearchQuery;
    use serde_json::{json, Map};

    #[tokio::test]
    async fn delete_documents_job_respects_tenant_scope_and_serde_default() {
        let legacy: DeleteDocumentsJob =
            serde_json::from_str(r#"{"index":"products","ids":["1"]}"#).unwrap();
        assert_eq!(legacy.tenant_id, None);

        let search = Search::memory();
        let mut fa = Map::new();
        fa.insert("name".into(), json!("Alpha"));
        let mut fb = Map::new();
        fb.insert("name".into(), json!("Beta"));

        search
            .index_documents(
                "products",
                &[
                    SearchDocument::new("1", fa).with_scope("tenant", "t_a"),
                    SearchDocument::new("1", fb).with_scope("tenant", "t_b"),
                ],
            )
            .await
            .unwrap();

        let job = DeleteDocumentsJob::for_tenant("products", vec!["1".into()], "t_b");
        job.handle(&search).await.unwrap();

        let res_a = search
            .engine()
            .search(&SearchQuery::new("products", "").with_scope("tenant", "t_a"))
            .await
            .unwrap();
        assert_eq!(res_a.total, 1);

        let res_b = search
            .engine()
            .search(&SearchQuery::new("products", "").with_scope("tenant", "t_b"))
            .await
            .unwrap();
        assert_eq!(res_b.total, 0);

        let empty_tenant_job =
            DeleteDocumentsJob::new("products", vec!["1".into()]).with_tenant("   ");
        assert!(empty_tenant_job.handle(&search).await.is_err());
    }
}
