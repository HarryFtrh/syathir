#[cfg(feature = "meilisearch")]
use async_trait::async_trait;
#[cfg(feature = "meilisearch")]
use serde_json::json;
#[cfg(feature = "meilisearch")]
use syathir_core::{Result, SyathirError};

#[cfg(feature = "meilisearch")]
use crate::search::document::SearchDocument;
#[cfg(feature = "meilisearch")]
use crate::search::engine::{
    composite_storage_id, extract_tenant_scope, SearchEngine, INTERNAL_DOC_ID_FIELD,
};
#[cfg(feature = "meilisearch")]
use crate::search::query::{RawSearchResult, SearchQuery};

/// Storage or driver implementation `MeilisearchEngine` for meilisearch.
#[cfg(feature = "meilisearch")]
#[derive(Clone)]
pub struct MeilisearchEngine {
    client: std::result::Result<reqwest::Client, String>,
    host: String,
    api_key: Option<String>,
    scope_fields: Vec<String>,
}

#[cfg(feature = "meilisearch")]
impl MeilisearchEngine {
    pub fn new(host: impl Into<String>, api_key: Option<String>) -> Self {
        let pool_idle: usize = syathir_core::env_parse("SEARCH_HTTP_POOL_IDLE", 16).unwrap_or(16);
        let timeout_secs = syathir_core::env_parse("MEILISEARCH_TIMEOUT_SECS", 15u64)
            .unwrap_or(15)
            .max(1);
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(timeout_secs))
            .pool_max_idle_per_host(pool_idle)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("Failed to build Meilisearch HTTP client: {e}"));
        Self {
            client,
            host: host.into().trim_end_matches('/').to_string(),
            api_key: api_key
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty()),
            scope_fields: vec!["tenant".to_string(), "tenant_id".to_string()],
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

    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        let pool_idle: usize = syathir_core::env_parse("SEARCH_HTTP_POOL_IDLE", 16).unwrap_or(16);
        self.client = reqwest::Client::builder()
            .timeout(timeout)
            .pool_max_idle_per_host(pool_idle)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("Failed to build Meilisearch HTTP client: {e}"));
        self
    }

    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        self.client = Ok(client);
        self
    }

    fn request_builder(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder> {
        let client = self
            .client
            .as_ref()
            .map_err(|e| SyathirError::Config(e.clone()))?;
        let url = format!("{}{}", self.host, path);
        let mut builder = client.request(method, url);
        if let Some(ref key) = self.api_key {
            let auth_header = if key.starts_with("Bearer ") {
                key.clone()
            } else {
                format!("Bearer {key}")
            };
            builder = builder.header("Authorization", auth_header);
        }
        Ok(builder)
    }

    /// Update Meilisearch index settings (e.g. `filterableAttributes`, `sortableAttributes`,
    /// `searchableAttributes`) and return the enqueued `taskUid`.
    pub async fn update_settings(&self, index: &str, settings: serde_json::Value) -> Result<u64> {
        let idx = validate_index_name(index)?;
        let resp = self
            .request_builder(reqwest::Method::PATCH, &format!("/indexes/{idx}/settings"))?
            .json(&settings)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "Meilisearch update_settings failed: {}",
                    e.without_url()
                ))
            })?;
        let status = resp.status();
        let body: serde_json::Value = crate::search::engine::read_http_json_bounded(
            resp,
            "Meilisearch update_settings decode",
        )
        .await?;
        if !status.is_success() {
            return Err(SyathirError::Internal(format!(
                "Meilisearch update_settings HTTP {}: {body}",
                status.as_u16()
            )));
        }
        Ok(body
            .get("taskUid")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0))
    }

    /// Convenience helper to configure `filterableAttributes` (automatically including `id`,
    /// `_syathir_doc_id`, `_scopes.tenant`, `_scopes.tenant_id`, and all configured `scope_fields`)
    /// and `sortableAttributes` on an index, waiting until the Meilisearch task finishes.
    pub async fn configure_filterable_and_sortable(
        &self,
        index: &str,
        filterable: &[&str],
        sortable: &[&str],
    ) -> Result<()> {
        let mut filter_list: Vec<String> = filterable
            .iter()
            .map(std::string::ToString::to_string)
            .collect();
        let mut push_unique = |attr: String| {
            if !filter_list.iter().any(|f| f == &attr) {
                filter_list.push(attr);
            }
        };
        push_unique("id".to_string());
        push_unique(INTERNAL_DOC_ID_FIELD.to_string());
        push_unique("_scopes.tenant".to_string());
        push_unique("_scopes.tenant_id".to_string());
        for sf in &self.scope_fields {
            push_unique(format!("_scopes.{sf}"));
        }
        let uid = self
            .update_settings(
                index,
                json!({
                    "filterableAttributes": filter_list,
                    "sortableAttributes": sortable,
                }),
            )
            .await?;
        self.wait_for_task(uid, std::time::Duration::from_secs(15))
            .await
    }

    /// Poll `/tasks/{task_uid}` until the task succeeds, fails, or times out.
    pub async fn wait_for_task(&self, task_uid: u64, timeout: std::time::Duration) -> Result<()> {
        let now = std::time::Instant::now();
        let deadline = now.checked_add(timeout).unwrap_or_else(|| {
            now.checked_add(std::time::Duration::from_secs(315_360_000))
                .unwrap_or(now)
        });
        loop {
            let resp = self
                .request_builder(reqwest::Method::GET, &format!("/tasks/{task_uid}"))?
                .send()
                .await
                .map_err(|e| {
                    SyathirError::Internal(format!(
                        "Meilisearch wait_for_task failed: {}",
                        e.without_url()
                    ))
                })?;
            let body: serde_json::Value =
                crate::search::engine::read_http_json_bounded(resp, "Meilisearch task decode")
                    .await?;
            match body.get("status").and_then(|v| v.as_str()) {
                Some("succeeded") => return Ok(()),
                Some("failed" | "canceled") => {
                    return Err(SyathirError::Internal(format!(
                        "Meilisearch task {task_uid} failed: {body}"
                    )));
                }
                _ => {
                    if std::time::Instant::now() >= deadline {
                        return Err(SyathirError::Internal(format!(
                            "Meilisearch task {task_uid} timed out after {}s",
                            timeout.as_secs()
                        )));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            }
        }
    }
}

#[cfg(feature = "meilisearch")]
fn validate_index_name(index: &str) -> Result<&str> {
    let trimmed = index.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(SyathirError::Validation(format!(
            "Invalid Meilisearch index name '{index}': must be non-empty ASCII alphanumeric, '-', or '_'"
        )));
    }
    Ok(trimmed)
}

