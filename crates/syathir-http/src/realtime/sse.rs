use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{Stream, StreamExt};
use serde::Serialize;

pub const HEADER_LAST_EVENT_ID: &str = "last-event-id";

/// `LastEventId` type for sse.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LastEventId(pub Option<String>);

impl<S> FromRequestParts<S> for LastEventId
where
    S: Send + Sync,
{
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let last_id = parts
            .headers
            .get(HEADER_LAST_EVENT_ID)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Ok(Self(last_id))
    }
}

fn sanitize_sse_field(value: &str) -> String {
    value
        .chars()
        .filter(|&c| c != '\r' && c != '\n' && c != '\0')
        .collect()
}

fn format_sse_item<E: std::error::Error>(item: Result<SseEvent, E>) -> Result<String, Infallible> {
    match item {
        Ok(event) => Ok(event.to_wire_format()),
        Err(e) => {
            let err_event = if syathir_core::is_production_like() {
                tracing::error!(error = %e, "SSE stream error");
                SseEvent::comment("error: stream error")
            } else {
                SseEvent::comment(format!("error: {e}"))
            };
            Ok(err_event.to_wire_format())
        }
    }
}

/// Event or record entry `SseEvent` for sse.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SseEvent {
    data: String,
    event: Option<String>,
    id: Option<String>,
    retry: Option<u64>,
    comment: Option<String>,
}

impl SseEvent {
    pub fn new(data: impl Into<String>) -> Self {
        Self {
            data: data.into(),
            event: None,
            id: None,
            retry: None,
            comment: None,
        }
    }

    pub fn json<T: Serialize>(value: &T) -> Result<Self, serde_json::Error> {
        let serialized = serde_json::to_string(value)?;
        Ok(Self::new(serialized))
    }

    pub fn comment(text: impl Into<String>) -> Self {
        Self {
            data: String::new(),
            event: None,
            id: None,
            retry: None,
            comment: Some(text.into()),
        }
    }

    pub fn event(mut self, event_type: impl Into<String>) -> Self {
        self.event = Some(event_type.into());
        self
    }

    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn retry(mut self, retry_ms: u64) -> Self {
        self.retry = Some(retry_ms);
        self
    }

    pub fn to_wire_format(&self) -> String {
        let mut wire = String::new();

        if let Some(ref c) = self.comment {
            wire.push_str(": ");
            wire.push_str(&sanitize_sse_field(c));
            wire.push('\n');
        }

        if let Some(ref ev) = self.event {
            wire.push_str("event: ");
            wire.push_str(&sanitize_sse_field(ev));
            wire.push('\n');
        }

        if let Some(ref id) = self.id {
            wire.push_str("id: ");
            wire.push_str(&sanitize_sse_field(id));
            wire.push('\n');
        }

        if let Some(retry) = self.retry {
            wire.push_str(&format!("retry: {retry}\n"));
        }

        if !self.data.is_empty() {
            let normalized = self.data.replace("\r\n", "\n").replace('\r', "\n");
            for line in normalized.split('\n') {
                wire.push_str("data: ");
                wire.push_str(line);
                wire.push('\n');
            }
        } else if self.comment.is_none() {
            wire.push_str("data: \n");
        }

        wire.push('\n');
        wire
    }
}

/// `SseStream` type for sse.
pub struct SseStream<S> {
    stream: S,
    keep_alive_interval: Option<Duration>,
}

impl<S> SseStream<S> {
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            keep_alive_interval: None,
        }
    }

    pub fn keep_alive(mut self, interval: Duration) -> Self {
        self.keep_alive_interval = Some(interval);
        self
    }
}

