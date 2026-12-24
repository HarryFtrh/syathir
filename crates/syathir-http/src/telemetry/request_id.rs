use axum::extract::Request;
use axum::http::HeaderValue;
use axum::middleware::Next;
use axum::response::Response;
use syathir_core::{
    W3cBaggage, W3cTraceContext, HEADER_BAGGAGE, HEADER_REQUEST_ID, HEADER_TRACEPARENT,
    HEADER_TRACESTATE,
};

pub const REQUEST_ID_HEADER: &str = HEADER_REQUEST_ID;

pub use syathir_core::w3c::{
    HEADER_BAGGAGE as W3C_BAGGAGE_HEADER, HEADER_TRACEPARENT as W3C_TRACEPARENT_HEADER,
    HEADER_TRACESTATE as W3C_TRACESTATE_HEADER,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestId(pub String);

impl RequestId {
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
        .or_else(|| req.headers().get("x-request-id"))
        .and_then(|h| h.to_str().ok())
        .map(|s| s.trim())
        .filter(|s| is_valid_request_id(s))
    {
        let mut ctx = W3cTraceContext::new_root();
        let hex_only: String = legacy_id
            .chars()
            .filter(|c| c.is_ascii_hexdigit())
            .collect();
        if hex_only.len() == 32 && !hex_only.bytes().all(|b| b == b'0') {
            ctx.trace_id = hex_only.to_lowercase();
        }
        (ctx, legacy_id.to_string())
    } else {
        let ctx = W3cTraceContext::new_root();
        let id = ctx.trace_id.clone();
        (ctx, id)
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

    let corr = syathir_core::RequestCorrelation {
        trace_id: Some(w3c_ctx.trace_id.clone()),
        request_id: Some(req_id_str.clone()),
        user_id: None,
        tenant_scope: None,
    };

    use tracing::Instrument;
    let mut response = syathir_core::scope_request_correlation(
        corr,
        syathir_core::with_trace_context(w3c_ctx, baggage, || next.run(req).instrument(span)),
    )
    .await;

    if let Ok(val) = HeaderValue::from_str(&traceparent_val) {
        response.headers_mut().insert(
            axum::http::header::HeaderName::from_static(HEADER_TRACEPARENT),
            val,
        );
    }

    if let Some(ref ts) = tracestate_val {
        if let Ok(val) = HeaderValue::from_str(ts) {
            response.headers_mut().insert(
                axum::http::header::HeaderName::from_static(HEADER_TRACESTATE),
                val,
            );
        }
    }

    if let Some(ref bg) = baggage_val {
        if let Ok(val) = HeaderValue::from_str(bg) {
            response.headers_mut().insert(
                axum::http::header::HeaderName::from_static(HEADER_BAGGAGE),
                val,
            );
        }
    }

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
