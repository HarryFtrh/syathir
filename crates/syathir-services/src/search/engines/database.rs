#[cfg(feature = "database-search")]
use async_trait::async_trait;
#[cfg(feature = "database-search")]
use syathir_core::{Result, SyathirError};
#[cfg(feature = "database-search")]
use syathir_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};

#[cfg(feature = "database-search")]
use crate::search::document::SearchDocument;
#[cfg(feature = "database-search")]
use crate::search::engine::SearchEngine;
#[cfg(feature = "database-search")]
use crate::search::query::{RawSearchResult, SearchQuery};

/// Storage or driver implementation `DatabaseEngine` for database.
#[cfg(feature = "database-search")]
#[derive(Clone)]
pub struct DatabaseEngine {
    db: DatabaseConnection,
    table_name: String,
    tenant_scope: String,
    tenant_col: String,
    location_scope: String,
    location_col: String,
    fts_language: String,
    max_candidates: u64,
}

#[cfg(feature = "database-search")]
impl DatabaseEngine {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            table_name: syathir_core::env_or("SEARCH_TABLE", "search_documents"),
            tenant_scope: "tenant".to_string(),
            tenant_col: "tenant_id".to_string(),
            location_scope: "location".to_string(),
            location_col: "location_id".to_string(),
            fts_language: syathir_core::env_or("SEARCH_FTS_LANGUAGE", "simple"),
            max_candidates: syathir_core::env_parse("SEARCH_DB_MAX_CANDIDATES", 5000u64)
                .unwrap_or(5000)
                .max(1),
        }
    }

    pub fn with_fts_language(mut self, language: impl Into<String>) -> Self {
        self.fts_language = language.into();
        self
    }

    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::new(db.conn.clone())
    }

    pub fn with_table(mut self, table_name: impl Into<String>) -> Self {
        self.table_name = table_name.into();
        self
    }

    pub fn with_scope_columns(
        mut self,
        tenant_scope: impl Into<String>,
        tenant_col: impl Into<String>,
        location_scope: impl Into<String>,
        location_col: impl Into<String>,
    ) -> Self {
        self.tenant_scope = tenant_scope.into();
        self.tenant_col = tenant_col.into();
        self.location_scope = location_scope.into();
        self.location_col = location_col.into();
        self
    }

    pub fn with_max_candidates(mut self, max_candidates: u64) -> Self {
        self.max_candidates = max_candidates.max(100);
        self
    }

    fn validated_identifiers(&self) -> Result<(&str, &str, &str)> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let tenant_col = syathir_orm::validate_sql_ident(&self.tenant_col)?;
        let location_col = syathir_orm::validate_sql_ident(&self.location_col)?;
        Ok((table, tenant_col, location_col))
    }

    fn placeholder(backend: DatabaseBackend, idx: usize) -> String {
        syathir_orm::sql_placeholder(backend, idx)
    }

    pub async fn ensure_table(&self) -> Result<()> {
        let backend = self.db.get_database_backend();
        let (table, tenant_col, location_col) = self.validated_identifiers()?;
        let fts_lang = syathir_orm::validate_sql_ident(&self.fts_language)?;

        let ddl = match backend {
            DatabaseBackend::Postgres => format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    index_name VARCHAR(128) NOT NULL,
                    document_id VARCHAR(128) NOT NULL,
                    {tenant_col} VARCHAR(128) NOT NULL DEFAULT '',
                    {location_col} VARCHAR(128) NOT NULL DEFAULT '',
                    scopes_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                    fields_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                    search_text TEXT NOT NULL,
                    PRIMARY KEY (index_name, {tenant_col}, document_id)
                );
                CREATE INDEX IF NOT EXISTS idx_{table}_text ON {table} USING gin(to_tsvector('{fts_lang}', search_text));
                CREATE INDEX IF NOT EXISTS idx_{table}_scopes ON {table} (index_name, {tenant_col}, {location_col});"
            ),
            DatabaseBackend::MySql => format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    index_name VARCHAR(128) NOT NULL,
                    document_id VARCHAR(128) NOT NULL,
                    {tenant_col} VARCHAR(128) NOT NULL DEFAULT '',
                    {location_col} VARCHAR(128) NOT NULL DEFAULT '',
                    scopes_json TEXT NOT NULL,
                    fields_json TEXT NOT NULL,
                    search_text TEXT NOT NULL,
                    PRIMARY KEY (index_name, {tenant_col}, document_id),
                    INDEX idx_{table}_scopes (index_name, {tenant_col}, {location_col})
                );"
            ),
            DatabaseBackend::Sqlite => format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    index_name VARCHAR(128) NOT NULL,
                    document_id VARCHAR(128) NOT NULL,
                    {tenant_col} VARCHAR(128) NOT NULL DEFAULT '',
                    {location_col} VARCHAR(128) NOT NULL DEFAULT '',
                    scopes_json TEXT NOT NULL,
                    fields_json TEXT NOT NULL,
                    search_text TEXT NOT NULL,
                    PRIMARY KEY (index_name, {tenant_col}, document_id)
                );
                CREATE INDEX IF NOT EXISTS idx_{table}_scopes ON {table} (index_name, {tenant_col}, {location_col});"
            ),
        };

        for stmt_str in ddl.split(';') {
            let trimmed = stmt_str.trim();
            if !trimmed.is_empty() {
                let stmt = Statement::from_string(backend, trimmed);
                self.db
                    .execute(stmt)
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
            }
        }

        Ok(())
    }
}

