//! In-memory search engine driver for zero-infrastructure testing.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use syathir_core::Result;

use crate::search::document::SearchDocument;
use crate::search::engine::SearchEngine;
use crate::search::query::{RawSearchResult, SearchQuery};

/// Thread-safe in-memory search engine.
#[derive(Clone, Default)]
pub struct MemoryEngine {
    // index_name -> (doc_id -> SearchDocument)
    indexes: Arc<RwLock<HashMap<String, HashMap<String, SearchDocument>>>>,
}

impl MemoryEngine {
    /// Create a new in-memory search engine.
    pub fn new() -> Self {
        Self::default()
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
                // 1. Multi-tenant / Location Scope check (Strict fail-closed match)
                for (scope_k, scope_v) in &query.scopes {
                    match doc.scopes.get(scope_k) {
                        Some(val) if val == scope_v => {}
                        _ => return false,
                    }
                }

                // 2. Exact attribute filter check
                for (filter_k, filter_v) in &query.filters {
                    match doc.fields.get(filter_k) {
                        Some(val) if val == filter_v => {}
                        _ => return false,
                    }
                }

                // 3. Keyword / full-text match (all whitespace-delimited tokens must match)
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

        // Sort if requested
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
        const MAX_MEMORY_DOCS_PER_INDEX: usize = 20_000;
        if map.len() > MAX_MEMORY_DOCS_PER_INDEX {
            let to_remove: Vec<String> = map.keys().take(2_000).cloned().collect();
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
                    doc.scopes.get("tenant_id").map(|s| s.as_str()) == Some(tid)
                        || doc.fields.get("tenant_id").and_then(|v| v.as_str()) == Some(tid)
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
