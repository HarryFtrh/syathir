//! Redis-backed distributed queue driver.

use std::sync::Arc;

use async_trait::async_trait;
use syathir_core::{Result, SyathirError};
use uuid::Uuid;

use crate::queue::job::{
    calculate_backoff_ms, current_timestamp_ms, default_base_backoff_ms, DistributedJob,
    JobMetadata, JobPayload, JobRegistry, DEFAULT_QUEUE_VISIBILITY_TIMEOUT_SECS,
};
use crate::queue::traits::{FailedJob, Job, Queue, QueueStats};

#[cfg(feature = "redis-queue")]
#[derive(Clone)]
pub struct RedisQueue {
    client: redis::Client,
    conn: Arc<tokio::sync::OnceCell<redis::aio::MultiplexedConnection>>,
    queue_name: String,
    prefix: String,
    registry: Arc<JobRegistry>,
    visibility_timeout_secs: u64,
}

#[cfg(feature = "redis-queue")]
impl std::fmt::Debug for RedisQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisQueue")
            .field("queue_name", &self.queue_name)
            .field("prefix", &self.prefix)
            .field("visibility_timeout_secs", &self.visibility_timeout_secs)
            .finish()
    }
}

#[cfg(feature = "redis-queue")]
impl RedisQueue {
    pub fn connect(url: &str) -> Result<Self> {
        let client = redis::Client::open(url)
            .map_err(|e| SyathirError::Config(format!("Invalid Redis connection URL: {e}")))?;
        Ok(Self {
            client,
            conn: Arc::new(tokio::sync::OnceCell::new()),
            queue_name: syathir_core::config::DEFAULT_QUEUE_NAME.into(),
            prefix: syathir_core::config::DEFAULT_QUEUE_PREFIX.into(),
            registry: Arc::new(JobRegistry::new()),
            visibility_timeout_secs: DEFAULT_QUEUE_VISIBILITY_TIMEOUT_SECS,
        })
    }

    async fn get_conn(&self) -> Result<redis::aio::MultiplexedConnection> {
        let c = self
            .conn
            .get_or_try_init(|| async {
                self.client
                    .get_multiplexed_async_connection()
                    .await
                    .map_err(|e| SyathirError::Internal(format!("Redis connection error: {e}")))
            })
            .await?;
        Ok(c.clone())
    }

