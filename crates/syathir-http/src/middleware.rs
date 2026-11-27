//! HTTP middleware helpers.

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use tracing::info;

/// Simple request logger middleware (method + path + status).
pub async fn log_request(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let response = next.run(req).await;
    info!("{method} {path} -> {}", response.status());
    response
}

/// Security headers middleware (OWASP standard).
/// Enforces configured or standard defaults for:
/// - `X-Content-Type-Options: nosniff`
/// - `X-Frame-Options`
/// - `X-XSS-Protection: 0`
/// - `Referrer-Policy`
/// - `Strict-Transport-Security`
/// - `Permissions-Policy`
pub async fn security_headers_middleware(req: Request, next: Next) -> Response {
    let sec_config = req
        .extensions()
        .get::<std::sync::Arc<syathir_core::AppState>>()
        .map(|s| s.app_config.security.clone())
        .or_else(|| req.extensions().get::<syathir_core::SecurityConfig>().cloned())
        .unwrap_or_default();

    let mut response = next.run(req).await;
    let headers = response.headers_mut();

    headers.insert(
        axum::http::header::HeaderName::from_static("x-content-type-options"),
        axum::http::HeaderValue::from_static("nosniff"),
    );

    if let Ok(val) = axum::http::HeaderValue::from_str(&sec_config.frame_options) {
        headers.insert(
            axum::http::header::HeaderName::from_static("x-frame-options"),
            val,
        );
    }

    headers.insert(
        axum::http::header::HeaderName::from_static("x-xss-protection"),
        axum::http::HeaderValue::from_static("0"),
    );

    if let Ok(val) = axum::http::HeaderValue::from_str(&sec_config.referrer_policy) {
        headers.insert(
            axum::http::header::HeaderName::from_static("referrer-policy"),
            val,
        );
    }

    let hsts_val = if sec_config.hsts_include_subdomains {
        format!("max-age={}; includeSubDomains", sec_config.hsts_max_age_secs)
    } else {
        format!("max-age={}", sec_config.hsts_max_age_secs)
    };
    if let Ok(val) = axum::http::HeaderValue::from_str(&hsts_val) {
        headers.insert(
            axum::http::header::HeaderName::from_static("strict-transport-security"),
            val,
        );
    }

    if let Ok(val) = axum::http::HeaderValue::from_str(&sec_config.permissions_policy) {
        headers.insert(
            axum::http::header::HeaderName::from_static("permissions-policy"),
            val,
        );
    }

    if let Some(ref coop) = sec_config.coop {
        if let Ok(val) = axum::http::HeaderValue::from_str(coop) {
            headers.insert(
                axum::http::header::HeaderName::from_static("cross-origin-opener-policy"),
                val,
            );
        }
    }

    if let Some(ref coep) = sec_config.coep {
        if let Ok(val) = axum::http::HeaderValue::from_str(coep) {
            headers.insert(
                axum::http::header::HeaderName::from_static("cross-origin-embedder-policy"),
                val,
            );
        }
    }

    if let Some(ref corp) = sec_config.corp {
        if let Ok(val) = axum::http::HeaderValue::from_str(corp) {
            headers.insert(
                axum::http::header::HeaderName::from_static("cross-origin-resource-policy"),
                val,
            );
        }
    }

    if let Some(ref alt_svc) = sec_config.alt_svc {
        if let Ok(val) = axum::http::HeaderValue::from_str(alt_svc) {
            headers.insert(
                axum::http::header::HeaderName::from_static("alt-svc"),
                val,
            );
        }
    }

    if let Some(ref csp) = sec_config.csp {
        if let Ok(val) = axum::http::HeaderValue::from_str(csp) {
            headers.insert(
                axum::http::header::HeaderName::from_static("content-security-policy"),
                val,
            );
        }
    }

    response
}

pub use syathir_core::{
    W3cBaggage, W3cTraceContext, HEADER_BAGGAGE, HEADER_REQUEST_ID, HEADER_TRACEPARENT,
    HEADER_TRACESTATE,
};

/// Strongly typed request ID wrapper stored in request extensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestId(pub String);

