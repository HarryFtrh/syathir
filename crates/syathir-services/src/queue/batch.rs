use async_trait::async_trait;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use syathir_core::Result;
use uuid::Uuid;

use crate::queue::traits::{Job, Queue};

fn decrement_pending(atomic: &AtomicUsize) -> usize {
    let mut cur = atomic.load(Ordering::SeqCst);
    while cur > 0 {
        match atomic.compare_exchange_weak(cur, cur - 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(prev) => return prev,
            Err(next) => cur = next,
        }
    }
    0
}

type BatchCallback =
    Arc<dyn Fn(BatchHandle) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// `BatchHandle` type for batch.
#[derive(Clone)]
pub struct BatchHandle {
    id: String,
    name: String,
    total_jobs: usize,
    pending_jobs: Arc<AtomicUsize>,
    failed_jobs: Arc<AtomicUsize>,
    cancelled: Arc<AtomicBool>,
}

impl BatchHandle {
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

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn progress(&self) -> f64 {
        if self.total_jobs == 0 {
            return 100.0;
        }
        let completed = self.total_jobs.saturating_sub(self.pending());
        (completed as f64 / self.total_jobs as f64) * 100.0
    }
}

struct TrackedBatchJob {
    inner: Box<dyn Job>,
    handle: BatchHandle,
    on_then: Option<BatchCallback>,
    on_catch: Option<BatchCallback>,
    on_finally: Option<BatchCallback>,
    attempts: std::sync::atomic::AtomicU32,
    settled: AtomicBool,
}

#[async_trait]
impl Job for TrackedBatchJob {
    async fn handle(&self) -> Result<()> {
        let attempt = self
            .attempts
            .fetch_add(1, Ordering::SeqCst)
            .saturating_add(1);
        let max_attempts = self
            .inner
            .retry_policy()
            .map_or_else(|| self.inner.max_retries(), |p| p.max_attempts)
            .max(1);
        let res = if self.handle.is_cancelled() {
            Ok(())
        } else {
            self.inner.handle().await
        };
        let is_terminal = res.is_ok() || attempt >= max_attempts;
        if is_terminal
            && self
                .settled
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        {
            if res.is_err() {
                self.handle.failed_jobs.fetch_add(1, Ordering::SeqCst);
            }
            let prev = decrement_pending(&self.handle.pending_jobs);
            if prev == 1 {
                if self.handle.has_failures() {
                    if let Some(ref cb) = self.on_catch {
                        cb(self.handle.clone()).await;
                    }
                } else if let Some(ref cb) = self.on_then {
                    cb(self.handle.clone()).await;
                }
                if let Some(ref cb) = self.on_finally {
                    cb(self.handle.clone()).await;
                }
            }
        }
        res
    }

    fn job_name(&self) -> &str {
        self.inner.job_name()
    }

    fn job_id(&self) -> Option<&str> {
        self.inner.job_id()
    }

    fn serialize_payload(&self) -> Result<String> {
        self.inner.serialize_payload()
    }

    fn queue_name(&self) -> &str {
        self.inner.queue_name()
    }

    fn max_retries(&self) -> u32 {
        self.inner.max_retries()
    }

    fn retry_policy(&self) -> Option<crate::retry::RetryPolicy> {
        self.inner.retry_policy()
    }

    fn delay_ms(&self) -> u64 {
        self.inner.delay_ms()
    }

    fn timeout_secs(&self) -> Option<u64> {
        self.inner.timeout_secs()
    }

    fn unique_id(&self) -> Option<String> {
        self.inner.unique_id()
    }

    fn traceparent(&self) -> Option<&str> {
        self.inner.traceparent()
    }

    fn baggage(&self) -> Option<&str> {
        self.inner.baggage()
    }
}

