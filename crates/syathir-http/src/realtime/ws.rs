//! Bi-directional WebSocket communication channel and multi-room hub.
//!
//! Provides RFC 6455 compliant framing, handshake validation, direct messaging,
//! and multi-room broadcast capabilities (`WebSocketHub`) for interactive realtime features
//! (chat rooms, live collaboration, multiplayer, realtime dashboards).

use std::collections::HashMap;
use std::sync::Arc;

use axum::http::{HeaderMap, StatusCode};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha1::Digest;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, RwLock};

/// WebSocket GUID defined in RFC 6455 §1.3
pub const WEBSOCKET_GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// Maximum allowed WebSocket frame payload size (default: 16 MiB) to prevent OOM DoS attacks.
pub const DEFAULT_MAX_WS_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// WebSocket message variants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Message {
    /// UTF-8 encoded text message.
    Text(String),
    /// Raw binary data message.
    Binary(Vec<u8>),
    /// Ping frame with optional application payload.
    Ping(Vec<u8>),
    /// Pong frame replying to a ping frame.
    Pong(Vec<u8>),
    /// Close connection control frame.
    Close,
}

/// Errors occurring during WebSocket frame parsing and transport.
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

/// Compute the Sec-WebSocket-Accept handshake header response per RFC 6455 §4.2.2.
pub fn compute_accept_key(sec_websocket_key: &str) -> String {
    let mut hasher = sha1::Sha1::new();
    hasher.update(sec_websocket_key.trim().as_bytes());
    hasher.update(WEBSOCKET_GUID);
    STANDARD.encode(hasher.finalize())
}

/// Validate HTTP upgrade request headers for WebSocket compatibility.
pub fn validate_handshake(headers: &HeaderMap) -> Result<String, StatusCode> {
    validate_handshake_with_origins(headers, &[])
}

/// Validate HTTP upgrade request headers for WebSocket compatibility and origin whitelist.
/// If `allowed_origins` is non-empty, the `Origin` header must match one of the allowed origins
/// or wildcard (`"*"`) to prevent Cross-Site WebSocket Hijacking (CSWSH, RFC 6455 §1.3).
pub fn validate_handshake_with_origins(
    headers: &HeaderMap,
    allowed_origins: &[String],
) -> Result<String, StatusCode> {
    if !allowed_origins.is_empty() && !allowed_origins.iter().any(|allowed| allowed == "*") {
        let origin = headers
            .get("origin")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                tracing::warn!("Rejected WebSocket handshake: missing Origin header");
                StatusCode::FORBIDDEN
            })?;
        let matched = allowed_origins
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(origin.trim()));
        if !matched {
            tracing::warn!(origin = %origin, "Rejected WebSocket handshake: origin not in allowed list");
            return Err(StatusCode::FORBIDDEN);
        }
    }

    let connection = headers
        .get("connection")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_ascii_lowercase())
        .ok_or(StatusCode::BAD_REQUEST)?;

    if !connection.contains("upgrade") {
        return Err(StatusCode::BAD_REQUEST);
    }

    let upgrade = headers
        .get("upgrade")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_ascii_lowercase())
        .ok_or(StatusCode::BAD_REQUEST)?;

    if upgrade != "websocket" {
        return Err(StatusCode::BAD_REQUEST);
    }

    let version = headers
        .get("sec-websocket-version")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();

    if version != "13" {
        return Err(StatusCode::UPGRADE_REQUIRED);
    }

    let key = headers
        .get("sec-websocket-key")
        .and_then(|v| v.to_str().ok())
        .ok_or(StatusCode::BAD_REQUEST)?;

    Ok(compute_accept_key(key))
}