impl std::fmt::Display for RequestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// W3C Trace Context & Request ID distributed tracing middleware.
///
/// 1. Inspects incoming W3C `traceparent` (and optional `tracestate`, `baggage`) headers.
/// 2. If absent, falls back to legacy `x-request-id` or generates a fresh root W3C Trace Context.
/// 3. Injects [`W3cTraceContext`], [`W3cBaggage`], and [`RequestId`] into request extensions for handlers to access.
/// 4. Wraps request execution inside an instrumented tracing span `http_request` with fields `trace_id` and `span_id`.
/// 5. Emits W3C `traceparent`, `tracestate`, `baggage`, and legacy `x-request-id` headers in the outgoing response.
pub async fn request_id_middleware(mut req: Request, next: Next) -> Response {
    let traceparent_header = req
        .headers()
        .get(HEADER_TRACEPARENT)
        .and_then(|v| v.to_str().ok());

    let tracestate_header = req
        .headers()
        .get(HEADER_TRACESTATE)
        .and_then(|v| v.to_str().ok());

    let baggage_header = req
        .headers()
        .get(HEADER_BAGGAGE)
        .and_then(|v| v.to_str().ok());

    let baggage = baggage_header.map(W3cBaggage::parse).unwrap_or_default();

    let (w3c_ctx, legacy_resp_id) = if let Some(tp) = traceparent_header {
        let ctx = W3cTraceContext::parse(tp, tracestate_header).unwrap_or_else(W3cTraceContext::new_root);
        let id = ctx.trace_id.clone();
        (ctx, id)
    } else if let Some(legacy_id) = req.headers().get(HEADER_REQUEST_ID).and_then(|v| v.to_str().ok()) {
        let clean = legacy_id.trim();
        if !clean.is_empty() && clean.len() <= 64 && clean.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            let mut ctx = W3cTraceContext::new_root();
            // If legacy ID is a 32-hex string or uuid, map it into trace_id
            let hex_only: String = clean.chars().filter(|c| c.is_ascii_hexdigit()).collect();
            if hex_only.len() == 32 {
                ctx.trace_id = hex_only.to_lowercase();
            }
            (ctx, clean.to_string())
        } else {
            let raw_uuid = uuid::Uuid::new_v4();
            let mut ctx = W3cTraceContext::new_root();
            ctx.trace_id = format!("{:032x}", raw_uuid.as_u128());
            (ctx, raw_uuid.to_string())
        }
    } else {
        let ctx = W3cTraceContext::new_root();
        let id = ctx.trace_id.clone();
        (ctx, id)
    };

    let traceparent_str = w3c_ctx.to_traceparent();
    let tracestate_str = w3c_ctx.tracestate.clone();
    let baggage_str = if !baggage.is_empty() { Some(baggage.to_header_value()) } else { None };
    let trace_id_str = w3c_ctx.trace_id.clone();
    let span_id_str = w3c_ctx.span_id.clone();
    let parent_id_str = w3c_ctx.parent_id.clone();

    req.extensions_mut().insert(w3c_ctx);
    req.extensions_mut().insert(baggage);
    req.extensions_mut().insert(RequestId(legacy_resp_id.clone()));

    let method = req.method().to_string();
    let uri = req.uri().to_string();
    let span = tracing::info_span!(
        "http_request",
        trace_id = %trace_id_str,
        span_id = %span_id_str,
        parent_id = ?parent_id_str,
        method = %method,
        uri = %uri
    );

    use tracing::Instrument;
    let mut response = next.run(req).instrument(span).await;

    let headers = response.headers_mut();
    if let Ok(val) = axum::http::HeaderValue::from_str(&traceparent_str) {
        headers.insert(
            axum::http::header::HeaderName::from_static(HEADER_TRACEPARENT),
            val,
        );
    }
    if let Some(ref ts) = tracestate_str {
        if let Ok(val) = axum::http::HeaderValue::from_str(ts) {
            headers.insert(
                axum::http::header::HeaderName::from_static(HEADER_TRACESTATE),
                val,
            );
        }
    }
    if let Some(ref bg) = baggage_str {
        if let Ok(val) = axum::http::HeaderValue::from_str(bg) {
            headers.insert(
                axum::http::header::HeaderName::from_static(HEADER_BAGGAGE),
                val,
            );
        }
    }
    if let Ok(val) = axum::http::HeaderValue::from_str(&legacy_resp_id) {
        headers.insert(
            axum::http::header::HeaderName::from_static(HEADER_REQUEST_ID),
            val,
        );
    }

    response
}

