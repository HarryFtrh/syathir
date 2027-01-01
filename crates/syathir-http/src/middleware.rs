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

pub const DEFAULT_BASELINE_CSP: &str =
    "default-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'self'";

pub const DEFAULT_DEV_CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline' http://localhost:5173 http://127.0.0.1:5173; style-src 'self' 'unsafe-inline' http://localhost:5173 http://127.0.0.1:5173; connect-src 'self' http://localhost:5173 http://127.0.0.1:5173 ws://localhost:5173 ws://127.0.0.1:5173; img-src 'self' data: blob: http://localhost:5173 http://127.0.0.1:5173; font-src 'self' data: http://localhost:5173 http://127.0.0.1:5173; object-src 'none'; frame-ancestors 'none'; base-uri 'self'";

pub async fn security_headers_middleware(req: Request, next: Next) -> Response {
    let app_state = req
        .extensions()
        .get::<std::sync::Arc<syathir_core::AppState>>()
        .cloned();
    let sec_config = app_state
        .as_ref()
        .map(|s| s.app_config.security.clone())
        .or_else(|| {
            req.extensions()
                .get::<syathir_core::SecurityConfig>()
                .cloned()
        })
        .unwrap_or_default();

    let is_prod = app_state
        .as_ref()
        .is_some_and(|s| s.app_config.server.env.is_production_like())
        || syathir_core::is_production_like();

    let peer_is_trusted = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .is_some_and(|ci| {
            if let Some(ref state) = app_state {
                syathir_core::proxy::is_trusted_proxy(
                    &ci.0.ip(),
                    &state.app_config.server.trusted_proxies,
                )
            } else {
                let trusted = syathir_core::config::parse_trusted_proxies_from_env();
                syathir_core::proxy::is_trusted_proxy(&ci.0.ip(), &trusted)
            }
        });

    let is_https = req
        .uri()
        .scheme_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("https"))
        || (peer_is_trusted
            && req
                .headers()
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                .and_then(|p| p.split(',').next())
                .is_some_and(|p| p.trim().eq_ignore_ascii_case("https")));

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

    if sec_config.hsts_max_age_secs > 0 && (is_prod || is_https) {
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

    let csp_header_name = axum::http::header::HeaderName::from_static("content-security-policy");
    if !headers.contains_key(&csp_header_name) {
        match sec_config.csp.as_deref() {
            Some(csp) => {
                let trimmed = csp.trim();
                if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("off") {
                    if let Ok(val) = axum::http::HeaderValue::from_str(trimmed) {
                        headers.insert(csp_header_name, val);
                    }
                }
            }
            None => {
                let default_csp = if is_prod {
                    DEFAULT_BASELINE_CSP
                } else {
                    DEFAULT_DEV_CSP
                };
                headers.insert(
                    csp_header_name,
                    axum::http::HeaderValue::from_static(default_csp),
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

    #[tokio::test]
    async fn security_headers_middleware_emits_baseline_csp_and_gates_hsts() {
        let app = Router::new()
            .route("/secure", get(|| async { "safe" }))
            .layer(from_fn(security_headers_middleware))
            .layer(axum::Extension(syathir_core::SecurityConfig::default()));

        // Plain HTTP in local/dev: emits baseline CSP, omits HSTS
        let http_res = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/secure")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            http_res.headers().get("content-security-policy").unwrap(),
            DEFAULT_DEV_CSP
        );
        assert!(http_res
            .headers()
            .get("strict-transport-security")
            .is_none());

        // HTTPS URI: emits HSTS
        let https_res = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("https://example.test/secure")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(https_res
            .headers()
            .get("strict-transport-security")
            .is_some());

        // Explicit SECURITY_CSP=off suppresses CSP
        let app_no_csp = Router::new()
            .route("/secure", get(|| async { "safe" }))
            .layer(from_fn(security_headers_middleware))
            .layer(axum::Extension(syathir_core::SecurityConfig {
                csp: Some("off".to_string()),
                ..Default::default()
            }));
        let no_csp_res = app_no_csp
            .oneshot(
                axum::http::Request::builder()
                    .uri("/secure")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(no_csp_res
            .headers()
            .get("content-security-policy")
            .is_none());
    }
}
