#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
use async_trait::async_trait;
#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
use serde_json::{json, Map, Value};
#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
use std::collections::HashMap;
#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
use std::time::Duration;
#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
use syathir_core::{Result, SyathirError};

#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
use crate::search::document::SearchDocument;
#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
use crate::search::engine::{
    composite_storage_id, extract_tenant_scope, SearchEngine, INTERNAL_DOC_ID_FIELD,
};
#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
use crate::search::query::{RawSearchResult, SearchQuery};

/// Enumeration of `ElasticsearchAuth` variants for elasticsearch.
#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
#[derive(Clone, Default)]
pub enum ElasticsearchAuth {
    #[default]
    None,
    ApiKey(String),
    Bearer(String),
    Basic {
        user: String,
        password: String,
    },
}

#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
impl std::fmt::Debug for ElasticsearchAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => write!(f, "ElasticsearchAuth::None"),
            Self::ApiKey(_) => write!(f, "ElasticsearchAuth::ApiKey([REDACTED])"),
            Self::Bearer(_) => write!(f, "ElasticsearchAuth::Bearer([REDACTED])"),
            Self::Basic { user, .. } => f
                .debug_struct("ElasticsearchAuth::Basic")
                .field("user", user)
                .field("password", &"[REDACTED]")
                .finish(),
        }
    }
}

/// Storage or driver implementation `ElasticsearchEngine` for elasticsearch.
#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
#[derive(Clone)]
pub struct ElasticsearchEngine {
    client: std::result::Result<reqwest::Client, String>,
    host: String,
    auth: ElasticsearchAuth,
    scope_fields: Vec<String>,
    refresh: String,
}

#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
pub(crate) fn validate_es_index(index: &str) -> Result<String> {
    let trimmed = index.trim().to_ascii_lowercase();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.starts_with('-')
        || trimmed.starts_with('_')
        || trimmed.starts_with('+')
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        return Err(SyathirError::Validation(format!(
            "Invalid Elasticsearch index name '{index}'"
        )));
    }
    Ok(trimmed)
}

#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
pub(crate) fn validate_es_field(field: &str) -> Result<&str> {
    let trimmed = field.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.starts_with('_')
        || trimmed.contains("..")
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    {
        return Err(SyathirError::Validation(format!(
            "Invalid Elasticsearch field name '{field}'"
        )));
    }
    Ok(trimmed)
}

#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
pub(crate) fn validate_es_scope_key(key: &str) -> Result<&str> {
    let trimmed = key.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(SyathirError::Validation(format!(
            "Invalid Elasticsearch scope key '{key}'"
        )));
    }
    Ok(trimmed)
}

#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
pub(crate) fn redact_err(err: reqwest::Error) -> String {
    err.without_url().to_string()
}

#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
impl ElasticsearchEngine {
    pub fn new(host: impl Into<String>, auth: ElasticsearchAuth) -> Self {
        let host_str = host.into().trim().trim_end_matches('/').to_string();
        let pool_idle: usize = syathir_core::env_parse("SEARCH_HTTP_POOL_IDLE", 16).unwrap_or(16);
        let refresh = syathir_core::env_or("SEARCH_ES_REFRESH", "wait_for");
        let lower_host = host_str.to_ascii_lowercase();
        let is_loopback = lower_host.contains("127.0.0.1")
            || lower_host.contains("localhost")
            || lower_host.contains("[::1]");
        let timeout_secs = syathir_core::env_parse("ELASTICSEARCH_TIMEOUT_SECS", 15u64)
            .unwrap_or(15)
            .max(1);
        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .pool_max_idle_per_host(pool_idle)
            .redirect(reqwest::redirect::Policy::none());
        if is_loopback {
            builder = builder.no_proxy();
        }
        let client = builder
            .build()
            .map_err(|e| format!("Failed to build Elasticsearch HTTP client: {e}"));
        Self {
            client,
            host: host_str,
            auth,
            scope_fields: vec!["tenant".to_string(), "tenant_id".to_string()],
            refresh: match refresh.trim() {
                "true" | "false" | "wait_for" => refresh.trim().to_string(),
                _ => "wait_for".to_string(),
            },
        }
    }

    pub fn with_scope_fields<I, S>(mut self, fields: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let parsed: Vec<String> = fields
            .into_iter()
            .map(Into::into)
            .filter(|s| !s.is_empty())
            .collect();
        if !parsed.is_empty() {
            self.scope_fields = parsed;
        }
        self
    }