#[cfg(feature = "database-search")]
fn decode_search_row(row: &syathir_orm::QueryResult) -> Result<SearchDocument> {
    let doc_id: String = row
        .try_get_by_index(0)
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    let scopes = row
        .try_get_by_index::<serde_json::Value>(1)
        .ok()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let fields = row
        .try_get_by_index::<serde_json::Value>(2)
        .ok()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    Ok(SearchDocument {
        id: doc_id,
        scopes,
        fields,
    })
}

#[cfg(feature = "database-search")]
fn sort_search_documents(docs: &mut [SearchDocument], sort_col: &str, asc: bool) {
    let rank = |v: Option<&serde_json::Value>| -> u8 {
        match v {
            None => 0,
            Some(serde_json::Value::Null) => 1,
            Some(serde_json::Value::Bool(_)) => 2,
            Some(serde_json::Value::Number(_)) => 3,
            Some(serde_json::Value::String(_)) => 4,
            Some(serde_json::Value::Array(_)) => 5,
            Some(serde_json::Value::Object(_)) => 6,
        }
    };
    docs.sort_by(|a, b| {
        let val_a = a.fields.get(sort_col);
        let val_b = b.fields.get(sort_col);
        let cmp = rank(val_a)
            .cmp(&rank(val_b))
            .then_with(|| match (val_a, val_b) {
                (Some(serde_json::Value::Bool(ba)), Some(serde_json::Value::Bool(bb))) => {
                    ba.cmp(bb)
                }
                (Some(serde_json::Value::Number(na)), Some(serde_json::Value::Number(nb))) => {
                    let f_a = na.as_f64().unwrap_or(0.0);
                    let f_b = nb.as_f64().unwrap_or(0.0);
                    f_a.total_cmp(&f_b)
                }
                (Some(serde_json::Value::String(sa)), Some(serde_json::Value::String(sb))) => {
                    sa.cmp(sb)
                }
                _ => std::cmp::Ordering::Equal,
            })
            .then_with(|| a.id.cmp(&b.id));
        if asc {
            cmp
        } else {
            cmp.reverse()
        }
    });
}

