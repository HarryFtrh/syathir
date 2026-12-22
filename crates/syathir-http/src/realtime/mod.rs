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
    realtime_ws_upgrade, serve_realtime_axum_ws, serve_realtime_ws_stream, RealtimeCommand,
    RealtimeServerFrame, RealtimeSession,
};
pub use sse::{
    sse, sse_with_replay, LastEventId, SseEvent, SseReplayBuffer, SseStream, HEADER_LAST_EVENT_ID,
};
pub use ws::{
    compute_accept_key, decode_client_frame, decode_frame, encode_frame, read_frame,
    validate_handshake, validate_handshake_with_origins, validate_origin_with_allowlist,
    write_frame, Message as WsMessage, MessageAssembler, WebSocketHub, WsError,
};

#[cfg(feature = "redis")]
pub(crate) fn spawn_redis_pubsub_loop<F, Fut>(
    label: &'static str,
    redis_url: String,
    pattern: String,
    mut on_payload: F,
) -> tokio::task::JoinHandle<()>
where
    F: FnMut(String) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send,
{
    use futures_util::StreamExt;
    tokio::spawn(async move {
        let mut backoff_ms = 250u64;
        loop {
            match redis::Client::open(redis_url.as_str()) {
                Ok(client) => match client.get_async_pubsub().await {
                    Ok(mut pubsub) => {
                        if let Err(e) = pubsub.psubscribe(&pattern).await {
                            tracing::warn!(error = %e, "{label} PSUBSCRIBE failed");
                        } else {
                            backoff_ms = 250;
                            let mut stream = pubsub.on_message();
                            while let Some(msg) = stream.next().await {
                                if let Ok(payload) = msg.get_payload::<String>() {
                                    on_payload(payload).await;
                                }
                            }
                        }
                    }
                    Err(e) => tracing::warn!(error = %e, "{label} pubsub connect failed"),
                },
                Err(e) => {
                    tracing::error!(error = %e, "Invalid {label} Redis URL");
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
            backoff_ms = (backoff_ms * 2).min(10_000);
        }
    })
}
