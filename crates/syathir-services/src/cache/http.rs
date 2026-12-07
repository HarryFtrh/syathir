//! HTTP Stale-While-Revalidate headers middleware (RFC 5861).

use axum::extract::Request;
use axum::http::HeaderValue;
use axum::middleware::Next;
use axum::response::Response;

/// Middleware injecting RFC 5861 `Cache-Control` and RFC 9211 `Cache-Status` headers.
pub async fn swr_cache_control_middleware(
    req: Request,
    next: Next,
    fresh_seconds: u32,
    stale_seconds: u32,
) -> Response {
    let has_auth = req.headers().contains_key(axum::http::header::AUTHORIZATION)
        || req.headers().contains_key(axum::http::header::COOKIE);
    let mut resp = next.run(req).await;
    if has_auth || resp.headers().contains_key(axum::http::header::SET_COOKIE) {
        resp.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
        return resp;
    }
    let header_val = format!(
        "public, max-age={}, stale-while-revalidate={}",
        fresh_seconds, stale_seconds
    );
    if let Ok(val) = HeaderValue::from_str(&header_val) {
        resp.headers_mut()
            .insert(axum::http::header::CACHE_CONTROL, val);
    }

    // RFC 9211 Cache-Status
    let cache_status_val = format!("syathir; fwd=uri-miss; stored; ttl={fresh_seconds}");
    if let Ok(cs_val) = HeaderValue::from_str(&cache_status_val) {
        resp.headers_mut().insert(
            axum::http::header::HeaderName::from_static("cache-status"),
            cs_val,
        );
    }

    resp
}
