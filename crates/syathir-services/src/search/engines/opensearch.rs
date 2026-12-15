use async_trait::async_trait;
use serde_json::{json, Value};
use std::time::Duration;
use syathir_core::{Result, SyathirError};

use crate::search::document::SearchDocument;
use crate::search::engine::SearchEngine;
use crate::search::engines::elasticsearch::{
    redact_err, validate_es_field, validate_es_index, ElasticsearchAuth, ElasticsearchEngine,
};
use crate::search::query::{RawSearchResult, SearchQuery};

#[derive(Clone, Debug, Default)]
pub enum OpenSearchAuth {
    #[default]
    None,
    ApiKey(String),
    Bearer(String),
    Basic {
        user: String,
        password: String,
    },
}

impl From<OpenSearchAuth> for ElasticsearchAuth {
    fn from(auth: OpenSearchAuth) -> Self {
        match auth {
            OpenSearchAuth::None => ElasticsearchAuth::None,
            OpenSearchAuth::ApiKey(k) => ElasticsearchAuth::ApiKey(k),
            OpenSearchAuth::Bearer(t) => ElasticsearchAuth::Bearer(t),
            OpenSearchAuth::Basic { user, password } => ElasticsearchAuth::Basic { user, password },
        }
    }
}

#[derive(Clone)]
pub struct OpenSearchEngine {
    inner: ElasticsearchEngine,
    timeout: Duration,
    tls_insecure: bool,
}

impl OpenSearchEngine {
    pub fn new(host: impl Into<String>, auth: OpenSearchAuth) -> Self {
        let timeout = Duration::from_secs(
            syathir_core::env_parse("OPENSEARCH_TIMEOUT_SECS", 15u64).unwrap_or(15),
        );
        Self {
            inner: ElasticsearchEngine::new(host, auth.into()).with_timeout(timeout),
            timeout,
            tls_insecure: false,
        }
    }

    pub fn with_api_key(host: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self::new(host, OpenSearchAuth::ApiKey(api_key.into()))
    }

    pub fn with_bearer(host: impl Into<String>, token: impl Into<String>) -> Self {
        Self::new(host, OpenSearchAuth::Bearer(token.into()))
    }

    pub fn with_basic_auth(
        host: impl Into<String>,
        user: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        Self::new(
            host,
            OpenSearchAuth::Basic {
                user: user.into(),
                password: password.into(),
            },
        )
    }

    pub fn from_config(config: &syathir_core::config::SearchConfig) -> Self {
        let auth = if let Some(ref key) = config.opensearch_api_key {
            if key.starts_with("Bearer ") {
                OpenSearchAuth::Bearer(key.trim_start_matches("Bearer ").to_string())
            } else {
                OpenSearchAuth::ApiKey(key.clone())
            }
        } else if let (Some(ref user), Some(ref pass)) =
            (&config.opensearch_user, &config.opensearch_password)
        {
            OpenSearchAuth::Basic {
                user: user.clone(),
                password: pass.clone(),
            }
        } else {
            OpenSearchAuth::None
        };
        let mut engine = Self::new(&config.opensearch_url, auth);
        if config.opensearch_tls_insecure {
            engine = engine.with_insecure_tls(true);
        }
        engine
    }

    /// Allow self-signed TLS certificates (useful for OpenSearch's default HTTPS dev containers).
    /// Do NOT enable in production unless connecting over a private trusted network.
    pub fn with_insecure_tls(mut self, allow_insecure: bool) -> Self {
        self.tls_insecure = allow_insecure;
        let pool_idle: usize = syathir_core::env_parse("SEARCH_HTTP_POOL_IDLE", 16).unwrap_or(16);
        let mut builder = reqwest::Client::builder()
            .timeout(self.timeout)
            .pool_max_idle_per_host(pool_idle);
        if allow_insecure {
            builder = builder.danger_accept_invalid_certs(true);
        }
        if let Ok(client) = builder.build() {
            self.inner = self.inner.with_client(client);
        }
        self
    }

    pub fn with_scope_fields<I, S>(mut self, fields: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.inner = self.inner.with_scope_fields(fields);
        self
    }

