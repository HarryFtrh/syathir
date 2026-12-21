use std::sync::Arc;

use async_trait::async_trait;
use syathir_core::{Result, SyathirError};
use uuid::Uuid;

use crate::queue::job::{
    calculate_backoff_ms, current_timestamp_ms, default_base_backoff_ms, resolve_push_trace,
    DistributedJob, JobMetadata, JobPayload, JobRegistry, DEFAULT_QUEUE_VISIBILITY_TIMEOUT_SECS,
};
use crate::queue::traits::{FailedJob, Job, Queue, QueueStats};

#[cfg(feature = "redis-queue")]
#[derive(Clone)]
pub struct RedisQueue {
    conn: crate::redis_conn::SharedRedisConn,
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
            conn: crate::redis_conn::SharedRedisConn::new(client),
            queue_name: syathir_core::config::DEFAULT_QUEUE_NAME.into(),
            prefix: syathir_core::config::DEFAULT_QUEUE_PREFIX.into(),
            registry: Arc::new(JobRegistry::new()),
            visibility_timeout_secs: DEFAULT_QUEUE_VISIBILITY_TIMEOUT_SECS,
        })
    }

    async fn get_conn(&self) -> Result<redis::aio::MultiplexedConnection> {
        self.conn
            .get()
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis connection error: {e}")))
    }

    async fn reset_conn(&self) {
        self.conn.invalidate().await;
    }

    pub fn try_from_env() -> Result<Self> {
        let url = std::env::var("REDIS_URL").map_err(|_| {
            SyathirError::Config("REDIS_URL environment variable is required to initialize RedisQueue".into())
        })?;
        let queue_name = syathir_core::env_or("QUEUE_NAME", syathir_core::config::DEFAULT_QUEUE_NAME);
        let prefix = syathir_core::env_or("QUEUE_PREFIX", syathir_core::config::DEFAULT_QUEUE_PREFIX);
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

    fn redis_key(&self) -> String {
        format!("{}:{{{}}}", self.prefix, self.queue_name)
    }

    fn delayed_key(&self) -> String {
        format!("{}:{{{}}}:delayed", self.prefix, self.queue_name)
    }

    fn inflight_key(&self) -> String {
        format!("{}:{{{}}}:inflight", self.prefix, self.queue_name)
    }

    fn inflight_zset_key(&self) -> String {
        format!("{}:{{{}}}:inflight_ts", self.prefix, self.queue_name)
    }

    fn failed_key(&self) -> String {
        format!("{}:{{{}}}:failed", self.prefix, self.queue_name)
    }

    fn unique_key(&self, unique_id: &str) -> String {
        format!("{}:{{{}}}:unique:{unique_id}", self.prefix, self.queue_name)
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

        let (traceparent, baggage) = syathir_core::current_trace_headers();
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
            traceparent,
            baggage,
            retry_policy: None,
        };

        let json = serde_json::to_string(&job)
            .map_err(|e| SyathirError::Internal(format!("Failed to serialize job: {e}")))?;

        if delay_ms > 0 {
            let dkey = self.delayed_key();
            let score = job.available_at_ms as f64;
            match conn.zadd::<_, _, _, ()>(&dkey, &json, score).await {
                Ok(()) => {}
                Err(e) if e.is_io_error() || e.is_connection_dropped() => {
                    self.reset_conn().await;
                    let mut fresh = self.get_conn().await?;
                    let _: () = fresh
                        .zadd(&dkey, &json, score)
                        .await
                        .map_err(|err| SyathirError::Internal(format!("Redis ZADD error: {err}")))?;
                }
                Err(e) => return Err(SyathirError::Internal(format!("Redis ZADD error: {e}"))),
            }
        } else {
            let key = self.redis_key();
            match conn.rpush::<_, _, ()>(&key, &json).await {
                Ok(()) => {}
                Err(e) if e.is_io_error() || e.is_connection_dropped() => {
                    self.reset_conn().await;
                    let mut fresh = self.get_conn().await?;
                    let _: () = fresh
                        .rpush(&key, &json)
                        .await
                        .map_err(|err| SyathirError::Internal(format!("Redis RPUSH error: {err}")))?;
                }
                Err(e) => return Err(SyathirError::Internal(format!("Redis RPUSH error: {e}"))),
            }
        }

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
            local delayed_key = KEYS[2]
            local inflight_key = KEYS[3]
            local inflight_zset = KEYS[4]
            local failed_key = KEYS[5]
            local now_ms = tonumber(ARGV[1])
            local lease_cutoff_ms = tonumber(ARGV[2])

            -- 1. O(log N) lease reclamation (bounded batch of 32 per pop)
            local expired_ids = redis.call('ZRANGEBYSCORE', inflight_zset, '-inf', lease_cutoff_ms, 'LIMIT', 0, 32)
            for _, job_id in ipairs(expired_ids) do
                redis.call('ZREM', inflight_zset, job_id)
                local raw_json = redis.call('HGET', inflight_key, job_id)
                if raw_json then
                    redis.call('HDEL', inflight_key, job_id)
                    local ok, decoded = pcall(cjson.decode, raw_json)
                    if ok and type(decoded) == 'table' then
                        local attempts = tonumber(decoded.attempts) or 0
                        local max_attempts = tonumber(decoded.max_attempts) or 1
                        if attempts >= max_attempts then
                            local err_msg = "Visibility timeout expired after max attempts"
                            local failed_entry = {
                                job_name = decoded.name or "",
                                attempts = attempts,
                                error = err_msg,
                                payload = decoded.payload,
                                metadata = {
                                    job_id = decoded.id or job_id,
                                    queue = decoded.queue or "default",
                                    job_name = decoded.name or "",
                                    attempts = attempts,
                                    max_attempts = max_attempts,
                                    available_at_ms = tonumber(decoded.available_at_ms) or now_ms,
                                    failed_at_ms = now_ms,
                                    last_error = err_msg,
                                    traceparent = decoded.traceparent,
                                    baggage = decoded.baggage,
                                    retry_policy = decoded.retry_policy
                                }
                            }
                            local f_ok, f_json = pcall(cjson.encode, failed_entry)
                            if f_ok then
                                redis.call('RPUSH', failed_key, f_json)
                            end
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

            -- 2. O(log N) promote due delayed jobs to ready list (bounded batch of 32)
            local due = redis.call('ZRANGEBYSCORE', delayed_key, '-inf', now_ms, 'LIMIT', 0, 32)
            for _, raw_due in ipairs(due) do
                if redis.call('ZREM', delayed_key, raw_due) == 1 then
                    redis.call('RPUSH', queue_key, raw_due)
                end
            end

            -- 3. O(1) pop ready job
            for _ = 1, 32 do
                local raw = redis.call('LPOP', queue_key)
                if not raw then
                    return nil
                end
                local ok, job = pcall(cjson.decode, raw)
                if ok and type(job) == 'table' then
                    local avail = tonumber(job.available_at_ms) or 0
                    local attempts = tonumber(job.attempts) or 0
                    local max_attempts = tonumber(job.max_attempts) or 1
                    if avail > now_ms then
                        redis.call('ZADD', delayed_key, avail, raw)
                    elseif attempts < max_attempts then
                        job.attempts = attempts + 1
                        job.leased_at_ms = now_ms
                        local updated_json = cjson.encode(job)
                        redis.call('HSET', inflight_key, job.id, updated_json)
                        redis.call('ZADD', inflight_zset, now_ms, job.id)
                        return updated_json
                    end
                end
            end

            return nil
            "#,
        );

        let val: Option<String> = script
            .key(self.redis_key())
            .key(self.delayed_key())
            .key(self.inflight_key())
            .key(self.inflight_zset_key())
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

    pub async fn ack(&self, id: &str) -> Result<()> {
        let mut conn = self.get_conn().await?;
        let script = redis::Script::new(
            "redis.call('HDEL', KEYS[1], ARGV[1]); \
             redis.call('ZREM', KEYS[2], ARGV[1]); \
             return 1;",
        );
        let _: i32 = script
            .key(self.inflight_key())
            .key(self.inflight_zset_key())
            .arg(id)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis ack error: {e}")))?;
        Ok(())
    }

    pub async fn fail(&self, id: &str, error: &str, delay_ms: Option<u64>) -> Result<()> {
        use redis::AsyncCommands;
        let mut conn = self.get_conn().await?;
        let inflight_key = self.inflight_key();
        let inflight_zset = self.inflight_zset_key();

        let raw: Option<String> = conn
            .hget(&inflight_key, id)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis HGET inflight error: {e}")))?;

        let Some(json) = raw else {
            return Ok(());
        };
        let mut job: JobPayload = serde_json::from_str(&json)
            .map_err(|e| SyathirError::Internal(format!("Invalid job JSON in inflight: {e}")))?;

        if job.attempts < job.max_attempts {
            let backoff = delay_ms
                .unwrap_or_else(|| calculate_backoff_ms(job.attempts, job.base_backoff_ms));
            job.available_at_ms = current_timestamp_ms().saturating_add(backoff);
            job.leased_at_ms = None;
            let retry_json = serde_json::to_string(&job)
                .map_err(|e| SyathirError::Internal(format!("Failed to serialize retry job: {e}")))?;
            if backoff > 0 {
                let script = redis::Script::new(
                    "if redis.call('HEXISTS', KEYS[1], ARGV[1]) == 1 then \
                       redis.call('ZADD', KEYS[3], tonumber(ARGV[3]), ARGV[2]); \
                       redis.call('HDEL', KEYS[1], ARGV[1]); \
                       redis.call('ZREM', KEYS[2], ARGV[1]); \
                       return 1; \
                     end \
                     return 0;",
                );
                let _: i32 = script
                    .key(&inflight_key)
                    .key(&inflight_zset)
                    .key(self.delayed_key())
                    .arg(id)
                    .arg(retry_json)
                    .arg(job.available_at_ms)
                    .invoke_async(&mut conn)
                    .await
                    .map_err(|e| SyathirError::Internal(format!("Redis atomic delayed retry move error: {e}")))?;
            } else {
                let script = redis::Script::new(
                    "if redis.call('HEXISTS', KEYS[1], ARGV[1]) == 1 then \
                       redis.call('RPUSH', KEYS[3], ARGV[2]); \
                       redis.call('HDEL', KEYS[1], ARGV[1]); \
                       redis.call('ZREM', KEYS[2], ARGV[1]); \
                       return 1; \
                     end \
                     return 0;",
                );
                let _: i32 = script
                    .key(&inflight_key)
                    .key(&inflight_zset)
                    .key(self.redis_key())
                    .arg(id)
                    .arg(retry_json)
                    .invoke_async(&mut conn)
                    .await
                    .map_err(|e| SyathirError::Internal(format!("Redis atomic retry move error: {e}")))?;
            }
        } else {
            let failed_json = Self::serialize_failed_job(job, error)?;
            let script = redis::Script::new(
                "if redis.call('HEXISTS', KEYS[1], ARGV[1]) == 1 then \
                   redis.call('RPUSH', KEYS[3], ARGV[2]); \
                   redis.call('HDEL', KEYS[1], ARGV[1]); \
                   redis.call('ZREM', KEYS[2], ARGV[1]); \
                   return 1; \
                 end \
                 return 0;",
            );
            let _: i32 = script
                .key(&inflight_key)
                .key(&inflight_zset)
                .key(self.failed_key())
                .arg(id)
                .arg(failed_json)
                .invoke_async(&mut conn)
                .await
                .map_err(|e| SyathirError::Internal(format!("Redis atomic DLQ move error: {e}")))?;
        }
        Ok(())
    }

    pub async fn dead_letter(&self, id: &str, error: &str) -> Result<()> {
        use redis::AsyncCommands;
        let mut conn = self.get_conn().await?;
        let inflight_key = self.inflight_key();
        let inflight_zset = self.inflight_zset_key();

        let raw: Option<String> = conn
            .hget(&inflight_key, id)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis HGET inflight error: {e}")))?;

        let Some(json) = raw else {
            return Ok(());
        };
        let job: JobPayload = serde_json::from_str(&json)
            .map_err(|e| SyathirError::Internal(format!("Invalid job JSON in inflight: {e}")))?;
        let failed_json = Self::serialize_failed_job(job, error)?;
        let script = redis::Script::new(
            "if redis.call('HGET', KEYS[1], ARGV[1]) == ARGV[3] then \
               redis.call('RPUSH', KEYS[3], ARGV[2]); \
               redis.call('HDEL', KEYS[1], ARGV[1]); \
               redis.call('ZREM', KEYS[2], ARGV[1]); \
               return 1; \
             end \
             return 0;",
        );
        let _: i32 = script
            .key(&inflight_key)
            .key(&inflight_zset)
            .key(self.failed_key())
            .arg(id)
            .arg(failed_json)
            .arg(&json)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis atomic DLQ move error: {e}")))?;
        Ok(())
    }

    pub async fn extend_lease(&self, id: &str) -> Result<()> {
        use redis::AsyncCommands;
        let mut conn = self.get_conn().await?;
        let inflight_key = self.inflight_key();
        let inflight_zset = self.inflight_zset_key();
        let raw: Option<String> = conn
            .hget(&inflight_key, id)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis HGET extend_lease error: {e}")))?;
        if let Some(json) = raw {
            if let Ok(mut job) = serde_json::from_str::<JobPayload>(&json) {
                let now_ms = current_timestamp_ms();
                job.leased_at_ms = Some(now_ms);
                if let Ok(updated) = serde_json::to_string(&job) {
                    // Atomic CAS HSET + ZADD: never resurrect a job that was acked or reclaimed by another worker.
                    let script = redis::Script::new(
                        "if redis.call('HGET', KEYS[1], ARGV[1]) == ARGV[3] then \
                           redis.call('HSET', KEYS[1], ARGV[1], ARGV[2]); \
                           redis.call('ZADD', KEYS[2], tonumber(ARGV[4]), ARGV[1]); \
                           return 1; \
                         end \
                         return 0;",
                    );
                    let _: i32 = script
                        .key(&inflight_key)
                        .key(&inflight_zset)
                        .arg(id)
                        .arg(updated)
                        .arg(&json)
                        .arg(now_ms)
                        .invoke_async(&mut conn)
                        .await
                        .map_err(|e| {
                            SyathirError::Internal(format!("Redis atomic extend_lease error: {e}"))
                        })?;
                }
            }
        }
        Ok(())
    }

    fn serialize_failed_job(job: JobPayload, error: &str) -> Result<String> {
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
                retry_policy: job.retry_policy,
            },
        };
        serde_json::to_string(&failed)
            .map_err(|e| SyathirError::Internal(format!("Failed to serialize DLQ job: {e}")))
    }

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
                    let job = JobPayload {
                        id: failed.metadata.job_id,
                        name: failed.job_name,
                        queue: failed.metadata.queue,
                        payload: failed.payload.unwrap_or_default(),
                        attempts: 0,
                        max_attempts: failed.metadata.max_attempts,
                        available_at_ms: current_timestamp_ms(),
                        base_backoff_ms: failed
                            .metadata
                            .retry_policy
                            .as_ref()
                            .map(|p| p.base_backoff_ms)
                            .unwrap_or_else(default_base_backoff_ms),
                        leased_at_ms: None,
                        traceparent: failed.metadata.traceparent,
                        baggage: failed.metadata.baggage,
                        retry_policy: failed.metadata.retry_policy,
                    };
                    let json = serde_json::to_string(&job).map_err(|e| {
                        SyathirError::Internal(format!("Failed to serialize retried job: {e}"))
                    })?;
                    let script = redis::Script::new(
                        "local removed = redis.call('LREM', KEYS[1], 1, ARGV[1]); \
                         if removed > 0 then \
                           redis.call('RPUSH', KEYS[2], ARGV[2]); \
                           return 1; \
                         end \
                         return 0;",
                    );
                    let moved: i32 = script
                        .key(&failed_key)
                        .key(self.redis_key())
                        .arg(&raw)
                        .arg(&json)
                        .invoke_async(&mut conn)
                        .await
                        .map_err(|e| {
                            SyathirError::Internal(format!("Redis atomic retry_failed error: {e}"))
                        })?;
                    if moved > 0 {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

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
        self.push_batch(vec![job]).await
    }

    async fn push_batch(&self, jobs: Vec<Box<dyn Job>>) -> Result<()> {
        if jobs.is_empty() {
            return Ok(());
        }
        let mut conn = self.get_conn().await?;
        let now = current_timestamp_ms();
        let mut payloads = Vec::with_capacity(jobs.len());
        let mut acquired_unique_keys: Vec<String> = Vec::new();
        for job in jobs {
            let id = format!("job-{}", uuid::Uuid::new_v4());
            let payload_str = match job.serialize_payload() {
                Ok(p) => p,
                Err(e) => {
                    if !acquired_unique_keys.is_empty() {
                        let _: std::result::Result<i64, _> = redis::cmd("DEL")
                            .arg(&acquired_unique_keys)
                            .query_async(&mut conn)
                            .await;
                    }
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
                let claimed: Option<String> = match redis::cmd("SET")
                    .arg(&ukey)
                    .arg(&id)
                    .arg("NX")
                    .arg("EX")
                    .arg(ttl_secs)
                    .query_async(&mut conn)
                    .await
                {
                    Ok(v) => v,
                    Err(e) => {
                        if !acquired_unique_keys.is_empty() {
                            let _: std::result::Result<i64, _> = redis::cmd("DEL")
                                .arg(&acquired_unique_keys)
                                .query_async(&mut conn)
                                .await;
                        }
                        return Err(SyathirError::Internal(format!(
                            "Redis unique job lock error: {e}"
                        )));
                    }
                };
                if claimed.is_none() {
                    continue;
                }
                acquired_unique_keys.push(ukey);
            }
            let retry_policy = job.retry_policy();
            let max_attempts = retry_policy
                .as_ref()
                .map(|p| p.max_attempts.max(1))
                .unwrap_or_else(|| job.max_retries());
            let base_backoff_ms = retry_policy
                .as_ref()
                .map(|p| p.base_backoff_ms)
                .unwrap_or_else(|| job.base_backoff_ms());
            let (traceparent, baggage) = resolve_push_trace(&*job);
            let job_payload = JobPayload {
                id,
                name: job.job_name().to_string(),
                queue: self.queue_name.clone(),
                payload: payload_str,
                attempts: 0,
                max_attempts,
                available_at_ms: now.saturating_add(delay_ms),
                base_backoff_ms,
                leased_at_ms: None,
                traceparent,
                baggage,
                retry_policy,
            };
            let json = match serde_json::to_string(&job_payload) {
                Ok(j) => j,
                Err(e) => {
                    if !acquired_unique_keys.is_empty() {
                        let _: std::result::Result<i64, _> = redis::cmd("DEL")
                            .arg(&acquired_unique_keys)
                            .query_async(&mut conn)
                            .await;
                    }
                    return Err(SyathirError::Internal(format!(
                        "Failed to serialize job for Redis: {e}"
                    )));
                }
            };
            payloads.push(json);
        }
        if payloads.is_empty() {
            return Ok(());
        }
        use redis::AsyncCommands;
        if let Err(e) = conn.rpush::<_, _, ()>(self.redis_key(), payloads).await {
            if !acquired_unique_keys.is_empty() {
                let _: std::result::Result<i64, _> = redis::cmd("DEL")
                    .arg(&acquired_unique_keys)
                    .query_async(&mut conn)
                    .await;
            }
            return Err(SyathirError::Internal(format!(
                "Redis RPUSH batch error: {e}"
            )));
        }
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
        Ok(opt_payload.map(|payload| {
            Box::new(DistributedJob::from_payload(payload, self.registry.clone())) as Box<dyn Job>
        }))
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

    async fn dead_letter(&self, job_id: &str, error: &str) -> Result<()> {
        RedisQueue::dead_letter(self, job_id, error).await
    }

    async fn extend_lease(&self, job_id: &str) -> Result<()> {
        RedisQueue::extend_lease(self, job_id).await
    }

    async fn list_failed(&self) -> Result<Vec<FailedJob>> {
        RedisQueue::failed_jobs(self).await
    }

    async fn clear_failed(&self) -> Result<()> {
        let _ = RedisQueue::flush_failed(self).await?;
        Ok(())
    }

    async fn retry_failed(&self, job_id: &str) -> Result<bool> {
        RedisQueue::retry_failed(self, job_id).await
    }
}

#[cfg(all(test, feature = "redis-queue"))]
mod tests {
    use super::*;

    #[test]
    fn redis_queue_keys_share_cluster_hash_tag() {
        let q = RedisQueue::connect("redis://127.0.0.1:6379")
            .unwrap()
            .with_prefix("app_q")
            .with_queue("emails");
        let keys = [
            q.redis_key(),
            q.delayed_key(),
            q.inflight_key(),
            q.inflight_zset_key(),
            q.failed_key(),
            q.unique_key("dedup-1"),
        ];
        for key in &keys {
            assert!(
                key.contains("{emails}"),
                "key `{key}` must include Redis Cluster hash tag `{{emails}}`"
            );
        }
    }
}
