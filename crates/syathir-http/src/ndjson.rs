//! NDJSON (Newline-Delimited JSON) Streaming and Ingestion.
//!
//! Provides streaming responses and request ingestion for large collections and datasets formatted as
//! `application/x-ndjson` (RFC 7464 / JSON Lines), where each JSON object is separated by a newline (`\n`).

use std::convert::Infallible;

use axum::body::Body;
use axum::extract::{FromRequest, Request};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{Stream, StreamExt};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::json;

/// Standard MIME type for Newline-Delimited JSON.
pub const NDJSON_MIME: &str = "application/x-ndjson";

/// Secondary alias MIME type for JSON Lines.
pub const JSONLINES_MIME: &str = "application/jsonlines";

/// A streaming HTTP response for Newline-Delimited JSON (NDJSON).
///
/// Sets:
/// - `Content-Type: application/x-ndjson; charset=utf-8`
/// - `Cache-Control: no-cache, no-transform`
/// - `X-Accel-Buffering: no` (disables buffering in Nginx, Envoy, Cloudflare)
pub struct NdjsonStream<S> {
    stream: S,
}

impl<S> NdjsonStream<S> {
    /// Create a new NDJSON stream wrapper.
    pub fn new(stream: S) -> Self {
        Self { stream }
    }
}

/// Helper function to create an [`NdjsonStream`].
pub fn ndjson<S, T, E>(stream: S) -> NdjsonStream<S>
where
    S: Stream<Item = std::result::Result<T, E>> + Send + 'static,
    T: Serialize + Send + 'static,
    E: std::fmt::Display + Send + Sync + 'static,
{
    NdjsonStream::new(stream)
}

impl<S, T, E> IntoResponse for NdjsonStream<S>
where
    S: Stream<Item = std::result::Result<T, E>> + Send + 'static,
    T: Serialize + Send + 'static,
    E: std::fmt::Display + Send + Sync + 'static,
{
    fn into_response(self) -> Response {
        let body_stream = self.stream.map(|item| {
            let mut line = match item {
                Ok(val) => serde_json::to_string(&val).unwrap_or_else(|e| {
                    format!("{{\"error\":\"serialization_failure\",\"detail\":\"{e}\"}}")
                }),
                Err(e) => {
                    format!("{{\"error\":\"stream_error\",\"detail\":\"{e}\"}}")
                }
            };
            line.push('\n');
            Ok::<_, Infallible>(line)
        });

        let body = Body::from_stream(body_stream);

        Response::builder()
            .status(StatusCode::OK)
            .header(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/x-ndjson; charset=utf-8"),
            )
            .header(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-cache, no-transform"),
            )
            .header("x-accel-buffering", HeaderValue::from_static("no"))
            .body(body)
            .unwrap_or_default()
    }
}

/// Extractor that consumes an HTTP request body formatted as NDJSON (`application/x-ndjson`)
/// and parses each line into deserialized objects `T`.
#[derive(Debug, Clone)]
pub struct Ndjson<T>(pub Vec<T>);

impl<T> std::ops::Deref for Ndjson<T> {
    type Target = Vec<T>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> std::ops::DerefMut for Ndjson<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<T, S> FromRequest<S> for Ndjson<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(req: Request, _state: &S) -> std::result::Result<Self, Self::Rejection> {
        let bytes = axum::body::to_bytes(req.into_body(), 10 * 1024 * 1024)
            .await
            .map_err(|e| {
                let body = json!({
                    "type": "https://syathir.dev/problems/payload-too-large",
                    "title": "Payload Read Error",
                    "status": 400,
                    "detail": format!("Failed to read request body: {e}")
                });
                let mut res = (StatusCode::BAD_REQUEST, axum::Json(body)).into_response();
                res.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/problem+json"),
                );
                res
            })?;

        let text = std::str::from_utf8(&bytes).map_err(|e| {
            let body = json!({
                "type": "https://syathir.dev/problems/bad-request",
                "title": "Invalid UTF-8",
                "status": 400,
                "detail": format!("Request body is not valid UTF-8: {e}")
            });
            let mut res = (StatusCode::BAD_REQUEST, axum::Json(body)).into_response();
            res.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/problem+json"),
            );
            res
        })?;

        let mut items = Vec::new();
        for (line_num, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str::<T>(trimmed) {
                Ok(item) => items.push(item),
                Err(e) => {
                    let body = json!({
                        "type": "https://syathir.dev/problems/validation",
                        "title": "Invalid NDJSON Line",
                        "status": 422,
                        "detail": format!("Failed to parse line {}: {e}", line_num + 1),
                        "line": line_num + 1
                    });
                    let mut res = (StatusCode::UNPROCESSABLE_ENTITY, axum::Json(body)).into_response();
                    res.headers_mut().insert(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("application/problem+json"),
                    );
                    return Err(res);
                }
            }
        }

        Ok(Ndjson(items))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::{get, post};
    use axum::Router;
    use serde::Deserialize;
    use tower::ServiceExt;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    struct MetricPoint {
        ts: u64,
        value: i32,
    }

    #[tokio::test]
    async fn test_ndjson_stream_response() {
        let stream = futures_util::stream::iter(vec![
            Ok::<_, Infallible>(MetricPoint { ts: 100, value: 42 }),
            Ok::<_, Infallible>(MetricPoint { ts: 200, value: 84 }),
        ]);

        let app = Router::new().route("/stream", get(|| async move { ndjson(stream) }));

        let req = Request::builder()
            .uri("/stream")
            .body(Body::empty())
            .unwrap();

        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get("content-type").unwrap().to_str().unwrap(),
            "application/x-ndjson; charset=utf-8"
        );
        assert_eq!(
            res.headers().get("x-accel-buffering").unwrap().to_str().unwrap(),
            "no"
        );

        let body_bytes = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
        let body_str = String::from_utf8(body_bytes.to_vec()).unwrap();
        assert_eq!(
            body_str,
            "{\"ts\":100,\"value\":42}\n{\"ts\":200,\"value\":84}\n"
        );
    }

    #[tokio::test]
    async fn test_ndjson_extractor() {
        let app = Router::new().route(
            "/bulk",
            post(|Ndjson(items): Ndjson<MetricPoint>| async move {
                axum::Json(json!({ "count": items.len(), "first_ts": items.first().map(|m| m.ts) }))
            }),
        );

        let payload = "{\"ts\":100,\"value\":42}\n{\"ts\":200,\"value\":84}\n";
        let req = Request::builder()
            .method("POST")
            .uri("/bulk")
            .header("content-type", "application/x-ndjson")
            .body(Body::from(payload))
            .unwrap();

        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body_bytes = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
        let json_res: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
        assert_eq!(json_res["count"], 2);
        assert_eq!(json_res["first_ts"], 100);
    }

    #[tokio::test]
    async fn test_ndjson_extractor_invalid_line_rfc9457() {
        let app = Router::new().route(
            "/bulk",
            post(|Ndjson(items): Ndjson<MetricPoint>| async move {
                axum::Json(json!({ "count": items.len() }))
            }),
        );

        let invalid_payload = "{\"ts\":100,\"value\":42}\n{invalid_json}\n";
        let req = Request::builder()
            .method("POST")
            .uri("/bulk")
            .header("content-type", "application/x-ndjson")
            .body(Body::from(invalid_payload))
            .unwrap();

        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            res.headers().get("content-type").unwrap().to_str().unwrap(),
            "application/problem+json"
        );
    }
}
