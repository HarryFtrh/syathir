//! Request ID correlation and tracing propagation.

use axum::extract::Request;
use axum::http::HeaderValue;
use axum::middleware::Next;
use axum::response::Response;
use uuid::Uuid;

/// HTTP header name for request correlation.
pub const REQUEST_ID_HEADER: &str = syathir_core::config::DEFAULT_REQUEST_ID_HEADER;

/// Strongly-typed request identifier stored in Axum request extensions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestId(pub String);

impl RequestId {
    /// Return the string slice of the request ID.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for RequestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

fn is_valid_request_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

/// Middleware that inspects incoming `X-Request-Id` or generates a fresh UUIDv4.
///
/// Propagates the ID to:
/// 1. Request extensions (`RequestId`)
/// 2. Tracing span field `request_id`
/// 3. Outgoing response header `X-Request-Id`
pub async fn request_id_middleware(mut req: Request, next: Next) -> Response {
    let req_id_str = req
        .headers()
        .get(REQUEST_ID_HEADER)
        .and_then(|h| h.to_str().ok())
        .map(|s| s.trim())
        .filter(|s| is_valid_request_id(s))
        .map(|s| s.to_string())
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    let request_id = RequestId(req_id_str.clone());
    req.extensions_mut().insert(request_id);

    let method = req.method().to_string();
    let uri = req.uri().path().to_string();

    let span = tracing::info_span!(
        "http_request",
        request_id = %req_id_str,
        method = %method,
        uri = %uri
    );

    use tracing::Instrument;
    let mut response = next.run(req).instrument(span).await;

    if let Ok(header_val) = HeaderValue::from_str(&req_id_str) {
        response.headers_mut().insert(
            axum::http::header::HeaderName::from_static(REQUEST_ID_HEADER),
            header_val,
        );
    }

    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_valid_request_id() {
        assert!(is_valid_request_id("req-123_abc.456:789"));
        assert!(!is_valid_request_id(""));
        assert!(!is_valid_request_id(&"a".repeat(129)));
        assert!(!is_valid_request_id("bad id with spaces"));
        assert!(!is_valid_request_id("<script>alert(1)</script>"));
    }
}
