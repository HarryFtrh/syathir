//! Queued event markers and queue job integration.

use crate::event::Event;
use serde::{Deserialize, Serialize};
use syathir_queue::Job;

/// Marker trait for events that should automatically be offloaded to `syathir-queue`.
pub trait ShouldQueue: Event + Serialize + for<'de> Deserialize<'de> {}

/// Queue job representing an event dispatched to background queue.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueuedEventJob {
    pub event_name: String,
    pub payload: String,
}

impl QueuedEventJob {
    pub fn new(event_name: impl Into<String>, payload: impl Into<String>) -> Self {
        Self {
            event_name: event_name.into(),
            payload: payload.into(),
        }
    }

    /// Construct a queued event job by serializing a domain event that implements `ShouldQueue`.
    pub fn from_event<E: ShouldQueue>(event: &E) -> Result<Self> {
        let payload = serde_json::to_string(event).map_err(|e| {
            syathir_core::SyathirError::Internal(format!("Event serialization failed: {e}"))
        })?;
        Ok(Self {
            event_name: E::event_name().to_string(),
            payload,
        })
    }
}

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use syathir_core::Result;

pub type QueuedEventDispatcher =
    Arc<dyn Fn(&str, &str) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync>;

static EVENT_DISPATCHER: RwLock<Option<QueuedEventDispatcher>> = RwLock::new(None);

/// Set a global dispatcher hook for handling and re-dispatching queued event jobs to the EventBus.
pub fn set_queued_event_dispatcher<F, Fut>(dispatcher: F)
where
    F: Fn(&str, &str) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    let wrapped: QueuedEventDispatcher = Arc::new(move |name: &str, payload: &str| {
        let fut = dispatcher(name, payload);
        Box::pin(fut)
    });
    let mut guard = EVENT_DISPATCHER.write().unwrap_or_else(|e| e.into_inner());
    *guard = Some(wrapped);
}

#[async_trait]
impl Job for QueuedEventJob {
    async fn handle(&self) -> Result<()> {
        let dispatcher = EVENT_DISPATCHER
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(dispatcher) = dispatcher {
            dispatcher(&self.event_name, &self.payload).await
        } else {
            tracing::warn!(
                event = %self.event_name,
                payload_len = self.payload.len(),
                "Failed to process queued event job: no custom event dispatcher registered"
            );
            Err(syathir_core::SyathirError::Config(format!(
                "Queued event dispatcher not initialized for event '{}'",
                self.event_name
            )))
        }
    }

    fn job_name(&self) -> &'static str {
        "syathir::event::queued_job"
    }

    fn serialize_payload(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| {
            syathir_core::SyathirError::Internal(format!("Failed to serialize QueuedEventJob: {e}"))
        })
    }
}

/// Register the built-in `"syathir::event::queued_job"` handler into a distributed [`syathir_queue::JobRegistry`].
pub fn register_event_jobs(registry: &syathir_queue::JobRegistry) {
    registry.register("syathir::event::queued_job", |payload: String| async move {
        let job: QueuedEventJob = serde_json::from_str(&payload).map_err(|e| {
            syathir_core::SyathirError::Internal(format!(
                "Failed to deserialize QueuedEventJob from queue payload: {e}"
            ))
        })?;
        job.handle().await
    });
}
