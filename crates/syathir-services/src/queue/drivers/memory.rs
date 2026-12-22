use std::collections::{HashMap, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use async_trait::async_trait;
use syathir_core::Result;
use tokio::sync::Mutex;

use crate::queue::job::{
    calculate_backoff_ms, current_timestamp_ms, resolve_push_trace, JobMetadata, JOB_COUNTER,
};
use crate::queue::traits::{FailedJob, Job, Queue, QueueStats, DEFAULT_MAX_DLQ_CAPACITY};
use crate::retry::RetryPolicy;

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
        self.metadata.max_attempts
    }

    fn retry_policy(&self) -> Option<RetryPolicy> {
        self.metadata.retry_policy.clone()
    }

    fn traceparent(&self) -> Option<&str> {
        self.metadata.traceparent.as_deref()
    }

    fn baggage(&self) -> Option<&str> {
        self.metadata.baggage.as_deref()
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

    fn unique_id(&self) -> Option<String> {
        self.job.unique_id()
    }

    fn unique_for_secs(&self) -> u64 {
        self.job.unique_for_secs()
    }

    fn delay_ms(&self) -> u64 {
        self.job.delay_ms()
    }
}

#[derive(Clone)]
struct FailedEnvelope {
    failed_job: FailedJob,
    job: Arc<Box<dyn Job>>,
}

#[derive(Clone)]
pub struct MemoryQueue {
    inner: Arc<Mutex<VecDeque<JobEnvelope>>>,
    in_flight: Arc<Mutex<HashMap<String, JobEnvelope>>>,
    dlq: Arc<Mutex<VecDeque<FailedEnvelope>>>,
    unique_locks: Arc<Mutex<HashMap<String, u64>>>,
    max_dlq_capacity: usize,
}

impl Default for MemoryQueue {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(VecDeque::new())),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
            dlq: Arc::new(Mutex::new(VecDeque::new())),
            unique_locks: Arc::new(Mutex::new(HashMap::new())),
            max_dlq_capacity: DEFAULT_MAX_DLQ_CAPACITY,
        }
    }
}

impl MemoryQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_dlq(mut self, capacity: usize) -> Self {
        self.max_dlq_capacity = capacity.max(1);
        self
    }

    pub async fn drain(&self, max: usize) -> Result<usize> {
        let mut processed = 0;

        for _ in 0..max {
            let now = current_timestamp_ms();
            let mut guard = self.inner.lock().await;
            if guard.is_empty() {
                break;
            }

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
                        envelope.metadata.available_at_ms =
                            current_timestamp_ms().saturating_add(delay_ms);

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
                        self.push_to_dlq(envelope, &err_msg).await;
                    }
                }
            }
        }
        Ok(processed)
    }

    pub async fn dlq_len(&self) -> usize {
        self.dlq.lock().await.len()
    }

    pub async fn dlq_items(&self) -> Vec<FailedJob> {
        self.dlq
            .lock()
            .await
            .iter()
            .map(|fe| fe.failed_job.clone())
            .collect()
    }

    pub async fn clear_dlq(&self) {
        self.dlq.lock().await.clear();
    }

    async fn push_to_dlq(&self, mut envelope: JobEnvelope, error: &str) {
        if let Some(uid) = envelope.job.unique_id() {
            self.unique_locks.lock().await.remove(&uid);
        }
        envelope.metadata.failed_at_ms = Some(current_timestamp_ms());
        envelope.metadata.last_error = Some(error.to_string());
        let mut dlq_guard = self.dlq.lock().await;
        if dlq_guard.len() >= self.max_dlq_capacity && !dlq_guard.is_empty() {
            dlq_guard.pop_front();
        }
        let payload = envelope
            .job
            .serialize_payload()
            .ok()
            .filter(|s| !s.is_empty());
        dlq_guard.push_back(FailedEnvelope {
            failed_job: FailedJob {
                job_name: envelope.metadata.job_name.clone(),
                attempts: envelope.metadata.attempts,
                error: error.to_string(),
                payload,
                metadata: envelope.metadata.clone(),
            },
            job: envelope.job,
        });
    }

    pub async fn prune_dlq(&self, keep: usize) {
        let mut dlq = self.dlq.lock().await;
        if dlq.len() > keep {
            let drain_count = dlq.len() - keep;
            dlq.drain(0..drain_count);
        }
    }

    pub async fn is_unique_locked(&self, unique_id: &str) -> bool {
        let now = current_timestamp_ms();
        let mut locks = self.unique_locks.lock().await;
        locks.retain(|_, exp| *exp > now);
        locks.contains_key(unique_id)
    }
}

