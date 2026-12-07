//! Schedule ↔ queue bridge — *when* (schedule) vs *how* (queue).

use std::sync::Arc;

use syathir_services::queue::{Job, Queue};
use syathir_services::schedule::{job, JobFn};

/// Build a schedule job that **enqueues** work instead of running it inline.
///
/// ```ignore
/// let q = Arc::new(MemoryQueue::new());
/// Schedule::new().task(Task::every(
///     "digest",
///     Duration::from_secs(3600),
///     enqueue(q.clone(), || DigestEmail),
/// ));
/// // worker:
/// q.drain(32).await?;
/// ```
pub fn enqueue<Q, J, F>(queue: Arc<Q>, make: F) -> JobFn
where
    Q: Queue + ?Sized + 'static,
    J: Job + 'static,
    F: Fn() -> J + Send + Sync + 'static,
{
    job(move || {
        let queue = queue.clone();
        let j = make();
        async move { queue.push(Box::new(j)).await }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use async_trait::async_trait;
    use syathir_core::Result;
    use syathir_services::queue::MemoryQueue;
    use syathir_services::schedule::{Schedule, Task};

    struct Inc(&'static AtomicUsize);

    #[async_trait]
    impl Job for Inc {
        async fn handle(&self) -> Result<()> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[tokio::test]
    async fn schedule_enqueues_onto_memory_queue() {
        static N: AtomicUsize = AtomicUsize::new(0);
        let q = Arc::new(MemoryQueue::new());
        let schedule = Schedule::new().task(Task::every(
            "inc",
            Duration::from_secs(1),
            enqueue(q.clone(), || Inc(&N)),
        ));
        schedule.run_all().await.unwrap();
        assert_eq!(q.len().await, 1);
        assert_eq!(N.load(Ordering::SeqCst), 0);
        assert_eq!(q.drain(8).await.unwrap(), 1);
        assert_eq!(N.load(Ordering::SeqCst), 1);
    }
}
