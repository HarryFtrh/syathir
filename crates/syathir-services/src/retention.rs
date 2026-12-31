#[cfg(feature = "storage")]
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use syathir_core::{Result, SyathirError};
use syathir_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};

/// Declarative pruning & optional archival rule for a single database table.
#[derive(Debug, Clone)]
pub struct RetentionRule {
    pub table: String,
    pub pk_column: String,
    pub timestamp_column: String,
    /// When `true`, `timestamp_column` stores Unix epoch milliseconds (`BIGINT`);
    /// when `false`, it stores ISO-8601 / `TIMESTAMP` values compared via RFC3339 string.
    pub timestamp_is_epoch_ms: bool,
    pub max_age: Duration,
    pub batch_size: usize,
    pub max_batches_per_run: usize,
    pub archive_prefix: Option<String>,
}

impl RetentionRule {
    pub fn new(
        table: impl Into<String>,
        timestamp_column: impl Into<String>,
        max_age: Duration,
    ) -> Self {
        Self {
            table: table.into(),
            pk_column: "id".to_string(),
            timestamp_column: timestamp_column.into(),
            timestamp_is_epoch_ms: false,
            max_age,
            batch_size: 1_000,
            max_batches_per_run: 50,
            archive_prefix: None,
        }
    }

    pub fn pk_column(mut self, col: impl Into<String>) -> Self {
        self.pk_column = col.into();
        self
    }

    pub fn epoch_ms(mut self) -> Self {
        self.timestamp_is_epoch_ms = true;
        self
    }

    pub fn batch_size(mut self, size: usize) -> Self {
        self.batch_size = size.clamp(1, 5_000);
        self
    }

    pub fn max_batches_per_run(mut self, max_batches: usize) -> Self {
        self.max_batches_per_run = max_batches.max(1);
        self
    }

    pub fn archive_to(mut self, prefix: impl Into<String>) -> Self {
        self.archive_prefix = Some(prefix.into());
        self
    }
}

/// Summary of a single [`RetentionRunner::run`] pass.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionReport {
    pub table: String,
    pub deleted_rows: u64,
    pub archived_batches: usize,
    pub archive_paths: Vec<String>,
}

/// Executes chunked data retention pruning (with optional NDJSON snapshot archival to
/// any [`crate::storage::Driver`] such as S3 or LocalDisk) without locking large tables.
pub struct RetentionRunner {
    db: DatabaseConnection,
    rules: Vec<RetentionRule>,
    #[cfg(feature = "storage")]
    archive_disk: Option<Arc<dyn crate::storage::Driver>>,
}

