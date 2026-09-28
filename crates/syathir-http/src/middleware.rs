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

    response
}
