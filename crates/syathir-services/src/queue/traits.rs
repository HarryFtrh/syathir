//! Core traits and common data types for Syathir queue.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use syathir_core::Result;

use crate::queue::job::JobMetadata;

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

    /// Optional unique identifier to deduplicate jobs.
    /// If another job with this unique ID is already queued or in-flight,
    /// duplicate pushes will be safely ignored.
    fn unique_id(&self) -> Option<String> {
        None
    }

    /// Time-to-live in seconds for the unique job lock (default: 300s = 5 minutes).
    fn unique_for_secs(&self) -> u64 {
        300
    }

    /// Delay before this job becomes available for worker polling, in milliseconds (default: 0 = immediate).
    fn delay_ms(&self) -> u64 {
        0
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

    /// List permanently failed jobs currently residing in the Dead-Letter Queue (DLQ).
    async fn list_failed(&self) -> Result<Vec<FailedJob>> {
        Ok(Vec::new())
    }

    /// Clear all permanently failed jobs from the Dead-Letter Queue.
    async fn clear_failed(&self) -> Result<()> {
        Ok(())
    }

    /// Retry a failed job by its ID, re-enqueuing it into the pending queue.
    async fn retry_failed(&self, _job_id: &str) -> Result<bool> {
        Ok(false)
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

