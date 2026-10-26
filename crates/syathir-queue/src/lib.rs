//! Queue / jobs — in-memory worker for local modular monoliths.
//!
//! Schedule decides *when*; this crate decides *how* jobs run.
//! Swap [`MemoryQueue`] for Redis/SQS behind the same [`Queue`] trait later.

#![forbid(unsafe_code)]

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use syathir_core::{Result, SyathirError};
use tokio::sync::Mutex;
#[cfg(any(feature = "redis-driver", feature = "database-driver"))]
use uuid::Uuid;

static JOB_COUNTER: AtomicU64 = AtomicU64::new(1);

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Rich operational metadata for a queued job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobMetadata {
    pub job_id: String,
    pub queue: String,
    pub job_name: String,
    pub attempts: u32,
    pub max_attempts: u32,
    pub available_at_ms: u64,
    pub failed_at_ms: Option<u64>,
    pub last_error: Option<String>,
}

/// Calculate exponential backoff duration in milliseconds with jitter.
///
/// Formula: `base_ms * 2^(attempt - 1) + jitter_ms`
pub fn calculate_backoff_ms(attempt: u32, base_ms: u64) -> u64 {
    if base_ms == 0 {
        return 0;
    }
    let factor = 2u64.saturating_pow(attempt.saturating_sub(1));
    let base = base_ms.saturating_mul(factor);
    // Deterministic jitter up to 50ms based on clock nanos
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let jitter = (nanos % 50) as u64;
    base.saturating_add(jitter)
}

/// A unit of work with optional retry policy and backoff.
#[async_trait]
pub trait Job: Send + Sync {
    async fn handle(&self) -> Result<()>;

    /// Maximum attempts before moving to Dead-Letter Queue (default: 1).
    fn max_retries(&self) -> u32 {
        1
    }

    /// Descriptive name for logging and monitoring.
    fn job_name(&self) -> &str {
        "job"
    }

    /// Queue name destination (default: "default").
    fn queue_name(&self) -> &str {
        "default"
    }

    /// Base retry backoff in milliseconds (default: 100ms).
    fn base_backoff_ms(&self) -> u64 {
        100
    }

    /// Serialize job state to a string/JSON payload for distributed queues (Redis / SQL).
    fn serialize_payload(&self) -> Result<String> {
        Ok(String::new())
    }

    /// Optional unique identifier for leased / distributed jobs requiring explicit acknowledgment.
    fn job_id(&self) -> Option<&str> {
        None
    }

    /// Current attempt execution count (1-based).
    fn attempts(&self) -> u32 {
        1
    }

    /// Optional execution timeout in seconds for this job.
    fn timeout_secs(&self) -> Option<u64> {
        None
    }
}

/// Unified statistics across queue drivers for monitoring and autoscaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct QueueStats {
    /// Number of jobs waiting to be processed.
    pub pending: u64,
    /// Number of jobs currently being executed / leased by workers.
    pub in_flight: u64,
    /// Number of permanently failed jobs in the dead-letter queue.
    pub failed: u64,
}

/// Where jobs wait to be processed.
#[async_trait]
pub trait Queue: Send + Sync {
    async fn push(&self, job: Box<dyn Job>) -> Result<()>;
    async fn pop(&self) -> Result<Option<Box<dyn Job>>>;
    async fn len(&self) -> usize;
    async fn is_empty(&self) -> bool {
        self.len().await == 0
    }

    /// Push a batch of jobs in a single call.
    async fn push_batch(&self, jobs: Vec<Box<dyn Job>>) -> Result<()> {
        for job in jobs {
            self.push(job).await?;
        }
        Ok(())
    }

    /// Inspect the current queue statistics.
    async fn stats(&self) -> Result<QueueStats> {
        Ok(QueueStats {
            pending: self.len().await as u64,
            in_flight: 0,
            failed: 0,
        })
    }

    /// Acknowledge that a job was processed successfully and remove it from underlying storage.
    async fn ack(&self, _job_id: &str) -> Result<()> {
        Ok(())
    }

    /// Handle job execution failure (schedule retry with backoff, or evict to Dead-Letter Queue).
    async fn fail(&self, _job_id: &str, _error: &str, _retry_delay_ms: Option<u64>) -> Result<()> {
        Ok(())
    }
}

#[derive(Clone)]
struct JobEnvelope {
    job: Arc<Box<dyn Job>>,
    metadata: JobMetadata,
}

struct LeasedMemoryJob {
    job: Arc<Box<dyn Job>>,
    metadata: JobMetadata,
}

#[async_trait]
impl Job for LeasedMemoryJob {
    async fn handle(&self) -> Result<()> {
        self.job.handle().await
    }

    fn max_retries(&self) -> u32 {
        self.job.max_retries()
    }

    fn job_name(&self) -> &str {
        self.job.job_name()
    }

    fn queue_name(&self) -> &str {
        self.job.queue_name()
    }

    fn base_backoff_ms(&self) -> u64 {
        self.job.base_backoff_ms()
    }

    fn serialize_payload(&self) -> Result<String> {
        self.job.serialize_payload()
    }

    fn job_id(&self) -> Option<&str> {
        Some(&self.metadata.job_id)
    }

    fn attempts(&self) -> u32 {
        self.metadata.attempts
    }

    fn timeout_secs(&self) -> Option<u64> {
        self.job.timeout_secs()
    }
}

/// Permanently failed job in the Dead-Letter Queue (DLQ) with rich operational context.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailedJob {
    pub job_name: String,
    pub attempts: u32,
    pub error: String,
    pub payload: Option<String>,
    pub metadata: JobMetadata,
}

/// Default maximum capacity of the in-memory dead-letter queue before oldest entries are evicted.
pub const DEFAULT_MAX_DLQ_CAPACITY: usize = 2000;

/// In-process FIFO queue with lease-based acknowledgment, exponential retry policy, and Dead-Letter Queue (DLQ).
#[derive(Clone)]
pub struct MemoryQueue {
    inner: Arc<Mutex<VecDeque<JobEnvelope>>>,
    in_flight: Arc<Mutex<HashMap<String, JobEnvelope>>>,
    dlq: Arc<Mutex<VecDeque<FailedJob>>>,
    max_dlq_capacity: usize,
}

impl Default for MemoryQueue {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(VecDeque::new())),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
            dlq: Arc::new(Mutex::new(VecDeque::new())),
            max_dlq_capacity: DEFAULT_MAX_DLQ_CAPACITY,
        }
    }
}

impl MemoryQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Set maximum DLQ capacity before oldest records are evicted (default: DEFAULT_MAX_DLQ_CAPACITY).
    pub fn with_max_dlq(mut self, capacity: usize) -> Self {
        self.max_dlq_capacity = capacity.max(1);
        self
    }

    /// Drain up to `max` jobs with exponential retry & dead-letter queue support.
    pub async fn drain(&self, max: usize) -> Result<usize> {
        let mut processed = 0;

        for _ in 0..max {
            let now = current_timestamp_ms();
            let mut guard = self.inner.lock().await;
            if guard.is_empty() {
                break;
            }

            // Find first job ready for processing (available_at_ms <= now)
            let mut found_idx = None;
            for (idx, env) in guard.iter().enumerate() {
                if env.metadata.available_at_ms <= now {
                    found_idx = Some(idx);
                    break;
                }
            }

            let Some(idx) = found_idx else {
                break;
            };

            let Some(mut envelope) = guard.remove(idx) else {
                continue;
            };
            drop(guard);

            envelope.metadata.attempts += 1;
            let name = envelope.metadata.job_name.clone();
            let max_retries = envelope.metadata.max_attempts;

            match envelope.job.handle().await {
                Ok(()) => {
                    processed += 1;
                }
                Err(err) => {
                    let err_msg = err.to_string();
                    envelope.metadata.last_error = Some(err_msg.clone());

                    if envelope.metadata.attempts < max_retries {
                        let delay_ms = calculate_backoff_ms(
                            envelope.metadata.attempts,
                            envelope.job.base_backoff_ms(),
                        );
                        envelope.metadata.available_at_ms = current_timestamp_ms() + delay_ms;

                        tracing::warn!(
                            job_id = %envelope.metadata.job_id,
                            job = %name,
                            attempt = envelope.metadata.attempts,
                            max = max_retries,
                            retry_in_ms = delay_ms,
                            error = %err_msg,
                            "job failed, reenqueuing with exponential backoff"
                        );
                        self.inner.lock().await.push_back(envelope);
                    } else {
                        envelope.metadata.failed_at_ms = Some(current_timestamp_ms());
                        tracing::error!(
                            job_id = %envelope.metadata.job_id,
                            job = %name,
                            attempts = envelope.metadata.attempts,
                            error = %err_msg,
                            "job failed permanently after retries, moving to dead-letter queue"
                        );
                        let mut dlq_guard = self.dlq.lock().await;
                        if dlq_guard.len() >= self.max_dlq_capacity && !dlq_guard.is_empty() {
                            dlq_guard.pop_front();
                        }
                        let payload = envelope
                            .job
                            .serialize_payload()
                            .ok()
                            .filter(|s| !s.is_empty());
                        dlq_guard.push_back(FailedJob {
                            job_name: name,
                            attempts: envelope.metadata.attempts,
                            error: err_msg,
                            payload,
                            metadata: envelope.metadata,
                        });
                    }
                }
            }
        }
        Ok(processed)
    }

    /// Number of permanently failed jobs in the DLQ.
    pub async fn dlq_len(&self) -> usize {
        self.dlq.lock().await.len()
    }

    /// List all failed jobs stored in the DLQ.
    pub async fn dlq_items(&self) -> Vec<FailedJob> {
        self.dlq.lock().await.iter().cloned().collect()
    }

    /// Clear all permanently failed jobs from the DLQ.
    pub async fn clear_dlq(&self) {
        self.dlq.lock().await.clear();
    }

    /// Prune the DLQ, retaining at most `keep` most recent items.
    pub async fn prune_dlq(&self, keep: usize) {
        let mut dlq = self.dlq.lock().await;
        if dlq.len() > keep {
            let drain_count = dlq.len() - keep;
            dlq.drain(0..drain_count);
        }
    }
}