/// `JobBatch` type for batch.
pub struct JobBatch {
    id: String,
    name: String,
    total_jobs: usize,
    pending_jobs: Arc<AtomicUsize>,
    failed_jobs: Arc<AtomicUsize>,
    cancelled: Arc<AtomicBool>,
    jobs: Vec<Box<dyn Job>>,
    on_then: Option<BatchCallback>,
    on_catch: Option<BatchCallback>,
    on_finally: Option<BatchCallback>,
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
            cancelled: Arc::new(AtomicBool::new(false)),
            jobs,
            on_then: None,
            on_catch: None,
            on_finally: None,
        }
    }

    pub fn handle(&self) -> BatchHandle {
        BatchHandle {
            id: self.id.clone(),
            name: self.name.clone(),
            total_jobs: self.total_jobs,
            pending_jobs: self.pending_jobs.clone(),
            failed_jobs: self.failed_jobs.clone(),
            cancelled: self.cancelled.clone(),
        }
    }

    pub fn then<F, Fut>(mut self, cb: F) -> Self
    where
        F: Fn(BatchHandle) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.on_then = Some(Arc::new(move |h| Box::pin(cb(h))));
        self
    }

    pub fn catch<F, Fut>(mut self, cb: F) -> Self
    where
        F: Fn(BatchHandle) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.on_catch = Some(Arc::new(move |h| Box::pin(cb(h))));
        self
    }

    pub fn finally<F, Fut>(mut self, cb: F) -> Self
    where
        F: Fn(BatchHandle) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.on_finally = Some(Arc::new(move |h| Box::pin(cb(h))));
        self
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
        let _ = decrement_pending(&self.pending_jobs);
    }

    pub fn record_failure(&self) {
        self.failed_jobs.fetch_add(1, Ordering::SeqCst);
        let _ = decrement_pending(&self.pending_jobs);
    }

    pub async fn dispatch_with_handle(self, queue: &dyn Queue) -> Result<BatchHandle> {
        let handle = self.handle();
        if self.jobs.is_empty() {
            if let Some(ref cb) = self.on_then {
                cb(handle.clone()).await;
            }
            if let Some(ref cb) = self.on_finally {
                cb(handle.clone()).await;
            }
            return Ok(handle);
        }
        let mut tracked_jobs: Vec<Box<dyn Job>> = Vec::with_capacity(self.jobs.len());
        for job in self.jobs {
            tracked_jobs.push(Box::new(TrackedBatchJob {
                inner: job,
                handle: handle.clone(),
                on_then: self.on_then.clone(),
                on_catch: self.on_catch.clone(),
                on_finally: self.on_finally.clone(),
                attempts: std::sync::atomic::AtomicU32::new(0),
                settled: AtomicBool::new(false),
            }));
        }
        queue.push_batch(tracked_jobs).await?;
        Ok(handle)
    }

    pub async fn dispatch(self, queue: &dyn Queue) -> Result<String> {
        let handle = self.dispatch_with_handle(queue).await?;
        Ok(handle.id().to_string())
    }
}

/// `JobChain` type for batch.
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
        let then_called = Arc::new(AtomicBool::new(false));
        let finally_called = Arc::new(AtomicBool::new(false));
        let t_flag = then_called.clone();
        let f_flag = finally_called.clone();

        let jobs: Vec<Box<dyn Job>> =
            vec![Box::new(TestJob { _val: 1 }), Box::new(TestJob { _val: 2 })];
        let batch = JobBatch::new("BatchTest", jobs)
            .then(move |_| {
                let t = t_flag.clone();
                async move {
                    t.store(true, Ordering::SeqCst);
                }
            })
            .finally(move |_| {
                let f = f_flag.clone();
                async move {
                    f.store(true, Ordering::SeqCst);
                }
            });
        let handle = batch.dispatch_with_handle(&q).await.unwrap();
        assert!(!handle.id().is_empty());
        assert_eq!(q.len().await, 2);
        assert_eq!(handle.progress(), 0.0);

        while let Some(job) = q.pop().await.unwrap() {
            job.handle().await.unwrap();
        }
        assert!(handle.is_finished());
        assert_eq!(handle.progress(), 100.0);
        assert!(then_called.load(Ordering::SeqCst));
        assert!(finally_called.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn test_batch_dispatch_uses_push_batch_instead_of_n_plus_1_pushes() {
        use std::sync::atomic::AtomicUsize;

        struct CountingQueue {
            inner: MemoryQueue,
            push_calls: AtomicUsize,
            push_batch_calls: AtomicUsize,
        }

        #[async_trait]
        impl Queue for CountingQueue {
            async fn push(&self, job: Box<dyn Job>) -> Result<()> {
                self.push_calls.fetch_add(1, Ordering::SeqCst);
                self.inner.push(job).await
            }
            async fn push_batch(&self, jobs: Vec<Box<dyn Job>>) -> Result<()> {
                self.push_batch_calls.fetch_add(1, Ordering::SeqCst);
                self.inner.push_batch(jobs).await
            }
            async fn pop(&self) -> Result<Option<Box<dyn Job>>> {
                self.inner.pop().await
            }
            async fn len(&self) -> usize {
                self.inner.len().await
            }
        }

        let q = CountingQueue {
            inner: MemoryQueue::new(),
            push_calls: AtomicUsize::new(0),
            push_batch_calls: AtomicUsize::new(0),
        };
        let jobs: Vec<Box<dyn Job>> = (0..25)
            .map(|i| Box::new(TestJob { _val: i }) as Box<dyn Job>)
            .collect();
        let handle = JobBatch::new("BatchBulk", jobs)
            .dispatch_with_handle(&q)
            .await
            .unwrap();
        assert_eq!(q.push_calls.load(Ordering::SeqCst), 0);
        assert_eq!(q.push_batch_calls.load(Ordering::SeqCst), 1);
        assert_eq!(q.len().await, 25);

        while let Some(job) = q.pop().await.unwrap() {
            job.handle().await.unwrap();
        }
        assert!(handle.is_finished());
        assert_eq!(handle.progress(), 100.0);
    }
}
