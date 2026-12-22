use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use syathir_core::Result;

use crate::search::document::SearchDocument;
use crate::search::engine::SearchEngine;
use crate::search::query::{RawSearchResult, SearchQuery};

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
        let indexes = self.indexes.read().unwrap_or_else(|e| e.into_inner());
        let docs_map = match indexes.get(&query.index) {
            Some(map) => map,
            None => {
                return Ok(RawSearchResult::new(
                    Vec::new(),
                    0,
                    query.page,
                    query.per_page,
                ))
            }
        };

        let tokens: Vec<String> = query
            .term
            .split_whitespace()
            .map(|t| t.to_lowercase())
            .collect();

        let mut matched: Vec<SearchDocument> = docs_map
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

                let id_lower = doc.id.to_lowercase();
                tokens.iter().all(|tok| {
                    if id_lower.contains(tok) {
                        return true;
                    }

                    for val in doc.fields.values() {
                        match val {
                            serde_json::Value::String(s) => {
                                if s.to_lowercase().contains(tok) {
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
                                        if s.to_lowercase().contains(tok) {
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
            .cloned()
            .collect();

        if let Some(ref sort_col) = query.sort_field {
            let asc = query.sort_ascending;
            matched.sort_by(|a, b| {
                let val_a = a.fields.get(sort_col);
                let val_b = b.fields.get(sort_col);
                let cmp = match (val_a, val_b) {
                    (Some(serde_json::Value::String(sa)), Some(serde_json::Value::String(sb))) => {
                        sa.cmp(sb)
                    }
                    (Some(serde_json::Value::Number(na)), Some(serde_json::Value::Number(nb))) => {
                        let f_a = na.as_f64().unwrap_or(0.0);
                        let f_b = nb.as_f64().unwrap_or(0.0);
                        f_a.partial_cmp(&f_b).unwrap_or(std::cmp::Ordering::Equal)
                    }
                    _ => a.id.cmp(&b.id),
                };

                if asc {
                    cmp
                } else {
                    cmp.reverse()
                }
            });
        } else {
            matched.sort_by(|a, b| a.id.cmp(&b.id));
        }

        let total = matched.len() as u64;
        let offset = query.offset() as usize;
        let limit = query.per_page as usize;

        let paged_docs = if offset >= matched.len() {
            Vec::new()
        } else {
            let end = offset.saturating_add(limit).min(matched.len());
            matched[offset..end].to_vec()
        };

        Ok(RawSearchResult::new(
            paged_docs,
            total,
            query.page,
            query.per_page,
        ))
    }

    async fn index_documents(&self, index: &str, docs: &[SearchDocument]) -> Result<()> {
        let mut indexes = self.indexes.write().unwrap_or_else(|e| e.into_inner());
        let map = indexes.entry(index.to_string()).or_default();
        let max_docs = syathir_core::env_parse("SEARCH_MEMORY_MAX_DOCS", 20_000usize)
            .unwrap_or(20_000)
            .max(16);
        if map.len() > max_docs {
            let evict = (max_docs / 10).max(1);
            let to_remove: Vec<String> = map.keys().take(evict).cloned().collect();
            for k in to_remove {
                map.remove(&k);
            }
        }
        for doc in docs {
            map.insert(doc.id.clone(), doc.clone());
        }
        Ok(())
    }

    async fn delete_documents(&self, index: &str, ids: &[String]) -> Result<()> {
        let mut indexes = self.indexes.write().unwrap_or_else(|e| e.into_inner());
        if let Some(map) = indexes.get_mut(index) {
            for id in ids {
                map.remove(id);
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
        let Some(tid) = tenant_id else {
            return self.delete_documents(index, ids).await;
        };
        let mut indexes = self.indexes.write().unwrap_or_else(|e| e.into_inner());
        if let Some(map) = indexes.get_mut(index) {
            for id in ids {
                let matches_tenant = map.get(id).is_some_and(|doc| {
                    self.scope_fields
                        .iter()
                        .find_map(|f| doc.scopes.get(f))
                        .map(|s| s.as_str())
                        == Some(tid)
                });
                if matches_tenant {
                    map.remove(id);
                }
            }
        }
        Ok(())
    }

    async fn flush_index(&self, index: &str) -> Result<()> {
        let mut indexes = self.indexes.write().unwrap_or_else(|e| e.into_inner());
        indexes.remove(index);
        Ok(())
    }
}