#[async_trait]
impl Queue for MemoryQueue {
    async fn push(&self, job: Box<dyn Job>) -> Result<()> {
        let job_id = format!("job-{}", JOB_COUNTER.fetch_add(1, Ordering::SeqCst));
        let job_name = job.job_name().to_string();
        let queue_name = job.queue_name().to_string();
        let max_retries = job.max_retries();

        let metadata = JobMetadata {
            job_id,
            queue: queue_name,
            job_name: job_name.clone(),
            attempts: 0,
            max_attempts: max_retries,
            available_at_ms: current_timestamp_ms(),
            failed_at_ms: None,
            last_error: None,
        };

        tracing::debug!(job_id = %metadata.job_id, job = %job_name, "queue push");
        self.inner.lock().await.push_back(JobEnvelope {
            job: Arc::new(job),
            metadata,
        });
        Ok(())
    }

    async fn push_batch(&self, jobs: Vec<Box<dyn Job>>) -> Result<()> {
        if jobs.is_empty() {
            return Ok(());
        }
        let now = current_timestamp_ms();
        let mut envelopes = Vec::with_capacity(jobs.len());
        for job in jobs {
            let job_id = format!("job-{}", JOB_COUNTER.fetch_add(1, Ordering::SeqCst));
            let job_name = job.job_name().to_string();
            let queue_name = job.queue_name().to_string();
            let max_retries = job.max_retries();
            envelopes.push(JobEnvelope {
                job: Arc::new(job),
                metadata: JobMetadata {
                    job_id,
                    queue: queue_name,
                    job_name,
                    attempts: 0,
                    max_attempts: max_retries,
                    available_at_ms: now,
                    failed_at_ms: None,
                    last_error: None,
                },
            });
        }
        let mut guard = self.inner.lock().await;
        for env in envelopes {
            guard.push_back(env);
        }
        Ok(())
    }

    async fn stats(&self) -> Result<QueueStats> {
        let pending = self.inner.lock().await.len() as u64;
        let in_flight = self.in_flight.lock().await.len() as u64;
        let failed = self.dlq.lock().await.len() as u64;
        Ok(QueueStats {
            pending,
            in_flight,
            failed,
        })
    }

    async fn pop(&self) -> Result<Option<Box<dyn Job>>> {
        let now = current_timestamp_ms();
        let mut guard = self.inner.lock().await;
        let mut found_idx = None;
        for (idx, env) in guard.iter().enumerate() {
            if env.metadata.available_at_ms <= now {
                found_idx = Some(idx);
                break;
            }
        }
        let Some(idx) = found_idx else {
            return Ok(None);
        };
        let Some(mut envelope) = guard.remove(idx) else {
            return Ok(None);
        };
        drop(guard);

        envelope.metadata.attempts += 1;
        let job_id = envelope.metadata.job_id.clone();
        let leased = LeasedMemoryJob {
            job: envelope.job.clone(),
            metadata: envelope.metadata.clone(),
        };
        self.in_flight.lock().await.insert(job_id, envelope);
        Ok(Some(Box::new(leased)))
    }

    async fn len(&self) -> usize {
        self.inner.lock().await.len()
    }

    async fn ack(&self, job_id: &str) -> Result<()> {
        self.in_flight.lock().await.remove(job_id);
        Ok(())
    }

    async fn fail(&self, job_id: &str, error: &str, retry_delay_ms: Option<u64>) -> Result<()> {
        let Some(mut envelope) = self.in_flight.lock().await.remove(job_id) else {
            return Ok(());
        };
        envelope.metadata.last_error = Some(error.to_string());
        let name = envelope.metadata.job_name.clone();
        let max_attempts = envelope.metadata.max_attempts;

        if envelope.metadata.attempts < max_attempts {
            let delay_ms = retry_delay_ms.unwrap_or_else(|| {
                calculate_backoff_ms(envelope.metadata.attempts, envelope.job.base_backoff_ms())
            });
            envelope.metadata.available_at_ms = current_timestamp_ms() + delay_ms;
            self.inner.lock().await.push_back(envelope);
        } else {
            envelope.metadata.failed_at_ms = Some(current_timestamp_ms());
            let mut dlq_guard = self.dlq.lock().await;
            if dlq_guard.len() >= self.max_dlq_capacity && !dlq_guard.is_empty() {
                dlq_guard.pop_front();
            }
            let payload = envelope
                .job
                .serialize_payload()
                .ok()
                .filter(|s| !s.is_empty());
            dlq_guard.push_back(FailedJob {
                job_name: name,
                attempts: envelope.metadata.attempts,
                error: error.to_string(),
                payload,
                metadata: envelope.metadata,
            });
        }
        Ok(())
    }
}

/// Convenience dispatcher for queuing jobs.
pub struct Dispatcher;

impl Dispatcher {
    /// Dispatch a job into a queue.
    pub async fn dispatch_to<Q, J>(queue: &Q, job: J) -> Result<()>
    where
        Q: Queue + ?Sized,
        J: Job + 'static,
    {
        queue.push(Box::new(job)).await
    }
}

fn default_base_backoff_ms() -> u64 {
    100
}

/// Default visibility timeout (in seconds) for leased jobs in distributed queues.
pub const DEFAULT_QUEUE_VISIBILITY_TIMEOUT_SECS: u64 = 60;

/// Serialized payload envelope for distributed queue systems.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobPayload {
    pub id: String,
    pub name: String,
    pub queue: String,
    pub payload: String,
    pub attempts: u32,
    pub max_attempts: u32,
    pub available_at_ms: u64,
    #[serde(default = "default_base_backoff_ms")]
    pub base_backoff_ms: u64,
    #[serde(default)]
    pub leased_at_ms: Option<u64>,
}

pub type BoxFutureResult = Pin<Box<dyn Future<Output = Result<()>> + Send>>;
pub type AsyncJobHandler = Arc<dyn Fn(&str) -> BoxFutureResult + Send + Sync>;

/// Registry of job handlers for distributed queues (Redis / Database).
#[derive(Default, Clone)]
pub struct JobRegistry {
    handlers: Arc<RwLock<HashMap<String, AsyncJobHandler>>>,
}

impl JobRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register an asynchronous handler for a named job.
    pub fn register<F, Fut>(&self, job_name: impl Into<String>, handler: F)
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let h = Arc::new(move |payload: &str| {
            let fut = handler(payload.to_string());
            Box::pin(fut) as BoxFutureResult
        });
        self.handlers
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(job_name.into(), h);
    }

    /// Execute a job by name with the given payload string.
    pub async fn execute(&self, name: &str, payload: &str) -> Result<()> {
        let handler = self
            .handlers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .cloned()
            .ok_or_else(|| {
                SyathirError::NotFound(format!("No queue job handler registered for '{name}'"))
            })?;
        handler(payload).await
    }
}

