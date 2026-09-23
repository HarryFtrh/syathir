//! Prometheus scraping HTTP handler (`GET /metrics`).

use axum::extract::Extension;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

#[allow(deprecated)]
use crate::metrics::registry::MetricsRegistry;

/// Axum HTTP handler returning Prometheus exposition metrics.
#[allow(deprecated)]
pub async fn prometheus_metrics_handler(
    Extension(registry): Extension<MetricsRegistry>,
) -> Response {
    let body = registry.render();
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
        )],
        body,
    )
        .into_response()
}