    pub fn with_refresh(mut self, refresh: impl Into<String>) -> Self {
        let val = refresh.into();
        if matches!(val.trim(), "true" | "false" | "wait_for") {
            self.refresh = val.trim().to_string();
        }
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        let pool_idle: usize = syathir_core::env_parse("SEARCH_HTTP_POOL_IDLE", 16).unwrap_or(16);
        let lower_host = self.host.to_ascii_lowercase();
        let is_loopback = lower_host.contains("127.0.0.1")
            || lower_host.contains("localhost")
            || lower_host.contains("[::1]");
        let mut builder = reqwest::Client::builder()
            .timeout(timeout)
            .pool_max_idle_per_host(pool_idle)
            .redirect(reqwest::redirect::Policy::none());
        if is_loopback {
            builder = builder.no_proxy();
        }
        self.client = builder
            .build()
            .map_err(|e| format!("Failed to build Elasticsearch HTTP client: {e}"));
        self
    }

    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        self.client = Ok(client);
        self
    }

    #[cfg(feature = "elasticsearch")]
    pub fn with_api_key(host: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self::new(host, ElasticsearchAuth::ApiKey(api_key.into()))
    }

    #[cfg(feature = "elasticsearch")]
    pub fn with_basic_auth(
        host: impl Into<String>,
        user: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        Self::new(
            host,
            ElasticsearchAuth::Basic {
                user: user.into(),
                password: password.into(),
            },
        )
    }

    #[cfg(feature = "elasticsearch")]
    pub fn from_config(config: &syathir_core::config::SearchConfig) -> Self {
        let auth = if let Some(ref key) = config.elasticsearch_api_key {
            if key.starts_with("Bearer ") {
                ElasticsearchAuth::Bearer(key.trim_start_matches("Bearer ").to_string())
            } else {
                ElasticsearchAuth::ApiKey(key.clone())
            }
        } else if let (Some(ref user), Some(ref pass)) =
            (&config.elasticsearch_user, &config.elasticsearch_password)
        {
            ElasticsearchAuth::Basic {
                user: user.clone(),
                password: pass.clone(),
            }
        } else {
            ElasticsearchAuth::None
        };
        Self::new(&config.elasticsearch_url, auth)
    }

    #[cfg(feature = "opensearch")]
    pub(crate) fn host(&self) -> &str {
        &self.host
    }

    #[cfg(feature = "opensearch")]
    pub(crate) fn scope_fields(&self) -> &[String] {
        &self.scope_fields
    }

    #[cfg(feature = "opensearch")]
    pub(crate) fn refresh(&self) -> &str {
        &self.refresh
    }

    pub(crate) fn client(&self) -> Result<&reqwest::Client> {
        self.client
            .as_ref()
            .map_err(|e| SyathirError::Config(e.clone()))
    }

    pub(crate) fn request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder> {
        let url = format!("{}{}", self.host, path);
        let req = self.client()?.request(method, url);
        let req = match &self.auth {
            ElasticsearchAuth::None => req,
            ElasticsearchAuth::ApiKey(key) => {
                let header = if key.starts_with("ApiKey ") {
                    key.clone()
                } else {
                    format!("ApiKey {key}")
                };
                req.header("Authorization", header)
            }
            ElasticsearchAuth::Bearer(token) => {
                req.header("Authorization", format!("Bearer {token}"))
            }
            ElasticsearchAuth::Basic { user, password } => req.basic_auth(user, Some(password)),
        };
        Ok(req)
    }

    #[cfg(feature = "elasticsearch")]
    pub async fn ping(&self) -> Result<()> {
        let resp = self
            .request(reqwest::Method::GET, "/")?
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("Elasticsearch ping failed: {}", redact_err(e)))
            })?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(SyathirError::Internal(format!(
                "Elasticsearch ping returned HTTP {}",
                resp.status().as_u16()
            )))
        }
    }

    #[cfg(feature = "elasticsearch")]
    pub async fn create_index(&self, index: &str, body: Value) -> Result<()> {
        let idx = validate_es_index(index)?;
        let resp = self
            .request(reqwest::Method::PUT, &format!("/{idx}"))?
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "Elasticsearch create_index failed: {}",
                    e.without_url()
                ))
            })?;
        if resp.status().is_success() || resp.status().as_u16() == 400 {
            let text = crate::search::engine::read_http_error_bounded(resp).await;
            if text.contains("resource_already_exists_exception") || !text.contains("\"error\"") {
                return Ok(());
            }
            return Err(SyathirError::Internal(format!(
                "Elasticsearch create_index rejected: {text}"
            )));
        }
        let status = resp.status().as_u16();
        let text = crate::search::engine::read_http_error_bounded(resp).await;
        Err(SyathirError::Internal(format!(
            "Elasticsearch create_index HTTP {status}: {text}"
        )))
    }

    #[cfg(feature = "elasticsearch")]
    pub async fn delete_index(&self, index: &str) -> Result<()> {
        let idx = validate_es_index(index)?;
        let resp = self
            .request(reqwest::Method::DELETE, &format!("/{idx}"))?
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "Elasticsearch delete_index failed: {}",
                    e.without_url()
                ))
            })?;
        if resp.status().is_success() || resp.status().as_u16() == 404 {
            Ok(())
        } else {
            let status = resp.status().as_u16();
            let text = crate::search::engine::read_http_error_bounded(resp).await;
            Err(SyathirError::Internal(format!(
                "Elasticsearch delete_index HTTP {status}: {text}"
            )))
        }
    }

    #[cfg(feature = "elasticsearch")]
    pub async fn search_raw(&self, index: &str, dsl: Value) -> Result<Value> {
        let idx = validate_es_index(index)?;
        let resp = self
            .request(reqwest::Method::POST, &format!("/{idx}/_search"))?
            .json(&dsl)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "Elasticsearch search_raw failed: {}",
                    e.without_url()
                ))
            })?;
        let status = resp.status();
        let body: Value =
            crate::search::engine::read_http_json_bounded(resp, "Elasticsearch JSON decode error")
                .await?;
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "Elasticsearch search_raw HTTP {}: {}",
                status.as_u16(),
                body
            )));
        }
        Ok(body)
    }
}

