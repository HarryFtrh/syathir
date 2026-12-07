//! Job Batching & Chaining for Syathir Queue.
//!
//! Allows coordinating groups of jobs either in parallel (Batch) or sequentially (Chain).

use async_trait::async_trait;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use syathir_core::Result;
use uuid::Uuid;

use crate::queue::traits::{Job, Queue};

/// A coordinated batch of parallel jobs.
pub struct JobBatch {
    id: String,
    name: String,
    total_jobs: usize,
    pending_jobs: Arc<AtomicUsize>,
    failed_jobs: Arc<AtomicUsize>,
    jobs: Vec<Box<dyn Job>>,
}

impl JobBatch {
    /// Create a new batch of jobs.
    pub fn new(name: impl Into<String>, jobs: Vec<Box<dyn Job>>) -> Self {
        let total = jobs.len();
        Self {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            total_jobs: total,
            pending_jobs: Arc::new(AtomicUsize::new(total)),
            failed_jobs: Arc::new(AtomicUsize::new(0)),
            jobs,
        }
    }

    /// Unique batch ID.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Batch name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Total number of jobs in the batch.
    pub fn total(&self) -> usize {
        self.total_jobs
    }

    /// Remaining pending jobs.
    pub fn pending(&self) -> usize {
        self.pending_jobs.load(Ordering::SeqCst)
    }

    /// Number of failed jobs.
    pub fn failed(&self) -> usize {
        self.failed_jobs.load(Ordering::SeqCst)
    }

    /// Returns `true` if all jobs in the batch have completed.
    pub fn is_finished(&self) -> bool {
        self.pending() == 0
    }

    /// Returns `true` if any job in the batch failed.
    pub fn has_failures(&self) -> bool {
        self.failed() > 0
    }

    /// Progress percentage from `0.0` to `100.0`.
    pub fn progress(&self) -> f64 {
        if self.total_jobs == 0 {
            return 100.0;
        }
        let completed = self.total_jobs.saturating_sub(self.pending());
        (completed as f64 / self.total_jobs as f64) * 100.0
    }

    /// Mark one job in the batch as successfully completed.
    pub fn record_success(&self) {
        let _ = self.pending_jobs.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |p| {
            Some(p.saturating_sub(1))
        });
    }

    /// Mark one job in the batch as failed.
    pub fn record_failure(&self) {
        self.failed_jobs.fetch_add(1, Ordering::SeqCst);
        let _ = self.pending_jobs.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |p| {
            Some(p.saturating_sub(1))
        });
    }

    /// Dispatch all jobs in the batch to the given queue.
    pub async fn dispatch(self, queue: &dyn Queue) -> Result<String> {
        let batch_id = self.id.clone();
        for job in self.jobs {
            queue.push(job).await?;
        }
        Ok(batch_id)
    }
}

/// A sequential pipeline of jobs where each job runs only if the predecessor succeeded.
pub struct JobChain {
    id: String,
    jobs: Vec<Box<dyn Job>>,
}

impl JobChain {
    /// Create a new sequential job chain.
    pub fn new(jobs: Vec<Box<dyn Job>>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            jobs,
        }
    }

    /// Add a job to the end of the sequential chain.
    pub fn then(mut self, job: impl Job + 'static) -> Self {
        self.jobs.push(Box::new(job));
        self
    }

    /// Add a boxed job to the end of the sequential chain.
    pub fn then_boxed(mut self, job: Box<dyn Job>) -> Self {
        self.jobs.push(job);
        self
    }

    /// Chain ID.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Total jobs in chain.
    pub fn len(&self) -> usize {
        self.jobs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    /// Execute all jobs in the chain sequentially in-process.
    pub async fn run_sequential(&self) -> Result<()> {
        for job in &self.jobs {
            job.handle().await?;
        }
        Ok(())
    }

    /// Dispatch this entire chain as a composite job into the given queue.
    pub async fn dispatch(self, queue: &dyn Queue) -> Result<String> {
        let chain_id = self.id.clone();
        queue.push(Box::new(self)).await?;
        Ok(chain_id)
    }
}