impl std::fmt::Debug for JobRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self
            .handlers
            .read()
            .map(|h| h.len())
            .unwrap_or(0);
        f.debug_struct("JobRegistry")
            .field("registered_handlers_count", &count)
            .finish()
    }
}

/// A dynamically reconstructed `Job` popped from a distributed queue (Redis or Database).
#[derive(Clone, Debug)]
pub struct DistributedJob {
    pub metadata: JobMetadata,
    pub name: String,
    pub payload: String,
    pub base_backoff_ms: u64,
    pub leased_at_ms: Option<u64>,
    pub registry: Arc<JobRegistry>,
}

#[async_trait]
impl Job for DistributedJob {
    async fn handle(&self) -> Result<()> {
        self.registry.execute(&self.name, &self.payload).await
    }

    fn max_retries(&self) -> u32 {
        self.metadata.max_attempts
    }

    fn job_name(&self) -> &str {
        &self.name
    }

    fn queue_name(&self) -> &str {
        &self.metadata.queue
    }

    fn base_backoff_ms(&self) -> u64 {
        self.base_backoff_ms
    }

    fn serialize_payload(&self) -> Result<String> {
        Ok(self.payload.clone())
    }

    fn job_id(&self) -> Option<&str> {
        Some(&self.metadata.job_id)
    }

    fn attempts(&self) -> u32 {
        self.metadata.attempts
    }

    fn timeout_secs(&self) -> Option<u64> {
        None
    }
}

#[cfg(feature = "redis-driver")]
#[derive(Clone)]
pub struct RedisQueue {
    client: redis::Client,
    conn: Arc<tokio::sync::OnceCell<redis::aio::MultiplexedConnection>>,
    queue_name: String,
    prefix: String,
    registry: Arc<JobRegistry>,
    visibility_timeout_secs: u64,
}

#[cfg(feature = "redis-driver")]
impl std::fmt::Debug for RedisQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisQueue")
            .field("queue_name", &self.queue_name)
            .field("prefix", &self.prefix)
            .field("visibility_timeout_secs", &self.visibility_timeout_secs)
            .finish()
    }
}

#[cfg(feature = "redis-driver")]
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
            available_at_ms: current_timestamp_ms(),
            base_backoff_ms,
            leased_at_ms: None,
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