/// Encode a WebSocket message into an unmasked RFC 6455 frame (server -> client).
pub fn encode_frame(msg: &Message) -> Vec<u8> {
    let (opcode, payload) = match msg {
        Message::Text(text) => (0x1u8, text.as_bytes()),
        Message::Binary(bin) => (0x2u8, bin.as_slice()),
        Message::Close => (0x8u8, &[][..]),
        Message::Ping(payload) => (0x9u8, payload.as_slice()),
        Message::Pong(payload) => (0xAu8, payload.as_slice()),
    };

    let mut frame = Vec::with_capacity(10 + payload.len());
    // FIN (0x80) | opcode
    frame.push(0x80 | opcode);

    let len = payload.len();
    if len <= 125 {
        frame.push(len as u8);
    } else if len <= 65535 {
        frame.push(126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }

    frame.extend_from_slice(payload);
    frame
}

/// Decode an RFC 6455 frame from a byte buffer.
///
/// Returns `Ok(Some((Message, bytes_consumed)))` if a complete frame was parsed,
/// `Ok(None)` if more bytes are needed, or `Err(WsError)` on protocol violations.
pub fn decode_frame(buf: &[u8]) -> Result<Option<(Message, usize)>, WsError> {
    if buf.len() < 2 {
        return Ok(None);
    }

    let b0 = buf[0];
    let b1 = buf[1];

    // RFC 6455 §5.2: RSV1, RSV2, and RSV3 bits MUST be 0 unless an extension is negotiated
    if (b0 & 0x70) != 0 {
        return Err(WsError::Protocol(
            "RFC 6455 protocol error: RSV bits must be 0 when no extension is negotiated",
        ));
    }

    let fin = (b0 & 0x80) != 0;
    let opcode = b0 & 0x0F;
    let masked = (b1 & 0x80) != 0;
    let base_len = (b1 & 0x7F) as usize;

    // RFC 6455 §5.5: Control frames (opcodes 0x8..=0xF) MUST NOT be fragmented and MUST have payload <= 125 bytes
    if opcode >= 0x8 && (!fin || base_len > 125) {
        return Err(WsError::Protocol(
            "RFC 6455 control frame must not be fragmented and payload must not exceed 125 bytes",
        ));
    }

    let mut header_size = 2usize;
    let payload_len: usize = if base_len <= 125 {
        base_len
    } else if base_len == 126 {
        if buf.len() < 4 {
            return Ok(None);
        }
        header_size += 2;
        u16::from_be_bytes([buf[2], buf[3]]) as usize
    } else {
        if buf.len() < 10 {
            return Ok(None);
        }
        header_size += 8;
        let len_u64 = u64::from_be_bytes([
            buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8], buf[9],
        ]);
        usize::try_from(len_u64).map_err(|_| WsError::PayloadTooLarge(usize::MAX))?
    };

    if payload_len > DEFAULT_MAX_WS_FRAME_BYTES {
        return Err(WsError::PayloadTooLarge(payload_len));
    }

    let mask_size = if masked { 4usize } else { 0usize };
    let total_size = header_size
        .checked_add(mask_size)
        .and_then(|s| s.checked_add(payload_len))
        .ok_or(WsError::PayloadTooLarge(payload_len))?;

    if buf.len() < total_size {
        return Ok(None);
    }

    let mask_bytes = if masked {
        Some(&buf[header_size..header_size + 4])
    } else {
        None
    };

    let raw_payload = &buf[header_size + mask_size..total_size];
    let mut payload = raw_payload.to_vec();

    if let Some(mask) = mask_bytes {
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[i % 4];
        }
    }

    let message = match opcode {
        0x0 => Message::Binary(payload),
        0x1 => Message::Text(String::from_utf8(payload)?),
        0x2 => Message::Binary(payload),
        0x8 => Message::Close,
        0x9 => Message::Ping(payload),
        0xA => Message::Pong(payload),
        other => return Err(WsError::UnsupportedOpcode(other)),
    };

    Ok(Some((message, total_size)))
}

/// Decode a frame specifically received from a WebSocket client, enforcing RFC 6455 §5.1 masking.
pub fn decode_client_frame(buf: &[u8]) -> Result<Option<(Message, usize)>, WsError> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let masked = (buf[1] & 0x80) != 0;
    if !masked {
        return Err(WsError::Protocol(
            "RFC 6455 §5.1 protocol error: client frames must be masked",
        ));
    }
    decode_frame(buf)
}

