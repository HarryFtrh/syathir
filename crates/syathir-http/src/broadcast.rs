//! Real-time multi-channel broadcast engine with Server-Sent Events (SSE).
//!
//! Provides channel-based publish/subscribe capabilities (`orders`, `notifications`, `chat`)
//! and streams events directly to web and mobile clients using standard HTTP SSE.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::stream::Stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{broadcast, RwLock};

/// Default capacity for per-channel broadcast buffers.
pub const DEFAULT_CHANNEL_BUFFER_CAPACITY: usize = 256;

/// Message transmitted across broadcast channels.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BroadcastMessage {
    pub channel: String,
    pub event: String,
    pub data: Value,
}

/// Central multi-channel pub/sub broker.
#[derive(Clone, Default)]
pub struct BroadcastHub {
    channels: Arc<RwLock<HashMap<String, broadcast::Sender<BroadcastMessage>>>>,
    buffer_capacity: usize,
}

impl BroadcastHub {
    /// Create a new broadcast hub with default buffer capacity.
    pub fn new() -> Self {
        Self {
            channels: Arc::new(RwLock::new(HashMap::new())),
            buffer_capacity: DEFAULT_CHANNEL_BUFFER_CAPACITY,
        }
    }

    /// Set custom per-channel buffer capacity.
    pub fn with_capacity(mut self, capacity: usize) -> Self {
        self.buffer_capacity = capacity.max(16);
        self
    }

    /// Publish an event and JSON payload to a named channel.
    pub async fn publish(&self, channel: &str, event: &str, data: Value) -> usize {
        let guard = self.channels.read().await;
        if let Some(tx) = guard.get(channel) {
            let msg = BroadcastMessage {
                channel: channel.to_string(),
                event: event.to_string(),
                data,
            };
            tx.send(msg).unwrap_or(0)
        } else {
            0
        }
    }

    /// Subscribe to a named channel, returning a broadcast receiver.
    pub async fn subscribe(&self, channel: &str) -> broadcast::Receiver<BroadcastMessage> {
        let mut guard = self.channels.write().await;
        let tx = guard
            .entry(channel.to_string())
            .or_insert_with(|| broadcast::channel(self.buffer_capacity).0);
        tx.subscribe()
    }

    /// Number of active subscriber channels.
    pub async fn channel_count(&self) -> usize {
        self.channels.read().await.len()
    }

    /// Prune channels that have zero active subscribers, reclaiming memory.
    pub async fn prune_empty(&self) -> usize {
        let mut guard = self.channels.write().await;
        let initial_len = guard.len();
        guard.retain(|_, tx| tx.receiver_count() > 0);
        initial_len.saturating_sub(guard.len())
    }
}

/// Handler serving SSE stream for a specific channel.
pub async fn sse_channel_handler(
    State(hub): State<Arc<BroadcastHub>>,
    Path(channel): Path<String>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = hub.subscribe(&channel).await;
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(msg) => {
                    let json = serde_json::to_string(&msg.data).unwrap_or_default();
                    let event = Event::default().event(msg.event).data(json);
                    return Some((Ok(event), rx));
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });

    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn test_broadcast_publish_and_subscribe() {
        let hub = BroadcastHub::new();
        let mut rx = hub.subscribe("orders").await;

        let sent = hub.publish("orders", "created", json!({ "id": 101, "total": 50000 })).await;
        assert_eq!(sent, 1);

        let received = rx.recv().await.unwrap();
        assert_eq!(received.channel, "orders");
        assert_eq!(received.event, "created");
        assert_eq!(received.data["id"], 101);
    }

    #[tokio::test]
    async fn test_unsubscribed_channel_publish() {
        let hub = BroadcastHub::new();
        let sent = hub.publish("empty_channel", "ping", json!({})).await;
        assert_eq!(sent, 0);
    }

    #[tokio::test]
    async fn test_broadcast_prune_empty() {
        let hub = BroadcastHub::new();
        let rx = hub.subscribe("temp_channel").await;
        assert_eq!(hub.channel_count().await, 1);

        // Pruning while receiver exists should not prune
        assert_eq!(hub.prune_empty().await, 0);
        assert_eq!(hub.channel_count().await, 1);

        // Drop receiver and prune
        drop(rx);
        assert_eq!(hub.prune_empty().await, 1);
        assert_eq!(hub.channel_count().await, 0);
    }
}
