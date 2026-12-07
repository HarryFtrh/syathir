//! Real-time transport & pub/sub primitives: BroadcastHub, SSE, WebSocket, and channel protocol.

pub mod broadcast;
pub mod presence;
pub mod protocol;
pub mod sse;
pub mod ws;

#[cfg(feature = "redis")]
pub use broadcast::RedisBroadcastClusterDriver;
pub use broadcast::{BroadcastClusterDriver, BroadcastHub, BroadcastMessage, ClusterEnvelope};
pub use presence::{PresenceDiff, PresenceMember, PresenceTracker};
pub use protocol::{
    serve_realtime_ws_stream, RealtimeCommand, RealtimeServerFrame, RealtimeSession,
};
pub use sse::{sse, LastEventId, SseEvent, SseStream, HEADER_LAST_EVENT_ID};
pub use ws::{
    compute_accept_key, decode_client_frame, decode_frame, encode_frame, read_frame,
    validate_handshake, validate_handshake_with_origins, write_frame, Message as WsMessage,
    MessageAssembler, WebSocketHub, WsError,
};