/// Alias for [`request_id_middleware`] emphasizing W3C Trace Context standard.
pub use request_id_middleware as w3c_trace_context_middleware;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::middleware::from_fn;
    use axum::response::IntoResponse;
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    #[tokio::test]
    async fn w3c_trace_context_generates_standard_headers_when_absent() {
        async fn handler(
            axum::Extension(w3c): axum::Extension<W3cTraceContext>,
            axum::Extension(req_id): axum::Extension<RequestId>,
        ) -> impl IntoResponse {
            format!("{}:{}", w3c.trace_id, req_id.0)
        }

        let app = Router::new()
            .route("/test", get(handler))
            .layer(from_fn(request_id_middleware));

        let req = axum::http::Request::builder()
            .uri("/test")
            .body(Body::empty())
            .unwrap();

        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), axum::http::StatusCode::OK);

        // Verify W3C traceparent header format: 00-{32 hex}-{16 hex}-01
        let tp = res.headers().get("traceparent").unwrap().to_str().unwrap();
        let parts: Vec<&str> = tp.split('-').collect();
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0], "00");
        assert_eq!(parts[1].len(), 32);
        assert_eq!(parts[2].len(), 16);
        assert_eq!(parts[3], "01");

        // Legacy x-request-id also matches trace_id
        let req_id = res.headers().get("x-request-id").unwrap().to_str().unwrap();
        assert_eq!(req_id, parts[1]);
    }

    #[tokio::test]
    async fn w3c_trace_context_preserves_valid_incoming_traceparent() {
        async fn handler(axum::Extension(w3c): axum::Extension<W3cTraceContext>) -> impl IntoResponse {
            assert_eq!(w3c.trace_id, "4bf92f3577b34da6a3ce929d0e0e4736");
            assert_eq!(w3c.parent_id.as_deref(), Some("00f067aa0ba902b7"));
            "ok"
        }

        let app = Router::new()
            .route("/test", get(handler))
            .layer(from_fn(request_id_middleware));

        let incoming_tp = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let req = axum::http::Request::builder()
            .uri("/test")
            .header("traceparent", incoming_tp)
            .header("tracestate", "rojo=1,congo=2")
            .body(Body::empty())
            .unwrap();

        let res = app.oneshot(req).await.unwrap();
        let tp = res.headers().get("traceparent").unwrap().to_str().unwrap();
        let parts: Vec<&str> = tp.split('-').collect();

        // Trace ID is preserved across hops
        assert_eq!(parts[1], "4bf92f3577b34da6a3ce929d0e0e4736");
        // Span ID is freshly generated for this hop (different from parent)
        assert_ne!(parts[2], "00f067aa0ba902b7");
        assert_eq!(parts[2].len(), 16);

        // Tracestate is propagated
        let ts = res.headers().get("tracestate").unwrap().to_str().unwrap();
        assert_eq!(ts, "rojo=1,congo=2");
    }

    #[tokio::test]
    async fn security_headers_middleware_injects_csp_when_configured() {
        use tower::ServiceExt;
        let sec_config = syathir_core::SecurityConfig {
            csp: Some("default-src 'self'; script-src 'self' 'unsafe-inline'".to_string()),
            ..Default::default()
        };

        let app = Router::new()
            .route("/secure", get(|| async { "safe" }))
            .layer(from_fn(security_headers_middleware))
            .layer(axum::Extension(sec_config));

        let req = axum::http::Request::builder()
            .uri("/secure")
            .body(Body::empty())
            .unwrap();

        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), axum::http::StatusCode::OK);
        let csp = res.headers().get("content-security-policy").unwrap().to_str().unwrap();
        assert!(csp.contains("default-src 'self'"));
    }
}
