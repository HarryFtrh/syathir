use std::collections::HashMap;

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use syathir_core::Result;

use crate::search::document::SearchDocument;
use crate::search::query::{RawSearchResult, SearchQuery};

/// Hidden payload field used to preserve the caller's original document ID
/// when a tenant-scoped document is stored under a collision-free composite ID.
#[cfg_attr(
    not(any(
        feature = "elasticsearch",
        feature = "opensearch",
        feature = "meilisearch"
    )),
    allow(dead_code)
)]
pub(crate) const INTERNAL_DOC_ID_FIELD: &str = "_syathir_doc_id";

/// Extract the primary tenant scope value from a document's scopes map.
pub(crate) fn extract_tenant_scope<'a>(
    scopes: &'a HashMap<String, String>,
    scope_fields: &[String],
) -> Option<&'a str> {
    scope_fields
        .iter()
        .find_map(|field| scopes.get(field))
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Compute a deterministic, collision-free storage ID for a search document.
///
/// When `tenant_id` is present and non-empty, namespaces the document ID under a
/// fixed-length SHA-256 tenant prefix (`t_<32hex>__r_<id>` for Meilisearch-safe IDs,
/// or `t_<32hex>__h_<64hex>` otherwise) so Tenant B indexing the same `doc.id`
/// can never overwrite Tenant A's document, while strictly respecting Meilisearch's
/// `[a-zA-Z0-9_-]` and length limits.
pub(crate) fn composite_storage_id(doc_id: &str, tenant_id: Option<&str>) -> String {
    let Some(tid) = tenant_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return doc_id.to_string();
    };
    let tenant_digest = Sha256::digest(tid.as_bytes());
    let tenant_hex = hex::encode(&tenant_digest[..16]);
    let safe_raw = !doc_id.is_empty()
        && doc_id.len() <= 200
        && doc_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if safe_raw {
        format!("t_{tenant_hex}__r_{doc_id}")
    } else {
        let doc_hex = hex::encode(Sha256::digest(doc_id.as_bytes()));
        format!("t_{tenant_hex}__h_{doc_hex}")
    }
}

#[async_trait]
pub trait SearchEngine: Send + Sync {
    fn name(&self) -> &'static str;

    async fn search(&self, query: &SearchQuery) -> Result<RawSearchResult>;

    async fn index_documents(&self, index: &str, docs: &[SearchDocument]) -> Result<()>;

    async fn delete_documents(&self, index: &str, ids: &[String]) -> Result<()>;

    async fn delete_documents_scoped(
        &self,
        index: &str,
        ids: &[String],
        tenant_id: Option<&str>,
    ) -> Result<()> {
        let _ = tenant_id;
        self.delete_documents(index, ids).await
    }

    async fn flush_index(&self, index: &str) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composite_storage_id_is_deterministic_meili_safe_and_isolated() {
        let a = composite_storage_id("42", Some("tenant-a"));
        let b = composite_storage_id("42", Some("tenant-b"));
        assert_ne!(a, b);
        assert_eq!(a, composite_storage_id("42", Some("tenant-a")));
        assert!(a
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'));
        assert!(a.len() <= 511);

        let special = composite_storage_id("sku:1/2 3", Some("tenant:a/b"));
        assert!(special
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'));
        assert_ne!(
            special,
            composite_storage_id("sku:1/2 3", Some("tenant:a/c"))
        );

        assert_eq!(composite_storage_id("42", None), "42");
    }
}