#[cfg(feature = "database-search")]
#[async_trait]
impl SearchEngine for DatabaseEngine {
    fn name(&self) -> &'static str {
        "database"
    }

    async fn search(&self, query: &SearchQuery) -> Result<RawSearchResult> {
        let backend = self.db.get_database_backend();
        let (table, tenant_col, location_col) = self.validated_identifiers()?;
        let is_postgres = backend == DatabaseBackend::Postgres;
        let mut conditions = vec![format!("index_name = {}", Self::placeholder(backend, 1))];
        let mut values: Vec<syathir_orm::Value> = vec![query.index.clone().into()];

        let mut param_idx = 2;

        if let Some(tenant) = query.scopes.get(&self.tenant_scope) {
            conditions.push(format!(
                "{tenant_col} = {}",
                Self::placeholder(backend, param_idx)
            ));
            values.push(tenant.clone().into());
            param_idx += 1;
        }

        if let Some(loc) = query.scopes.get(&self.location_scope) {
            conditions.push(format!(
                "{location_col} = {}",
                Self::placeholder(backend, param_idx)
            ));
            values.push(loc.clone().into());
            param_idx += 1;
        }

        let term_clean = query.term.trim();
        if !term_clean.is_empty() {
            if is_postgres {
                let fts_lang = syathir_orm::validate_sql_ident(&self.fts_language)?;
                conditions.push(format!(
                    "to_tsvector('{fts_lang}', search_text) @@ plainto_tsquery('{fts_lang}', {})",
                    Self::placeholder(backend, param_idx)
                ));
                values.push(term_clean.to_string().into());
                param_idx += 1;
            } else {
                let escape_clause = match backend {
                    DatabaseBackend::MySql => "ESCAPE '\\\\'",
                    _ => "ESCAPE '\\'",
                };
                for token in term_clean.split_whitespace().take(12) {
                    conditions.push(format!(
                        "LOWER(search_text) LIKE {} {escape_clause}",
                        Self::placeholder(backend, param_idx)
                    ));
                    let escaped_term = token
                        .to_lowercase()
                        .replace('\\', "\\\\")
                        .replace('%', "\\%")
                        .replace('_', "\\_");
                    values.push(format!("%{escaped_term}%").into());
                    param_idx += 1;
                }
            }
        }

        let where_clause = conditions.join(" AND ");
        let has_extra_scopes = query
            .scopes
            .keys()
            .any(|k| k != &self.tenant_scope && k != &self.location_scope);
        let needs_in_memory_refinement =
            has_extra_scopes || !query.filters.is_empty() || query.sort_field.is_some();

        if !needs_in_memory_refinement {
            let count_sql = format!("SELECT COUNT(*) AS total FROM {table} WHERE {where_clause}");
            let count_stmt = Statement::from_sql_and_values(backend, &count_sql, values.clone());
            let count_res = self
                .db
                .query_one(count_stmt)
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let total: i64 = count_res
                .and_then(|row| row.try_get_by_index(0).ok())
                .unwrap_or(0);

            let max_limit = self.max_candidates.clamp(1, 1_000);
            let offset = query.offset().min(i64::MAX as u64);
            let limit = query.per_page.clamp(1, max_limit);
            let query_sql = format!(
                "SELECT document_id, scopes_json, fields_json FROM {table} WHERE {where_clause} ORDER BY document_id ASC LIMIT {} OFFSET {}",
                Self::placeholder(backend, param_idx),
                Self::placeholder(backend, param_idx + 1)
            );
            values.push((limit as i64).into());
            values.push((offset as i64).into());

            let select_stmt = Statement::from_sql_and_values(backend, &query_sql, values);
            let rows = self
                .db
                .query_all(select_stmt)
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let docs = rows
                .iter()
                .map(decode_search_row)
                .collect::<Result<Vec<_>>>()?;

            return Ok(RawSearchResult::new(
                docs,
                total as u64,
                query.page,
                query.per_page,
            ));
        }

        let candidate_limit = query
            .page
            .saturating_add(5)
            .saturating_mul(query.per_page)
            .clamp(1000.min(self.max_candidates), self.max_candidates);
        let query_sql = format!(
            "SELECT document_id, scopes_json, fields_json FROM {table} WHERE {where_clause} ORDER BY document_id ASC LIMIT {candidate_limit}"
        );
        let select_stmt = Statement::from_sql_and_values(backend, &query_sql, values);
        let rows = self
            .db
            .query_all(select_stmt)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        let mut matched = Vec::new();
        for row in &rows {
            let doc = decode_search_row(row)?;
            let scopes_ok = query
                .scopes
                .iter()
                .all(|(k, v)| doc.scopes.get(k) == Some(v));
            let filters_ok = query
                .filters
                .iter()
                .all(|(k, v)| doc.fields.get(k) == Some(v));
            if scopes_ok && filters_ok {
                matched.push(doc);
            }
        }

        if let Some(ref sort_col) = query.sort_field {
            sort_search_documents(&mut matched, sort_col, query.sort_ascending);
        }

        let total = matched.len() as u64;
        let offset = query.offset();
        let hits = matched
            .into_iter()
            .skip(offset as usize)
            .take(query.per_page as usize)
            .collect();

        Ok(RawSearchResult::new(
            hits,
            total,
            query.page,
            query.per_page,
        ))
    }

    async fn index_documents(&self, index: &str, docs: &[SearchDocument]) -> Result<()> {
        if docs.is_empty() {
            return Ok(());
        }
        let backend = self.db.get_database_backend();
        let (table, tenant_col, location_col) = self.validated_identifiers()?;

        // 7 bind params per doc -> 100 docs = 700 params (safely under SQLite 999 / PG / MySQL limits).
        for chunk in docs.chunks(100) {
            let mut tuples = Vec::with_capacity(chunk.len());
            let mut values = Vec::with_capacity(chunk.len() * 7);

            for (i, doc) in chunk.iter().enumerate() {
                let tenant_id = doc
                    .scopes
                    .get(&self.tenant_scope)
                    .cloned()
                    .unwrap_or_default();
                let location_id = doc
                    .scopes
                    .get(&self.location_scope)
                    .cloned()
                    .unwrap_or_default();
                let scopes_json =
                    serde_json::to_string(&doc.scopes).unwrap_or_else(|_| "{}".to_string());
                let fields_json =
                    serde_json::to_string(&doc.fields).unwrap_or_else(|_| "{}".to_string());

                let mut search_tokens = vec![doc.id.clone()];
                for val in doc.fields.values() {
                    match val {
                        serde_json::Value::String(s) => search_tokens.push(s.clone()),
                        serde_json::Value::Number(n) => search_tokens.push(n.to_string()),
                        serde_json::Value::Array(arr) => {
                            for item in arr {
                                if let serde_json::Value::String(s) = item {
                                    search_tokens.push(s.clone());
                                } else if let serde_json::Value::Number(n) = item {
                                    search_tokens.push(n.to_string());
                                }
                            }
                        }
                        _ => {}
                    }
                }
                let search_text = search_tokens.join(" ");

                let base = i * 7;
                match backend {
                    DatabaseBackend::Postgres => tuples.push(format!(
                        "(${}, ${}, ${}, ${}, ${}::jsonb, ${}::jsonb, ${})",
                        base + 1,
                        base + 2,
                        base + 3,
                        base + 4,
                        base + 5,
                        base + 6,
                        base + 7
                    )),
                    DatabaseBackend::MySql => tuples.push("(?, ?, ?, ?, ?, ?, ?)".to_string()),
                    DatabaseBackend::Sqlite => tuples.push(format!(
                        "(${}, ${}, ${}, ${}, ${}, ${}, ${})",
                        base + 1,
                        base + 2,
                        base + 3,
                        base + 4,
                        base + 5,
                        base + 6,
                        base + 7
                    )),
                }

                values.push(index.into());
                values.push(doc.id.clone().into());
                values.push(tenant_id.into());
                values.push(location_id.into());
                values.push(scopes_json.into());
                values.push(fields_json.into());
                values.push(search_text.into());
            }

            let values_sql = tuples.join(", ");
            let sql = match backend {
                DatabaseBackend::Postgres => format!(
                    "INSERT INTO {table} (index_name, document_id, {tenant_col}, {location_col}, scopes_json, fields_json, search_text) \
                     VALUES {values_sql} \
                     ON CONFLICT (index_name, {tenant_col}, document_id) DO UPDATE SET \
                         {location_col} = EXCLUDED.{location_col}, \
                         scopes_json = EXCLUDED.scopes_json, \
                         fields_json = EXCLUDED.fields_json, \
                         search_text = EXCLUDED.search_text"
                ),
                DatabaseBackend::MySql => format!(
                    "INSERT INTO {table} (index_name, document_id, {tenant_col}, {location_col}, scopes_json, fields_json, search_text) \
                     VALUES {values_sql} \
                     ON DUPLICATE KEY UPDATE \
                         {location_col} = VALUES({location_col}), \
                         scopes_json = VALUES(scopes_json), \
                         fields_json = VALUES(fields_json), \
                         search_text = VALUES(search_text)"
                ),
                DatabaseBackend::Sqlite => format!(
                    "INSERT OR REPLACE INTO {table} (index_name, document_id, {tenant_col}, {location_col}, scopes_json, fields_json, search_text) \
                     VALUES {values_sql}"
                ),
            };

            let stmt = Statement::from_sql_and_values(backend, &sql, values);
            self.db
                .execute(stmt)
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
        }

        Ok(())
    }

    async fn delete_documents(&self, index: &str, ids: &[String]) -> Result<()> {
        self.delete_documents_scoped(index, ids, None).await
    }

    async fn delete_documents_scoped(
        &self,
        index: &str,
        ids: &[String],
        tenant_id: Option<&str>,
    ) -> Result<()> {
        let trimmed_tenant = match tenant_id {
            Some(raw_tid) => {
                let tid = raw_tid.trim();
                if tid.is_empty() {
                    return Err(SyathirError::Validation(
                        "tenant_id must not be empty when performing a scoped delete".into(),
                    ));
                }
                Some(tid)
            }
            None => None,
        };
        if ids.is_empty() {
            return Ok(());
        }
        let backend = self.db.get_database_backend();
        let (table, tenant_col, _) = self.validated_identifiers()?;

        for chunk in ids.chunks(500) {
            let (sql, values) = if let Some(tid) = trimmed_tenant {
                let p_idx = Self::placeholder(backend, 1);
                let p_tid = Self::placeholder(backend, 2);
                let in_ph: Vec<String> = (0..chunk.len())
                    .map(|i| Self::placeholder(backend, i + 3))
                    .collect();
                let sql = format!(
                    "DELETE FROM {table} WHERE index_name = {p_idx} AND {tenant_col} = {p_tid} AND document_id IN ({})",
                    in_ph.join(", ")
                );
                let mut vals = Vec::with_capacity(chunk.len() + 2);
                vals.push(index.into());
                vals.push(tid.into());
                for id in chunk {
                    vals.push(id.clone().into());
                }
                (sql, vals)
            } else {
                let p_idx = Self::placeholder(backend, 1);
                let in_ph: Vec<String> = (0..chunk.len())
                    .map(|i| Self::placeholder(backend, i + 2))
                    .collect();
                let sql = format!(
                    "DELETE FROM {table} WHERE index_name = {p_idx} AND document_id IN ({})",
                    in_ph.join(", ")
                );
                let mut vals = Vec::with_capacity(chunk.len() + 1);
                vals.push(index.into());
                for id in chunk {
                    vals.push(id.clone().into());
                }
                (sql, vals)
            };
            let stmt = Statement::from_sql_and_values(backend, &sql, values);
            self.db
                .execute(stmt)
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
        }
        Ok(())
    }

    async fn flush_index(&self, index: &str) -> Result<()> {
        let backend = self.db.get_database_backend();
        let (table, _, _) = self.validated_identifiers()?;
        let sql = format!(
            "DELETE FROM {table} WHERE index_name = {}",
            Self::placeholder(backend, 1)
        );
        let stmt = Statement::from_sql_and_values(backend, &sql, [index.into()]);
        self.db
            .execute(stmt)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(())
    }
}