    pub fn with_refresh(mut self, refresh: impl Into<String>) -> Self {
        self.inner = self.inner.with_refresh(refresh);
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        let tls_insecure = self.tls_insecure;
        self.with_insecure_tls(tls_insecure)
    }

    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        self.inner = self.inner.with_client(client);
        self
    }

    pub async fn ping(&self) -> Result<()> {
        self.inner.ping().await
    }

    pub async fn cluster_health(&self) -> Result<Value> {
        let resp = self
            .inner
            .request(reqwest::Method::GET, "/_cluster/health")
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch cluster_health failed: {}", redact_err(&e))))?;
        let status = resp.status();
        let body: Value = resp
            .json()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch cluster_health decode error: {e}")))?;
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "OpenSearch cluster_health HTTP {}: {body}",
                status.as_u16()
            )));
        }
        Ok(body)
    }

    pub async fn create_index(&self, index: &str, body: Value) -> Result<()> {
        self.inner.create_index(index, body).await
    }

    pub async fn delete_index(&self, index: &str) -> Result<()> {
        self.inner.delete_index(index).await
    }

    pub async fn put_mapping(&self, index: &str, mapping: Value) -> Result<Value> {
        let idx = validate_es_index(index)?;
        let resp = self
            .inner
            .request(reqwest::Method::PUT, &format!("/{idx}/_mapping"))
            .json(&mapping)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch put_mapping failed: {}", redact_err(&e))))?;
        let status = resp.status();
        let body: Value = resp
            .json()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch put_mapping decode error: {e}")))?;
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "OpenSearch put_mapping HTTP {}: {body}",
                status.as_u16()
            )));
        }
        Ok(body)
    }

    pub async fn get_mapping(&self, index: &str) -> Result<Value> {
        let idx = validate_es_index(index)?;
        let resp = self
            .inner
            .request(reqwest::Method::GET, &format!("/{idx}/_mapping"))
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch get_mapping failed: {}", redact_err(&e))))?;
        let status = resp.status();
        let body: Value = resp
            .json()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch get_mapping decode error: {e}")))?;
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "OpenSearch get_mapping HTTP {}: {body}",
                status.as_u16()
            )));
        }
        Ok(body)
    }

    pub async fn set_alias(&self, index: &str, alias: &str) -> Result<Value> {
        let idx = validate_es_index(index)?;
        let al = validate_es_index(alias)?;
        let payload = json!({
            "actions": [
                { "add": { "index": idx, "alias": al } }
            ]
        });
        let resp = self
            .inner
            .request(reqwest::Method::POST, "/_aliases")
            .json(&payload)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch set_alias failed: {}", redact_err(&e))))?;
        let status = resp.status();
        let body: Value = resp
            .json()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch set_alias decode error: {e}")))?;
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "OpenSearch set_alias HTTP {}: {body}",
                status.as_u16()
            )));
        }
        Ok(body)
    }

    pub async fn reindex(&self, source_index: &str, dest_index: &str) -> Result<Value> {
        let src = validate_es_index(source_index)?;
        let dst = validate_es_index(dest_index)?;
        let payload = json!({
            "source": { "index": src },
            "dest": { "index": dst }
        });
        let resp = self
            .inner
            .request(reqwest::Method::POST, "/_reindex?refresh=true")
            .json(&payload)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch reindex failed: {}", redact_err(&e))))?;
        let status = resp.status();
        let body: Value = resp
            .json()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch reindex decode error: {e}")))?;
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "OpenSearch reindex HTTP {}: {body}",
                status.as_u16()
            )));
        }
        Ok(body)
    }

    pub async fn count(&self, index: &str, query: Option<Value>) -> Result<u64> {
        let idx = validate_es_index(index)?;
        let mut req = self.inner.request(reqwest::Method::POST, &format!("/{idx}/_count"));
        if let Some(q) = query {
            req = req.json(&json!({ "query": q }));
        }
        let resp = req
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch count failed: {}", redact_err(&e))))?;
        let status = resp.status();
        let body: Value = resp
            .json()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch count decode error: {e}")))?;
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "OpenSearch count HTTP {}: {body}",
                status.as_u16()
            )));
        }
        Ok(body.get("count").and_then(|v| v.as_u64()).unwrap_or(0))
    }

    pub async fn search_raw(&self, index: &str, dsl: Value) -> Result<Value> {
        self.inner.search_raw(index, dsl).await
    }

    pub async fn bulk_raw(&self, ndjson: String) -> Result<Value> {
        let resp = self
            .inner
            .request(reqwest::Method::POST, "/_bulk?refresh=wait_for")
            .header("Content-Type", "application/x-ndjson")
            .body(ndjson)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch bulk_raw failed: {}", redact_err(&e))))?;
        let status = resp.status();
        let body: Value = resp
            .json()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch bulk_raw decode error: {e}")))?;
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "OpenSearch bulk_raw HTTP {}: {body}",
                status.as_u16()
            )));
        }
        Ok(body)
    }

    /// Build an OpenSearch native `knn` query DSL body (for vector / semantic / RAG search).
    pub fn build_knn_dsl(
        vector_field: &str,
        vector: &[f32],
        k: usize,
        filter: Option<Value>,
    ) -> Result<Value> {
        let field = validate_es_field(vector_field)?;
        if vector.is_empty() {
            return Err(SyathirError::Validation(
                "OpenSearch k-NN query vector cannot be empty".into(),
            ));
        }
        let k = k.max(1);
        let mut knn_obj = serde_json::Map::new();
        knn_obj.insert("vector".into(), json!(vector));
        knn_obj.insert("k".into(), json!(k));
        if let Some(f) = filter {
            knn_obj.insert("filter".into(), f);
        }
        Ok(json!({
            "size": k,
            "query": {
                "knn": {
                    field: Value::Object(knn_obj)
                }
            }
        }))
    }

    /// Execute an OpenSearch native k-NN vector search (supports optional pre-filter for multi-tenant RAG).
    pub async fn knn_search(
        &self,
        index: &str,
        vector_field: &str,
        vector: &[f32],
        k: usize,
        filter: Option<Value>,
    ) -> Result<Value> {
        let dsl = Self::build_knn_dsl(vector_field, vector, k, filter)?;
        self.search_raw(index, dsl).await
    }

    /// Execute an OpenSearch SQL plugin query (`POST /_plugins/_sql`).
    pub async fn sql_query(&self, sql: &str) -> Result<Value> {
        let resp = self
            .inner
            .request(reqwest::Method::POST, "/_plugins/_sql")
            .json(&json!({ "query": sql }))
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch sql_query failed: {}", redact_err(&e))))?;
        let status = resp.status();
        let body: Value = resp
            .json()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch sql_query decode error: {e}")))?;
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "OpenSearch sql_query HTTP {}: {body}",
                status.as_u16()
            )));
        }
        Ok(body)
    }

    /// Execute an OpenSearch PPL (Piped Processing Language) query (`POST /_plugins/_ppl`).
    pub async fn ppl_query(&self, ppl: &str) -> Result<Value> {
        let resp = self
            .inner
            .request(reqwest::Method::POST, "/_plugins/_ppl")
            .json(&json!({ "query": ppl }))
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch ppl_query failed: {}", redact_err(&e))))?;
        let status = resp.status();
        let body: Value = resp
            .json()
            .await
            .map_err(|e| SyathirError::Internal(format!("OpenSearch ppl_query decode error: {e}")))?;
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "OpenSearch ppl_query HTTP {}: {body}",
                status.as_u16()
            )));
        }
        Ok(body)
    }
}

