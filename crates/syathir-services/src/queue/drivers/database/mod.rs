use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use syathir_core::{Result, SyathirError};
use syathir_orm::ConnectionTrait;

use crate::queue::job::{
    current_timestamp_ms, default_base_backoff_ms, resolve_push_trace, DistributedJob, JobRegistry,
};
use crate::queue::traits::{FailedJob, Job, Queue, QueueStats};
use crate::retry::RetryPolicy;

/// Database-backed persistent job queue supporting PostgreSQL, MySQL, and SQLite.
#[derive(Clone)]
pub struct DatabaseQueue {
    pub(crate) db: syathir_orm::DatabaseConnection,
    pub(crate) queue_name: String,
    pub(crate) table_name: String,
    pub(crate) failed_table_name: Option<String>,
    pub(crate) registry: Arc<JobRegistry>,
    pub(crate) visibility_timeout: std::time::Duration,
    pub(crate) job_backoffs: Arc<RwLock<HashMap<String, u64>>>,
}

pub(super) struct PushPayloadParams<'a> {
    pub(super) name: &'a str,
    pub(super) payload: &'a str,
    pub(super) max_retries: u32,
    pub(super) delay_ms: u64,
    pub(super) traceparent: Option<&'a str>,
    pub(super) baggage: Option<&'a str>,
    pub(super) retry_policy: Option<&'a RetryPolicy>,
    pub(super) unique_key: Option<&'a str>,
}

#[cfg(feature = "database-queue")]
impl DatabaseQueue {
    pub fn new(db: syathir_orm::DatabaseConnection) -> Self {
        Self {
            db,
            queue_name: syathir_core::config::DEFAULT_QUEUE_NAME.into(),
            table_name: syathir_core::config::DEFAULT_QUEUE_TABLE_NAME.into(),
            failed_table_name: None,
            registry: Arc::new(JobRegistry::new()),
            visibility_timeout: std::time::Duration::from_secs(
                syathir_core::env_parse("QUEUE_VISIBILITY_TIMEOUT_SECS", 60u64)
                    .unwrap_or(60)
                    .max(1),
            ),
            job_backoffs: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::new(db.conn.clone())
    }

    pub fn try_from_env(db: syathir_orm::DatabaseConnection) -> Result<Self> {
        let queue_name =
            syathir_core::env_or("QUEUE_NAME", syathir_core::config::DEFAULT_QUEUE_NAME);
        let table_name = syathir_core::env_or(
            "QUEUE_TABLE",
            syathir_core::config::DEFAULT_QUEUE_TABLE_NAME,
        );
        let mut q = Self::new(db).with_queue(queue_name).with_table(table_name);
        if let Ok(ft) = std::env::var("QUEUE_FAILED_TABLE") {
            let trimmed = ft.trim();
            if !trimmed.is_empty() {
                q = q.with_failed_table(trimmed);
            }
        }
        Ok(q)
    }

    pub fn with_queue(mut self, queue: impl Into<String>) -> Self {
        self.queue_name = queue.into();
        self
    }

    pub fn with_table(mut self, table: impl Into<String>) -> Self {
        self.table_name = table.into();
        self
    }

    pub fn with_failed_table(mut self, failed_table: impl Into<String>) -> Self {
        self.failed_table_name = Some(failed_table.into());
        self
    }

    pub(super) fn resolved_failed_table(&self) -> Result<String> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        match self.failed_table_name.as_deref() {
            Some(ft) => Ok(syathir_orm::validate_sql_ident(ft)?.to_string()),
            None => Ok(format!("{table}_failed")),
        }
    }

    pub fn with_registry(mut self, registry: Arc<JobRegistry>) -> Self {
        self.registry = registry;
        self
    }