impl<S, E> IntoResponse for SseStream<S>
where
    S: Stream<Item = Result<SseEvent, E>> + Send + 'static,
    E: std::error::Error + Send + Sync + 'static,
{
    fn into_response(self) -> Response {
        let body = if let Some(interval) = self.keep_alive_interval.filter(|d| !d.is_zero()) {
            let pinned_stream = Box::pin(self.stream);
            let start = tokio::time::Instant::now()
                .checked_add(interval)
                .unwrap_or_else(tokio::time::Instant::now);
            let mut ticker = tokio::time::interval_at(start, interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

            let body_stream = futures_util::stream::unfold(
                (pinned_stream, ticker),
                |(mut stream, mut ticker)| async move {
                    tokio::select! {
                        biased;
                        next_item = stream.next() => {
                            let item = next_item?;
                            Some((format_sse_item(item), (stream, ticker)))
                        }
                        _ = ticker.tick() => {
                            let ping = SseEvent::comment("ping").to_wire_format();
                            Some((Ok::<_, Infallible>(ping), (stream, ticker)))
                        }
                    }
                },
            );
            Body::from_stream(body_stream)
        } else {
            let body_stream = self.stream.map(format_sse_item);
            Body::from_stream(body_stream)
        };

        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-cache, no-transform")
            .header("x-accel-buffering", "no")
            .body(body)
            .unwrap_or_else(|_| (StatusCode::OK, Body::empty()).into_response())
    }
}

pub fn sse<S>(stream: S) -> Response
where
    S: Stream<Item = SseEvent> + Send + 'static,
{
    let fallible = stream.map(Ok::<_, Infallible>);
    SseStream::new(fallible).into_response()
}

struct ReplayEntry {
    seq: u64,
    event: SseEvent,
    bytes: usize,
}

#[derive(Default)]
struct ReplayState {
    channels: HashMap<String, VecDeque<ReplayEntry>>,
    global_order: VecDeque<(u64, String)>,
    total_bytes: usize,
}

pub const DEFAULT_SSE_MAX_CHANNELS: usize = 4096;
pub const DEFAULT_SSE_MAX_BYTES: usize = 4 * 1024 * 1024;

fn approx_event_bytes(event: &SseEvent) -> usize {
    event.data.len()
        + event.event.as_deref().map_or(0, str::len)
        + event.id.as_deref().map_or(0, str::len)
        + event.comment.as_deref().map_or(0, str::len)
        + std::mem::size_of::<SseEvent>()
}

/// `SseReplayBuffer` type for sse.
#[derive(Clone)]
pub struct SseReplayBuffer {
    state: Arc<tokio::sync::RwLock<ReplayState>>,
    seq: Arc<AtomicU64>,
    max_per_channel: usize,
    max_channels: usize,
    max_bytes: usize,
}

impl Default for SseReplayBuffer {
    fn default() -> Self {
        let cap = syathir_core::env_parse("SSE_REPLAY_CAPACITY", 256usize).unwrap_or(256);
        let max_ch = syathir_core::env_parse("SSE_MAX_CHANNELS", DEFAULT_SSE_MAX_CHANNELS)
            .unwrap_or(DEFAULT_SSE_MAX_CHANNELS);
        let max_b = syathir_core::env_parse("SSE_REPLAY_MAX_BYTES", DEFAULT_SSE_MAX_BYTES)
            .unwrap_or(DEFAULT_SSE_MAX_BYTES);
        Self::new(cap)
            .with_max_channels(max_ch)
            .with_max_bytes(max_b)
    }
}

impl SseReplayBuffer {
    pub fn new(max_per_channel: usize) -> Self {
        Self {
            state: Arc::new(tokio::sync::RwLock::new(ReplayState::default())),
            seq: Arc::new(AtomicU64::new(1)),
            max_per_channel: max_per_channel.max(16),
            max_channels: DEFAULT_SSE_MAX_CHANNELS,
            max_bytes: DEFAULT_SSE_MAX_BYTES,
        }
    }

    pub fn with_max_channels(mut self, max_channels: usize) -> Self {
        self.max_channels = max_channels.max(16);
        self
    }

    pub fn with_max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes.max(128);
        self
    }

    pub async fn total_bytes(&self) -> usize {
        self.state.read().await.total_bytes
    }

    pub async fn push(&self, channel: &str, mut event: SseEvent) -> SseEvent {
        let mut state = self.state.write().await;
        let id_num = self.seq.fetch_add(1, Ordering::Relaxed);
        if event.id.is_none() {
            event.id = Some(id_num.to_string());
        }
        let entry_bytes = approx_event_bytes(&event);
        if entry_bytes > self.max_bytes {
            return event;
        }
        if state.channels.len() >= self.max_channels && !state.channels.contains_key(channel) {
            if let Some(evict_key) = state.channels.keys().next().cloned() {
                if let Some(evicted_queue) = state.channels.remove(&evict_key) {
                    let removed_bytes: usize = evicted_queue.iter().map(|e| e.bytes).sum();
                    state.total_bytes = state.total_bytes.saturating_sub(removed_bytes);
                }
            }
        }
        while state.total_bytes.saturating_add(entry_bytes) > self.max_bytes {
            let Some((oldest_seq, ch_key)) = state.global_order.pop_front() else {
                break;
            };
            let mut evicted_bytes = 0usize;
            let mut remove_channel = false;
            if let Some(q) = state.channels.get_mut(&ch_key) {
                if q.front().is_some_and(|e| e.seq == oldest_seq) {
                    if let Some(evicted) = q.pop_front() {
                        evicted_bytes = evicted.bytes;
                    }
                    remove_channel = q.is_empty();
                }
            }
            if evicted_bytes > 0 {
                state.total_bytes = state.total_bytes.saturating_sub(evicted_bytes);
            }
            if remove_channel {
                state.channels.remove(&ch_key);
            }
        }
        let mut evicted_channel_bytes = 0usize;
        {
            let buf = state.channels.entry(channel.to_string()).or_default();
            if buf.len() >= self.max_per_channel {
                if let Some(evicted) = buf.pop_front() {
                    evicted_channel_bytes = evicted.bytes;
                }
            }
            buf.push_back(ReplayEntry {
                seq: id_num,
                event: event.clone(),
                bytes: entry_bytes,
            });
        }
        state.global_order.push_back((id_num, channel.to_string()));
        state.total_bytes = state
            .total_bytes
            .saturating_sub(evicted_channel_bytes)
            .saturating_add(entry_bytes);
        let state = &mut *state;
        let live_entries: usize = state.channels.values().map(VecDeque::len).sum();
        if state.global_order.len() > live_entries.saturating_mul(2).saturating_add(64) {
            let channels = &state.channels;
            state.global_order.retain(|(seq, ch)| {
                channels
                    .get(ch)
                    .and_then(VecDeque::front)
                    .is_some_and(|front| *seq >= front.seq)
            });
        }
        event
    }

    pub async fn replay_since(&self, channel: &str, last_id: &LastEventId) -> Vec<SseEvent> {
        let Some(ref raw_id) = last_id.0 else {
            return Vec::new();
        };
        let Ok(since_seq) = raw_id.trim().parse::<u64>() else {
            return Vec::new();
        };
        let state = self.state.read().await;
        let Some(buf) = state.channels.get(channel) else {
            return Vec::new();
        };
        let start = buf.partition_point(|entry| entry.seq <= since_seq);
        buf.iter()
            .skip(start)
            .map(|entry| entry.event.clone())
            .collect()
    }
}

