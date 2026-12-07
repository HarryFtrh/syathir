//! W3C Trace Context and Request ID correlation and tracing propagation.
//!
//! Conforms to:
//! - W3C Trace Context (<https://www.w3.org/TR/trace-context/>): `traceparent`, `tracestate`
//! - W3C Baggage (<https://www.w3.org/TR/baggage/>): `baggage`
//! - Backward-compatible `x-request-id` header

use axum::extract::Request;
use axum::http::HeaderValue;
use axum::middleware::Next;
use axum::response::Response;
use syathir_core::{
    W3cBaggage, W3cTraceContext, HEADER_BAGGAGE, HEADER_REQUEST_ID, HEADER_TRACEPARENT,
    HEADER_TRACESTATE,
};

/// HTTP header name for legacy request correlation.
pub const REQUEST_ID_HEADER: &str = HEADER_REQUEST_ID;

pub use syathir_core::w3c::{
    HEADER_BAGGAGE as W3C_BAGGAGE_HEADER, HEADER_TRACEPARENT as W3C_TRACEPARENT_HEADER,
    HEADER_TRACESTATE as W3C_TRACESTATE_HEADER,
};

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

/// Middleware that inspects incoming W3C `traceparent` (and `baggage`), or falls back to `x-request-id`.
///
/// Propagates:
/// 1. Request extensions: [`W3cTraceContext`], [`W3cBaggage`], and [`RequestId`].
/// 2. Tracing span fields: `trace_id`, `span_id`, and `request_id`.
/// 3. Outgoing response headers: W3C `traceparent`, `tracestate`, `baggage`, and legacy `x-request-id`.
pub async fn request_id_middleware(mut req: Request, next: Next) -> Response {
    let traceparent_raw = req
        .headers()
        .get(HEADER_TRACEPARENT)
        .and_then(|h| h.to_str().ok());

    let tracestate_raw = req
        .headers()
        .get(HEADER_TRACESTATE)
        .and_then(|h| h.to_str().ok());

    let baggage_raw = req
        .headers()
        .get(HEADER_BAGGAGE)
        .and_then(|h| h.to_str().ok());

    let baggage = baggage_raw.map(W3cBaggage::parse).unwrap_or_default();

    let (w3c_ctx, req_id_str) = if let Some(tp) = traceparent_raw {
        let ctx =
            W3cTraceContext::parse(tp, tracestate_raw).unwrap_or_else(W3cTraceContext::new_root);
        let id = ctx.trace_id.clone();
        (ctx, id)
    } else if let Some(legacy_id) = req
        .headers()
        .get(REQUEST_ID_HEADER)
        .and_then(|h| h.to_str().ok())
        .map(|s| s.trim())
        .filter(|s| is_valid_request_id(s))
    {
        let mut ctx = W3cTraceContext::new_root();
        let hex_only: String = legacy_id
            .chars()
            .filter(|c| c.is_ascii_hexdigit())
            .collect();
        if hex_only.len() == 32 {
            ctx.trace_id = hex_only.to_lowercase();
        }
        (ctx, legacy_id.to_string())
    } else {
        let raw_uuid = uuid::Uuid::new_v4();
        let mut ctx = W3cTraceContext::new_root();
        ctx.trace_id = format!("{:032x}", raw_uuid.as_u128());
        (ctx, raw_uuid.to_string())
    };

    let traceparent_val = w3c_ctx.to_traceparent();
    let tracestate_val = w3c_ctx.tracestate.clone();
    let baggage_val = if !baggage.is_empty() {
        Some(baggage.to_header_value())
    } else {
        None
    };

    req.extensions_mut().insert(w3c_ctx.clone());
    req.extensions_mut().insert(baggage.clone());
    req.extensions_mut().insert(RequestId(req_id_str.clone()));

    let method = req.method().to_string();
    let uri = req.uri().path().to_string();

    let span = tracing::info_span!(
        "http_request",
        trace_id = %w3c_ctx.trace_id,
        span_id = %w3c_ctx.span_id,
        request_id = %req_id_str,
        method = %method,
        uri = %uri
    );

    use tracing::Instrument;
    let mut response = next.run(req).instrument(span).await;

    // 1. W3C traceparent header
    if let Ok(val) = HeaderValue::from_str(&traceparent_val) {
        response.headers_mut().insert(
            axum::http::header::HeaderName::from_static(HEADER_TRACEPARENT),
            val,
        );
    }

    // 2. W3C tracestate header (if present)
    if let Some(ref ts) = tracestate_val {
        if let Ok(val) = HeaderValue::from_str(ts) {
            response.headers_mut().insert(
                axum::http::header::HeaderName::from_static(HEADER_TRACESTATE),
                val,
            );
        }
    }

    // 3. W3C baggage header (if present)
    if let Some(ref bg) = baggage_val {
        if let Ok(val) = HeaderValue::from_str(bg) {
            response.headers_mut().insert(
                axum::http::header::HeaderName::from_static(HEADER_BAGGAGE),
                val,
            );
        }
    }

    // 4. Legacy x-request-id for backwards compatibility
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