#[cfg(feature = "redis-driver")]
#[async_trait]
impl Queue for RedisQueue {
    async fn push(&self, job: Box<dyn Job>) -> Result<()> {
        let name = job.job_name();
        let payload = job.serialize_payload()?;
        let retries = job.max_retries();
        let backoff_ms = job.base_backoff_ms();
        self.push_payload_with_backoff(name, &payload, retries, backoff_ms)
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
            let job_payload = JobPayload {
                id,
                name: job.job_name().to_string(),
                queue: self.queue_name.clone(),
                payload: payload_str,
                attempts: 0,
                max_attempts: job.max_retries(),
                available_at_ms: now,
                base_backoff_ms: job.base_backoff_ms(),
                leased_at_ms: None,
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

#[cfg(feature = "database-driver")]
use sea_orm::ConnectionTrait;

#[cfg(feature = "database-driver")]
#[derive(Clone, Debug)]
pub struct DatabaseQueue {
    db: sea_orm::DatabaseConnection,
    queue_name: String,
    table_name: String,
    registry: Arc<JobRegistry>,
    visibility_timeout: std::time::Duration,
    job_backoffs: Arc<RwLock<HashMap<String, u64>>>,
}

#[cfg(feature = "database-driver")]
impl DatabaseQueue {
    pub fn new(db: sea_orm::DatabaseConnection) -> Self {
        Self {
            db,
            queue_name: syathir_core::config::DEFAULT_QUEUE_NAME.into(),
            table_name: syathir_core::config::DEFAULT_QUEUE_TABLE_NAME.into(),
            registry: Arc::new(JobRegistry::new()),
            visibility_timeout: std::time::Duration::from_secs(60),
            job_backoffs: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Try to initialize DatabaseQueue from environment (`QUEUE_NAME`, `QUEUE_TABLE`).
    pub fn try_from_env(db: sea_orm::DatabaseConnection) -> Result<Self> {
        let queue_name = syathir_core::env_or("QUEUE_NAME", syathir_core::config::DEFAULT_QUEUE_NAME);
        let table_name = syathir_core::env_or("QUEUE_TABLE", syathir_core::config::DEFAULT_QUEUE_TABLE_NAME);
        Ok(Self::new(db).with_queue(queue_name).with_table(table_name))
    }

    pub fn with_queue(mut self, queue: impl Into<String>) -> Self {
        self.queue_name = queue.into();
        self
    }

    pub fn with_table(mut self, table: impl Into<String>) -> Self {
        self.table_name = table.into();
        self
    }

    pub fn with_registry(mut self, registry: Arc<JobRegistry>) -> Self {
        self.registry = registry;
        self
    }

    pub fn with_visibility_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.visibility_timeout = timeout;
        self
    }

    pub fn registry(&self) -> &Arc<JobRegistry> {
        &self.registry
    }

    pub fn queue_name(&self) -> &str {
        &self.queue_name
    }

    pub fn table_name(&self) -> &str {
        &self.table_name
    }

    /// Automatically ensure the job queue table and indexes exist.
    pub async fn ensure_table(&self) -> Result<()> {
        use sea_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = &self.table_name;

        if !table.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(SyathirError::Config(format!(
                "Invalid queue table name '{table}': only ASCII alphanumeric and underscore characters are permitted."
            )));
        }

        let int_type = match backend {
            sea_orm::DatabaseBackend::Postgres => "BIGINT",
            _ => "INTEGER",
        };
        // Executed as separate statements: Postgres rejects multiple commands inside a
        // single prepared statement ("cannot insert multiple commands into a prepared statement"),
        // while MySQL rejects `CREATE INDEX IF NOT EXISTS` (so MySQL declares the index inline).
        let failed_table_ddl = format!(
            "CREATE TABLE IF NOT EXISTS {table}_failed (
                id VARCHAR(64) PRIMARY KEY,
                queue VARCHAR(64) NOT NULL,
                name VARCHAR(128) NOT NULL,
                payload TEXT NOT NULL,
                attempts {int_type} NOT NULL,
                max_attempts {int_type} NOT NULL,
                error TEXT,
                failed_at BIGINT NOT NULL
            )"
        );

        let statements: Vec<String> = match backend {
            sea_orm::DatabaseBackend::MySql => vec![
                format!(
                    "CREATE TABLE IF NOT EXISTS {table} (
                        id VARCHAR(64) PRIMARY KEY,
                        queue VARCHAR(64) NOT NULL,
                        name VARCHAR(128) NOT NULL,
                        payload TEXT NOT NULL,
                        attempts {int_type} NOT NULL DEFAULT 0,
                        max_attempts {int_type} NOT NULL DEFAULT 3,
                        available_at BIGINT NOT NULL,
                        reserved_at BIGINT,
                        INDEX idx_{table}_queue_avail (queue, available_at, reserved_at)
                    )"
                ),
                failed_table_ddl,
            ],
            _ => vec![
                format!(
                    "CREATE TABLE IF NOT EXISTS {table} (
                        id VARCHAR(64) PRIMARY KEY,
                        queue VARCHAR(64) NOT NULL,
                        name VARCHAR(128) NOT NULL,
                        payload TEXT NOT NULL,
                        attempts {int_type} NOT NULL DEFAULT 0,
                        max_attempts {int_type} NOT NULL DEFAULT 3,
                        available_at BIGINT NOT NULL,
                        reserved_at BIGINT
                    )"
                ),
                format!(
                    "CREATE INDEX IF NOT EXISTS idx_{table}_queue_avail ON {table} (queue, available_at, reserved_at)"
                ),
                failed_table_ddl,
            ],
        };

        for ddl in statements {
            self.db
                .execute(Statement::from_string(backend, ddl))
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Failed to create queue table '{table}': {e}"))
                })?;
        }

        Ok(())
    }

    pub async fn push_payload(&self, name: &str, payload: &str, max_retries: u32) -> Result<String> {
        self.push_payload_conn(&self.db, name, payload, max_retries).await
    }

    /// Push a job payload within an active database connection or transaction.
    ///
    /// Essential for the **Transactional Outbox Pattern**, ensuring business mutations
    /// and background job dispatches succeed or roll back atomically together.
    pub async fn push_payload_conn<C: sea_orm::ConnectionTrait>(
        &self,
        conn: &C,
        name: &str,
        payload: &str,
        max_retries: u32,
    ) -> Result<String> {
        use sea_orm::Statement;
        let now = current_timestamp_ms() as i64;
        // Lexicographically sortable id (`job-<ms>-<seq>-<rand>`) so `ORDER BY available_at, id`
        // yields FIFO order. A bare UUIDv4 id made the dequeue order effectively random.
        let seq = JOB_COUNTER.fetch_add(1, Ordering::SeqCst) % 10_000_000_000;
        let id = format!("job-{now:013}-{seq:010}-{}", &Uuid::new_v4().simple().to_string()[..12]);
        let backend = conn.get_database_backend();
        let table = &self.table_name;

        let sql = match backend {
            sea_orm::DatabaseBackend::Postgres => {
                format!("INSERT INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at) VALUES ($1, $2, $3, $4, $5, $6, $7)")
            }
            _ => {
                format!("INSERT INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at) VALUES (?, ?, ?, ?, ?, ?, ?)")
            }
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
                now.into(),
            ],
        );

        conn.execute(stmt)
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to insert queued job: {e}")))?;

        Ok(id)
    }

    /// Transactional Outbox: atomically push a Job within an active database transaction.
    ///
    /// The job row is written through `tx`, so it becomes visible to workers only if the
    /// transaction commits; a rollback discards it together with the business mutation.
    ///
    /// ```no_run
    /// # use syathir_queue::{DatabaseQueue, Job};
    /// # use sea_orm::TransactionTrait;
    /// # async fn demo(db: sea_orm::DatabaseConnection, job: Box<dyn Job>) -> syathir_core::Result<()> {
    /// let queue = DatabaseQueue::new(db.clone());
    /// let tx = db.begin().await.map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
    /// // ... business writes through `&tx` ...
    /// queue.push_in_tx(&tx, job).await?;
    /// tx.commit().await.map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
    /// # Ok(()) }
    /// ```
    pub async fn push_in_tx(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        job: Box<dyn Job>,
    ) -> Result<String> {
        let name = job.job_name();
        let payload = job.serialize_payload()?;
        let retries = job.max_retries();
        let backoff = job.base_backoff_ms();
        let id = self.push_payload_conn(tx, name, &payload, retries).await?;
        if let Ok(mut map) = self.job_backoffs.write() {
            map.insert(id.clone(), backoff);
            map.insert(name.to_string(), backoff);
        }
        Ok(id)
    }

    fn resolve_backoff_ms(&self, id: &str, name: &str) -> u64 {
        self.job_backoffs
            .read()
            .ok()
            .and_then(|map| map.get(id).or_else(|| map.get(name)).copied())
            .unwrap_or_else(default_base_backoff_ms)
    }

    pub async fn pop_payload(&self) -> Result<Option<JobPayload>> {
        use sea_orm::{Statement, TransactionTrait};
        let now = current_timestamp_ms() as i64;
        let cutoff = now.saturating_sub(self.visibility_timeout.as_millis() as i64);
        let table = &self.table_name;
        let backend = self.db.get_database_backend();

        // MySQL does not support `UPDATE ... RETURNING` or target-table subqueries inside UPDATE;
        // use an explicit transaction with `SELECT ... FOR UPDATE SKIP LOCKED` + `UPDATE`.
        if backend == sea_orm::DatabaseBackend::MySql {
            let map_err =
                |e: sea_orm::DbErr| SyathirError::Database(format!("Failed to pop MySQL job: {e}"));
            let txn = self.db.begin().await.map_err(map_err)?;
            let select_sql = format!(
                "SELECT id, queue, name, payload, attempts, max_attempts, available_at
                 FROM {table}
                 WHERE queue = ? AND available_at <= ? AND (reserved_at IS NULL OR reserved_at <= ?)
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

            let id: String = row.try_get("", "id").map_err(map_err)?;
            let queue: String = row.try_get("", "queue").map_err(map_err)?;
            let name: String = row.try_get("", "name").map_err(map_err)?;
            let payload: String = row.try_get("", "payload").map_err(map_err)?;
            let attempts: i64 = row.try_get("", "attempts").map_err(map_err)?;
            let max_attempts: i64 = row.try_get("", "max_attempts").map_err(map_err)?;
            let available_at: i64 = row.try_get("", "available_at").map_err(map_err)?;

            let update_sql = format!(
                "UPDATE {table} SET reserved_at = ?, attempts = attempts + 1 WHERE id = ?"
            );
            txn.execute(Statement::from_sql_and_values(
                backend,
                &update_sql,
                [now.into(), id.clone().into()],
            ))
            .await
            .map_err(map_err)?;
            txn.commit().await.map_err(map_err)?;

            let base_backoff_ms = self.resolve_backoff_ms(&id, &name);
            return Ok(Some(JobPayload {
                id,
                name,
                queue,
                payload,
                attempts: (attempts + 1) as u32,
                max_attempts: max_attempts as u32,
                available_at_ms: available_at as u64,
                base_backoff_ms,
                leased_at_ms: Some(now as u64),
            }));
        }

        let select_sql = match backend {
            sea_orm::DatabaseBackend::Postgres => {
                format!(
                    "UPDATE {table} SET reserved_at = $1, attempts = attempts + 1
                    WHERE id = (
                        SELECT id FROM {table}
                        WHERE queue = $2 AND available_at <= $1 AND (reserved_at IS NULL OR reserved_at <= $3)
                        ORDER BY available_at ASC, id ASC
                        FOR UPDATE SKIP LOCKED
                        LIMIT 1
                    ) RETURNING id, queue, name, payload, attempts, max_attempts, available_at"
                )
            }
            _ => {
                format!(
                    "UPDATE {table} SET reserved_at = ?1, attempts = attempts + 1
                    WHERE id = (
                        SELECT id FROM {table}
                        WHERE queue = ?2 AND available_at <= ?1 AND (reserved_at IS NULL OR reserved_at <= ?3)
                        ORDER BY available_at ASC, id ASC
                        LIMIT 1
                    ) RETURNING id, queue, name, payload, attempts, max_attempts, available_at"
                )
            }
        };

        let stmt = Statement::from_sql_and_values(
            self.db.get_database_backend(),
            &select_sql,
            [now.into(), self.queue_name.clone().into(), cutoff.into()],
        );

        let query_res = self
            .db
            .query_one(stmt)
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to pop database job: {e}")))?;

        if let Some(row) = query_res {
            let id: String = row
                .try_get("", "id")
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let queue: String = row
                .try_get("", "queue")
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let name: String = row
                .try_get("", "name")
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let payload: String = row
                .try_get("", "payload")
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let attempts: i64 = row
                .try_get("", "attempts")
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let max_attempts: i64 = row
                .try_get("", "max_attempts")
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let available_at: i64 = row
                .try_get("", "available_at")
                .map_err(|e| SyathirError::Database(e.to_string()))?;

            let base_backoff_ms = self.resolve_backoff_ms(&id, &name);
            Ok(Some(JobPayload {
                id,
                name,
                queue,
                payload,
                attempts: attempts as u32,
                max_attempts: max_attempts as u32,
                available_at_ms: available_at as u64,
                base_backoff_ms,
                leased_at_ms: Some(now as u64),
            }))
        } else {
            Ok(None)
        }
    }

    /// Acknowledge that a job was processed successfully by removing it from the queue table.
    pub async fn ack(&self, id: &str) -> Result<()> {
        use sea_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = &self.table_name;
        let sql = match backend {
            sea_orm::DatabaseBackend::Postgres => format!("DELETE FROM {table} WHERE id = $1"),
            _ => format!("DELETE FROM {table} WHERE id = ?"),
        };
        let stmt = Statement::from_sql_and_values(backend, &sql, [id.into()]);
        self.db
            .execute(stmt)
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to ack database job '{id}': {e}")))?;
        Ok(())
    }

    /// Mark a job as failed, releasing the reservation with exponential backoff or evicting if attempts are exhausted.
    pub async fn fail(&self, id: &str, error: &str, delay_ms: Option<u64>) -> Result<()> {
        use sea_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = &self.table_name;

        // Check if max_attempts is exceeded
        let query_sql = match backend {
            sea_orm::DatabaseBackend::Postgres => {
                format!("SELECT attempts, max_attempts FROM {table} WHERE id = $1")
            }
            _ => format!("SELECT attempts, max_attempts FROM {table} WHERE id = ?"),
        };
        let query_stmt = Statement::from_sql_and_values(backend, &query_sql, [id.into()]);
        if let Ok(Some(row)) = self.db.query_one(query_stmt).await {
            let attempts: i64 = row.try_get("", "attempts").unwrap_or(0);
            let max_attempts: i64 = row.try_get("", "max_attempts").unwrap_or(1);
            if attempts >= max_attempts {
                // Permanently exhausted — move to the dead-letter table.
                return match self.move_to_failed(id, error).await {
                    Ok(()) => Ok(()),
                    Err(e) => {
                        tracing::error!(
                            job_id = %id,
                            error = %error,
                            dlq_error = %e,
                            "failed to move exhausted job to dead-letter table; releasing reservation without dropping job"
                        );
                        let unreserve_sql = match backend {
                            sea_orm::DatabaseBackend::Postgres => {
                                format!("UPDATE {table} SET reserved_at = NULL WHERE id = $1")
                            }
                            _ => format!("UPDATE {table} SET reserved_at = NULL WHERE id = ?"),
                        };
                        let _ = self
                            .db
                            .execute(Statement::from_sql_and_values(
                                backend,
                                &unreserve_sql,
                                [id.into()],
                            ))
                            .await;
                        Err(e)
                    }
                };
            }
        }

        let delay = delay_ms.unwrap_or(1000) as i64;
        let next_available = (current_timestamp_ms() as i64) + delay;
        let release_sql = match backend {
            sea_orm::DatabaseBackend::Postgres => {
                format!("UPDATE {table} SET reserved_at = NULL, available_at = $1 WHERE id = $2")
            }
            _ => format!("UPDATE {table} SET reserved_at = NULL, available_at = ? WHERE id = ?"),
        };
        let stmt = Statement::from_sql_and_values(backend, &release_sql, [next_available.into(), id.into()]);
        self.db
            .execute(stmt)
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to release database job '{id}': {e}")))?;
        Ok(())
    }

    /// Atomically move a job from the active table into `{table}_failed`, recording `error`.
    async fn move_to_failed(&self, id: &str, error: &str) -> Result<()> {
        use sea_orm::{Statement, TransactionTrait};
        let backend = self.db.get_database_backend();
        let table = &self.table_name;
        let pg = backend == sea_orm::DatabaseBackend::Postgres;

        let insert_sql = if pg {
            format!(
                "INSERT INTO {table}_failed (id, queue, name, payload, attempts, max_attempts, error, failed_at)
                 SELECT id, queue, name, payload, attempts, max_attempts, $1, $2 FROM {table} WHERE id = $3"
            )
        } else {
            format!(
                "INSERT INTO {table}_failed (id, queue, name, payload, attempts, max_attempts, error, failed_at)
                 SELECT id, queue, name, payload, attempts, max_attempts, ?, ? FROM {table} WHERE id = ?"
            )
        };
        let delete_sql = if pg {
            format!("DELETE FROM {table} WHERE id = $1")
        } else {
            format!("DELETE FROM {table} WHERE id = ?")
        };

        let map_err = |e: sea_orm::DbErr| {
            SyathirError::Database(format!("Failed to dead-letter job '{id}': {e}"))
        };
        let txn = self.db.begin().await.map_err(map_err)?;
        txn.execute(Statement::from_sql_and_values(
            backend,
            &insert_sql,
            [error.into(), (current_timestamp_ms() as i64).into(), id.into()],
        ))
        .await
        .map_err(map_err)?;
        txn.execute(Statement::from_sql_and_values(backend, &delete_sql, [id.into()]))
            .await
            .map_err(map_err)?;
        txn.commit().await.map_err(map_err)?;
        tracing::warn!(job_id = %id, error = %error, "job exhausted retries; moved to dead-letter table");
        Ok(())
    }

    /// List dead-lettered jobs for this queue (most recent first).
    pub async fn failed_jobs(&self, limit: u64) -> Result<Vec<FailedJob>> {
        use sea_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = &self.table_name;
        let sql = if backend == sea_orm::DatabaseBackend::Postgres {
            format!(
                "SELECT id, queue, name, payload, attempts, max_attempts, error, failed_at FROM {table}_failed
                 WHERE queue = $1 ORDER BY failed_at DESC, id DESC LIMIT $2"
            )
        } else {
            format!(
                "SELECT id, queue, name, payload, attempts, max_attempts, error, failed_at FROM {table}_failed
                 WHERE queue = ? ORDER BY failed_at DESC, id DESC LIMIT ?"
            )
        };
        let rows = self
            .db
            .query_all(Statement::from_sql_and_values(
                backend,
                &sql,
                [self.queue_name.clone().into(), (limit as i64).into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to list failed jobs: {e}")))?;

        let get_err = |e: sea_orm::DbErr| SyathirError::Database(e.to_string());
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
                    },
                })
            })
            .collect()
    }

    /// Re-enqueue a dead-lettered job with its attempt counter reset.
    /// Returns `false` if no failed job with this id exists.
    pub async fn retry_failed(&self, id: &str) -> Result<bool> {
        use sea_orm::{Statement, TransactionTrait};
        let backend = self.db.get_database_backend();
        let table = &self.table_name;
        let pg = backend == sea_orm::DatabaseBackend::Postgres;

        let insert_sql = if pg {
            format!(
                "INSERT INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at)
                 SELECT id, queue, name, payload, 0, max_attempts, $1 FROM {table}_failed WHERE id = $2"
            )
        } else {
            format!(
                "INSERT INTO {table} (id, queue, name, payload, attempts, max_attempts, available_at)
                 SELECT id, queue, name, payload, 0, max_attempts, ? FROM {table}_failed WHERE id = ?"
            )
        };
        let delete_sql = if pg {
            format!("DELETE FROM {table}_failed WHERE id = $1")
        } else {
            format!("DELETE FROM {table}_failed WHERE id = ?")
        };

        let map_err = |e: sea_orm::DbErr| {
            SyathirError::Database(format!("Failed to retry failed job '{id}': {e}"))
        };
        let txn = self.db.begin().await.map_err(map_err)?;
        let inserted = txn
            .execute(Statement::from_sql_and_values(
                backend,
                &insert_sql,
                [(current_timestamp_ms() as i64).into(), id.into()],
            ))
            .await
            .map_err(map_err)?
            .rows_affected();
        if inserted == 0 {
            txn.rollback().await.map_err(map_err)?;
            return Ok(false);
        }
        txn.execute(Statement::from_sql_and_values(backend, &delete_sql, [id.into()]))
            .await
            .map_err(map_err)?;
        txn.commit().await.map_err(map_err)?;
        Ok(true)
    }

    pub fn db(&self) -> &sea_orm::DatabaseConnection {
        &self.db
    }

    /// Flush all permanently failed jobs from the dead-letter table and return the number of removed jobs.
    pub async fn flush_failed(&self) -> Result<u64> {
        use sea_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = &self.table_name;
        let sql = match backend {
            sea_orm::DatabaseBackend::Postgres => {
                format!("DELETE FROM {table}_failed WHERE queue = $1")
            }
            _ => {
                format!("DELETE FROM {table}_failed WHERE queue = ?")
            }
        };
        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [self.queue_name.clone().into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to flush database dead-letter queue: {e}")))?;
        Ok(res.rows_affected())
    }

    pub async fn count(&self) -> Result<usize> {
        use sea_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = &self.table_name;
        let sql = match backend {
            sea_orm::DatabaseBackend::Postgres => {
                format!("SELECT COUNT(*) AS total FROM {table} WHERE queue = $1")
            }
            _ => {
                format!("SELECT COUNT(*) AS total FROM {table} WHERE queue = ?")
            }
        };
        let stmt = Statement::from_sql_and_values(backend, &sql, [self.queue_name.clone().into()]);
        let row = self
            .db
            .query_one(stmt)
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to count database queue jobs: {e}")))?;
        if let Some(row) = row {
            let count: i64 = row
                .try_get("", "total")
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            Ok(count.max(0) as usize)
        } else {
            Ok(0)
        }
    }
}

