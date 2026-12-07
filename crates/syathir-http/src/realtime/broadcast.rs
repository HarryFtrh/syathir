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

/// Envelope used on distributed Pub/Sub buses (e.g. Redis) to prevent self-echo loops.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClusterEnvelope {
    pub origin_node: String,
    pub message: BroadcastMessage,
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

/// Pluggable driver for distributed multi-pod broadcast synchronization.
#[async_trait]
pub trait BroadcastClusterDriver: Send + Sync {
    /// Publish message across the cluster.
    async fn publish(&self, channel: &str, message: &BroadcastMessage) -> std::result::Result<(), String>;
}

/// Redis-backed Pub/Sub driver for cross-pod cluster broadcasting.
#[cfg(feature = "redis")]
pub struct RedisBroadcastClusterDriver {
    client: redis::Client,
    conn: Arc<tokio::sync::OnceCell<redis::aio::MultiplexedConnection>>,
    prefix: String,
    node_id: String,
}

#[cfg(feature = "redis")]
impl RedisBroadcastClusterDriver {
    pub fn new(redis_url: &str) -> std::result::Result<Self, String> {
        Self::new_with_node_id(redis_url, uuid::Uuid::new_v4().to_string())
    }

    pub fn new_with_node_id(
        redis_url: &str,
        node_id: impl Into<String>,
    ) -> std::result::Result<Self, String> {
        let client = redis::Client::open(redis_url)
            .map_err(|e| format!("Failed to open Redis client for broadcasting: {e}"))?;
        Ok(Self {
            client,
            conn: Arc::new(tokio::sync::OnceCell::new()),
            prefix: "syathir:broadcast".to_string(),
            node_id: node_id.into(),
        })
    }

    async fn get_conn(&self) -> std::result::Result<redis::aio::MultiplexedConnection, String> {
        self.conn
            .get_or_try_init(|| async {
                self.client
                    .get_multiplexed_async_connection()
                    .await
                    .map_err(|e| format!("Redis connection error: {e}"))
            })
            .await
            .cloned()
    }
}

