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

const DEFAULT_MAX_QUEUE_CAPACITY: usize = 100_000;
const DEFAULT_MEMORY_VISIBILITY_TIMEOUT_MS: u64 = 300_000;

/// `MemoryQueue` type for memory.
#[derive(Clone)]
pub struct MemoryQueue {
    inner: Arc<Mutex<VecDeque<JobEnvelope>>>,
    in_flight: Arc<Mutex<HashMap<String, (JobEnvelope, u64)>>>,
    next_in_flight_expiry_ms: Arc<std::sync::atomic::AtomicU64>,
    dlq: Arc<Mutex<VecDeque<FailedEnvelope>>>,
    unique_locks: Arc<Mutex<HashMap<String, (String, u64)>>>,
    max_dlq_capacity: usize,
    max_queue_capacity: usize,
    visibility_timeout_ms: u64,
}

impl Default for MemoryQueue {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(VecDeque::new())),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
            next_in_flight_expiry_ms: Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX)),
            dlq: Arc::new(Mutex::new(VecDeque::new())),
            unique_locks: Arc::new(Mutex::new(HashMap::new())),
            max_dlq_capacity: DEFAULT_MAX_DLQ_CAPACITY,
            max_queue_capacity: DEFAULT_MAX_QUEUE_CAPACITY,
            visibility_timeout_ms: DEFAULT_MEMORY_VISIBILITY_TIMEOUT_MS,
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

    pub fn with_max_queue(mut self, capacity: usize) -> Self {
        self.max_queue_capacity = capacity.max(1);
        self
    }

    pub fn with_visibility_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.visibility_timeout_ms = u64::try_from(timeout.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);
        self
    }

    async fn reclaim_expired_in_flight(&self, now: u64) {
        if now < self.next_in_flight_expiry_ms.load(Ordering::Acquire) {
            return;
        }
        let mut expired = Vec::new();
        {
            let mut inflight = self.in_flight.lock().await;
            let mut expired_ids = Vec::new();
            let mut min_next = u64::MAX;
            for (id, (_, leased_at)) in inflight.iter() {
                let exp = leased_at.saturating_add(self.visibility_timeout_ms);
                if exp <= now {
                    expired_ids.push(id.clone());
                } else if exp < min_next {
                    min_next = exp;
                }
            }
            for id in expired_ids {
                if let Some((env, _)) = inflight.remove(&id) {
                    expired.push(env);
                }
            }
            self.next_in_flight_expiry_ms
                .store(min_next, Ordering::Release);
        }
        for mut env in expired {
            if env.metadata.attempts >= env.metadata.max_attempts {
                self.push_to_dlq(env, "Visibility timeout expired after max attempts")
                    .await;
            } else {
                env.metadata.available_at_ms = now;
                self.inner.lock().await.push_back(env);
            }
        }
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
                    if let Some(uid) = envelope.job.unique_id() {
                        self.release_unique_lock(&uid, &envelope.metadata.job_id)
                            .await;
                    }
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

    async fn release_unique_lock(&self, unique_id: &str, owner_job_id: &str) {
        let mut locks = self.unique_locks.lock().await;
        if locks
            .get(unique_id)
            .is_some_and(|(owner, _)| owner == owner_job_id)
        {
            locks.remove(unique_id);
        }
    }

    async fn push_to_dlq(&self, mut envelope: JobEnvelope, error: &str) {
        if let Some(uid) = envelope.job.unique_id() {
            self.release_unique_lock(&uid, &envelope.metadata.job_id)
                .await;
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
        let locks = self.unique_locks.lock().await;
        locks.get(unique_id).is_some_and(|(_, exp)| *exp > now)
    }
}

#[async_trait]
impl Queue for MemoryQueue {
    async fn push(&self, job: Box<dyn Job>) -> Result<()> {
        let job_id = format!("job-{}", JOB_COUNTER.fetch_add(1, Ordering::SeqCst));
        if let Some(uid) = job.unique_id() {
            let now = current_timestamp_ms();
            let mut locks = self.unique_locks.lock().await;
            if let Some((_, exp)) = locks.get(&uid) {
                if now < *exp {
                    tracing::info!(unique_id = %uid, "Job deduplicated: unique lock is active");
                    return Ok(());
                }
            }
            if locks.len() >= 1024 && locks.len().is_multiple_of(256) {
                locks.retain(|_, (_, exp)| *exp > now);
            }
            let ttl_ms = job.unique_for_secs().max(1).saturating_mul(1000);
            locks.insert(uid, (job_id.clone(), now.saturating_add(ttl_ms)));
        }

        let job_name = job.job_name().to_string();
        let queue_name = job.queue_name().to_string();
        let retry_policy = job.retry_policy();
        let max_retries = retry_policy
            .as_ref()
            .map_or_else(|| job.max_retries(), |p| p.max_attempts.max(1));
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
        let mut guard = self.inner.lock().await;
        if guard.len() >= self.max_queue_capacity {
            drop(guard);
            if let Some(uid) = job.unique_id() {
                self.release_unique_lock(&uid, &metadata.job_id).await;
            }
            return Err(syathir_core::SyathirError::Internal(format!(
                "MemoryQueue capacity exceeded (max {})",
                self.max_queue_capacity
            )));
        }
        guard.push_back(JobEnvelope {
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
        let has_unique = jobs.iter().any(|j| j.unique_id().is_some());
        let mut locks_guard = if has_unique {
            let mut g = self.unique_locks.lock().await;
            if g.len() >= 1024 {
                g.retain(|_, (_, exp)| *exp > now);
            }
            Some(g)
        } else {
            None
        };
        let mut envelopes = Vec::with_capacity(jobs.len());
        for job in jobs {
            let job_id = format!("job-{}", JOB_COUNTER.fetch_add(1, Ordering::SeqCst));
            if let Some(uid) = job.unique_id() {
                if let Some(locks) = locks_guard.as_mut() {
                    if let Some((_, exp)) = locks.get(&uid) {
                        if now < *exp {
                            tracing::info!(unique_id = %uid, "Batch job deduplicated: unique lock is active");
                            continue;
                        }
                    }
                    let ttl_ms = job.unique_for_secs().max(1).saturating_mul(1000);
                    locks.insert(uid, (job_id.clone(), now.saturating_add(ttl_ms)));
                }
            }
            let job_name = job.job_name().to_string();
            let queue_name = job.queue_name().to_string();
            let retry_policy = job.retry_policy();
            let max_retries = retry_policy
                .as_ref()
                .map_or_else(|| job.max_retries(), |p| p.max_attempts.max(1));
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
        drop(locks_guard);
        let mut guard = self.inner.lock().await;
        if guard.len().saturating_add(envelopes.len()) > self.max_queue_capacity {
            drop(guard);
            // Roll back any unique locks acquired for this rejected batch.
            for env in &envelopes {
                if let Some(uid) = env.job.unique_id() {
                    self.release_unique_lock(&uid, &env.metadata.job_id).await;
                }
            }
            return Err(syathir_core::SyathirError::Internal(format!(
                "MemoryQueue capacity exceeded (max {})",
                self.max_queue_capacity
            )));
        }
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
        self.reclaim_expired_in_flight(now).await;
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
        self.in_flight.lock().await.insert(job_id, (envelope, now));
        let exp = now.saturating_add(self.visibility_timeout_ms);
        self.next_in_flight_expiry_ms
            .fetch_min(exp, Ordering::AcqRel);
        Ok(Some(Box::new(leased)))
    }

    async fn len(&self) -> usize {
        self.inner.lock().await.len()
    }

    async fn ack(&self, job_id: &str) -> Result<()> {
        self.ack_fenced(job_id, None).await
    }

    async fn ack_fenced(&self, job_id: &str, expected_attempts: Option<u32>) -> Result<()> {
        let mut inflight = self.in_flight.lock().await;
        let matches = inflight.get(job_id).is_some_and(|(env, _)| {
            expected_attempts.is_none_or(|exp| env.metadata.attempts == exp)
        });
        if !matches {
            return Ok(());
        }
        if let Some((env, _)) = inflight.remove(job_id) {
            drop(inflight);
            if let Some(uid) = env.job.unique_id() {
                self.release_unique_lock(&uid, &env.metadata.job_id).await;
            }
        }
        Ok(())
    }

    async fn extend_lease_fenced(
        &self,
        job_id: &str,
        expected_attempts: Option<u32>,
    ) -> Result<()> {
        let mut inflight = self.in_flight.lock().await;
        if let Some((env, leased_at)) = inflight.get_mut(job_id) {
            if expected_attempts.is_none_or(|exp| env.metadata.attempts == exp) {
                *leased_at = current_timestamp_ms();
            }
        }
        Ok(())
    }

    async fn fail(&self, job_id: &str, error: &str, retry_delay_ms: Option<u64>) -> Result<()> {
        self.fail_fenced(job_id, None, error, retry_delay_ms).await
    }

    async fn fail_fenced(
        &self,
        job_id: &str,
        expected_attempts: Option<u32>,
        error: &str,
        retry_delay_ms: Option<u64>,
    ) -> Result<()> {
        let mut inflight = self.in_flight.lock().await;
        let matches = inflight.get(job_id).is_some_and(|(env, _)| {
            expected_attempts.is_none_or(|exp| env.metadata.attempts == exp)
        });
        if !matches {
            return Ok(());
        }
        let Some((mut envelope, _)) = inflight.remove(job_id) else {
            return Ok(());
        };
        drop(inflight);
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
        self.dead_letter_fenced(job_id, None, error).await
    }

    async fn dead_letter_fenced(
        &self,
        job_id: &str,
        expected_attempts: Option<u32>,
        error: &str,
    ) -> Result<()> {
        let mut inflight = self.in_flight.lock().await;
        let matches = inflight.get(job_id).is_some_and(|(env, _)| {
            expected_attempts.is_none_or(|exp| env.metadata.attempts == exp)
        });
        if !matches {
            return Ok(());
        }
        let Some((envelope, _)) = inflight.remove(job_id) else {
            return Ok(());
        };
        drop(inflight);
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

#[cfg(test)]
mod tests {
    use super::*;

    struct UniqueTestJob {
        uid: String,
        ttl_secs: u64,
    }

    #[async_trait]
    impl Job for UniqueTestJob {
        async fn handle(&self) -> Result<()> {
            Ok(())
        }
        fn job_name(&self) -> &str {
            "UniqueTestJob"
        }
        fn unique_id(&self) -> Option<String> {
            Some(self.uid.clone())
        }
        fn unique_for_secs(&self) -> u64 {
            self.ttl_secs
        }
    }

    #[tokio::test]
    async fn memory_queue_unique_lock_prevents_aba_eviction_and_releases_on_drain() {
        let queue = MemoryQueue::new();

        // 1. ABA race: Job A pops, its lock expires, Job B acquires same unique_id;
        //    Job A's late ack() must NOT evict Job B's active unique lock.
        queue
            .push(Box::new(UniqueTestJob {
                uid: "sync-1".into(),
                ttl_secs: 60,
            }))
            .await
            .unwrap();
        let job_a = queue.pop().await.unwrap().expect("job A popped");
        let job_a_id = job_a.job_id().unwrap().to_string();

        // Deterministically expire Job A's lock entry.
        {
            let mut locks = queue.unique_locks.lock().await;
            if let Some((_, exp)) = locks.get_mut("sync-1") {
                *exp = 0;
            }
        }

        // Job B acquires the unique lock with a fresh owner ID.
        queue
            .push(Box::new(UniqueTestJob {
                uid: "sync-1".into(),
                ttl_secs: 60,
            }))
            .await
            .unwrap();
        assert_eq!(queue.len().await, 1);

        // Late ack from Job A must NOT remove Job B's lock.
        queue.ack(&job_a_id).await.unwrap();
        assert!(queue.is_unique_locked("sync-1").await);

        // Duplicate Job C must still be deduplicated while Job B holds the lock.
        queue
            .push(Box::new(UniqueTestJob {
                uid: "sync-1".into(),
                ttl_secs: 60,
            }))
            .await
            .unwrap();
        assert_eq!(queue.len().await, 1);

        // 2. drain() releases Job B's unique lock on Ok(()).
        let processed = queue.drain(1).await.unwrap();
        assert_eq!(processed, 1);
        assert!(!queue.is_unique_locked("sync-1").await);

        // 3. Large unique_for_secs saturates without overflow/panic.
        queue
            .push(Box::new(UniqueTestJob {
                uid: "sync-max".into(),
                ttl_secs: u64::MAX,
            }))
            .await
            .unwrap();
        assert!(queue.is_unique_locked("sync-max").await);
    }
}