#[cfg(feature = "database-driver")]
#[async_trait]
impl Queue for DatabaseQueue {
    async fn push(&self, job: Box<dyn Job>) -> Result<()> {
        let name = job.job_name();
        let payload = job.serialize_payload()?;
        let retries = job.max_retries();
        let backoff = job.base_backoff_ms();
        let id = self.push_payload(name, &payload, retries).await?;
        if let Ok(mut map) = self.job_backoffs.write() {
            map.insert(id, backoff);
            map.insert(name.to_string(), backoff);
        }
        Ok(())
    }

    async fn push_batch(&self, jobs: Vec<Box<dyn Job>>) -> Result<()> {
        if jobs.is_empty() {
            return Ok(());
        }
        use sea_orm::TransactionTrait;
        let txn = self
            .db
            .begin()
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to begin tx for batch push: {e}")))?;
        for job in jobs {
            let name = job.job_name();
            let payload = job.serialize_payload()?;
            let retries = job.max_retries();
            let backoff = job.base_backoff_ms();
            let id = self
                .push_payload_conn(&txn, name, &payload, retries)
                .await?;
            if let Ok(mut map) = self.job_backoffs.write() {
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
        use sea_orm::Statement;
        let backend = self.db.get_database_backend();
        let table = &self.table_name;
        let now = current_timestamp_ms() as i64;
        let pg = backend == sea_orm::DatabaseBackend::Postgres;

        let pending_sql = if pg {
            format!("SELECT COUNT(*) AS c FROM {table} WHERE queue = $1 AND reserved_at IS NULL AND available_at <= $2")
        } else {
            format!("SELECT COUNT(*) AS c FROM {table} WHERE queue = ? AND reserved_at IS NULL AND available_at <= ?")
        };
        let in_flight_sql = if pg {
            format!("SELECT COUNT(*) AS c FROM {table} WHERE queue = $1 AND reserved_at IS NOT NULL")
        } else {
            format!("SELECT COUNT(*) AS c FROM {table} WHERE queue = ? AND reserved_at IS NOT NULL")
        };
        let failed_sql = if pg {
            format!("SELECT COUNT(*) AS c FROM {table}_failed WHERE queue = $1")
        } else {
            format!("SELECT COUNT(*) AS c FROM {table}_failed WHERE queue = ?")
        };

        let pending_row = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                &pending_sql,
                [self.queue_name.clone().into(), now.into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        let in_flight_row = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                &in_flight_sql,
                [self.queue_name.clone().into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        let failed_row = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                &failed_sql,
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
        DatabaseQueue::ack(self, job_id).await
    }

    async fn fail(&self, job_id: &str, error: &str, retry_delay_ms: Option<u64>) -> Result<()> {
        DatabaseQueue::fail(self, job_id, error, retry_delay_ms).await
    }
}

/// Default sleep interval when worker is waiting for jobs (250ms).
pub const DEFAULT_WORKER_SLEEP_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

/// Background worker daemon executing queued jobs with exponential backoff and graceful shutdown.
pub struct Worker {
    queue: Arc<dyn Queue>,
    sleep_interval: std::time::Duration,
    job_timeout: Option<std::time::Duration>,
}

impl Worker {
    /// Create a new worker consuming from the specified queue.
    pub fn new(queue: Arc<dyn Queue>) -> Self {
        Self {
            queue,
            sleep_interval: DEFAULT_WORKER_SLEEP_INTERVAL,
            job_timeout: None,
        }
    }

    /// Set idle poll duration when no jobs are available in queue (default: 250ms).
    pub fn with_sleep_interval(mut self, interval: std::time::Duration) -> Self {
        self.sleep_interval = interval;
        self
    }

    /// Set an execution timeout for individual jobs processed by this worker.
    pub fn with_job_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.job_timeout = Some(timeout);
        self
    }

    /// Fetch and process a single queued job.
    /// Returns `Ok(true)` if a job was processed, `Ok(false)` if queue was empty, or `Err` if job execution failed.
    pub async fn process_next(&self) -> Result<bool> {
        let maybe_job = self.queue.pop().await?;
        match maybe_job {
            Some(job) => {
                let name = job.job_name().to_string();
                let job_id = job.job_id().map(|s| s.to_string());
                let attempts = job.attempts();
                let backoff_ms = job.base_backoff_ms();
                let effective_timeout = job
                    .timeout_secs()
                    .map(std::time::Duration::from_secs)
                    .or(self.job_timeout);

                tracing::info!(job = %name, attempt = attempts, "queue worker processing job");
                let handle_res = if let Some(timeout_dur) = effective_timeout {
                    match tokio::time::timeout(timeout_dur, job.handle()).await {
                        Ok(res) => res,
                        Err(_) => Err(SyathirError::Timeout(format!(
                            "Job '{name}' execution timed out after {timeout_dur:?}"
                        ))),
                    }
                } else {
                    job.handle().await
                };

                match handle_res {
                    Ok(()) => {
                        tracing::info!(job = %name, "queue worker job completed successfully");
                        if let Some(ref id) = job_id {
                            self.queue.ack(id).await?;
                        }
                        Ok(true)
                    }
                    Err(err) => {
                        tracing::error!(job = %name, attempt = attempts, error = %err, "queue worker job failed");
                        if let Some(ref id) = job_id {
                            let delay = calculate_backoff_ms(attempts, backoff_ms);
                            if let Err(fail_err) =
                                self.queue.fail(id, &err.to_string(), Some(delay)).await
                            {
                                tracing::error!(
                                    job_id = %id,
                                    job = %name,
                                    error = %fail_err,
                                    "failed to record job failure in queue backend"
                                );
                            }
                        }
                        Err(err)
                    }
                }
            }
            None => Ok(false),
        }
    }

    /// Run the worker loop continuously.
    pub async fn run(&self) -> Result<()> {
        tracing::info!("Queue worker daemon started");
        loop {
            match self.process_next().await {
                Ok(true) => {
                    continue;
                }
                Ok(false) => {
                    tokio::time::sleep(self.sleep_interval).await;
                }
                Err(err) => {
                    tracing::warn!(error = %err, "error processing job, backing off");
                    tokio::time::sleep(self.sleep_interval).await;
                }
            }
        }
    }

    /// Run the worker loop until a termination signal (SIGINT / Ctrl+C) is received.
    pub async fn run_until_shutdown(&self) -> Result<()> {
        self.run_pool(1).await
    }

    /// Run a concurrent worker pool executing jobs with `concurrency` parallel tasks
    /// until a termination signal (SIGINT / Ctrl+C) is received.
    pub async fn run_pool(&self, concurrency: usize) -> Result<()> {
        let concurrency = concurrency.max(1);
        if concurrency == 1 {
            tracing::info!("Queue worker daemon running (press Ctrl+C to terminate)...");
            loop {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {
                        tracing::info!("Termination signal received. Shutting down queue worker daemon...");
                        break;
                    }
                    res = self.process_next() => {
                        match res {
                            Ok(true) => continue,
                            Ok(false) => tokio::time::sleep(self.sleep_interval).await,
                            Err(err) => {
                                tracing::warn!(error = %err, "Worker encountered error, backing off");
                                tokio::time::sleep(self.sleep_interval).await;
                            }
                        }
                    }
                }
            }
            tracing::info!("Queue worker stopped gracefully.");
            return Ok(());
        }

        tracing::info!(concurrency, "Queue worker pool starting (press Ctrl+C to terminate)...");
        let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let shutdown_notify = Arc::new(tokio::sync::Notify::new());
        let mut set = tokio::task::JoinSet::new();
        for id in 0..concurrency {
            let queue = self.queue.clone();
            let sleep_interval = self.sleep_interval;
            let stop_flag = shutdown.clone();
            let notify = shutdown_notify.clone();
            set.spawn(async move {
                let worker = Worker::new(queue).with_sleep_interval(sleep_interval);
                tracing::debug!(worker_id = id, "Worker pool task started");
                while !stop_flag.load(Ordering::Acquire) {
                    match worker.process_next().await {
                        Ok(true) => continue,
                        Ok(false) => {
                            tokio::select! {
                                _ = tokio::time::sleep(sleep_interval) => {}
                                _ = notify.notified() => break,
                            }
                        }
                        Err(err) => {
                            tracing::warn!(worker_id = id, error = %err, "Worker error, backing off");
                            tokio::select! {
                                _ = tokio::time::sleep(sleep_interval) => {}
                                _ = notify.notified() => break,
                            }
                        }
                    }
                }
            });
        }

        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                tracing::info!("Termination signal received. Shutting down queue worker pool...");
                shutdown.store(true, Ordering::Release);
                shutdown_notify.notify_waiters();
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    async {
                        while set.join_next().await.is_some() {}
                    },
                )
                .await;
            }
            _ = set.join_next() => {}
        }
        set.abort_all();
        tracing::info!("Queue worker pool stopped gracefully.");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use syathir_core::SyathirError;

