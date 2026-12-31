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

pub const DEFAULT_CHANNEL_BUFFER_CAPACITY: usize = 256;

/// `BroadcastMessage` type for broadcast.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BroadcastMessage {
    pub channel: String,
    pub event: String,
    pub data: Value,
}

/// `ClusterEnvelope` type for broadcast.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClusterEnvelope {
    pub origin_node: String,
    pub message: BroadcastMessage,
}

/// Trait defining `ChannelAuthorizer` behavior for broadcast.
#[async_trait]
pub trait ChannelAuthorizer: Send + Sync {
    async fn authorize(&self, channel: &str, token: Option<&str>) -> bool;
}

/// `CallbackChannelAuthorizer` type for broadcast.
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

/// Trait defining `BroadcastClusterDriver` behavior for broadcast.
#[async_trait]
pub trait BroadcastClusterDriver: Send + Sync {
    async fn publish(
        &self,
        channel: &str,
        message: &BroadcastMessage,
    ) -> std::result::Result<(), String>;
}

/// Storage or driver implementation `RedisBroadcastClusterDriver` for broadcast.
#[cfg(feature = "redis")]
pub struct RedisBroadcastClusterDriver {
    conn: syathir_redis::SharedRedisConn,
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
            conn: syathir_redis::SharedRedisConn::new(client),
            prefix: syathir_core::env_or("BROADCAST_REDIS_PREFIX", "syathir:broadcast"),
            node_id: node_id.into(),
        })
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }
}

#[cfg(feature = "redis")]
#[async_trait]
impl BroadcastClusterDriver for RedisBroadcastClusterDriver {
    async fn publish(
        &self,
        channel: &str,
        message: &BroadcastMessage,
    ) -> std::result::Result<(), String> {
        use redis::AsyncCommands;
        let topic = format!("{}:{}", self.prefix, channel);
        let envelope = ClusterEnvelope {
            origin_node: self.node_id.clone(),
            message: message.clone(),
        };
        let payload = serde_json::to_string(&envelope).map_err(|e| e.to_string())?;
        self.conn
            .exec_with_retry(|mut conn| {
                let topic = topic.clone();
                let payload = payload.clone();
                async move { conn.publish::<_, _, ()>(&topic, &payload).await }
            })
            .await
            .map_err(|e| e.to_string())
    }
}

const DEFAULT_MAX_BROADCAST_CHANNELS: usize = 10_000;
const DEFAULT_BROADCAST_CLUSTER_CONCURRENCY: usize = 256;

/// `BroadcastHub` type for broadcast.
#[derive(Clone)]
pub struct BroadcastHub {
    node_id: String,
    channels: Arc<RwLock<HashMap<String, broadcast::Sender<BroadcastMessage>>>>,
    buffer_capacity: usize,
    max_channels: usize,
    authorizer: Option<Arc<dyn ChannelAuthorizer>>,
    cluster: Option<Arc<dyn BroadcastClusterDriver>>,
}

impl Default for BroadcastHub {
    fn default() -> Self {
        Self::new()
    }
}

impl BroadcastHub {
    pub fn new() -> Self {
        let max_channels =
            syathir_core::env_parse("BROADCAST_MAX_CHANNELS", DEFAULT_MAX_BROADCAST_CHANNELS)
                .unwrap_or(DEFAULT_MAX_BROADCAST_CHANNELS)
                .max(16);
        Self {
            node_id: uuid::Uuid::new_v4().to_string(),
            channels: Arc::new(RwLock::new(HashMap::new())),
            buffer_capacity: DEFAULT_CHANNEL_BUFFER_CAPACITY,
            max_channels,
            authorizer: None,
            cluster: None,
        }
    }

    pub fn with_max_channels(mut self, max_channels: usize) -> Self {
        self.max_channels = max_channels.max(16);
        self
    }

    pub fn node_id(&self) -> &str {
        &self.node_id
    }

    pub fn with_capacity(mut self, capacity: usize) -> Self {
        self.buffer_capacity = capacity.max(16);
        self
    }

