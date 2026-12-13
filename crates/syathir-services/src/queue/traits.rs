use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use syathir_core::Result;

use crate::queue::job::JobMetadata;
use crate::retry::RetryPolicy;

#[async_trait]
pub trait Job: Send + Sync {
    async fn handle(&self) -> Result<()>;

    fn max_retries(&self) -> u32 {
        1
    }

    fn retry_policy(&self) -> Option<RetryPolicy> {
        None
    }

    fn traceparent(&self) -> Option<&str> {
        None
    }

    fn baggage(&self) -> Option<&str> {
        None
    }

    fn job_name(&self) -> &str {
        "job"
    }

    fn queue_name(&self) -> &str {
        "default"
    }

    fn base_backoff_ms(&self) -> u64 {
        100
    }

    fn serialize_payload(&self) -> Result<String> {
        Ok(String::new())
    }

    fn job_id(&self) -> Option<&str> {
        None
    }

    fn attempts(&self) -> u32 {
        1
    }

    fn timeout_secs(&self) -> Option<u64> {
        None
    }

    fn unique_id(&self) -> Option<String> {
        None
    }

    fn unique_for_secs(&self) -> u64 {
        300
    }

    fn delay_ms(&self) -> u64 {
        0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct QueueStats {

    pub pending: u64,

    pub in_flight: u64,

    pub failed: u64,
}

#[async_trait]
pub trait Queue: Send + Sync {
    async fn push(&self, job: Box<dyn Job>) -> Result<()>;
    async fn pop(&self) -> Result<Option<Box<dyn Job>>>;
    async fn len(&self) -> usize;
    async fn is_empty(&self) -> bool {
        self.len().await == 0
    }

    async fn push_batch(&self, jobs: Vec<Box<dyn Job>>) -> Result<()> {
        for job in jobs {
            self.push(job).await?;
        }
        Ok(())
    }

    async fn stats(&self) -> Result<QueueStats> {
        Ok(QueueStats {
            pending: self.len().await as u64,
            in_flight: 0,
            failed: 0,
        })
    }

    async fn ack(&self, _job_id: &str) -> Result<()> {
        Ok(())
    }

    async fn fail(&self, _job_id: &str, _error: &str, _retry_delay_ms: Option<u64>) -> Result<()> {
        Ok(())
    }

    async fn dead_letter(&self, job_id: &str, error: &str) -> Result<()> {
        self.fail(job_id, error, None).await
    }

    async fn extend_lease(&self, _job_id: &str) -> Result<()> {
        Ok(())
    }

    async fn list_failed(&self) -> Result<Vec<FailedJob>> {
        Ok(Vec::new())
    }

    async fn clear_failed(&self) -> Result<()> {
        Ok(())
    }

    async fn retry_failed(&self, _job_id: &str) -> Result<bool> {
        Ok(false)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailedJob {
    pub job_name: String,
    pub attempts: u32,
    pub error: String,
    pub payload: Option<String>,
    pub metadata: JobMetadata,
}

pub const DEFAULT_MAX_DLQ_CAPACITY: usize = 2000;
