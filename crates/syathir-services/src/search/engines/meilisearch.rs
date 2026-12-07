//! Meilisearch HTTP REST driver.

#[cfg(feature = "meilisearch")]
use async_trait::async_trait;
#[cfg(feature = "meilisearch")]
use serde_json::json;
#[cfg(feature = "meilisearch")]
use syathir_core::{Result, SyathirError};

#[cfg(feature = "meilisearch")]
use crate::search::document::SearchDocument;
#[cfg(feature = "meilisearch")]
use crate::search::engine::SearchEngine;
#[cfg(feature = "meilisearch")]
use crate::search::query::{RawSearchResult, SearchQuery};

/// Meilisearch HTTP search driver.
#[cfg(feature = "meilisearch")]
#[derive(Clone)]
pub struct MeilisearchEngine {
    client: reqwest::Client,
    host: String,
    api_key: Option<String>,
}

#[cfg(feature = "meilisearch")]
impl MeilisearchEngine {
    /// Create a new Meilisearch driver pointing to host URL (e.g. `"http://127.0.0.1:7700"`).
    pub fn new(host: impl Into<String>, api_key: Option<String>) -> Self {
        Self {
            client: reqwest::Client::new(),
            host: host.into().trim_end_matches('/').to_string(),
            api_key: api_key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty()),
        }
    }

    fn request_builder(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let url = format!("{}{}", self.host, path);
        let mut builder = self.client.request(method, url);
        if let Some(ref key) = self.api_key {
            let auth_header = if key.starts_with("Bearer ") {
                key.clone()
            } else {
                format!("Bearer {key}")
            };
            builder = builder.header("Authorization", auth_header);
        }
        builder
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
            let clean_k: String = k.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            let escaped_v = v.replace('\\', "\\\\").replace('\'', "\\'");
            filter_parts.push(format!("_scopes.{} = '{}'", clean_k, escaped_v));
        }
        for (k, v) in &query.filters {
            let clean_k: String = k.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.').collect();
            if clean_k.is_empty() {
                return Err(SyathirError::Validation(format!(
                    "Invalid Meilisearch filter field name '{k}'"
                )));
            }
            if let Some(s) = v.as_str() {
                let escaped_s = s.replace('\\', "\\\\").replace('\'', "\\'");
                filter_parts.push(format!("{} = '{}'", clean_k, escaped_s));
            } else if v.is_number() || v.is_boolean() {
                filter_parts.push(format!("{} = {}", clean_k, v));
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
            let dir = if query.sort_ascending { "asc" } else { "desc" };
            body["sort"] = json!([format!("{}:{}", sort_col, dir)]);
        }

        let resp = self
            .request_builder(reqwest::Method::POST, &path)
            .json(&body)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("Meilisearch request failed: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp
                .text()
                .await
                .unwrap_or_else(|e| format!("<failed to read error body: {e}>"));
            return Err(SyathirError::Internal(format!(
                "Meilisearch error ({status}): {err_text}"
            )));
        }

        let resp_json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| SyathirError::Internal(format!("Invalid Meilisearch JSON: {e}")))?;

        let empty_hits = Vec::new();
        let hits_arr = resp_json["hits"].as_array().unwrap_or(&empty_hits);
        let total = resp_json["totalHits"]
            .as_u64()
            .or_else(|| resp_json["estimatedTotalHits"].as_u64())
            .unwrap_or(hits_arr.len() as u64);

        let mut documents = Vec::new();
        for hit in hits_arr {
            if let Some(obj) = hit.as_object() {
                let id = obj
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let scopes_val = obj.get("_scopes").cloned().unwrap_or(json!({}));
                let scopes = serde_json::from_value(scopes_val).unwrap_or_default();

                let mut fields = obj.clone();
                fields.remove("_scopes");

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
            let mut item = doc.fields.clone();
            item.insert("id".to_string(), json!(doc.id));
            item.insert("_scopes".to_string(), json!(doc.scopes));
            payload.push(item);
        }

        let resp = self
            .request_builder(reqwest::Method::POST, &path)
            .json(&payload)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("Meilisearch indexing failed: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp
                .text()
                .await
                .unwrap_or_else(|e| format!("<failed to read error body: {e}>"));
            return Err(SyathirError::Internal(format!(
                "Meilisearch indexing error ({status}): {err_text}"
            )));
        }

        Ok(())
    }

    async fn delete_documents(&self, index: &str, ids: &[String]) -> Result<()> {
        let index = validate_index_name(index)?;
        let path = format!("/indexes/{index}/documents/delete-batch");

        let resp = self
            .request_builder(reqwest::Method::POST, &path)
            .json(ids)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("Meilisearch delete failed: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp
                .text()
                .await
                .unwrap_or_else(|e| format!("<failed to read error body: {e}>"));
            return Err(SyathirError::Internal(format!(
                "Meilisearch delete error ({status}): {err_text}"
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
        let Some(tid) = tenant_id else {
            return self.delete_documents(index, ids).await;
        };
        if ids.is_empty() {
            return Ok(());
        }
        let index = validate_index_name(index)?;
        let path = format!("/indexes/{index}/documents/delete");
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let id_list = ids
            .iter()
            .map(|id| format!("\"{}\"", esc(id)))
            .collect::<Vec<_>>()
            .join(", ");
        let filter = format!("_scopes.tenant_id = \"{}\" AND id IN [{}]", esc(tid), id_list);
        let body = json!({ "filter": filter });

        let resp = self
            .request_builder(reqwest::Method::POST, &path)
            .json(&body)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("Meilisearch scoped delete failed: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp
                .text()
                .await
                .unwrap_or_else(|e| format!("<failed to read error body: {e}>"));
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
            .request_builder(reqwest::Method::DELETE, &path)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("Meilisearch flush failed: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp
                .text()
                .await
                .unwrap_or_else(|e| format!("<failed to read error body: {e}>"));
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
        // 1. Raw API key is correctly formatted with "Bearer <key>"
        let engine = MeilisearchEngine::new(
            "http://localhost:7700",
            Some("my-super-secret-api-key-999".into()),
        );
        let req = engine
            .request_builder(reqwest::Method::GET, "/indexes")
            .build()
            .unwrap();
        let auth = req.headers().get("Authorization").unwrap().to_str().unwrap();
        assert_eq!(auth, "Bearer my-super-secret-api-key-999");
        assert!(!auth.contains("******"));

        // 2. Already prefixed Bearer token is not double-prefixed
        let engine_bearer = MeilisearchEngine::new(
            "http://localhost:7700",
            Some("Bearer custom-master-token".into()),
        );
        let req_bearer = engine_bearer
            .request_builder(reqwest::Method::GET, "/indexes")
            .build()
            .unwrap();
        let auth_bearer = req_bearer
            .headers()
            .get("Authorization")
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(auth_bearer, "Bearer custom-master-token");

        // 3. None api_key has no Authorization header
        let engine_none = MeilisearchEngine::new("http://localhost:7700", None);
        let req_none = engine_none
            .request_builder(reqwest::Method::GET, "/indexes")
            .build()
            .unwrap();
        assert!(req_none.headers().get("Authorization").is_none());

        // 4. Whitespace-only api_key is trimmed and treated as None
        let engine_blank = MeilisearchEngine::new("http://localhost:7700", Some("   ".into()));
        let req_blank = engine_blank
            .request_builder(reqwest::Method::GET, "/indexes")
            .build()
            .unwrap();
        assert!(req_blank.headers().get("Authorization").is_none());
    }
}
