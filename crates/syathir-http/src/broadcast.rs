//! Real-time multi-channel broadcast engine with Server-Sent Events (SSE).
//!
//! Provides channel-based publish/subscribe capabilities (`orders`, `notifications`, `chat`)
//! and streams events directly to web and mobile clients using standard HTTP SSE.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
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

/// Pluggable channel authorization strategy (for private-* and presence-* channels).
#[async_trait]
pub trait ChannelAuthorizer: Send + Sync {
    /// Verify whether `auth_token` has access to `channel`.
    async fn authorize(&self, channel: &str, token: Option<&str>) -> bool;
}

/// Simple closure-based channel authorizer.
pub struct CallbackChannelAuthorizer<F>(pub F)
where
    F: Fn(&str, Option<&str>) -> bool + Send + Sync + 'static;

#[async_trait]
impl<F> ChannelAuthorizer for CallbackChannelAuthorizer<F>
where
    F: Fn(&str, Option<&str>) -> bool + Send + Sync + 'static,
{
    async fn authorize(&self, channel: &str, token: Option<&str>) -> bool {
        (self.0)(channel, token)
    }
}

/// Central multi-channel pub/sub broker.
#[derive(Clone, Default)]
pub struct BroadcastHub {
    channels: Arc<RwLock<HashMap<String, broadcast::Sender<BroadcastMessage>>>>,
    buffer_capacity: usize,
    authorizer: Option<Arc<dyn ChannelAuthorizer>>,
}

impl BroadcastHub {
    /// Create a new broadcast hub with default buffer capacity.
    pub fn new() -> Self {
        Self {
            channels: Arc::new(RwLock::new(HashMap::new())),
            buffer_capacity: DEFAULT_CHANNEL_BUFFER_CAPACITY,
            authorizer: None,
        }
    }

    /// Set custom per-channel buffer capacity.
    pub fn with_capacity(mut self, capacity: usize) -> Self {
        self.buffer_capacity = capacity.max(16);
        self
    }

    /// Register a channel authorizer for private and presence channels.
    pub fn with_authorizer<A: ChannelAuthorizer + 'static>(mut self, authorizer: A) -> Self {
        self.authorizer = Some(Arc::new(authorizer));
        self
    }

    /// Check if channel requires authorization (prefixes `private-` or `presence-`).
    pub fn is_protected_channel(channel: &str) -> bool {
        channel.starts_with("private-") || channel.starts_with("presence-")
    }

    /// Check authorization for a subscription request.
    pub async fn can_access(&self, channel: &str, token: Option<&str>) -> bool {
        if !Self::is_protected_channel(channel) {
            return true;
        }
        if let Some(authorizer) = &self.authorizer {
            authorizer.authorize(channel, token).await
        } else {
            false
        }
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
    /// Automatically sweeps disconnected dynamic channels when channel map grows above threshold.
    pub async fn subscribe(&self, channel: &str) -> broadcast::Receiver<BroadcastMessage> {
        let mut guard = self.channels.write().await;
        if guard.len() >= 128 && !guard.contains_key(channel) {
            guard.retain(|_, tx| tx.receiver_count() > 0);
        }
        let tx = guard
            .entry(channel.to_string())
            .or_insert_with(|| broadcast::channel(self.buffer_capacity).0);
        tx.subscribe()
    }

    /// Spawn a background Tokio task that periodically prunes empty broadcast channels.
    pub fn spawn_auto_pruner(&self, interval: Duration) -> tokio::task::JoinHandle<()> {
        let hub = self.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval.max(Duration::from_secs(1)));
            loop {
                ticker.tick().await;
                let _ = hub.prune_empty().await;
            }
        })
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

fn extract_cookie_session_token(headers: &HeaderMap) -> Option<String> {
    let cookie_name = syathir_core::env_or(
        "AUTH_COOKIE_NAME",
        syathir_core::config::DEFAULT_SESSION_COOKIE_NAME,
    );
    for cookie_header in headers.get_all(header::COOKIE) {
        let Ok(cookie_str) = cookie_header.to_str() else {
            continue;
        };
        for pair in cookie_str.split(';') {
            let mut parts = pair.trim().splitn(2, '=');
            if let (Some(name), Some(val)) = (parts.next(), parts.next()) {
                if name.trim() == cookie_name {
                    let val = val.trim();
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
    }
    None
}

/// Handler serving SSE stream with real-time channel authorization checks.
pub async fn authorized_sse_channel_handler(
    State(hub): State<Arc<BroadcastHub>>,
    Path(channel): Path<String>,
    headers: HeaderMap,
) -> Response {
    let auth_token = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .map(|s| {
            s.strip_prefix("Bearer ")
                .or_else(|| s.strip_prefix("bearer "))
                .unwrap_or(s)
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .or_else(|| extract_cookie_session_token(&headers));

    if !hub.can_access(&channel, auth_token.as_deref()).await {
        return StatusCode::FORBIDDEN.into_response();
    }

    sse_channel_handler(State(hub), Path(channel)).await.into_response()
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

    #[tokio::test]
    async fn test_broadcast_channel_authorization() {
        let authorizer = CallbackChannelAuthorizer(|channel, token| {
            if channel == "private-user.100" {
                token == Some("valid-secret-token")
            } else {
                false
            }
        });

        let hub = BroadcastHub::new().with_authorizer(authorizer);

        // 1. Public channels are allowed without token
        assert!(hub.can_access("public-news", None).await);
        assert!(hub.can_access("chat-room", None).await);

        // 2. Private channel without token is denied
        assert!(!hub.can_access("private-user.100", None).await);

        // 3. Private channel with wrong token is denied
        assert!(!hub.can_access("private-user.100", Some("wrong-token")).await);

        // 4. Private channel with valid token is granted
        assert!(hub.can_access("private-user.100", Some("valid-secret-token")).await);

        // 5. Unknown private channel is denied
        assert!(!hub.can_access("private-admin", Some("valid-secret-token")).await);
    }
}