#[cfg(any(feature = "elasticsearch", feature = "opensearch"))]
#[async_trait]
impl SearchEngine for ElasticsearchEngine {
    fn name(&self) -> &'static str {
        "elasticsearch"
    }

    async fn search(&self, query: &SearchQuery) -> Result<RawSearchResult> {
        let started = std::time::Instant::now();
        let idx = validate_es_index(&query.index)?;

        let mut must = Vec::new();
        let term = query.term.trim();
        if !term.is_empty() {
            must.push(json!({
                "simple_query_string": {
                    "query": term,
                    "default_operator": "AND",
                    "flags": "AND|OR|PHRASE|PREFIX",
                    "lenient": true
                }
            }));
        }

        let mut filter = Vec::new();
        for (scope_k, scope_v) in &query.scopes {
            let safe_k = validate_es_scope_key(scope_k)?;
            filter.push(json!({
                "term": { format!("_scopes.{safe_k}.keyword"): scope_v }
            }));
        }
        for (k, v) in &query.filters {
            let safe_k = validate_es_field(k)?;
            let field_key = if v.is_string() {
                format!("{safe_k}.keyword")
            } else {
                safe_k.to_string()
            };
            filter.push(json!({
                "term": { field_key: v }
            }));
        }

        let es_query = if must.is_empty() && filter.is_empty() {
            json!({ "match_all": {} })
        } else {
            json!({
                "bool": {
                    "must": must,
                    "filter": filter
                }
            })
        };

        let mut body = Map::new();
        body.insert("query".into(), es_query);
        body.insert("from".into(), json!(query.offset()));
        body.insert("size".into(), json!(query.per_page));
        body.insert("track_total_hits".into(), json!(true));

        if let Some(ref sort_field) = query.sort_field {
            let safe_sort = validate_es_field(sort_field)?;
            let order = if query.sort_ascending { "asc" } else { "desc" };
            body.insert("sort".into(), json!([{ safe_sort: { "order": order } }]));
        }

        let resp = self
            .request(reqwest::Method::POST, &format!("/{idx}/_search"))?
            .json(&Value::Object(body))
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("Elasticsearch search failed: {}", redact_err(e)))
            })?;

        if resp.status().as_u16() == 404 {
            return Ok(RawSearchResult::new(
                Vec::new(),
                0,
                query.page,
                query.per_page,
            ));
        }
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = crate::search::engine::read_http_error_bounded(resp).await;
            return Err(SyathirError::Internal(format!(
                "Elasticsearch search HTTP {status}: {text}"
            )));
        }

        let payload: Value = crate::search::engine::read_http_json_bounded(
            resp,
            "Elasticsearch response parse error",
        )
        .await?;

        let total = payload
            .pointer("/hits/total/value")
            .and_then(serde_json::Value::as_u64)
            .or_else(|| {
                payload
                    .pointer("/hits/total")
                    .and_then(serde_json::Value::as_u64)
            })
            .unwrap_or(0);

        let mut docs = Vec::new();
        if let Some(hits) = payload.pointer("/hits/hits").and_then(|v| v.as_array()) {
            for hit in hits {
                let mut fields = hit
                    .get("_source")
                    .and_then(|v| v.as_object())
                    .cloned()
                    .unwrap_or_default();
                let id = fields
                    .remove(INTERNAL_DOC_ID_FIELD)
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_else(|| {
                        hit.get("_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_string()
                    });
                let mut scopes = HashMap::new();
                if let Some(Value::Object(raw_scopes)) = fields.remove("_scopes") {
                    for (sk, sv) in raw_scopes {
                        if let Some(s) = sv.as_str() {
                            scopes.insert(sk, s.to_string());
                        }
                    }
                }
                docs.push(SearchDocument { id, scopes, fields });
            }
        }

        tracing::debug!(
            engine = "elasticsearch",
            op = "search",
            index = %idx,
            total = total,
            returned = docs.len(),
            duration_ms = started.elapsed().as_millis() as u64,
            "elasticsearch search"
        );
        Ok(RawSearchResult::new(
            docs,
            total,
            query.page,
            query.per_page,
        ))
    }

    async fn index_documents(&self, index: &str, docs: &[SearchDocument]) -> Result<()> {
        let started = std::time::Instant::now();
        let idx = validate_es_index(index)?;
        if docs.is_empty() {
            return Ok(());
        }

        let mut ndjson = String::with_capacity(docs.len() * 256);
        for doc in docs {
            let tenant = extract_tenant_scope(&doc.scopes, &self.scope_fields);
            let storage_id = composite_storage_id(&doc.id, tenant);
            let meta = json!({
                "index": {
                    "_index": idx,
                    "_id": storage_id
                }
            });
            let mut source = doc.fields.clone();
            source.remove(INTERNAL_DOC_ID_FIELD);
            source.remove("_scopes");
            if storage_id != doc.id {
                source.insert(INTERNAL_DOC_ID_FIELD.into(), Value::String(doc.id.clone()));
            }
            if !doc.scopes.is_empty() {
                let mut scope_map = Map::new();
                for (k, v) in &doc.scopes {
                    let safe_k = validate_es_scope_key(k)?;
                    scope_map.insert(safe_k.to_string(), Value::String(v.clone()));
                }
                source.insert("_scopes".into(), Value::Object(scope_map));
            }
            ndjson.push_str(&serde_json::to_string(&meta).map_err(|e| {
                SyathirError::Internal(format!("Bulk metadata serialize failed: {e}"))
            })?);
            ndjson.push('\n');
            ndjson.push_str(&serde_json::to_string(&Value::Object(source)).map_err(|e| {
                SyathirError::Internal(format!("Bulk document serialize failed: {e}"))
            })?);
            ndjson.push('\n');
        }

        let bulk_path = format!("/_bulk?refresh={}", self.refresh);
        let resp = self
            .request(reqwest::Method::POST, &bulk_path)?
            .header("Content-Type", "application/x-ndjson")
            .body(ndjson)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("Elasticsearch _bulk failed: {}", e.without_url()))
            })?;

        let status = resp.status();
        let body: Value =
            crate::search::engine::read_http_json_bounded(resp, "Elasticsearch _bulk parse error")
                .await?;
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "Elasticsearch _bulk HTTP {}: {}",
                status.as_u16(),
                body
            )));
        }
        if body.get("errors").and_then(serde_json::Value::as_bool) == Some(true) {
            return Err(SyathirError::Internal(format!(
                "Elasticsearch _bulk reported item errors: {body}"
            )));
        }
        tracing::debug!(
            engine = "elasticsearch",
            op = "bulk_index",
            index = %idx,
            docs = docs.len(),
            duration_ms = started.elapsed().as_millis() as u64,
            "elasticsearch bulk index"
        );
        Ok(())
    }

    async fn delete_documents(&self, index: &str, ids: &[String]) -> Result<()> {
        let idx = validate_es_index(index)?;
        if ids.is_empty() {
            return Ok(());
        }

        let mut ndjson = String::with_capacity(ids.len() * 64);
        for id in ids {
            let meta = json!({
                "delete": {
                    "_index": idx,
                    "_id": id
                }
            });
            ndjson.push_str(&serde_json::to_string(&meta).map_err(|e| {
                SyathirError::Internal(format!("Bulk delete serialize failed: {e}"))
            })?);
            ndjson.push('\n');
        }

        let bulk_path = format!("/_bulk?refresh={}", self.refresh);
        let resp = self
            .request(reqwest::Method::POST, &bulk_path)?
            .header("Content-Type", "application/x-ndjson")
            .body(ndjson)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "Elasticsearch bulk delete failed: {}",
                    e.without_url()
                ))
            })?;

        if !resp.status().is_success() && resp.status().as_u16() != 404 {
            let status = resp.status().as_u16();
            let text = crate::search::engine::read_http_error_bounded(resp).await;
            return Err(SyathirError::Internal(format!(
                "Elasticsearch bulk delete HTTP {status}: {text}"
            )));
        }

        // Also delete tenant-scoped documents stored under composite IDs whose logical ID
        // is recorded in `_syathir_doc_id`. `_delete_by_query` only accepts boolean refresh
        // (`true` or `false`), not `wait_for`.
        let query_refresh = if self.refresh == "wait_for" {
            "true"
        } else {
            self.refresh.as_str()
        };
        let dbq_path = format!("/{idx}/_delete_by_query?refresh={query_refresh}&conflicts=proceed");
        let dbq_payload = json!({
            "query": {
                "bool": {
                    "should": [
                        { "terms": { format!("{INTERNAL_DOC_ID_FIELD}.keyword"): ids } },
                        { "terms": { INTERNAL_DOC_ID_FIELD: ids } }
                    ],
                    "minimum_should_match": 1
                }
            }
        });
        let dbq_resp = self
            .request(reqwest::Method::POST, &dbq_path)?
            .json(&dbq_payload)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "Elasticsearch composite delete_by_query failed: {}",
                    e.without_url()
                ))
            })?;
        if !dbq_resp.status().is_success() && dbq_resp.status().as_u16() != 404 {
            let status = dbq_resp.status().as_u16();
            let text = crate::search::engine::read_http_error_bounded(dbq_resp).await;
            return Err(SyathirError::Internal(format!(
                "Elasticsearch composite delete_by_query HTTP {status}: {text}"
            )));
        }
        Ok(())
    }

    async fn delete_documents_scoped(
        &self,
        index: &str,
        ids: &[String],
        tenant_id: Option<&str>,
    ) -> Result<()> {
        let Some(raw_tid) = tenant_id else {
            return self.delete_documents(index, ids).await;
        };
        let tid = raw_tid.trim();
        if tid.is_empty() {
            return Err(SyathirError::Validation(
                "tenant_id must not be empty when performing a scoped delete".into(),
            ));
        }
        let idx = validate_es_index(index)?;
        if ids.is_empty() {
            return Ok(());
        }

        let mut target_ids = Vec::with_capacity(ids.len() * 2);
        for id in ids {
            let comp = composite_storage_id(id, Some(tid));
            target_ids.push(comp);
            target_ids.push(id.clone());
        }
        let mut should_clauses = Vec::with_capacity(self.scope_fields.len());
        for f in &self.scope_fields {
            let safe_f = validate_es_scope_key(f)?;
            should_clauses.push(json!({ "term": { format!("_scopes.{safe_f}.keyword"): tid } }));
        }
        let body = json!({
            "query": {
                "bool": {
                    "filter": [
                        { "ids": { "values": target_ids } }
                    ],
                    "should": should_clauses,
                    "minimum_should_match": 1
                }
            }
        });

        let query_refresh = if self.refresh == "wait_for" {
            "true"
        } else {
            &self.refresh
        };
        let resp = self
            .request(
                reqwest::Method::POST,
                &format!("/{idx}/_delete_by_query?refresh={query_refresh}"),
            )?
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "Elasticsearch scoped delete failed: {}",
                    e.without_url()
                ))
            })?;

        if !resp.status().is_success() && resp.status().as_u16() != 404 {
            let status = resp.status().as_u16();
            let text = crate::search::engine::read_http_error_bounded(resp).await;
            return Err(SyathirError::Internal(format!(
                "Elasticsearch scoped delete HTTP {status}: {text}"
            )));
        }
        Ok(())
    }

    async fn flush_index(&self, index: &str) -> Result<()> {
        let idx = validate_es_index(index)?;
        let resp = self
            .request(
                reqwest::Method::POST,
                &format!("/{idx}/_delete_by_query?refresh=true"),
            )?
            .json(&json!({ "query": { "match_all": {} } }))
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "Elasticsearch flush_index failed: {}",
                    e.without_url()
                ))
            })?;

        if resp.status().is_success() || resp.status().as_u16() == 404 {
            Ok(())
        } else {
            let status = resp.status().as_u16();
            let text = crate::search::engine::read_http_error_bounded(resp).await;
            Err(SyathirError::Internal(format!(
                "Elasticsearch flush_index HTTP {status}: {text}"
            )))
        }
    }
}