#[cfg(feature = "redis")]
#[async_trait]
impl BroadcastClusterDriver for RedisBroadcastClusterDriver {
    async fn publish(&self, channel: &str, message: &BroadcastMessage) -> std::result::Result<(), String> {
        use redis::AsyncCommands;
        let mut conn = self.get_conn().await?;
        let topic = format!("{}:{}", self.prefix, channel);
        let envelope = ClusterEnvelope {
            origin_node: self.node_id.clone(),
            message: message.clone(),
        };
        let payload = serde_json::to_string(&envelope).map_err(|e| e.to_string())?;
        let _: () = conn.publish(topic, payload).await.map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// Central multi-channel pub/sub broker.
#[derive(Clone)]
pub struct BroadcastHub {
    node_id: String,
    channels: Arc<RwLock<HashMap<String, broadcast::Sender<BroadcastMessage>>>>,
    buffer_capacity: usize,
    authorizer: Option<Arc<dyn ChannelAuthorizer>>,
    cluster: Option<Arc<dyn BroadcastClusterDriver>>,
}

impl Default for BroadcastHub {
    fn default() -> Self {
        Self::new()
    }
}

impl BroadcastHub {
    /// Create a new broadcast hub with default buffer capacity and a unique cluster `node_id`.
    pub fn new() -> Self {
        Self {
            node_id: uuid::Uuid::new_v4().to_string(),
            channels: Arc::new(RwLock::new(HashMap::new())),
            buffer_capacity: DEFAULT_CHANNEL_BUFFER_CAPACITY,
            authorizer: None,
            cluster: None,
        }
    }

    /// Unique identifier for this node (used to suppress self-echo on Redis Pub/Sub).
    pub fn node_id(&self) -> &str {
        &self.node_id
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

    /// Connect a cluster distribution driver (e.g. Redis Pub/Sub).
    pub fn with_cluster<D: BroadcastClusterDriver + 'static>(mut self, driver: D) -> Self {
        self.cluster = Some(Arc::new(driver));
        self
    }

    /// Enable Redis Pub/Sub cluster broadcasting with a Redis connection URL.
    #[cfg(feature = "redis")]
    pub fn with_redis_cluster(self, redis_url: &str) -> std::result::Result<Self, String> {
        let driver = RedisBroadcastClusterDriver::new_with_node_id(redis_url, self.node_id.clone())?;
        Ok(self.with_cluster(driver))
    }

    /// Spawn a resilient background Redis Pub/Sub subscriber (`PSUBSCRIBE syathir:broadcast:*`)
    /// that relays events from peer nodes into this hub's local subscribers while ignoring
    /// self-originated events (`origin_node == self.node_id`).
    #[cfg(feature = "redis")]
    pub fn spawn_redis_subscriber(
        &self,
        redis_url: impl Into<String>,
    ) -> tokio::task::JoinHandle<()> {
        use futures_util::StreamExt;
        let hub = self.clone();
        let url = redis_url.into();
        tokio::spawn(async move {
            let mut backoff_ms = 250u64;
            loop {
                match redis::Client::open(url.as_str()) {
                    Ok(client) => match client.get_async_pubsub().await {
                        Ok(mut pubsub) => {
                            if let Err(e) = pubsub.psubscribe("syathir:broadcast:*").await {
                                tracing::warn!(error = %e, "Redis broadcast PSUBSCRIBE failed");
                            } else {
                                backoff_ms = 250;
                                let mut stream = pubsub.on_message();
                                while let Some(msg) = stream.next().await {
                                    if let Ok(payload) = msg.get_payload::<String>() {
                                        if let Ok(env) = serde_json::from_str::<ClusterEnvelope>(&payload) {
                                            if env.origin_node != hub.node_id {
                                                let _ = hub
                                                    .publish_local(
                                                        &env.message.channel,
                                                        &env.message.event,
                                                        env.message.data,
                                                    )
                                                    .await;
                                            }
                                        } else if let Ok(raw) = serde_json::from_str::<BroadcastMessage>(&payload) {
                                            let _ = hub
                                                .publish_local(&raw.channel, &raw.event, raw.data)
                                                .await;
                                        }
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "Redis broadcast pubsub connect failed");
                        }
                    },
                    Err(e) => {
                        tracing::error!(error = %e, "Invalid Redis broadcast URL");
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                backoff_ms = (backoff_ms * 2).min(10_000);
            }
        })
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

    /// Publish an event ONLY to local subscribers on this node (does not re-broadcast to cluster).
    pub async fn publish_local(&self, channel: &str, event: &str, data: Value) -> usize {
        let msg = BroadcastMessage {
            channel: channel.to_string(),
            event: event.to_string(),
            data,
        };
        let guard = self.channels.read().await;
        if let Some(tx) = guard.get(channel) {
            tx.send(msg).unwrap_or(0)
        } else {
            0
        }
    }

    /// Publish an event and JSON payload to a named channel (local + cluster if configured).
    pub async fn publish(&self, channel: &str, event: &str, data: Value) -> usize {
        let msg = BroadcastMessage {
            channel: channel.to_string(),
            event: event.to_string(),
            data,
        };

        if let Some(cluster) = &self.cluster {
            let cluster = cluster.clone();
            let ch = channel.to_string();
            let m = msg.clone();
            tokio::spawn(async move {
                let _ = cluster.publish(&ch, &m).await;
            });
        }

        let guard = self.channels.read().await;
        if let Some(tx) = guard.get(channel) {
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
                    let val = val.trim().trim_matches('"');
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

/// Request payload for `/broadcasting/auth` (Pusher-compatible private/presence channel auth).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BroadcastAuthRequest {
    pub channel_name: String,
    #[serde(default)]
    pub socket_id: Option<String>,
}

/// Response payload for `/broadcasting/auth`.
#[derive(Debug, Clone, Serialize)]
pub struct BroadcastAuthResponse {
    pub auth: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_data: Option<String>,
}

/// Handler serving `/broadcasting/auth` endpoint for private and presence channel authorization.
pub async fn broadcasting_auth_handler(
    State(hub): State<Arc<BroadcastHub>>,
    headers: HeaderMap,
    axum::Json(payload): axum::Json<BroadcastAuthRequest>,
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

    if !hub.can_access(&payload.channel_name, auth_token.as_deref()).await {
        return StatusCode::FORBIDDEN.into_response();
    }

    let socket = payload.socket_id.as_deref().unwrap_or("default");
    let secret = std::env::var("APP_KEY")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "syathir-dev-broadcast-secret".to_string());
    let mut mac = <hmac::Hmac<sha2::Sha256> as hmac::Mac>::new_from_slice(secret.as_bytes())
        .expect("HMAC accepts any key length");
    hmac::Mac::update(&mut mac, format!("{socket}:{}", payload.channel_name).as_bytes());
    let sig_hex = hex::encode(hmac::Mac::finalize(mac).into_bytes());
    let resp = BroadcastAuthResponse {
        auth: format!("{socket}:{sig_hex}"),
        channel_data: None,
    };

    axum::Json(resp).into_response()
}

/// Member in a presence channel.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PresenceMember {
    pub user_id: String,
    pub user_info: Value,
}

/// Presence channel manager for tracking active users across rooms.
#[derive(Clone, Default)]
pub struct PresenceManager {
    rooms: Arc<RwLock<HashMap<String, HashMap<String, PresenceMember>>>>,
}

impl PresenceManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// User joins a presence channel. Returns (member_count, was_new_join).
    pub async fn join(&self, channel: &str, user_id: &str, user_info: Value) -> (usize, bool) {
        let mut rooms = self.rooms.write().await;
        let members = rooms.entry(channel.to_string()).or_default();
        let is_new = !members.contains_key(user_id);
        members.insert(
            user_id.to_string(),
            PresenceMember {
                user_id: user_id.to_string(),
                user_info,
            },
        );
        (members.len(), is_new)
    }

    /// User leaves a presence channel. Returns (remaining_count, was_present).
    pub async fn leave(&self, channel: &str, user_id: &str) -> (usize, bool) {
        let mut rooms = self.rooms.write().await;
        if let Some(members) = rooms.get_mut(channel) {
            let removed = members.remove(user_id).is_some();
            let count = members.len();
            if members.is_empty() {
                rooms.remove(channel);
            }
            (count, removed)
        } else {
            (0, false)
        }
    }

    /// List all active members in a presence channel.
    pub async fn members(&self, channel: &str) -> Vec<PresenceMember> {
        let rooms = self.rooms.read().await;
        rooms
            .get(channel)
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }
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

    #[tokio::test]
    async fn test_presence_manager_lifecycle() {
        let presence = PresenceManager::new();
        assert_eq!(presence.members("presence-chat").await.len(), 0);

        let (count, is_new) = presence.join("presence-chat", "user_1", json!({ "name": "Alice" })).await;
        assert_eq!(count, 1);
        assert!(is_new);

        let (count, is_new2) = presence.join("presence-chat", "user_2", json!({ "name": "Bob" })).await;
        assert_eq!(count, 2);
        assert!(is_new2);

        let members = presence.members("presence-chat").await;
        assert_eq!(members.len(), 2);
        assert!(members.iter().any(|m| m.user_id == "user_1"));
        assert!(members.iter().any(|m| m.user_id == "user_2"));

        let (remaining, removed) = presence.leave("presence-chat", "user_1").await;
        assert_eq!(remaining, 1);
        assert!(removed);
    }
}