    struct FlakyJob {
        counter: Arc<AtomicU32>,
    }

    #[async_trait]
    impl Job for FlakyJob {
        async fn handle(&self) -> Result<()> {
            let val = self.counter.fetch_add(1, Ordering::SeqCst);
            if val < 2 {
                Err(SyathirError::Validation("temporary failure".into()))
            } else {
                Ok(())
            }
        }

        fn max_retries(&self) -> u32 {
            3
        }

        fn job_name(&self) -> &'static str {
            "FlakyJob"
        }

        fn base_backoff_ms(&self) -> u64 {
            0 // zero delay for instantaneous unit test execution
        }
    }

    #[tokio::test]
    async fn retry_then_success() {
        let counter = Arc::new(AtomicU32::new(0));
        let job = FlakyJob {
            counter: counter.clone(),
        };

        let queue = MemoryQueue::new();
        queue.push(Box::new(job)).await.unwrap();

        // Attempt 1 fails, reenqueued
        let processed = queue.drain(1).await.unwrap();
        assert_eq!(processed, 0);
        assert_eq!(queue.len().await, 1);

        // Attempt 2 fails, reenqueued
        let processed = queue.drain(1).await.unwrap();
        assert_eq!(processed, 0);
        assert_eq!(queue.len().await, 1);

        // Attempt 3 succeeds!
        let processed = queue.drain(1).await.unwrap();
        assert_eq!(processed, 1);
        assert_eq!(queue.len().await, 0);
        assert_eq!(queue.dlq_len().await, 0);
    }

    struct FailingJob;

    #[async_trait]
    impl Job for FailingJob {
        async fn handle(&self) -> Result<()> {
            Err(SyathirError::Validation("fatal database lock".into()))
        }

        fn max_retries(&self) -> u32 {
            2
        }

        fn job_name(&self) -> &'static str {
            "FailingJob"
        }

        fn base_backoff_ms(&self) -> u64 {
            0 // zero delay for test
        }
    }

    #[tokio::test]
    async fn exceeds_retries_goes_to_dlq() {
        let queue = MemoryQueue::new();
        queue.push(Box::new(FailingJob)).await.unwrap();

        // Attempt 1 fails, reenqueued
        queue.drain(1).await.unwrap();
        assert_eq!(queue.len().await, 1);
        assert_eq!(queue.dlq_len().await, 0);

        // Attempt 2 fails, exceeds max_retries -> DLQ!
        queue.drain(1).await.unwrap();
        assert_eq!(queue.len().await, 0);
        assert_eq!(queue.dlq_len().await, 1);

        let dlq = queue.dlq_items().await;
        assert_eq!(dlq[0].job_name, "FailingJob");
        assert_eq!(dlq[0].attempts, 2);
        assert_eq!(dlq[0].metadata.max_attempts, 2);
        assert!(dlq[0].metadata.job_id.starts_with("job-"));
        assert!(dlq[0].metadata.failed_at_ms.is_some());
        assert_eq!(
            dlq[0].metadata.last_error.as_deref(),
            Some("validation failed: fatal database lock")
        );
    }

    #[tokio::test]
    async fn test_dlq_capacity_eviction_and_pruning() {
        let queue = MemoryQueue::new().with_max_dlq(2);

        for _ in 0..3 {
            queue.push(Box::new(FailingJob)).await.unwrap();
            queue.drain(1).await.unwrap();
            queue.drain(1).await.unwrap();
        }

        // Capped at max 2
        assert_eq!(queue.dlq_len().await, 2);

        queue.prune_dlq(1).await;
        assert_eq!(queue.dlq_len().await, 1);

        queue.clear_dlq().await;
        assert_eq!(queue.dlq_len().await, 0);
    }

    #[tokio::test]
    async fn test_job_registry_execution() {
        let registry = JobRegistry::new();
        let executed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let exec_clone = executed.clone();

        registry.register("send_sms", move |payload: String| {
            let flag = exec_clone.clone();
            async move {
                assert_eq!(payload, "08123456789");
                flag.store(true, Ordering::SeqCst);
                Ok(())
            }
        });

        registry.execute("send_sms", "08123456789").await.unwrap();
        assert!(executed.load(Ordering::SeqCst));

        // Non-existent job
        assert!(registry.execute("unknown_job", "").await.is_err());
    }

    #[test]
    fn test_job_payload_serde_roundtrip() {
        let payload = JobPayload {
            id: "job-123".into(),
            name: "SendWelcomeEmail".into(),
            queue: "high-priority".into(),
            payload: r#"{"email":"user@example.com"}"#.into(),
            attempts: 1,
            max_attempts: 3,
            available_at_ms: 1700000000,
            base_backoff_ms: 250,
            leased_at_ms: Some(1700000100),
        };

        let json = serde_json::to_string(&payload).unwrap();
        let decoded: JobPayload = serde_json::from_str(&json).unwrap();

        assert_eq!(decoded.id, payload.id);
        assert_eq!(decoded.name, payload.name);
        assert_eq!(decoded.queue, payload.queue);
        assert_eq!(decoded.payload, payload.payload);
        assert_eq!(decoded.attempts, payload.attempts);
        assert_eq!(decoded.max_attempts, payload.max_attempts);
        assert_eq!(decoded.available_at_ms, payload.available_at_ms);
        assert_eq!(decoded.base_backoff_ms, 250);
        assert_eq!(decoded.leased_at_ms, Some(1700000100));
    }

    #[cfg(feature = "redis-driver")]
    #[test]
    fn test_redis_queue_builder_and_validation() {
        // Valid URL
        let queue = RedisQueue::connect("redis://127.0.0.1:6379").unwrap();
        assert_eq!(queue.queue_name(), "default");

        let custom = queue.with_queue("orders");
        assert_eq!(custom.queue_name(), "orders");

        // Invalid URL
        let err = RedisQueue::connect("invalid://:::not a url").unwrap_err();
        assert!(matches!(err, SyathirError::Config(_)));
    }

    #[cfg(feature = "redis-driver")]
    #[tokio::test]
    async fn test_redis_queue_unreachable_server_graceful_error() {
        // Connect to an unused port on localhost
        let queue = RedisQueue::connect("redis://127.0.0.1:16379").unwrap();

        let push_res = queue.push_payload("test_job", "{}", 3).await;
        assert!(push_res.is_err());
        assert!(matches!(push_res.unwrap_err(), SyathirError::Internal(_)));

        let pop_res = queue.pop_payload().await;
        assert!(pop_res.is_err());
        assert!(matches!(pop_res.unwrap_err(), SyathirError::Internal(_)));

        let len_res = queue.count().await;
        assert!(len_res.is_err());
        assert!(matches!(len_res.unwrap_err(), SyathirError::Internal(_)));

        // Test Queue trait implementation
        let queue_trait: &dyn Queue = &queue;
        assert!(queue_trait.push(Box::new(FailingJob)).await.is_err());
        assert!(queue_trait.pop().await.is_err());
        assert_eq!(queue_trait.len().await, 0);
    }

    #[tokio::test]
    async fn test_worker_processes_jobs_and_handles_empty() {
        let queue = Arc::new(MemoryQueue::new());
        let hits = Arc::new(AtomicU32::new(0));

        struct CounterJob {
            counter: Arc<AtomicU32>,
        }
        #[async_trait]
        impl Job for CounterJob {
            async fn handle(&self) -> Result<()> {
                self.counter.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        queue
            .push(Box::new(CounterJob {
                counter: hits.clone(),
            }))
            .await
            .unwrap();

        let worker = Worker::new(queue.clone()).with_sleep_interval(std::time::Duration::from_millis(10));
        assert!(worker.process_next().await.unwrap());
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Next poll returns false as queue is now empty
        assert!(!worker.process_next().await.unwrap());
    }

    #[tokio::test]
    async fn test_worker_retries_and_moves_to_dlq_on_memory_queue() {
        let queue = Arc::new(MemoryQueue::new());
        let attempts_seen = Arc::new(AtomicU32::new(0));

        struct AlwaysFails {
            counter: Arc<AtomicU32>,
        }
        #[async_trait]
        impl Job for AlwaysFails {
            async fn handle(&self) -> Result<()> {
                self.counter.fetch_add(1, Ordering::SeqCst);
                Err(SyathirError::Internal("downstream unavailable".into()))
            }
            fn max_retries(&self) -> u32 {
                2
            }
            fn base_backoff_ms(&self) -> u64 {
                0
            }
            fn job_name(&self) -> &str {
                "always_fails"
            }
        }

        queue
            .push(Box::new(AlwaysFails {
                counter: attempts_seen.clone(),
            }))
            .await
            .unwrap();

        let worker = Worker::new(queue.clone());
        // Attempt 1 fails -> re-queued via Queue::fail
        assert!(worker.process_next().await.is_err());
        assert_eq!(attempts_seen.load(Ordering::SeqCst), 1);
        assert_eq!(queue.dlq_len().await, 0);

        // Attempt 2 fails -> reaches max_retries (2) -> moved to DLQ!
        assert!(worker.process_next().await.is_err());
        assert_eq!(attempts_seen.load(Ordering::SeqCst), 2);
        assert_eq!(queue.dlq_len().await, 1);
        assert_eq!(queue.len().await, 0);
    }
}

#[cfg(all(test, feature = "database-driver"))]
mod database_queue_tests {
    use super::*;
    use sea_orm::{ConnectOptions, Database, TransactionTrait};

    struct EmailJob(&'static str);

    #[async_trait]
    impl Job for EmailJob {
        async fn handle(&self) -> Result<()> {
            Ok(())
        }
        fn job_name(&self) -> &str {
            "send_email"
        }
        fn serialize_payload(&self) -> Result<String> {
            Ok(self.0.to_string())
        }
    }

    async fn sqlite_queue() -> DatabaseQueue {
        let mut opts = ConnectOptions::new("sqlite::memory:");
        // Single connection: every pooled connection to `sqlite::memory:` is a separate database.
        opts.max_connections(1).min_connections(1).sqlx_logging(false);
        let db = Database::connect(opts).await.unwrap();
        let queue = DatabaseQueue::new(db);
        queue.ensure_table().await.unwrap();
        queue
    }

    #[tokio::test]
    async fn ensure_table_is_idempotent() {
        let queue = sqlite_queue().await;
        queue.ensure_table().await.unwrap();
        assert_eq!(queue.count().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn push_in_tx_commit_persists_job() {
        let queue = sqlite_queue().await;
        let tx = queue.db.begin().await.unwrap();
        queue.push_in_tx(&tx, Box::new(EmailJob("a@x.io"))).await.unwrap();
        tx.commit().await.unwrap();

        assert_eq!(queue.count().await.unwrap(), 1);
        let job = queue.pop_payload().await.unwrap().unwrap();
        assert_eq!(job.name, "send_email");
        assert_eq!(job.payload, "a@x.io");
    }

    #[tokio::test]
    async fn push_in_tx_rollback_discards_job() {
        let queue = sqlite_queue().await;
        let tx = queue.db.begin().await.unwrap();
        queue.push_in_tx(&tx, Box::new(EmailJob("lost@x.io"))).await.unwrap();
        tx.rollback().await.unwrap();

        assert_eq!(queue.count().await.unwrap(), 0);
        assert!(queue.pop_payload().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn pop_payload_is_fifo() {
        let queue = sqlite_queue().await;
        for i in 0..20 {
            queue.push_payload("job", &i.to_string(), 1).await.unwrap();
        }
        for i in 0..20 {
            let job = queue.pop_payload().await.unwrap().unwrap();
            assert_eq!(job.payload, i.to_string(), "dequeue order must match enqueue order");
        }
        assert!(queue.pop_payload().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn failed_job_moves_to_dlq_and_can_be_retried() {
        let queue = sqlite_queue().await;
        queue
            .push_payload("invoice_sync", r#"{"invoice_id":42}"#, 2)
            .await
            .unwrap();

        // First attempt fails -> released back to main queue
        let job1 = queue.pop_payload().await.unwrap().unwrap();
        assert_eq!(job1.attempts, 1);
        queue
            .fail(&job1.id, "gateway timeout", Some(0))
            .await
            .unwrap();
        assert_eq!(queue.failed_jobs(10).await.unwrap().len(), 0);

        // Second attempt reaches max_attempts (2) -> moved to {table}_failed DLQ!
        let job2 = queue.pop_payload().await.unwrap().unwrap();
        assert_eq!(job2.attempts, 2);
        queue
            .fail(&job2.id, "permanent upstream 500", Some(0))
            .await
            .unwrap();

        // Main queue is now empty, and DLQ has the failed job with full payload & error
        assert_eq!(queue.count().await.unwrap(), 0);
        let failed = queue.failed_jobs(10).await.unwrap();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].job_name, "invoice_sync");
        assert_eq!(failed[0].attempts, 2);
        assert_eq!(failed[0].error, "permanent upstream 500");
        assert_eq!(
            failed[0].payload.as_deref(),
            Some(r#"{"invoice_id":42}"#)
        );

        // Re-enqueue from DLQ via retry_failed()
        assert!(queue.retry_failed(&job2.id).await.unwrap());
        assert_eq!(queue.failed_jobs(10).await.unwrap().len(), 0);
        assert_eq!(queue.count().await.unwrap(), 1);

        let retried = queue.pop_payload().await.unwrap().unwrap();
        assert_eq!(retried.id, job2.id);
        assert_eq!(retried.attempts, 1);
        assert_eq!(retried.payload, r#"{"invoice_id":42}"#);
        queue.ack(&retried.id).await.unwrap();
        assert_eq!(queue.count().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn database_queue_preserves_backoff_and_does_not_drop_job_when_dlq_fails() {
        struct CustomBackoffJob;
        #[async_trait]
        impl Job for CustomBackoffJob {
            async fn handle(&self) -> Result<()> {
                Ok(())
            }
            fn job_name(&self) -> &str {
                "custom_backoff_job"
            }
            fn base_backoff_ms(&self) -> u64 {
                750
            }
            fn max_retries(&self) -> u32 {
                1
            }
        }

        let queue = sqlite_queue().await;
        queue.push(Box::new(CustomBackoffJob)).await.unwrap();
        let popped = queue.pop().await.unwrap().unwrap();
        assert_eq!(popped.base_backoff_ms(), 750);

        // Drop the failed table to simulate a transient DLQ failure
        queue
            .db
            .execute_unprepared(&format!("DROP TABLE {}_failed", queue.table_name()))
            .await
            .unwrap();

        let job_id = popped.job_id().unwrap().to_string();
        // Failing when DLQ table is unavailable must return Err AND keep the job in the active table unreserved
        assert!(queue.fail(&job_id, "dlq down", Some(0)).await.is_err());
        assert_eq!(queue.count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn test_worker_job_timeout() {
        struct HangingJob;
        #[async_trait]
        impl Job for HangingJob {
            async fn handle(&self) -> Result<()> {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                Ok(())
            }
            fn job_name(&self) -> &str {
                "hanging_job"
            }
            fn max_retries(&self) -> u32 {
                1
            }
        }

        let queue = Arc::new(MemoryQueue::new());
        queue.push(Box::new(HangingJob)).await.unwrap();

        let worker = Worker::new(queue.clone())
            .with_job_timeout(std::time::Duration::from_millis(50));

        let res = worker.process_next().await;
        assert!(res.is_err());
        match res.unwrap_err() {
            SyathirError::Timeout(msg) => {
                assert!(msg.contains("hanging_job"));
            }
            other => panic!("Expected SyathirError::Timeout, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_push_batch_and_stats() {
        struct SimpleBatchJob;
        #[async_trait]
        impl Job for SimpleBatchJob {
            async fn handle(&self) -> Result<()> {
                Ok(())
            }
            fn job_name(&self) -> &str {
                "simple_batch_job"
            }
        }

        let queue = Arc::new(MemoryQueue::new());
        let jobs: Vec<Box<dyn Job>> = vec![
            Box::new(SimpleBatchJob),
            Box::new(SimpleBatchJob),
            Box::new(SimpleBatchJob),
        ];

        queue.push_batch(jobs).await.unwrap();

        let initial_stats = queue.stats().await.unwrap();
        assert_eq!(initial_stats.pending, 3);
        assert_eq!(initial_stats.in_flight, 0);
        assert_eq!(initial_stats.failed, 0);

        let worker = Worker::new(queue.clone());
        let processed = worker.process_next().await.unwrap();
        assert!(processed);

        let after_stats = queue.stats().await.unwrap();
        assert_eq!(after_stats.pending, 2);
        assert_eq!(after_stats.in_flight, 0);
    }
}