#[cfg(feature = "meilisearch")]
fn validate_meili_scope_key(key: &str) -> Result<&str> {
    let trimmed = key.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(SyathirError::Validation(format!(
            "Invalid Meilisearch scope key '{key}'"
        )));
    }
    Ok(trimmed)
}

#[cfg(feature = "meilisearch")]
fn validate_meili_field(field: &str) -> Result<&str> {
    let trimmed = field.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.starts_with('_')
        || trimmed.contains("..")
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
    {
        return Err(SyathirError::Validation(format!(
            "Invalid Meilisearch field name '{field}'"
        )));
    }
    Ok(trimmed)
}

#[cfg(feature = "meilisearch")]
#[async_trait]
impl SearchEngine for MeilisearchEngine {
    fn name(&self) -> &'static str {
        "meilisearch"
    }

    async fn search(&self, query: &SearchQuery) -> Result<RawSearchResult> {
        let index = validate_index_name(&query.index)?;
        let path = format!("/indexes/{index}/search");

        let mut filter_parts = Vec::new();
        for (k, v) in &query.scopes {
            let clean_k = validate_meili_scope_key(k)?;
            let escaped_v = v.replace('\\', "\\\\").replace('\'', "\\'");
            filter_parts.push(format!("_scopes.{clean_k} = '{escaped_v}'"));
        }
        for (k, v) in &query.filters {
            let clean_k = validate_meili_field(k)?;
            if let Some(s) = v.as_str() {
                let escaped_s = s.replace('\\', "\\\\").replace('\'', "\\'");
                filter_parts.push(format!("{clean_k} = '{escaped_s}'"));
            } else if v.is_number() || v.is_boolean() {
                filter_parts.push(format!("{clean_k} = {v}"));
            } else {
                return Err(SyathirError::Validation(format!(
                    "Unsupported Meilisearch filter value for '{k}': expected string, number, or boolean"
                )));
            }
        }

        let mut body = json!({
            "q": query.term,
            "offset": query.offset(),
            "limit": query.per_page,
        });

        if !filter_parts.is_empty() {
            body["filter"] = json!(filter_parts.join(" AND "));
        }

        if let Some(ref sort_col) = query.sort_field {
            let safe_sort = validate_meili_field(sort_col)?;
            let dir = if query.sort_ascending { "asc" } else { "desc" };
            body["sort"] = json!([format!("{}:{}", safe_sort, dir)]);
        }

        let resp = self
            .request_builder(reqwest::Method::POST, &path)?
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("Meilisearch request failed: {}", e.without_url()))
            })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = crate::search::engine::read_http_error_bounded(resp).await;
            return Err(SyathirError::Internal(format!(
                "Meilisearch error ({status}): {err_text}"
            )));
        }

        let resp_json: serde_json::Value =
            crate::search::engine::read_http_json_bounded(resp, "Invalid Meilisearch JSON").await?;

        let empty_hits = Vec::new();
        let hits_arr = resp_json["hits"].as_array().unwrap_or(&empty_hits);
        let total = resp_json["totalHits"]
            .as_u64()
            .or_else(|| resp_json["estimatedTotalHits"].as_u64())
            .unwrap_or(hits_arr.len() as u64);

        let mut documents = Vec::new();
        for hit in hits_arr {
            if let Some(obj) = hit.as_object() {
                let scopes_val = obj.get("_scopes").cloned().unwrap_or_else(|| json!({}));
                let scopes = serde_json::from_value(scopes_val).unwrap_or_default();

                let mut fields = obj.clone();
                fields.remove("_scopes");
                let restored_id = fields
                    .remove(INTERNAL_DOC_ID_FIELD)
                    .and_then(|v| v.as_str().map(str::to_string));
                let id = restored_id.clone().unwrap_or_else(|| {
                    obj.get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string()
                });
                if restored_id.is_some() {
                    fields.insert("id".to_string(), json!(id));
                }

                documents.push(SearchDocument { id, scopes, fields });
            }
        }

        Ok(RawSearchResult::new(
            documents,
            total,
            query.page,
            query.per_page,
        ))
    }

    async fn index_documents(&self, index: &str, docs: &[SearchDocument]) -> Result<()> {
        let index = validate_index_name(index)?;
        let path = format!("/indexes/{index}/documents");

        let mut payload = Vec::new();
        for doc in docs {
            let mut clean_scopes = serde_json::Map::with_capacity(doc.scopes.len());
            for (k, v) in &doc.scopes {
                let clean_k = validate_meili_scope_key(k)?;
                clean_scopes.insert(clean_k.to_string(), json!(v));
            }
            let tenant = extract_tenant_scope(&doc.scopes, &self.scope_fields);
            let storage_id = composite_storage_id(&doc.id, tenant);
            let mut item = doc.fields.clone();
            item.remove(INTERNAL_DOC_ID_FIELD);
            item.remove("_scopes");
            item.insert("id".to_string(), json!(storage_id));
            if storage_id != doc.id {
                item.insert(INTERNAL_DOC_ID_FIELD.to_string(), json!(doc.id));
            }
            item.insert(
                "_scopes".to_string(),
                serde_json::Value::Object(clean_scopes),
            );
            payload.push(item);
        }

        let resp = self
            .request_builder(reqwest::Method::POST, &path)?
            .json(&payload)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("Meilisearch indexing failed: {}", e.without_url()))
            })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = crate::search::engine::read_http_error_bounded(resp).await;
            return Err(SyathirError::Internal(format!(
                "Meilisearch indexing error ({status}): {err_text}"
            )));
        }

        Ok(())
    }

    async fn delete_documents(&self, index: &str, ids: &[String]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let index = validate_index_name(index)?;
        let path = format!("/indexes/{index}/documents/delete-batch");

        let resp = self
            .request_builder(reqwest::Method::POST, &path)?
            .json(ids)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("Meilisearch delete failed: {}", e.without_url()))
            })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = crate::search::engine::read_http_error_bounded(resp).await;
            return Err(SyathirError::Internal(format!(
                "Meilisearch delete error ({status}): {err_text}"
            )));
        }

        // Also delete any tenant-scoped documents indexed under composite storage IDs
        // whose original logical ID is stored in `_syathir_doc_id`.
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let id_list = ids
            .iter()
            .map(|id| format!("\"{}\"", esc(id)))
            .collect::<Vec<_>>()
            .join(", ");
        let filter_path = format!("/indexes/{index}/documents/delete");
        let filter_body = json!({
            "filter": format!("{INTERNAL_DOC_ID_FIELD} IN [{id_list}]")
        });
        let filter_resp = self
            .request_builder(reqwest::Method::POST, &filter_path)?
            .json(&filter_body)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "Meilisearch composite delete failed: {}",
                    e.without_url()
                ))
            })?;
        if !filter_resp.status().is_success() {
            let status = filter_resp.status();
            let err_text = crate::search::engine::read_http_error_bounded(filter_resp).await;
            // Indexes without `_syathir_doc_id` in `filterableAttributes` return 400
            // `invalid_search_filter`; tolerate that only for non-tenant indexes.
            if !(status.as_u16() == 400 && err_text.contains("invalid_search_filter")) {
                return Err(SyathirError::Internal(format!(
                    "Meilisearch composite delete error ({status}): {err_text}"
                )));
            }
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
        if ids.is_empty() {
            return Ok(());
        }
        let index = validate_index_name(index)?;
        let path = format!("/indexes/{index}/documents/delete");
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let mut target_ids = Vec::with_capacity(ids.len() * 2);
        for id in ids {
            let comp = composite_storage_id(id, Some(tid));
            target_ids.push(format!("\"{}\"", esc(&comp)));
            target_ids.push(format!("\"{}\"", esc(id)));
        }
        let id_list = target_ids.join(", ");
        let mut scope_clauses = Vec::with_capacity(self.scope_fields.len());
        for f in &self.scope_fields {
            let clean_f = validate_meili_scope_key(f)?;
            scope_clauses.push(format!("_scopes.{clean_f} = \"{}\"", esc(tid)));
        }
        let scope_clauses = scope_clauses.join(" OR ");
        let filter = format!("({scope_clauses}) AND id IN [{id_list}]");
        let body = json!({ "filter": filter });

        let resp = self
            .request_builder(reqwest::Method::POST, &path)?
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "Meilisearch scoped delete failed: {}",
                    e.without_url()
                ))
            })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = crate::search::engine::read_http_error_bounded(resp).await;
            return Err(SyathirError::Internal(format!(
                "Meilisearch scoped delete error ({status}): {err_text}"
            )));
        }

        Ok(())
    }

    async fn flush_index(&self, index: &str) -> Result<()> {
        let index = validate_index_name(index)?;
        let path = format!("/indexes/{index}/documents");

        let resp = self
            .request_builder(reqwest::Method::DELETE, &path)?
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("Meilisearch flush failed: {}", e.without_url()))
            })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = crate::search::engine::read_http_error_bounded(resp).await;
            return Err(SyathirError::Internal(format!(
                "Meilisearch flush error ({status}): {err_text}"
            )));
        }

        Ok(())
    }
}

