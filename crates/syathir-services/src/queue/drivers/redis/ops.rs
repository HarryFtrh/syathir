use syathir_core::{Result, SyathirError};
use uuid::Uuid;

use super::{lua, RedisQueue};
use crate::queue::job::{
    calculate_backoff_ms, current_timestamp_ms, default_base_backoff_ms, JobMetadata, JobPayload,
};
use crate::queue::traits::FailedJob;

impl RedisQueue {
    pub(super) fn redis_key(&self) -> String {
        format!("{}:{{{}}}", self.prefix, self.queue_name)
    }

    pub(super) fn delayed_key(&self) -> String {
        format!("{}:{{{}}}:delayed", self.prefix, self.queue_name)
    }

    pub(super) fn inflight_key(&self) -> String {
        format!("{}:{{{}}}:inflight", self.prefix, self.queue_name)
    }

    pub(super) fn inflight_zset_key(&self) -> String {
        format!("{}:{{{}}}:inflight_ts", self.prefix, self.queue_name)
    }

    pub(super) fn failed_key(&self) -> String {
        format!("{}:{{{}}}:failed", self.prefix, self.queue_name)
    }

    pub(super) fn unique_key(&self, unique_id: &str) -> String {
        format!("{}:{{{}}}:unique:{unique_id}", self.prefix, self.queue_name)
    }

