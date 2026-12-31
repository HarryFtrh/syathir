use std::sync::Arc;
use syathir_core::Result;

use crate::search::document::{SearchDocument, Searchable};
use crate::search::engine::SearchEngine;
#[cfg(feature = "database-search")]
use crate::search::engines::DatabaseEngine;
#[cfg(feature = "meilisearch")]
use crate::search::engines::MeilisearchEngine;
use crate::search::engines::MemoryEngine;
#[cfg(feature = "elasticsearch")]
use crate::search::engines::{ElasticsearchAuth, ElasticsearchEngine};
#[cfg(feature = "opensearch")]
use crate::search::engines::{OpenSearchAuth, OpenSearchEngine};
use crate::search::query::{RawSearchResult, SearchQuery};

/// `Search` type for manager.
#[derive(Clone)]
pub struct Search {
    engine: Arc<dyn SearchEngine>,
}

impl Search {
    pub fn new(engine: Arc<dyn SearchEngine>) -> Self {
        Self { engine }
    }

    pub fn fake() -> (Self, Arc<crate::search::fake::SearchFake>) {
        let fake = Arc::new(crate::search::fake::SearchFake::new());
        let search = Self::new(fake.clone());
        (search, fake)
    }

    pub fn memory() -> Self {
        Self::new(Arc::new(MemoryEngine::new()))
    }

    #[cfg(feature = "database-search")]
    pub fn database(db: syathir_orm::DatabaseConnection) -> Self {
        Self::new(Arc::new(DatabaseEngine::new(db)))
    }

