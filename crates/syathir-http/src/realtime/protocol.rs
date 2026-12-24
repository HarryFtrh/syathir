use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

use crate::broadcast::{BroadcastHub, BroadcastMessage};
use crate::ws::{write_frame, Message as WsMessage};

pub const MAX_SUBSCRIPTIONS_PER_SESSION: usize = 64;

pub const MAX_CHANNEL_NAME_LEN: usize = 128;

#[derive(Debug, Clone, Deserialize)]
pub struct RealtimeCommand {
    pub event: String,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub auth: Option<String>,
    #[serde(default)]
    pub data: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RealtimeServerFrame {
    pub event: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RealtimeServerFrame {
    pub fn connection_established(socket_id: &str) -> Self {
        Self {
            event: "syathir:connection_established".into(),
            channel: None,
            data: Some(json!({
                "socket_id": socket_id,
                "activity_timeout": 120,
            })),
        }
    }

    pub fn subscription_succeeded(channel: &str) -> Self {
        Self {
            event: "syathir:subscription_succeeded".into(),
            channel: Some(channel.to_string()),
            data: Some(json!({})),
        }
    }

    pub fn subscription_error(channel: &str, message: &str) -> Self {
        Self {
            event: "syathir:subscription_error".into(),
            channel: Some(channel.to_string()),
            data: Some(json!({ "message": message })),
        }
    }

    pub fn pong() -> Self {
        Self {
            event: "syathir:pong".into(),
            channel: None,
            data: None,
        }
    }

    pub fn from_broadcast(msg: BroadcastMessage) -> Self {
        Self {
            event: msg.event,
            channel: Some(msg.channel),
            data: Some(msg.data),
        }
    }
}

pub struct RealtimeSession {
    socket_id: String,
    hub: Arc<BroadcastHub>,
    presence: Option<Arc<crate::realtime::presence::PresenceTracker>>,
    presence_members: HashMap<String, String>,
    subscriptions: HashMap<String, tokio::task::JoinHandle<()>>,
    out_tx: mpsc::Sender<RealtimeServerFrame>,
}

impl RealtimeSession {
    pub fn new(hub: Arc<BroadcastHub>) -> (Self, mpsc::Receiver<RealtimeServerFrame>) {
        let (out_tx, out_rx) = mpsc::channel(256);
        let socket_id = format!("{}.{}", uuid::Uuid::new_v4().simple(), std::process::id());
        let session = Self {
            socket_id,
            hub,
            presence: None,
            presence_members: HashMap::new(),
            subscriptions: HashMap::new(),
            out_tx,
        };
        (session, out_rx)
    }

    pub fn with_presence(
        mut self,
        tracker: Arc<crate::realtime::presence::PresenceTracker>,
    ) -> Self {
        self.presence = Some(tracker);
        self
    }

    pub fn socket_id(&self) -> &str {
        &self.socket_id
    }

    pub fn handshake_frame(&self) -> RealtimeServerFrame {
        RealtimeServerFrame::connection_established(&self.socket_id)
    }

    pub fn subscription_count(&self) -> usize {
        self.subscriptions.len()
    }

    pub async fn handle_command(&mut self, cmd: RealtimeCommand) -> Option<RealtimeServerFrame> {
        let ev = cmd.event.as_str();
        match ev {
            "syathir:ping" | "pusher:ping" => Some(RealtimeServerFrame::pong()),
            "syathir:subscribe" | "pusher:subscribe" => {
                let channel = cmd
                    .channel
                    .or_else(|| {
                        cmd.data
                            .get("channel")
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                    })
                    .unwrap_or_default();
                let auth = cmd.auth.or_else(|| {
                    cmd.data
                        .get("auth")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                });
                if channel.is_empty() {
                    return Some(RealtimeServerFrame::subscription_error(
                        "",
                        "Missing channel name",
                    ));
                }
                if channel.len() > MAX_CHANNEL_NAME_LEN {
                    return Some(RealtimeServerFrame::subscription_error(
                        "",
                        "Channel name exceeds maximum length",
                    ));
                }
                if !self.subscriptions.contains_key(&channel)
                    && self.subscriptions.len() >= MAX_SUBSCRIPTIONS_PER_SESSION
                {
                    return Some(RealtimeServerFrame::subscription_error(
                        &channel,
                        "Maximum subscriptions per session exceeded",
                    ));
                }
                if !self.hub.can_access(&channel, auth.as_deref()).await {
                    return Some(RealtimeServerFrame::subscription_error(
                        &channel,
                        "Unauthorized",
                    ));
                }
                if !self.subscriptions.contains_key(&channel) {
                    let mut rx = self.hub.subscribe(&channel).await;
                    let tx = self.out_tx.clone();
                    let handle = tokio::spawn(async move {
                        loop {
                            match rx.recv().await {
                                Ok(msg) => {
                                    if tx
                                        .send(RealtimeServerFrame::from_broadcast(msg))
                                        .await
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                    continue
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                            }
                        }
                    });
                    self.subscriptions.insert(channel.clone(), handle);
                }
                if channel.starts_with("presence-") {
                    if let Some(ref tracker) = self.presence {
                        // C-2: Never trust raw client-supplied `user_id` without verifying the
                        // server-issued broadcast HMAC signature over `{socket_id}:{channel}:{channel_data}`.
                        let mut verified_user_id: Option<String> = None;
                        let mut verified_meta = json!({});
                        if let (Some(auth_sig), Some(ch_data_str)) = (
                            auth.as_deref(),
                            cmd.data.get("channel_data").and_then(|v| v.as_str()),
                        ) {
                            if let Some((sig_sock, sig_hex)) = auth_sig.split_once(':') {
                                if sig_sock == self.socket_id {
                                    if let Ok(ring) = syathir_core::DomainKeyRing::resolve(
                                        syathir_core::KeyDomain::Broadcast,
                                        "syathir-dev-broadcast-secret",
                                    ) {
                                        let signing_string = format!(
                                            "{}:{}:{}",
                                            self.socket_id, channel, ch_data_str
                                        );
                                        let expected_valid = ring.all_keys().any(|k| {
                                            use hmac::Mac as _;
                                            if let Ok(mut mac) = <hmac::Hmac<sha2::Sha256> as hmac::KeyInit>::new_from_slice(k) {
                                                mac.update(signing_string.as_bytes());
                                                let expected = hex::encode(mac.finalize().into_bytes());
                                                use subtle::ConstantTimeEq as _;
                                                expected.len() == sig_hex.len()
                                                    && bool::from(expected.as_bytes().ct_eq(sig_hex.as_bytes()))
                                            } else {
                                                false
                                            }
                                        });
                                        if expected_valid {
                                            if let Ok(parsed) =
                                                serde_json::from_str::<serde_json::Value>(
                                                    ch_data_str,
                                                )
                                            {
                                                verified_user_id = parsed
                                                    .get("user_id")
                                                    .and_then(|v| v.as_str())
                                                    .map(str::to_string);
                                                if let Some(info) = parsed.get("user_info") {
                                                    verified_meta = info.clone();
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        let user_id = verified_user_id.unwrap_or_else(|| self.socket_id.clone());
                        // Prevent ghost members on repeated subscribe to the same channel.
                        if let Some(prev_uid) = self.presence_members.get(&channel).cloned() {
                            if prev_uid != user_id {
                                let leave_diff = tracker.leave(&channel, &prev_uid);
                                if !leave_diff.is_empty() {
                                    let _ = self
                                        .hub
                                        .publish(
                                            &channel,
                                            "syathir:presence_diff",
                                            json!(leave_diff),
                                        )
                                        .await;
                                }
                                let diff = tracker.join(&channel, &user_id, verified_meta);
                                if !diff.is_empty() {
                                    let _ = self
                                        .hub
                                        .publish(&channel, "syathir:presence_diff", json!(diff))
                                        .await;
                                }
                                self.presence_members.insert(channel.clone(), user_id);
                            }
                        } else {
                            let diff = tracker.join(&channel, &user_id, verified_meta);
                            if !diff.is_empty() {
                                let _ = self
                                    .hub
                                    .publish(&channel, "syathir:presence_diff", json!(diff))
                                    .await;
                            }
                            self.presence_members.insert(channel.clone(), user_id);
                        }
                        let members = tracker.list(&channel);
                        return Some(RealtimeServerFrame {
                            event: "syathir:subscription_succeeded".to_string(),
                            channel: Some(channel),
                            data: Some(
                                json!({ "presence": { "count": members.len(), "members": members } }),
                            ),
                        });
                    }
                }
                Some(RealtimeServerFrame::subscription_succeeded(&channel))
            }
            "syathir:unsubscribe" | "pusher:unsubscribe" => {
                let channel = cmd
                    .channel
                    .or_else(|| {
                        cmd.data
                            .get("channel")
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                    })
                    .unwrap_or_default();
                if let Some(handle) = self.subscriptions.remove(&channel) {
                    handle.abort();
                }
                if let (Some(ref tracker), Some(uid)) =
                    (&self.presence, self.presence_members.remove(&channel))
                {
                    let diff = tracker.leave(&channel, &uid);
                    if !diff.is_empty() {
                        let _ = self
                            .hub
                            .publish(&channel, "syathir:presence_diff", json!(diff))
                            .await;
                    }
                }
                None
            }
            other if other.starts_with("client-") => {
                let channel = cmd.channel.unwrap_or_default();
                if BroadcastHub::is_protected_channel(&channel)
                    && self.subscriptions.contains_key(&channel)
                {
                    let _ = self.hub.publish(&channel, other, cmd.data).await;
                    None
                } else {
                    Some(RealtimeServerFrame::subscription_error(
                        &channel,
                        "Client events require an authorized private/presence subscription",
                    ))
                }
            }
            _ => None,
        }
    }
}

impl Drop for RealtimeSession {
    fn drop(&mut self) {
        for (_, handle) in self.subscriptions.drain() {
            handle.abort();
        }
        if let Some(ref tracker) = self.presence {
            for (channel, uid) in self.presence_members.drain() {
                let diff = tracker.leave(&channel, &uid);
                if !diff.is_empty() {
                    let hub = self.hub.clone();
                    if let Ok(rt) = tokio::runtime::Handle::try_current() {
                        rt.spawn(async move {
                            let _ = hub
                                .publish(&channel, "syathir:presence_diff", json!(diff))
                                .await;
                        });
                    }
                }
            }
        }
    }
}

/// Drive a [`RealtimeSession`] over a battle-tested [`axum::extract::ws::WebSocket`]
/// (`tokio-tungstenite`), handling RFC 6455 framing, masking, fragmentation, and Ping/Pong natively.
pub async fn serve_realtime_axum_ws(
    mut socket: axum::extract::ws::WebSocket,
    hub: Arc<BroadcastHub>,
) {
    let (mut session, mut out_rx) = RealtimeSession::new(hub);

    if let Ok(text) = serde_json::to_string(&session.handshake_frame()) {
        if socket
            .send(axum::extract::ws::Message::Text(text.into()))
            .await
            .is_err()
        {
            return;
        }
    }

    loop {
        tokio::select! {
            Some(frame) = out_rx.recv() => {
                if let Ok(text) = serde_json::to_string(&frame) {
                    if socket
                        .send(axum::extract::ws::Message::Text(text.into()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(axum::extract::ws::Message::Text(txt))) => {
                        if let Ok(cmd) = serde_json::from_str::<RealtimeCommand>(&txt) {
                            if let Some(reply) = session.handle_command(cmd).await {
                                if let Ok(out_txt) = serde_json::to_string(&reply) {
                                    if socket
                                        .send(axum::extract::ws::Message::Text(out_txt.into()))
                                        .await
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    Some(Ok(axum::extract::ws::Message::Ping(p))) => {
                        let _ = socket.send(axum::extract::ws::Message::Pong(p)).await;
                    }
                    Some(Ok(axum::extract::ws::Message::Close(_))) | Some(Err(_)) | None => break,
                    _ => {}
                }
            }
        }
    }
}

/// Ready-to-mount Axum WebSocket upgrade handler for [`RealtimeSession`] with built-in
/// CSWSH origin validation and [`crate::realtime::ws::max_ws_frame_bytes`] enforcement.
pub async fn realtime_ws_upgrade(
    ws: axum::extract::ws::WebSocketUpgrade,
    headers: axum::http::HeaderMap,
    axum::Extension(hub): axum::Extension<Arc<BroadcastHub>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if let Err(status) = crate::realtime::ws::validate_origin_with_allowlist(&headers, &[]) {
        return status.into_response();
    }
    let max_bytes = crate::realtime::ws::max_ws_frame_bytes();
    ws.max_message_size(max_bytes)
        .max_frame_size(max_bytes)
        .on_upgrade(move |socket| serve_realtime_axum_ws(socket, hub))
        .into_response()
}

pub async fn serve_realtime_ws_stream<S>(stream: S, hub: Arc<BroadcastHub>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut reader, mut writer) = tokio::io::split(stream);
    let (mut session, mut out_rx) = RealtimeSession::new(hub);
    let mut assembler = crate::realtime::ws::MessageAssembler::new();

    if let Ok(text) = serde_json::to_string(&session.handshake_frame()) {
        if write_frame(&mut writer, &WsMessage::Text(text))
            .await
            .is_err()
        {
            return;
        }
    }

    let (ws_tx, mut ws_rx) = mpsc::channel::<WsMessage>(256);

    let writer_task = tokio::spawn(async move {
        loop {
            let msg = tokio::select! {
                biased;
                maybe_ws = ws_rx.recv() => match maybe_ws {
                    Some(m) => m,
                    None => break,
                },
                maybe_frame = out_rx.recv() => match maybe_frame {
                    Some(frame) => match serde_json::to_string(&frame) {
                        Ok(text) => WsMessage::Text(text),
                        Err(_) => continue,
                    },
                    None => break,
                },
            };
            if write_frame(&mut writer, &msg).await.is_err() {
                break;
            }
        }
    });

    while let Ok(Some(msg)) =
        crate::realtime::ws::read_client_message(&mut reader, &mut assembler).await
    {
        match msg {
            WsMessage::Text(txt) => {
                if let Ok(cmd) = serde_json::from_str::<RealtimeCommand>(&txt) {
                    if let Some(reply) = session.handle_command(cmd).await {
                        if let Ok(out_txt) = serde_json::to_string(&reply) {
                            if ws_tx.send(WsMessage::Text(out_txt)).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            }
            WsMessage::Ping(p) => {
                if ws_tx.send(WsMessage::Pong(p)).await.is_err() {
                    break;
                }
            }
            WsMessage::Close => break,
            _ => {}
        }
    }

    drop(ws_tx);
    drop(session);
    let _ = writer_task.await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn realtime_session_handles_subscribe_auth_broadcast_whisper_and_ping() {
        let hub = Arc::new(BroadcastHub::new().with_authorizer(
            crate::broadcast::CallbackChannelAuthorizer(|ch: &str, tok: Option<&str>| {
                ch == "private-orders.1" && tok == Some("valid-jwt")
            }),
        ));
        let (mut session, mut out_rx) = RealtimeSession::new(hub.clone());

        let hs = session.handshake_frame();
        assert_eq!(hs.event, "syathir:connection_established");
        let pong = session
            .handle_command(RealtimeCommand {
                event: "pusher:ping".into(),
                channel: None,
                auth: None,
                data: Value::Null,
            })
            .await
            .unwrap();
        assert_eq!(pong.event, "syathir:pong");

        let err = session
            .handle_command(RealtimeCommand {
                event: "pusher:subscribe".into(),
                channel: None,
                auth: None,
                data: json!({ "channel": "private-orders.1", "auth": "wrong" }),
            })
            .await
            .unwrap();
        assert_eq!(err.event, "syathir:subscription_error");
        assert_eq!(session.subscription_count(), 0);

        let ok = session
            .handle_command(RealtimeCommand {
                event: "syathir:subscribe".into(),
                channel: Some("private-orders.1".into()),
                auth: Some("valid-jwt".into()),
                data: Value::Null,
            })
            .await
            .unwrap();
        assert_eq!(ok.event, "syathir:subscription_succeeded");
        assert_eq!(session.subscription_count(), 1);

        hub.publish("private-orders.1", "order.paid", json!({ "id": 99 }))
            .await;
        let received = tokio::time::timeout(std::time::Duration::from_secs(1), out_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(received.event, "order.paid");
        assert_eq!(received.channel.as_deref(), Some("private-orders.1"));
        assert_eq!(received.data.unwrap()["id"], 99);

        let whisper_res = session
            .handle_command(RealtimeCommand {
                event: "client-typing".into(),
                channel: Some("private-orders.1".into()),
                auth: None,
                data: json!({ "user": "alice" }),
            })
            .await;
        assert!(whisper_res.is_none());
        let whisper_frame = tokio::time::timeout(std::time::Duration::from_secs(1), out_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(whisper_frame.event, "client-typing");

        session
            .handle_command(RealtimeCommand {
                event: "syathir:unsubscribe".into(),
                channel: Some("private-orders.1".into()),
                auth: None,
                data: Value::Null,
            })
            .await;
        assert_eq!(session.subscription_count(), 0);
    }

    #[tokio::test]
    async fn realtime_session_enforces_subscription_and_channel_name_limits() {
        let hub = Arc::new(BroadcastHub::new());
        let (mut session, _out_rx) = RealtimeSession::new(hub);

        let long_name = "a".repeat(MAX_CHANNEL_NAME_LEN + 1);
        let err = session
            .handle_command(RealtimeCommand {
                event: "syathir:subscribe".into(),
                channel: Some(long_name),
                auth: None,
                data: Value::Null,
            })
            .await
            .unwrap();
        assert_eq!(err.event, "syathir:subscription_error");
        assert_eq!(session.subscription_count(), 0);

        for i in 0..MAX_SUBSCRIPTIONS_PER_SESSION {
            let ok = session
                .handle_command(RealtimeCommand {
                    event: "syathir:subscribe".into(),
                    channel: Some(format!("public-room-{i}")),
                    auth: None,
                    data: Value::Null,
                })
                .await
                .unwrap();
            assert_eq!(ok.event, "syathir:subscription_succeeded");
        }
        assert_eq!(session.subscription_count(), MAX_SUBSCRIPTIONS_PER_SESSION);

        let dup = session
            .handle_command(RealtimeCommand {
                event: "syathir:subscribe".into(),
                channel: Some("public-room-0".into()),
                auth: None,
                data: Value::Null,
            })
            .await
            .unwrap();
        assert_eq!(dup.event, "syathir:subscription_succeeded");

        let over = session
            .handle_command(RealtimeCommand {
                event: "syathir:subscribe".into(),
                channel: Some("public-room-overflow".into()),
                auth: None,
                data: Value::Null,
            })
            .await
            .unwrap();
        assert_eq!(over.event, "syathir:subscription_error");
        assert_eq!(session.subscription_count(), MAX_SUBSCRIPTIONS_PER_SESSION);
    }

    #[tokio::test]
    async fn test_realtime_session_presence_join_and_leave() {
        let hub = Arc::new(BroadcastHub::new().with_authorizer(
            crate::broadcast::CallbackChannelAuthorizer(|_ch: &str, tok: Option<&str>| {
                tok == Some("valid")
            }),
        ));
        let presence = Arc::new(crate::realtime::presence::PresenceTracker::new());
        let (session, _rx) = RealtimeSession::new(hub.clone());
        let mut session = session.with_presence(presence.clone());

        let sub = session
            .handle_command(RealtimeCommand {
                event: "syathir:subscribe".into(),
                channel: Some("presence-lobby".into()),
                auth: Some("valid".into()),
                data: json!({ "user_id": "u-42", "user_info": { "name": "Alice" } }),
            })
            .await
            .unwrap();
        assert_eq!(sub.event, "syathir:subscription_succeeded");
        assert_eq!(sub.data.unwrap()["presence"]["count"], 1);
        assert_eq!(presence.list("presence-lobby").len(), 1);

        session
            .handle_command(RealtimeCommand {
                event: "syathir:unsubscribe".into(),
                channel: Some("presence-lobby".into()),
                auth: None,
                data: Value::Null,
            })
            .await;
        assert!(presence.list("presence-lobby").is_empty());
    }

    fn encode_masked_client_text_frame(payload: &str) -> Vec<u8> {
        let bytes = payload.as_bytes();
        let mask = [0x37u8, 0xfa, 0x21, 0x3d];
        let mut frame = Vec::with_capacity(6 + bytes.len());
        frame.push(0x81); // FIN + Text opcode
        assert!(bytes.len() < 126);
        frame.push(0x80 | (bytes.len() as u8)); // MASK bit + len
        frame.extend_from_slice(&mask);
        for (i, &b) in bytes.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }
        frame
    }

    #[tokio::test]
    async fn serve_realtime_ws_stream_preserves_split_client_frame_during_concurrent_broadcasts() {
        use tokio::io::AsyncWriteExt;

        let hub = Arc::new(BroadcastHub::new());
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(serve_realtime_ws_stream(server_io, hub.clone()));

        let (mut client_read, mut client_write) = tokio::io::split(client_io);

        // 1. Read handshake frame
        let hs = crate::realtime::ws::read_frame(&mut client_read)
            .await
            .unwrap()
            .unwrap();
        let WsMessage::Text(hs_txt) = hs else {
            panic!("expected handshake text frame");
        };
        let hs_frame: RealtimeServerFrame = serde_json::from_str(&hs_txt).unwrap();
        assert_eq!(hs_frame.event, "syathir:connection_established");

        // 2. Subscribe to a public channel
        let sub_cmd = r#"{"event":"syathir:subscribe","channel":"public-chat"}"#;
        client_write
            .write_all(&encode_masked_client_text_frame(sub_cmd))
            .await
            .unwrap();
        client_write.flush().await.unwrap();

        let sub_reply = crate::realtime::ws::read_frame(&mut client_read)
            .await
            .unwrap()
            .unwrap();
        let WsMessage::Text(sub_txt) = sub_reply else {
            panic!("expected subscribe reply text frame");
        };
        let sub_frame: RealtimeServerFrame = serde_json::from_str(&sub_txt).unwrap();
        assert_eq!(sub_frame.event, "syathir:subscription_succeeded");

        // 3. Send only the first half of a client ping frame
        let ping_frame_bytes = encode_masked_client_text_frame(r#"{"event":"pusher:ping"}"#);
        let split_at = 7; // header (6 bytes) + 1 byte of payload
        client_write
            .write_all(&ping_frame_bytes[..split_at])
            .await
            .unwrap();
        client_write.flush().await.unwrap();

        // Give the server reader task a moment to block mid-frame
        tokio::task::yield_now().await;

        // 4. Publish concurrent outbound broadcasts while the client frame is half-sent
        for i in 0..3 {
            hub.publish("public-chat", "chat.msg", json!({ "seq": i }))
                .await;
        }
        for i in 0..3 {
            let bc = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                crate::realtime::ws::read_frame(&mut client_read),
            )
            .await
            .unwrap()
            .unwrap()
            .unwrap();
            let WsMessage::Text(bc_txt) = bc else {
                panic!("expected broadcast text frame");
            };
            let bc_frame: RealtimeServerFrame = serde_json::from_str(&bc_txt).unwrap();
            assert_eq!(bc_frame.event, "chat.msg");
            assert_eq!(bc_frame.data.unwrap()["seq"], i);
        }

        // 5. Send the remaining bytes of the split client ping frame
        client_write
            .write_all(&ping_frame_bytes[split_at..])
            .await
            .unwrap();
        client_write.flush().await.unwrap();

        // 6. Server must decode the split frame cleanly and reply with syathir:pong
        let pong = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            crate::realtime::ws::read_frame(&mut client_read),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();
        let WsMessage::Text(pong_txt) = pong else {
            panic!("expected pong text frame");
        };
        let pong_frame: RealtimeServerFrame = serde_json::from_str(&pong_txt).unwrap();
        assert_eq!(pong_frame.event, "syathir:pong");

        drop(client_write);
        drop(client_read);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), server_task)
            .await
            .unwrap();
    }
}