    pub fn with_authorizer<A: ChannelAuthorizer + 'static>(mut self, authorizer: A) -> Self {
        self.authorizer = Some(Arc::new(authorizer));
        self
    }

    pub fn with_cluster<D: BroadcastClusterDriver + 'static>(mut self, driver: D) -> Self {
        self.cluster = Some(Arc::new(driver));
        self
    }

    #[cfg(feature = "redis")]
    pub fn with_redis_cluster(self, redis_url: &str) -> std::result::Result<Self, String> {
        let driver =
            RedisBroadcastClusterDriver::new_with_node_id(redis_url, self.node_id.clone())?;
        Ok(self.with_cluster(driver))
    }

    #[cfg(feature = "redis")]
    pub fn spawn_redis_subscriber(
        &self,
        redis_url: impl Into<String>,
    ) -> tokio::task::JoinHandle<()> {
        let prefix = syathir_core::env_or("BROADCAST_REDIS_PREFIX", "syathir:broadcast");
        self.spawn_redis_subscriber_with_prefix(redis_url, prefix)
    }

    #[cfg(feature = "redis")]
    pub fn spawn_redis_subscriber_with_prefix(
        &self,
        redis_url: impl Into<String>,
        prefix: impl Into<String>,
    ) -> tokio::task::JoinHandle<()> {
        let hub = self.clone();
        let url = redis_url.into();
        let pattern = format!("{}:*", prefix.into().trim_end_matches(':'));
        crate::realtime::spawn_redis_pubsub_loop("Redis broadcast", url, pattern, move |payload| {
            let hub = hub.clone();
            async move {
                if let Ok(env) = serde_json::from_str::<ClusterEnvelope>(&payload) {
                    if env.origin_node != hub.node_id && !env.message.channel.starts_with("__") {
                        let _ = hub
                            .publish_local(
                                &env.message.channel,
                                &env.message.event,
                                env.message.data,
                            )
                            .await;
                    }
                } else if let Ok(raw) = serde_json::from_str::<BroadcastMessage>(&payload) {
                    if !raw.channel.starts_with("__") {
                        let _ = hub.publish_local(&raw.channel, &raw.event, raw.data).await;
                    }
                }
            }
        })
    }

    pub fn is_protected_channel(channel: &str) -> bool {
        channel.starts_with("private-") || channel.starts_with("presence-")
    }

    pub async fn can_access(&self, channel: &str, token: Option<&str>) -> bool {
        // Never allow external clients to subscribe to internal system channels (e.g. __ws:*).
        if channel.starts_with("__") {
            return false;
        }
        if !Self::is_protected_channel(channel) {
            return true;
        }
        if let Some(authorizer) = &self.authorizer {
            authorizer.authorize(channel, token).await
        } else {
            false
        }
    }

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

    pub async fn publish(&self, channel: &str, event: &str, data: Value) -> usize {
        let msg = BroadcastMessage {
            channel: channel.to_string(),
            event: event.to_string(),
            data,
        };

        if let Some(cluster) = &self.cluster {
            static CLUSTER_PUBLISH_SEM: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> =
                std::sync::OnceLock::new();
            let sem = CLUSTER_PUBLISH_SEM.get_or_init(|| {
                let permits = syathir_core::env_parse(
                    "BROADCAST_CLUSTER_CONCURRENCY",
                    DEFAULT_BROADCAST_CLUSTER_CONCURRENCY,
                )
                .unwrap_or(DEFAULT_BROADCAST_CLUSTER_CONCURRENCY)
                .max(1);
                Arc::new(tokio::sync::Semaphore::new(permits))
            });
            if let Ok(permit) = sem.clone().try_acquire_owned() {
                let cluster = cluster.clone();
                let ch = channel.to_string();
                let m = msg.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let _ = cluster.publish(&ch, &m).await;
                });
            } else {
                tracing::warn!(
                    channel,
                    "BroadcastHub cluster publish backpressure limit (256) reached; dropping cluster fanout"
                );
            }
        }

        let guard = self.channels.read().await;
        if let Some(tx) = guard.get(channel) {
            tx.send(msg).unwrap_or(0)
        } else {
            0
        }
    }

    pub async fn subscribe(&self, channel: &str) -> broadcast::Receiver<BroadcastMessage> {
        let mut guard = self.channels.write().await;
        if !guard.contains_key(channel) && guard.len() >= self.max_channels {
            guard.retain(|_, tx| tx.receiver_count() > 0);
        }
        if !guard.contains_key(channel) && guard.len() >= self.max_channels {
            tracing::warn!(
                channel,
                max_channels = self.max_channels,
                "BroadcastHub channel cap reached; rejecting new channel subscription"
            );
            let (tx, rx) = broadcast::channel(1);
            drop(tx);
            return rx;
        }
        let tx = guard
            .entry(channel.to_string())
            .or_insert_with(|| broadcast::channel(self.buffer_capacity).0);
        tx.subscribe()
    }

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

    pub async fn channel_count(&self) -> usize {
        self.channels.read().await.len()
    }

    pub async fn prune_empty(&self) -> usize {
        let mut guard = self.channels.write().await;
        let initial_len = guard.len();
        guard.retain(|_, tx| tx.receiver_count() > 0);
        initial_len.saturating_sub(guard.len())
    }
}

