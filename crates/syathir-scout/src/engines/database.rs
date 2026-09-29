//! Database search engine driver (PostgreSQL full-text search / SQLite fallback).

#[cfg(feature = "database")]
use async_trait::async_trait;
#[cfg(feature = "database")]
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
#[cfg(feature = "database")]
use syathir_core::{Result, SyathirError};

#[cfg(feature = "database")]
use crate::document::SearchDocument;
#[cfg(feature = "database")]
use crate::engine::SearchEngine;
#[cfg(feature = "database")]
use crate::query::{RawSearchResult, SearchQuery};

/// Database-backed search engine leveraging native SQL and PostgreSQL full-text search.
#[cfg(feature = "database")]
#[derive(Clone)]
pub struct DatabaseEngine {
    db: DatabaseConnection,
}

#[cfg(feature = "database")]
impl DatabaseEngine {
    /// Create a new database search engine with a Sea-ORM connection pool.
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Ensure the internal `scout_documents` table exists.
    pub async fn ensure_table(&self) -> Result<()> {
        let is_postgres = self.db.get_database_backend() == sea_orm::DatabaseBackend::Postgres;

        let ddl = if is_postgres {
            r#"
            CREATE TABLE IF NOT EXISTS scout_documents (
                index_name VARCHAR(128) NOT NULL,
                document_id VARCHAR(128) NOT NULL,
                tenant_id VARCHAR(128) NOT NULL DEFAULT '',
                location_id VARCHAR(128) NOT NULL DEFAULT '',
                scopes_json JSONB NOT NULL DEFAULT '{}'::jsonb,
                fields_json JSONB NOT NULL DEFAULT '{}'::jsonb,
                search_text TEXT NOT NULL,
                PRIMARY KEY (index_name, tenant_id, document_id)
            );
            CREATE INDEX IF NOT EXISTS idx_scout_search_text ON scout_documents USING gin(to_tsvector('simple', search_text));
            CREATE INDEX IF NOT EXISTS idx_scout_scopes ON scout_documents (index_name, tenant_id, location_id);
            "#
        } else {
            r#"
            CREATE TABLE IF NOT EXISTS scout_documents (
                index_name VARCHAR(128) NOT NULL,
                document_id VARCHAR(128) NOT NULL,
                tenant_id VARCHAR(128) NOT NULL DEFAULT '',
                location_id VARCHAR(128) NOT NULL DEFAULT '',
                scopes_json TEXT NOT NULL,
                fields_json TEXT NOT NULL,
                search_text TEXT NOT NULL,
                PRIMARY KEY (index_name, tenant_id, document_id)
            );
            "#
        };

        for stmt_str in ddl.split(';') {
            let trimmed = stmt_str.trim();
            if !trimmed.is_empty() {
                let stmt = Statement::from_string(self.db.get_database_backend(), trimmed);
                self.db
                    .execute(stmt)
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
            }
        }

        Ok(())
    }
}

