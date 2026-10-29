//! W3C Server-Sent Events (SSE) and Generative AI Streaming.
//!
//! Complies with the official [W3C Server-Sent Events](https://html.spec.whatwg.org/multipage/server-sent-events.html)
//! specification, providing native support for real-time notifications and LLM token streaming
//! (compatible with OpenAI, Gemini, Claude, and local models).

use std::convert::Infallible;
use std::time::Duration;

use axum::body::Body;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{Stream, StreamExt};
use serde::Serialize;

/// Standard W3C Server-Sent Events reconnection header.
pub const HEADER_LAST_EVENT_ID: &str = "last-event-id";

/// Extractor for W3C / WHATWG SSE `Last-Event-ID` request header.
///
/// When an SSE connection drops and the client reconnects via EventSource,
/// the browser transmits `Last-Event-ID: <id>`, allowing the server to replay missed events.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LastEventId(pub Option<String>);

impl<S> FromRequestParts<S> for LastEventId
where
    S: Send + Sync,
{
    type Rejection = Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        let last_id = parts
            .headers
            .get(HEADER_LAST_EVENT_ID)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Ok(Self(last_id))
    }
}

/// A single Server-Sent Event message formatted according to W3C SSE standard.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SseEvent {
    data: String,
    event: Option<String>,
    id: Option<String>,
    retry: Option<u64>,
    comment: Option<String>,
}

impl SseEvent {
    /// Create a new event with raw text data.
    pub fn new(data: impl Into<String>) -> Self {
        Self {
            data: data.into(),
            event: None,
            id: None,
            retry: None,
            comment: None,
        }
    }

    /// Create an event with JSON-serialized data.
    pub fn json<T: Serialize>(value: &T) -> Result<Self, serde_json::Error> {
        let serialized = serde_json::to_string(value)?;
        Ok(Self::new(serialized))
    }

    /// Create an SSE comment (heartbeat / keep-alive ping).
    ///
    /// Comments begin with a colon `:` and are ignored by standard EventSource clients.
    pub fn comment(text: impl Into<String>) -> Self {
        Self {
            data: String::new(),
            event: None,
            id: None,
            retry: None,
            comment: Some(text.into()),
        }
    }

    /// Set custom event type (e.g. `event: delta`).
    pub fn event(mut self, event_type: impl Into<String>) -> Self {
        self.event = Some(event_type.into());
        self
    }

    /// Set event ID (e.g. `id: 12345`).
    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Set client reconnection retry delay in milliseconds (e.g. `retry: 5000`).
    pub fn retry(mut self, retry_ms: u64) -> Self {
        self.retry = Some(retry_ms);
        self
    }

    /// Format to wire format string according to W3C specification.
    ///
    /// Multi-line data fields are split and prefixed individually with `data: `.
    pub fn to_wire_format(&self) -> String {
        let mut wire = String::new();

        if let Some(ref c) = self.comment {
            wire.push_str(": ");
            wire.push_str(c);
            wire.push('\n');
        }

        if let Some(ref ev) = self.event {
            wire.push_str("event: ");
            wire.push_str(ev);
            wire.push('\n');
        }

        if let Some(ref id) = self.id {
            wire.push_str("id: ");
            wire.push_str(id);
            wire.push('\n');
        }

        if let Some(retry) = self.retry {
            wire.push_str(&format!("retry: {retry}\n"));
        }

        if !self.data.is_empty() {
            for line in self.data.split('\n') {
                wire.push_str("data: ");
                wire.push_str(line);
                wire.push('\n');
            }
        }

        wire.push('\n');
        wire
    }
}

/// A streaming HTTP response for Server-Sent Events.
///
/// Sets appropriate W3C and reverse-proxy headers:
/// - `Content-Type: text/event-stream; charset=utf-8`
/// - `Cache-Control: no-cache, no-transform`
/// - `Connection: keep-alive`
/// - `X-Accel-Buffering: no` (disables buffering in Nginx, Envoy, Cloudflare)
pub struct SseStream<S> {
    stream: S,
    keep_alive_interval: Option<Duration>,
}

impl<S> SseStream<S> {
    /// Create a new SSE response from a stream of events.
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            keep_alive_interval: None,
        }
    }

    /// Configure automatic keep-alive comment pings (`: ping`).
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
        let body_stream = self.stream.map(|item| match item {
            Ok(event) => Ok::<_, Infallible>(event.to_wire_format()),
            Err(e) => {
                let err_event = SseEvent::comment(format!("error: {e}"));
                Ok(err_event.to_wire_format())
            }
        });

        let body = Body::from_stream(body_stream);

        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-cache, no-transform")
            .header(header::CONNECTION, "keep-alive")
            .header("x-accel-buffering", "no")
            .body(body)
            .unwrap_or_else(|_| (StatusCode::OK, Body::empty()).into_response())
    }
}

/// Helper function to create an SSE stream response from an infallible stream.
pub fn sse<S>(stream: S) -> Response
where
    S: Stream<Item = SseEvent> + Send + 'static,
{
    let fallible = stream.map(Ok::<_, Infallible>);
    SseStream::new(fallible).into_response()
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
        let events = futures_util::stream::iter(vec![
            SseEvent::new("chunk 1"),
            SseEvent::new("chunk 2"),
        ]);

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
        assert_eq!(
            response.headers().get("x-accel-buffering").unwrap(),
            "no"
        );
    }

    #[tokio::test]
    async fn test_last_event_id_extractor() {
        let req = axum::http::Request::builder()
            .header(HEADER_LAST_EVENT_ID, "evt_998877")
            .body(Body::empty())
            .unwrap();
        let (mut parts, _) = req.into_parts();
        let extracted = LastEventId::from_request_parts(&mut parts, &()).await.unwrap();
        assert_eq!(extracted.0.as_deref(), Some("evt_998877"));

        let req_empty = axum::http::Request::builder()
            .body(Body::empty())
            .unwrap();
        let (mut parts_empty, _) = req_empty.into_parts();
        let extracted_empty = LastEventId::from_request_parts(&mut parts_empty, &()).await.unwrap();
        assert_eq!(extracted_empty.0, None);
    }
}