#[async_trait]
impl Queue for MemoryQueue {
    async fn push(&self, job: Box<dyn Job>) -> Result<()> {
        if let Some(uid) = job.unique_id() {
            let now = current_timestamp_ms();
            let mut locks = self.unique_locks.lock().await;
            locks.retain(|_, exp| *exp > now);
            if let Some(exp) = locks.get(&uid) {
                if now < *exp {
                    tracing::info!(unique_id = %uid, "Job deduplicated: unique lock is active");
                    return Ok(());
                }
            }
            let ttl_ms = job.unique_for_secs().max(1).saturating_mul(1000);
            locks.insert(uid, now + ttl_ms);
        }

        let job_id = format!("job-{}", JOB_COUNTER.fetch_add(1, Ordering::SeqCst));
        let job_name = job.job_name().to_string();
        let queue_name = job.queue_name().to_string();
        let retry_policy = job.retry_policy();
        let max_retries = retry_policy
            .as_ref()
            .map(|p| p.max_attempts.max(1))
            .unwrap_or_else(|| job.max_retries());
        let (traceparent, baggage) = resolve_push_trace(&*job);

        let delay_ms = job.delay_ms();
        let available_at_ms = current_timestamp_ms().saturating_add(delay_ms);

        let metadata = JobMetadata {
            job_id,
            queue: queue_name,
            job_name: job_name.clone(),
            attempts: 0,
            max_attempts: max_retries,
            available_at_ms,
            failed_at_ms: None,
            last_error: None,
            traceparent,
            baggage,
            retry_policy,
        };

        tracing::debug!(job_id = %metadata.job_id, job = %job_name, delay_ms, "queue push");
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
            if let Some(uid) = job.unique_id() {
                let mut locks = self.unique_locks.lock().await;
                locks.retain(|_, exp| *exp > now);
                if let Some(exp) = locks.get(&uid) {
                    if now < *exp {
                        tracing::info!(unique_id = %uid, "Batch job deduplicated: unique lock is active");
                        continue;
                    }
                }
                let ttl_ms = job.unique_for_secs().max(1).saturating_mul(1000);
                locks.insert(uid, now + ttl_ms);
            }
            let job_id = format!("job-{}", JOB_COUNTER.fetch_add(1, Ordering::SeqCst));
            let job_name = job.job_name().to_string();
            let queue_name = job.queue_name().to_string();
            let retry_policy = job.retry_policy();
            let max_retries = retry_policy
                .as_ref()
                .map(|p| p.max_attempts.max(1))
                .unwrap_or_else(|| job.max_retries());
            let (traceparent, baggage) = resolve_push_trace(&*job);
            let delay_ms = job.delay_ms();
            let available_at_ms = now.saturating_add(delay_ms);
            envelopes.push(JobEnvelope {
                job: Arc::new(job),
                metadata: JobMetadata {
                    job_id,
                    queue: queue_name,
                    job_name,
                    attempts: 0,
                    max_attempts: max_retries,
                    available_at_ms,
                    failed_at_ms: None,
                    last_error: None,
                    traceparent,
                    baggage,
                    retry_policy,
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
        if let Some(env) = self.in_flight.lock().await.remove(job_id) {
            if let Some(uid) = env.job.unique_id() {
                self.unique_locks.lock().await.remove(&uid);
            }
        }
        Ok(())
    }

    async fn fail(&self, job_id: &str, error: &str, retry_delay_ms: Option<u64>) -> Result<()> {
        let Some(mut envelope) = self.in_flight.lock().await.remove(job_id) else {
            return Ok(());
        };
        envelope.metadata.last_error = Some(error.to_string());
        let max_attempts = envelope.metadata.max_attempts;

        if envelope.metadata.attempts < max_attempts {
            let delay_ms = retry_delay_ms.unwrap_or_else(|| {
                calculate_backoff_ms(envelope.metadata.attempts, envelope.job.base_backoff_ms())
            });
            envelope.metadata.available_at_ms = current_timestamp_ms().saturating_add(delay_ms);
            self.inner.lock().await.push_back(envelope);
        } else {
            self.push_to_dlq(envelope, error).await;
        }
        Ok(())
    }

    async fn dead_letter(&self, job_id: &str, error: &str) -> Result<()> {
        let Some(envelope) = self.in_flight.lock().await.remove(job_id) else {
            return Ok(());
        };
        self.push_to_dlq(envelope, error).await;
        Ok(())
    }

    async fn list_failed(&self) -> Result<Vec<FailedJob>> {
        Ok(self.dlq_items().await)
    }

    async fn clear_failed(&self) -> Result<()> {
        self.clear_dlq().await;
        Ok(())
    }

    async fn retry_failed(&self, job_id: &str) -> Result<bool> {
        let mut dlq = self.dlq.lock().await;
        if let Some(idx) = dlq
            .iter()
            .position(|f| f.failed_job.metadata.job_id == job_id)
        {
            let Some(item) = dlq.remove(idx) else {
                return Ok(false);
            };
            drop(dlq);

            let mut metadata = item.failed_job.metadata;
            metadata.attempts = 0;
            metadata.failed_at_ms = None;
            metadata.last_error = None;
            metadata.available_at_ms = current_timestamp_ms();

            tracing::info!(job_id = %metadata.job_id, job = %metadata.job_name, "re-enqueuing failed job from DLQ");
            self.inner.lock().await.push_back(JobEnvelope {
                job: item.job,
                metadata,
            });
            return Ok(true);
        }
        Ok(false)
    }
}
