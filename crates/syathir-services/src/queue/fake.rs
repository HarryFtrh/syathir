use async_trait::async_trait;
use std::sync::{Arc, Mutex};
use syathir_core::Result;

use crate::queue::traits::{Job, Queue, QueueStats};

/// `DispatchedJob` type for fake.
#[derive(Clone, Debug)]
pub struct DispatchedJob {
    pub name: String,
    pub queue: String,
    pub payload: String,
}

/// `QueueFake` type for fake.
#[derive(Clone, Default)]
pub struct QueueFake {
    dispatched: Arc<Mutex<Vec<DispatchedJob>>>,
}

impl QueueFake {
    pub fn new() -> Self {
        Self {
            dispatched: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn dispatched_jobs(&self) -> Vec<DispatchedJob> {
        self.dispatched
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn count(&self) -> usize {
        self.dispatched
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    pub fn assert_pushed_name(&self, job_name: &str) {
        let jobs = self
            .dispatched
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(
            jobs.iter().any(|j| j.name == job_name),
            "Expected job `{}` to have been pushed, but it was not. Dispatched: {:?}",
            job_name,
            jobs.iter().map(|j| &j.name).collect::<Vec<_>>()
        );
    }

    pub fn assert_pushed_times_name(&self, job_name: &str, times: usize) {
        let jobs = self
            .dispatched
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let actual = jobs.iter().filter(|j| j.name == job_name).count();
        assert_eq!(
            actual, times,
            "Expected job `{job_name}` to have been pushed {times} times, but was pushed {actual} times."
        );
    }

    pub fn assert_not_pushed_name(&self, job_name: &str) {
        let jobs = self
            .dispatched
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(
            !jobs.iter().any(|j| j.name == job_name),
            "Expected job `{job_name}` NOT to have been pushed, but it was pushed."
        );
    }

    pub fn assert_nothing_pushed(&self) {
        let jobs = self
            .dispatched
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(
            jobs.is_empty(),
            "Expected no jobs to have been pushed, but found {} jobs: {:?}",
            jobs.len(),
            jobs.iter().map(|j| &j.name).collect::<Vec<_>>()
        );
    }
}

#[async_trait]
impl Queue for QueueFake {
    async fn push(&self, job: Box<dyn Job>) -> Result<()> {
        let rec = DispatchedJob {
            name: job.job_name().to_string(),
            queue: job.queue_name().to_string(),
            payload: job.serialize_payload().unwrap_or_default(),
        };
        self.dispatched
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(rec);
        Ok(())
    }

    async fn pop(&self) -> Result<Option<Box<dyn Job>>> {
        Ok(None)
    }

    async fn len(&self) -> usize {
        self.dispatched
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    async fn stats(&self) -> Result<QueueStats> {
        let count = self.len().await as u64;
        Ok(QueueStats {
            pending: count,
            in_flight: 0,
            failed: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DummyJob {
        name: &'static str,
    }

    #[async_trait]
    impl Job for DummyJob {
        async fn handle(&self) -> Result<()> {
            Ok(())
        }
        fn job_name(&self) -> &str {
            self.name
        }
    }

    #[tokio::test]
    async fn test_queue_fake_assertions() {
        let fake = QueueFake::new();
        fake.assert_nothing_pushed();

        fake.push(Box::new(DummyJob { name: "SendEmail" }))
            .await
            .unwrap();
        fake.push(Box::new(DummyJob { name: "SendEmail" }))
            .await
            .unwrap();
        fake.push(Box::new(DummyJob {
            name: "GenerateReport",
        }))
        .await
        .unwrap();

        assert_eq!(fake.count(), 3);
        fake.assert_pushed_name("SendEmail");
        fake.assert_pushed_times_name("SendEmail", 2);
        fake.assert_pushed_name("GenerateReport");
        fake.assert_pushed_times_name("GenerateReport", 1);
        fake.assert_not_pushed_name("DeleteAccount");
    }
}