async fn sse_channel_stream(
    hub: Arc<BroadcastHub>,
    channel: String,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    use futures_util::StreamExt;
    let rx = hub.subscribe(&channel).await;
    let updates = futures_util::stream::unfold(rx, |mut rx| async move {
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
    let initial = futures_util::stream::once(async { Ok(Event::default().comment("connected")) });
    let stream = initial.chain(updates);

    let keep_alive_secs = syathir_core::env_parse("SSE_KEEP_ALIVE_SECS", 15u64)
        .unwrap_or(15)
        .max(1);
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(keep_alive_secs)))
}

pub async fn sse_channel_handler(
    State(hub): State<Arc<BroadcastHub>>,
    Path(channel): Path<String>,
) -> Response {
    if !hub.can_access(&channel, None).await {
        return StatusCode::FORBIDDEN.into_response();
    }
    sse_channel_stream(hub, channel).await.into_response()
}

fn extract_cookie_session_token_with_name(
    headers: &HeaderMap,
    configured_cookie_name: Option<&str>,
) -> Option<String> {
    let env_cookie;
    let cookie_name = match configured_cookie_name.filter(|s| !s.trim().is_empty()) {
        Some(name) => name,
        None => {
            env_cookie = syathir_core::env_or(
                "AUTH_COOKIE_NAME",
                syathir_core::config::DEFAULT_SESSION_COOKIE_NAME,
            );
            &env_cookie
        }
    };
    crate::security::extract_cookie_value(headers, cookie_name)
}

pub async fn authorized_sse_channel_handler(
    State(hub): State<Arc<BroadcastHub>>,
    Path(channel): Path<String>,
    auth_cfg: Option<axum::Extension<syathir_core::config::AuthConfig>>,
    headers: HeaderMap,
) -> Response {
    let cookie_name = auth_cfg
        .as_ref()
        .map(|axum::Extension(c)| c.cookie_name.as_str());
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
        .or_else(|| extract_cookie_session_token_with_name(&headers, cookie_name));

    if !hub.can_access(&channel, auth_token.as_deref()).await {
        return StatusCode::FORBIDDEN.into_response();
    }

    let mut resp = sse_channel_stream(hub, channel).await.into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-cache, no-transform"),
    );
    resp.headers_mut().insert(
        header::HeaderName::from_static("x-accel-buffering"),
        header::HeaderValue::from_static("no"),
    );
    resp
}

/// Request or input payload `BroadcastAuthRequest` for broadcast.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BroadcastAuthRequest {
    pub channel_name: String,
    #[serde(default)]
    pub socket_id: Option<String>,
    /// Optional JSON-encoded presence member data (for `presence-*` channels).
    #[serde(default)]
    pub channel_data: Option<String>,
}

/// Response or result type `BroadcastAuthResponse` for broadcast.
#[derive(Debug, Clone, Serialize)]
pub struct BroadcastAuthResponse {
    pub auth: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_data: Option<String>,
}

