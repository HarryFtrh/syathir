#[cfg(feature = "database-queue")]
use std::sync::atomic::Ordering;

#[cfg(feature = "database-queue")]
use syathir_core::{Result, SyathirError};
#[cfg(feature = "database-queue")]
use syathir_orm::ConnectionTrait;
#[cfg(feature = "database-queue")]
use uuid::Uuid;

#[cfg(feature = "database-queue")]
use super::{DatabaseQueue, PushPayloadParams};
#[cfg(feature = "database-queue")]
use crate::queue::job::{current_timestamp_ms, resolve_push_trace, JobPayload, JOB_COUNTER};
#[cfg(feature = "database-queue")]
use crate::queue::traits::Job;
#[cfg(feature = "database-queue")]
use crate::retry::RetryPolicy;

#[cfg(feature = "database-queue")]
impl DatabaseQueue {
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

    pub(super) async fn push_payload_full_conn<C: syathir_orm::ConnectionTrait>(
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
        let now = i64::try_from(current_timestamp_ms()).unwrap_or(i64::MAX);
        let available_at =
            i64::try_from(current_timestamp_ms().saturating_add(delay_ms)).unwrap_or(i64::MAX);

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

        let ph = backend.placeholders(10);
        let sql = if unique_key.is_some_and(|s| !s.trim().is_empty()) {
            match backend {
                syathir_orm::DatabaseBackend::MySql => format!(
                    "INSERT IGNORE INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json)
                     VALUES ({ph})"
                ),
                _ => format!(
                    "INSERT INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json)
                     VALUES ({ph}) ON CONFLICT (id) DO NOTHING"
                ),
            }
        } else {
            format!(
                "INSERT INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json)
                 VALUES ({ph})"
            )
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
            .map_or_else(|| job.max_retries(), |p| p.max_attempts.max(1));
        let backoff = retry_policy
            .as_ref()
            .map_or_else(|| job.base_backoff_ms(), |p| p.base_backoff_ms);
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

    pub async fn pop_payload(&self) -> Result<Option<JobPayload>> {
        let now = current_timestamp_ms() as i64;
        let cutoff = now.saturating_sub(self.visibility_timeout.as_millis() as i64);
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();

        // Reclaim expired-lease poison jobs that already reached max_attempts into DLQ.
        if backend == syathir_orm::DatabaseBackend::Postgres {
            self.reclaim_expired_poison_jobs_postgres(backend, table, cutoff)
                .await;
        } else {
            self.reclaim_expired_poison_jobs_generic(backend, table, cutoff)
                .await;
        }

        if backend == syathir_orm::DatabaseBackend::MySql {
            return self.pop_payload_mysql(backend, table, now, cutoff).await;
        }

        self.pop_payload_returning(backend, table, now, cutoff)
            .await
    }

    async fn reclaim_expired_poison_jobs_postgres(
        &self,
        backend: syathir_orm::DatabaseBackend,
        table: &str,
        cutoff: i64,
    ) {
        use syathir_orm::{Statement, TransactionTrait};
        let Ok(txn) = self.db.begin().await else {
            return;
        };
        let expired_sql = format!(
            "SELECT id FROM {table} WHERE queue = $1 AND reserved_at IS NOT NULL AND reserved_at <= $2 AND attempts >= max_attempts LIMIT 100 FOR UPDATE SKIP LOCKED"
        );
        let Ok(expired_rows) = txn
            .query_all(Statement::from_sql_and_values(
                backend,
                &expired_sql,
                [self.queue_name.clone().into(), cutoff.into()],
            ))
            .await
        else {
            let _ = txn.rollback().await;
            return;
        };

        let mut moved_ids = Vec::new();
        let mut sweep_ok = true;
        for r in expired_rows {
            let Ok(expired_id) = r.try_get::<String>("", "id") else {
                continue;
            };
            if let Err(e) = self
                .move_to_failed_on_conn(
                    &txn,
                    &expired_id,
                    "Visibility timeout exceeded after max_attempts",
                )
                .await
            {
                tracing::warn!(job_id = %expired_id, error = %e, "Failed to move visibility-expired job to DLQ");
                sweep_ok = false;
                break;
            }
            moved_ids.push(expired_id);
        }

        if !sweep_ok || moved_ids.is_empty() {
            let _ = txn.rollback().await;
            return;
        }

        if let Err(e) = txn.commit().await {
            tracing::warn!(error = %e, "Failed to commit visibility-expired DLQ sweep");
            return;
        }

        let mut backoffs = self
            .job_backoffs
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for id in moved_ids {
            backoffs.remove(&id);
            tracing::warn!(job_id = %id, "job exhausted retries; moved to dead-letter table");
        }
    }

    async fn reclaim_expired_poison_jobs_generic(
        &self,
        backend: syathir_orm::DatabaseBackend,
        table: &str,
        cutoff: i64,
    ) {
        use syathir_orm::Statement;
        let expired_sql = format!(
            "SELECT id FROM {table} WHERE queue = ? AND reserved_at IS NOT NULL AND reserved_at <= ? AND attempts >= max_attempts LIMIT 100"
        );
        let Ok(expired_rows) = self
            .db
            .query_all(Statement::from_sql_and_values(
                backend,
                &expired_sql,
                [self.queue_name.clone().into(), cutoff.into()],
            ))
            .await
        else {
            return;
        };

        for r in expired_rows {
            let Ok(expired_id) = r.try_get::<String>("", "id") else {
                continue;
            };
            if let Err(e) = self
                .move_expired_to_failed(
                    &expired_id,
                    cutoff,
                    "Visibility timeout exceeded after max_attempts",
                )
                .await
            {
                tracing::warn!(job_id = %expired_id, error = %e, "Failed to move visibility-expired job to DLQ");
            }
        }
    }

    async fn pop_payload_mysql(
        &self,
        backend: syathir_orm::DatabaseBackend,
        table: &str,
        now: i64,
        cutoff: i64,
    ) -> Result<Option<JobPayload>> {
        use syathir_orm::{Statement, TransactionTrait};
        let map_err =
            |e: syathir_orm::DbErr| SyathirError::Database(format!("Failed to pop MySQL job: {e}"));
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

        let job_payload = self.row_to_job_payload(&row, now, 1, map_err)?;

        let update_sql =
            format!("UPDATE {table} SET reserved_at = ?, attempts = attempts + 1 WHERE id = ?");
        txn.execute(Statement::from_sql_and_values(
            backend,
            &update_sql,
            [now.into(), job_payload.id.clone().into()],
        ))
        .await
        .map_err(map_err)?;
        txn.commit().await.map_err(map_err)?;

        Ok(Some(job_payload))
    }

    async fn pop_payload_returning(
        &self,
        backend: syathir_orm::DatabaseBackend,
        table: &str,
        now: i64,
        cutoff: i64,
    ) -> Result<Option<JobPayload>> {
        use syathir_orm::Statement;
        let select_sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "UPDATE {table} SET reserved_at = $1, attempts = attempts + 1
                WHERE id = (
                    SELECT id FROM {table}
                    WHERE queue = $2 AND available_at <= $1 AND attempts < max_attempts AND (reserved_at IS NULL OR reserved_at <= $3)
                    ORDER BY available_at ASC, id ASC
                    FOR UPDATE SKIP LOCKED
                    LIMIT 1
                ) RETURNING id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json"
            ),
            _ => format!(
                "UPDATE {table} SET reserved_at = ?1, attempts = attempts + 1
                WHERE id = (
                    SELECT id FROM {table}
                    WHERE queue = ?2 AND available_at <= ?1 AND attempts < max_attempts AND (reserved_at IS NULL OR reserved_at <= ?3)
                    ORDER BY available_at ASC, id ASC
                    LIMIT 1
                ) RETURNING id, queue, name, payload, attempts, max_attempts, available_at, traceparent, baggage, retry_policy_json"
            ),
        };

        let stmt = Statement::from_sql_and_values(
            backend,
            &select_sql,
            [now.into(), self.queue_name.clone().into(), cutoff.into()],
        );

        let query_res = self
            .db
            .query_one(stmt)
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to pop database job: {e}")))?;

        match query_res {
            Some(row) => Ok(Some(self.row_to_job_payload(&row, now, 0, |e| {
                SyathirError::Database(e.to_string())
            })?)),
            None => Ok(None),
        }
    }

