use std::sync::Arc;
use std::time::Instant;

use axum::extract::{Request, State};
use axum::http::header;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::telemetry::metrics::MetricsRegistry;

pub async fn metrics_handler(State(registry): State<Arc<MetricsRegistry>>) -> impl IntoResponse {
    let body = registry.render_prometheus().await;
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        body,
    )
}

struct InFlightGuard<'a>(&'a MetricsRegistry);

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.0.dec_in_flight();
    }
}

pub async fn metrics_middleware(
    State(registry): State<Arc<MetricsRegistry>>,
    req: Request,
    next: Next,
) -> Response {
    let method = match *req.method() {
        axum::http::Method::GET => "GET",
        axum::http::Method::POST => "POST",
        axum::http::Method::PUT => "PUT",
        axum::http::Method::PATCH => "PATCH",
        axum::http::Method::DELETE => "DELETE",
        axum::http::Method::HEAD => "HEAD",
        axum::http::Method::OPTIONS => "OPTIONS",
        _ => "OTHER",
    };
    let path = req
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map_or_else(|| "unmatched".to_string(), |p| p.as_str().to_string());

    registry.inc_in_flight();
    let _in_flight_guard = InFlightGuard(&registry);
    let start = Instant::now();

    let response = next.run(req).await;

    let duration_secs = start.elapsed().as_secs_f64();
    drop(_in_flight_guard);

    let status = response.status().as_u16();

    registry.inc_request(method, &path, status).await;
    registry
        .observe_request_duration(method, &path, duration_secs)
        .await;

    response
}