#[async_trait]
impl Job for JobChain {
    async fn handle(&self) -> Result<()> {
        self.run_sequential().await
    }

    fn job_name(&self) -> &str {
        "JobChain"
    }

    fn job_id(&self) -> Option<&str> {
        Some(&self.id)
    }
}

/// A job that requires uniqueness to prevent duplicate execution.
#[async_trait]
pub trait UniqueJob: Job {
    /// Unique lock key for deduplication.
    fn unique_id(&self) -> String;

    /// Duration in seconds the uniqueness lock should be held.
    fn unique_for_secs(&self) -> u64 {
        60
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::drivers::memory::MemoryQueue;

    struct TestJob {
        _val: u32,
    }

    #[async_trait]
    impl Job for TestJob {
        async fn handle(&self) -> Result<()> {
            Ok(())
        }
        fn job_name(&self) -> &str {
            "TestJob"
        }
    }

    #[tokio::test]
    async fn test_job_batch_lifecycle_and_progress() {
        let jobs: Vec<Box<dyn Job>> = vec![
            Box::new(TestJob { _val: 1 }),
            Box::new(TestJob { _val: 2 }),
            Box::new(TestJob { _val: 3 }),
            Box::new(TestJob { _val: 4 }),
        ];

        let batch = JobBatch::new("ExportData", jobs);
        assert_eq!(batch.total(), 4);
        assert_eq!(batch.pending(), 4);
        assert_eq!(batch.progress(), 0.0);
        assert!(!batch.is_finished());

        batch.record_success();
        assert_eq!(batch.pending(), 3);
        assert_eq!(batch.progress(), 25.0);

        batch.record_failure();
        assert_eq!(batch.pending(), 2);
        assert_eq!(batch.failed(), 1);
        assert!(batch.has_failures());

        batch.record_success();
        batch.record_success();
        assert!(batch.is_finished());
        assert_eq!(batch.progress(), 100.0);
    }

    #[tokio::test]
    async fn test_job_chain_sequential_execution() {
        use std::sync::atomic::AtomicU32;
        let counter = Arc::new(AtomicU32::new(0));

        struct CounterJob(Arc<AtomicU32>, u32);
        #[async_trait]
        impl Job for CounterJob {
            async fn handle(&self) -> Result<()> {
                self.0.fetch_add(self.1, Ordering::SeqCst);
                Ok(())
            }
        }

        let chain = JobChain::new(vec![Box::new(CounterJob(counter.clone(), 10))])
            .then(CounterJob(counter.clone(), 20))
            .then_boxed(Box::new(CounterJob(counter.clone(), 30)));

        assert_eq!(chain.len(), 3);
        assert!(chain.run_sequential().await.is_ok());
        assert_eq!(counter.load(Ordering::SeqCst), 60);

        // Test dispatch as composite Job to queue
        let q = MemoryQueue::new();
        let chain2 = JobChain::new(vec![]).then(CounterJob(counter.clone(), 5));
        let id = chain2.dispatch(&q).await.unwrap();
        assert!(!id.is_empty());
        assert_eq!(q.len().await, 1);

        let popped = q.pop().await.unwrap().unwrap();
        assert_eq!(popped.job_name(), "JobChain");
        popped.handle().await.unwrap();
        assert_eq!(counter.load(Ordering::SeqCst), 65);
    }

    #[tokio::test]
    async fn test_batch_dispatch_to_queue() {
        let q = MemoryQueue::new();
        let jobs: Vec<Box<dyn Job>> = vec![
            Box::new(TestJob { _val: 1 }),
            Box::new(TestJob { _val: 2 }),
        ];
        let batch = JobBatch::new("BatchTest", jobs);
        let id = batch.dispatch(&q).await.unwrap();
        assert!(!id.is_empty());
        assert_eq!(q.len().await, 2);
    }
}