#[cfg(all(test, feature = "meilisearch"))]
mod tests {
    use super::*;

    #[test]
    fn test_meilisearch_request_builder_authorization_header() {
        let engine = MeilisearchEngine::new(
            "http://localhost:7700",
            Some("my-super-secret-api-key-999".into()),
        );
        let req = engine
            .request_builder(reqwest::Method::GET, "/indexes")
            .unwrap()
            .build()
            .unwrap();
        let auth = req
            .headers()
            .get("Authorization")
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(auth, "Bearer my-super-secret-api-key-999");
        assert!(!auth.contains("******"));

        let engine_bearer = MeilisearchEngine::new(
            "http://localhost:7700",
            Some("Bearer custom-master-token".into()),
        );
        let req_bearer = engine_bearer
            .request_builder(reqwest::Method::GET, "/indexes")
            .unwrap()
            .build()
            .unwrap();
        let auth_bearer = req_bearer
            .headers()
            .get("Authorization")
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(auth_bearer, "Bearer custom-master-token");

        let engine_none = MeilisearchEngine::new("http://localhost:7700", None);
        let req_none = engine_none
            .request_builder(reqwest::Method::GET, "/indexes")
            .unwrap()
            .build()
            .unwrap();
        assert!(req_none.headers().get("Authorization").is_none());

        let engine_blank = MeilisearchEngine::new("http://localhost:7700", Some("   ".into()));
        let req_blank = engine_blank
            .request_builder(reqwest::Method::GET, "/indexes")
            .unwrap()
            .build()
            .unwrap();
        assert!(req_blank.headers().get("Authorization").is_none());
    }

