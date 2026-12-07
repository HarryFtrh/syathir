//! Native Realtime WebSocket Channel Protocol for Syathir.
//!
//! Provides JSON channel framing (`subscribe`, `unsubscribe`, `ping`/`pong`,
//! `private-*` / `presence-*` channel authorization, and `client-*` whispers) backed directly by
//! [`BroadcastHub`] and Syathir's native RFC 6455 [`crate::ws`] framing.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

use crate::broadcast::{BroadcastHub, BroadcastMessage};
use crate::ws::{read_frame, write_frame, Message as WsMessage};

/// Incoming JSON command sent by a browser / mobile WebSocket client.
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

/// Outgoing JSON frame sent by the Syathir Realtime server to the client.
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

/// Per-connection realtime session managing dynamic channel subscriptions and client whispers.
pub struct RealtimeSession {
    socket_id: String,
    hub: Arc<BroadcastHub>,
    subscriptions: HashMap<String, tokio::task::JoinHandle<()>>,
    out_tx: mpsc::Sender<RealtimeServerFrame>,
}

impl RealtimeSession {
    /// Create a new realtime session bound to `hub`, returning `(session, outbound_receiver)`.
    pub fn new(hub: Arc<BroadcastHub>) -> (Self, mpsc::Receiver<RealtimeServerFrame>) {
        let (out_tx, out_rx) = mpsc::channel(256);
        let socket_id = format!("{}.{}", uuid::Uuid::new_v4().simple(), std::process::id());
        let session = Self {
            socket_id,
            hub,
            subscriptions: HashMap::new(),
            out_tx,
        };
        (session, out_rx)
    }

    /// Unique socket ID assigned to this connection.
    pub fn socket_id(&self) -> &str {
        &self.socket_id
    }

    /// Initial handshake frame to emit right after WebSocket upgrade succeeds.
    pub fn handshake_frame(&self) -> RealtimeServerFrame {
        RealtimeServerFrame::connection_established(&self.socket_id)
    }

    /// Active subscribed channel count for this connection.
    pub fn subscription_count(&self) -> usize {
        self.subscriptions.len()
    }

    /// Process a single JSON command from the client and return an optional immediate reply frame.
    pub async fn handle_command(&mut self, cmd: RealtimeCommand) -> Option<RealtimeServerFrame> {
        let ev = cmd.event.as_str();
        match ev {
            "syathir:ping" | "pusher:ping" => Some(RealtimeServerFrame::pong()),
            "syathir:subscribe" | "pusher:subscribe" => {
                // Support both top-level `channel`/`auth` and Pusher-style nested `data.channel`/`data.auth`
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
                                    if tx.send(RealtimeServerFrame::from_broadcast(msg)).await.is_err()
                                    {
                                        break;
                                    }
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                            }
                        }
                    });
                    self.subscriptions.insert(channel.clone(), handle);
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
                None
            }
            other if other.starts_with("client-") => {
                // Client whispers are only permitted on subscribed `private-*` / `presence-*` channels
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
    }
}

/// Serve a full bi-directional realtime WebSocket channel session over any upgraded RFC 6455 stream.
pub async fn serve_realtime_ws_stream<S>(stream: S, hub: Arc<BroadcastHub>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut reader, mut writer) = tokio::io::split(stream);
    let (mut session, mut out_rx) = RealtimeSession::new(hub);

    // Send initial connection_established handshake
    if let Ok(text) = serde_json::to_string(&session.handshake_frame()) {
        if write_frame(&mut writer, &WsMessage::Text(text))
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
                    if write_frame(&mut writer, &WsMessage::Text(text)).await.is_err() {
                        break;
                    }
                }
            }
            incoming = read_frame(&mut reader) => {
                match incoming {
                    Ok(Some(WsMessage::Text(txt))) => {
                        if let Ok(cmd) = serde_json::from_str::<RealtimeCommand>(&txt) {
                            if let Some(reply) = session.handle_command(cmd).await {
                                if let Ok(out_txt) = serde_json::to_string(&reply) {
                                    if write_frame(&mut writer, &WsMessage::Text(out_txt)).await.is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    Ok(Some(WsMessage::Ping(p))) => {
                        let _ = write_frame(&mut writer, &WsMessage::Pong(p)).await;
                    }
                    Ok(Some(WsMessage::Close)) | Ok(None) | Err(_) => break,
                    _ => {}
                }
            }
        }
    }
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

        // 1. Handshake & Ping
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

        // 2. Unauthorized private channel is rejected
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

        // 3. Authorized private channel succeeds & receives broadcasts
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

        // 4. Client whisper on subscribed private channel works
        let whisper_res = session
            .handle_command(RealtimeCommand {
                event: "client-typing".into(),
                channel: Some("private-orders.1".into()),
                auth: None,
                data: json!({ "user": "harry" }),
            })
            .await;
        assert!(whisper_res.is_none());
        let whisper_frame = tokio::time::timeout(std::time::Duration::from_secs(1), out_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(whisper_frame.event, "client-typing");

        // 5. Unsubscribe cleanly drops subscription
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
}