#[cfg(feature = "database")]
#[async_trait]
impl SearchEngine for DatabaseEngine {
    fn name(&self) -> &'static str {
        "database"
    }

    async fn search(&self, query: &SearchQuery) -> Result<RawSearchResult> {
        let is_postgres = self.db.get_database_backend() == sea_orm::DatabaseBackend::Postgres;
        let mut conditions = vec!["index_name = $1".to_string()];
        let mut values: Vec<sea_orm::Value> = vec![query.index.clone().into()];

        let mut param_idx = 2;

        if let Some(tenant) = query.scopes.get("tenant") {
            conditions.push(format!("tenant_id = ${param_idx}"));
            values.push(tenant.clone().into());
            param_idx += 1;
        }

        if let Some(loc) = query.scopes.get("location") {
            conditions.push(format!("location_id = ${param_idx}"));
            values.push(loc.clone().into());
            param_idx += 1;
        }

        let term_clean = query.term.trim();
        if !term_clean.is_empty() {
            if is_postgres {
                conditions.push(format!(
                    "to_tsvector('simple', search_text) @@ plainto_tsquery('simple', ${param_idx})"
                ));
                values.push(term_clean.to_string().into());
                param_idx += 1;
            } else {
                conditions.push(format!("search_text LIKE ${param_idx} ESCAPE '\\'"));
                let escaped_term = term_clean
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_");
                values.push(format!("%{escaped_term}%").into());
                param_idx += 1;
            }
        }

        let where_clause = conditions.join(" AND ");

        // 1. Count total
        let count_sql =
            format!("SELECT COUNT(*) AS total FROM scout_documents WHERE {where_clause}");
        let count_stmt = Statement::from_sql_and_values(
            self.db.get_database_backend(),
            &count_sql,
            values.clone(),
        );

        let count_res = self
            .db
            .query_one(count_stmt)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        let total: i64 = count_res
            .and_then(|row| row.try_get_by_index(0).ok())
            .unwrap_or(0);

        // 2. Query documents with pagination
        let offset = query.offset();
        let limit = query.per_page;

        let query_sql = format!(
            "SELECT document_id, scopes_json, fields_json FROM scout_documents WHERE {where_clause} LIMIT ${param_idx} OFFSET ${}",
            param_idx + 1
        );
        values.push((limit as i64).into());
        values.push((offset as i64).into());

        let select_stmt =
            Statement::from_sql_and_values(self.db.get_database_backend(), &query_sql, values);

        let rows = self
            .db
            .query_all(select_stmt)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        let mut docs = Vec::new();
        for row in rows {
            let doc_id: String = row
                .try_get_by_index(0)
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let scopes_raw: String = row.try_get_by_index(1).unwrap_or_else(|_| "{}".to_string());
            let fields_raw: String = row.try_get_by_index(2).unwrap_or_else(|_| "{}".to_string());

            let scopes = serde_json::from_str(&scopes_raw).unwrap_or_default();
            let fields = serde_json::from_str(&fields_raw).unwrap_or_default();

            let doc = SearchDocument {
                id: doc_id,
                scopes,
                fields,
            };
            docs.push(doc);
        }

        Ok(RawSearchResult::new(
            docs,
            total as u64,
            query.page,
            query.per_page,
        ))
    }

    async fn index_documents(&self, index: &str, docs: &[SearchDocument]) -> Result<()> {
        let is_postgres = self.db.get_database_backend() == sea_orm::DatabaseBackend::Postgres;

        for doc in docs {
            let tenant_id = doc.scopes.get("tenant").cloned().unwrap_or_default();
            let location_id = doc.scopes.get("location").cloned().unwrap_or_default();
            let scopes_json =
                serde_json::to_string(&doc.scopes).unwrap_or_else(|_| "{}".to_string());
            let fields_json =
                serde_json::to_string(&doc.fields).unwrap_or_else(|_| "{}".to_string());

            let mut search_tokens = vec![doc.id.clone()];
            for val in doc.fields.values() {
                if let Some(s) = val.as_str() {
                    search_tokens.push(s.to_string());
                } else if let Some(n) = val.as_f64() {
                    search_tokens.push(n.to_string());
                }
            }
            let search_text = search_tokens.join(" ");

            let sql = if is_postgres {
                r#"
                INSERT INTO scout_documents (index_name, document_id, tenant_id, location_id, scopes_json, fields_json, search_text)
                VALUES ($1, $2, $3, $4, $5::jsonb, $6::jsonb, $7)
                ON CONFLICT (index_name, tenant_id, document_id) DO UPDATE SET
                    location_id = EXCLUDED.location_id,
                    scopes_json = EXCLUDED.scopes_json,
                    fields_json = EXCLUDED.fields_json,
                    search_text = EXCLUDED.search_text;
                "#
            } else {
                r#"
                INSERT OR REPLACE INTO scout_documents (index_name, document_id, tenant_id, location_id, scopes_json, fields_json, search_text)
                VALUES ($1, $2, $3, $4, $5, $6, $7);
                "#
            };

            let stmt = Statement::from_sql_and_values(
                self.db.get_database_backend(),
                sql,
                [
                    index.into(),
                    doc.id.clone().into(),
                    tenant_id.into(),
                    location_id.into(),
                    scopes_json.into(),
                    fields_json.into(),
                    search_text.into(),
                ],
            );

            self.db
                .execute(stmt)
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
        }

        Ok(())
    }

    async fn delete_documents(&self, index: &str, ids: &[String]) -> Result<()> {
        for id in ids {
            let stmt = Statement::from_sql_and_values(
                self.db.get_database_backend(),
                "DELETE FROM scout_documents WHERE index_name = $1 AND document_id = $2",
                [index.into(), id.clone().into()],
            );
            self.db
                .execute(stmt)
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
        }
        Ok(())
    }

    async fn flush_index(&self, index: &str) -> Result<()> {
        let stmt = Statement::from_sql_and_values(
            self.db.get_database_backend(),
            "DELETE FROM scout_documents WHERE index_name = $1",
            [index.into()],
        );
        self.db
            .execute(stmt)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(())
    }
}
