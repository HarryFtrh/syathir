mod lua;
mod ops;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use async_trait::async_trait;
use syathir_core::{Result, SyathirError};

use crate::queue::job::{
    current_timestamp_ms, resolve_push_trace, DistributedJob, JobPayload, JobRegistry,
    DEFAULT_QUEUE_VISIBILITY_TIMEOUT_SECS,
};
use crate::queue::traits::{FailedJob, Job, Queue, QueueStats};

#[derive(Clone)]
pub struct RedisQueue {
    conn: syathir_redis::SharedRedisConn,
    queue_name: String,
    prefix: String,
    registry: Arc<JobRegistry>,
    visibility_timeout_secs: u64,
}

impl std::fmt::Debug for RedisQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisQueue")
            .field("queue_name", &self.queue_name)
            .field("prefix", &self.prefix)
            .field("visibility_timeout_secs", &self.visibility_timeout_secs)
            .finish()
    }
}

pub(super) fn partition_batch_payloads(
    entries: Vec<(u64, String, u64)>,
) -> (Vec<String>, Vec<(String, f64)>) {
    let mut ready = Vec::new();
    let mut delayed = Vec::new();
    for (delay_ms, json, available_at_ms) in entries {
        if delay_ms > 0 {
            delayed.push((json, available_at_ms as f64));
        } else {
            ready.push(json);
        }
    }
    (ready, delayed)
}

impl RedisQueue {
    pub fn connect(url: &str) -> Result<Self> {
        let client = redis::Client::open(url)
            .map_err(|e| SyathirError::Config(format!("Invalid Redis connection URL: {e}")))?;
        Ok(Self {
            conn: syathir_redis::SharedRedisConn::new(client),
            queue_name: syathir_core::config::DEFAULT_QUEUE_NAME.into(),
            prefix: syathir_core::config::DEFAULT_QUEUE_PREFIX.into(),
            registry: Arc::new(JobRegistry::new()),
            visibility_timeout_secs: DEFAULT_QUEUE_VISIBILITY_TIMEOUT_SECS,
        })
    }

    pub(super) async fn get_conn(&self) -> Result<redis::aio::MultiplexedConnection> {
        self.conn
            .get()
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis connection error: {e}")))
    }

    pub(super) async fn exec_with_retry<T, F, Fut>(&self, context: &str, op: F) -> Result<T>
    where
        F: Fn(redis::aio::MultiplexedConnection) -> Fut,
        Fut: std::future::Future<Output = redis::RedisResult<T>>,
    {
        self.conn
            .exec_with_retry(op)
            .await
            .map_err(|e| SyathirError::Internal(format!("{context}: {e}")))
    }

    pub(super) async fn exec_no_retry<T, F, Fut>(&self, context: &str, op: F) -> Result<T>
    where
        F: Fn(redis::aio::MultiplexedConnection) -> Fut,
        Fut: std::future::Future<Output = redis::RedisResult<T>>,
    {
        self.conn
            .exec_no_retry(op)
            .await
            .map_err(|e| SyathirError::Internal(format!("{context}: {e}")))
    }

    pub fn try_from_env() -> Result<Self> {
        let url = std::env::var("REDIS_URL").map_err(|_| {
            SyathirError::Config(
                "REDIS_URL environment variable is required to initialize RedisQueue".into(),
            )
        })?;
        let queue_name =
            syathir_core::env_or("QUEUE_NAME", syathir_core::config::DEFAULT_QUEUE_NAME);
        let prefix =
            syathir_core::env_or("QUEUE_PREFIX", syathir_core::config::DEFAULT_QUEUE_PREFIX);
        let vis_timeout = syathir_core::env_parse(
            "QUEUE_VISIBILITY_TIMEOUT_SECS",
            DEFAULT_QUEUE_VISIBILITY_TIMEOUT_SECS,
        )
        .unwrap_or(DEFAULT_QUEUE_VISIBILITY_TIMEOUT_SECS);
        let queue = Self::connect(&url)?
            .with_queue(queue_name)
            .with_prefix(prefix)
            .with_visibility_timeout_secs(vis_timeout);
        Ok(queue)
    }

    pub fn with_queue(mut self, queue: impl Into<String>) -> Self {
        self.queue_name = queue.into();
        self
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    pub fn with_registry(mut self, registry: Arc<JobRegistry>) -> Self {
        self.registry = registry;
        self
    }

    pub fn with_visibility_timeout_secs(mut self, secs: u64) -> Self {
        self.visibility_timeout_secs = secs.max(1);
        self
    }

    pub fn with_visibility_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.visibility_timeout_secs = timeout.as_secs().max(1);
        self
    }

    pub fn registry(&self) -> &Arc<JobRegistry> {
        &self.registry
    }

    pub fn queue_name(&self) -> &str {
        &self.queue_name
    }

    pub fn prefix(&self) -> &str {
        &self.prefix
    }
}

#[async_trait]
impl Queue for RedisQueue {
    async fn push(&self, job: Box<dyn Job>) -> Result<()> {
        self.push_batch(vec![job]).await
    }