    pub(super) fn unique_map_key(&self) -> String {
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
        let json_ref = json.as_str();

        if delay_ms > 0 {
            let dkey = self.delayed_key();
            let dkey_ref = dkey.as_str();
            let score = job.available_at_ms as f64;
            self.exec_with_retry("Redis ZADD error", |mut conn| async move {
                conn.zadd::<_, _, _, ()>(dkey_ref, json_ref, score).await
            })
            .await?;
        } else {
            let key = self.redis_key();
            let key_ref = key.as_str();
            self.exec_no_retry("Redis RPUSH error", |mut conn| async move {
                conn.rpush::<_, _, ()>(key_ref, json_ref).await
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

        let val = lua::pop_payload(
            self,
            &queue_key,
            &delayed_key,
            &inflight_key,
            &inflight_zset,
            &failed_key,
            &unique_map_key,
            now_ms,
            lease_cutoff_ms,
        )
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
        self.ack_fenced(id, None).await
    }

    pub async fn ack_fenced(&self, id: &str, expected_attempts: Option<u32>) -> Result<()> {
        let inflight_key = self.inflight_key();
        let inflight_zset = self.inflight_zset_key();
        let unique_map_key = self.unique_map_key();

        let Some(exp) = expected_attempts else {
            return lua::ack(self, &inflight_key, &inflight_zset, &unique_map_key, id).await;
        };

        lua::ack_fenced(
            self,
            &inflight_key,
            &inflight_zset,
            &unique_map_key,
            id,
            Some(exp),
        )
        .await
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
        use redis::AsyncCommands;
        let inflight_key = self.inflight_key();
        let inflight_key_ref = inflight_key.as_str();
        let inflight_zset = self.inflight_zset_key();

        let raw: Option<String> = self
            .exec_with_retry("Redis HGET inflight error", |mut conn| async move {
                conn.hget(inflight_key_ref, id).await
            })
            .await?;

        let Some(json) = raw else {
            return Ok(());
        };
        let mut job: JobPayload = serde_json::from_str(&json)
            .map_err(|e| SyathirError::Internal(format!("Invalid job JSON in inflight: {e}")))?;
        if let Some(exp) = expected_attempts {
            if job.attempts != exp {
                return Ok(());
            }
        }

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
                let unique_map_key = self.unique_map_key();
                let unique_ttl_secs = self
                    .visibility_timeout_secs
                    .max(60)
                    .saturating_add(backoff.div_ceil(1000));
                lua::delayed_retry(
                    self,
                    &inflight_key,
                    &inflight_zset,
                    &delayed_key,
                    &unique_map_key,
                    id,
                    &retry_json,
                    job.available_at_ms,
                    Some(expected_attempts.unwrap_or(job.attempts)),
                    unique_ttl_secs,
                )
                .await?;
            } else {
                let queue_key = self.redis_key();
                lua::immediate_retry(
                    self,
                    &inflight_key,
                    &inflight_zset,
                    &queue_key,
                    id,
                    &retry_json,
                    Some(expected_attempts.unwrap_or(job.attempts)),
                )
                .await?;
            }
        } else {
            let observed_attempts = expected_attempts.unwrap_or(job.attempts);
            let failed_json = Self::serialize_failed_job(job, error)?;
            let failed_key = self.failed_key();
            let unique_map_key = self.unique_map_key();
            lua::move_to_dlq(
                self,
                &inflight_key,
                &inflight_zset,
                &failed_key,
                &unique_map_key,
                id,
                &failed_json,
                Some(observed_attempts),
            )
            .await?;
        }
        Ok(())
    }

    pub async fn dead_letter(&self, id: &str, error: &str) -> Result<()> {
        self.dead_letter_fenced(id, None, error).await
    }

    pub async fn dead_letter_fenced(
        &self,
        id: &str,
        expected_attempts: Option<u32>,
        error: &str,
    ) -> Result<()> {
        use redis::AsyncCommands;
        let inflight_key = self.inflight_key();
        let inflight_key_ref = inflight_key.as_str();
        let inflight_zset = self.inflight_zset_key();

        let raw: Option<String> = self
            .exec_with_retry("Redis HGET inflight error", |mut conn| async move {
                conn.hget(inflight_key_ref, id).await
            })
            .await?;

        let Some(json) = raw else {
            return Ok(());
        };
        let job: JobPayload = serde_json::from_str(&json)
            .map_err(|e| SyathirError::Internal(format!("Invalid job JSON in inflight: {e}")))?;
        if let Some(exp) = expected_attempts {
            if job.attempts != exp {
                return Ok(());
            }
        }
        let observed_attempts = expected_attempts.unwrap_or(job.attempts);
        let failed_json = Self::serialize_failed_job(job, error)?;
        let failed_key = self.failed_key();
        let unique_map_key = self.unique_map_key();
        lua::move_to_dlq(
            self,
            &inflight_key,
            &inflight_zset,
            &failed_key,
            &unique_map_key,
            id,
            &failed_json,
            Some(observed_attempts),
        )
        .await
    }

    pub async fn extend_lease(&self, id: &str) -> Result<()> {
        self.extend_lease_fenced(id, None).await
    }

    pub async fn extend_lease_fenced(
        &self,
        id: &str,
        expected_attempts: Option<u32>,
    ) -> Result<()> {
        use redis::AsyncCommands;
        let inflight_key = self.inflight_key();
        let inflight_key_ref = inflight_key.as_str();
        let inflight_zset = self.inflight_zset_key();
        let unique_map_key = self.unique_map_key();
        let raw: Option<String> = self
            .exec_with_retry("Redis HGET extend_lease error", |mut conn| async move {
                conn.hget(inflight_key_ref, id).await
            })
            .await?;
        if let Some(json) = raw {
            if let Ok(mut job) = serde_json::from_str::<JobPayload>(&json) {
                if let Some(exp) = expected_attempts {
                    if job.attempts != exp {
                        return Ok(());
                    }
                }
                let now_ms = current_timestamp_ms();
                job.leased_at_ms = Some(now_ms);
                let unique_ttl_secs = self.visibility_timeout_secs.max(60);
                if let Ok(updated) = serde_json::to_string(&job) {
                    // Atomic fenced HSET + ZADD + unique lock TTL extend: never resurrect an acked/reclaimed job.
                    lua::extend_lease(
                        self,
                        &inflight_key,
                        &inflight_zset,
                        &unique_map_key,
                        id,
                        &updated,
                        Some(expected_attempts.unwrap_or(job.attempts)),
                        now_ms,
                        unique_ttl_secs,
                    )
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
        // Bound DLQ listing to 1,000 entries to prevent OOM on large dead-letter queues.
        const MAX_FAILED_JOBS_LIST: isize = 1_000;
        let failed_key = self.failed_key();
        let failed_key_ref = failed_key.as_str();
        let raw_items: Vec<String> = self
            .exec_with_retry("Redis LRANGE failed_jobs error", |mut conn| async move {
                conn.lrange(failed_key_ref, 0, MAX_FAILED_JOBS_LIST - 1)
                    .await
            })
            .await?;
        let mut jobs = Vec::with_capacity(raw_items.len());
        for raw in raw_items {
            match serde_json::from_str::<FailedJob>(&raw) {
                Ok(item) => jobs.push(item),
                Err(e) => {
                    tracing::warn!(error = %e, "Skipping corrupted FailedJob JSON entry in Redis DLQ");
                }
            }
        }
        Ok(jobs)
    }

    pub async fn retry_failed(&self, id: &str) -> Result<bool> {
        use redis::AsyncCommands;
        // Scan DLQ in bounded pages rather than loading the entire list into RAM at once.
        const PAGE_SIZE: isize = 256;
        let failed_key = self.failed_key();
        let failed_key_ref = failed_key.as_str();
        let queue_key = self.redis_key();
        let mut offset: isize = 0;

        loop {
            let start = offset;
            let stop = offset + PAGE_SIZE - 1;
            let raw_items: Vec<String> = self
                .exec_with_retry("Redis LRANGE retry_failed error", |mut conn| async move {
                    conn.lrange(failed_key_ref, start, stop).await
                })
                .await?;
            if raw_items.is_empty() {
                break;
            }
            let page_len = raw_items.len() as isize;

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
                                .map_or_else(default_base_backoff_ms, |p| p.base_backoff_ms),
                            leased_at_ms: None,
                            traceparent: failed.metadata.traceparent,
                            baggage: failed.metadata.baggage,
                            retry_policy: failed.metadata.retry_policy,
                        };
                        let json = serde_json::to_string(&job).map_err(|e| {
                            SyathirError::Internal(format!("Failed to serialize retried job: {e}"))
                        })?;
                        let moved =
                            lua::retry_failed(self, &failed_key, &queue_key, &raw, &json).await?;
                        if moved > 0 {
                            return Ok(true);
                        }
                    }
                }
            }
            if page_len < PAGE_SIZE {
                break;
            }
            offset += page_len;
        }
        Ok(false)
    }