pub async fn broadcasting_auth_handler(
    State(hub): State<Arc<BroadcastHub>>,
    auth_cfg: Option<axum::Extension<syathir_core::config::AuthConfig>>,
    verified_id: Option<axum::Extension<syathir_core::VerifiedIdentity>>,
    headers: HeaderMap,
    axum::Json(payload): axum::Json<BroadcastAuthRequest>,
) -> Response {
    let cookie_name = auth_cfg
        .as_ref()
        .map(|axum::Extension(c)| c.cookie_name.as_str());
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
        .or_else(|| extract_cookie_session_token_with_name(&headers, cookie_name));

    // C-1: Only private-/presence- channels may obtain signed auth tokens, and both
    // `channel_name` and `socket_id` must strictly forbid the `:` HMAC delimiter.
    let valid_token_chars = |s: &str| -> bool {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    if !BroadcastHub::is_protected_channel(&payload.channel_name)
        || !valid_token_chars(&payload.channel_name)
    {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "error": "Invalid or unprotected broadcast channel name"
            })),
        )
            .into_response();
    }

    let socket = payload.socket_id.as_deref().unwrap_or("default");
    if !valid_token_chars(socket) {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "error": "Invalid broadcast socket_id"
            })),
        )
            .into_response();
    }

    if !hub
        .can_access(&payload.channel_name, auth_token.as_deref())
        .await
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let ring = match syathir_core::DomainKeyRing::resolve(
        syathir_core::KeyDomain::Broadcast,
        "syathir-dev-broadcast-secret",
    ) {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("{e}");
            return crate::problem::ProblemDetails::internal_server_error(
                "Broadcast signing key is not configured",
            )
            .into_response();
        }
    };
    let Ok(mut mac) =
        <hmac::Hmac<sha2::Sha256> as hmac::KeyInit>::new_from_slice(ring.primary_bytes())
    else {
        return crate::problem::ProblemDetails::internal_server_error(
            "Broadcast signing key is invalid",
        )
        .into_response();
    };
    // Never HMAC-sign untrusted client-supplied `channel_data`: construct canonical presence data
    // from server-verified identity (`VerifiedIdentity`) only.
    let channel_data = if payload.channel_name.starts_with("presence-") {
        let Some(uid) = verified_id
            .as_ref()
            .map(|axum::Extension(id)| id.0.as_str())
            .filter(|id| !id.trim().is_empty())
        else {
            return StatusCode::FORBIDDEN.into_response();
        };
        Some(serde_json::json!({ "user_id": uid }).to_string())
    } else {
        None
    };
    let signing_string = match channel_data.as_deref() {
        Some(data) => format!("{socket}:{}:{data}", payload.channel_name),
        None => format!("{socket}:{}", payload.channel_name),
    };
    hmac::Mac::update(&mut mac, signing_string.as_bytes());
    let sig_hex = hex::encode(hmac::Mac::finalize(mac).into_bytes());
    let resp = BroadcastAuthResponse {
        auth: format!("{socket}:{sig_hex}"),
        channel_data,
    };

    axum::Json(resp).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn test_broadcast_publish_and_subscribe() {
        let hub = BroadcastHub::new();
        let mut rx = hub.subscribe("orders").await;

        let sent = hub
            .publish("orders", "created", json!({ "id": 101, "total": 50000 }))
            .await;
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

        assert_eq!(hub.prune_empty().await, 0);
        assert_eq!(hub.channel_count().await, 1);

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

        assert!(hub.can_access("public-news", None).await);
        assert!(hub.can_access("chat-room", None).await);

        assert!(!hub.can_access("private-user.100", None).await);

        assert!(
            !hub.can_access("private-user.100", Some("wrong-token"))
                .await
        );

        assert!(
            hub.can_access("private-user.100", Some("valid-secret-token"))
                .await
        );

        assert!(
            !hub.can_access("private-admin", Some("valid-secret-token"))
                .await
        );
    }

    #[tokio::test]
    async fn test_broadcast_auth_handler_respects_auth_config_cookie() {
        let authorizer = CallbackChannelAuthorizer(|channel, token| {
            channel == "private-room.1" && token == Some("cookie_tok_99")
        });
        let hub = Arc::new(BroadcastHub::new().with_authorizer(authorizer));
        let cfg = syathir_core::config::AuthConfig {
            cookie_name: "custom_app_sess".to_string(),
            ..Default::default()
        };
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            header::HeaderValue::from_static("custom_app_sess=cookie_tok_99"),
        );
        let resp = broadcasting_auth_handler(
            State(hub),
            Some(axum::Extension(cfg)),
            None,
            headers,
            axum::Json(BroadcastAuthRequest {
                channel_name: "private-room.1".to_string(),
                socket_id: Some("123.45".to_string()),
                channel_data: None,
            }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
    }
}
