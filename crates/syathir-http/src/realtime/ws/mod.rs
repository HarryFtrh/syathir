pub mod codec;
pub mod handshake;

pub use codec::{
    decode_client_frame, decode_frame, decode_frame_with_max, encode_frame, read_client_message,
    read_frame, read_frame_with_max, write_frame, MessageAssembler,
};
pub use handshake::{
    compute_accept_key, validate_handshake, validate_handshake_with_origins,
    validate_origin_with_allowlist, validate_origin_with_allowlist_and_trust,
};

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, RwLock};

pub const WEBSOCKET_GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

pub const DEFAULT_MAX_WS_FRAME_BYTES: usize = 16 * 1024 * 1024;

pub fn max_ws_frame_bytes() -> usize {
    syathir_core::env_parse("WS_MAX_FRAME_BYTES", DEFAULT_MAX_WS_FRAME_BYTES)
        .unwrap_or(DEFAULT_MAX_WS_FRAME_BYTES)
        .max(1024)
}

/// Enumeration of `Message` variants for ws.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Message {
    Text(String),

    Binary(Vec<u8>),

    Ping(Vec<u8>),

    Pong(Vec<u8>),

    Close,
}

impl From<axum::extract::ws::Message> for Message {
    fn from(msg: axum::extract::ws::Message) -> Self {
        match msg {
            axum::extract::ws::Message::Text(t) => Self::Text(t.to_string()),
            axum::extract::ws::Message::Binary(b) => Self::Binary(b.to_vec()),
            axum::extract::ws::Message::Ping(p) => Self::Ping(p.to_vec()),
            axum::extract::ws::Message::Pong(p) => Self::Pong(p.to_vec()),
            axum::extract::ws::Message::Close(_) => Self::Close,
        }
    }
}

impl From<Message> for axum::extract::ws::Message {
    fn from(msg: Message) -> Self {
        match msg {
            Message::Text(t) => Self::Text(t.into()),
            Message::Binary(b) => Self::Binary(b.into()),
            Message::Ping(p) => Self::Ping(p.into()),
            Message::Pong(p) => Self::Pong(p.into()),
            Message::Close => Self::Close(None),
        }
    }
}

/// Error variants for ws error.
#[derive(Debug, thiserror::Error)]
pub enum WsError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Invalid UTF-8 payload: {0}")]
    Utf8(#[from] std::string::FromUtf8Error),
    #[error("Frame too large: {0} bytes")]
    PayloadTooLarge(usize),
    #[error("Unsupported opcode: {0}")]
    UnsupportedOpcode(u8),
    #[error("Protocol error: {0}")]
    Protocol(&'static str),
}

const DEFAULT_WS_CLIENT_BUFFER_CAPACITY: usize = 256;

struct DisconnectGuard {
    hub: WebSocketHub,
    client_id: String,
    tx: mpsc::Sender<Message>,
    active: bool,
}

impl Drop for DisconnectGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        // Acquire `clients -> rooms` together before mutating either map so a stale
        // disconnecting socket can never evict rooms joined by a newer reconnection.
        if let Ok(mut clients) = self.hub.clients.try_write() {
            let matches_sender = clients
                .get(&self.client_id)
                .is_some_and(|existing| existing.same_channel(&self.tx));
            if !matches_sender {
                return;
            }
            if let Ok(mut rooms) = self.hub.rooms.try_write() {
                clients.remove(&self.client_id);
                rooms.remove_client(&self.client_id);
                return;
            }
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let hub = self.hub.clone();
            let client_id = self.client_id.clone();
            let tx = self.tx.clone();
            handle.spawn(async move {
                let _ = hub.disconnect_if_same(&client_id, &tx).await;
            });
        }
    }
}

#[derive(Default)]
struct RoomState {
    rooms: HashMap<String, HashSet<String>>,
    client_rooms: HashMap<String, HashSet<String>>,
}

impl RoomState {
    fn join(&mut self, room: &str, client_id: &str) {
        self.rooms
            .entry(room.to_string())
            .or_default()
            .insert(client_id.to_string());
        self.client_rooms
            .entry(client_id.to_string())
            .or_default()
            .insert(room.to_string());
    }