    /// Try to initialize RedisQueue from environment (`REDIS_URL`, `QUEUE_NAME`, `QUEUE_PREFIX`).
    pub fn try_from_env() -> Result<Self> {
        let url = std::env::var("REDIS_URL").map_err(|_| {
            SyathirError::Config("REDIS_URL environment variable is required to initialize RedisQueue".into())
        })?;
        let queue_name = syathir_core::env_or("QUEUE_NAME", syathir_core::config::DEFAULT_QUEUE_NAME);
        let prefix = syathir_core::env_or("QUEUE_PREFIX", syathir_core::config::DEFAULT_QUEUE_PREFIX);
        let queue = Self::connect(&url)?
            .with_queue(queue_name)
            .with_prefix(prefix);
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

    fn redis_key(&self) -> String {
        format!("{}:{}", self.prefix, self.queue_name)
    }

    fn inflight_key(&self) -> String {
        format!("{}:{}:inflight", self.prefix, self.queue_name)
    }

    fn failed_key(&self) -> String {
        format!("{}:{}:failed", self.prefix, self.queue_name)
    }

    pub async fn push_payload(&self, name: &str, payload: &str, max_retries: u32) -> Result<String> {
        self.push_payload_with_backoff(name, payload, max_retries, default_base_backoff_ms())
            .await
    }

    pub async fn push_payload_with_backoff(
        &self,
        name: &str,
        payload: &str,
        max_retries: u32,
        base_backoff_ms: u64,
    ) -> Result<String> {
        self.push_payload_with_delay_and_backoff(name, payload, max_retries, base_backoff_ms, 0)
            .await
    }

    pub async fn push_payload_with_delay_and_backoff(
        &self,
        name: &str,
        payload: &str,
        max_retries: u32,
        base_backoff_ms: u64,
        delay_ms: u64,
    ) -> Result<String> {
        use redis::AsyncCommands;
        let mut conn = self.get_conn().await?;

        let id = format!("job-{}", Uuid::new_v4());
        let job = JobPayload {
            id: id.clone(),
            name: name.to_string(),
            queue: self.queue_name.clone(),
            payload: payload.to_string(),
            attempts: 0,
            max_attempts: max_retries,
            available_at_ms: current_timestamp_ms().saturating_add(delay_ms),
            base_backoff_ms,
            leased_at_ms: None,
            traceparent: None,
            baggage: None,
        };

        let json = serde_json::to_string(&job)
            .map_err(|e| SyathirError::Internal(format!("Failed to serialize job: {e}")))?;

        let key = self.redis_key();
        let _: () = conn
            .rpush(key, json)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis RPUSH error: {e}")))?;

        Ok(id)
    }

    pub async fn pop_payload(&self) -> Result<Option<JobPayload>> {
        let mut conn = self.get_conn().await?;

        let now_ms = current_timestamp_ms();
        let timeout_ms = self.visibility_timeout_secs.saturating_mul(1000);
        let lease_cutoff_ms = now_ms.saturating_sub(timeout_ms);

        let script = redis::Script::new(
            r#"
            local queue_key = KEYS[1]
            local inflight_key = KEYS[2]
            local failed_key = KEYS[3]
            local now_ms = tonumber(ARGV[1])
            local lease_cutoff_ms = tonumber(ARGV[2])

            local inflight = redis.call('HGETALL', inflight_key)
            for i = 1, #inflight, 2 do
                local job_id = inflight[i]
                local raw_json = inflight[i + 1]
                local ok, decoded = pcall(cjson.decode, raw_json)
                if ok and type(decoded) == 'table' then
                    local leased_at = tonumber(decoded.leased_at_ms) or 0
                    if leased_at <= lease_cutoff_ms then
                        redis.call('HDEL', inflight_key, job_id)
                        local attempts = tonumber(decoded.attempts) or 0
                        local max_attempts = tonumber(decoded.max_attempts) or 1
                        if attempts >= max_attempts then
                            -- Job exhausted maximum allowed attempts; route directly to dead letter queue
                            redis.call('RPUSH', failed_key, raw_json)
                        else
                            decoded.leased_at_ms = cjson.null
                            local re_ok, re_json = pcall(cjson.encode, decoded)
                            if re_ok then
                                redis.call('LPUSH', queue_key, re_json)
                            else
                                redis.call('LPUSH', queue_key, raw_json)
                            end
                        end
                    end
                end
            end

            local items = redis.call('LRANGE', queue_key, 0, -1)
            for idx = 1, #items do
                local raw = items[idx]
                local ok, job = pcall(cjson.decode, raw)
                if ok and type(job) == 'table' then
                    local avail = tonumber(job.available_at_ms) or 0
                    local attempts = tonumber(job.attempts) or 0
                    local max_attempts = tonumber(job.max_attempts) or 1
                    if avail <= now_ms and attempts < max_attempts then
                        redis.call('LREM', queue_key, 1, raw)
                        job.attempts = attempts + 1
                        job.leased_at_ms = now_ms
                        local updated_json = cjson.encode(job)
                        redis.call('HSET', inflight_key, job.id, updated_json)
                        return updated_json
                    end
                end
            end

            return nil
            "#,
        );

        let val: Option<String> = script
            .key(self.redis_key())
            .key(self.inflight_key())
            .key(self.failed_key())
            .arg(now_ms)
            .arg(lease_cutoff_ms)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis LPOP/Lua error: {e}")))?;

        match val {
            Some(json) => {
                let job: JobPayload = serde_json::from_str(&json).map_err(|e| {
                    SyathirError::Internal(format!("Invalid job JSON from Redis: {e}"))
                })?;
                Ok(Some(job))
            }
            None => Ok(None),
        }
    }

    /// Acknowledge a leased job in Redis by removing it from the in-flight hash.
    pub async fn ack(&self, id: &str) -> Result<()> {
        use redis::AsyncCommands;
        let mut conn = self.get_conn().await?;
        let _: () = conn
            .hdel(self.inflight_key(), id)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis HDEL ack error: {e}")))?;
        Ok(())
    }

    /// Mark a leased Redis job as failed, either re-enqueuing it or moving it to the `{key}:failed` DLQ.
    pub async fn fail(&self, id: &str, error: &str, delay_ms: Option<u64>) -> Result<()> {
        use redis::AsyncCommands;
        let mut conn = self.get_conn().await?;
        let inflight_key = self.inflight_key();

        let raw: Option<String> = conn
            .hget(&inflight_key, id)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis HGET inflight error: {e}")))?;
        let _: () = conn
            .hdel(&inflight_key, id)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis HDEL inflight error: {e}")))?;

        let Some(json) = raw else {
            return Ok(());
        };
        let mut job: JobPayload = serde_json::from_str(&json)
            .map_err(|e| SyathirError::Internal(format!("Invalid job JSON in inflight: {e}")))?;

        if job.attempts < job.max_attempts {
            let backoff = delay_ms
                .unwrap_or_else(|| calculate_backoff_ms(job.attempts, job.base_backoff_ms));
            job.available_at_ms = current_timestamp_ms() + backoff;
            job.leased_at_ms = None;
            let retry_json = serde_json::to_string(&job)
                .map_err(|e| SyathirError::Internal(format!("Failed to serialize retry job: {e}")))?;
            let _: () = conn
                .rpush(self.redis_key(), retry_json)
                .await
                .map_err(|e| SyathirError::Internal(format!("Redis RPUSH retry error: {e}")))?;
        } else {
            let failed = FailedJob {
                job_name: job.name.clone(),
                attempts: job.attempts,
                error: error.to_string(),
                payload: Some(job.payload),
                metadata: JobMetadata {
                    job_id: job.id,
                    queue: job.queue,
                    job_name: job.name,
                    attempts: job.attempts,
                    max_attempts: job.max_attempts,
                    available_at_ms: job.available_at_ms,
                    failed_at_ms: Some(current_timestamp_ms()),
                    last_error: Some(error.to_string()),
                    traceparent: job.traceparent,
                    baggage: job.baggage,
                },
            };
            let dlq_json = serde_json::to_string(&failed)
                .map_err(|e| SyathirError::Internal(format!("Failed to serialize DLQ job: {e}")))?;
            let _: () = conn
                .rpush(self.failed_key(), dlq_json)
                .await
                .map_err(|e| SyathirError::Internal(format!("Redis RPUSH DLQ error: {e}")))?;
        }
        Ok(())
    }

    /// List all permanently failed jobs in the Redis DLQ (`{prefix}:{queue}:failed`).
    pub async fn failed_jobs(&self) -> Result<Vec<FailedJob>> {
        use redis::AsyncCommands;
        let mut conn = self.get_conn().await?;
        let raw_items: Vec<String> = conn
            .lrange(self.failed_key(), 0, -1)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis LRANGE failed_jobs error: {e}")))?;
        let mut jobs = Vec::with_capacity(raw_items.len());
        for raw in raw_items {
            let item: FailedJob = serde_json::from_str(&raw).map_err(|e| {
                SyathirError::Internal(format!("Invalid FailedJob JSON in Redis DLQ: {e}"))
            })?;
            jobs.push(item);
        }
        Ok(jobs)
    }

    /// Re-enqueue a permanently failed job from the Redis DLQ back to the active queue with attempts reset.
    pub async fn retry_failed(&self, id: &str) -> Result<bool> {
        use redis::AsyncCommands;
        let mut conn = self.get_conn().await?;
        let failed_key = self.failed_key();
        let raw_items: Vec<String> = conn
            .lrange(&failed_key, 0, -1)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis LRANGE retry_failed error: {e}")))?;

        for raw in raw_items {
            if let Ok(failed) = serde_json::from_str::<FailedJob>(&raw) {
                if failed.metadata.job_id == id {
                    let removed: i64 = conn
                        .lrem(&failed_key, 1, &raw)
                        .await
                        .map_err(|e| {
                            SyathirError::Internal(format!("Redis LREM retry_failed error: {e}"))
                        })?;
                    if removed > 0 {
                        let job = JobPayload {
                            id: failed.metadata.job_id,
                            name: failed.job_name,
                            queue: failed.metadata.queue,
                            payload: failed.payload.unwrap_or_default(),
                            attempts: 0,
                            max_attempts: failed.metadata.max_attempts,
                            available_at_ms: current_timestamp_ms(),
                            base_backoff_ms: default_base_backoff_ms(),
                            leased_at_ms: None,
                            traceparent: failed.metadata.traceparent,
                            baggage: failed.metadata.baggage,
                        };
                        let json = serde_json::to_string(&job).map_err(|e| {
                            SyathirError::Internal(format!(
                                "Failed to serialize retried job: {e}"
                            ))
                        })?;
                        let _: () = conn.rpush(self.redis_key(), json).await.map_err(|e| {
                            SyathirError::Internal(format!("Redis RPUSH retry_failed error: {e}"))
                        })?;
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    /// Flush all permanently failed jobs from the Redis DLQ and return the number of removed jobs.
    pub async fn flush_failed(&self) -> Result<u64> {
        use redis::AsyncCommands;
        let mut conn = self.get_conn().await?;
        let failed_key = self.failed_key();
        let len: u64 = conn
            .llen(&failed_key)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis LLEN flush_failed error: {e}")))?;
        if len > 0 {
            let _: () = conn
                .del(&failed_key)
                .await
                .map_err(|e| SyathirError::Internal(format!("Redis DEL flush_failed error: {e}")))?;
        }
        Ok(len)
    }

    pub async fn count(&self) -> Result<usize> {
        use redis::AsyncCommands;
        let mut conn = self.get_conn().await?;

        let key = self.redis_key();
        let len: usize = conn
            .llen(key)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis LLEN error: {e}")))?;
        Ok(len)
    }
}

#[cfg(feature = "redis-queue")]
#[async_trait]
impl Queue for RedisQueue {
    async fn push(&self, job: Box<dyn Job>) -> Result<()> {
        let name = job.job_name();
        let payload = job.serialize_payload()?;
        let retries = job.max_retries();
        let backoff_ms = job.base_backoff_ms();
        let delay_ms = job.delay_ms();
        self.push_payload_with_delay_and_backoff(name, &payload, retries, backoff_ms, delay_ms)
            .await?;
        Ok(())
    }

    async fn push_batch(&self, jobs: Vec<Box<dyn Job>>) -> Result<()> {
        if jobs.is_empty() {
            return Ok(());
        }
        let mut conn = self.get_conn().await?;
        let now = current_timestamp_ms();
        let mut payloads = Vec::with_capacity(jobs.len());
        for job in jobs {
            let id = uuid::Uuid::new_v4().to_string();
            let payload_str = job.serialize_payload()?;
            let delay_ms = job.delay_ms();
            let job_payload = JobPayload {
                id,
                name: job.job_name().to_string(),
                queue: self.queue_name.clone(),
                payload: payload_str,
                attempts: 0,
                max_attempts: job.max_retries(),
                available_at_ms: now.saturating_add(delay_ms),
                base_backoff_ms: job.base_backoff_ms(),
                leased_at_ms: None,
                traceparent: None,
                baggage: None,
            };
            let json = serde_json::to_string(&job_payload)
                .map_err(|e| SyathirError::Internal(format!("Failed to serialize job for Redis: {e}")))?;
            payloads.push(json);
        }
        use redis::AsyncCommands;
        let _: () = conn
            .rpush(self.redis_key(), payloads)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis RPUSH batch error: {e}")))?;
        Ok(())
    }

    async fn stats(&self) -> Result<QueueStats> {
        use redis::AsyncCommands;
        let mut conn = self.get_conn().await?;
        let pending: u64 = conn.llen(self.redis_key()).await.unwrap_or(0);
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
        match opt_payload {
            Some(payload) => {
                let job = DistributedJob {
                    metadata: JobMetadata {
                        job_id: payload.id.clone(),
                        queue: payload.queue.clone(),
                        job_name: payload.name.clone(),
                        attempts: payload.attempts,
                        max_attempts: payload.max_attempts,
                        available_at_ms: payload.available_at_ms,
                        failed_at_ms: None,
                        last_error: None,
                        traceparent: payload.traceparent.clone(),
                        baggage: payload.baggage.clone(),
                    },
                    name: payload.name,
                    payload: payload.payload,
                    base_backoff_ms: payload.base_backoff_ms,
                    leased_at_ms: payload.leased_at_ms,
                    registry: self.registry.clone(),
                };
                Ok(Some(Box::new(job)))
            }
            None => Ok(None),
        }
    }

    async fn len(&self) -> usize {
        self.count().await.unwrap_or(0)
    }

    async fn ack(&self, job_id: &str) -> Result<()> {
        RedisQueue::ack(self, job_id).await
    }

    async fn fail(&self, job_id: &str, error: &str, retry_delay_ms: Option<u64>) -> Result<()> {
        RedisQueue::fail(self, job_id, error, retry_delay_ms).await
    }
}

