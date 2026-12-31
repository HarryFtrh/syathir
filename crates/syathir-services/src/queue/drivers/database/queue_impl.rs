use super::*;

#[cfg(feature = "database-queue")]
#[async_trait]
impl Queue for DatabaseQueue {
    async fn push(&self, job: Box<dyn Job>) -> Result<()> {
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
                &self.db,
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
                map.retain(|k, _| !k.starts_with("job-"));
                if map.len() > 4096 {
                    map.clear();
                }
            }
            map.insert(id, backoff);
            map.insert(name.to_string(), backoff);
        }
        Ok(())
    }

    async fn push_batch(&self, jobs: Vec<Box<dyn Job>>) -> Result<()> {
        if jobs.is_empty() {
            return Ok(());
        }
        use syathir_orm::TransactionTrait;
        let txn = self.db.begin().await.map_err(|e| {
            SyathirError::Database(format!("Failed to begin tx for batch push: {e}"))
        })?;
        for job in jobs {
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
                    &txn,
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
                    map.retain(|k, _| !k.starts_with("job-"));
                    if map.len() > 4096 {
                        map.clear();
                    }
                }
                map.insert(id, backoff);
                map.insert(name.to_string(), backoff);
            }
        }
        txn.commit()
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to commit batch push tx: {e}")))?;
        Ok(())
    }

    async fn stats(&self) -> Result<QueueStats> {
        use syathir_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let failed_table = self.resolved_failed_table()?;
        let now = current_timestamp_ms() as i64;
        let raw_pending = format!(
            "SELECT COUNT(*) AS c FROM {table} WHERE queue = ? AND reserved_at IS NULL AND available_at <= ?"
        );
        let pending_sql = syathir_orm::rewrite_placeholders(backend, &raw_pending);
        let raw_in_flight = format!(
            "SELECT COUNT(*) AS c FROM {table} WHERE queue = ? AND reserved_at IS NOT NULL"
        );
        let in_flight_sql = syathir_orm::rewrite_placeholders(backend, &raw_in_flight);
        let raw_failed = format!("SELECT COUNT(*) AS c FROM {failed_table} WHERE queue = ?");
        let failed_sql = syathir_orm::rewrite_placeholders(backend, &raw_failed);

        let pending_row = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                pending_sql.as_ref(),
                [self.queue_name.clone().into(), now.into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        let in_flight_row = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                in_flight_sql.as_ref(),
                [self.queue_name.clone().into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        let failed_row = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                failed_sql.as_ref(),
                [self.queue_name.clone().into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        let pending = pending_row
            .and_then(|r| r.try_get::<i64>("", "c").ok())
            .unwrap_or(0)
            .max(0) as u64;
        let in_flight = in_flight_row
            .and_then(|r| r.try_get::<i64>("", "c").ok())
            .unwrap_or(0)
            .max(0) as u64;
        let failed = failed_row
            .and_then(|r| r.try_get::<i64>("", "c").ok())
            .unwrap_or(0)
            .max(0) as u64;

        Ok(QueueStats {
            pending,
            in_flight,
            failed,
        })
    }

    async fn pop(&self) -> Result<Option<Box<dyn Job>>> {
        let opt_payload = self.pop_payload().await?;
        Ok(opt_payload.map(|payload| {
            Box::new(DistributedJob::from_payload(payload, self.registry.clone())) as Box<dyn Job>
        }))
    }

    async fn len(&self) -> usize {
        self.count().await.unwrap_or(0)
    }

    async fn ack(&self, job_id: &str) -> Result<()> {
        Self::ack(self, job_id).await
    }

    async fn ack_fenced(&self, job_id: &str, attempts: Option<u32>) -> Result<()> {
        Self::ack_fenced(self, job_id, attempts).await
    }

    async fn fail(&self, job_id: &str, error: &str, retry_delay_ms: Option<u64>) -> Result<()> {
        Self::fail(self, job_id, error, retry_delay_ms).await
    }

    async fn fail_fenced(
        &self,
        job_id: &str,
        attempts: Option<u32>,
        error: &str,
        retry_delay_ms: Option<u64>,
    ) -> Result<()> {
        Self::fail_fenced(self, job_id, attempts, error, retry_delay_ms).await
    }

    async fn dead_letter(&self, job_id: &str, error: &str) -> Result<()> {
        self.move_to_failed(job_id, error).await
    }

    async fn dead_letter_fenced(
        &self,
        job_id: &str,
        attempts: Option<u32>,
        error: &str,
    ) -> Result<()> {
        self.move_to_failed_fenced(job_id, attempts, error).await
    }

    async fn extend_lease(&self, job_id: &str) -> Result<()> {
        Self::extend_lease(self, job_id).await
    }

    async fn extend_lease_fenced(&self, job_id: &str, attempts: Option<u32>) -> Result<()> {
        Self::extend_lease_fenced(self, job_id, attempts).await
    }

    async fn list_failed(&self) -> Result<Vec<FailedJob>> {
        let limit = syathir_core::env_parse("QUEUE_FAILED_LIST_LIMIT", 200u64).unwrap_or(200);
        Self::failed_jobs(self, limit).await
    }

    async fn clear_failed(&self) -> Result<()> {
        let _ = Self::flush_failed(self).await?;
        Ok(())
    }

    async fn retry_failed(&self, job_id: &str) -> Result<bool> {
        Self::retry_failed(self, job_id).await
    }
}

#[cfg(all(test, feature = "database-queue"))]
mod failed_table_tests {
    use super::*;

    #[tokio::test]
    async fn database_queue_supports_custom_failed_table() {
        let db = syathir_orm::Db::connect("sqlite::memory:").await.unwrap();
        let queue = DatabaseQueue::new(db.conn.clone())
            .with_table("bg_jobs")
            .with_failed_table("bg_dead_letters");
        queue.ensure_table().await.unwrap();
        let id = queue
            .push_payload("mail.send", "{\"to\":\"a@b.c\"}", 1)
            .await
            .unwrap();
        queue.move_to_failed(&id, "smtp down").await.unwrap();
        let failed = queue.failed_jobs(10).await.unwrap();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].metadata.job_id, id);
    }
}
