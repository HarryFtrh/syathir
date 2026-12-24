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
    conn: syathir_redis::SharedRedisConn,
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
fn is_connection_error(err: &redis::RedisError) -> bool {
    err.is_io_error() || err.is_connection_dropped()
}

#[cfg(feature = "redis-queue")]
fn partition_batch_payloads(entries: Vec<(u64, String, u64)>) -> (Vec<String>, Vec<(String, f64)>) {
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

#[cfg(feature = "redis-queue")]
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

    async fn get_conn(&self) -> Result<redis::aio::MultiplexedConnection> {
        self.conn
            .get()
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis connection error: {e}")))
    }

    async fn exec_with_retry<T, F, Fut>(&self, context: &str, op: F) -> Result<T>
    where
        F: Fn(redis::aio::MultiplexedConnection) -> Fut,
        Fut: std::future::Future<Output = redis::RedisResult<T>>,
    {
        let (conn, epoch) = self
            .conn
            .get_with_epoch()
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis connection error: {e}")))?;
        match op(conn).await {
            Ok(val) => Ok(val),
            Err(e) if is_connection_error(&e) => {
                // Epoch-guarded: a stale error cannot evict a freshly reconnected handle.
                self.conn.invalidate_if_epoch(epoch).await;
                let fresh = self.get_conn().await?;
                op(fresh)
                    .await
                    .map_err(|err| SyathirError::Internal(format!("{context}: {err}")))
            }
            Err(e) => Err(SyathirError::Internal(format!("{context}: {e}"))),
        }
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

    fn unique_map_key(&self) -> String {
        format!("{}:{{{}}}:unique_map", self.prefix, self.queue_name)
    }

    pub async fn push_payload(
        &self,
        name: &str,
        payload: &str,
        max_retries: u32,
    ) -> Result<String> {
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
            let json_c = json.clone();
            self.exec_with_retry("Redis ZADD error", |mut conn| {
                let dkey = dkey.clone();
                let json = json_c.clone();
                async move { conn.zadd::<_, _, _, ()>(&dkey, &json, score).await }
            })
            .await?;
        } else {
            let key = self.redis_key();
            let json_c = json.clone();
            self.exec_with_retry("Redis RPUSH error", |mut conn| {
                let key = key.clone();
                let json = json_c.clone();
                async move { conn.rpush::<_, _, ()>(&key, &json).await }
            })
            .await?;
        }

        Ok(id)
    }

    pub async fn pop_payload(&self) -> Result<Option<JobPayload>> {
        let now_ms = current_timestamp_ms();
        let timeout_ms = self.visibility_timeout_secs.saturating_mul(1000);
        let lease_cutoff_ms = now_ms.saturating_sub(timeout_ms);

        let queue_key = self.redis_key();
        let delayed_key = self.delayed_key();
        let inflight_key = self.inflight_key();
        let inflight_zset = self.inflight_zset_key();
        let failed_key = self.failed_key();
        let unique_map_key = self.unique_map_key();

        let val: Option<String> = self
            .exec_with_retry("Redis LPOP/Lua error", |mut conn| {
                let queue_key = queue_key.clone();
                let delayed_key = delayed_key.clone();
                let inflight_key = inflight_key.clone();
                let inflight_zset = inflight_zset.clone();
                let failed_key = failed_key.clone();
                let unique_map_key = unique_map_key.clone();
                async move {
                    let script = redis::Script::new(
                        r#"
            local queue_key = KEYS[1]
            local delayed_key = KEYS[2]
            local inflight_key = KEYS[3]
            local inflight_zset = KEYS[4]
            local failed_key = KEYS[5]
            local unique_map_key = KEYS[6]
            local now_ms = tonumber(ARGV[1])
            local lease_cutoff_ms = tonumber(ARGV[2])

            local function release_unique(job_id)
                local ukey = redis.call('HGET', unique_map_key, job_id)
                if ukey then
                    if redis.call('GET', ukey) == job_id then
                        redis.call('DEL', ukey)
                    end
                    redis.call('HDEL', unique_map_key, job_id)
                end
            end

            local function move_to_dlq(decoded, fallback_id, err_msg)
                local attempts = tonumber(decoded.attempts) or 0
                local max_attempts = tonumber(decoded.max_attempts) or 1
                local jid = decoded.id or fallback_id
                local failed_entry = {
                    job_name = decoded.name or "",
                    attempts = attempts,
                    error = err_msg,
                    payload = decoded.payload,
                    metadata = {
                        job_id = jid,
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
                    redis.call('LTRIM', failed_key, -10000, -1)
                end
                if jid then
                    release_unique(jid)
                end
            end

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
                            move_to_dlq(decoded, job_id, "Visibility timeout expired after max attempts")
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
                    else
                        move_to_dlq(job, job.id, "Job reached max attempts before execution")
                    end
                end
            end

            return nil
            "#,
                    );
                    script
                        .key(&queue_key)
                        .key(&delayed_key)
                        .key(&inflight_key)
                        .key(&inflight_zset)
                        .key(&failed_key)
                        .key(&unique_map_key)
                        .arg(now_ms)
                        .arg(lease_cutoff_ms)
                        .invoke_async(&mut conn)
                        .await
                }
            })
            .await?;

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
        let inflight_key = self.inflight_key();
        let inflight_zset = self.inflight_zset_key();
        let unique_map_key = self.unique_map_key();
        let id = id.to_string();
        let _: i32 = self
            .exec_with_retry("Redis ack error", |mut conn| {
                let inflight_key = inflight_key.clone();
                let inflight_zset = inflight_zset.clone();
                let unique_map_key = unique_map_key.clone();
                let id = id.clone();
                async move {
                    let script = redis::Script::new(
                        "redis.call('HDEL', KEYS[1], ARGV[1]); \
                         redis.call('ZREM', KEYS[2], ARGV[1]); \
                         local ukey = redis.call('HGET', KEYS[3], ARGV[1]); \
                         if ukey then \
                           if redis.call('GET', ukey) == ARGV[1] then \
                             redis.call('DEL', ukey); \
                           end \
                           redis.call('HDEL', KEYS[3], ARGV[1]); \
                         end \
                         return 1;",
                    );
                    script
                        .key(&inflight_key)
                        .key(&inflight_zset)
                        .key(&unique_map_key)
                        .arg(&id)
                        .invoke_async(&mut conn)
                        .await
                }
            })
            .await?;
        Ok(())
    }

    pub async fn fail(&self, id: &str, error: &str, delay_ms: Option<u64>) -> Result<()> {
        use redis::AsyncCommands;
        let inflight_key = self.inflight_key();
        let inflight_zset = self.inflight_zset_key();
        let id_owned = id.to_string();

        let raw: Option<String> = self
            .exec_with_retry("Redis HGET inflight error", |mut conn| {
                let inflight_key = inflight_key.clone();
                let id_owned = id_owned.clone();
                async move { conn.hget(&inflight_key, &id_owned).await }
            })
            .await?;

        let Some(json) = raw else {
            return Ok(());
        };
        let mut job: JobPayload = serde_json::from_str(&json)
            .map_err(|e| SyathirError::Internal(format!("Invalid job JSON in inflight: {e}")))?;

        if job.attempts < job.max_attempts {
            let backoff =
                delay_ms.unwrap_or_else(|| calculate_backoff_ms(job.attempts, job.base_backoff_ms));
            job.available_at_ms = current_timestamp_ms().saturating_add(backoff);
            job.leased_at_ms = None;
            let retry_json = serde_json::to_string(&job).map_err(|e| {
                SyathirError::Internal(format!("Failed to serialize retry job: {e}"))
            })?;
            if backoff > 0 {
                let delayed_key = self.delayed_key();
                let avail_ms = job.available_at_ms;
                let _: i32 = self
                    .exec_with_retry("Redis atomic delayed retry move error", |mut conn| {
                        let inflight_key = inflight_key.clone();
                        let inflight_zset = inflight_zset.clone();
                        let delayed_key = delayed_key.clone();
                        let id_owned = id_owned.clone();
                        let retry_json = retry_json.clone();
                        let json = json.clone();
                        async move {
                            let script = redis::Script::new(
                                "if redis.call('HGET', KEYS[1], ARGV[1]) == ARGV[4] then \
                                   redis.call('ZADD', KEYS[3], tonumber(ARGV[3]), ARGV[2]); \
                                   redis.call('HDEL', KEYS[1], ARGV[1]); \
                                   redis.call('ZREM', KEYS[2], ARGV[1]); \
                                   return 1; \
                                 end \
                                 return 0;",
                            );
                            script
                                .key(&inflight_key)
                                .key(&inflight_zset)
                                .key(&delayed_key)
                                .arg(&id_owned)
                                .arg(&retry_json)
                                .arg(avail_ms)
                                .arg(&json)
                                .invoke_async(&mut conn)
                                .await
                        }
                    })
                    .await?;
            } else {
                let queue_key = self.redis_key();
                let _: i32 = self
                    .exec_with_retry("Redis atomic retry move error", |mut conn| {
                        let inflight_key = inflight_key.clone();
                        let inflight_zset = inflight_zset.clone();
                        let queue_key = queue_key.clone();
                        let id_owned = id_owned.clone();
                        let retry_json = retry_json.clone();
                        let json = json.clone();
                        async move {
                            let script = redis::Script::new(
                                "if redis.call('HGET', KEYS[1], ARGV[1]) == ARGV[3] then \
                                   redis.call('RPUSH', KEYS[3], ARGV[2]); \
                                   redis.call('HDEL', KEYS[1], ARGV[1]); \
                                   redis.call('ZREM', KEYS[2], ARGV[1]); \
                                   return 1; \
                                 end \
                                 return 0;",
                            );
                            script
                                .key(&inflight_key)
                                .key(&inflight_zset)
                                .key(&queue_key)
                                .arg(&id_owned)
                                .arg(&retry_json)
                                .arg(&json)
                                .invoke_async(&mut conn)
                                .await
                        }
                    })
                    .await?;
            }
        } else {
            let failed_json = Self::serialize_failed_job(job, error)?;
            let failed_key = self.failed_key();
            let unique_map_key = self.unique_map_key();
            let _: i32 = self
                .exec_with_retry("Redis atomic DLQ move error", |mut conn| {
                    let inflight_key = inflight_key.clone();
                    let inflight_zset = inflight_zset.clone();
                    let failed_key = failed_key.clone();
                    let unique_map_key = unique_map_key.clone();
                    let id_owned = id_owned.clone();
                    let failed_json = failed_json.clone();
                    let json = json.clone();
                    async move {
                        let script = redis::Script::new(
                            "if redis.call('HGET', KEYS[1], ARGV[1]) == ARGV[3] then \
                               redis.call('RPUSH', KEYS[3], ARGV[2]); \
                               redis.call('LTRIM', KEYS[3], -10000, -1); \
                               redis.call('HDEL', KEYS[1], ARGV[1]); \
                               redis.call('ZREM', KEYS[2], ARGV[1]); \
                               local ukey = redis.call('HGET', KEYS[4], ARGV[1]); \
                               if ukey then \
                                 if redis.call('GET', ukey) == ARGV[1] then \
                                   redis.call('DEL', ukey); \
                                 end \
                                 redis.call('HDEL', KEYS[4], ARGV[1]); \
                               end \
                               return 1; \
                             end \
                             return 0;",
                        );
                        script
                            .key(&inflight_key)
                            .key(&inflight_zset)
                            .key(&failed_key)
                            .key(&unique_map_key)
                            .arg(&id_owned)
                            .arg(&failed_json)
                            .arg(&json)
                            .invoke_async(&mut conn)
                            .await
                    }
                })
                .await?;
        }
        Ok(())
    }

    pub async fn dead_letter(&self, id: &str, error: &str) -> Result<()> {
        use redis::AsyncCommands;
        let inflight_key = self.inflight_key();
        let inflight_zset = self.inflight_zset_key();
        let id_owned = id.to_string();

        let raw: Option<String> = self
            .exec_with_retry("Redis HGET inflight error", |mut conn| {
                let inflight_key = inflight_key.clone();
                let id_owned = id_owned.clone();
                async move { conn.hget(&inflight_key, &id_owned).await }
            })
            .await?;

        let Some(json) = raw else {
            return Ok(());
        };
        let job: JobPayload = serde_json::from_str(&json)
            .map_err(|e| SyathirError::Internal(format!("Invalid job JSON in inflight: {e}")))?;
        let failed_json = Self::serialize_failed_job(job, error)?;
        let failed_key = self.failed_key();
        let unique_map_key = self.unique_map_key();
        let _: i32 = self
            .exec_with_retry("Redis atomic DLQ move error", |mut conn| {
                let inflight_key = inflight_key.clone();
                let inflight_zset = inflight_zset.clone();
                let failed_key = failed_key.clone();
                let unique_map_key = unique_map_key.clone();
                let id_owned = id_owned.clone();
                let failed_json = failed_json.clone();
                let json = json.clone();
                async move {
                    let script = redis::Script::new(
                        "if redis.call('HGET', KEYS[1], ARGV[1]) == ARGV[3] then \
                           redis.call('RPUSH', KEYS[3], ARGV[2]); \
                           redis.call('LTRIM', KEYS[3], -10000, -1); \
                           redis.call('HDEL', KEYS[1], ARGV[1]); \
                           redis.call('ZREM', KEYS[2], ARGV[1]); \
                           local ukey = redis.call('HGET', KEYS[4], ARGV[1]); \
                           if ukey then \
                             if redis.call('GET', ukey) == ARGV[1] then \
                               redis.call('DEL', ukey); \
                             end \
                             redis.call('HDEL', KEYS[4], ARGV[1]); \
                           end \
                           return 1; \
                         end \
                         return 0;",
                    );
                    script
                        .key(&inflight_key)
                        .key(&inflight_zset)
                        .key(&failed_key)
                        .key(&unique_map_key)
                        .arg(&id_owned)
                        .arg(&failed_json)
                        .arg(&json)
                        .invoke_async(&mut conn)
                        .await
                }
            })
            .await?;
        Ok(())
    }

    pub async fn extend_lease(&self, id: &str) -> Result<()> {
        use redis::AsyncCommands;
        let inflight_key = self.inflight_key();
        let inflight_zset = self.inflight_zset_key();
        let unique_map_key = self.unique_map_key();
        let id_owned = id.to_string();
        let raw: Option<String> = self
            .exec_with_retry("Redis HGET extend_lease error", |mut conn| {
                let inflight_key = inflight_key.clone();
                let id_owned = id_owned.clone();
                async move { conn.hget(&inflight_key, &id_owned).await }
            })
            .await?;
        if let Some(json) = raw {
            if let Ok(mut job) = serde_json::from_str::<JobPayload>(&json) {
                let now_ms = current_timestamp_ms();
                job.leased_at_ms = Some(now_ms);
                let unique_ttl_secs = self.visibility_timeout_secs.max(60);
                if let Ok(updated) = serde_json::to_string(&job) {
                    // Atomic CAS HSET + ZADD + unique lock TTL extend: never resurrect an acked/reclaimed job.
                    let _: i32 = self
                        .exec_with_retry("Redis atomic extend_lease error", |mut conn| {
                            let inflight_key = inflight_key.clone();
                            let inflight_zset = inflight_zset.clone();
                            let unique_map_key = unique_map_key.clone();
                            let id_owned = id_owned.clone();
                            let updated = updated.clone();
                            let json = json.clone();
                            async move {
                                let script = redis::Script::new(
                                    "if redis.call('HGET', KEYS[1], ARGV[1]) == ARGV[3] then \
                                       redis.call('HSET', KEYS[1], ARGV[1], ARGV[2]); \
                                       redis.call('ZADD', KEYS[2], tonumber(ARGV[4]), ARGV[1]); \
                                       local ukey = redis.call('HGET', KEYS[3], ARGV[1]); \
                                       if ukey and redis.call('GET', ukey) == ARGV[1] then \
                                         redis.call('EXPIRE', ukey, tonumber(ARGV[5])); \
                                       end \
                                       return 1; \
                                     end \
                                     return 0;",
                                );
                                script
                                    .key(&inflight_key)
                                    .key(&inflight_zset)
                                    .key(&unique_map_key)
                                    .arg(&id_owned)
                                    .arg(&updated)
                                    .arg(&json)
                                    .arg(now_ms)
                                    .arg(unique_ttl_secs)
                                    .invoke_async(&mut conn)
                                    .await
                            }
                        })
                        .await?;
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
        let failed_key = self.failed_key();
        let raw_items: Vec<String> = self
            .exec_with_retry("Redis LRANGE failed_jobs error", |mut conn| {
                let failed_key = failed_key.clone();
                async move { conn.lrange(&failed_key, 0, -1).await }
            })
            .await?;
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
        let failed_key = self.failed_key();
        let queue_key = self.redis_key();
        let raw_items: Vec<String> = self
            .exec_with_retry("Redis LRANGE retry_failed error", |mut conn| {
                let failed_key = failed_key.clone();
                async move { conn.lrange(&failed_key, 0, -1).await }
            })
            .await?;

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
                    let moved: i32 = self
                        .exec_with_retry("Redis atomic retry_failed error", |mut conn| {
                            let failed_key = failed_key.clone();
                            let queue_key = queue_key.clone();
                            let raw = raw.clone();
                            let json = json.clone();
                            async move {
                                let script = redis::Script::new(
                                    "local removed = redis.call('LREM', KEYS[1], 1, ARGV[1]); \
                                     if removed > 0 then \
                                       redis.call('RPUSH', KEYS[2], ARGV[2]); \
                                       return 1; \
                                     end \
                                     return 0;",
                                );
                                script
                                    .key(&failed_key)
                                    .key(&queue_key)
                                    .arg(&raw)
                                    .arg(&json)
                                    .invoke_async(&mut conn)
                                    .await
                            }
                        })
                        .await?;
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
        let failed_key = self.failed_key();
        let len: u64 = self
            .exec_with_retry("Redis LLEN flush_failed error", |mut conn| {
                let failed_key = failed_key.clone();
                async move { conn.llen(&failed_key).await }
            })
            .await?;
        if len > 0 {
            self.exec_with_retry("Redis DEL flush_failed error", |mut conn| {
                let failed_key = failed_key.clone();
                async move { conn.del::<_, ()>(&failed_key).await }
            })
            .await?;
        }
        Ok(len)
    }

    pub async fn count(&self) -> Result<usize> {
        use redis::AsyncCommands;
        let key = self.redis_key();
        let len: usize = self
            .exec_with_retry("Redis LLEN error", |mut conn| {
                let key = key.clone();
                async move { conn.llen(&key).await }
            })
            .await?;
        Ok(len)
    }

    async fn release_acquired_unique_locks(&self, acquired: &[(String, String)]) {
        if acquired.is_empty() {
            return;
        }
        let unique_map_key = self.unique_map_key();
        let keys: Vec<String> = acquired.iter().map(|(_, ukey)| ukey.clone()).collect();
        let job_ids: Vec<String> = acquired.iter().map(|(jid, _)| jid.clone()).collect();
        if let Ok(mut conn) = self.get_conn().await {
            let _: std::result::Result<i64, _> =
                redis::cmd("DEL").arg(&keys).query_async(&mut conn).await;
            let _: std::result::Result<i64, _> = redis::cmd("HDEL")
                .arg(&unique_map_key)
                .arg(&job_ids)
                .query_async(&mut conn)
                .await;
        }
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
                let claimed: i32 = match self
                    .exec_with_retry("Redis unique job lock error", |mut conn| {
                        let ukey = ukey.clone();
                        let id = id.clone();
                        let unique_map_key = unique_map_key.clone();
                        async move {
                            let script = redis::Script::new(
                                "local cur = redis.call('GET', KEYS[1]); \
                                 if cur == ARGV[1] then \
                                   return 1; \
                                 end \
                                 if not cur then \
                                   redis.call('SET', KEYS[1], ARGV[1], 'EX', tonumber(ARGV[2])); \
                                   redis.call('HSET', KEYS[2], ARGV[1], KEYS[1]); \
                                   return 1; \
                                 end \
                                 return 0;",
                            );
                            script
                                .key(&ukey)
                                .key(&unique_map_key)
                                .arg(&id)
                                .arg(ttl_secs)
                                .invoke_async(&mut conn)
                                .await
                        }
                    })
                    .await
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
                acquired_unique_locks.push((id.clone(), ukey.clone()));
                if delay_ms > 0 {
                    delayed_unique_locks.push((id.clone(), ukey));
                }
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
            if let Err(e) = self
                .exec_with_retry("Redis RPUSH batch error", |mut conn| {
                    let queue_key = queue_key.clone();
                    let payloads = ready_payloads.clone();
                    async move { conn.rpush::<_, _, ()>(&queue_key, payloads).await }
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
            if let Err(e) = self
                .exec_with_retry("Redis ZADD batch error", |mut conn| {
                    let delayed_key = delayed_key.clone();
                    let items = delayed_payloads.clone();
                    async move {
                        let mut cmd = redis::cmd("ZADD");
                        cmd.arg(&delayed_key);
                        for (json, score) in &items {
                            cmd.arg(*score).arg(json);
                        }
                        let _: i64 = cmd.query_async(&mut conn).await?;
                        Ok(())
                    }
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
            q.unique_map_key(),
        ];
        for key in &keys {
            assert!(
                key.contains("{emails}"),
                "key `{key}` must include Redis Cluster hash tag `{{emails}}`"
            );
        }
    }

    #[test]
    fn redis_queue_partitions_ready_and_delayed_batch_payloads() {
        let entries = vec![
            (0, "ready-1".to_string(), 1000),
            (5000, "delayed-1".to_string(), 6000),
            (0, "ready-2".to_string(), 1000),
            (100, "delayed-2".to_string(), 1100),
        ];
        let (ready, delayed) = partition_batch_payloads(entries);
        assert_eq!(ready, vec!["ready-1", "ready-2"]);
        assert_eq!(
            delayed,
            vec![
                ("delayed-1".to_string(), 6000.0),
                ("delayed-2".to_string(), 1100.0),
            ]
        );
    }
}