    fn row_to_job_payload<F>(
        &self,
        row: &syathir_orm::QueryResult,
        now: i64,
        attempts_delta: i64,
        map_err: F,
    ) -> Result<JobPayload>
    where
        F: Fn(syathir_orm::DbErr) -> SyathirError,
    {
        let id: String = row.try_get("", "id").map_err(&map_err)?;
        let queue: String = row.try_get("", "queue").map_err(&map_err)?;
        let name: String = row.try_get("", "name").map_err(&map_err)?;
        let payload: String = row.try_get("", "payload").map_err(&map_err)?;
        let attempts: i64 = row.try_get("", "attempts").map_err(&map_err)?;
        let max_attempts: i64 = row.try_get("", "max_attempts").map_err(&map_err)?;
        let available_at: i64 = row.try_get("", "available_at").map_err(&map_err)?;
        let traceparent: Option<String> = row.try_get("", "traceparent").ok().flatten();
        let baggage: Option<String> = row.try_get("", "baggage").ok().flatten();
        let policy_json: Option<String> = row.try_get("", "retry_policy_json").ok().flatten();
        let retry_policy: Option<RetryPolicy> = policy_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok());

        let base_backoff_ms = retry_policy.as_ref().map_or_else(
            || self.resolve_backoff_ms(&id, &name),
            |p| p.base_backoff_ms,
        );
        Ok(JobPayload {
            id,
            name,
            queue,
            payload,
            attempts: (attempts + attempts_delta) as u32,
            max_attempts: max_attempts as u32,
            available_at_ms: available_at as u64,
            base_backoff_ms,
            leased_at_ms: Some(now as u64),
            traceparent,
            baggage,
            retry_policy,
        })
    }

    pub async fn extend_lease(&self, id: &str) -> Result<()> {
        self.extend_lease_fenced(id, None).await
    }

    pub async fn extend_lease_fenced(
        &self,
        id: &str,
        expected_attempts: Option<u32>,
    ) -> Result<()> {
        use syathir_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let now = current_timestamp_ms() as i64;
        let p1 = backend.placeholder(1);
        let p2 = backend.placeholder(2);
        if let Some(exp) = expected_attempts {
            let p3 = backend.placeholder(3);
            let sql = format!(
                "UPDATE {table} SET reserved_at = {p1} WHERE id = {p2} AND reserved_at IS NOT NULL AND attempts = {p3}"
            );
            self.db
                .execute(Statement::from_sql_and_values(
                    backend,
                    &sql,
                    [now.into(), id.into(), (exp as i64).into()],
                ))
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Failed to extend lease for job '{id}': {e}"))
                })?;
        } else {
            let sql = format!(
                "UPDATE {table} SET reserved_at = {p1} WHERE id = {p2} AND reserved_at IS NOT NULL"
            );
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
        }
        Ok(())
    }

    pub async fn ack(&self, id: &str) -> Result<()> {
        self.ack_fenced(id, None).await
    }

    pub async fn ack_fenced(&self, id: &str, expected_attempts: Option<u32>) -> Result<()> {
        use syathir_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let p1 = backend.placeholder(1);
        let deleted = if let Some(exp) = expected_attempts {
            let p2 = backend.placeholder(2);
            let sql = format!(
                "DELETE FROM {table} WHERE id = {p1} AND reserved_at IS NOT NULL AND attempts = {p2}"
            );
            let stmt =
                Statement::from_sql_and_values(backend, &sql, [id.into(), (exp as i64).into()]);
            self.db
                .execute(stmt)
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Failed to ack database job '{id}': {e}"))
                })?
                .rows_affected()
        } else {
            let sql = format!("DELETE FROM {table} WHERE id = {p1}");
            let stmt = Statement::from_sql_and_values(backend, &sql, [id.into()]);
            self.db
                .execute(stmt)
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Failed to ack database job '{id}': {e}"))
                })?
                .rows_affected()
        };
        if deleted > 0 {
            self.job_backoffs
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(id);
        }
        Ok(())
    }

    pub async fn fail(&self, id: &str, error: &str, delay_ms: Option<u64>) -> Result<()> {
        self.fail_fenced(id, None, error, delay_ms).await
    }

    pub async fn fail_fenced(
        &self,
        id: &str,
        expected_attempts: Option<u32>,
        error: &str,
        delay_ms: Option<u64>,
    ) -> Result<()> {
        use syathir_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;

        let p1 = backend.placeholder(1);
        let p2 = backend.placeholder(2);
        let query_sql =
            format!("SELECT attempts, max_attempts, reserved_at FROM {table} WHERE id = {p1}");
        let query_stmt = Statement::from_sql_and_values(backend, &query_sql, [id.into()]);
        let row_opt = self.db.query_one(query_stmt).await.map_err(|e| {
            SyathirError::Database(format!("Failed to read job '{id}' during fail: {e}"))
        })?;
        let Some(row) = row_opt else {
            return Ok(());
        };
        let attempts: i64 = row
            .try_get("", "attempts")
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        let max_attempts: i64 = row
            .try_get("", "max_attempts")
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        let reserved_at: Option<i64> = row.try_get("", "reserved_at").ok().flatten();
        if let Some(exp) = expected_attempts {
            if reserved_at.is_none() || attempts != i64::from(exp) {
                return Ok(());
            }
        }
        if attempts >= max_attempts {
            return match self
                .move_to_failed_fenced(id, expected_attempts, error)
                .await
            {
                Ok(()) => Ok(()),
                Err(e) => {
                    tracing::error!(
                        job_id = %id,
                        error = %error,
                        dlq_error = %e,
                        "failed to move exhausted job to dead-letter table; marking lease expired for poison-job reclamation"
                    );
                    let res = if let Some(exp) = expected_attempts {
                        let expire_sql = format!(
                            "UPDATE {table} SET reserved_at = 0 WHERE id = {p1} AND reserved_at IS NOT NULL AND attempts = {p2}"
                        );
                        self.db
                            .execute(Statement::from_sql_and_values(
                                backend,
                                &expire_sql,
                                [id.into(), (exp as i64).into()],
                            ))
                            .await
                    } else {
                        let expire_sql =
                            format!("UPDATE {table} SET reserved_at = 0 WHERE id = {p1}");
                        self.db
                            .execute(Statement::from_sql_and_values(
                                backend,
                                &expire_sql,
                                [id.into()],
                            ))
                            .await
                    };
                    if let Err(expire_err) = res {
                        tracing::error!(job_id = %id, error = %expire_err, "Failed to expire lease on job after DLQ error");
                    }
                    Err(e)
                }
            };
        }

        let delay = i64::try_from(delay_ms.unwrap_or(1000)).unwrap_or(i64::MAX);
        let now = i64::try_from(current_timestamp_ms()).unwrap_or(i64::MAX);
        let next_available = now.saturating_add(delay);
        // Fence both explicit and implicit fail() calls against the observed attempts & active lease
        // so a stale worker can never release another worker's active lease.
        let fenced_attempts = expected_attempts.map_or(attempts, i64::from);
        let p3 = backend.placeholder(3);
        let release_sql = format!(
            "UPDATE {table} SET reserved_at = NULL, available_at = {p1} WHERE id = {p2} AND reserved_at IS NOT NULL AND attempts = {p3}"
        );
        let stmt = Statement::from_sql_and_values(
            backend,
            &release_sql,
            [next_available.into(), id.into(), fenced_attempts.into()],
        );
        self.db.execute(stmt).await.map_err(|e| {
            SyathirError::Database(format!("Failed to release database job '{id}': {e}"))
        })?;
        Ok(())
    }
}