    #[cfg(feature = "database-search")]
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::database(db.conn.clone())
    }

    #[cfg(feature = "meilisearch")]
    pub fn meilisearch(host: impl Into<String>, api_key: Option<String>) -> Self {
        Self::new(Arc::new(MeilisearchEngine::new(host, api_key)))
    }

    #[cfg(feature = "elasticsearch")]
    pub fn elasticsearch(host: impl Into<String>, auth: ElasticsearchAuth) -> Self {
        Self::new(Arc::new(ElasticsearchEngine::new(host, auth)))
    }

    #[cfg(feature = "opensearch")]
    pub fn opensearch(host: impl Into<String>, auth: OpenSearchAuth) -> Self {
        Self::new(Arc::new(OpenSearchEngine::new(host, auth)))
    }

    #[cfg(feature = "database-search")]
    pub fn from_config_with_db(
        config: &syathir_core::config::SearchConfig,
        db: Option<&syathir_orm::Db>,
    ) -> Self {
        if config.driver.eq_ignore_ascii_case("database") {
            if let Some(db) = db {
                return Self::from_db(db);
            }
            tracing::warn!(
                "SEARCH_DRIVER is configured as 'database' without a DatabaseConnection; falling back to in-memory search."
            );
            return Self::memory();
        }
        Self::from_config(config)
    }

    pub fn from_config(config: &syathir_core::config::SearchConfig) -> Self {
        if config.driver.eq_ignore_ascii_case("database") {
            tracing::warn!(
                "SEARCH_DRIVER is configured as 'database'; call `Search::from_config_with_db(..., Some(&db))` or `Search::from_db(&db)`. Falling back to in-memory search."
            );
        }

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

        #[cfg(feature = "opensearch")]
        if config.driver.eq_ignore_ascii_case("opensearch") {
            return Self::new(Arc::new(OpenSearchEngine::from_config(config)));
        }

        #[cfg(not(feature = "opensearch"))]
        if config.driver.eq_ignore_ascii_case("opensearch") {
            tracing::warn!(
                "SEARCH_DRIVER is configured as 'opensearch' but the 'opensearch' Cargo feature is disabled. Falling back to in-memory search."
            );
        }

        #[cfg(feature = "elasticsearch")]
        if config.driver.eq_ignore_ascii_case("elasticsearch") {
            return Self::new(Arc::new(ElasticsearchEngine::from_config(config)));
        }

        #[cfg(not(feature = "elasticsearch"))]
        if config.driver.eq_ignore_ascii_case("elasticsearch") {
            tracing::warn!(
                "SEARCH_DRIVER is configured as 'elasticsearch' but the 'elasticsearch' Cargo feature is disabled. Falling back to in-memory search."
            );
        }

        let _ = config;
        Self::memory()
    }

    pub fn try_from_config(
        config: &syathir_core::config::SearchConfig,
    ) -> syathir_core::Result<Self> {
        let driver = config.driver.trim().to_ascii_lowercase();
        match driver.as_str() {
            "" | "memory" => Ok(Self::memory()),
            "meilisearch" => {
                #[cfg(feature = "meilisearch")]
                {
                    Ok(Self::meilisearch(&config.meilisearch_host, config.meilisearch_api_key.clone()))
                }
                #[cfg(not(feature = "meilisearch"))]
                {
                    Err(syathir_core::SyathirError::Config(
                        "SEARCH_DRIVER=meilisearch requires the `meilisearch` Cargo feature".into(),
                    ))
                }
            }
            "opensearch" => {
                #[cfg(feature = "opensearch")]
                {
                    Ok(Self::new(Arc::new(OpenSearchEngine::from_config(config))))
                }
                #[cfg(not(feature = "opensearch"))]
                {
                    Err(syathir_core::SyathirError::Config(
                        "SEARCH_DRIVER=opensearch requires the `opensearch` Cargo feature".into(),
                    ))
                }
            }
            "elasticsearch" => {
                #[cfg(feature = "elasticsearch")]
                {
                    Ok(Self::new(Arc::new(ElasticsearchEngine::from_config(config))))
                }
                #[cfg(not(feature = "elasticsearch"))]
                {
                    Err(syathir_core::SyathirError::Config(
                        "SEARCH_DRIVER=elasticsearch requires the `elasticsearch` Cargo feature".into(),
                    ))
                }
            }
            "database" => Err(syathir_core::SyathirError::Config(
                "SEARCH_DRIVER=database requires a database connection; use `Search::from_config_with_db(config, Some(&db))` or `Search::from_db(&db)` (feature `database-search`)".into(),
            )),
            other => Err(syathir_core::SyathirError::Config(format!(
                "Unsupported SEARCH_DRIVER '{other}'. Valid values for `try_from_config` are 'memory', 'meilisearch', 'opensearch', or 'elasticsearch' ('database' requires `from_config_with_db`)."
            ))),
        }
    }

    pub fn engine(&self) -> &Arc<dyn SearchEngine> {
        &self.engine
    }

    pub fn search_for<T: Searchable>(&self, term: impl Into<String>) -> SearchQuery {
        SearchQuery::for_entity::<T>(term)
    }

    pub async fn search(&self, query: &SearchQuery) -> Result<RawSearchResult> {
        self.engine.search(query).await
    }

    pub async fn index<T: Searchable>(&self, items: &[T]) -> Result<()> {
        let docs: Vec<SearchDocument> = items.iter().map(SearchDocument::from_searchable).collect();
        self.engine.index_documents(T::index_name(), &docs).await
    }

    pub async fn index_documents(&self, index: &str, docs: &[SearchDocument]) -> Result<()> {
        self.engine.index_documents(index, docs).await
    }

    pub async fn delete<T: Searchable>(&self, ids: &[String]) -> Result<()> {
        self.engine.delete_documents(T::index_name(), ids).await
    }

    pub async fn delete_scoped<T: Searchable>(
        &self,
        ids: &[String],
        tenant_id: Option<&str>,
    ) -> Result<()> {
        self.engine
            .delete_documents_scoped(T::index_name(), ids, tenant_id)
            .await
    }

    pub async fn delete_documents_scoped(
        &self,
        index: &str,
        ids: &[String],
        tenant_id: Option<&str>,
    ) -> Result<()> {
        self.engine
            .delete_documents_scoped(index, ids, tenant_id)
            .await
    }

    pub async fn flush<T: Searchable>(&self) -> Result<()> {
        self.engine.flush_index(T::index_name()).await
    }

    pub async fn flush_index(&self, index: &str) -> Result<()> {
        self.engine.flush_index(index).await
    }
}