    pub async fn flush_failed(&self) -> Result<u64> {
        use redis::AsyncCommands;
        let failed_key = self.failed_key();
        let failed_key_ref = failed_key.as_str();
        let len: u64 = self
            .exec_with_retry("Redis LLEN flush_failed error", |mut conn| async move {
                conn.llen(failed_key_ref).await
            })
            .await?;
        if len > 0 {
            self.exec_with_retry("Redis DEL flush_failed error", |mut conn| async move {
                conn.del::<_, ()>(failed_key_ref).await
            })
            .await?;
        }
        Ok(len)
    }

    pub async fn count(&self) -> Result<usize> {
        use redis::AsyncCommands;
        let key = self.redis_key();
        let key_ref = key.as_str();
        let delayed_key = self.delayed_key();
        let delayed_key_ref = delayed_key.as_str();
        let (ready, delayed): (usize, usize) = self
            .exec_with_retry("Redis LLEN/ZCARD error", |mut conn| async move {
                let ready: usize = conn.llen(key_ref).await?;
                let delayed: usize = conn.zcard(delayed_key_ref).await?;
                Ok((ready, delayed))
            })
            .await?;
        Ok(ready.saturating_add(delayed))
    }

    pub(super) async fn release_acquired_unique_locks(&self, acquired: &[(String, String)]) {
        if acquired.is_empty() {
            return;
        }
        // Atomic compare-and-delete Lua script to prevent ABA deletion of another producer's lock.
        const RELEASE_UNIQUE_LUA: &str = r"
            if redis.call('GET', KEYS[1]) == ARGV[1] then
                redis.call('DEL', KEYS[1])
            end
            redis.call('HDEL', KEYS[2], ARGV[1])
            return 1
        ";
        let unique_map_key = self.unique_map_key();
        let script = redis::Script::new(RELEASE_UNIQUE_LUA);
        if let Ok(mut conn) = self.get_conn().await {
            for chunk in acquired.chunks(250) {
                let mut pipe = redis::pipe();
                for (jid, ukey) in chunk {
                    pipe.invoke_script(
                        script
                            .key(ukey.as_str())
                            .key(unique_map_key.as_str())
                            .arg(jid.as_str()),
                    )
                    .ignore();
                }
                let _: std::result::Result<(), _> = pipe.query_async(&mut conn).await;
            }
        }
    }
}