/// Read a single RFC 6455 frame asynchronously from any AsyncRead stream.
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Option<Message>, WsError> {
    let mut header = [0u8; 2];
    match reader.read_exact(&mut header).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(WsError::Io(e)),
    }

    // RFC 6455 §5.2: RSV1, RSV2, and RSV3 bits MUST be 0 unless an extension is negotiated
    if (header[0] & 0x70) != 0 {
        return Err(WsError::Protocol(
            "RFC 6455 protocol error: RSV bits must be 0 when no extension is negotiated",
        ));
    }

    let fin = (header[0] & 0x80) != 0;
    let opcode = header[0] & 0x0F;
    let masked = (header[1] & 0x80) != 0;
    let base_len = (header[1] & 0x7F) as usize;

    // RFC 6455 §5.5: Control frames (opcodes 0x8..=0xF) MUST NOT be fragmented and MUST have payload <= 125 bytes
    if opcode >= 0x8 && (!fin || base_len > 125) {
        return Err(WsError::Protocol(
            "RFC 6455 control frame must not be fragmented and payload must not exceed 125 bytes",
        ));
    }

    let payload_len: usize = if base_len <= 125 {
        base_len
    } else if base_len == 126 {
        let mut len_bytes = [0u8; 2];
        reader.read_exact(&mut len_bytes).await?;
        u16::from_be_bytes(len_bytes) as usize
    } else {
        let mut len_bytes = [0u8; 8];
        reader.read_exact(&mut len_bytes).await?;
        let len_u64 = u64::from_be_bytes(len_bytes);
        usize::try_from(len_u64).map_err(|_| WsError::PayloadTooLarge(usize::MAX))?
    };

    if payload_len > DEFAULT_MAX_WS_FRAME_BYTES {
        return Err(WsError::PayloadTooLarge(payload_len));
    }

    let mask = if masked {
        let mut m = [0u8; 4];
        reader.read_exact(&mut m).await?;
        Some(m)
    } else {
        None
    };

    let mut payload = Vec::with_capacity(payload_len.min(64 * 1024));
    (&mut *reader)
        .take(payload_len as u64)
        .read_to_end(&mut payload)
        .await?;
    if payload.len() != payload_len {
        return Err(WsError::Io(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "incomplete WebSocket frame payload",
        )));
    }

    if let Some(m) = mask {
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= m[i % 4];
        }
    }

    let message = match opcode {
        0x0 => Message::Binary(payload),
        0x1 => Message::Text(String::from_utf8(payload)?),
        0x2 => Message::Binary(payload),
        0x8 => Message::Close,
        0x9 => Message::Ping(payload),
        0xA => Message::Pong(payload),
        other => return Err(WsError::UnsupportedOpcode(other)),
    };

    Ok(Some(message))
}

/// Helper for accumulating fragmented WebSocket frames into complete messages (RFC 6455 §5.4).
#[derive(Debug, Default)]
pub struct MessageAssembler {
    initial_opcode: Option<u8>,
    buffer: Vec<u8>,
}

impl MessageAssembler {
    /// Create a fresh empty message assembler.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a frame into the assembler. Returns `Ok(Some(Message))` when a message is complete,
    /// `Ok(None)` if more fragments are expected, or `Err(WsError)` on protocol error.
    pub fn feed(&mut self, fin: bool, opcode: u8, payload: Vec<u8>) -> Result<Option<Message>, WsError> {
        match opcode {
            // Control frames can interleave during fragmented message transmission (RFC 6455 §5.5)
            0x8 => Ok(Some(Message::Close)),
            0x9 => Ok(Some(Message::Ping(payload))),
            0xA => Ok(Some(Message::Pong(payload))),
            0x1 | 0x2 => {
                if self.initial_opcode.is_some() {
                    return Err(WsError::Protocol(
                        "Received new data frame before previous fragmented message completed",
                    ));
                }
                if fin {
                    if opcode == 0x1 {
                        Ok(Some(Message::Text(String::from_utf8(payload)?)))
                    } else {
                        Ok(Some(Message::Binary(payload)))
                    }
                } else {
                    self.initial_opcode = Some(opcode);
                    self.buffer = payload;
                    Ok(None)
                }
            }
            0x0 => {
                let initial_op = self.initial_opcode.ok_or(WsError::Protocol(
                    "Unexpected continuation frame without initial fragment",
                ))?;
                self.buffer.extend_from_slice(&payload);
                if self.buffer.len() > DEFAULT_MAX_WS_FRAME_BYTES {
                    return Err(WsError::PayloadTooLarge(self.buffer.len()));
                }
                if fin {
                    let full = std::mem::take(&mut self.buffer);
                    self.initial_opcode = None;
                    if initial_op == 0x1 {
                        Ok(Some(Message::Text(String::from_utf8(full)?)))
                    } else {
                        Ok(Some(Message::Binary(full)))
                    }
                } else {
                    Ok(None)
                }
            }
            other => Err(WsError::UnsupportedOpcode(other)),
        }
    }
}

