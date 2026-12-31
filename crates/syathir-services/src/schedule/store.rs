use std::collections::VecDeque;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use syathir_core::Result;
#[cfg(feature = "database-schedule")]
use syathir_core::SyathirError;

/// Variants representing `ScheduleRunStatus` in store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleRunStatus {
    Running,
    Succeeded,
    Retrying,
    Failed,
    DeadLettered,
    SkippedOverlap,
    SkippedLock,
}

impl ScheduleRunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Retrying => "retrying",
            Self::Failed => "failed",
            Self::DeadLettered => "dead_lettered",
            Self::SkippedOverlap => "skipped_overlap",
            Self::SkippedLock => "skipped_lock",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "running" => Some(Self::Running),
            "succeeded" => Some(Self::Succeeded),
            "retrying" => Some(Self::Retrying),
            "failed" => Some(Self::Failed),
            "dead_lettered" => Some(Self::DeadLettered),
            "skipped_overlap" => Some(Self::SkippedOverlap),
            "skipped_lock" => Some(Self::SkippedLock),
            _ => None,
        }
    }
}

/// Event or record entry `ScheduleRunRecord` for store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleRunRecord {
    pub run_id: String,
    pub task_name: String,
    pub attempt: u32,
    pub max_attempts: u32,
    pub status: ScheduleRunStatus,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub duration_ms: Option<i64>,
    pub error: Option<String>,
    pub node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traceparent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baggage: Option<String>,
}

/// `ScheduleDeadLetter` type for store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleDeadLetter {
    pub id: String,
    pub task_name: String,
    pub trigger_desc: String,
    pub attempts: u32,
    pub max_attempts: u32,
    pub last_error: String,
    pub failed_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traceparent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baggage: Option<String>,
    pub replayed_at_ms: Option<i64>,
}

/// Trait defining `ScheduleStore` behavior for store.
#[async_trait]
pub trait ScheduleStore: Send + Sync {
    async fn record_run(&self, record: &ScheduleRunRecord) -> Result<()>;
    async fn list_runs(
        &self,
        task_name: Option<&str>,
        limit: u64,
    ) -> Result<Vec<ScheduleRunRecord>>;
    async fn prune_runs(&self, older_than_ms: u64) -> Result<u64>;

    async fn record_dead_letter(&self, entry: &ScheduleDeadLetter) -> Result<()>;
    async fn list_dead_letters(&self, limit: u64) -> Result<Vec<ScheduleDeadLetter>>;
    async fn get_dead_letter(&self, id: &str) -> Result<Option<ScheduleDeadLetter>>;
    async fn mark_dead_letter_replayed(&self, id: &str, replayed_at_ms: i64) -> Result<bool>;
    async fn purge_dead_letters(&self, older_than_ms: Option<u64>) -> Result<u64>;
}

const MAX_MEMORY_ENTRIES: usize = 2_000;

/// Storage or driver implementation `InMemoryScheduleStore` for store.
#[derive(Default, Clone)]
pub struct InMemoryScheduleStore {
    runs: Arc<RwLock<VecDeque<ScheduleRunRecord>>>,
    dead_letters: Arc<RwLock<VecDeque<ScheduleDeadLetter>>>,
}

impl InMemoryScheduleStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl ScheduleStore for InMemoryScheduleStore {
    async fn record_run(&self, record: &ScheduleRunRecord) -> Result<()> {
        let mut runs = self
            .runs
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = runs
            .iter_mut()
            .find(|r| r.run_id == record.run_id && r.attempt == record.attempt)
        {
            *existing = record.clone();
            return Ok(());
        }
        if runs.len() >= MAX_MEMORY_ENTRIES {
            runs.pop_front();
        }
        runs.push_back(record.clone());
        Ok(())
    }

    async fn list_runs(
        &self,
        task_name: Option<&str>,
        limit: u64,
    ) -> Result<Vec<ScheduleRunRecord>> {
        let runs = self
            .runs
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let cap = usize::try_from(limit.max(1)).unwrap_or(usize::MAX);
        Ok(runs
            .iter()
            .rev()
            .filter(|r| task_name.is_none_or(|t| r.task_name == t))
            .take(cap)
            .cloned()
            .collect())
    }

    async fn prune_runs(&self, older_than_ms: u64) -> Result<u64> {
        let mut runs = self
            .runs
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = runs.len();
        let cutoff = i64::try_from(older_than_ms).unwrap_or(i64::MAX);
        runs.retain(|r| r.started_at_ms > cutoff);
        Ok(before.saturating_sub(runs.len()) as u64)
    }