    fn leave(&mut self, room: &str, client_id: &str) {
        let is_empty = if let Some(members) = self.rooms.get_mut(room) {
            members.remove(client_id);
            members.is_empty()
        } else {
            false
        };
        if is_empty {
            self.rooms.remove(room);
        }
        let client_empty = if let Some(joined) = self.client_rooms.get_mut(client_id) {
            joined.remove(room);
            joined.is_empty()
        } else {
            false
        };
        if client_empty {
            self.client_rooms.remove(client_id);
        }
    }

    fn remove_client(&mut self, client_id: &str) {
        if let Some(joined) = self.client_rooms.remove(client_id) {
            for room in joined {
                let is_empty = if let Some(members) = self.rooms.get_mut(&room) {
                    members.remove(client_id);
                    members.is_empty()
                } else {
                    false
                };
                if is_empty {
                    self.rooms.remove(&room);
                }
            }
        }
    }
}

/// `WebSocketHub` type for ws.
#[derive(Clone)]
pub struct WebSocketHub {
    node_id: String,
    clients: Arc<RwLock<HashMap<String, mpsc::Sender<Message>>>>,
    rooms: Arc<RwLock<RoomState>>,
    client_buffer_capacity: usize,
    cluster: Option<Arc<dyn crate::realtime::broadcast::BroadcastClusterDriver>>,
}

impl Default for WebSocketHub {
    fn default() -> Self {
        Self::new()
    }
}

impl WebSocketHub {
    pub fn new() -> Self {
        let client_buffer_capacity = syathir_core::env_parse(
            "WS_CLIENT_BUFFER_CAPACITY",
            DEFAULT_WS_CLIENT_BUFFER_CAPACITY,
        )
        .unwrap_or(DEFAULT_WS_CLIENT_BUFFER_CAPACITY)
        .max(16);
        Self {
            node_id: uuid::Uuid::new_v4().to_string(),
            clients: Arc::new(RwLock::new(HashMap::new())),
            rooms: Arc::new(RwLock::new(RoomState::default())),
            client_buffer_capacity,
            cluster: None,
        }
    }

    pub fn with_client_buffer_capacity(mut self, capacity: usize) -> Self {
        self.client_buffer_capacity = capacity.max(16);
        self
    }

    pub fn node_id(&self) -> &str {
        &self.node_id
    }

