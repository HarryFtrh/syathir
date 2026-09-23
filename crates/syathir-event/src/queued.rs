//! Queued event markers and queue job integration.

use serde::{Deserialize, Serialize};
use syathir_queue::Job;
use crate::event::Event;

/// Marker trait for events that should automatically be offloaded to `syathir-queue`.
pub trait ShouldQueue: Event + Serialize + for<'de> Deserialize<'de> {}

/// Queue job representing an event dispatched to background queue.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueuedEventJob {
    pub event_name: String,
    pub payload: String,
}

use async_trait::async_trait;
use syathir_core::Result;

#[async_trait]
impl Job for QueuedEventJob {
    async fn handle(&self) -> Result<()> {
        tracing::info!(event = %self.event_name, "Processing queued event job");
        Ok(())
    }

    fn job_name(&self) -> &'static str {
        "syathir::event::queued_job"
    }
}