#[async_trait]
impl SearchEngine for OpenSearchEngine {
    fn name(&self) -> &'static str {
        "opensearch"
    }

    async fn search(&self, query: &SearchQuery) -> Result<RawSearchResult> {
        self.inner.search(query).await
    }

    async fn index_documents(&self, index: &str, docs: &[SearchDocument]) -> Result<()> {
        self.inner.index_documents(index, docs).await
    }

    async fn delete_documents(&self, index: &str, ids: &[String]) -> Result<()> {
        self.inner.delete_documents(index, ids).await
    }

    async fn delete_documents_scoped(
        &self,
        index: &str,
        ids: &[String],
        tenant_id: Option<&str>,
    ) -> Result<()> {
        self.inner.delete_documents_scoped(index, ids, tenant_id).await
    }

    async fn flush_index(&self, index: &str) -> Result<()> {
        self.inner.flush_index(index).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_opensearch_engine_name_and_from_config() {
        let cfg = syathir_core::config::SearchConfig {
            driver: "opensearch".into(),
            opensearch_url: "https://localhost:9200".into(),
            opensearch_user: Some("admin".into()),
            opensearch_password: Some("StrongPass#123".into()),
            opensearch_tls_insecure: true,
            ..Default::default()
        };

        let engine = OpenSearchEngine::from_config(&cfg);
        assert_eq!(engine.name(), "opensearch");
        assert!(engine.tls_insecure);
    }

    #[test]
    fn test_opensearch_knn_dsl_builder_with_filter() {
        let dsl = OpenSearchEngine::build_knn_dsl(
            "embedding",
            &[0.1, 0.2, 0.3],
            5,
            Some(json!({ "term": { "_scopes.tenant.keyword": "t1" } })),
        )
        .expect("valid knn dsl");
        assert_eq!(dsl["size"], 5);
        assert_eq!(dsl["query"]["knn"]["embedding"]["k"], 5);
        assert_eq!(
            dsl["query"]["knn"]["embedding"]["filter"]["term"]["_scopes.tenant.keyword"],
            "t1"
        );
    }

    #[test]
    fn test_opensearch_knn_dsl_rejects_empty_vector_and_bad_field() {
        assert!(OpenSearchEngine::build_knn_dsl("embedding", &[], 5, None).is_err());
        assert!(OpenSearchEngine::build_knn_dsl("_invalid", &[0.1], 5, None).is_err());
    }
}