#[cfg(all(test, feature = "database-search"))]
mod tests {
    use super::*;

    fn json_fields(val: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        val.as_object().cloned().unwrap_or_default()
    }

    #[tokio::test]
    async fn test_database_engine_enforces_custom_scopes_filters_and_sorting() {
        let db = syathir_orm::Db::connect("sqlite::memory:").await.unwrap();
        let engine = DatabaseEngine::new(db.conn.clone());
        engine.ensure_table().await.unwrap();

        let doc1 = SearchDocument::new(
            "doc-1",
            json_fields(serde_json::json!({
                "title": "Rust Guide",
                "price": 20,
                "tags": ["backend", "systems"]
            })),
        )
        .with_scope("tenant", "t1")
        .with_scope("organization", "org-a");

        let doc2 = SearchDocument::new(
            "doc-2",
            json_fields(serde_json::json!({
                "title": "Rust Cookbook",
                "price": 10,
                "tags": ["recipes"]
            })),
        )
        .with_scope("tenant", "t1")
        .with_scope("organization", "org-b");

        let doc3 = SearchDocument::new(
            "doc-3",
            json_fields(serde_json::json!({
                "title": "Rust Handbook",
                "price": 5,
                "tags": ["systems"]
            })),
        )
        .with_scope("tenant", "t1")
        .with_scope("organization", "org-a");

        engine
            .index_documents("books", &[doc1, doc2, doc3])
            .await
            .unwrap();

        let q_scope = SearchQuery::new("books", "rust")
            .with_scope("tenant", "t1")
            .with_scope("organization", "org-a")
            .sort_asc("price");
        let res = engine.search(&q_scope).await.unwrap();
        assert_eq!(res.total, 2);
        assert_eq!(res.documents[0].id, "doc-3");
        assert_eq!(res.documents[1].id, "doc-1");

        let q_filter = SearchQuery::new("books", "systems")
            .with_scope("tenant", "t1")
            .filter("price", 5);
        let res_filter = engine.search(&q_filter).await.unwrap();
        assert_eq!(res_filter.total, 1);
        assert_eq!(res_filter.documents[0].id, "doc-3");

        let q_multi = SearchQuery::new("books", "Rust systems").with_scope("tenant", "t1");
        let res_multi = engine.search(&q_multi).await.unwrap();
        assert_eq!(res_multi.total, 2);
    }