    async fn push_batch(&self, jobs: Vec<Box<dyn Job>>) -> Result<()> {
        if jobs.is_empty() {
            return Ok(());
        }
        let now = current_timestamp_ms();
        let unique_map_key = self.unique_map_key();
        let mut entries: Vec<(u64, String, u64)> = Vec::with_capacity(jobs.len());
        let mut acquired_unique_locks: Vec<(String, String)> = Vec::new();
        // Subset of unique locks belonging to delayed jobs, released alone if the
        // delayed ZADD fails after ready jobs were already committed via RPUSH.
        let mut delayed_unique_locks: Vec<(String, String)> = Vec::new();
        for job in jobs {
            let id = format!("job-{}", uuid::Uuid::new_v4());
            let payload_str = match job.serialize_payload() {
                Ok(p) => p,
                Err(e) => {
                    self.release_acquired_unique_locks(&acquired_unique_locks)
                        .await;
                    return Err(e);
                }
            };
            let delay_ms = job.delay_ms();
            if let Some(uid) = job.unique_id().filter(|s| !s.trim().is_empty()) {
                let ukey = self.unique_key(&uid);
                let ttl_secs = self
                    .visibility_timeout_secs
                    .max(60)
                    .saturating_add(delay_ms / 1000);
                let claimed =
                    match lua::claim_unique_lock(self, &ukey, &unique_map_key, &id, ttl_secs).await
                    {
                        Ok(v) => v,
                        Err(e) => {
                            self.release_acquired_unique_locks(&acquired_unique_locks)
                                .await;
                            return Err(e);
                        }
                    };
                if claimed == 0 {
                    continue;
                }
                if delay_ms > 0 {
                    delayed_unique_locks.push((id.clone(), ukey.clone()));
                }
                acquired_unique_locks.push((id.clone(), ukey));
            }
            let retry_policy = job.retry_policy();
            let max_attempts = retry_policy
                .as_ref()
                .map_or_else(|| job.max_retries(), |p| p.max_attempts.max(1));
            let base_backoff_ms = retry_policy
                .as_ref()
                .map_or_else(|| job.base_backoff_ms(), |p| p.base_backoff_ms);
            let (traceparent, baggage) = resolve_push_trace(&*job);
            let available_at_ms = now.saturating_add(delay_ms);
            let job_payload = JobPayload {
                id,
                name: job.job_name().to_string(),
                queue: self.queue_name.clone(),
                payload: payload_str,
                attempts: 0,
                max_attempts,
                available_at_ms,
                base_backoff_ms,
                leased_at_ms: None,
                traceparent,
                baggage,
                retry_policy,
            };
            let json = match serde_json::to_string(&job_payload) {
                Ok(j) => j,
                Err(e) => {
                    self.release_acquired_unique_locks(&acquired_unique_locks)
                        .await;
                    return Err(SyathirError::Internal(format!(
                        "Failed to serialize job for Redis: {e}"
                    )));
                }
            };
            entries.push((delay_ms, json, available_at_ms));
        }
        let (ready_payloads, delayed_payloads) = partition_batch_payloads(entries);
        if ready_payloads.is_empty() && delayed_payloads.is_empty() {
            return Ok(());
        }
        use redis::AsyncCommands;
        if !ready_payloads.is_empty() {
            let queue_key = self.redis_key();
            let queue_key_ref = queue_key.as_str();
            let payloads_ref = &ready_payloads;
            if let Err(e) = self
                .exec_no_retry("Redis RPUSH batch error", |mut conn| async move {
                    conn.rpush::<_, _, ()>(queue_key_ref, payloads_ref).await
                })
                .await
            {
                self.release_acquired_unique_locks(&acquired_unique_locks)
                    .await;
                return Err(e);
            }
        }
        if !delayed_payloads.is_empty() {
            let delayed_key = self.delayed_key();
            let delayed_key_ref = delayed_key.as_str();
            let items_ref = delayed_payloads.as_slice();
            if let Err(e) = self
                .exec_with_retry("Redis ZADD batch error", |mut conn| async move {
                    let mut cmd = redis::cmd("ZADD");
                    cmd.arg(delayed_key_ref);
                    for (json, score) in items_ref {
                        cmd.arg(*score).arg(json.as_str());
                    }
                    let _: i64 = cmd.query_async(&mut conn).await?;
                    Ok(())
                })
                .await
            {
                if ready_payloads.is_empty() {
                    self.release_acquired_unique_locks(&acquired_unique_locks)
                        .await;
                } else {
                    // Ready jobs are already enqueued: keep their unique locks.
                    self.release_acquired_unique_locks(&delayed_unique_locks)
                        .await;
                }
                return Err(e);
            }
        }
        Ok(())
    }

    async fn stats(&self) -> Result<QueueStats> {
        use redis::AsyncCommands;
        let mut conn = self.get_conn().await?;
        let ready: u64 = conn.llen(self.redis_key()).await.unwrap_or(0);
        let delayed: u64 = conn.zcard(self.delayed_key()).await.unwrap_or(0);
        let pending = ready.saturating_add(delayed);
        let in_flight: u64 = conn.hlen(self.inflight_key()).await.unwrap_or(0);
        let failed: u64 = conn.llen(self.failed_key()).await.unwrap_or(0);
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
        Self::dead_letter(self, job_id, error).await
    }

    async fn dead_letter_fenced(
        &self,
        job_id: &str,
        attempts: Option<u32>,
        error: &str,
    ) -> Result<()> {
        Self::dead_letter_fenced(self, job_id, attempts, error).await
    }

    async fn extend_lease(&self, job_id: &str) -> Result<()> {
        Self::extend_lease(self, job_id).await
    }

    async fn extend_lease_fenced(&self, job_id: &str, attempts: Option<u32>) -> Result<()> {
        Self::extend_lease_fenced(self, job_id, attempts).await
    }

    async fn list_failed(&self) -> Result<Vec<FailedJob>> {
        Self::failed_jobs(self).await
    }

    async fn clear_failed(&self) -> Result<()> {
        let _ = Self::flush_failed(self).await?;
        Ok(())
    }

    async fn retry_failed(&self, job_id: &str) -> Result<bool> {
        Self::retry_failed(self, job_id).await
    }
}