#[cfg(all(test, feature = "elasticsearch"))]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn test_validate_es_index_rejects_traversal_and_system_indices() {
        assert!(validate_es_index("products-v1").is_ok());
        assert!(validate_es_index("../etc").is_err());
        assert!(validate_es_index("_security").is_err());
        assert!(validate_es_index("").is_err());
        assert!(validate_es_field("_scopes.tenant").is_err());
        assert!(validate_es_field("price").is_ok());
    }

    #[tokio::test]
    async fn test_elasticsearch_bulk_and_search_e2e() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock1, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = sock1.read(&mut buf).await.unwrap();
            let req1 = String::from_utf8_lossy(&buf[..n]).to_string();
            let bulk_resp = r#"{"took":2,"errors":false,"items":[]}"#;
            let http1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                bulk_resp.len(),
                bulk_resp
            );
            sock1.write_all(http1.as_bytes()).await.unwrap();

            let (mut sock2, _) = listener.accept().await.unwrap();
            let n2 = sock2.read(&mut buf).await.unwrap();
            let req2 = String::from_utf8_lossy(&buf[..n2]).to_string();
            let search_resp = r#"{"hits":{"total":{"value":1},"hits":[{"_id":"42","_source":{"title":"Adhesive Tape","_scopes":{"tenant":"t1"}}}]}}"#;
            let http2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                search_resp.len(),
                search_resp
            );
            sock2.write_all(http2.as_bytes()).await.unwrap();
            (req1, req2)
        });

        let engine = ElasticsearchEngine::with_api_key(format!("http://{addr}"), "my-secret-key");
        let mut fields = Map::new();
        fields.insert("title".into(), json!("Adhesive Tape"));
        let doc = SearchDocument::new("42", fields).with_scope("tenant", "t1");
        engine.index_documents("products", &[doc]).await.unwrap();

        let q = SearchQuery::new("products", "tape").with_scope("tenant", "t1");
        let res = engine.search(&q).await.unwrap();
        assert_eq!(res.total, 1);
        assert_eq!(res.ids, vec!["42".to_string()]);
        assert_eq!(
            res.documents[0].scopes.get("tenant").map(String::as_str),
            Some("t1")
        );

        let (req1, req2) = server.await.unwrap();
        assert!(req1.contains("POST /_bulk?refresh=wait_for"));
        assert!(req1
            .to_ascii_lowercase()
            .contains("authorization: apikey my-secret-key"));
        assert!(req2.contains("POST /products/_search"));
    }

    #[tokio::test]
    async fn test_elasticsearch_rejects_invalid_scope_keys_and_strips_reserved_fields() {
        let engine = ElasticsearchEngine::with_api_key("http://127.0.0.1:1", "k");

        let bad_doc = SearchDocument::new("1", Map::new()).with_scope("bad.scope", "t1");
        let err = engine
            .index_documents("products", &[bad_doc])
            .await
            .unwrap_err();
        assert!(matches!(err, SyathirError::Validation(_)));

        let bad_scope_engine = ElasticsearchEngine::with_api_key("http://127.0.0.1:1", "k")
            .with_scope_fields(["tenant.injected"]);
        let err_del = bad_scope_engine
            .delete_documents_scoped("products", &["1".to_string()], Some("t1"))
            .await
            .unwrap_err();
        assert!(matches!(err_del, SyathirError::Validation(_)));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = r#"{"took":1,"errors":false,"items":[]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            req
        });

        let ok_engine = ElasticsearchEngine::with_api_key(format!("http://{addr}"), "k")
            .with_timeout(Duration::from_secs(5));
        let mut fields = Map::new();
        fields.insert("title".into(), json!("Clean"));
        fields.insert(INTERNAL_DOC_ID_FIELD.into(), json!("spoofed-id"));
        fields.insert("_scopes".into(), json!({"tenant": "spoofed"}));
        let doc = SearchDocument::new("doc-1", fields);
        ok_engine.index_documents("products", &[doc]).await.unwrap();

        let captured = server.await.unwrap();
        assert!(!captured.contains("spoofed-id"));
        assert!(!captured.contains("spoofed"));
    }
}
