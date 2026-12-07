use async_trait::async_trait;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use syathir_core::Result;
use uuid::Uuid;

use crate::queue::traits::{Job, Queue};

pub struct JobBatch {
    id: String,
    name: String,
    total_jobs: usize,
    pending_jobs: Arc<AtomicUsize>,
    failed_jobs: Arc<AtomicUsize>,
    jobs: Vec<Box<dyn Job>>,
}

impl JobBatch {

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

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn total(&self) -> usize {
        self.total_jobs
    }

    pub fn pending(&self) -> usize {
        self.pending_jobs.load(Ordering::SeqCst)
    }

    pub fn failed(&self) -> usize {
        self.failed_jobs.load(Ordering::SeqCst)
    }

    pub fn is_finished(&self) -> bool {
        self.pending() == 0
    }

    pub fn has_failures(&self) -> bool {
        self.failed() > 0
    }

    pub fn progress(&self) -> f64 {
        if self.total_jobs == 0 {
            return 100.0;
        }
        let completed = self.total_jobs.saturating_sub(self.pending());
        (completed as f64 / self.total_jobs as f64) * 100.0
    }

    pub fn record_success(&self) {
        let _ = self.pending_jobs.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |p| {
            Some(p.saturating_sub(1))
        });
    }

    pub fn record_failure(&self) {
        self.failed_jobs.fetch_add(1, Ordering::SeqCst);
        let _ = self.pending_jobs.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |p| {
            Some(p.saturating_sub(1))
        });
    }

    pub async fn dispatch(self, queue: &dyn Queue) -> Result<String> {
        let batch_id = self.id.clone();
        for job in self.jobs {
            queue.push(job).await?;
        }
        Ok(batch_id)
    }
}

pub struct JobChain {
    id: String,
    jobs: Vec<Box<dyn Job>>,
}

impl JobChain {

    pub fn new(jobs: Vec<Box<dyn Job>>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            jobs,
        }
    }

    pub fn then(mut self, job: impl Job + 'static) -> Self {
        self.jobs.push(Box::new(job));
        self
    }

    pub fn then_boxed(mut self, job: Box<dyn Job>) -> Self {
        self.jobs.push(job);
        self
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn len(&self) -> usize {
        self.jobs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    pub async fn run_sequential(&self) -> Result<()> {
        for job in &self.jobs {
            job.handle().await?;
        }
        Ok(())
    }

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

#[async_trait]
pub trait UniqueJob: Job {

    fn unique_id(&self) -> String;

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
