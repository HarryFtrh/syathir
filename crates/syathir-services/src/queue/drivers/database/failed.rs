#[cfg(feature = "database-queue")]
use syathir_core::{Result, SyathirError};
#[cfg(feature = "database-queue")]
use syathir_orm::ConnectionTrait;

#[cfg(feature = "database-queue")]
use super::DatabaseQueue;
#[cfg(feature = "database-queue")]
use crate::queue::job::{current_timestamp_ms, JobMetadata};
#[cfg(feature = "database-queue")]
use crate::queue::traits::FailedJob;
#[cfg(feature = "database-queue")]
use crate::retry::RetryPolicy;

#[cfg(feature = "database-queue")]
fn build_failed_upsert_sql(
    backend: syathir_orm::DatabaseBackend,
    failed_table: &str,
    table: &str,
    where_clause: &str,
) -> String {
    let p1 = backend.placeholder(1);
    let p2 = backend.placeholder(2);
    let select_prefix = format!(
        "INSERT INTO {failed_table} (id, queue, name, payload, attempts, max_attempts, error, failed_at, traceparent, baggage, retry_policy_json)
             SELECT id, queue, name, payload, attempts, max_attempts, {p1}, {p2}, traceparent, baggage, retry_policy_json FROM {table} WHERE {where_clause}"
    );
    match backend {
        syathir_orm::DatabaseBackend::Postgres => format!(
            "{select_prefix}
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
            "{select_prefix}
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
            "{select_prefix}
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
    }
}

#[cfg(feature = "database-queue")]
impl DatabaseQueue {
    pub(super) async fn move_to_failed_on_conn<C: syathir_orm::ConnectionTrait>(
        &self,
        conn: &C,
        id: &str,
        error: &str,
    ) -> Result<()> {
        let _ = self
            .move_to_failed_on_conn_fenced(conn, id, None, error)
            .await?;
        Ok(())
    }

    pub(super) async fn move_to_failed_on_conn_fenced<C: syathir_orm::ConnectionTrait>(
        &self,
        conn: &C,
        id: &str,
        expected_attempts: Option<u32>,
        error: &str,
    ) -> Result<bool> {
        use syathir_orm::Statement;
        let backend = conn.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let failed_table = self.resolved_failed_table()?;

        let p1 = backend.placeholder(1);
        let p2 = backend.placeholder(2);
        let p3 = backend.placeholder(3);
        let where_clause = if expected_attempts.is_some() {
            let p4 = backend.placeholder(4);
            format!("id = {p3} AND reserved_at IS NOT NULL AND attempts = {p4}")
        } else {
            format!("id = {p3}")
        };

        let insert_sql = build_failed_upsert_sql(backend, &failed_table, table, &where_clause);

        let map_err = |e: syathir_orm::DbErr| {
            SyathirError::Database(format!("Failed to dead-letter job '{id}': {e}"))
        };
        let now = current_timestamp_ms() as i64;
        let inserted = if let Some(exp) = expected_attempts {
            conn.execute(Statement::from_sql_and_values(
                backend,
                &insert_sql,
                [error.into(), now.into(), id.into(), (exp as i64).into()],
            ))
            .await
            .map_err(map_err)?
            .rows_affected()
        } else {
            conn.execute(Statement::from_sql_and_values(
                backend,
                &insert_sql,
                [error.into(), now.into(), id.into()],
            ))
            .await
            .map_err(map_err)?
            .rows_affected()
        };

        if inserted == 0 && expected_attempts.is_some() {
            return Ok(false);
        }

        if let Some(exp) = expected_attempts {
            let delete_sql = format!(
                "DELETE FROM {table} WHERE id = {p1} AND reserved_at IS NOT NULL AND attempts = {p2}"
            );
            conn.execute(Statement::from_sql_and_values(
                backend,
                &delete_sql,
                [id.into(), (exp as i64).into()],
            ))
            .await
            .map_err(map_err)?;
        } else {
            let delete_sql = format!("DELETE FROM {table} WHERE id = {p1}");
            conn.execute(Statement::from_sql_and_values(
                backend,
                &delete_sql,
                [id.into()],
            ))
            .await
            .map_err(map_err)?;
        }
        Ok(true)
    }

    pub(super) async fn move_expired_to_failed(
        &self,
        id: &str,
        cutoff: i64,
        error: &str,
    ) -> Result<bool> {
        use syathir_orm::{Statement, TransactionTrait};
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let failed_table = self.resolved_failed_table()?;
        let map_err = |e: syathir_orm::DbErr| {
            SyathirError::Database(format!("Failed to dead-letter expired job '{id}': {e}"))
        };
        let p1 = backend.placeholder(1);
        let p2 = backend.placeholder(2);
        let p3 = backend.placeholder(3);
        let p4 = backend.placeholder(4);
        let where_clause = format!(
            "id = {p3} AND reserved_at IS NOT NULL AND reserved_at <= {p4} AND attempts >= max_attempts"
        );
        let insert_sql = build_failed_upsert_sql(backend, &failed_table, table, &where_clause);
        let delete_sql = format!(
            "DELETE FROM {table} WHERE id = {p1} AND reserved_at IS NOT NULL AND reserved_at <= {p2} AND attempts >= max_attempts"
        );

        let txn = self.db.begin().await.map_err(map_err)?;
        let inserted = txn
            .execute(Statement::from_sql_and_values(
                backend,
                &insert_sql,
                [
                    error.into(),
                    (current_timestamp_ms() as i64).into(),
                    id.into(),
                    cutoff.into(),
                ],
            ))
            .await
            .map_err(map_err)?
            .rows_affected();
        if inserted == 0 {
            txn.rollback().await.map_err(map_err)?;
            return Ok(false);
        }
        let deleted = txn
            .execute(Statement::from_sql_and_values(
                backend,
                &delete_sql,
                [id.into(), cutoff.into()],
            ))
            .await
            .map_err(map_err)?
            .rows_affected();
        if deleted == 0 {
            txn.rollback().await.map_err(map_err)?;
            return Ok(false);
        }
        txn.commit().await.map_err(map_err)?;
        self.job_backoffs
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id);
        tracing::warn!(job_id = %id, error = %error, "job exhausted retries; moved to dead-letter table");
        Ok(true)
    }

    pub(super) async fn move_to_failed(&self, id: &str, error: &str) -> Result<()> {
        self.move_to_failed_fenced(id, None, error).await
    }

    pub(super) async fn move_to_failed_fenced(
        &self,
        id: &str,
        expected_attempts: Option<u32>,
        error: &str,
    ) -> Result<()> {
        use syathir_orm::TransactionTrait;
        let map_err = |e: syathir_orm::DbErr| {
            SyathirError::Database(format!("Failed to dead-letter job '{id}': {e}"))
        };
        let txn = self.db.begin().await.map_err(map_err)?;
        let moved = self
            .move_to_failed_on_conn_fenced(&txn, id, expected_attempts, error)
            .await?;
        if !moved {
            txn.rollback().await.map_err(map_err)?;
            return Ok(());
        }
        txn.commit().await.map_err(map_err)?;
        self.job_backoffs
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id);
        tracing::warn!(job_id = %id, error = %error, "job exhausted retries; moved to dead-letter table");
        Ok(())
    }

    pub async fn failed_jobs(&self, limit: u64) -> Result<Vec<FailedJob>> {
        use syathir_orm::Statement;
        let backend = self.db.get_database_backend();
        let failed_table = self.resolved_failed_table()?;
        let p1 = backend.placeholder(1);
        let p2 = backend.placeholder(2);
        let sql = format!(
            "SELECT id, queue, name, payload, attempts, max_attempts, error, failed_at, traceparent, baggage, retry_policy_json FROM {failed_table}
             WHERE queue = {p1} ORDER BY failed_at DESC, id DESC LIMIT {p2}"
        );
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

        let p1 = backend.placeholder(1);
        let p2 = backend.placeholder(2);
        let p3 = backend.placeholder(3);
        let insert_sql = match backend {
            syathir_orm::DatabaseBackend::MySql => format!(
                "INSERT IGNORE INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json)
                 SELECT id, queue, name, payload, 0, max_attempts, {p1}, traceparent, baggage, retry_policy_json FROM {failed_table} WHERE id = {p2} AND queue = {p3}"
            ),
            _ => format!(
                "INSERT INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json)
                 SELECT id, queue, name, payload, 0, max_attempts, {p1}, traceparent, baggage, retry_policy_json FROM {failed_table} WHERE id = {p2} AND queue = {p3}
                 ON CONFLICT (id) DO NOTHING"
            ),
        };
        let delete_sql = format!("DELETE FROM {failed_table} WHERE id = {p1} AND queue = {p2}");

        let map_err = |e: syathir_orm::DbErr| {
            SyathirError::Database(format!("Failed to retry failed job '{id}': {e}"))
        };
        let txn = self.db.begin().await.map_err(map_err)?;
        let inserted = txn
            .execute(Statement::from_sql_and_values(
                backend,
                &insert_sql,
                [
                    (current_timestamp_ms() as i64).into(),
                    id.into(),
                    self.queue_name.clone().into(),
                ],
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
            [id.into(), self.queue_name.clone().into()],
        ))
        .await
        .map_err(map_err)?;
        txn.commit().await.map_err(map_err)?;
        Ok(true)
    }

    pub async fn flush_failed(&self) -> Result<u64> {
        use syathir_orm::Statement;
        let backend = self.db.get_database_backend();
        let failed_table = self.resolved_failed_table()?;
        let p1 = backend.placeholder(1);
        let sql = format!("DELETE FROM {failed_table} WHERE queue = {p1}");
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
        let p1 = backend.placeholder(1);
        let p2 = backend.placeholder(2);
        let sql = format!("DELETE FROM {failed_table} WHERE queue = {p1} AND failed_at <= {p2}");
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
}