    #[test]
    fn test_meilisearch_validators_reject_injection_and_internal_fields() {
        assert!(validate_index_name("products_2026-v1").is_ok());
        for bad_idx in ["", "   ", "../admin", "idx/tasks", "idx?foo=1", "idx name"] {
            assert!(
                validate_index_name(bad_idx).is_err(),
                "index name `{bad_idx}` must be rejected"
            );
        }

        assert!(validate_meili_scope_key("tenant_id").is_ok());
        for bad_scope in [
            "",
            "tenant\" OR id=1",
            "tenant.id",
            "tenant-id",
            &"a".repeat(65),
        ] {
            assert!(
                validate_meili_scope_key(bad_scope).is_err(),
                "scope key `{bad_scope}` must be rejected"
            );
        }

        assert!(validate_meili_field("customer.name").is_ok());
        for bad_field in [
            "",
            "_scopes",
            "_scopes.tenant",
            "_syathir_doc_id",
            "a..b",
            "price\" OR 1=1",
            &"f".repeat(129),
        ] {
            assert!(
                validate_meili_field(bad_field).is_err(),
                "field `{bad_field}` must be rejected"
            );
        }
    }

    #[tokio::test]
    async fn test_meilisearch_delete_documents_scoped_fails_closed_on_empty_tenant() {
        let engine = MeilisearchEngine::new("http://127.0.0.1:7700", None);
        for empty_tenant in ["", "   "] {
            let err = engine
                .delete_documents_scoped("products", &["doc-1".to_string()], Some(empty_tenant))
                .await
                .unwrap_err();
            assert!(
                matches!(err, SyathirError::Validation(_)),
                "empty tenant `{empty_tenant}` must fail closed with Validation"
            );
        }
    }

    #[tokio::test]
    async fn test_meilisearch_rejects_invalid_scope_keys_on_index_and_scoped_delete() {
        let engine = MeilisearchEngine::new("http://127.0.0.1:7700", None)
            .with_scope_fields(["tenant\" OR 1=1"]);

        let del_err = engine
            .delete_documents_scoped("products", &["doc-1".to_string()], Some("t1"))
            .await
            .unwrap_err();
        assert!(matches!(del_err, SyathirError::Validation(_)));

        let mut fields = serde_json::Map::new();
        fields.insert("name".to_string(), serde_json::json!("Widget"));
        let mut bad_doc =
            crate::search::SearchDocument::new("doc-1", fields).with_scope("tenant.id", "t1");
        let idx_err = engine
            .index_documents("products", &[bad_doc.clone()])
            .await
            .unwrap_err();
        assert!(matches!(idx_err, SyathirError::Validation(_)));

        bad_doc.scopes.clear();
        bad_doc
            .scopes
            .insert("tenant\" OR 1=1".to_string(), "t1".to_string());
        let idx_err2 = engine
            .index_documents("products", &[bad_doc])
            .await
            .unwrap_err();
        assert!(matches!(idx_err2, SyathirError::Validation(_)));
    }
}
