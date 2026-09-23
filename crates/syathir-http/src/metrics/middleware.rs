//! Prometheus HTTP metrics recording middleware.

use std::time::Instant;

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;

#[allow(deprecated)]
use crate::metrics::registry::MetricsRegistry;

/// Middleware measuring request duration and response status for Prometheus metrics.
#[allow(deprecated)]
pub async fn metrics_middleware(req: Request, next: Next) -> Response {
    let registry = req
        .extensions()
        .get::<MetricsRegistry>()
        .cloned()
        .unwrap_or_default();

    registry.inc_active();
    let method = req.method().to_string();
    let start = Instant::now();

    let response = next.run(req).await;

    let duration_ms = start.elapsed().as_secs_f64() * 1000.0;
    let status = response.status().as_u16();

    registry.record_request(&method, status, duration_ms);
    registry.dec_active();

    response
}