/// Write a single RFC 6455 unmasked frame asynchronously to an AsyncWrite stream.
pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    msg: &Message,
) -> Result<(), WsError> {
    let bytes = encode_frame(msg);
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

/// Central bi-directional WebSocket hub managing client channels and room subscriptions.
#[derive(Clone, Default)]
pub struct WebSocketHub {
    // client_id -> channel sender
    clients: Arc<RwLock<HashMap<String, mpsc::Sender<Message>>>>,
    // room_name -> set of client_ids
    rooms: Arc<RwLock<HashMap<String, Vec<String>>>>,
}

impl WebSocketHub {
    /// Create a new empty WebSocket hub.
    pub fn new() -> Self {
        Self {
            clients: Arc::new(RwLock::new(HashMap::new())),
            rooms: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Register a new connected client.
    pub async fn connect(&self, client_id: &str, sender: mpsc::Sender<Message>) {
        let mut clients = self.clients.write().await;
        clients.insert(client_id.to_string(), sender);
    }

    /// Disconnect a client, removing them from all registered rooms.
    pub async fn disconnect(&self, client_id: &str) {
        let mut clients = self.clients.write().await;
        clients.remove(client_id);

        let mut rooms = self.rooms.write().await;
        for members in rooms.values_mut() {
            members.retain(|id| id != client_id);
        }
        rooms.retain(|_, members| !members.is_empty());
    }

    /// Join a client into a named room/topic.
    pub async fn join(&self, room: &str, client_id: &str) {
        let mut rooms = self.rooms.write().await;
        let members = rooms.entry(room.to_string()).or_default();
        if !members.contains(&client_id.to_string()) {
            members.push(client_id.to_string());
        }
    }

    /// Remove a client from a named room/topic.
    pub async fn leave(&self, room: &str, client_id: &str) {
        let mut rooms = self.rooms.write().await;
        if let Some(members) = rooms.get_mut(room) {
            members.retain(|id| id != client_id);
        }
        rooms.retain(|_, members| !members.is_empty());
    }

    /// Send a message directly to a specific client.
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

    /// Broadcast a message to all members of a specific room.
    pub async fn broadcast(&self, room: &str, msg: Message) -> usize {
        let senders: Vec<mpsc::Sender<Message>> = {
            let rooms = self.rooms.read().await;
            let Some(members) = rooms.get(room) else {
                return 0;
            };
            let clients = self.clients.read().await;
            members
                .iter()
                .filter_map(|member_id| clients.get(member_id).cloned())
                .collect()
        };

        let mut delivered = 0;
        for sender in senders {
            // Non-blocking try_send prevents a slow/stalled client from head-of-line blocking others.
            if sender.try_send(msg.clone()).is_ok() {
                delivered += 1;
            }
        }
        delivered
    }

    /// Broadcast a message to all connected clients across all rooms.
    pub async fn broadcast_all(&self, msg: Message) -> usize {
        let senders: Vec<mpsc::Sender<Message>> = {
            let clients = self.clients.read().await;
            clients.values().cloned().collect()
        };

        let mut delivered = 0;
        for sender in senders {
            // Non-blocking try_send prevents a slow/stalled client from head-of-line blocking others.
            if sender.try_send(msg.clone()).is_ok() {
                delivered += 1;
            }
        }
        delivered
    }

    /// Total number of active client connections.
    pub async fn total_clients(&self) -> usize {
        self.clients.read().await.len()
    }

    /// Number of active clients in a specific room.
    pub async fn room_clients(&self, room: &str) -> usize {
        let rooms = self.rooms.read().await;
        rooms.get(room).map(|m| m.len()).unwrap_or(0)
    }

    /// List all currently active rooms.
    pub async fn active_rooms(&self) -> Vec<String> {
        let rooms = self.rooms.read().await;
        rooms.keys().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn test_compute_accept_key_rfc_example() {
        // Test vector from RFC 6455 Section 1.3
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

        // Broadcast to room
        let count = hub
            .broadcast(
                "chat_room",
                Message::Text("Welcome to room!".to_string()),
            )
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
        assert!(rx3.try_recv().is_err()); // client_3 not in room

        // Direct send
        let direct_ok = hub
            .send_to("client_3", Message::Text("Direct msg".to_string()))
            .await;
        assert!(direct_ok);
        assert_eq!(
            rx3.recv().await.unwrap(),
            Message::Text("Direct msg".to_string())
        );

        // Disconnect
        hub.disconnect("client_1").await;
        assert_eq!(hub.total_clients().await, 2);
        assert_eq!(hub.room_clients("chat_room").await, 1);
    }

    #[tokio::test]
    async fn test_ws_decode_and_read_frame_rejects_oversized_payload() {
        // Craft a 10-byte header claiming a 100 MiB payload (> 16 MiB limit)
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
        // Fragmented Ping (FIN=0, opcode=0x9)
        let frag_ping = vec![0x09u8, 0x00u8];
        assert!(matches!(
            decode_frame(&frag_ping).unwrap_err(),
            WsError::Protocol(_)
        ));

        // Ping with 126-byte payload indicator (RFC 6455 forbids > 125 bytes on control frames)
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
}
