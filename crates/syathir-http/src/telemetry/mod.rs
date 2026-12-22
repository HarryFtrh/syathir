pub mod handler;
#[cfg(feature = "telemetry")]
pub mod inspector;
pub mod metrics;
#[cfg(feature = "telemetry")]
pub mod otlp;
pub mod request_id;
#[cfg(feature = "telemetry")]
pub mod subscriber;

pub use handler::{metrics_handler, metrics_middleware};
#[cfg(feature = "telemetry")]
pub use inspector::{
    inspector_dashboard, inspector_middleware, inspector_routes, Inspector, InspectorConfig,
    InspectorEntry, InspectorSummary,
};
pub use metrics::{MetricsRegistry, DEFAULT_BUCKETS};
#[cfg(feature = "otlp")]
pub use otlp::OtlpExporterHandle;
#[cfg(feature = "telemetry")]
pub use otlp::{build_otlp_json_payload, OtlpConfig, OtlpLayer, OtlpSpanBuffer, OtlpSpanData};
pub use request_id::{
    request_id_middleware, RequestId, REQUEST_ID_HEADER, W3C_BAGGAGE_HEADER,
    W3C_TRACEPARENT_HEADER, W3C_TRACESTATE_HEADER,
};
#[cfg(feature = "telemetry")]
pub use subscriber::{dropped_log_events, init_subscriber, LogFormat, TelemetryConfig};
#[cfg(all(feature = "telemetry", feature = "otlp"))]
pub use subscriber::{flush_otlp, otlp_handle};
pub use syathir_core::{W3cBaggage, W3cTraceContext};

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