    pub fn with_cluster<D: crate::realtime::broadcast::BroadcastClusterDriver + 'static>(
        mut self,
        driver: D,
    ) -> Self {
        self.cluster = Some(Arc::new(driver));
        self
    }

    #[cfg(feature = "redis")]
    pub fn with_redis_cluster(self, redis_url: &str) -> Result<Self, String> {
        let driver = crate::realtime::broadcast::RedisBroadcastClusterDriver::new_with_node_id(
            redis_url,
            self.node_id.clone(),
        )?
        // Dedicated namespace isolated from BROADCAST_REDIS_PREFIX so BroadcastHub never exposes __ws:* rooms.
        .with_prefix(syathir_core::env_or("WS_REDIS_PREFIX", "syathir:ws"));
        Ok(self.with_cluster(driver))
    }

    #[cfg(feature = "redis")]
    pub fn spawn_redis_subscriber(
        &self,
        redis_url: impl Into<String>,
    ) -> tokio::task::JoinHandle<()> {
        let prefix = syathir_core::env_or("WS_REDIS_PREFIX", "syathir:ws");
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
        let pattern = format!("{}:__ws:*", prefix.into().trim_end_matches(':'));
        crate::realtime::spawn_redis_pubsub_loop("Redis WebSocket", url, pattern, move |payload| {
            let hub = hub.clone();
            async move {
                if let Ok(env) =
                    serde_json::from_str::<crate::realtime::broadcast::ClusterEnvelope>(&payload)
                {
                    if env.origin_node != hub.node_id {
                        if let Some(payload_str) = env.message.data.as_str() {
                            let ws_msg = if env.message.event.ends_with("binary") {
                                use base64::Engine as _;
                                base64::engine::general_purpose::STANDARD
                                    .decode(payload_str)
                                    .ok()
                                    .map(Message::Binary)
                            } else {
                                Some(Message::Text(payload_str.to_string()))
                            };
                            if let Some(msg) = ws_msg {
                                if env.message.channel == "__ws:__all__" {
                                    let _ = hub.broadcast_all_local(msg).await;
                                } else if let Some(room) = env.message.channel.strip_prefix("__ws:")
                                {
                                    let _ = hub.broadcast_local(room, msg).await;
                                }
                            }
                        }
                    }
                }
            }
        })
    }

    pub async fn connect(&self, client_id: &str, sender: mpsc::Sender<Message>) {
        let mut clients = self.clients.write().await;
        clients.insert(client_id.to_string(), sender);
    }

    pub async fn disconnect(&self, client_id: &str) {
        let mut clients = self.clients.write().await;
        clients.remove(client_id);
        let mut rooms = self.rooms.write().await;
        rooms.remove_client(client_id);
    }

    async fn disconnect_if_same(&self, client_id: &str, sender: &mpsc::Sender<Message>) -> bool {
        let mut clients = self.clients.write().await;
        let matches_sender = clients
            .get(client_id)
            .is_some_and(|existing| existing.same_channel(sender));
        if matches_sender {
            clients.remove(client_id);
            let mut rooms = self.rooms.write().await;
            rooms.remove_client(client_id);
        }
        matches_sender
    }

    pub async fn join(&self, room: &str, client_id: &str) {
        let clients = self.clients.read().await;
        if !clients.contains_key(client_id) {
            return;
        }
        let mut rooms = self.rooms.write().await;
        rooms.join(room, client_id);
    }

    pub async fn leave(&self, room: &str, client_id: &str) {
        let mut rooms = self.rooms.write().await;
        rooms.leave(room, client_id);
    }

    pub async fn send_to(&self, client_id: &str, msg: Message) -> bool {
        let sender = {
            let clients = self.clients.read().await;
            clients.get(client_id).cloned()
        };
        if let Some(sender) = sender {
            sender.send(msg).await.is_ok()
        } else {
            false
        }
    }

    pub async fn broadcast(&self, room: &str, msg: Message) -> usize {
        let delivered = self.broadcast_local(room, msg.clone()).await;
        if let Some(ref cluster) = self.cluster {
            let encoded = match &msg {
                Message::Text(t) => Some(("ws.message", t.clone())),
                Message::Binary(b) => {
                    use base64::Engine as _;
                    Some((
                        "ws.binary",
                        base64::engine::general_purpose::STANDARD.encode(b),
                    ))
                }
                _ => None,
            };
            if let Some((event, data)) = encoded {
                let channel = format!("__ws:{room}");
                let bmsg = crate::realtime::broadcast::BroadcastMessage {
                    channel: channel.clone(),
                    event: event.to_string(),
                    data: serde_json::Value::String(data),
                };
                if let Err(err) = cluster.publish(&channel, &bmsg).await {
                    tracing::warn!(error = %err, room = %room, "Failed to publish WebSocket room message to cluster");
                }
            }
        }
        delivered
    }

    pub async fn broadcast_local(&self, room: &str, msg: Message) -> usize {
        // Lock order matches `join` (clients -> rooms) to avoid deadlocks and eliminate
        // intermediate `Vec<String>` member ID cloning.
        let senders: Vec<mpsc::Sender<Message>> = {
            let clients = self.clients.read().await;
            let state = self.rooms.read().await;
            let Some(members) = state.rooms.get(room) else {
                return 0;
            };
            members
                .iter()
                .filter_map(|member_id| clients.get(member_id).cloned())
                .collect()
        };

        let mut delivered = 0;
        for sender in senders {
            if sender.try_send(msg.clone()).is_ok() {
                delivered += 1;
            }
        }
        delivered
    }

    pub async fn broadcast_all(&self, msg: Message) -> usize {
        let delivered = self.broadcast_all_local(msg.clone()).await;
        if let Some(ref cluster) = self.cluster {
            let encoded = match &msg {
                Message::Text(t) => Some(("ws.broadcast_all", t.clone())),
                Message::Binary(b) => {
                    use base64::Engine as _;
                    Some((
                        "ws.broadcast_all_binary",
                        base64::engine::general_purpose::STANDARD.encode(b),
                    ))
                }
                _ => None,
            };
            if let Some((event, data)) = encoded {
                let channel = "__ws:__all__";
                let bmsg = crate::realtime::broadcast::BroadcastMessage {
                    channel: channel.to_string(),
                    event: event.to_string(),
                    data: serde_json::Value::String(data),
                };
                if let Err(err) = cluster.publish(channel, &bmsg).await {
                    tracing::warn!(error = %err, "Failed to publish WebSocket broadcast_all to cluster");
                }
            }
        }
        delivered
    }

    pub async fn broadcast_all_local(&self, msg: Message) -> usize {
        let senders: Vec<mpsc::Sender<Message>> = {
            let clients = self.clients.read().await;
            clients.values().cloned().collect()
        };

        let mut delivered = 0;
        for sender in senders {
            if sender.try_send(msg.clone()).is_ok() {
                delivered += 1;
            }
        }
        delivered
    }

    pub async fn total_clients(&self) -> usize {
        self.clients.read().await.len()
    }

    pub async fn room_clients(&self, room: &str) -> usize {
        let state = self.rooms.read().await;
        state
            .rooms
            .get(room)
            .map_or(0, std::collections::HashSet::len)
    }

    pub async fn active_rooms(&self) -> Vec<String> {
        let state = self.rooms.read().await;
        state.rooms.keys().cloned().collect()
    }

    /// Drive a connected [`axum::extract::ws::WebSocket`] backed by `tokio-tungstenite`,
    /// forwarding hub broadcasts to the client and passing incoming messages to `on_message`.
    pub async fn serve_axum_socket<F, Fut>(
        &self,
        mut socket: axum::extract::ws::WebSocket,
        client_id: impl Into<String>,
        mut on_message: F,
    ) where
        F: FnMut(String, Message) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let client_id = client_id.into();
        let (tx, mut rx) = mpsc::channel(self.client_buffer_capacity);
        let guard_tx = tx.clone();
        self.connect(&client_id, tx).await;
        let mut guard = DisconnectGuard {
            hub: self.clone(),
            client_id: client_id.clone(),
            tx: guard_tx,
            active: true,
        };

        loop {
            tokio::select! {
                Some(outbound) = rx.recv() => {
                    if socket.send(outbound.into()).await.is_err() {
                        break;
                    }
                }
                incoming = socket.recv() => {
                    match incoming {
                        Some(Ok(axum_msg)) => {
                            let msg: Message = axum_msg.into();
                            if matches!(msg, Message::Close) {
                                break;
                            }
                            on_message(client_id.clone(), msg).await;
                        }
                        Some(Err(_)) | None => break,
                    }
                }
            }
        }

        guard.active = false;
        self.disconnect_if_same(&client_id, &guard.tx).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use axum::http::{HeaderMap, StatusCode};

    #[test]
    fn test_compute_accept_key_rfc_example() {
        let client_key = "dGhlIHNhbXBsZSBub25jZQ==";
        let accept = compute_accept_key(client_key);
        assert_eq!(accept, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn test_validate_handshake_success() {
        let mut headers = HeaderMap::new();
        headers.insert("connection", HeaderValue::from_static("Upgrade"));
        headers.insert("upgrade", HeaderValue::from_static("websocket"));
        headers.insert("sec-websocket-version", HeaderValue::from_static("13"));
        headers.insert(
            "sec-websocket-key",
            HeaderValue::from_static("dGhlIHNhbXBsZSBub25jZQ=="),
        );

        let accept = validate_handshake(&headers).unwrap();
        assert_eq!(accept, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn test_validate_handshake_rejects_missing_headers() {
        let headers = HeaderMap::new();
        let res = validate_handshake(&headers);
        assert_eq!(res.unwrap_err(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn test_encode_and_decode_text_frame() {
        let text = "Hello Syathir Realtime!";
        let msg = Message::Text(text.to_string());
        let encoded = encode_frame(&msg);

        let (decoded, consumed) = decode_frame(&encoded).unwrap().unwrap();
        assert_eq!(consumed, encoded.len());
        assert_eq!(decoded, msg);
    }

    #[test]
    fn test_encode_and_decode_binary_frame() {
        let data = vec![0x00, 0x01, 0x02, 0x03, 0xFF, 0xFE];
        let msg = Message::Binary(data);
        let encoded = encode_frame(&msg);

        let (decoded, consumed) = decode_frame(&encoded).unwrap().unwrap();
        assert_eq!(consumed, encoded.len());
        assert_eq!(decoded, msg);
    }

    #[test]
    fn test_encode_and_decode_ping_pong() {
        let ping = Message::Ping(b"heartbeat".to_vec());
        let encoded = encode_frame(&ping);

        let (decoded, _) = decode_frame(&encoded).unwrap().unwrap();
        assert_eq!(decoded, ping);
    }

    #[tokio::test]
    async fn test_websocket_hub_rooms_and_broadcast() {
        let hub = WebSocketHub::new();

        let (tx1, mut rx1) = mpsc::channel(10);
        let (tx2, mut rx2) = mpsc::channel(10);
        let (tx3, mut rx3) = mpsc::channel(10);

        hub.connect("client_1", tx1).await;
        hub.connect("client_2", tx2).await;
        hub.connect("client_3", tx3).await;

        assert_eq!(hub.total_clients().await, 3);

        hub.join("chat_room", "client_1").await;
        hub.join("chat_room", "client_2").await;

        assert_eq!(hub.room_clients("chat_room").await, 2);

        let count = hub
            .broadcast("chat_room", Message::Text("Welcome to room!".to_string()))
            .await;
        assert_eq!(count, 2);

        assert_eq!(
            rx1.recv().await.unwrap(),
            Message::Text("Welcome to room!".to_string())
        );
        assert_eq!(
            rx2.recv().await.unwrap(),
            Message::Text("Welcome to room!".to_string())
        );
        assert!(rx3.try_recv().is_err());

        let direct_ok = hub
            .send_to("client_3", Message::Text("Direct msg".to_string()))
            .await;
        assert!(direct_ok);
        assert_eq!(
            rx3.recv().await.unwrap(),
            Message::Text("Direct msg".to_string())
        );

        hub.disconnect("client_1").await;
        assert_eq!(hub.total_clients().await, 2);
        assert_eq!(hub.room_clients("chat_room").await, 1);
    }

    #[tokio::test]
    async fn test_ws_decode_and_read_frame_rejects_oversized_payload() {
        let mut header = vec![0x81u8, 127u8];
        let oversized_len: u64 = 100 * 1024 * 1024;
        header.extend_from_slice(&oversized_len.to_be_bytes());

        let decode_err = decode_frame(&header).unwrap_err();
        assert!(matches!(decode_err, WsError::PayloadTooLarge(_)));

        let mut cursor = std::io::Cursor::new(header);
        let read_err = read_frame(&mut cursor).await.unwrap_err();
        assert!(matches!(read_err, WsError::PayloadTooLarge(_)));
    }

    #[tokio::test]
    async fn test_ws_rejects_fragmented_or_oversized_control_frames() {
        let frag_ping = vec![0x09u8, 0x00u8];
        assert!(matches!(
            decode_frame(&frag_ping).unwrap_err(),
            WsError::Protocol(_)
        ));

        let huge_ping = vec![0x89u8, 126u8, 0x00, 126];
        assert!(matches!(
            decode_frame(&huge_ping).unwrap_err(),
            WsError::Protocol(_)
        ));

        let mut cursor = std::io::Cursor::new(huge_ping);
        assert!(matches!(
            read_frame(&mut cursor).await.unwrap_err(),
            WsError::Protocol(_)
        ));
    }

    #[test]
    fn test_validate_origin_rejects_http_downgrade_on_https() {
        let mut headers = HeaderMap::new();
        headers.insert("host", HeaderValue::from_static("app.example.com"));
        headers.insert("origin", HeaderValue::from_static("http://app.example.com"));
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        assert_eq!(
            validate_origin_with_allowlist_and_trust(&headers, &[], true).unwrap_err(),
            StatusCode::FORBIDDEN
        );
        // Untrusted peer cannot spoof X-Forwarded-Proto to alter scheme validation
        assert!(validate_origin_with_allowlist_and_trust(&headers, &[], false).is_ok());

        let mut fwd_headers = HeaderMap::new();
        fwd_headers.insert("host", HeaderValue::from_static("app.example.com"));
        fwd_headers.insert("origin", HeaderValue::from_static("http://app.example.com"));
        fwd_headers.insert(
            "forwarded",
            HeaderValue::from_static("for=1.2.3.4;proto=https"),
        );
        assert_eq!(
            validate_origin_with_allowlist_and_trust(&fwd_headers, &[], true).unwrap_err(),
            StatusCode::FORBIDDEN
        );

        let mut https_ok = HeaderMap::new();
        https_ok.insert("host", HeaderValue::from_static("app.example.com"));
        https_ok.insert(
            "origin",
            HeaderValue::from_static("https://app.example.com"),
        );
        https_ok.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        assert!(validate_origin_with_allowlist(&https_ok, &[]).is_ok());
    }

    #[tokio::test]
    async fn test_ws_disconnect_guard_cleans_up_on_drop_and_preserves_reconnect() {
        let hub = WebSocketHub::new();

        let (tx1, _rx1) = mpsc::channel(16);
        let guard_tx1 = tx1.clone();
        hub.connect("c1", tx1).await;
        hub.join("room-a", "c1").await;

        let guard1 = DisconnectGuard {
            hub: hub.clone(),
            client_id: "c1".to_string(),
            tx: guard_tx1,
            active: true,
        };
        drop(guard1);

        assert_eq!(hub.total_clients().await, 0);
        assert_eq!(hub.room_clients("room-a").await, 0);

        // Stale guard must not evict a newer connection with the same client_id.
        let (tx_old, _rx_old) = mpsc::channel(16);
        let guard_old_tx = tx_old.clone();
        hub.connect("c2", tx_old).await;
        hub.join("room-b", "c2").await;
        let guard_old = DisconnectGuard {
            hub: hub.clone(),
            client_id: "c2".to_string(),
            tx: guard_old_tx,
            active: true,
        };
        let (tx_new, _rx_new) = mpsc::channel(16);
        hub.connect("c2", tx_new).await;
        drop(guard_old);

        assert_eq!(hub.total_clients().await, 1);
        assert_eq!(hub.room_clients("room-b").await, 1);
    }

    #[tokio::test]
    async fn test_ws_disconnect_if_same_only_removes_matching_channel() {
        let hub = WebSocketHub::new();

        let (tx_old, _rx_old) = mpsc::channel(16);
        let old_ref = tx_old.clone();
        hub.connect("c1", tx_old).await;
        hub.join("room-a", "c1").await;

        let (tx_new, mut rx_new) = mpsc::channel(16);
        let new_ref = tx_new.clone();
        hub.connect("c1", tx_new).await;

        // Normal-exit cleanup for the older socket must not evict the newer connection.
        assert!(!hub.disconnect_if_same("c1", &old_ref).await);
        assert_eq!(hub.total_clients().await, 1);
        assert_eq!(hub.room_clients("room-a").await, 1);
        assert!(hub.send_to("c1", Message::Text("still-here".into())).await);
        assert_eq!(
            rx_new.recv().await.unwrap(),
            Message::Text("still-here".into())
        );

        // Matching channel removes the client and cleans up its rooms.
        assert!(hub.disconnect_if_same("c1", &new_ref).await);
        assert_eq!(hub.total_clients().await, 0);
        assert_eq!(hub.room_clients("room-a").await, 0);
    }

    #[tokio::test]
    async fn test_ws_disconnect_guard_under_rooms_contention_preserves_reconnected_rooms() {
        let hub = WebSocketHub::new();

        let (tx_old, _rx_old) = mpsc::channel(16);
        let guard_old = DisconnectGuard {
            hub: hub.clone(),
            client_id: "c-race".to_string(),
            tx: tx_old.clone(),
            active: true,
        };
        hub.connect("c-race", tx_old).await;
        hub.join("room-old", "c-race").await;

        // Hold `rooms` write lock so DisconnectGuard::drop cannot acquire both locks immediately
        // and must fall back to spawning `disconnect_if_same` without mutating `clients`.
        let rooms_lock = hub.rooms.write().await;
        drop(guard_old);

        // New connection arrives and replaces `c-race` while the stale drop task is waiting.
        let (tx_new, mut rx_new) = mpsc::channel(16);
        hub.connect("c-race", tx_new).await;
        drop(rooms_lock);

        // Give the spawned stale cleanup task time to run.
        tokio::task::yield_now().await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;

        hub.join("room-new", "c-race").await;
        assert_eq!(hub.total_clients().await, 1);
        assert_eq!(hub.room_clients("room-new").await, 1);
        assert!(hub.send_to("c-race", Message::Text("alive".into())).await);
        assert_eq!(rx_new.recv().await.unwrap(), Message::Text("alive".into()));
    }
}