    pub fn with_visibility_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.visibility_timeout = timeout;
        self
    }

    pub fn registry(&self) -> &Arc<JobRegistry> {
        &self.registry
    }

    pub fn queue_name(&self) -> &str {
        &self.queue_name
    }

    pub fn table_name(&self) -> &str {
        &self.table_name
    }

    pub fn db(&self) -> &syathir_orm::DatabaseConnection {
        &self.db
    }

    pub(super) fn resolve_backoff_ms(&self, id: &str, name: &str) -> u64 {
        self.job_backoffs
            .read()
            .ok()
            .and_then(|map| map.get(id).or_else(|| map.get(name)).copied())
            .unwrap_or_else(default_base_backoff_ms)
    }

    pub async fn ensure_table(&self) -> Result<()> {
        use syathir_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let failed_table = self.resolved_failed_table()?;

        if !table.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(SyathirError::Config(format!(
                "Invalid queue table name '{table}': only ASCII alphanumeric and underscore characters are permitted."
            )));
        }

        let int_type = match backend {
            syathir_orm::DatabaseBackend::Postgres => "BIGINT",
            _ => "INTEGER",
        };

        let failed_table_ddl = match backend {
            syathir_orm::DatabaseBackend::MySql => format!(
                "CREATE TABLE IF NOT EXISTS {failed_table} (
                    id VARCHAR(64) PRIMARY KEY,
                    queue VARCHAR(64) NOT NULL,
                    name VARCHAR(128) NOT NULL,
                    payload TEXT NOT NULL,
                    attempts {int_type} NOT NULL,
                    max_attempts {int_type} NOT NULL,
                    error TEXT,
                    failed_at BIGINT NOT NULL,
                    traceparent VARCHAR(128),
                    baggage TEXT,
                    retry_policy_json TEXT,
                    INDEX idx_{failed_table}_queue_failed (queue, failed_at, id)
                )"
            ),
            _ => format!(
                "CREATE TABLE IF NOT EXISTS {failed_table} (
                    id VARCHAR(64) PRIMARY KEY,
                    queue VARCHAR(64) NOT NULL,
                    name VARCHAR(128) NOT NULL,
                    payload TEXT NOT NULL,
                    attempts {int_type} NOT NULL,
                    max_attempts {int_type} NOT NULL,
                    error TEXT,
                    failed_at BIGINT NOT NULL,
                    traceparent VARCHAR(128),
                    baggage TEXT,
                    retry_policy_json TEXT
                )"
            ),
        };

        let statements: Vec<String> = match backend {
            syathir_orm::DatabaseBackend::MySql => vec![
                format!(
                    "CREATE TABLE IF NOT EXISTS {table} (
                        id VARCHAR(64) PRIMARY KEY,
                        queue VARCHAR(64) NOT NULL,
                        name VARCHAR(128) NOT NULL,
                        payload TEXT NOT NULL,
                        attempts {int_type} NOT NULL DEFAULT 0,
                        max_attempts {int_type} NOT NULL DEFAULT 3,
                        available_at BIGINT NOT NULL,
                        reserved_at BIGINT,
                        traceparent VARCHAR(128),
                        baggage TEXT,
                        retry_policy_json TEXT,
                        INDEX idx_{table}_queue_avail (queue, available_at, reserved_at),
                        INDEX idx_{table}_queue_reserved (queue, reserved_at)
                    )"
                ),
                failed_table_ddl,
            ],
            _ => vec![
                format!(
                    "CREATE TABLE IF NOT EXISTS {table} (
                        id VARCHAR(64) PRIMARY KEY,
                        queue VARCHAR(64) NOT NULL,
                        name VARCHAR(128) NOT NULL,
                        payload TEXT NOT NULL,
                        attempts {int_type} NOT NULL DEFAULT 0,
                        max_attempts {int_type} NOT NULL DEFAULT 3,
                        available_at BIGINT NOT NULL,
                        reserved_at BIGINT,
                        traceparent VARCHAR(128),
                        baggage TEXT,
                        retry_policy_json TEXT
                    )"
                ),
                format!(
                    "CREATE INDEX IF NOT EXISTS idx_{table}_queue_avail ON {table} (queue, available_at, reserved_at)"
                ),
                format!(
                    "CREATE INDEX IF NOT EXISTS idx_{table}_queue_reserved ON {table} (queue, reserved_at)"
                ),
                failed_table_ddl,
                format!(
                    "CREATE INDEX IF NOT EXISTS idx_{failed_table}_queue_failed ON {failed_table} (queue, failed_at DESC, id DESC)"
                ),
            ],
        };

        for ddl in statements {
            self.db
                .execute(Statement::from_string(backend, ddl))
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Failed to create queue table '{table}': {e}"))
                })?;
        }

        // Backfill missing tracing/retry columns on pre-existing queue tables cleanly.
        for tbl in [table, failed_table.as_str()] {
            for col_def in [
                "traceparent VARCHAR(128)",
                "baggage TEXT",
                "retry_policy_json TEXT",
            ] {
                let alter = format!("ALTER TABLE {tbl} ADD COLUMN {col_def}");
                let _ = self
                    .db
                    .execute(Statement::from_string(backend, alter))
                    .await;
            }
        }

        Ok(())
    }

    pub async fn count(&self) -> Result<usize> {
        use syathir_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let p1 = backend.placeholder(1);
        let sql = format!("SELECT COUNT(*) AS total FROM {table} WHERE queue = {p1}");
        let stmt = Statement::from_sql_and_values(backend, &sql, [self.queue_name.clone().into()]);
        let row = self.db.query_one(stmt).await.map_err(|e| {
            SyathirError::Database(format!("Failed to count database queue jobs: {e}"))
        })?;
        if let Some(row) = row {
            let count: i64 = row
                .try_get("", "total")
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            Ok(count.max(0) as usize)
        } else {
            Ok(0)
        }
    }
}

mod failed;
mod ops;
mod queue_impl;