#[cfg(all(test, feature = "database-queue"))]
mod tests {
    use super::*;
    use crate::queue::drivers::database::DatabaseQueue;
    use crate::queue::traits::Queue;

    #[tokio::test]
    async fn database_queue_deduplicates_unique_keys_and_fences_stale_ack_fail() {
        let db = syathir_orm::Db::connect("sqlite::memory:").await.unwrap();
        let queue = DatabaseQueue::new(db.conn.clone());
        queue.ensure_table().await.unwrap();

        let id1 = queue
            .push_payload_full_conn(
                &db.conn,
                PushPayloadParams {
                    name: "sync_order",
                    payload: r#"{"id":1}"#,
                    max_retries: 2,
                    delay_ms: 0,
                    traceparent: None,
                    baggage: None,
                    retry_policy: None,
                    unique_key: Some("order:1"),
                },
            )
            .await
            .unwrap();
        let id2 = queue
            .push_payload_full_conn(
                &db.conn,
                PushPayloadParams {
                    name: "sync_order",
                    payload: r#"{"id":1}"#,
                    max_retries: 2,
                    delay_ms: 0,
                    traceparent: None,
                    baggage: None,
                    retry_policy: None,
                    unique_key: Some("order:1"),
                },
            )
            .await
            .unwrap();
        assert_eq!(id1, id2, "unique_key must deduplicate queued jobs");
        assert_eq!(queue.len().await, 1);

        let popped = queue.pop().await.unwrap().expect("job must be popped");
        assert_eq!(popped.job_name(), "sync_order");
        let job_id = popped.job_id().unwrap().to_string();

        // Stale attempt=999 must not ack an attempt=1 job.
        queue.ack_fenced(&job_id, Some(999)).await.unwrap();
        assert_eq!(queue.len().await, 1);

        // Matching attempt=1 acks cleanly.
        queue.ack_fenced(&job_id, Some(1)).await.unwrap();
        assert_eq!(queue.len().await, 0);
    }
}
