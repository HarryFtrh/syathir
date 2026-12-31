use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use syathir_core::Result;

use super::CustomChannel;
use crate::notify::notification::Notifiable;

/// Sink trait for publishing realtime notifications to a WebSocket / SSE broker
/// (e.g. `syathir_http::BroadcastHub`).
pub trait BroadcastPublisher: Send + Sync {
    fn publish(&self, channel: &str, event: &str, payload: Value);
}

struct CallbackPublisher<F>(F);

impl<F> BroadcastPublisher for CallbackPublisher<F>
where
    F: Fn(&str, &str, Value) + Send + Sync,
{
    fn publish(&self, channel: &str, event: &str, payload: Value) {
        (self.0)(channel, event, payload);
    }
}

/// Realtime notification channel that fans out `Channel::Broadcast` notifications
/// directly to a WebSocket / SSE hub (e.g. `BroadcastHub::publish`).
///
/// # Example
/// ```ignore
/// let hub = BroadcastHub::new();
/// let hub_clone = hub.clone();
/// let broadcast = BroadcastChannel::with_callback(move |channel, event, payload| {
///     hub_clone.publish(channel, event, payload);
/// });
/// let notifier = Notifier::new().with_broadcast(Arc::new(broadcast));
/// ```
pub struct BroadcastChannel {
    publisher: Arc<dyn BroadcastPublisher>,
    default_event: String,
}

impl BroadcastChannel {
    pub fn new(publisher: Arc<dyn BroadcastPublisher>) -> Self {
        Self {
            publisher,
            default_event: "notification".to_string(),
        }
    }

    pub fn with_callback<F>(f: F) -> Self
    where
        F: Fn(&str, &str, Value) + Send + Sync + 'static,
    {
        Self::new(Arc::new(CallbackPublisher(f)))
    }

    pub fn with_event(mut self, event: impl Into<String>) -> Self {
        self.default_event = event.into();
        self
    }
}

#[async_trait]
impl CustomChannel for BroadcastChannel {
    async fn send(&self, notifiable: &dyn Notifiable, payload: Value) -> Result<()> {
        let Some(channel) = notifiable.route_notification_for_broadcast() else {
            return Ok(());
        };
        let event = payload
            .get("event")
            .and_then(|v| v.as_str())
            .unwrap_or(&self.default_event)
            .to_string();
        self.publisher.publish(&channel, &event, payload);
        Ok(())
    }
}