    #[tokio::test]
    async fn test_database_engine_supports_custom_table_and_scope_columns() {
        let db = syathir_orm::Db::connect("sqlite::memory:").await.unwrap();
        let engine = DatabaseEngine::new(db.conn.clone())
            .with_table("custom_search_idx")
            .with_scope_columns("org", "org_id", "branch", "branch_id");
        engine.ensure_table().await.unwrap();

        let doc = SearchDocument::new("d1", json_fields(serde_json::json!({ "title": "Widget" })))
            .with_scope("org", "org_42")
            .with_scope("branch", "b1");
        engine.index_documents("items", &[doc]).await.unwrap();

        let res = engine
            .search(&SearchQuery::new("items", "Widget").with_scope("org", "org_42"))
            .await
            .unwrap();
        assert_eq!(res.total, 1);
        assert_eq!(res.documents[0].id, "d1");
    }

    #[tokio::test]
    async fn test_database_engine_delete_documents_scoped_rejects_empty_tenant() {
        let db = syathir_orm::Db::connect("sqlite::memory:").await.unwrap();
        let engine = DatabaseEngine::new(db.conn.clone());
        engine.ensure_table().await.unwrap();

        let doc = SearchDocument::new(
            "doc-1",
            json_fields(serde_json::json!({ "title": "Alpha" })),
        )
        .with_scope("tenant", "t1");
        engine.index_documents("items", &[doc]).await.unwrap();

        let err_empty = engine
            .delete_documents_scoped("items", &["doc-1".to_string()], Some(""))
            .await
            .unwrap_err();
        assert!(matches!(err_empty, SyathirError::Validation(_)));

        let err_ws = engine
            .delete_documents_scoped("items", &["doc-1".to_string()], Some("   \t\n "))
            .await
            .unwrap_err();
        assert!(matches!(err_ws, SyathirError::Validation(_)));

        // Trimmed tenant_id deletes the matching scoped document.
        engine
            .delete_documents_scoped("items", &["doc-1".to_string()], Some("  t1  "))
            .await
            .unwrap();
        let res = engine
            .search(&SearchQuery::new("items", "Alpha").with_scope("tenant", "t1"))
            .await
            .unwrap();
        assert_eq!(res.total, 0);
    }