    async fn record_dead_letter(&self, entry: &ScheduleDeadLetter) -> Result<()> {
        let mut dlq = self
            .dead_letters
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if dlq.len() >= MAX_MEMORY_ENTRIES {
            dlq.pop_front();
        }
        dlq.push_back(entry.clone());
        Ok(())
    }

    async fn list_dead_letters(&self, limit: u64) -> Result<Vec<ScheduleDeadLetter>> {
        let dlq = self
            .dead_letters
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let cap = usize::try_from(limit.max(1)).unwrap_or(usize::MAX);
        Ok(dlq.iter().rev().take(cap).cloned().collect())
    }

    async fn get_dead_letter(&self, id: &str) -> Result<Option<ScheduleDeadLetter>> {
        let dlq = self
            .dead_letters
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(dlq.iter().find(|d| d.id == id).cloned())
    }

    async fn mark_dead_letter_replayed(&self, id: &str, replayed_at_ms: i64) -> Result<bool> {
        let mut dlq = self
            .dead_letters
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = dlq.iter_mut().find(|d| d.id == id) {
            entry.replayed_at_ms = Some(replayed_at_ms);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn purge_dead_letters(&self, older_than_ms: Option<u64>) -> Result<u64> {
        let mut dlq = self
            .dead_letters
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = dlq.len();
        match older_than_ms {
            Some(cutoff) => {
                dlq.retain(|d| d.failed_at_ms > i64::try_from(cutoff).unwrap_or(i64::MAX));
            }
            None => dlq.clear(),
        }
        Ok(before.saturating_sub(dlq.len()) as u64)
    }
}

#[cfg(feature = "database-schedule")]
pub const DEFAULT_SCHEDULE_RUNS_TABLE: &str = "schedule_runs";
#[cfg(feature = "database-schedule")]
pub const DEFAULT_SCHEDULE_DEAD_LETTERS_TABLE: &str = "schedule_dead_letters";

/// Storage or driver implementation `DatabaseScheduleStore` for store.
#[cfg(feature = "database-schedule")]
#[derive(Clone)]
pub struct DatabaseScheduleStore {
    db: syathir_orm::DatabaseConnection,
    runs_table: String,
    dead_letters_table: String,
}

#[cfg(feature = "database-schedule")]
impl DatabaseScheduleStore {
    pub fn new(db: syathir_orm::DatabaseConnection) -> Self {
        Self {
            db,
            runs_table: DEFAULT_SCHEDULE_RUNS_TABLE.to_string(),
            dead_letters_table: DEFAULT_SCHEDULE_DEAD_LETTERS_TABLE.to_string(),
        }
    }

    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::new(db.conn.clone())
    }

    pub fn with_tables(
        mut self,
        runs_table: impl Into<String>,
        dead_letters_table: impl Into<String>,
    ) -> Self {
        self.runs_table = runs_table.into();
        self.dead_letters_table = dead_letters_table.into();
        self
    }

    pub async fn ensure_tables(&self) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let runs = syathir_orm::validate_sql_ident(&self.runs_table)?;
        let dlq = syathir_orm::validate_sql_ident(&self.dead_letters_table)?;
        let backend = self.db.get_database_backend();
        let int_type = match backend {
            syathir_orm::DatabaseBackend::Postgres => "BIGINT",
            _ => "INTEGER",
        };

        let stmts = if backend == syathir_orm::DatabaseBackend::MySql {
            vec![
                format!(
                    "CREATE TABLE IF NOT EXISTS {runs} (
                        id VARCHAR(128) PRIMARY KEY,
                        run_id VARCHAR(96) NOT NULL,
                        task_name VARCHAR(128) NOT NULL,
                        attempt {int_type} NOT NULL,
                        max_attempts {int_type} NOT NULL,
                        status VARCHAR(32) NOT NULL,
                        started_at_ms BIGINT NOT NULL,
                        finished_at_ms BIGINT,
                        duration_ms BIGINT,
                        error TEXT,
                        node_id VARCHAR(128) NOT NULL,
                        traceparent VARCHAR(128),
                        baggage TEXT,
                        INDEX idx_{runs}_task_started (task_name, started_at_ms, attempt),
                        INDEX idx_{runs}_started (started_at_ms, attempt)
                    )"
                ),
                format!(
                    "CREATE TABLE IF NOT EXISTS {dlq} (
                        id VARCHAR(96) PRIMARY KEY,
                        task_name VARCHAR(128) NOT NULL,
                        trigger_desc VARCHAR(128) NOT NULL,
                        attempts {int_type} NOT NULL,
                        max_attempts {int_type} NOT NULL,
                        last_error TEXT NOT NULL,
                        failed_at_ms BIGINT NOT NULL,
                        traceparent VARCHAR(128),
                        baggage TEXT,
                        replayed_at_ms BIGINT,
                        INDEX idx_{dlq}_failed (failed_at_ms)
                    )"
                ),
            ]
        } else {
            vec![
                format!(
                    "CREATE TABLE IF NOT EXISTS {runs} (
                        id VARCHAR(128) PRIMARY KEY,
                        run_id VARCHAR(96) NOT NULL,
                        task_name VARCHAR(128) NOT NULL,
                        attempt {int_type} NOT NULL,
                        max_attempts {int_type} NOT NULL,
                        status VARCHAR(32) NOT NULL,
                        started_at_ms BIGINT NOT NULL,
                        finished_at_ms BIGINT,
                        duration_ms BIGINT,
                        error TEXT,
                        node_id VARCHAR(128) NOT NULL,
                        traceparent VARCHAR(128),
                        baggage TEXT
                    )"
                ),
                format!(
                    "CREATE TABLE IF NOT EXISTS {dlq} (
                        id VARCHAR(96) PRIMARY KEY,
                        task_name VARCHAR(128) NOT NULL,
                        trigger_desc VARCHAR(128) NOT NULL,
                        attempts {int_type} NOT NULL,
                        max_attempts {int_type} NOT NULL,
                        last_error TEXT NOT NULL,
                        failed_at_ms BIGINT NOT NULL,
                        traceparent VARCHAR(128),
                        baggage TEXT,
                        replayed_at_ms BIGINT
                    )"
                ),
                format!(
                    "CREATE INDEX IF NOT EXISTS idx_{runs}_task_started ON {runs} (task_name, started_at_ms DESC, attempt DESC)"
                ),
                format!(
                    "CREATE INDEX IF NOT EXISTS idx_{runs}_started ON {runs} (started_at_ms DESC, attempt DESC)"
                ),
                format!("CREATE INDEX IF NOT EXISTS idx_{dlq}_failed ON {dlq} (failed_at_ms DESC)"),
            ]
        };

        for sql in stmts {
            self.db
                .execute(Statement::from_string(backend, sql))
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Failed to ensure schedule tables: {e}"))
                })?;
        }
        Ok(())
    }
}

