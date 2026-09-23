//! HTTP Stale-While-Revalidate headers middleware (RFC 5861).

#[cfg(feature = "http")]
use axum::extract::Request;
#[cfg(feature = "http")]
use axum::http::HeaderValue;
#[cfg(feature = "http")]
use axum::middleware::Next;
#[cfg(feature = "http")]
use axum::response::Response;

/// Middleware injecting RFC 5861 `Cache-Control: public, max-age=..., stale-while-revalidate=...` headers.
#[cfg(feature = "http")]
pub async fn swr_cache_control_middleware(
    req: Request,
    next: Next,
    fresh_seconds: u32,
    stale_seconds: u32,
) -> Response {
    let mut resp = next.run(req).await;
    let header_val = format!(
        "public, max-age={}, stale-while-revalidate={}",
        fresh_seconds, stale_seconds
    );
    if let Ok(val) = HeaderValue::from_str(&header_val) {
        resp.headers_mut().insert(axum::http::header::CACHE_CONTROL, val);
    }
    resp
}
