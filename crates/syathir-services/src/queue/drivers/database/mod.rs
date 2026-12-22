use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use syathir_core::{Result, SyathirError};
use syathir_orm::ConnectionTrait;
use uuid::Uuid;

use crate::queue::job::{
    current_timestamp_ms, default_base_backoff_ms, resolve_push_trace, DistributedJob, JobMetadata,
    JobPayload, JobRegistry, JOB_COUNTER,
};
use crate::queue::traits::{FailedJob, Job, Queue, QueueStats};
use crate::retry::RetryPolicy;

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

struct PushPayloadParams<'a> {
    name: &'a str,
    payload: &'a str,
    max_retries: u32,
    delay_ms: u64,
    traceparent: Option<&'a str>,
    baggage: Option<&'a str>,
    retry_policy: Option<&'a RetryPolicy>,
    unique_key: Option<&'a str>,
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

    fn resolved_failed_table(&self) -> Result<String> {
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

        let failed_table_ddl = format!(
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
        );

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
                        INDEX idx_{table}_queue_avail (queue, available_at, reserved_at)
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
                failed_table_ddl,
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

    pub async fn push_payload(
        &self,
        name: &str,
        payload: &str,
        max_retries: u32,
    ) -> Result<String> {
        self.push_payload_conn(&self.db, name, payload, max_retries)
            .await
    }

    pub async fn push_payload_conn<C: syathir_orm::ConnectionTrait>(
        &self,
        conn: &C,
        name: &str,
        payload: &str,
        max_retries: u32,
    ) -> Result<String> {
        self.push_payload_delay_conn(conn, name, payload, max_retries, 0)
            .await
    }

    pub async fn push_payload_delay_conn<C: syathir_orm::ConnectionTrait>(
        &self,
        conn: &C,
        name: &str,
        payload: &str,
        max_retries: u32,
        delay_ms: u64,
    ) -> Result<String> {
        let (traceparent, baggage) = syathir_core::current_trace_headers();
        self.push_payload_full_conn(
            conn,
            PushPayloadParams {
                name,
                payload,
                max_retries,
                delay_ms,
                traceparent: traceparent.as_deref(),
                baggage: baggage.as_deref(),
                retry_policy: None,
                unique_key: None,
            },
        )
        .await
    }

    async fn push_payload_full_conn<C: syathir_orm::ConnectionTrait>(
        &self,
        conn: &C,
        params: PushPayloadParams<'_>,
    ) -> Result<String> {
        let PushPayloadParams {
            name,
            payload,
            max_retries,
            delay_ms,
            traceparent,
            baggage,
            retry_policy,
            unique_key,
        } = params;
        use sha2::{Digest, Sha256};
        use syathir_orm::Statement;
        let now = current_timestamp_ms() as i64;
        let available_at = (current_timestamp_ms().saturating_add(delay_ms)) as i64;

        let id = if let Some(uk) = unique_key.filter(|s| !s.trim().is_empty()) {
            let mut hasher = Sha256::new();
            hasher.update(self.queue_name.as_bytes());
            hasher.update(b":");
            hasher.update(uk.as_bytes());
            let digest = hasher.finalize();
            format!("uniq-{}", hex::encode(&digest[..16]))
        } else {
            let seq = JOB_COUNTER.fetch_add(1, Ordering::SeqCst) % 10_000_000_000;
            format!(
                "job-{now:013}-{seq:010}-{}",
                &Uuid::new_v4().simple().to_string()[..12]
            )
        };
        let backend = conn.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let policy_json = retry_policy
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| {
                SyathirError::Internal(format!("Failed to serialize retry policy: {e}"))
            })?;

        let sql = if unique_key.is_some_and(|s| !s.trim().is_empty()) {
            match backend {
                syathir_orm::DatabaseBackend::Postgres => format!(
                    "INSERT INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) ON CONFLICT (id) DO NOTHING"
                ),
                syathir_orm::DatabaseBackend::MySql => format!(
                    "INSERT IGNORE INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
                ),
                syathir_orm::DatabaseBackend::Sqlite => format!(
                    "INSERT INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (id) DO NOTHING"
                ),
            }
        } else {
            match backend {
                syathir_orm::DatabaseBackend::Postgres => format!(
                    "INSERT INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)"
                ),
                _ => format!(
                    "INSERT INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
                ),
            }
        };

        let stmt = Statement::from_sql_and_values(
            backend,
            &sql,
            [
                id.clone().into(),
                self.queue_name.clone().into(),
                name.to_string().into(),
                payload.to_string().into(),
                0.into(),
                (max_retries as i64).into(),
                available_at.into(),
                traceparent.map(str::to_string).into(),
                baggage.map(str::to_string).into(),
                policy_json.into(),
            ],
        );

        conn.execute(stmt)
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to insert queued job: {e}")))?;

        Ok(id)
    }

    pub async fn push_in_tx(
        &self,
        tx: &syathir_orm::DatabaseTransaction,
        job: Box<dyn Job>,
    ) -> Result<String> {
        let name = job.job_name();
        let payload = job.serialize_payload()?;
        let retry_policy = job.retry_policy();
        let retries = retry_policy
            .as_ref()
            .map(|p| p.max_attempts.max(1))
            .unwrap_or_else(|| job.max_retries());
        let backoff = retry_policy
            .as_ref()
            .map(|p| p.base_backoff_ms)
            .unwrap_or_else(|| job.base_backoff_ms());
        let delay_ms = job.delay_ms();
        let (traceparent, baggage) = resolve_push_trace(&*job);
        let unique_id = job.unique_id();
        let id = self
            .push_payload_full_conn(
                tx,
                PushPayloadParams {
                    name,
                    payload: &payload,
                    max_retries: retries,
                    delay_ms,
                    traceparent: traceparent.as_deref(),
                    baggage: baggage.as_deref(),
                    retry_policy: retry_policy.as_ref(),
                    unique_key: unique_id.as_deref(),
                },
            )
            .await?;
        if let Ok(mut map) = self.job_backoffs.write() {
            if map.len() > 4096 {
                // Evict stale per-job UUID entries first while preserving job-name defaults.
                map.retain(|k, _| !k.starts_with("job-"));
                if map.len() > 4096 {
                    map.clear();
                }
            }
            map.insert(id.clone(), backoff);
            map.insert(name.to_string(), backoff);
        }
        Ok(id)
    }

    fn resolve_backoff_ms(&self, id: &str, name: &str) -> u64 {
        self.job_backoffs
            .read()
            .ok()
            .and_then(|map| map.get(id).or_else(|| map.get(name)).copied())
            .unwrap_or_else(default_base_backoff_ms)
    }

    pub async fn pop_payload(&self) -> Result<Option<JobPayload>> {
        use syathir_orm::{Statement, TransactionTrait};
        let now = current_timestamp_ms() as i64;
        let cutoff = now.saturating_sub(self.visibility_timeout.as_millis() as i64);
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();

        // Reclaim expired-lease poison jobs that already reached max_attempts into DLQ.
        let expired_sql = if backend == syathir_orm::DatabaseBackend::Postgres {
            format!(
                "SELECT id FROM {table} WHERE queue = $1 AND reserved_at IS NOT NULL AND reserved_at <= $2 AND attempts >= max_attempts LIMIT 100 FOR UPDATE SKIP LOCKED"
            )
        } else {
            format!(
                "SELECT id FROM {table} WHERE queue = ? AND reserved_at IS NOT NULL AND reserved_at <= ? AND attempts >= max_attempts LIMIT 100"
            )
        };
        if let Ok(expired_rows) = self
            .db
            .query_all(Statement::from_sql_and_values(
                backend,
                &expired_sql,
                [self.queue_name.clone().into(), cutoff.into()],
            ))
            .await
        {
            for r in expired_rows {
                if let Ok(expired_id) = r.try_get::<String>("", "id") {
                    if let Err(e) = self
                        .move_to_failed(
                            &expired_id,
                            "Visibility timeout exceeded after max_attempts",
                        )
                        .await
                    {
                        tracing::warn!(job_id = %expired_id, error = %e, "Failed to move visibility-expired job to DLQ");
                    }
                }
            }
        }

        if backend == syathir_orm::DatabaseBackend::MySql {
            let map_err = |e: syathir_orm::DbErr| {
                SyathirError::Database(format!("Failed to pop MySQL job: {e}"))
            };
            let txn = self.db.begin().await.map_err(map_err)?;
            let select_sql = format!(
                "SELECT id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json
                 FROM {table}
                 WHERE queue = ? AND available_at <= ? AND attempts < max_attempts AND (reserved_at IS NULL OR reserved_at <= ?)
                 ORDER BY available_at ASC, id ASC
                 LIMIT 1
                 FOR UPDATE SKIP LOCKED"
            );
            let row_opt = txn
                .query_one(Statement::from_sql_and_values(
                    backend,
                    &select_sql,
                    [self.queue_name.clone().into(), now.into(), cutoff.into()],
                ))
                .await
                .map_err(map_err)?;

            let Some(row) = row_opt else {
                txn.rollback().await.map_err(map_err)?;
                return Ok(None);
            };

            let id: String = row.try_get("", "id").map_err(map_err)?;
            let queue: String = row.try_get("", "queue").map_err(map_err)?;
            let name: String = row.try_get("", "name").map_err(map_err)?;
            let payload: String = row.try_get("", "payload").map_err(map_err)?;
            let attempts: i64 = row.try_get("", "attempts").map_err(map_err)?;
            let max_attempts: i64 = row.try_get("", "max_attempts").map_err(map_err)?;
            let available_at: i64 = row.try_get("", "available_at").map_err(map_err)?;
            let traceparent: Option<String> = row.try_get("", "traceparent").ok().flatten();
            let baggage: Option<String> = row.try_get("", "baggage").ok().flatten();
            let policy_json: Option<String> = row.try_get("", "retry_policy_json").ok().flatten();
            let retry_policy: Option<RetryPolicy> = policy_json
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok());

            let update_sql =
                format!("UPDATE {table} SET reserved_at = ?, attempts = attempts + 1 WHERE id = ?");
            txn.execute(Statement::from_sql_and_values(
                backend,
                &update_sql,
                [now.into(), id.clone().into()],
            ))
            .await
            .map_err(map_err)?;
            txn.commit().await.map_err(map_err)?;

            let base_backoff_ms = retry_policy
                .as_ref()
                .map(|p| p.base_backoff_ms)
                .unwrap_or_else(|| self.resolve_backoff_ms(&id, &name));
            return Ok(Some(JobPayload {
                id,
                name,
                queue,
                payload,
                attempts: (attempts + 1) as u32,
                max_attempts: max_attempts as u32,
                available_at_ms: available_at as u64,
                base_backoff_ms,
                leased_at_ms: Some(now as u64),
                traceparent,
                baggage,
                retry_policy,
            }));
        }

        let select_sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => {
                format!(
                    "UPDATE {table} SET reserved_at = $1, attempts = attempts + 1
                    WHERE id = (
                        SELECT id FROM {table}
                        WHERE queue = $2 AND available_at <= $1 AND attempts < max_attempts AND (reserved_at IS NULL OR reserved_at <= $3)
                        ORDER BY available_at ASC, id ASC
                        FOR UPDATE SKIP LOCKED
                        LIMIT 1
                    ) RETURNING id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json"
                )
            }
            _ => {
                format!(
                    "UPDATE {table} SET reserved_at = ?1, attempts = attempts + 1
                    WHERE id = (
                        SELECT id FROM {table}
                        WHERE queue = ?2 AND available_at <= ?1 AND attempts < max_attempts AND (reserved_at IS NULL OR reserved_at <= ?3)
                        ORDER BY available_at ASC, id ASC
                        LIMIT 1
                    ) RETURNING id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json"
                )
            }
        };

        let stmt = Statement::from_sql_and_values(
            self.db.get_database_backend(),
            &select_sql,
            [now.into(), self.queue_name.clone().into(), cutoff.into()],
        );

        let query_res = self
            .db
            .query_one(stmt)
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to pop database job: {e}")))?;

        if let Some(row) = query_res {
            let id: String = row
                .try_get("", "id")
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let queue: String = row
                .try_get("", "queue")
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let name: String = row
                .try_get("", "name")
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let payload: String = row
                .try_get("", "payload")
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let attempts: i64 = row
                .try_get("", "attempts")
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let max_attempts: i64 = row
                .try_get("", "max_attempts")
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let available_at: i64 = row
                .try_get("", "available_at")
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let traceparent: Option<String> = row.try_get("", "traceparent").ok().flatten();
            let baggage: Option<String> = row.try_get("", "baggage").ok().flatten();
            let policy_json: Option<String> = row.try_get("", "retry_policy_json").ok().flatten();
            let retry_policy: Option<RetryPolicy> = policy_json
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok());

            let base_backoff_ms = retry_policy
                .as_ref()
                .map(|p| p.base_backoff_ms)
                .unwrap_or_else(|| self.resolve_backoff_ms(&id, &name));
            Ok(Some(JobPayload {
                id,
                name,
                queue,
                payload,
                attempts: attempts as u32,
                max_attempts: max_attempts as u32,
                available_at_ms: available_at as u64,
                base_backoff_ms,
                leased_at_ms: Some(now as u64),
                traceparent,
                baggage,
                retry_policy,
            }))
        } else {
            Ok(None)
        }
    }

    pub async fn extend_lease(&self, id: &str) -> Result<()> {
        use syathir_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let now = current_timestamp_ms() as i64;
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => {
                format!(
                    "UPDATE {table} SET reserved_at = $1 WHERE id = $2 AND reserved_at IS NOT NULL"
                )
            }
            _ => {
                format!(
                    "UPDATE {table} SET reserved_at = ? WHERE id = ? AND reserved_at IS NOT NULL"
                )
            }
        };
        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [now.into(), id.into()],
            ))
            .await
            .map_err(|e| {
                SyathirError::Database(format!("Failed to extend lease for job '{id}': {e}"))
            })?;
        Ok(())
    }

    pub async fn ack(&self, id: &str) -> Result<()> {
        use syathir_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!("DELETE FROM {table} WHERE id = $1"),
            _ => format!("DELETE FROM {table} WHERE id = ?"),
        };
        let stmt = Statement::from_sql_and_values(backend, &sql, [id.into()]);
        self.db.execute(stmt).await.map_err(|e| {
            SyathirError::Database(format!("Failed to ack database job '{id}': {e}"))
        })?;
        self.job_backoffs
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        Ok(())
    }

    pub async fn fail(&self, id: &str, error: &str, delay_ms: Option<u64>) -> Result<()> {
        use syathir_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;

        let query_sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => {
                format!("SELECT attempts, max_attempts FROM {table} WHERE id = $1")
            }
            _ => format!("SELECT attempts, max_attempts FROM {table} WHERE id = ?"),
        };
        let query_stmt = Statement::from_sql_and_values(backend, &query_sql, [id.into()]);
        if let Ok(Some(row)) = self.db.query_one(query_stmt).await {
            let attempts: i64 = row.try_get("", "attempts").unwrap_or(0);
            let max_attempts: i64 = row.try_get("", "max_attempts").unwrap_or(1);
            if attempts >= max_attempts {
                return match self.move_to_failed(id, error).await {
                    Ok(()) => Ok(()),
                    Err(e) => {
                        tracing::error!(
                            job_id = %id,
                            error = %error,
                            dlq_error = %e,
                            "failed to move exhausted job to dead-letter table; releasing reservation without dropping job"
                        );
                        let unreserve_sql = match backend {
                            syathir_orm::DatabaseBackend::Postgres => {
                                format!("UPDATE {table} SET reserved_at = NULL WHERE id = $1")
                            }
                            _ => format!("UPDATE {table} SET reserved_at = NULL WHERE id = ?"),
                        };
                        if let Err(unreserve_err) = self
                            .db
                            .execute(Statement::from_sql_and_values(
                                backend,
                                &unreserve_sql,
                                [id.into()],
                            ))
                            .await
                        {
                            tracing::error!(job_id = %id, error = %unreserve_err, "Failed to unreserve job after DLQ error");
                        }
                        Err(e)
                    }
                };
            }
        }

        let delay = delay_ms.unwrap_or(1000) as i64;
        let next_available = (current_timestamp_ms() as i64) + delay;
        let release_sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => {
                format!("UPDATE {table} SET reserved_at = NULL, available_at = $1 WHERE id = $2")
            }
            _ => format!("UPDATE {table} SET reserved_at = NULL, available_at = ? WHERE id = ?"),
        };
        let stmt = Statement::from_sql_and_values(
            backend,
            &release_sql,
            [next_available.into(), id.into()],
        );
        self.db.execute(stmt).await.map_err(|e| {
            SyathirError::Database(format!("Failed to release database job '{id}': {e}"))
        })?;
        Ok(())
    }

    async fn move_to_failed(&self, id: &str, error: &str) -> Result<()> {
        use syathir_orm::{Statement, TransactionTrait};
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let failed_table = self.resolved_failed_table()?;
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        let insert_sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "INSERT INTO {failed_table} (id, queue, name, payload, attempts, max_attempts, error, failed_at, traceparent, baggage, retry_policy_json)
                 SELECT id, queue, name, payload, attempts, max_attempts, $1, $2, traceparent, baggage, retry_policy_json FROM {table} WHERE id = $3
                 ON CONFLICT (id) DO UPDATE SET
                    queue = EXCLUDED.queue,
                    name = EXCLUDED.name,
                    payload = EXCLUDED.payload,
                    attempts = EXCLUDED.attempts,
                    max_attempts = EXCLUDED.max_attempts,
                    error = EXCLUDED.error,
                    failed_at = EXCLUDED.failed_at,
                    traceparent = EXCLUDED.traceparent,
                    baggage = EXCLUDED.baggage,
                    retry_policy_json = EXCLUDED.retry_policy_json"
            ),
            syathir_orm::DatabaseBackend::Sqlite => format!(
                "INSERT INTO {failed_table} (id, queue, name, payload, attempts, max_attempts, error, failed_at, traceparent, baggage, retry_policy_json)
                 SELECT id, queue, name, payload, attempts, max_attempts, ?, ?, traceparent, baggage, retry_policy_json FROM {table} WHERE id = ?
                 ON CONFLICT (id) DO UPDATE SET
                    queue = excluded.queue,
                    name = excluded.name,
                    payload = excluded.payload,
                    attempts = excluded.attempts,
                    max_attempts = excluded.max_attempts,
                    error = excluded.error,
                    failed_at = excluded.failed_at,
                    traceparent = excluded.traceparent,
                    baggage = excluded.baggage,
                    retry_policy_json = excluded.retry_policy_json"
            ),
            syathir_orm::DatabaseBackend::MySql => format!(
                "INSERT INTO {failed_table} (id, queue, name, payload, attempts, max_attempts, error, failed_at, traceparent, baggage, retry_policy_json)
                 SELECT id, queue, name, payload, attempts, max_attempts, ?, ?, traceparent, baggage, retry_policy_json FROM {table} WHERE id = ?
                 ON DUPLICATE KEY UPDATE
                    queue = VALUES(queue),
                    name = VALUES(name),
                    payload = VALUES(payload),
                    attempts = VALUES(attempts),
                    max_attempts = VALUES(max_attempts),
                    error = VALUES(error),
                    failed_at = VALUES(failed_at),
                    traceparent = VALUES(traceparent),
                    baggage = VALUES(baggage),
                    retry_policy_json = VALUES(retry_policy_json)"
            ),
        };
        let delete_sql = if pg {
            format!("DELETE FROM {table} WHERE id = $1")
        } else {
            format!("DELETE FROM {table} WHERE id = ?")
        };

        let map_err = |e: syathir_orm::DbErr| {
            SyathirError::Database(format!("Failed to dead-letter job '{id}': {e}"))
        };
        let txn = self.db.begin().await.map_err(map_err)?;
        txn.execute(Statement::from_sql_and_values(
            backend,
            &insert_sql,
            [
                error.into(),
                (current_timestamp_ms() as i64).into(),
                id.into(),
            ],
        ))
        .await
        .map_err(map_err)?;
        txn.execute(Statement::from_sql_and_values(
            backend,
            &delete_sql,
            [id.into()],
        ))
        .await
        .map_err(map_err)?;
        txn.commit().await.map_err(map_err)?;
        self.job_backoffs
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        tracing::warn!(job_id = %id, error = %error, "job exhausted retries; moved to dead-letter table");
        Ok(())
    }

    pub async fn failed_jobs(&self, limit: u64) -> Result<Vec<FailedJob>> {
        use syathir_orm::Statement;
        let backend = self.db.get_database_backend();
        let failed_table = self.resolved_failed_table()?;
        let sql = if backend == syathir_orm::DatabaseBackend::Postgres {
            format!(
                "SELECT id, queue, name, payload, attempts, max_attempts, error, failed_at, traceparent, baggage, retry_policy_json FROM {failed_table}
                 WHERE queue = $1 ORDER BY failed_at DESC, id DESC LIMIT $2"
            )
        } else {
            format!(
                "SELECT id, queue, name, payload, attempts, max_attempts, error, failed_at, traceparent, baggage, retry_policy_json FROM {failed_table}
                 WHERE queue = ? ORDER BY failed_at DESC, id DESC LIMIT ?"
            )
        };
        let rows = self
            .db
            .query_all(Statement::from_sql_and_values(
                backend,
                &sql,
                [self.queue_name.clone().into(), (limit as i64).into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to list failed jobs: {e}")))?;

        let get_err = |e: syathir_orm::DbErr| SyathirError::Database(e.to_string());
        rows.into_iter()
            .map(|row| {
                let id: String = row.try_get("", "id").map_err(get_err)?;
                let queue: String = row.try_get("", "queue").map_err(get_err)?;
                let name: String = row.try_get("", "name").map_err(get_err)?;
                let payload: String = row.try_get("", "payload").map_err(get_err)?;
                let attempts = row.try_get::<i64>("", "attempts").map_err(get_err)? as u32;
                let max_attempts = row.try_get::<i64>("", "max_attempts").map_err(get_err)? as u32;
                let error: String = row.try_get("", "error").map_err(get_err)?;
                let failed_at_ms = row.try_get::<i64>("", "failed_at").map_err(get_err)? as u64;
                let traceparent: Option<String> = row.try_get("", "traceparent").ok().flatten();
                let baggage: Option<String> = row.try_get("", "baggage").ok().flatten();
                let policy_json: Option<String> =
                    row.try_get("", "retry_policy_json").ok().flatten();
                let retry_policy: Option<RetryPolicy> = policy_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok());
                Ok(FailedJob {
                    job_name: name.clone(),
                    attempts,
                    error: error.clone(),
                    payload: Some(payload),
                    metadata: JobMetadata {
                        job_id: id,
                        queue,
                        job_name: name,
                        attempts,
                        max_attempts,
                        available_at_ms: 0,
                        failed_at_ms: Some(failed_at_ms),
                        last_error: Some(error),
                        traceparent,
                        baggage,
                        retry_policy,
                    },
                })
            })
            .collect()
    }

    pub async fn retry_failed(&self, id: &str) -> Result<bool> {
        use syathir_orm::{Statement, TransactionTrait};
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let failed_table = self.resolved_failed_table()?;
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        let insert_sql = if pg {
            format!(
                "INSERT INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json)
                 SELECT id, queue, name, payload, 0, max_attempts, $1, traceparent, baggage, retry_policy_json FROM {failed_table} WHERE id = $2"
            )
        } else {
            format!(
                "INSERT INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json)
                 SELECT id, queue, name, payload, 0, max_attempts, ?, traceparent, baggage, retry_policy_json FROM {failed_table} WHERE id = ?"
            )
        };
        let delete_sql = if pg {
            format!("DELETE FROM {failed_table} WHERE id = $1")
        } else {
            format!("DELETE FROM {failed_table} WHERE id = ?")
        };

        let map_err = |e: syathir_orm::DbErr| {
            SyathirError::Database(format!("Failed to retry failed job '{id}': {e}"))
        };
        let txn = self.db.begin().await.map_err(map_err)?;
        let inserted = txn
            .execute(Statement::from_sql_and_values(
                backend,
                &insert_sql,
                [(current_timestamp_ms() as i64).into(), id.into()],
            ))
            .await
            .map_err(map_err)?
            .rows_affected();
        if inserted == 0 {
            txn.rollback().await.map_err(map_err)?;
            return Ok(false);
        }
        txn.execute(Statement::from_sql_and_values(
            backend,
            &delete_sql,
            [id.into()],
        ))
        .await
        .map_err(map_err)?;
        txn.commit().await.map_err(map_err)?;
        Ok(true)
    }

    pub fn db(&self) -> &syathir_orm::DatabaseConnection {
        &self.db
    }

    pub async fn flush_failed(&self) -> Result<u64> {
        use syathir_orm::Statement;
        let backend = self.db.get_database_backend();
        let failed_table = self.resolved_failed_table()?;
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => {
                format!("DELETE FROM {failed_table} WHERE queue = $1")
            }
            _ => {
                format!("DELETE FROM {failed_table} WHERE queue = ?")
            }
        };
        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [self.queue_name.clone().into()],
            ))
            .await
            .map_err(|e| {
                SyathirError::Database(format!("Failed to flush database dead-letter queue: {e}"))
            })?;
        Ok(res.rows_affected())
    }

    pub async fn prune_failed(&self, older_than_ms: u64) -> Result<u64> {
        use syathir_orm::Statement;
        let failed_table = self.resolved_failed_table()?;
        let backend = self.db.get_database_backend();
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => {
                format!("DELETE FROM {failed_table} WHERE queue = $1 AND failed_at <= $2")
            }
            _ => {
                format!("DELETE FROM {failed_table} WHERE queue = ? AND failed_at <= ?")
            }
        };
        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [
                    self.queue_name.clone().into(),
                    (older_than_ms as i64).into(),
                ],
            ))
            .await
            .map_err(|e| {
                SyathirError::Database(format!("Failed to prune database dead-letter queue: {e}"))
            })?;
        Ok(res.rows_affected())
    }

    pub async fn count(&self) -> Result<usize> {
        use syathir_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => {
                format!("SELECT COUNT(*) AS total FROM {table} WHERE queue = $1")
            }
            _ => {
                format!("SELECT COUNT(*) AS total FROM {table} WHERE queue = ?")
            }
        };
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

mod queue_impl;
