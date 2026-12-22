use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use tracing::info;

pub async fn log_request(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let response = next.run(req).await;
    info!("{method} {path} -> {}", response.status());
    response
}

pub async fn security_headers_middleware(req: Request, next: Next) -> Response {
    let sec_config = req
        .extensions()
        .get::<std::sync::Arc<syathir_core::AppState>>()
        .map(|s| s.app_config.security.clone())
        .or_else(|| {
            req.extensions()
                .get::<syathir_core::SecurityConfig>()
                .cloned()
        })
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
        format!(
            "max-age={}; includeSubDomains",
            sec_config.hsts_max_age_secs
        )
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
            headers.insert(axum::http::header::HeaderName::from_static("alt-svc"), val);
        }
    }

    if let Some(ref csp) = sec_config.csp {
        if !headers.contains_key(axum::http::header::HeaderName::from_static(
            "content-security-policy",
        )) {
            if let Ok(val) = axum::http::HeaderValue::from_str(csp) {
                headers.insert(
                    axum::http::header::HeaderName::from_static("content-security-policy"),
                    val,
                );
            }
        }
    }

    response
}

pub use crate::telemetry::request_id::{request_id_middleware, RequestId};
pub use syathir_core::{
    W3cBaggage, W3cTraceContext, HEADER_BAGGAGE, HEADER_REQUEST_ID, HEADER_TRACEPARENT,
    HEADER_TRACESTATE,
};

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

        let tp = res.headers().get("traceparent").unwrap().to_str().unwrap();
        let parts: Vec<&str> = tp.split('-').collect();
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0], "00");
        assert_eq!(parts[1].len(), 32);
        assert_eq!(parts[2].len(), 16);
        assert_eq!(parts[3], "01");

        let req_id = res.headers().get("request-id").unwrap().to_str().unwrap();
        assert_eq!(req_id, parts[1]);
    }

    #[tokio::test]
    async fn w3c_trace_context_preserves_valid_incoming_traceparent() {
        async fn handler(
            axum::Extension(w3c): axum::Extension<W3cTraceContext>,
        ) -> impl IntoResponse {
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

        assert_eq!(parts[1], "4bf92f3577b34da6a3ce929d0e0e4736");

        assert_ne!(parts[2], "00f067aa0ba902b7");
        assert_eq!(parts[2].len(), 16);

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
        let csp = res
            .headers()
            .get("content-security-policy")
            .unwrap()
            .to_str()
            .unwrap();
        assert!(csp.contains("default-src 'self'"));
    }
}