impl RetentionRunner {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            rules: Vec::new(),
            #[cfg(feature = "storage")]
            archive_disk: None,
        }
    }

    pub fn add_rule(mut self, rule: RetentionRule) -> Self {
        self.rules.push(rule);
        self
    }

    #[cfg(feature = "storage")]
    pub fn with_archive_disk(mut self, disk: Arc<dyn crate::storage::Driver>) -> Self {
        self.archive_disk = Some(disk);
        self
    }

    pub async fn run(&self) -> Result<Vec<RetentionReport>> {
        let mut reports = Vec::with_capacity(self.rules.len());
        for rule in &self.rules {
            reports.push(self.run_rule(rule).await?);
        }
        Ok(reports)
    }

    async fn run_rule(&self, rule: &RetentionRule) -> Result<RetentionReport> {
        let table = syathir_orm::validate_sql_ident(&rule.table)?;
        let pk_col = syathir_orm::validate_sql_ident(&rule.pk_column)?;
        let ts_col = syathir_orm::validate_sql_ident(&rule.timestamp_column)?;
        let backend = self.db.get_database_backend();
        let cutoff = chrono::Utc::now()
            - chrono::Duration::from_std(rule.max_age)
                .unwrap_or_else(|_| chrono::Duration::days(1));
        let cutoff_val: syathir_orm::Value = if rule.timestamp_is_epoch_ms {
            cutoff.timestamp_millis().into()
        } else {
            cutoff.to_rfc3339().into()
        };

        let mut deleted_rows = 0u64;
        let mut archived_batches = 0usize;
        let mut archive_paths = Vec::new();
        let p1_expr = match (backend, rule.timestamp_is_epoch_ms) {
            (DatabaseBackend::Postgres, false) => "CAST($1 AS TIMESTAMPTZ)",
            (DatabaseBackend::Postgres, true) => "$1",
            _ => "?",
        };
        let p2 = match backend {
            DatabaseBackend::Postgres => "$2",
            _ => "?",
        };

        for batch_idx in 0..rule.max_batches_per_run {
            let select_sql = format!(
                "SELECT {pk_col} FROM {table} WHERE {ts_col} < {p1_expr} ORDER BY {ts_col} ASC LIMIT {p2}"
            );
            let rows = self
                .db
                .query_all(Statement::from_sql_and_values(
                    backend,
                    &select_sql,
                    [cutoff_val.clone(), (rule.batch_size as i64).into()],
                ))
                .await
                .map_err(|e| SyathirError::Database(format!("Retention select error: {e}")))?;

            if rows.is_empty() {
                break;
            }

            let mut ids: Vec<syathir_orm::Value> = Vec::with_capacity(rows.len());
            let mut id_strings: Vec<String> = Vec::with_capacity(rows.len());
            for row in &rows {
                if let Ok(v) = row.try_get::<i64>("", pk_col) {
                    id_strings.push(v.to_string());
                    ids.push(v.into());
                } else if let Ok(v) = row.try_get::<i32>("", pk_col) {
                    id_strings.push(v.to_string());
                    ids.push(i64::from(v).into());
                } else if let Ok(v) = row.try_get::<String>("", pk_col) {
                    id_strings.push(v.clone());
                    ids.push(v.into());
                } else if let Ok(v) = row.try_get::<uuid::Uuid>("", pk_col) {
                    id_strings.push(v.to_string());
                    ids.push(v.to_string().into());
                }
            }
            if ids.is_empty() {
                break;
            }

            #[cfg(feature = "storage")]
            if let (Some(disk), Some(prefix)) = (&self.archive_disk, &rule.archive_prefix) {
                let mut ndjson = String::new();
                for id_str in &id_strings {
                    let line = serde_json::json!({
                        "table": table,
                        "pk": id_str,
                        "archived_at": chrono::Utc::now().to_rfc3339(),
                    });
                    ndjson.push_str(&line.to_string());
                    ndjson.push('\n');
                }
                let path = format!(
                    "{}/{}_{}_{}.ndjson",
                    prefix.trim_end_matches('/'),
                    table,
                    chrono::Utc::now().timestamp_millis(),
                    batch_idx
                );
                disk.put(&path, ndjson.as_bytes()).await?;
                archived_batches += 1;
                archive_paths.push(path);
            }
            #[cfg(not(feature = "storage"))]
            let _ = (
                batch_idx,
                &id_strings,
                &mut archived_batches,
                &mut archive_paths,
            );

            let placeholders: Vec<String> = (1..=ids.len())
                .map(|i| match backend {
                    DatabaseBackend::Postgres => format!("${i}"),
                    _ => "?".to_string(),
                })
                .collect();
            let delete_sql = format!(
                "DELETE FROM {table} WHERE {pk_col} IN ({})",
                placeholders.join(", ")
            );
            let res = self
                .db
                .execute(Statement::from_sql_and_values(backend, &delete_sql, ids))
                .await
                .map_err(|e| SyathirError::Database(format!("Retention delete error: {e}")))?;
            deleted_rows = deleted_rows.saturating_add(res.rows_affected());

            if rows.len() < rule.batch_size {
                break;
            }
        }

        Ok(RetentionReport {
            table: rule.table.clone(),
            deleted_rows,
            archived_batches,
            archive_paths,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn retention_runner_archives_and_prunes_old_rows_in_chunks() {
        let db = syathir_orm::Db::connect("sqlite::memory:").await.unwrap();
        db.conn
            .execute_unprepared(
                "CREATE TABLE audit_events (id INTEGER PRIMARY KEY, created_at_ms BIGINT NOT NULL)",
            )
            .await
            .unwrap();

        let now_ms = chrono::Utc::now().timestamp_millis();
        let old_ms = now_ms - (100 * 86_400 * 1000);
        for i in 1..=15i64 {
            let ts = if i <= 10 { old_ms } else { now_ms };
            db.conn
                .execute(Statement::from_sql_and_values(
                    DatabaseBackend::Sqlite,
                    "INSERT INTO audit_events (id, created_at_ms) VALUES (?, ?)",
                    [i.into(), ts.into()],
                ))
                .await
                .unwrap();
        }

        let rule = RetentionRule::new(
            "audit_events",
            "created_at_ms",
            Duration::from_secs(30 * 86_400),
        )
        .epoch_ms()
        .batch_size(4)
        .archive_to("archives/audit");

        #[cfg(feature = "storage")]
        let disk = Arc::new(crate::storage::MemoryDisk::default());
        #[cfg(feature = "storage")]
        let runner = RetentionRunner::new(db.conn.clone())
            .with_archive_disk(disk.clone())
            .add_rule(rule);
        #[cfg(not(feature = "storage"))]
        let runner = RetentionRunner::new(db.conn.clone()).add_rule(rule);

        let reports = runner.run().await.unwrap();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].deleted_rows, 10);
        #[cfg(feature = "storage")]
        {
            assert_eq!(reports[0].archived_batches, 3); // 4 + 4 + 2
            assert_eq!(reports[0].archive_paths.len(), 3);
            assert!(
                crate::storage::Driver::exists(disk.as_ref(), &reports[0].archive_paths[0])
                    .await
                    .unwrap()
            );
        }

        let remaining = db
            .conn
            .query_all(Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT id FROM audit_events",
            ))
            .await
            .unwrap();
        assert_eq!(remaining.len(), 5);
    }
}