#[cfg(feature = "database-schedule")]
#[async_trait]
impl ScheduleStore for DatabaseScheduleStore {
    async fn record_run(&self, record: &ScheduleRunRecord) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let runs = syathir_orm::validate_sql_ident(&self.runs_table)?;
        let backend = self.db.get_database_backend();
        let row_id = format!("{}:{}", record.run_id, record.attempt);

        let raw_sql = match backend {
            syathir_orm::DatabaseBackend::MySql => format!(
                "REPLACE INTO {runs} (id, run_id, task_name, attempt, max_attempts, status, started_at_ms, finished_at_ms, duration_ms, error, node_id, traceparent, baggage)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
            ),
            _ => format!(
                "INSERT INTO {runs} (id, run_id, task_name, attempt, max_attempts, status, started_at_ms, finished_at_ms, duration_ms, error, node_id, traceparent, baggage)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT (id) DO UPDATE SET
                    status = EXCLUDED.status,
                    finished_at_ms = EXCLUDED.finished_at_ms,
                    duration_ms = EXCLUDED.duration_ms,
                    error = EXCLUDED.error,
                    traceparent = EXCLUDED.traceparent,
                    baggage = EXCLUDED.baggage"
            ),
        };
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);

        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [
                    row_id.into(),
                    record.run_id.clone().into(),
                    record.task_name.clone().into(),
                    (record.attempt as i64).into(),
                    (record.max_attempts as i64).into(),
                    record.status.as_str().into(),
                    record.started_at_ms.into(),
                    record.finished_at_ms.into(),
                    record.duration_ms.into(),
                    record.error.clone().into(),
                    record.node_id.clone().into(),
                    record.traceparent.clone().into(),
                    record.baggage.clone().into(),
                ],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to persist schedule run: {e}")))?;

        Ok(())
    }

    async fn list_runs(
        &self,
        task_name: Option<&str>,
        limit: u64,
    ) -> Result<Vec<ScheduleRunRecord>> {
        use syathir_orm::{ConnectionTrait, Statement};
        let runs = syathir_orm::validate_sql_ident(&self.runs_table)?;
        let backend = self.db.get_database_backend();
        let cap = i64::try_from(limit.max(1)).unwrap_or(i64::MAX);

        let (raw_sql, vals): (String, Vec<syathir_orm::Value>) = match task_name {
            Some(name) => (
                format!(
                    "SELECT run_id, task_name, attempt, max_attempts, status, started_at_ms, finished_at_ms, duration_ms, error, node_id, traceparent, baggage
                     FROM {runs} WHERE task_name = ? ORDER BY started_at_ms DESC, attempt DESC LIMIT ?"
                ),
                vec![name.to_string().into(), cap.into()],
            ),
            None => (
                format!(
                    "SELECT run_id, task_name, attempt, max_attempts, status, started_at_ms, finished_at_ms, duration_ms, error, node_id, traceparent, baggage
                     FROM {runs} ORDER BY started_at_ms DESC, attempt DESC LIMIT ?"
                ),
                vec![cap.into()],
            ),
        };
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);

        let rows = self
            .db
            .query_all(Statement::from_sql_and_values(backend, sql.as_ref(), vals))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to list schedule runs: {e}")))?;

        let map_err = |e: syathir_orm::DbErr| SyathirError::Database(e.to_string());
        rows.into_iter()
            .map(|row| {
                let status_str: String = row.try_get("", "status").map_err(map_err)?;
                Ok(ScheduleRunRecord {
                    run_id: row.try_get("", "run_id").map_err(map_err)?,
                    task_name: row.try_get("", "task_name").map_err(map_err)?,
                    attempt: row.try_get::<i64>("", "attempt").map_err(map_err)? as u32,
                    max_attempts: row.try_get::<i64>("", "max_attempts").map_err(map_err)? as u32,
                    status: ScheduleRunStatus::parse(&status_str)
                        .unwrap_or(ScheduleRunStatus::Failed),
                    started_at_ms: row.try_get("", "started_at_ms").map_err(map_err)?,
                    finished_at_ms: row.try_get("", "finished_at_ms").map_err(map_err)?,
                    duration_ms: row.try_get("", "duration_ms").map_err(map_err)?,
                    error: row.try_get("", "error").map_err(map_err)?,
                    node_id: row.try_get("", "node_id").map_err(map_err)?,
                    traceparent: row.try_get("", "traceparent").map_err(map_err)?,
                    baggage: row.try_get("", "baggage").map_err(map_err)?,
                })
            })
            .collect()
    }

    async fn prune_runs(&self, older_than_ms: u64) -> Result<u64> {
        use syathir_orm::{ConnectionTrait, Statement};
        let runs = syathir_orm::validate_sql_ident(&self.runs_table)?;
        let backend = self.db.get_database_backend();
        let raw_sql = format!("DELETE FROM {runs} WHERE started_at_ms <= ?");
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);
        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [i64::try_from(older_than_ms).unwrap_or(i64::MAX).into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to prune schedule runs: {e}")))?;
        Ok(res.rows_affected())
    }

    async fn record_dead_letter(&self, entry: &ScheduleDeadLetter) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let dlq = syathir_orm::validate_sql_ident(&self.dead_letters_table)?;
        let backend = self.db.get_database_backend();
        let raw_sql = format!(
            "INSERT INTO {dlq} (id, task_name, trigger_desc, attempts, max_attempts, last_error, failed_at_ms, traceparent, baggage, replayed_at_ms)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);
        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [
                    entry.id.clone().into(),
                    entry.task_name.clone().into(),
                    entry.trigger_desc.clone().into(),
                    (entry.attempts as i64).into(),
                    (entry.max_attempts as i64).into(),
                    entry.last_error.clone().into(),
                    entry.failed_at_ms.into(),
                    entry.traceparent.clone().into(),
                    entry.baggage.clone().into(),
                    entry.replayed_at_ms.into(),
                ],
            ))
            .await
            .map_err(|e| {
                SyathirError::Database(format!("Failed to insert schedule dead letter: {e}"))
            })?;
        Ok(())
    }

    async fn list_dead_letters(&self, limit: u64) -> Result<Vec<ScheduleDeadLetter>> {
        use syathir_orm::{ConnectionTrait, Statement};
        let dlq = syathir_orm::validate_sql_ident(&self.dead_letters_table)?;
        let backend = self.db.get_database_backend();
        let raw_sql = format!(
            "SELECT id, task_name, trigger_desc, attempts, max_attempts, last_error, failed_at_ms, traceparent, baggage, replayed_at_ms
             FROM {dlq} ORDER BY failed_at_ms DESC LIMIT ?"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);
        let rows = self
            .db
            .query_all(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [i64::try_from(limit.max(1)).unwrap_or(i64::MAX).into()],
            ))
            .await
            .map_err(|e| {
                SyathirError::Database(format!("Failed to list schedule dead letters: {e}"))
            })?;

        let map_err = |e: syathir_orm::DbErr| SyathirError::Database(e.to_string());
        rows.into_iter()
            .map(|row| {
                Ok(ScheduleDeadLetter {
                    id: row.try_get("", "id").map_err(map_err)?,
                    task_name: row.try_get("", "task_name").map_err(map_err)?,
                    trigger_desc: row.try_get("", "trigger_desc").map_err(map_err)?,
                    attempts: row.try_get::<i64>("", "attempts").map_err(map_err)? as u32,
                    max_attempts: row.try_get::<i64>("", "max_attempts").map_err(map_err)? as u32,
                    last_error: row.try_get("", "last_error").map_err(map_err)?,
                    failed_at_ms: row.try_get("", "failed_at_ms").map_err(map_err)?,
                    traceparent: row.try_get("", "traceparent").map_err(map_err)?,
                    baggage: row.try_get("", "baggage").map_err(map_err)?,
                    replayed_at_ms: row.try_get("", "replayed_at_ms").map_err(map_err)?,
                })
            })
            .collect()
    }

    async fn get_dead_letter(&self, id: &str) -> Result<Option<ScheduleDeadLetter>> {
        use syathir_orm::{ConnectionTrait, Statement};
        let dlq = syathir_orm::validate_sql_ident(&self.dead_letters_table)?;
        let backend = self.db.get_database_backend();
        let raw_sql = format!(
            "SELECT id, task_name, trigger_desc, attempts, max_attempts, last_error, failed_at_ms, traceparent, baggage, replayed_at_ms
             FROM {dlq} WHERE id = ?"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);
        let row = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [id.to_string().into()],
            ))
            .await
            .map_err(|e| {
                SyathirError::Database(format!("Failed to fetch schedule dead letter: {e}"))
            })?;

        let map_err = |e: syathir_orm::DbErr| SyathirError::Database(e.to_string());
        row.map(|r| {
            Ok(ScheduleDeadLetter {
                id: r.try_get("", "id").map_err(map_err)?,
                task_name: r.try_get("", "task_name").map_err(map_err)?,
                trigger_desc: r.try_get("", "trigger_desc").map_err(map_err)?,
                attempts: r.try_get::<i64>("", "attempts").map_err(map_err)? as u32,
                max_attempts: r.try_get::<i64>("", "max_attempts").map_err(map_err)? as u32,
                last_error: r.try_get("", "last_error").map_err(map_err)?,
                failed_at_ms: r.try_get("", "failed_at_ms").map_err(map_err)?,
                traceparent: r.try_get("", "traceparent").map_err(map_err)?,
                baggage: r.try_get("", "baggage").map_err(map_err)?,
                replayed_at_ms: r.try_get("", "replayed_at_ms").map_err(map_err)?,
            })
        })
        .transpose()
    }

    async fn mark_dead_letter_replayed(&self, id: &str, replayed_at_ms: i64) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, Statement};
        let dlq = syathir_orm::validate_sql_ident(&self.dead_letters_table)?;
        let backend = self.db.get_database_backend();
        let raw_sql = format!("UPDATE {dlq} SET replayed_at_ms = ? WHERE id = ?");
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);
        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [replayed_at_ms.into(), id.to_string().into()],
            ))
            .await
            .map_err(|e| {
                SyathirError::Database(format!("Failed to mark schedule DLQ replayed: {e}"))
            })?;
        Ok(res.rows_affected() > 0)
    }

    async fn purge_dead_letters(&self, older_than_ms: Option<u64>) -> Result<u64> {
        use syathir_orm::{ConnectionTrait, Statement};
        let dlq = syathir_orm::validate_sql_ident(&self.dead_letters_table)?;
        let backend = self.db.get_database_backend();
        let res = match older_than_ms {
            Some(cutoff) => {
                let raw_sql = format!("DELETE FROM {dlq} WHERE failed_at_ms <= ?");
                let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);
                self.db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        sql.as_ref(),
                        [i64::try_from(cutoff).unwrap_or(i64::MAX).into()],
                    ))
                    .await
            }
            None => {
                let sql = format!("DELETE FROM {dlq}");
                self.db.execute(Statement::from_string(backend, sql)).await
            }
        }
        .map_err(|e| {
            SyathirError::Database(format!("Failed to purge schedule dead letters: {e}"))
        })?;
        Ok(res.rows_affected())
    }
}