pub async fn sse_with_replay<S>(
    buffer: &SseReplayBuffer,
    channel: &str,
    last_id: &LastEventId,
    live: S,
) -> Response
where
    S: Stream<Item = SseEvent> + Send + 'static,
{
    let missed = buffer.replay_since(channel, last_id).await;
    let combined = futures_util::stream::iter(missed).chain(live);
    sse(combined)
}

/// Builds an SSE [`Response`] from a Tokio `mpsc::Receiver<SseEvent>` with optional keep-alive pings.
pub fn mpsc_sse_response(
    rx: tokio::sync::mpsc::Receiver<SseEvent>,
    keep_alive: Option<Duration>,
) -> Response {
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|ev| (Ok::<_, Infallible>(ev), rx))
    });
    let mut sse_stream = SseStream::new(stream);
    if let Some(iv) = keep_alive {
        sse_stream = sse_stream.keep_alive(iv);
    }
    sse_stream.into_response()
}

/// Collects streaming SSE chunks up to `max_bytes` or `timeout` without hanging on infinite streams.
pub async fn collect_sse_bytes(
    body: Body,
    max_bytes: usize,
    timeout: Duration,
) -> axum::body::Bytes {
    let mut stream = body.into_data_stream();
    let mut buf = Vec::new();
    let deadline = tokio::time::Instant::now()
        .checked_add(timeout)
        .unwrap_or_else(tokio::time::Instant::now);
    while buf.len() < max_bytes {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }
        let rem = deadline - now;
        match tokio::time::timeout(rem, stream.next()).await {
            Ok(Some(Ok(chunk))) => {
                let take = (max_bytes - buf.len()).min(chunk.len());
                buf.extend_from_slice(&chunk[..take]);
            }
            Ok(Some(Err(_)) | None) | Err(_) => break,
        }
    }
    axum::body::Bytes::from(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sse_event_formatting() {
        let ev = SseEvent::new("hello world")
            .event("message")
            .id("1")
            .retry(3000);

        let wire = ev.to_wire_format();
        assert!(wire.contains("event: message\n"));
        assert!(wire.contains("id: 1\n"));
        assert!(wire.contains("retry: 3000\n"));
        assert!(wire.contains("data: hello world\n"));
        assert!(wire.ends_with("\n\n"));
    }

    #[test]
    fn test_sse_multiline_data_formatting() {
        let ev = SseEvent::new("line1\nline2\nline3");
        let wire = ev.to_wire_format();
        assert_eq!(wire, "data: line1\ndata: line2\ndata: line3\n\n");
    }

    #[test]
    fn test_sse_comment_heartbeat() {
        let ev = SseEvent::comment("keepalive ping");
        let wire = ev.to_wire_format();
        assert_eq!(wire, ": keepalive ping\n\n");
    }

    #[test]
    fn test_sse_empty_data_event_emits_data_line() {
        let ev = SseEvent::new("").event("ping");
        assert_eq!(ev.to_wire_format(), "event: ping\ndata: \n\n");
    }

    #[test]
    fn test_sse_json_serialization() {
        #[derive(Serialize)]
        struct Chunk {
            token: &'static str,
            index: usize,
        }

        let ev = SseEvent::json(&Chunk {
            token: "Rust",
            index: 0,
        })
        .unwrap()
        .event("token");

        let wire = ev.to_wire_format();
        assert!(wire.contains("event: token\n"));
        assert!(wire.contains("data: {\"token\":\"Rust\",\"index\":0}\n\n"));
    }

    #[tokio::test]
    async fn test_sse_stream_response_headers() {
        let events =
            futures_util::stream::iter(vec![SseEvent::new("chunk 1"), SseEvent::new("chunk 2")]);

        let response = sse(events);
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/event-stream; charset=utf-8"
        );
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-cache, no-transform"
        );
        assert_eq!(response.headers().get("x-accel-buffering").unwrap(), "no");
        assert!(response.headers().get(header::CONNECTION).is_none());
    }

    #[tokio::test]
    async fn test_last_event_id_extractor() {
        let req = axum::http::Request::builder()
            .header(HEADER_LAST_EVENT_ID, "evt_998877")
            .body(Body::empty())
            .unwrap();
        let (mut parts, _) = req.into_parts();
        let extracted = LastEventId::from_request_parts(&mut parts, &())
            .await
            .unwrap();
        assert_eq!(extracted.0.as_deref(), Some("evt_998877"));

        let req_empty = axum::http::Request::builder().body(Body::empty()).unwrap();
        let (mut parts_empty, _) = req_empty.into_parts();
        let extracted_empty = LastEventId::from_request_parts(&mut parts_empty, &())
            .await
            .unwrap();
        assert_eq!(extracted_empty.0, None);
    }

    #[test]
    fn test_sse_sanitizes_fields_and_splits_bare_cr() {
        let ev = SseEvent::new("a\rb\r\nc\nd")
            .event("msg\r\ndata: injected\0")
            .id("1\r2\n3\0");
        let wire = ev.to_wire_format();
        assert!(wire.contains("event: msgdata: injected\n"));
        assert!(wire.contains("id: 123\n"));
        assert!(wire.contains("data: a\ndata: b\ndata: c\ndata: d\n\n"));

        let c = SseEvent::comment("ping\r\ndata: evil\0");
        assert_eq!(c.to_wire_format(), ": pingdata: evil\n\n");
    }

    #[tokio::test]
    async fn test_sse_keep_alive_emits_ping_comments() {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<SseEvent, std::io::Error>>(4);
        let stream = futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        });

        let response = SseStream::new(stream)
            .keep_alive(Duration::from_millis(25))
            .into_response();

        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(65)).await;
            let _ = tx.send(Ok(SseEvent::new("done"))).await;
            drop(tx);
        });

        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(
            text.contains(": ping\n\n"),
            "expected keep-alive ping, got: {text:?}"
        );
        assert!(text.contains("data: done\n\n"));
    }

    #[tokio::test]
    async fn test_sse_replay_buffer_replays_after_last_event_id() {
        let buffer = SseReplayBuffer::new(16);
        let e1 = buffer
            .push("orders", SseEvent::new("one").event("created"))
            .await;
        let e2 = buffer
            .push("orders", SseEvent::new("two").event("updated"))
            .await;
        let e3 = buffer
            .push("orders", SseEvent::new("three").event("paid"))
            .await;
        assert!(e1.id.is_some() && e2.id.is_some() && e3.id.is_some());

        let replayed = buffer
            .replay_since("orders", &LastEventId(e1.id.clone()))
            .await;
        assert_eq!(replayed.len(), 2);
        assert_eq!(replayed[0].data, "two");
        assert_eq!(replayed[1].data, "three");
    }

    #[tokio::test]
    async fn test_sse_replay_buffer_enforces_max_bytes_cap() {
        let cap = 1024;
        let buffer = SseReplayBuffer::new(64).with_max_bytes(cap);

        // Push ten 300-byte events; oldest must be evicted so total_bytes never exceeds cap.
        for i in 0..10 {
            let payload = format!("{i:02}:{}", "x".repeat(300));
            buffer.push("feed", SseEvent::new(payload)).await;
            assert!(
                buffer.total_bytes().await <= cap,
                "replay buffer exceeded byte cap"
            );
        }

        let replayed = buffer
            .replay_since("feed", &LastEventId(Some("0".to_string())))
            .await;
        assert!(!replayed.is_empty());
        assert!(replayed.len() < 10);
        // Latest event is retained.
        assert!(replayed.last().unwrap().data.starts_with("09:"));

        // A single event larger than max_bytes is skipped from storage without exceeding cap.
        let huge = buffer.push("feed", SseEvent::new("y".repeat(4096))).await;
        assert!(huge.id.is_some());
        assert!(buffer.total_bytes().await <= cap);
    }

    #[tokio::test]
    async fn test_sse_replay_buffer_compacts_global_order_under_per_channel_eviction() {
        let buffer = SseReplayBuffer::new(16).with_max_bytes(1024 * 1024);
        for i in 0..500 {
            buffer
                .push("hot-channel", SseEvent::new(format!("msg-{i}")))
                .await;
        }
        let state = buffer.state.read().await;
        let live = state.channels.get("hot-channel").unwrap().len();
        assert_eq!(live, 16);
        assert!(
            state.global_order.len() <= live * 2 + 64,
            "global_order grew unbounded: {}",
            state.global_order.len()
        );
    }
}