    #[tokio::test]
    async fn test_database_engine_batched_upsert_and_scoped_delete_across_chunks() {
        let db = syathir_orm::Db::connect("sqlite::memory:").await.unwrap();
        let engine = DatabaseEngine::new(db.conn.clone());
        engine.ensure_table().await.unwrap();

        // 250 documents span 3 upsert chunks (100 + 100 + 50).
        let docs: Vec<SearchDocument> = (0..250)
            .map(|i| {
                SearchDocument::new(
                    format!("doc-{i}"),
                    json_fields(serde_json::json!({ "title": format!("BulkItem {i}") })),
                )
                .with_scope("tenant", if i < 220 { "t1" } else { "t2" })
            })
            .collect();
        engine.index_documents("bulk", &docs).await.unwrap();

        let res_t1 = engine
            .search(&SearchQuery::new("bulk", "BulkItem").with_scope("tenant", "t1"))
            .await
            .unwrap();
        assert_eq!(res_t1.total, 220);

        // Delete 600 IDs (2 chunks of 500 + 100) scoped to t1 — must not delete t2 docs.
        let ids: Vec<String> = (0..600).map(|i| format!("doc-{i}")).collect();
        engine
            .delete_documents_scoped("bulk", &ids, Some("t1"))
            .await
            .unwrap();

        let after_t1 = engine
            .search(&SearchQuery::new("bulk", "BulkItem").with_scope("tenant", "t1"))
            .await
            .unwrap();
        assert_eq!(after_t1.total, 0);

        let after_t2 = engine
            .search(&SearchQuery::new("bulk", "BulkItem").with_scope("tenant", "t2"))
            .await
            .unwrap();
        assert_eq!(after_t2.total, 30);
    }
}
