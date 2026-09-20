//! Queue / jobs — in-memory worker for local modular monoliths.
//!
//! Schedule decides *when*; this crate decides *how* jobs run.
//! Swap [`MemoryQueue`] for Redis/SQS behind the same [`Queue`] trait later.

#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use syathir_core::Result;
use tokio::sync::Mutex;

static JOB_COUNTER: AtomicU64 = AtomicU64::new(1);

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Rich operational metadata for a queued job.
#[derive(Debug, Clone)]
pub struct JobMetadata {
    pub job_id: String,
    pub queue: String,
    pub job_name: &'static str,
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
    fn job_name(&self) -> &'static str {
        "job"
    }

    /// Queue name destination (default: "default").
    fn queue_name(&self) -> &'static str {
        "default"
    }

    /// Base retry backoff in milliseconds (default: 100ms).
    fn base_backoff_ms(&self) -> u64 {
        100
    }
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
}

struct JobEnvelope {
    job: Box<dyn Job>,
    metadata: JobMetadata,
}

/// Permanently failed job in the Dead-Letter Queue (DLQ) with rich operational context.
#[derive(Debug, Clone)]
pub struct FailedJob {
    pub job_name: &'static str,
    pub attempts: u32,
    pub error: String,
    pub metadata: JobMetadata,
}

/// In-process FIFO queue with exponential retry policy and Dead-Letter Queue (DLQ).
#[derive(Clone)]
pub struct MemoryQueue {
    inner: Arc<Mutex<VecDeque<JobEnvelope>>>,
    dlq: Arc<Mutex<Vec<FailedJob>>>,
    max_dlq_capacity: usize,
}

impl Default for MemoryQueue {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(VecDeque::new())),
            dlq: Arc::new(Mutex::new(Vec::new())),
            max_dlq_capacity: 2000,
        }
    }
}

impl MemoryQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Set maximum DLQ capacity before oldest records are evicted (default: 2000).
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

            let mut envelope = guard.remove(idx).expect("job envelope exists");
            drop(guard);

            envelope.metadata.attempts += 1;
            let name = envelope.metadata.job_name;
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
                            job = name,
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
                            job = name,
                            attempts = envelope.metadata.attempts,
                            error = %err_msg,
                            "job failed permanently after retries, moving to dead-letter queue"
                        );
                        let mut dlq_guard = self.dlq.lock().await;
                        if dlq_guard.len() >= self.max_dlq_capacity {
                            dlq_guard.remove(0);
                        }
                        dlq_guard.push(FailedJob {
                            job_name: name,
                            attempts: envelope.metadata.attempts,
                            error: err_msg,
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
        self.dlq.lock().await.clone()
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
        let job_name = job.job_name();
        let queue_name = job.queue_name().to_string();
        let max_retries = job.max_retries();

        let metadata = JobMetadata {
            job_id,
            queue: queue_name,
            job_name,
            attempts: 0,
            max_attempts: max_retries,
            available_at_ms: current_timestamp_ms(),
            failed_at_ms: None,
            last_error: None,
        };

        tracing::debug!(job_id = %metadata.job_id, job = job_name, "queue push");
        self.inner.lock().await.push_back(JobEnvelope {
            job,
            metadata,
        });
        Ok(())
    }

    async fn pop(&self) -> Result<Option<Box<dyn Job>>> {
        Ok(self.inner.lock().await.pop_front().map(|e| e.job))
    }

    async fn len(&self) -> usize {
        self.inner.lock().await.len()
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
}
