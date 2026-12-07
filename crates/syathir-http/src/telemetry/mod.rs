//! Telemetry, Observability, and Metrics for Syathir Framework.
//!
//! Provides:
//! - Structured tracing subscriber (JSON for production, Pretty for dev)
//! - Request ID propagation middleware (`X-Request-Id`)
//! - Prometheus metrics collector & `/metrics` HTTP handler


pub mod handler;
pub mod metrics;
pub mod prometheus;
pub mod request_id;
#[cfg(feature = "telemetry")]
pub mod otlp;
#[cfg(feature = "telemetry")]
pub mod subscriber;
#[cfg(feature = "telemetry")]
pub mod inspector;

pub use handler::{metrics_handler, metrics_middleware};
pub use metrics::MetricsRegistry;
pub use prometheus::{
    prometheus_metrics_handler, prometheus_metrics_middleware, PrometheusMetrics,
    DEFAULT_LATENCY_BUCKETS,
};
#[cfg(feature = "telemetry")]
pub use otlp::{
    build_otlp_json_payload, OtlpConfig, OtlpExporterHandle, OtlpLayer, OtlpSpanBuffer,
    OtlpSpanData,
};
pub use request_id::{
    request_id_middleware, RequestId, REQUEST_ID_HEADER, W3C_BAGGAGE_HEADER,
    W3C_TRACEPARENT_HEADER, W3C_TRACESTATE_HEADER,
};
#[cfg(feature = "telemetry")]
pub use subscriber::{init_subscriber, LogFormat, TelemetryConfig};
pub use syathir_core::{W3cBaggage, W3cTraceContext};
#[cfg(feature = "telemetry")]
pub use inspector::{
    inspector_dashboard, inspector_middleware, inspector_routes, Inspector, InspectorConfig,
    InspectorEntry, InspectorSummary,
};

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for RequestId {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts.extensions.get::<RequestId>().cloned().ok_or((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "RequestId extension missing — attach request_id_middleware",
        ))
    }
}
