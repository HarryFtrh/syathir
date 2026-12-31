use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use syathir_core::{Result, SyathirError};

use crate::search::document::SearchDocument;
use crate::search::engine::{composite_storage_id, extract_tenant_scope, SearchEngine};
use crate::search::query::{RawSearchResult, SearchQuery};

/// Storage or driver implementation `MemoryEngine` for memory.
#[derive(Clone)]
pub struct MemoryEngine {
    indexes: Arc<RwLock<HashMap<String, HashMap<String, SearchDocument>>>>,
    scope_fields: Vec<String>,
}

impl Default for MemoryEngine {
    fn default() -> Self {
        Self {
            indexes: Arc::default(),
            scope_fields: vec!["tenant".to_string(), "tenant_id".to_string()],
        }
    }
}

impl MemoryEngine {
    pub fn new() -> Self {
        Self::default()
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
}

#[async_trait]
impl SearchEngine for MemoryEngine {
    fn name(&self) -> &'static str {
        "memory"
    }

    async fn search(&self, query: &SearchQuery) -> Result<RawSearchResult> {
        let indexes = self
            .indexes
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(docs_map) = indexes.get(&query.index) else {
            return Ok(RawSearchResult::new(
                Vec::new(),
                0,
                query.page,
                query.per_page,
            ));
        };

        let tokens: Vec<String> = query
            .term
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();

        let mut matched: Vec<&SearchDocument> = docs_map
            .values()
            .filter(|doc| {
                for (scope_k, scope_v) in &query.scopes {
                    match doc.scopes.get(scope_k) {
                        Some(val) if val == scope_v => {}
                        _ => return false,
                    }
                }

                for (filter_k, filter_v) in &query.filters {
                    match doc.fields.get(filter_k) {
                        Some(val) if val == filter_v => {}
                        _ => return false,
                    }
                }

                if tokens.is_empty() {
                    return true;
                }

                fn contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
                    if needle_lower.is_empty() {
                        return true;
                    }
                    if haystack.is_ascii() && needle_lower.is_ascii() {
                        let h = haystack.as_bytes();
                        let n = needle_lower.as_bytes();
                        return h.len() >= n.len()
                            && h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
                    }
                    haystack.to_lowercase().contains(needle_lower)
                }

                tokens.iter().all(|tok| {
                    if contains_ignore_case(&doc.id, tok) {
                        return true;
                    }

                    for val in doc.fields.values() {
                        match val {
                            serde_json::Value::String(s) => {
                                if contains_ignore_case(s, tok) {
                                    return true;
                                }
                            }
                            serde_json::Value::Number(n) => {
                                if n.to_string().contains(tok) {
                                    return true;
                                }
                            }
                            serde_json::Value::Array(arr) => {
                                for item in arr {
                                    if let serde_json::Value::String(s) = item {
                                        if contains_ignore_case(s, tok) {
                                            return true;
                                        }
                                    } else if let serde_json::Value::Number(n) = item {
                                        if n.to_string().contains(tok) {
                                            return true;
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }

                    false
                })
            })
            .collect();

        let total = matched.len() as u64;
        let offset = query.offset() as usize;
        let limit = query.per_page as usize;

        let paged_docs = if offset >= matched.len() || limit == 0 {
            Vec::new()
        } else {
            let end = offset.saturating_add(limit).min(matched.len());
            if let Some(ref sort_col) = query.sort_field {
                let asc = query.sort_ascending;
                fn val_rank(v: Option<&serde_json::Value>) -> u8 {
                    match v {
                        None | Some(serde_json::Value::Null) => 0,
                        Some(serde_json::Value::Bool(_)) => 1,
                        Some(serde_json::Value::Number(_)) => 2,
                        Some(serde_json::Value::String(_)) => 3,
                        Some(_) => 4,
                    }
                }
                let cmp = |a: &&SearchDocument, b: &&SearchDocument| {
                    let val_a = a.fields.get(sort_col);
                    let val_b = b.fields.get(sort_col);
                    let ord =
                        val_rank(val_a)
                            .cmp(&val_rank(val_b))
                            .then_with(|| match (val_a, val_b) {
                                (
                                    Some(serde_json::Value::Bool(ba)),
                                    Some(serde_json::Value::Bool(bb)),
                                ) => ba.cmp(bb),
                                (
                                    Some(serde_json::Value::Number(na)),
                                    Some(serde_json::Value::Number(nb)),
                                ) => {
                                    let f_a = na.as_f64().unwrap_or(0.0);
                                    let f_b = nb.as_f64().unwrap_or(0.0);
                                    f_a.total_cmp(&f_b)
                                }
                                (
                                    Some(serde_json::Value::String(sa)),
                                    Some(serde_json::Value::String(sb)),
                                ) => sa.cmp(sb),
                                _ => std::cmp::Ordering::Equal,
                            });
                    let oriented = if asc { ord } else { ord.reverse() };
                    oriented.then_with(|| a.id.cmp(&b.id))
                };
                if end < matched.len() {
                    matched.select_nth_unstable_by(end, cmp);
                }
                matched[..end].sort_unstable_by(cmp);
            } else {
                let cmp = |a: &&SearchDocument, b: &&SearchDocument| a.id.cmp(&b.id);
                if end < matched.len() {
                    matched.select_nth_unstable_by(end, cmp);
                }
                matched[..end].sort_unstable_by(cmp);
            }
            matched[offset..end].iter().map(|d| (*d).clone()).collect()
        };

        Ok(RawSearchResult::new(
            paged_docs,
            total,
            query.page,
            query.per_page,
        ))
    }

    async fn index_documents(&self, index: &str, docs: &[SearchDocument]) -> Result<()> {
        const MAX_MEMORY_SEARCH_INDEXES: usize = 256;
        let mut indexes = self
            .indexes
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !indexes.contains_key(index) && indexes.len() >= MAX_MEMORY_SEARCH_INDEXES {
            return Err(SyathirError::Validation(format!(
                "MemoryEngine index limit exceeded (max {MAX_MEMORY_SEARCH_INDEXES})"
            )));
        }
        let map = indexes.entry(index.to_string()).or_default();
        let max_docs = syathir_core::env_parse("SEARCH_MEMORY_MAX_DOCS", 20_000usize)
            .unwrap_or(20_000)
            .max(16);
        for doc in docs {
            let tenant = extract_tenant_scope(&doc.scopes, &self.scope_fields);
            let storage_key = composite_storage_id(&doc.id, tenant);
            map.insert(storage_key, doc.clone());
        }
        if map.len() > max_docs {
            let overflow = map.len() - max_docs;
            let to_remove: Vec<String> = map.keys().take(overflow).cloned().collect();
            for k in to_remove {
                map.remove(&k);
            }
        }
        Ok(())
    }

    async fn delete_documents(&self, index: &str, ids: &[String]) -> Result<()> {
        let id_set: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
        let mut indexes = self
            .indexes
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(map) = indexes.get_mut(index) {
            map.retain(|storage_key, doc| {
                !id_set.contains(storage_key.as_str()) && !id_set.contains(doc.id.as_str())
            });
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
        let mut indexes = self
            .indexes
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(map) = indexes.get_mut(index) {
            for id in ids {
                let composite = composite_storage_id(id, Some(tid));
                let remove_composite = map.get(&composite).is_some_and(|doc| {
                    extract_tenant_scope(&doc.scopes, &self.scope_fields) == Some(tid)
                });
                if remove_composite {
                    map.remove(&composite);
                }
                if composite != *id {
                    let remove_legacy = map.get(id).is_some_and(|doc| {
                        extract_tenant_scope(&doc.scopes, &self.scope_fields) == Some(tid)
                    });
                    if remove_legacy {
                        map.remove(id);
                    }
                }
            }
        }
        Ok(())
    }

    async fn flush_index(&self, index: &str) -> Result<()> {
        let mut indexes = self
            .indexes
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        indexes.remove(index);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Map};

    #[tokio::test]
    async fn memory_engine_isolates_same_doc_id_across_tenants() {
        let engine = MemoryEngine::new();

        let mut fields_a = Map::new();
        fields_a.insert("title".into(), json!("Tenant A Secret"));
        let doc_a = SearchDocument::new("doc-1", fields_a).with_scope("tenant", "tenant_a");

        let mut fields_b = Map::new();
        fields_b.insert("title".into(), json!("Tenant B Overwrite Attempt"));
        let doc_b = SearchDocument::new("doc-1", fields_b).with_scope("tenant", "tenant_b");

        engine.index_documents("items", &[doc_a]).await.unwrap();
        engine.index_documents("items", &[doc_b]).await.unwrap();

        let res_a = engine
            .search(&SearchQuery::new("items", "").with_scope("tenant", "tenant_a"))
            .await
            .unwrap();
        assert_eq!(res_a.total, 1);
        assert_eq!(res_a.documents[0].id, "doc-1");
        assert_eq!(res_a.documents[0].fields["title"], "Tenant A Secret");

        let res_b = engine
            .search(&SearchQuery::new("items", "").with_scope("tenant", "tenant_b"))
            .await
            .unwrap();
        assert_eq!(res_b.total, 1);
        assert_eq!(res_b.documents[0].id, "doc-1");
        assert_eq!(
            res_b.documents[0].fields["title"],
            "Tenant B Overwrite Attempt"
        );

        // Scoped delete for tenant_b must leave tenant_a intact
        engine
            .delete_documents_scoped("items", &["doc-1".to_string()], Some("tenant_b"))
            .await
            .unwrap();
        let res_a_after = engine
            .search(&SearchQuery::new("items", "").with_scope("tenant", "tenant_a"))
            .await
            .unwrap();
        assert_eq!(res_a_after.total, 1);
        let res_b_after = engine
            .search(&SearchQuery::new("items", "").with_scope("tenant", "tenant_b"))
            .await
            .unwrap();
        assert_eq!(res_b_after.total, 0);

        // Empty tenant_id must fail closed
        assert!(engine
            .delete_documents_scoped("items", &["doc-1".to_string()], Some("   "))
            .await
            .is_err());
    }
}
